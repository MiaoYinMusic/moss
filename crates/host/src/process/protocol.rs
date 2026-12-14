//! The messages on the socket between the app and a plugin process.
//!
//! A message is a tag byte, a `u64` length in little-endian order, and that many
//! bytes. The app sends requests. The plugin process answers each with one reply,
//! in the same order, so messages need no numbers.

use std::ffi::OsStr;
use std::io::{self, Read, Write};
use std::os::unix::ffi::OsStrExt;

use crate::com::MemoryStream;
use crate::{AudioConfig, PluginInfo};

// A component and a controller, plus the header and both lengths.
const MAX_STATE: u64 = 2 * MemoryStream::MAX_SIZE + 8 + 4 + 16 + 2 * 8;
const MAX_ERROR: u64 = 64 * 1024;

#[derive(Debug)]
pub enum Request {
    /// The first request, and only once. The flag selects offline processing.
    Load(PluginInfo, AudioConfig, bool),
    OpenEditor,
    CloseEditor,
    /// The reply is the state.
    SaveState,
    LoadState(Vec<u8>),
}

/// The result, which is empty for most requests, or why it did not work.
pub type Reply = Result<Vec<u8>, String>;

impl Request {
    pub fn reply_limit(&self) -> u64 {
        match self {
            Self::Load(..) => 0,
            Self::SaveState => MAX_STATE,
            Self::OpenEditor | Self::CloseEditor | Self::LoadState(_) => 0,
        }
    }

    pub fn write(&self, to: &mut impl Write) -> io::Result<()> {
        match self {
            Request::Load(info, config, offline) => {
                write_message(to, if *offline { 5 } else { 0 }, &encode_load(info, config))
            }
            Request::OpenEditor => write_message(to, 1, &[]),
            Request::CloseEditor => write_message(to, 2, &[]),
            Request::SaveState => write_message(to, 3, &[]),
            Request::LoadState(state) => write_message(to, 4, state),
        }
    }

    pub fn read(from: &mut impl Read) -> io::Result<Self> {
        let (tag, length) = read_header(from)?;
        let body = read_body(from, length)?;
        Ok(match tag {
            0 | 5 => {
                let (info, config) = decode_load(&body).ok_or_else(damaged)?;
                Request::Load(info, config, tag == 5)
            }
            1 => Request::OpenEditor,
            2 => Request::CloseEditor,
            3 => Request::SaveState,
            4 => Request::LoadState(body),
            _ => return Err(damaged()),
        })
    }
}

pub fn write_reply(reply: &Reply, to: &mut impl Write) -> io::Result<()> {
    match reply {
        Ok(result) => write_message(to, 0, result),
        Err(why) => write_message(to, 1, why.as_bytes()),
    }
}

pub fn read_reply(from: &mut impl Read, limit: impl FnOnce() -> Option<u64>) -> io::Result<Reply> {
    let (tag, length) = read_header(from)?;
    // The request may have arrived while we waited for the header.
    let limit = limit().ok_or_else(damaged)?;
    match tag {
        0 if length <= limit => Ok(Ok(read_body(from, length)?)),
        1 if length <= MAX_ERROR => {
            let body = read_body(from, length)?;
            Ok(Err(String::from_utf8_lossy(&body).into_owned()))
        }
        _ => Err(damaged()),
    }
}

fn damaged() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "damaged message")
}

fn write_message(to: &mut impl Write, tag: u8, body: &[u8]) -> io::Result<()> {
    let mut head = [0; 9];
    head[0] = tag;
    head[1..].copy_from_slice(&(body.len() as u64).to_le_bytes());
    to.write_all(&head)?;
    to.write_all(body)
}

fn read_header(from: &mut impl Read) -> io::Result<(u8, u64)> {
    let mut head = [0; 9];
    from.read_exact(&mut head)?;
    let [tag, length @ ..] = head;
    Ok((tag, u64::from_le_bytes(length)))
}

fn read_body(from: &mut impl Read, length: u64) -> io::Result<Vec<u8>> {
    // Memory is only taken for what really arrives, whatever the length says.
    let mut body = Vec::new();
    from.take(length).read_to_end(&mut body)?;
    if body.len() as u64 != length {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(body)
}

fn encode_load(info: &PluginInfo, config: &AudioConfig) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(&config.sample_rate.to_le_bytes());
    body.extend_from_slice(&config.buffer_frames.to_le_bytes());
    body.extend_from_slice(&info.class_id);
    for field in [
        info.path.as_os_str().as_bytes(),
        info.name.as_bytes(),
        info.vendor.as_bytes(),
        info.version.as_bytes(),
        info.categories.as_bytes(),
    ] {
        body.extend_from_slice(&(field.len() as u64).to_le_bytes());
        body.extend_from_slice(field);
    }
    body
}

fn decode_load(mut body: &[u8]) -> Option<(PluginInfo, AudioConfig)> {
    let config = AudioConfig {
        sample_rate: f64::from_le_bytes(*body.split_off(..8)?.as_array()?),
        buffer_frames: u32::from_le_bytes(*body.split_off(..4)?.as_array()?),
    };
    let class_id = *body.split_off(..16)?.as_array()?;
    let mut field = || {
        let length = u64::from_le_bytes(*body.split_off(..8)?.as_array()?);
        body.split_off(..usize::try_from(length).ok()?)
    };
    let path = OsStr::from_bytes(field()?).into();
    let mut text = || String::from_utf8(field()?.to_vec()).ok();
    let info = PluginInfo {
        path,
        class_id,
        name: text()?,
        vendor: text()?,
        version: text()?,
        categories: text()?,
    };
    Some((info, config))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info() -> PluginInfo {
        PluginInfo {
            path: OsStr::from_bytes(b"/not \xff text.vst3").into(),
            class_id: [7; 16],
            name: "Überhall 音源".into(),
            vendor: String::new(),
            version: "1.0".into(),
            categories: "Fx|Delay".into(),
        }
    }

    fn send(request: &Request) -> Vec<u8> {
        let mut bytes = Vec::new();
        request.write(&mut bytes).unwrap();
        bytes
    }

    #[test]
    fn requests_round_trip() {
        let config = AudioConfig {
            sample_rate: 44_100.0,
            buffer_frames: 256,
        };
        let bytes = send(&Request::Load(info(), config, false));
        let Request::Load(received, config, false) = Request::read(&mut &bytes[..]).unwrap() else {
            panic!("another request");
        };
        assert_eq!(received, info());
        assert_eq!((config.sample_rate, config.buffer_frames), (44_100.0, 256));

        for request in [
            Request::Load(info(), config, true),
            Request::OpenEditor,
            Request::CloseEditor,
            Request::SaveState,
            Request::LoadState(b"state".into()),
        ] {
            let received = Request::read(&mut &send(&request)[..]).unwrap();
            assert_eq!(format!("{received:?}"), format!("{request:?}"));
        }
    }

    #[test]
    fn bad_replies_are_rejected_before_the_body() {
        let load = Request::Load(
            info(),
            AudioConfig {
                sample_rate: 48_000.0,
                buffer_frames: 32,
            },
            false,
        );
        let save = Some(Request::SaveState.reply_limit());
        assert_eq!(save, Some((2u64 << 30) + 44));
        for (limit, tag, length) in [
            (save, 0, MAX_STATE + 1),
            (save, 1, 65_537),
            (save, 9, 1),
            (Some(load.reply_limit()), 0, 1),
            (Some(Request::CloseEditor.reply_limit()), 0, 1),
            (None, 0, 1),
            (None, 1, 1),
        ] {
            let mut bytes = vec![tag];
            bytes.extend_from_slice(&length.to_le_bytes());
            bytes.push(42);
            let mut input = &bytes[..];
            assert!(read_reply(&mut input, || limit).is_err());
            assert_eq!(input, [42]);
        }
    }

    #[test]
    fn replies_round_trip() {
        for reply in [Ok(vec![]), Ok(vec![1, 2]), Err("no editor".to_owned())] {
            let mut bytes = Vec::new();
            write_reply(&reply, &mut bytes).unwrap();
            assert_eq!(
                read_reply(&mut &bytes[..], || Some(MAX_STATE)).unwrap(),
                reply
            );
        }
    }

    #[test]
    fn incomplete_and_damaged_messages_are_errors() {
        let config = AudioConfig {
            sample_rate: 1.0,
            buffer_frames: 1,
        };
        let bytes = send(&Request::Load(info(), config, false));
        for end in 0..bytes.len() {
            assert!(Request::read(&mut &bytes[..end]).is_err(), "{end}");
        }
        let body = encode_load(&info(), &config);
        for end in 0..body.len() {
            assert!(decode_load(&body[..end]).is_none(), "{end}");
        }
        assert!(read_reply(&mut &[9, 0, 0, 0, 0, 0, 0, 0, 0][..], || Some(MAX_STATE)).is_err());
        // An absurd length must not reserve memory.
        assert!(read_reply(&mut &[0xff; 20][..], || Some(MAX_STATE)).is_err());
        assert!(
            read_reply(
                &mut &[0, 255, 255, 255, 255, 255, 255, 255, 255, 1][..],
                || Some(MAX_STATE)
            )
            .is_err()
        );
    }
}
