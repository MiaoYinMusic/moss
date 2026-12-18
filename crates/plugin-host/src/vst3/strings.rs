//! Conversions for the fixed-size text fields of VST3 structs.
//!
//! Plugins fill these fields, so neither a terminator nor valid text is
//! guaranteed.

use std::ffi::c_char;

pub fn from_chars(field: &[c_char]) -> String {
    let bytes: Vec<u8> = field
        .iter()
        .take_while(|c| **c != 0)
        .map(|c| *c as u8)
        .collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

pub fn from_utf16(field: &[u16]) -> String {
    let end = field.iter().position(|c| *c == 0).unwrap_or(field.len());
    String::from_utf16_lossy(&field[..end])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stops_at_the_terminator_or_the_end() {
        assert_eq!(from_chars(&b"ab\0c".map(|b| b as c_char)), "ab");
        assert_eq!(from_chars(&b"ab".map(|b| b as c_char)), "ab");
        assert_eq!(from_utf16(&[0x97f3, 0, 0x61]), "音");
        assert_eq!(from_utf16(&[0x61, 0x62]), "ab");
    }

    #[test]
    fn invalid_text_is_replaced() {
        assert_eq!(from_chars(&[0xffu8 as c_char]), "\u{fffd}");
        assert_eq!(from_utf16(&[0xd800]), "\u{fffd}");
    }
}
