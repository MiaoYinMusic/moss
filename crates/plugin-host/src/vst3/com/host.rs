//! Implement VST3 host interfaces.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::{CStr, CString, c_void};
use std::{ptr, slice};

use vst3::Steinberg::Vst::IAttributeList_::AttrID;
use vst3::Steinberg::Vst::{
    IAttributeList, IAttributeListTrait, IHostApplication, IHostApplicationTrait, IMessage,
    IMessageTrait, String128, TChar,
};
use vst3::Steinberg::{
    FIDString, TUID, int64, kInvalidArgument, kNoInterface, kResultFalse, kResultOk, tresult,
    uint32,
};
use vst3::{Class, ComPtr, ComWrapper, Interface};

use super::interface;

/// The host as plugins see it. Has no state.
pub struct HostApplication;

impl HostApplication {
    pub fn create() -> ComPtr<IHostApplication> {
        ComWrapper::new(HostApplication)
            .to_com_ptr()
            .expect("the interface is in the class's list")
    }
}

impl Class for HostApplication {
    type Interfaces = (IHostApplication,);
}

impl IHostApplicationTrait for HostApplication {
    unsafe fn getName(&self, name: *mut String128) -> tresult {
        if name.is_null() {
            return kInvalidArgument;
        }
        let mut text = [0; 128];
        for (to, from) in text.iter_mut().zip("Moss".encode_utf16()) {
            *to = from;
        }
        // SAFETY: the caller provides a valid pointer.
        unsafe { *name = text };
        kResultOk
    }

    /// Plugins create the messages here with which their two halves talk.
    unsafe fn createInstance(
        &self,
        class_id: *mut TUID,
        interface_id: *mut TUID,
        object: *mut *mut c_void,
    ) -> tresult {
        if class_id.is_null() || interface_id.is_null() || object.is_null() {
            return kInvalidArgument;
        }
        // SAFETY: the caller provides valid pointers, and both types are 16
        // bytes.
        let (class_id, interface_id) = unsafe {
            (
                *class_id.cast::<[u8; 16]>(),
                *interface_id.cast::<[u8; 16]>(),
            )
        };
        let created = if class_id == IMessage::IID && interface_id == IMessage::IID {
            let message = ComWrapper::new(Message::default()).to_com_ptr::<IMessage>();
            message.map_or(ptr::null_mut(), |m| m.into_raw().cast())
        } else if class_id == IAttributeList::IID && interface_id == IAttributeList::IID {
            let list = ComWrapper::new(AttributeList::default()).to_com_ptr::<IAttributeList>();
            list.map_or(ptr::null_mut(), |l| l.into_raw().cast())
        } else {
            ptr::null_mut()
        };
        // SAFETY: the caller provides a valid pointer.
        unsafe { *object = created };
        if created.is_null() {
            kNoInterface
        } else {
            kResultOk
        }
    }
}

/// A message from one half of a plugin to the other. Like the attributes, it is
/// used by one thread at a time.
struct Message {
    id: RefCell<CString>,
    attributes: ComWrapper<AttributeList>,
}

impl Default for Message {
    fn default() -> Self {
        Self {
            id: RefCell::default(),
            attributes: ComWrapper::new(AttributeList::default()),
        }
    }
}

impl Class for Message {
    type Interfaces = (IMessage,);
}

impl IMessageTrait for Message {
    /// The text is valid until the id is set again.
    unsafe fn getMessageID(&self) -> FIDString {
        self.id.borrow().as_ptr()
    }

    unsafe fn setMessageID(&self, id: FIDString) {
        let id = if id.is_null() {
            CString::default()
        } else {
            // SAFETY: the caller provides a C string or null.
            unsafe { CStr::from_ptr(id) }.to_owned()
        };
        self.id.replace(id);
    }

    /// The list is borrowed from the message.
    unsafe fn getAttributes(&self) -> *mut IAttributeList {
        interface(&self.attributes)
    }
}

enum Attribute {
    Int(i64),
    Float(f64),
    /// With terminator.
    String(Vec<TChar>),
    Binary(Vec<u8>),
}

#[derive(Default)]
struct AttributeList(RefCell<HashMap<CString, Attribute>>);

impl AttributeList {
    fn set(&self, id: AttrID, value: Attribute) -> tresult {
        if id.is_null() {
            return kInvalidArgument;
        }
        // SAFETY: the caller provides a C string or null.
        let id = unsafe { CStr::from_ptr(id) }.to_owned();
        self.0.borrow_mut().insert(id, value);
        kResultOk
    }

    /// Passes the value of `id` to `read`, which returns `None` if the value has
    /// another type than the plugin asked for.
    fn get(&self, id: AttrID, read: impl FnOnce(&Attribute) -> Option<()>) -> tresult {
        if id.is_null() {
            return kInvalidArgument;
        }
        // SAFETY: the caller provides a C string or null.
        let id = unsafe { CStr::from_ptr(id) };
        match self.0.borrow().get(id).and_then(read) {
            Some(()) => kResultOk,
            None => kResultFalse,
        }
    }
}

impl Class for AttributeList {
    type Interfaces = (IAttributeList,);
}

impl IAttributeListTrait for AttributeList {
    unsafe fn setInt(&self, id: AttrID, value: int64) -> tresult {
        self.set(id, Attribute::Int(value))
    }

    unsafe fn getInt(&self, id: AttrID, value: *mut int64) -> tresult {
        self.get(id, |attribute| {
            let Attribute::Int(found) = attribute else {
                return None;
            };
            // SAFETY: the caller provides a valid pointer or null.
            unsafe { value.as_mut() }.map(|value| *value = *found)
        })
    }

    unsafe fn setFloat(&self, id: AttrID, value: f64) -> tresult {
        self.set(id, Attribute::Float(value))
    }

    unsafe fn getFloat(&self, id: AttrID, value: *mut f64) -> tresult {
        self.get(id, |attribute| {
            let Attribute::Float(found) = attribute else {
                return None;
            };
            // SAFETY: the caller provides a valid pointer or null.
            unsafe { value.as_mut() }.map(|value| *value = *found)
        })
    }

    unsafe fn setString(&self, id: AttrID, string: *const TChar) -> tresult {
        if string.is_null() {
            return kInvalidArgument;
        }
        let mut text = Vec::new();
        loop {
            // SAFETY: the caller provides a terminated string, and the loop ends
            // at the terminator.
            let unit = unsafe { *string.add(text.len()) };
            text.push(unit);
            if unit == 0 {
                return self.set(id, Attribute::String(text));
            }
        }
    }

    unsafe fn getString(&self, id: AttrID, string: *mut TChar, size_in_bytes: uint32) -> tresult {
        self.get(id, |attribute| {
            let Attribute::String(text) = attribute else {
                return None;
            };
            let capacity = size_in_bytes as usize / size_of::<TChar>();
            let last = text.len().min(capacity).checked_sub(1)?;
            if string.is_null() {
                return None;
            }
            // SAFETY: the caller provides `size_in_bytes` bytes, and `last` is an
            // index into both buffers.
            unsafe {
                ptr::copy_nonoverlapping(text.as_ptr(), string, last);
                *string.add(last) = 0;
            }
            Some(())
        })
    }

    unsafe fn setBinary(&self, id: AttrID, data: *const c_void, size: uint32) -> tresult {
        let bytes = if data.is_null() {
            Vec::new()
        } else {
            // SAFETY: the caller provides `size` bytes or null.
            unsafe { slice::from_raw_parts(data.cast(), size as usize) }.to_vec()
        };
        self.set(id, Attribute::Binary(bytes))
    }

    /// The bytes are valid until the attribute is set again.
    unsafe fn getBinary(&self, id: AttrID, data: *mut *const c_void, size: *mut uint32) -> tresult {
        self.get(id, |attribute| {
            let Attribute::Binary(bytes) = attribute else {
                return None;
            };
            // SAFETY: the caller provides valid pointers or null.
            let (data, size) = unsafe { (data.as_mut()?, size.as_mut()?) };
            *data = bytes.as_ptr().cast();
            *size = bytes.len() as uint32;
            Some(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: AttrID = c"id".as_ptr();

    #[test]
    fn creates_messages_only() {
        let host = HostApplication::create();
        let mut object = ptr::null_mut();
        let mut message_id = IMessage::IID;
        let mut other_id = [7u8; 16];
        // SAFETY: the pointers are to locals; the returned object is released.
        unsafe {
            let id = message_id.as_mut_ptr().cast::<TUID>();
            assert_eq!(host.createInstance(id, id, &mut object), kResultOk);
            let message = ComPtr::from_raw(object.cast::<IMessage>()).unwrap();
            message.setMessageID(c"hello".as_ptr());
            assert_eq!(CStr::from_ptr(message.getMessageID()), c"hello");
            assert!(!message.getAttributes().is_null());

            let id = other_id.as_mut_ptr().cast::<TUID>();
            assert_eq!(host.createInstance(id, id, &mut object), kNoInterface);
            assert!(object.is_null());
        }
    }

    #[test]
    fn attributes_keep_their_type() {
        let list = AttributeList::default();
        let (mut int, mut float) = (0, 0.0);
        // SAFETY: the pointers are to locals.
        unsafe {
            assert_eq!(list.setInt(ID, 5), kResultOk);
            assert_eq!(list.getInt(ID, &mut int), kResultOk);
            assert_eq!(int, 5);
            assert_eq!(list.getFloat(ID, &mut float), kResultFalse);
            assert_eq!(list.getInt(c"other".as_ptr(), &mut int), kResultFalse);
            assert_eq!(list.setInt(ptr::null(), 5), kInvalidArgument);
        }
    }

    #[test]
    fn strings_are_cut_to_the_size_in_bytes() {
        let list = AttributeList::default();
        let text: Vec<u16> = "abc\0".encode_utf16().collect();
        let mut buffer = [1u16; 4];
        // SAFETY: the pointers are to locals of the stated size.
        unsafe {
            list.setString(ID, text.as_ptr());
            assert_eq!(list.getString(ID, buffer.as_mut_ptr(), 8), kResultOk);
            assert_eq!(buffer, text[..]);
            assert_eq!(list.getString(ID, buffer.as_mut_ptr(), 4), kResultOk);
            assert_eq!(buffer[..2], [u16::from(b'a'), 0]);
            assert_eq!(list.getString(ID, buffer.as_mut_ptr(), 1), kResultFalse);
        }
    }

    #[test]
    fn binary_data_round_trips() {
        let list = AttributeList::default();
        let (mut data, mut size) = (ptr::null(), 0);
        // SAFETY: the pointers are to locals, and the list keeps the bytes.
        unsafe {
            list.setBinary(ID, b"bytes".as_ptr().cast(), 5);
            assert_eq!(list.getBinary(ID, &mut data, &mut size), kResultOk);
            let bytes = slice::from_raw_parts(data.cast::<u8>(), size as usize);
            assert_eq!(bytes, b"bytes");
        }
    }
}
