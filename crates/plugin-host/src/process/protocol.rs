//! The messages on the socket between the app and a plugin process.
//!
//! A message is a tag byte, a `u64` length in little-endian order, and that many
//! bytes. The app sends requests. The plugin process answers each with one reply,
//! in the same order, so messages need no numbers.

use std::ffi::OsStr;
use std::io::{self, Read, Write};
use std::os::unix::ffi::OsStrExt;

use crate::vst3::com::MemoryStream;
use crate::{AudioConfig, Format, MAX_PARAMETERS, ParameterInfo, PluginId, PluginInfo};

const MAX_TEXT: usize = 128 * 3;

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
    Parameters,
    Values(Vec<u32>),
    TextOf(u32, f64),
    ValueOf(u32, String),
    SetParameter(u32, f64),
}

/// The result, which is empty for most requests, or why it did not work.
pub type Reply = Result<Vec<u8>, String>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReplyLength {
    Exact(u64),
    AtMost(u64),
}

impl ReplyLength {
    fn accepts(self, length: u64) -> bool {
        match self {
            Self::Exact(size) => length == size,
            Self::AtMost(limit) => length <= limit,
        }
    }
}

impl Request {
    pub fn reply_limit(&self) -> ReplyLength {
        use ReplyLength::{AtMost, Exact};
        match self {
            Self::Parameters => AtMost((MAX_PARAMETERS * (17 + 4 * (2 + MAX_TEXT))) as u64),
            Self::Values(ids) => Exact(ids.len() as u64 * 8),
            Self::TextOf(..) => AtMost(MAX_TEXT as u64),
            Self::ValueOf(..) => Exact(8),
            Self::SaveState => AtMost(MAX_STATE),
            Self::Load(..) => AtMost(16 * 513),
            Self::SetParameter(..) | Self::OpenEditor | Self::CloseEditor | Self::LoadState(_) => {
                Exact(0)
            }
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
            Request::Parameters => write_message(to, 6, &[]),
            Request::Values(ids) => {
                let body: Vec<_> = ids.iter().flat_map(|id| id.to_le_bytes()).collect();
                write_message(to, 7, &body)
            }
            Request::TextOf(id, value) | Request::SetParameter(id, value) => {
                let tag = if matches!(self, Request::TextOf(..)) {
                    8
                } else {
                    10
                };
                let mut body = id.to_le_bytes().to_vec();
                body.extend_from_slice(&value.to_le_bytes());
                write_message(to, tag, &body)
            }
            Request::ValueOf(id, text) => {
                let mut body = id.to_le_bytes().to_vec();
                body.extend_from_slice(text.as_bytes());
                write_message(to, 9, &body)
            }
        }
    }

    pub fn read(from: &mut impl Read) -> io::Result<Self> {
        let (tag, length) = read_header(from)?;
        // Reject impossible headers before waiting for a body that may never come.
        match tag {
            // Sample rate, block size, format, class and six field lengths.
            0 | 5 if length >= 8 + 4 + 1 + 16 + 6 * 8 => {}
            1..=3 | 6 if length == 0 => {}
            4 if length <= MAX_STATE => {}
            7 if length.is_multiple_of(4) && length <= (4 * MAX_PARAMETERS) as u64 => {}
            8 | 10 if length == 12 => {}
            9 if (4..=4 + MAX_TEXT as u64).contains(&length) => {}
            _ => return Err(damaged()),
        }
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
            6 => Request::Parameters,
            7 => Request::Values(
                body.as_chunks()
                    .0
                    .iter()
                    .copied()
                    .map(u32::from_le_bytes)
                    .collect(),
            ),
            8 | 10 => {
                let (id, rest) = body.split_first_chunk().ok_or_else(damaged)?;
                let id = u32::from_le_bytes(*id);
                let value = decode_value(rest).ok_or_else(damaged)?;
                if tag == 8 {
                    Request::TextOf(id, value)
                } else {
                    Request::SetParameter(id, value)
                }
            }
            9 => {
                let (id, rest) = body.split_first_chunk().ok_or_else(damaged)?;
                Request::ValueOf(
                    u32::from_le_bytes(*id),
                    String::from_utf8(rest.to_vec()).map_err(|_| damaged())?,
                )
            }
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

pub fn read_reply(
    from: &mut impl Read,
    limit: impl FnOnce() -> Option<ReplyLength>,
) -> io::Result<Reply> {
    let (tag, length) = read_header(from)?;
    // The request may have arrived while we waited for the header.
    let limit = limit().ok_or_else(damaged)?;
    match tag {
        0 if limit.accepts(length) => Ok(Ok(read_body(from, length)?)),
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
    body.push(match info.id.format {
        Format::Vst3 => 0,
        Format::AudioUnit => 1,
        Format::Clap => 2,
    });
    body.extend_from_slice(&info.id.class);
    for field in [
        info.path.as_os_str().as_bytes(),
        info.clap_id.as_bytes(),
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
    let format = match *body.split_off_first()? {
        0 => Format::Vst3,
        1 => Format::AudioUnit,
        2 => Format::Clap,
        _ => return None,
    };
    let class = *body.split_off(..16)?.as_array()?;
    let mut field = || {
        let length = u64::from_le_bytes(*body.split_off(..8)?.as_array()?);
        body.split_off(..usize::try_from(length).ok()?)
    };
    let path = OsStr::from_bytes(field()?).into();
    let mut text = || String::from_utf8(field()?.to_vec()).ok();
    let info = PluginInfo {
        path,
        id: PluginId { format, class },
        clap_id: text()?,
        name: text()?,
        vendor: text()?,
        version: text()?,
        categories: text()?,
    };
    Some((info, config))
}

pub fn decode_value(bytes: &[u8]) -> Option<f64> {
    let value = f64::from_le_bytes(*bytes.as_array()?);
    (0.0..=1.0).contains(&value).then_some(value)
}

pub fn encode_parameters(catalog: &crate::parameters::Catalog) -> Vec<u8> {
    let mut out = Vec::new();
    for p in &catalog.parameters {
        out.extend_from_slice(&p.id.to_le_bytes());
        out.extend_from_slice(&p.step_count.to_le_bytes());
        out.extend_from_slice(&p.default_normalized.to_le_bytes());
        out.push(
            p.can_automate as u8
                | (p.is_read_only as u8) << 1
                | (p.is_hidden as u8) << 2
                | (p.is_list as u8) << 3
                | (p.is_bypass as u8) << 4
                | (catalog.helpers.contains(&p.id) as u8) << 5,
        );
        for field in [&p.group, &p.title, &p.short_title, &p.units] {
            out.extend_from_slice(&(field.len() as u16).to_le_bytes());
            out.extend_from_slice(field.as_bytes());
        }
    }
    out
}

pub fn decode_parameters(body: &[u8]) -> Option<Vec<ParameterInfo>> {
    decode_catalog(body).map(|(parameters, _)| parameters)
}

pub fn decode_catalog(
    mut body: &[u8],
) -> Option<(Vec<ParameterInfo>, std::collections::HashSet<u32>)> {
    let mut helpers = std::collections::HashSet::new();
    let mut parameters = Vec::new();
    while !body.is_empty() {
        if parameters.len() == MAX_PARAMETERS {
            return None;
        }
        let id = u32::from_le_bytes(*body.split_off(..4)?.as_array()?);
        let step_count = u32::from_le_bytes(*body.split_off(..4)?.as_array()?);
        let default_normalized = decode_value(body.split_off(..8)?)?;
        let flags = *body.split_off_first()?;
        if flags & 32 != 0 {
            helpers.insert(id);
        }
        let mut text = || {
            let len = u16::from_le_bytes(*body.split_off(..2)?.as_array()?) as usize;
            if len > MAX_TEXT {
                return None;
            }
            String::from_utf8(body.split_off(..len)?.to_vec()).ok()
        };
        parameters.push(ParameterInfo {
            id,
            step_count,
            default_normalized,
            group: text()?,
            title: text()?,
            short_title: text()?,
            units: text()?,
            can_automate: flags & 1 != 0,
            is_read_only: flags & 2 != 0,
            is_hidden: flags & 4 != 0,
            is_list: flags & 8 != 0,
            is_bypass: flags & 16 != 0,
        });
    }
    Some((parameters, helpers))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info() -> PluginInfo {
        PluginInfo {
            path: OsStr::from_bytes(b"/not \xff text.vst3").into(),
            id: [7; 16].into(),
            clap_id: String::new(),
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
            Request::Parameters,
            Request::Values(vec![0, u32::MAX]),
            Request::TextOf(4, 0.5),
            Request::ValueOf(1, "−6 dB".into()),
            Request::SetParameter(2, 0.25),
        ] {
            let received = Request::read(&mut &send(&request)[..]).unwrap();
            assert_eq!(format!("{received:?}"), format!("{request:?}"));
        }
    }

    #[test]
    fn refuses_impossible_request_lengths_without_waiting_for_a_body() {
        for (tag, len) in [
            (0, 67u64),
            (1, 1),
            (2, 2),
            (3, 1),
            (4, MAX_STATE + 1),
            (6, 1),
            (7, 3),
            (8, 11),
            (9, 3),
            (9, 389),
            (10, 13),
            (11, 8),
        ] {
            let mut header = vec![tag];
            header.extend_from_slice(&len.to_le_bytes());
            let error = Request::read(&mut header.as_slice()).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidData, "tag {tag}");
        }
    }

    #[test]
    fn helper_flags_survive_the_parameter_reply() {
        let mut body = vec![0; 25];
        body[16] = 32;
        let (params, helpers) = decode_catalog(&body).unwrap();
        assert!(helpers.contains(&params[0].id));
        let mut catalog = crate::parameters::Catalog::from_parameters(params);
        catalog.helpers = helpers;
        assert_eq!(encode_parameters(&catalog), body);
    }

    #[test]
    fn rejects_damaged_parameter_replies() {
        assert_eq!(decode_value(&f64::NAN.to_le_bytes()), None);
        assert_eq!(decode_value(&1.1f64.to_le_bytes()), None);
        let mut body = vec![0; 17];
        body.extend_from_slice(&[1, 0, b'a', 1, 0, b'b', 0, 0, 0, 0]);
        let decoded = &decode_parameters(&body).unwrap()[0];
        assert_eq!((&*decoded.group, &*decoded.title), ("a", "b"));
        for end in 1..body.len() {
            assert!(decode_parameters(&body[..end]).is_none());
        }
        body[19] = 0xff;
        assert!(decode_parameters(&body).is_none());
        body[17] = 0xff;
        body[18] = 0xff;
        assert!(decode_parameters(&body).is_none());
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
        assert_eq!(save, Some(ReplyLength::AtMost((2u64 << 30) + 44)));
        for (limit, tag, length) in [
            (save, 0, MAX_STATE + 1),
            (save, 1, 65_537),
            (save, 9, 1),
            (Some(Request::ValueOf(7, String::new()).reply_limit()), 0, 7),
            (Some(Request::Values(vec![1, 2]).reply_limit()), 0, 8),
            (Some(load.reply_limit()), 0, 16 * 513 + 1),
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
                read_reply(&mut &bytes[..], || Some(ReplyLength::AtMost(MAX_STATE))).unwrap(),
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
        let limit = || Some(Request::SaveState.reply_limit());
        assert!(read_reply(&mut &[9, 0, 0, 0, 0, 0, 0, 0, 0][..], limit).is_err());
        // An absurd length must not reserve memory.
        assert!(read_reply(&mut &[0xff; 20][..], limit).is_err());
        assert!(
            read_reply(
                &mut &[0, 255, 255, 255, 255, 255, 255, 255, 255, 1][..],
                limit
            )
            .is_err()
        );
    }
}
