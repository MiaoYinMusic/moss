//! The container in which a plugin's state is saved.
//!
//! ```text
//! magic    8 bytes   "MOSSVST3" or "MOSSAU  "
//! version  u32 LE    1
//! class id 16 bytes
//! component state    u64 LE length, then the bytes
//! controller state   u64 LE length, then the bytes; empty if there is none
//! ```

use crate::HostError;

const MAGIC: &[u8; 8] = b"MOSSVST3";
const AU_MAGIC: &[u8; 8] = b"MOSSAU  ";
const VERSION: u32 = 1;

/// Audio Units use only the component field, with a binary property list.
#[derive(Debug, PartialEq, Eq)]
pub struct State<'a> {
    pub component: &'a [u8],
    /// Empty if the controller has no state of its own, which is common.
    pub controller: &'a [u8],
}

impl<'a> State<'a> {
    pub fn encode(&self, class_id: &[u8; 16]) -> Vec<u8> {
        self.encode_with(MAGIC, class_id)
    }

    pub fn encode_au(component: &[u8], id: &[u8; 16]) -> Vec<u8> {
        State {
            component,
            controller: &[],
        }
        .encode_with(AU_MAGIC, id)
    }

    fn encode_with(&self, magic: &[u8; 8], class_id: &[u8; 16]) -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(magic);
        bytes.extend_from_slice(&VERSION.to_le_bytes());
        bytes.extend_from_slice(class_id);
        for blob in [self.component, self.controller] {
            bytes.extend_from_slice(&(blob.len() as u64).to_le_bytes());
            bytes.extend_from_slice(blob);
        }
        bytes
    }

    pub fn decode(bytes: &'a [u8], class_id: &[u8; 16]) -> Result<Self, HostError> {
        Self::decode_for(bytes, crate::PluginId::Vst3(*class_id))
    }

    pub fn decode_for(bytes: &'a [u8], id: crate::PluginId) -> Result<Self, HostError> {
        let (magic, class_id) = match &id {
            crate::PluginId::Vst3(id) => (MAGIC, id),
            crate::PluginId::AudioUnit(id) => (AU_MAGIC, id),
        };
        let mut rest = bytes;
        if take(&mut rest, magic.len())? != magic {
            return Err(HostError::InvalidState("not a plugin state"));
        }
        if take(&mut rest, 4)? != VERSION.to_le_bytes() {
            return Err(HostError::InvalidState("unknown version"));
        }
        if take(&mut rest, class_id.len())? != class_id {
            return Err(HostError::InvalidState("belongs to another plugin"));
        }
        let state = State {
            component: take_blob(&mut rest)?,
            controller: take_blob(&mut rest)?,
        };
        if magic == AU_MAGIC
            && (!state.controller.is_empty() || !state.component.starts_with(b"bplist00"))
        {
            return Err(HostError::InvalidState(
                "expected a binary Audio Unit property list",
            ));
        }
        if !rest.is_empty() {
            return Err(HostError::InvalidState("unexpected data at the end"));
        }
        Ok(state)
    }
}

fn take<'a>(rest: &mut &'a [u8], count: usize) -> Result<&'a [u8], HostError> {
    rest.split_off(..count)
        .ok_or(HostError::InvalidState("incomplete"))
}

fn take_blob<'a>(rest: &mut &'a [u8]) -> Result<&'a [u8], HostError> {
    let (length, blob) = rest
        .split_first_chunk()
        .ok_or(HostError::InvalidState("incomplete"))?;
    *rest = blob;
    // A length that does not fit in memory is certainly beyond the end.
    let length = usize::try_from(u64::from_le_bytes(*length)).unwrap_or(usize::MAX);
    take(rest, length)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: [u8; 16] = *b"0123456789abcdef";
    const STATE: State<'static> = State {
        component: b"component",
        controller: b"controller",
    };

    #[test]
    fn round_trips() {
        assert_eq!(State::decode(&STATE.encode(&ID), &ID).unwrap(), STATE);
        let empty = State {
            component: &[],
            controller: &[],
        };
        assert_eq!(State::decode(&empty.encode(&ID), &ID).unwrap(), empty);
    }

    #[test]
    fn audio_unit_settings_check_both_class_and_format() {
        use crate::PluginId::AudioUnit;
        let bytes = State::encode_au(b"bplist00payload", &ID);
        assert_eq!(
            State::decode_for(&bytes, AudioUnit(ID)).unwrap().component,
            b"bplist00payload"
        );
        assert!(State::decode_for(&bytes, AudioUnit([0; 16])).is_err());
        assert!(State::decode(&bytes, &ID).is_err());
        assert!(State::decode_for(&STATE.encode(&ID), AudioUnit(ID)).is_err());
        assert!(State::decode_for(&State::encode_au(b"", &ID), AudioUnit(ID)).is_err());
    }

    #[test]
    fn rejects_anything_truncated_or_extended() {
        let mut bytes = STATE.encode(&ID);
        for end in 0..bytes.len() {
            assert!(State::decode(&bytes[..end], &ID).is_err(), "{end}");
        }
        bytes.push(0);
        assert!(State::decode(&bytes, &ID).is_err());
    }

    #[test]
    fn rejects_foreign_headers() {
        let bytes = STATE.encode(&ID);
        assert!(State::decode(&bytes, &[0; 16]).is_err());
        for position in [0, MAGIC.len()] {
            let mut damaged = bytes.clone();
            damaged[position] ^= 0xff;
            assert!(State::decode(&damaged, &ID).is_err());
        }
    }

    #[test]
    fn rejects_impossible_lengths() {
        let length_at = MAGIC.len() + 4 + ID.len();
        for length in [10, u64::from(u32::MAX), u64::MAX] {
            let mut bytes = STATE.encode(&ID);
            bytes[length_at..length_at + 8].copy_from_slice(&length.to_le_bytes());
            assert!(State::decode(&bytes, &ID).is_err(), "{length}");
        }
    }
}
