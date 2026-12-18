//! Queue VST3 parameter changes.

use std::cell::{Cell, RefCell};
use std::ptr;
use std::rc::Rc;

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

#[derive(Clone, Copy)]
struct Point {
    id: ParamID,
    offset: int32,
    value: ParamValue,
    order: usize,
    played: bool,
}

type Points = Rc<RefCell<Vec<Point>>>;

/// The parameter changes of one block. Used by one thread at a time; allocates
/// only in [`new`](Self::new).
pub struct ParameterChanges {
    queues: Box<[ComWrapper<ParameterQueue>]>,
    used: Cell<usize>,
    input: Option<Points>,
}

impl ParameterChanges {
    /// A list with room for `capacity` different parameters.
    pub fn new(capacity: usize) -> ComWrapper<Self> {
        ComWrapper::new(Self {
            queues: (0..capacity)
                .map(|_| ParameterQueue::new(MAX_POINTS))
                .collect(),
            used: Cell::new(0),
            input: None,
        })
    }

    /// All input queues borrow ranges of one array. A block can use all the
    /// space for one parameter, or have as many parameters as points.
    pub fn input(capacity: usize) -> ComWrapper<Self> {
        let points = Rc::new(RefCell::new(Vec::with_capacity(capacity)));
        ComWrapper::new(Self {
            queues: (0..capacity)
                .map(|_| ParameterQueue::input(points.clone()))
                .collect(),
            used: Cell::new(0),
            input: Some(points),
        })
    }

    pub fn clear(&self) {
        self.used.set(0);
        if let Some(input) = &self.input {
            input.borrow_mut().clear();
        }
    }

    pub fn push(&self, id: ParamID, offset: int32, value: ParamValue, played: bool) {
        let Some(input) = &self.input else { return };
        let mut points = input.borrow_mut();
        let order = points.len();
        if order < points.capacity() && value.is_finite() {
            points.push(Point {
                id,
                offset,
                value: value.clamp(0.0, 1.0),
                order,
                played,
            });
        }
    }

    /// The order breaks ties without the allocation of a stable sort.
    pub fn prepare(&self) {
        let Some(input) = &self.input else { return };
        let mut points = input.borrow_mut();
        points.sort_unstable_by_key(|p| (p.id, p.offset, p.order));
        // Vec::dedup_by keeps the first. At the same sample the last wins.
        points.dedup_by(|next, first| {
            if (next.id, next.offset) != (first.id, first.offset) {
                return false;
            }
            *first = *next;
            true
        });
        let mut start = 0;
        for group in points.chunk_by(|a, b| a.id == b.id) {
            let queue = &self.queues[self.used.get()];
            queue.id.set(group[0].id);
            queue.start.set(start);
            queue.len.set(group.len());
            start += group.len();
            self.used.set(self.used.get() + 1);
        }
    }

    fn last_points(&self) -> impl Iterator<Item = Point> {
        self.queues[..self.used.get()]
            .iter()
            .filter_map(|queue| queue.point(queue.len.get().checked_sub(1)?))
    }

    pub fn played_values(&self) -> impl Iterator<Item = (ParamID, ParamValue)> {
        self.last_points()
            .filter(|p| p.played)
            .map(|p| (p.id, p.value))
    }

    pub fn newest_values(&self) -> impl Iterator<Item = (ParamID, ParamValue)> {
        self.last_points().map(|p| (p.id, p.value))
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
        queue.len.set(0);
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
        if self.input.is_some() || id.is_null() {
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
    points: Points,
    start: Cell<usize>,
    len: Cell<usize>,
    writable: bool,
}

impl ParameterQueue {
    fn new(capacity: usize) -> ComWrapper<Self> {
        ComWrapper::new(Self {
            id: Cell::default(),
            points: Rc::new(RefCell::new(Vec::with_capacity(capacity))),
            start: Cell::default(),
            len: Cell::default(),
            writable: true,
        })
    }

    fn input(points: Points) -> ComWrapper<Self> {
        ComWrapper::new(Self {
            id: Cell::default(),
            points,
            start: Cell::default(),
            len: Cell::default(),
            writable: false,
        })
    }

    fn point(&self, index: usize) -> Option<Point> {
        (index < self.len.get()).then(|| self.points.borrow()[self.start.get() + index])
    }

    fn add(&self, offset: int32, value: ParamValue) -> Option<usize> {
        if !self.writable || !value.is_finite() {
            return None;
        }
        let mut points = self.points.borrow_mut();
        let index = points.partition_point(|p| p.offset < offset);
        let point = Point {
            id: self.id.get(),
            offset,
            value: value.clamp(0.0, 1.0),
            order: 0,
            played: false,
        };
        if points.get(index).is_some_and(|p| p.offset == offset) {
            points[index] = point;
        } else if points.len() < points.capacity() {
            points.insert(index, point);
            self.len.set(points.len());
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
        self.len.get() as int32
    }

    unsafe fn getPoint(&self, index: int32, offset: *mut int32, value: *mut ParamValue) -> tresult {
        match usize::try_from(index).ok().and_then(|i| self.point(i)) {
            Some(point) if !offset.is_null() && !value.is_null() => {
                // SAFETY: the caller provides valid pointers.
                unsafe { (*offset, *value) = (point.offset, point.value) };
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
    fn keeps_one_value_per_parameter_and_sample() {
        let changes = ParameterChanges::input(3);
        changes.push(5, 0, 0.1, true);
        changes.push(6, 0, 0.2, true);
        changes.push(5, 0, 0.3, true);
        changes.push(7, 0, 0.4, true);
        changes.prepare();
        assert!(changes.newest_values().eq([(5, 0.3), (6, 0.2)]));
        changes.clear();
        assert_eq!(changes.newest_values().count(), 0);
        changes.push(7, 0, 0.5, true);
        changes.prepare();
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
