//! Store VST3 state in memory streams.

use std::cell::RefCell;
use std::ffi::c_void;
use std::io::{Cursor, Read, Seek, SeekFrom, Write};
use std::slice;

use vst3::Steinberg::IBStream_::IStreamSeekMode_::{
    kIBSeekCur as SEEK_CUR, kIBSeekEnd as SEEK_END, kIBSeekSet as SEEK_SET,
};
use vst3::Steinberg::{
    IBStream, IBStreamTrait, ISizeableStream, ISizeableStreamTrait, int32, int64, kInvalidArgument,
    kResultFalse, kResultOk, tresult,
};
use vst3::{Class, ComWrapper};

/// Plugin state in memory. Main thread only.
pub struct MemoryStream(RefCell<Cursor<Vec<u8>>>);

impl MemoryStream {
    /// Larger than any plugin's state. Keeps a nonsensical position or size from
    /// exhausting the memory.
    pub const MAX_SIZE: u64 = 1 << 30;

    /// A stream positioned at the start of `bytes`.
    pub fn new(bytes: Vec<u8>) -> ComWrapper<Self> {
        ComWrapper::new(Self(RefCell::new(Cursor::new(bytes))))
    }

    pub fn take_bytes(&self) -> Vec<u8> {
        self.0.take().into_inner()
    }
}

impl Class for MemoryStream {
    // The second one is optional, but Stratus crashes in `setState` without it.
    type Interfaces = (IBStream, ISizeableStream);
}

impl IBStreamTrait for MemoryStream {
    unsafe fn read(&self, buffer: *mut c_void, count: int32, done: *mut int32) -> tresult {
        let wanted = usize::try_from(count).unwrap_or(0);
        if buffer.is_null() && wanted > 0 {
            return kInvalidArgument;
        }
        let read = if wanted == 0 {
            0
        } else {
            // SAFETY: the caller provides `count` bytes, and the buffer is not
            // null.
            let buffer = unsafe { slice::from_raw_parts_mut(buffer.cast(), wanted) };
            self.0.borrow_mut().read(buffer).unwrap_or(0)
        };
        if !done.is_null() {
            // SAFETY: the caller provides a valid pointer or null.
            unsafe { *done = read as int32 };
        }
        // Reaching the end is not an error; the plugin has to look at `done`.
        kResultOk
    }

    unsafe fn write(&self, buffer: *mut c_void, count: int32, done: *mut int32) -> tresult {
        let count = usize::try_from(count).unwrap_or(0);
        if buffer.is_null() && count > 0 {
            return kInvalidArgument;
        }
        if count > 0 {
            // SAFETY: the caller provides `count` bytes, and the buffer is not
            // null.
            let buffer = unsafe { slice::from_raw_parts(buffer.cast(), count) };
            let mut stream = self.0.borrow_mut();
            let fits = stream.position().saturating_add(count as u64) <= Self::MAX_SIZE;
            if !fits || stream.write_all(buffer).is_err() {
                return kResultFalse;
            }
        }
        if !done.is_null() {
            // SAFETY: the caller provides a valid pointer or null.
            unsafe { *done = count as int32 };
        }
        kResultOk
    }

    unsafe fn seek(&self, position: int64, mode: int32, result: *mut int64) -> tresult {
        // The numbers of a C enum have a sign with Microsoft's compiler, and none with others.
        const SET: int32 = SEEK_SET as int32;
        const CUR: int32 = SEEK_CUR as int32;
        const END: int32 = SEEK_END as int32;
        let target = match mode {
            SET => SeekFrom::Start(u64::try_from(position).unwrap_or(0)),
            CUR => SeekFrom::Current(position),
            END => SeekFrom::End(position),
            _ => return kInvalidArgument,
        };
        let Ok(position) = self.0.borrow_mut().seek(target) else {
            return kInvalidArgument;
        };
        if !result.is_null() {
            // SAFETY: the caller provides a valid pointer or null.
            unsafe { *result = position as int64 };
        }
        kResultOk
    }

    unsafe fn tell(&self, position: *mut int64) -> tresult {
        if position.is_null() {
            return kInvalidArgument;
        }
        // SAFETY: the caller provides a valid pointer.
        unsafe { *position = self.0.borrow().position() as int64 };
        kResultOk
    }
}

impl ISizeableStreamTrait for MemoryStream {
    unsafe fn getStreamSize(&self, size: *mut int64) -> tresult {
        if size.is_null() {
            return kInvalidArgument;
        }
        // SAFETY: the caller provides a valid pointer.
        unsafe { *size = self.0.borrow().get_ref().len() as int64 };
        kResultOk
    }

    unsafe fn setStreamSize(&self, size: int64) -> tresult {
        if !(0..=Self::MAX_SIZE as int64).contains(&size) {
            return kInvalidArgument;
        }
        self.0.borrow_mut().get_mut().resize(size as usize, 0);
        kResultOk
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ptr;

    #[test]
    fn reads_back_what_was_written() {
        let stream = MemoryStream::new(Vec::new());
        let mut data = *b"state";
        let mut buffer = [0u8; 8];
        let (mut done, mut position) = (0, 0);
        // SAFETY: all pointers are to locals of the stated size.
        unsafe {
            stream.write(data.as_mut_ptr().cast(), 5, &mut done);
            assert_eq!(done, 5);
            stream.tell(&mut position);
            assert_eq!(position, 5);
            stream.seek(-4, SEEK_END as i32, &mut position);
            assert_eq!(position, 1);
            // A short read at the end is a success.
            let result = stream.read(buffer.as_mut_ptr().cast(), 8, &mut done);
            assert_eq!((result, done, &buffer[..4]), (kResultOk, 4, &b"tate"[..]));
        }
        assert_eq!(stream.take_bytes(), b"state");
    }

    #[test]
    fn survives_bad_arguments() {
        let stream = MemoryStream::new(b"x".to_vec());
        // SAFETY: the pointers are null on purpose; the stream must notice.
        unsafe {
            assert_ne!(stream.read(ptr::null_mut(), 1, ptr::null_mut()), kResultOk);
            assert_ne!(stream.write(ptr::null_mut(), 1, ptr::null_mut()), kResultOk);
            assert_eq!(stream.read(ptr::null_mut(), -1, ptr::null_mut()), kResultOk);
            assert_ne!(stream.seek(-2, SEEK_END as i32, ptr::null_mut()), kResultOk);
            assert_ne!(stream.seek(0, 99, ptr::null_mut()), kResultOk);
            assert_ne!(stream.tell(ptr::null_mut()), kResultOk);
            assert_ne!(stream.getStreamSize(ptr::null_mut()), kResultOk);
            assert_ne!(stream.setStreamSize(i64::MAX), kResultOk);

            let mut byte = 0u8;
            stream.seek(i64::MAX, SEEK_SET as i32, ptr::null_mut());
            let result = stream.write((&raw mut byte).cast(), 1, ptr::null_mut());
            assert_ne!(result, kResultOk);
        }
        assert_eq!(stream.take_bytes(), b"x");
    }

    #[test]
    fn knows_and_changes_its_size() {
        let stream = MemoryStream::new(b"state".to_vec());
        let mut size = 0;
        // SAFETY: the pointer is to a local.
        unsafe {
            assert_eq!(stream.setStreamSize(3), kResultOk);
            assert_eq!(stream.getStreamSize(&mut size), kResultOk);
        }
        assert_eq!(size, 3);
        assert_eq!(stream.take_bytes(), b"sta");
    }
}
