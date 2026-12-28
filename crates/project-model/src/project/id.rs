//! Identities. Nothing outside this crate refers to anything by position.

use std::fmt;
use std::path::Path;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use ulid::Ulid;

/// Identity of anything in a project.
///
/// Every time a project is opened, a random session number is drawn, and the
/// session counts the objects that it creates. So two computers can both create
/// objects without asking each other, and the same session gives the same ids.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ObjectId {
    pub(crate) session: u64,
    pub(crate) number: u64,
}

impl ObjectId {
    /// The project itself: its name and its tempo.
    pub(crate) const PROJECT: Self = Self::from_raw(0);

    /// Two people who change a signature at the same tick must write to
    /// the same place, so these ids follow from the time.
    const SIGNATURES: u64 = u64::MAX;

    /// So must two people who record over the same region at the same time, or
    /// only one of them would be heard. See [`Self::folder_of`].
    const TAKE_FOLDERS: u64 = u64::MAX - 1;
    const ORIGINAL_TAKES: u64 = u64::MAX - 2;

    /// What every project has, and nobody creates.
    const FIXED: u64 = u64::MAX - 3;

    const PITCHES: u64 = u64::MAX - 4;

    /// And two people who split or join the same region at the same time, or the same
    /// half would be there twice. See [`Self::same_edit`].
    const SAME_EDITS: u64 = u64::MAX - 5;

    pub(crate) fn signature_at(tick: crate::Ticks) -> Self {
        Self {
            session: Self::SIGNATURES,
            number: tick as u64,
        }
    }

    /// The opposite of [`Self::signature_at`].
    pub(crate) fn as_signature(self) -> Option<crate::Ticks> {
        (self.session == Self::SIGNATURES).then_some(self.number as crate::Ticks)
    }

    /// The take folder that a region becomes. `since` is the change that made an
    /// ordinary region of it, if it has had takes before.
    pub(crate) fn folder_of(clip: Self, since: ChangeId) -> Self {
        let parts = [clip.session, clip.number, since.time, since.session];
        Self::derived(Self::TAKE_FOLDERS, parts)
    }

    /// A note can be edited independently on two computers before either has seen
    /// its birth.
    pub(crate) fn pitch(source: crate::SourceId, from: u64) -> Self {
        let parts = [source.0.session, source.0.number, from];
        Self::derived(Self::PITCHES, parts)
    }

    /// What an edit makes of `parents`. `what` says which edit, and where it cut, and
    /// `again` how often that has been undone. It does not change the order of the numbers,
    /// because regions at the same place are sorted by them.
    pub(crate) fn same_edit(parents: &[Self], what: &[u64], again: u64) -> Self {
        let parents = parents.iter().flat_map(|id| [id.session, id.number]);
        let first = Self::derived(Self::SAME_EDITS, parents.chain(what.iter().copied()));
        Self {
            number: (first.number & !0xfff).wrapping_add(again),
            ..first
        }
    }

    /// Whether both are what [`Self::same_edit`] makes of the same, however often that has
    /// been undone.
    pub(crate) fn first_of_same_edit(self) -> Self {
        Self {
            number: self.number & !0xfff,
            ..self
        }
    }

    pub(crate) fn is_of_same_edit(self) -> bool {
        self.session == Self::SAME_EDITS
    }

    fn derived(session: u64, parts: impl IntoIterator<Item = u64>) -> Self {
        // FNV-1a. It must be the same in every version of Moss.
        let bytes = parts.into_iter().flat_map(u64::to_le_bytes);
        let number = bytes.fold(0xcbf2_9ce4_8422_2325, |hash: u64, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
        });
        Self { session, number }
    }

    /// The take in such a folder that the region had before.
    pub(crate) fn original_take(folder: Self) -> Self {
        Self {
            session: Self::ORIGINAL_TAKES,
            number: folder.number,
        }
    }

    /// The same region can have different notes on two computers.
    pub(crate) fn original_notes(folder: Self, source: Self) -> Self {
        let parts = [folder.session, folder.number, source.session, source.number];
        Self::derived(Self::ORIGINAL_TAKES, parts)
    }

    pub(crate) fn is_original_take(self) -> bool {
        self.session == Self::ORIGINAL_TAKES
    }

    pub const fn from_raw(raw: u128) -> Self {
        Self {
            session: (raw >> 64) as u64,
            number: raw as u64,
        }
    }

    pub const fn raw(self) -> u128 {
        (self.session as u128) << 64 | self.number as u128
    }
}

impl fmt::Debug for ObjectId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:x}:{}", self.session, self.number)
    }
}

/// Random bits for a session number. Zero and the largest six numbers have a
/// meaning of their own. It is in the middle half of all numbers: there is room above, see
/// [`RecordingId::sessions`], and those of 0.2.13, which can be anywhere, are as often greater
/// as smaller.
pub(crate) fn random_session() -> u64 {
    (Ulid::generate().random() as u64 >> 1) + (1 << 62)
}

/// A recording, by the name of its safety copy. Everything that it creates in a project has
/// these bits in its session. So whoever finds the copy after a power cut can tell whether the
/// recording is in the project already: both are in the same record of the log.
#[derive(Clone, Copy)]
pub(crate) struct RecordingId(u64);

impl RecordingId {
    const BITS: u32 = 48;
    const MASK: u64 = (1 << Self::BITS) - 1;

    pub fn of(safety_copy: &Path) -> Self {
        let name = safety_copy.file_name().unwrap_or_default();
        let hash = Sha256::digest(name.as_encoded_bytes());
        let bits = hash
            .iter()
            .take(8)
            .fold(0, |bits, byte| bits << 8 | u64::from(*byte));
        Self(bits & Self::MASK)
    }

    pub fn has_created(self, id: ObjectId) -> bool {
        id.session & Self::MASK == self.0
    }

    /// The session of the objects that it creates, and that of those after it. Both are greater
    /// than `now`, because of two controllers at the same tick the greater id counts. `is_used`
    /// tells whether the song has objects of a session already: the same recording can come once
    /// more after an undo. `None` after some 8,000 recordings in one session.
    pub fn sessions(self, now: u64, is_used: impl Fn(u64) -> bool) -> Option<[u64; 2]> {
        let session = |count, bits| count << Self::BITS | bits & Self::MASK;
        // All ones are for the ids that have a meaning of their own.
        let last = (u64::MAX >> Self::BITS) - 2;
        let mut counts = (now >> Self::BITS) + 1..=last;
        let count = counts.find(|count| !is_used(session(*count, self.0)))?;
        Some([session(count, self.0), session(count + 1, now)])
    }
}

macro_rules! entity_id {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        pub struct $name(pub(crate) ObjectId);

        impl $name {
            /// A reproducible id, for synthetic projects and tests.
            pub const fn from_raw(raw: u128) -> Self {
                Self(ObjectId::from_raw(raw))
            }

            pub const fn raw(self) -> u128 {
                self.0.raw()
            }
        }

        impl From<$name> for ObjectId {
            fn from(id: $name) -> Self {
                id.0
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, concat!(stringify!($name), "({:?})"), self.0)
            }
        }
    };
}

entity_id!(ChordId);
entity_id!(MarkerId);
entity_id!(SongSectionId);
entity_id!(
    /// Stable identity of a track.
    TrackId
);
impl TrackId {
    /// The main output, "Stereo Out". Every project has it.
    pub const OUTPUT: Self = Self(ObjectId {
        session: ObjectId::FIXED,
        number: 0,
    });
}

entity_id!(
    /// Stable identity of a plug-in slot.
    SlotId
);
entity_id!(ZoneId);
entity_id!(
    /// Stable identity of a send.
    SendId
);
entity_id!(
    /// Stable identity of a point on a curve of automation.
    PointId
);
entity_id!(
    /// Stable identity of a source: the notes or the recording that clips show.
    SourceId
);
entity_id!(
    /// Stable identity of a clip. It survives moves between tracks.
    ClipId
);
entity_id!(
    /// Stable identity of a note.
    NoteId
);
entity_id!(
    /// Stable identity of a controller event.
    ControlId
);
entity_id!(
    /// Stable identity of a flex marker.
    FlexId
);
entity_id!(
    /// Stable identity of a take folder. Copies of its region share it.
    TakeFolderId
);
entity_id!(
    /// Stable identity of a take.
    TakeId
);
entity_id!(
    /// Stable identity of a comp.
    CompId
);
entity_id!(
    /// Stable identity of a rendered version.
    VersionId
);
entity_id!(
    /// Stable identity of a print: a file of a part of a track behind some effects.
    PrintId
);
entity_id!(
    /// Stable identity of a person, the same on all their computers.
    PersonId
);

impl PersonId {
    pub fn generate() -> Self {
        Self::from_raw(Ulid::generate().0)
    }

    /// As `moss-sharing` wants it.
    pub fn to_bytes(self) -> [u8; 16] {
        self.raw().to_be_bytes()
    }

    pub fn from_bytes(bytes: [u8; 16]) -> Self {
        Self::from_raw(u128::from_be_bytes(bytes))
    }
}

/// Identity of a [`Change`](crate::Change), and at the same time the moment at
/// which it was made. Where two changes wrote the same value, the greater one
/// wins: the later time, then the greater session number.
#[derive(Clone, Copy, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ChangeId {
    /// Milliseconds since 1970 in the upper 48 bits, below them a counter.
    pub(crate) time: u64,
    pub(crate) session: u64,
}

impl ChangeId {
    /// Older than every change. Marks a value that nobody wrote.
    pub(crate) const NOBODY: Self = Self {
        time: 0,
        session: 0,
    };

    /// How many session numbers behind a change belong to what takes it back. They are
    /// random numbers, so nobody else has one of these at the same moment.
    const BEHIND: u64 = 1 << 32;

    /// An id for what takes this change back. It wins over this change, and whatever
    /// wins over this change wins over it. `nth` is greater than that of those that are there
    /// already, or 0 for the first one.
    /// `session` is that of the author, who may do it twice, with a restored backup.
    pub(crate) fn behind(self, nth: u64, session: u64) -> Option<Self> {
        let by = (nth + 1) << 20 | session & 0xf_ffff;
        let session = self.session.checked_add(by).filter(|_| by < Self::BEHIND)?;
        Some(Self { session, ..self })
    }

    pub(crate) fn is_behind(self, other: Self) -> bool {
        self.nth_behind(other).is_some()
    }

    /// Which one of those this is, see [`Self::behind`].
    pub(crate) fn nth_behind(self, other: Self) -> Option<u64> {
        let by = self.session.wrapping_sub(other.session);
        let is_behind = self.time == other.time && (1..Self::BEHIND).contains(&by);
        is_behind.then(|| (by >> 20).saturating_sub(1))
    }

    /// When it was made, in milliseconds since 1970, by a clock that the server
    /// has corrected.
    pub fn unix_ms(self) -> u64 {
        self.time >> 16
    }

    /// As `moss-sharing` wants it.
    pub fn to_bytes(self) -> [u8; 16] {
        (u128::from(self.time) << 64 | u128::from(self.session)).to_be_bytes()
    }

    pub fn from_bytes(bytes: [u8; 16]) -> Self {
        let raw = u128::from_be_bytes(bytes);
        Self {
            time: (raw >> 64) as u64,
            session: raw as u64,
        }
    }
}

impl fmt::Debug for ChangeId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (ms, count) = (self.unix_ms(), self.time & 0xffff);
        write!(f, "ChangeId({ms}.{count} by {:x})", self.session)
    }
}

/// SHA-256 of a file's contents. It names recordings, renders and plug-in
/// settings in the `files` folder of a project.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct FileHash(pub [u8; 32]);

impl fmt::Display for FileHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.iter().try_for_each(|byte| write!(f, "{byte:02x}"))
    }
}

impl fmt::Debug for FileHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "FileHash({self})")
    }
}

impl FromStr for FileHash {
    type Err = ParseHashError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let (digits, rest) = text.as_bytes().as_chunks::<2>();
        if digits.len() != 32 || !rest.is_empty() {
            return Err(ParseHashError);
        }
        let digit = |byte: u8| (byte as char).to_digit(16).ok_or(ParseHashError);
        let mut bytes = [0; 32];
        for (byte, [high, low]) in bytes.iter_mut().zip(digits) {
            *byte = (digit(*high)? << 4 | digit(*low)?) as u8;
        }
        Ok(Self(bytes))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ParseHashError;

impl fmt::Display for ParseHashError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a file name must have 64 hexadecimal digits")
    }
}

impl std::error::Error for ParseHashError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_and_hashes_survive_a_round_trip() {
        let raw = 0x0123_4567_89ab_cdef_0011_2233_4455_6677;
        assert_eq!(ClipId::from_raw(raw).raw(), raw);
        let person = PersonId::generate();
        assert_eq!(PersonId::from_bytes(person.to_bytes()), person);
        let change = ChangeId {
            time: 5 << 16,
            session: 7,
        };
        assert_eq!(ChangeId::from_bytes(change.to_bytes()), change);
        assert_eq!(change.unix_ms(), 5);

        let hash = FileHash(std::array::from_fn(|i| i as u8 * 7));
        assert_eq!(hash.to_string().parse(), Ok(hash));
        assert_eq!("12".parse::<FileHash>(), Err(ParseHashError));
        assert_eq!("g".repeat(64).parse::<FileHash>(), Err(ParseHashError));
        assert_eq!("é".repeat(32).parse::<FileHash>(), Err(ParseHashError));
    }

    #[test]
    fn the_ids_of_folders_and_their_original_takes_stay_the_same() {
        let clip = ObjectId {
            session: 1,
            number: 2,
        };
        let since = ChangeId {
            time: 3,
            session: 4,
        };
        let source = ObjectId {
            session: 5,
            number: 6,
        };
        let folder = ObjectId::folder_of(clip, since);
        let audio = ObjectId::original_take(folder);
        let notes = ObjectId::original_notes(folder, source);
        assert_eq!(folder.raw(), 0xffff_ffff_ffff_fffe_898f_7e1c_e696_4921);
        assert_eq!(audio.raw(), 0xffff_ffff_ffff_fffd_898f_7e1c_e696_4921);
        assert_eq!(notes.raw(), 0xffff_ffff_ffff_fffd_7376_af69_c8ac_d6df);
    }

    /// Up to 0.2.13, sessions had any number. What is recorded over an old song wins at the same
    /// tick as often as before.
    #[test]
    fn a_new_session_is_in_the_middle_of_the_old_ones_and_has_room() {
        let middle = 1 << 62..3 << 62;
        assert!((0..1000).all(|_| middle.contains(&random_session())));
        let mut session = middle.end - 1;
        for _ in 0..8_000 {
            let [own, after] = RecordingId(7).sessions(session, |_| false).unwrap();
            assert!(session < own && own < after);
            session = after;
        }
    }

    #[test]
    fn signatures_have_an_id_for_every_time() {
        assert_eq!(ObjectId::signature_at(960).as_signature(), Some(960));
        assert_eq!(ObjectId::PROJECT.as_signature(), None);
    }
}
