//! Whether everybody can read a change, before it gets a number.
//!
//! The server cannot take a change out of a history again, and whoever cannot read one stops
//! there. So it reads as much as `Change::from_bytes` of the project model does, which it does
//! not depend on. It never says what is in a change.

use std::io;

use serde::de::{Deserialize, Deserializer, Error};

use crate::{Change, Id, wire::invalid};

pub const UNREADABLE: &str = "The server cannot read one of your changes. Update Moss, and then \
    connect again.";
pub const TOO_LATE: &str = "One of your changes has a time that no clock shows. Choose \
    File → Save As… and share the new project. Send a new invitation.";

/// The last format that is known here. Newer ones pass unread: an honest newer Moss may send
/// them to others like it.
const NEWEST_FORMAT: u8 = 4;

/// The greatest time that any Moss reads.
const LATEST: u64 = 1 << 62;

/// As for the clock of the project model: the latest time that one shows, and more changes than
/// anybody makes before the others have them.
const END: u64 = 1 << 61;
const MOST_AHEAD: u64 = 1 << 32;

/// Number pairs name changes, people and objects.
type Pair = (u64, u64);

/// Everything in the order of `Wire` in the project model.
type Body<'a> = (
    Named,
    Pair,
    Option<(u64, &'a str)>,
    u8,
    Vec<Skipped<Pair>>,
    &'a str,
    u64,
    Vec<Skipped<(Pair, u16, &'a [u8], Option<Named>)>>,
);

/// The name of a change with a time that can be read.
struct Named(Pair);

impl<'de> Deserialize<'de> for Named {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        let id = Pair::deserialize(from)?;
        if id.0 > LATEST {
            return Err(D::Error::custom("the time is too late"));
        }
        Ok(Self(id))
    }
}

/// Takes no memory, however many there are.
struct Skipped<T>(std::marker::PhantomData<T>);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Skipped<T> {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        T::deserialize(from)?;
        Ok(Self(std::marker::PhantomData))
    }
}

pub fn check(change: &Change) -> io::Result<()> {
    if is_newer(change) || is_readable(change) {
        Ok(())
    } else {
        Err(invalid(UNREADABLE))
    }
}

fn is_newer(change: &Change) -> bool {
    change.bytes.first() > Some(&NEWEST_FORMAT)
}

/// Whether a Moss of this version can read it.
pub fn is_readable(change: &Change) -> bool {
    let Some((1..=NEWEST_FORMAT, body)) = change.bytes.split_first() else {
        return false;
    };
    let body = postcard::take_from_bytes::<Body>(body);
    body.is_ok_and(|((Named((time, session)), ..), _)| change.id == id(time, session))
}

/// The later change wins, so there must be a later time for whatever somebody still does, also
/// with an older Moss. Whoever counts on from `latest`, the latest time in the history, stays
/// far below this.
pub fn check_time(change: &Change, latest: u64) -> io::Result<()> {
    if time(change.id) > latest.max(END).saturating_add(MOST_AHEAD) {
        return Err(invalid(TOO_LATE));
    }
    Ok(())
}

/// When a change was made, in milliseconds times 2^16.
pub fn time(id: Id) -> u64 {
    (u128::from_be_bytes(id) >> 64) as u64
}

fn id(time: u64, session: u64) -> Id {
    (u128::from(time) << 64 | u128::from(session)).to_be_bytes()
}
