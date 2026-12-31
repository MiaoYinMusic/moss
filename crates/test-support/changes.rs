//! The bytes of a change that a sharing server can read, for tests that need no real one.

/// A change with this name that writes nothing.
pub fn empty_change(id: [u8; 16]) -> Vec<u8> {
    let id = u128::from_be_bytes(id);
    let id = ((id >> 64) as u64, id as u64);
    let nobody = (0_u64, 0_u64);
    let none: &[u8] = &[];
    let change = (id, nobody, None::<u8>, 0_u8, none, "", 0_u64, none);
    postcard::to_extend(&change, vec![1]).unwrap()
}

/// The same, and behind it stands `filler`, up to `length`. Every Moss leaves alone what stands
/// there.
pub fn change_bytes(id: [u8; 16], filler: u8, length: usize) -> Vec<u8> {
    let mut bytes = empty_change(id);
    assert!(
        bytes.len() <= length,
        "a change needs {} bytes",
        bytes.len()
    );
    bytes.resize(length, filler);
    bytes
}
