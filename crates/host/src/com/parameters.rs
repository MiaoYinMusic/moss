use std::cell::{Cell, RefCell};
use std::ptr;

use vst3::Steinberg::Vst::{
    IParamValueQueue, IParamValueQueueTrait, IParameterChanges, IParameterChangesTrait, ParamID,
    ParamValue,
};
use vst3::Steinberg::{int32, kInvalidArgument, kResultFalse, kResultOk, tresult};
use vst3::{Class, ComWrapper};

use super::interface;

/// Automation points a plugin can add per parameter and block. Only the last
/// one is used, so running out merely makes a displayed value a little older.
const MAX_POINTS: usize = 16;

/// The parameter changes of one block. Used by one thread at a time; allocates
/// only in [`new`](Self::new).
pub struct ParameterChanges {
    queues: Box<[ComWrapper<ParameterQueue>]>,
    used: Cell<usize>,
}

impl ParameterChanges {
    /// A list with room for `capacity` different parameters.
    pub fn new(capacity: usize) -> ComWrapper<Self> {
        Self::with_points(capacity, MAX_POINTS)
    }

    pub fn with_points(capacity: usize, points: usize) -> ComWrapper<Self> {
        ComWrapper::new(Self {
            queues: (0..capacity).map(|_| ParameterQueue::new(points)).collect(),
            used: Cell::new(0),
        })
    }

    pub fn clear(&self) {
        self.used.set(0);
    }

    /// Sets a parameter for the whole block. An earlier value in the same block
    /// is replaced. Returns `false` if the list is full.
    pub fn set(&self, id: ParamID, value: ParamValue) -> bool {
        self.set_at(id, 0, value)
    }

    pub fn set_at(&self, id: ParamID, offset: int32, value: ParamValue) -> bool {
        self.queue_for(id)
            .is_some_and(|index| self.queues[index].add(offset, value).is_some())
    }

    /// The last value of every parameter in the list.
    pub fn newest_values(&self) -> impl Iterator<Item = (ParamID, ParamValue)> {
        self.queues[..self.used.get()].iter().filter_map(|queue| {
            let (_, value) = *queue.points.borrow().last()?;
            Some((queue.id.get(), value))
        })
    }

    /// The index of the queue for `id`, which is appended if necessary.
    fn queue_for(&self, id: ParamID) -> Option<usize> {
        let used = self.used.get();
        let found = self.queues[..used].iter().position(|q| q.id.get() == id);
        if found.is_some() {
            return found;
        }
        let queue = self.queues.get(used)?;
        queue.id.set(id);
        queue.points.borrow_mut().clear();
        self.used.set(used + 1);
        Some(used)
    }
}

impl Class for ParameterChanges {
    type Interfaces = (IParameterChanges,);
}

// The returned pointers are borrowed from the list, as the interface demands.
impl IParameterChangesTrait for ParameterChanges {
    unsafe fn getParameterCount(&self) -> int32 {
        self.used.get() as int32
    }

    unsafe fn getParameterData(&self, index: int32) -> *mut IParamValueQueue {
        let queues = &self.queues[..self.used.get()];
        match usize::try_from(index).ok().and_then(|i| queues.get(i)) {
            Some(queue) => interface(queue),
            None => ptr::null_mut(),
        }
    }

    unsafe fn addParameterData(
        &self,
        id: *const ParamID,
        index: *mut int32,
    ) -> *mut IParamValueQueue {
        if id.is_null() {
            return ptr::null_mut();
        }
        // SAFETY: the caller provides a valid pointer.
        let Some(found) = self.queue_for(unsafe { *id }) else {
            return ptr::null_mut();
        };
        if !index.is_null() {
            // SAFETY: the caller provides a valid pointer or null.
            unsafe { *index = found as int32 };
        }
        interface(&self.queues[found])
    }
}

/// The values of one parameter within a block.
struct ParameterQueue {
    id: Cell<ParamID>,
    /// Sorted by sample offset. Never grows beyond its initial capacity.
    points: RefCell<Vec<(int32, ParamValue)>>,
}

impl ParameterQueue {
    fn new(capacity: usize) -> ComWrapper<Self> {
        ComWrapper::new(Self {
            id: Cell::new(0),
            points: RefCell::new(Vec::with_capacity(capacity)),
        })
    }

    /// Returns the index of the new point, or `None` if the queue is full.
    fn add(&self, offset: int32, value: ParamValue) -> Option<usize> {
        let mut points = self.points.borrow_mut();
        let index = points.partition_point(|(o, _)| *o < offset);
        if points.get(index).is_some_and(|(o, _)| *o == offset) {
            points[index].1 = value;
        } else if points.len() < points.capacity() {
            points.insert(index, (offset, value));
        } else {
            return None;
        }
        Some(index)
    }
}

impl Class for ParameterQueue {
    type Interfaces = (IParamValueQueue,);
}

impl IParamValueQueueTrait for ParameterQueue {
    unsafe fn getParameterId(&self) -> ParamID {
        self.id.get()
    }

    unsafe fn getPointCount(&self) -> int32 {
        self.points.borrow().len() as int32
    }

    unsafe fn getPoint(&self, index: int32, offset: *mut int32, value: *mut ParamValue) -> tresult {
        let points = self.points.borrow();
        match usize::try_from(index).ok().and_then(|i| points.get(i)) {
            Some(point) if !offset.is_null() && !value.is_null() => {
                // SAFETY: the caller provides valid pointers.
                unsafe { (*offset, *value) = *point };
                kResultOk
            }
            _ => kInvalidArgument,
        }
    }

    unsafe fn addPoint(&self, offset: int32, value: ParamValue, index: *mut int32) -> tresult {
        let Some(added) = self.add(offset, value) else {
            return kResultFalse;
        };
        if !index.is_null() {
            // SAFETY: the caller provides a valid pointer or null.
            unsafe { *index = added as int32 };
        }
        kResultOk
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vst3::ComRef;

    #[test]
    fn keeps_one_value_per_parameter() {
        let changes = ParameterChanges::new(2);
        assert!(changes.set(5, 0.1));
        assert!(changes.set(6, 0.2));
        assert!(changes.set(5, 0.3));
        assert!(!changes.set(7, 0.4), "the list is full");
        assert!(changes.newest_values().eq([(5, 0.3), (6, 0.2)]));
        changes.clear();
        assert_eq!(changes.newest_values().count(), 0);
        assert!(changes.set(7, 0.5));
        assert!(changes.newest_values().eq([(7, 0.5)]));
    }

    #[test]
    fn plugins_can_add_points() {
        let changes = ParameterChanges::new(1);
        let (mut index, mut offset, mut value) = (-1, 0, 0.0);
        // SAFETY: the pointers are to locals, and the queue lives in `changes`.
        unsafe {
            let queue = changes.addParameterData(&9, &mut index);
            let queue = ComRef::from_raw(queue).unwrap();
            assert_eq!((index, queue.getParameterId()), (0, 9));
            for (o, v) in [(20, 0.2), (10, 0.1), (30, 0.3), (20, 0.25)] {
                assert_eq!(queue.addPoint(o, v, &mut index), kResultOk);
            }
            assert_eq!((index, queue.getPointCount()), (1, 3));
            assert_eq!(queue.getPoint(1, &mut offset, &mut value), kResultOk);
            assert_eq!((offset, value), (20, 0.25));
            assert_ne!(queue.getPoint(3, &mut offset, &mut value), kResultOk);
            assert!(changes.addParameterData(&10, &mut index).is_null());
            assert!(changes.getParameterData(1).is_null());
            assert!(changes.getParameterData(-1).is_null());
        }
        assert!(changes.newest_values().eq([(9, 0.3)]));
    }

    #[test]
    fn a_queue_does_not_grow() {
        let queue = ParameterQueue::new(MAX_POINTS);
        for offset in 0..MAX_POINTS as i32 {
            assert!(queue.add(offset, 0.0).is_some());
        }
        assert!(queue.add(MAX_POINTS as i32, 0.0).is_none());
        assert!(queue.add(0, 1.0).is_some(), "replacing needs no room");
    }
}
