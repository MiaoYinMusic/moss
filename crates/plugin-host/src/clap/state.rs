//! Stream CLAP plugin state.

use super::abi::*;
use crate::{HostError, PluginId, state::State, vst3::com::MemoryStream};
use std::ffi::c_void;
use std::ptr;

#[derive(Default)]
struct Writer {
    bytes: Vec<u8>,
    failed: bool,
}

extern "C" fn write(stream: *const OutputStream, data: *const c_void, size: u64) -> i64 {
    // SAFETY: save owns the writer and the plugin provides size readable bytes.
    unsafe {
        let Some(s) = stream.as_ref() else { return -1 };
        let Some(w) = s.context.cast::<Writer>().as_mut() else {
            return -1;
        };
        if size == 0 {
            return 0;
        }
        if data.is_null()
            || size > MemoryStream::MAX_SIZE - w.bytes.len() as u64
            || w.bytes.try_reserve(size as usize).is_err()
        {
            w.failed = true;
            return -1;
        }
        w.bytes
            .extend_from_slice(std::slice::from_raw_parts(data.cast(), size as usize));
        size as i64
    }
}

extern "C" fn read(stream: *const InputStream, data: *mut c_void, size: u64) -> i64 {
    // SAFETY: load owns the cursor. Copy at most the requested bytes.
    unsafe {
        let Some(s) = stream.as_ref() else { return -1 };
        let Some(input) = s.context.cast::<&[u8]>().as_mut() else {
            return -1;
        };
        let n = input.len().min(size as usize);
        if n == 0 {
            return 0;
        }
        if data.is_null() {
            return -1;
        }
        ptr::copy_nonoverlapping(input.as_ptr(), data.cast(), n);
        *input = &input[n..];
        n as i64
    }
}

pub fn save(p: &Plugin, id: PluginId) -> Result<Vec<u8>, HostError> {
    let mut w = Writer::default();
    if let Some(state) = p.state() {
        let stream = OutputStream {
            context: ptr::from_mut(&mut w).cast(),
            write: Some(write),
        };
        let save = state
            .save
            .ok_or(HostError::Unsupported("CLAP state writer"))?;
        // SAFETY: main thread. The stream and writer outlive this call.
        if !unsafe { save(p, &stream) } || w.failed {
            return Err(HostError::InvalidState("could not save CLAP state"));
        }
    }
    Ok(State::encode_clap(&w.bytes, &id.class))
}

pub fn load(p: &Plugin, id: PluginId, bytes: &[u8]) -> Result<(), HostError> {
    let mut input = State::decode_for(bytes, id)?.component;
    if input.len() as u64 > MemoryStream::MAX_SIZE {
        return Err(HostError::InvalidState("CLAP state too large"));
    }
    let is_empty = input.is_empty();
    if let Some(state) = p.state() {
        let stream = InputStream {
            context: ptr::from_mut(&mut input).cast(),
            read: Some(read),
        };
        let load = state
            .load
            .ok_or(HostError::Unsupported("CLAP state reader"))?;
        // SAFETY: main thread. The stream and input outlive this call.
        if unsafe { load(p, &stream) } {
            return Ok(());
        }
    }
    // JUCE's wrapper saves nothing for a plugin without settings and then
    // refuses to read that.
    if is_empty {
        return Ok(());
    }
    Err(HostError::InvalidState("could not load CLAP state"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streams_limit_writes_and_read_through_the_last_partial_chunk() {
        let mut writer = Writer::default();
        let s = OutputStream {
            context: ptr::from_mut(&mut writer).cast(),
            write: Some(write),
        };
        assert_eq!(write(&s, ptr::null(), 0), 0);
        assert_eq!(write(&s, b"abc".as_ptr().cast(), 3), 3);
        assert_eq!(write(&s, b"d".as_ptr().cast(), u64::MAX), -1);
        assert!(writer.failed);
        let mut input = writer.bytes.as_slice();
        let s = InputStream {
            context: ptr::from_mut(&mut input).cast(),
            read: Some(read),
        };
        let mut buf = [0u8; 4];
        assert_eq!(read(&s, ptr::null_mut(), 0), 0);
        assert_eq!(read(&s, buf.as_mut_ptr().cast(), 1), 1);
        assert_eq!(read(&s, buf[1..].as_mut_ptr().cast(), 3), 2);
        assert_eq!(read(&s, buf.as_mut_ptr().cast(), 1), 0);
        assert_eq!(&buf, b"abc\0");
    }

    #[test]
    fn no_extension_only_accepts_an_empty_state() {
        // SAFETY: the ABI uses nullable function pointers and raw pointers.
        let plugin: Plugin = unsafe { std::mem::zeroed() };
        let id = PluginId::clap("no.state");
        let bytes = save(&plugin, id).unwrap();
        load(&plugin, id, &bytes).unwrap();
        assert!(load(&plugin, id, &State::encode_clap(b"x", &id.class)).is_err());
    }
}
