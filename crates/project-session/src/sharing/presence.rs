//! Who is there, and what they are doing. Nothing of this is in the project.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use moss_project_model::{ChangeId, PersonId, Project, SlotId, TICKS_PER_QUARTER, TrackId};
use moss_sharing::Client;
use serde::{Deserialize, Serialize};

use super::{COMING_BACK, PersonState};
use crate::state::Core;

/// A selection is seen at once. Only who clicks very quickly is a little late.
const OFTEN: Duration = Duration::from_millis(50);
/// The playhead moves all the time.
const SOMETIMES: Duration = Duration::from_millis(250);
/// How long a hand stays without news of it. Longer than a key rests before it repeats, so that
/// the name does not go and come, and long enough to read it after a single turn of the wheel.
const HOLDS_FOR: Duration = Duration::from_millis(500);

#[derive(Default)]
pub(super) struct People {
    /// Those who are connected, without me.
    others: BTreeMap<PersonId, Other>,
    /// The server has told who is connected, which it does a moment after the connection.
    is_known: bool,
    /// Listeners whose lines may have broken, and how long they have to come back.
    returning: BTreeMap<PersonId, Instant>,
    /// What they know of me.
    told: Option<(Instant, Status)>,
    /// The tracks on which I am recording notes and audio.
    pub recording: [Option<TrackId>; 2],
    /// What I hold, in which alternative, and until when. Nobody has to say that a hand is gone:
    /// whatever has happened to it, it runs out.
    hand: Option<(Hand, ChangeId, Instant)>,
    /// In a test: what time it is for the hand and for what is told, instead of the clock.
    pub time: Option<Instant>,
    /// When I switched on Play Together. 0 if somebody else has brought me in.
    called_at: i64,
    /// The same of the others, as far as I have reacted to it.
    answered: BTreeMap<PersonId, i64>,
}

struct Other {
    name: String,
    colour: u32,
    status: Status,
    has_status: bool,
    older: bool,
    knows_only_main: bool,
}

impl Other {
    fn may_listen(&self) -> bool {
        !self.has_status || self.status.is_following
    }
}

/// What everybody tells the others. New fields go to the end: an older Moss does not
/// read them, and what it does not send is none, false or 0.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Status {
    selected: Option<TrackId>,
    recording: Option<TrackId>,
    is_playing: bool,
    is_following: bool,
    playhead: f64,
    /// In microseconds, to tell one call from the next. 0 is none.
    called_at: i64,
    /// An audio track beside the one of the instrument.
    also_recording: Option<TrackId>,
    /// The newest changes that it reads. See [`moss_project_model::newest_format`].
    formats: u8,
    /// Where I am, if that is not Main. Then everything above except `formats` is empty: an
    /// older Moss takes it for something that happens in Main.
    elsewhere: Option<Place>,
    /// Wherever I am, because an older Moss does not get this far.
    hand: Option<Hand>,
}

/// The numbers of a device that somebody holds or has just turned: one of them, or both of a
/// point in a picture. The slot is the same for everybody, wherever the device is in its row.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hand {
    pub device: SlotId,
    pub numbers: [Option<u32>; 2],
}

/// An alternative, and what somebody does there.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
struct Place {
    alternative: ChangeId,
    selected: Option<TrackId>,
    recording: Option<TrackId>,
    also_recording: Option<TrackId>,
    is_playing: bool,
    playhead: f64,
}

impl Status {
    /// And whether that Moss knows only Main. `None` for a greeting that is empty, which says
    /// nothing about the version, and for what nobody sends.
    fn read(bytes: &[u8]) -> Option<(Self, bool)> {
        // Some that were never published end before `hand`, 0.2.7 to 0.2.14 before `elsewhere`,
        // 0.2.2 to 0.2.6 before `formats`, and 0.2.1 before `also_recording`. Supply exactly what
        // is missing: a byte for each.
        (0..=4).find_map(|missing| {
            let padded = [bytes, &[0; 4][..missing]].concat();
            let status = postcard::from_bytes::<Self>(&padded).ok()?;
            // Something else has been completed with them, and would be wrong.
            let is_cut = missing > 0 && status.hand.is_some()
                || missing > 1 && status.elsewhere.is_some()
                || missing > 3 && status.also_recording.is_some();
            let is_right = status.playhead.is_finite() && status.place().playhead.is_finite();
            (is_right && !is_cut).then_some((status, missing > 1))
        })
    }

    /// Where it says that somebody is, and what they do there.
    fn place(&self) -> Place {
        self.elsewhere.unwrap_or(Place {
            alternative: ChangeId::MAIN,
            selected: self.selected,
            recording: self.recording,
            also_recording: self.also_recording,
            is_playing: self.is_playing,
            playhead: self.playhead,
        })
    }

    /// How long to wait with this after `told`. Repeat while playing on Together so the
    /// server knows this player is still there, even if the playhead is at the same place.
    fn rest_after(&self, told: &Self) -> Option<Duration> {
        let (playhead, before) = (self.place().playhead, told.place().playhead);
        let mut same = *told;
        match &mut same.elsewhere {
            Some(place) => place.playhead = playhead,
            None => same.playhead = playhead,
        }
        match same == *self {
            true if playhead == before && !(self.is_following && self.is_playing) => None,
            // A jump is as important as a click. Going on is not.
            true if (playhead - before).abs() <= TICKS_PER_QUARTER as f64 => Some(SOMETIMES),
            _ => Some(OFTEN),
        }
    }
}

impl People {
    /// True once when somebody comes online whose Moss cannot read all my changes.
    pub fn set(&mut self, people: Vec<moss_sharing::Person>, me: PersonId, now: Instant) -> bool {
        let mut older_joined = false;
        let mut before = std::mem::take(&mut self.others);
        let mut others = BTreeMap::new();
        for person in people {
            let id = PersonId::from_bytes(person.id);
            if id == me {
                continue;
            }
            let read = Status::read(&person.status);
            let has_status = read.is_some();
            self.returning.remove(&id);
            let previous = before.remove(&id);
            // Keep a listener's last place through a gap in their reports.
            let last_report = read.or_else(|| {
                let previous = previous
                    .as_ref()
                    .filter(|other| person.status.is_empty() && other.status.is_following)?;
                let status = Status {
                    is_playing: false,
                    hand: None,
                    ..previous.status
                };
                Some((status, previous.knows_only_main))
            });
            let older =
                last_report.is_some_and(|(it, _)| it.formats < moss_project_model::newest_format());
            let (status, knows_only_main) = last_report.unwrap_or_default();
            older_joined |= older && !previous.is_some_and(|other| other.older);
            others.insert(
                id,
                Other {
                    name: person.name,
                    colour: person.colour,
                    status,
                    has_status,
                    older,
                    knows_only_main,
                },
            );
        }
        self.remember_missing_listeners(before, now);
        (self.others, self.is_known) = (others, true);
        older_joined
    }

    fn remember_missing_listeners(&mut self, before: BTreeMap<PersonId, Other>, now: Instant) {
        self.returning.retain(|_, until| now < *until);
        self.returning.extend(
            before
                .into_iter()
                .filter(|(_, other)| other.may_listen())
                .map(|(id, _)| (id, now + COMING_BACK)),
        );
    }

    /// The connection is gone. A new one has to be told everything again.
    pub fn forget(&mut self, now: Instant) {
        // Keep the last listeners through unsuccessful connection attempts.
        if self.is_known {
            let before = std::mem::take(&mut self.others);
            self.remember_missing_listeners(before, now);
        }
        self.is_known = false;
        self.told = None;
    }

    /// Whether someone could still have been listening when my connection broke.
    pub fn connected(&mut self, now: Instant) -> bool {
        for until in self.returning.values_mut() {
            *until = now + COMING_BACK;
        }
        !self.returning.is_empty()
    }

    pub fn is_known(&self) -> bool {
        self.is_known
    }

    /// In any alternative.
    pub fn online(&self) -> BTreeSet<PersonId> {
        self.others.keys().copied().collect()
    }

    /// For sure. Right after a new connection, the server has not told yet who is there.
    pub fn nobody_else_is_online(&self) -> bool {
        self.is_known && self.others.is_empty()
    }

    /// Who has this alternative open.
    pub fn here(&self, alternative: ChangeId) -> BTreeSet<PersonId> {
        let places = self.places();
        let here = places.filter(|(_, place)| *place == alternative);
        here.map(|(person, _)| person).collect()
    }

    /// For sure, nobody else is in the room, not even to wait for the next command.
    pub fn nobody_else_is_there(&self, now: Instant) -> bool {
        self.is_known
            && !self.others.values().any(Other::may_listen)
            && !self.returning.values().any(|&until| now < until)
    }

    /// Who has another one open, and which.
    pub fn elsewhere(&self, here: ChangeId) -> BTreeMap<PersonId, ChangeId> {
        self.places().filter(|(_, place)| *place != here).collect()
    }

    fn places(&self) -> impl Iterator<Item = (PersonId, ChangeId)> {
        let others = self.others.iter();
        others.map(|(id, other)| (*id, other.status.place().alternative))
    }

    /// In any alternative.
    pub fn is_recording(&self, person: PersonId) -> bool {
        let other = self.others.get(&person);
        other.is_some_and(|other| other.status.place().recording.is_some())
    }

    /// Whether their Moss does nothing in another alternative, not even take back what has crossed.
    pub fn knows_only_main(&self, person: PersonId) -> bool {
        let other = self.others.get(&person);
        other.is_some_and(|other| other.knows_only_main)
    }

    /// Somebody else is listening to what the room plays, in the alternative that is open here.
    pub fn somebody_follows(&self, here: ChangeId) -> bool {
        self.followers(here).next().is_some()
    }

    /// Somebody else is on Together, even if the room is stopped.
    pub fn has_listener(&self, here: ChangeId) -> bool {
        self.others
            .values()
            .any(|other| other.status.is_following && other.status.place().alternative == here)
    }

    /// Whoever has just lost the line may play on, and hears what the room says once they return.
    pub fn may_be_playing(&self, here: ChangeId, now: Instant) -> bool {
        !self.is_known
            || self.has_unknown_status()
            || self.returning.values().any(|&until| now < until)
            || self.somebody_follows(here)
    }

    pub fn has_unknown_status(&self) -> bool {
        self.others.values().any(|other| !other.has_status)
    }

    /// Where they all are who do that.
    pub fn followers(&self, here: ChangeId) -> impl Iterator<Item = f64> {
        self.others.values().filter_map(move |other| {
            let place = other.status.place();
            let follows =
                place.alternative == here && other.status.is_following && place.is_playing;
            follows.then_some(place.playhead)
        })
    }

    /// I have switched Play Together on or off.
    pub fn call(&mut self, on: bool) {
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        self.called_at = now
            .ok()
            .filter(|_| on)
            .map_or(0, |now| now.as_micros() as i64);
    }

    /// Who has switched on Play Together since the last call of this. Of several, who was
    /// first. Only who pressed the button counts. Otherwise two people could bring each
    /// other back for ever. A call from another alternative than `here` is not answered, and
    /// not later either, when I go there.
    pub fn called_by(&mut self, here: ChangeId) -> Option<PersonId> {
        let mut calls = Vec::new();
        for (id, Other { status, .. }) in &self.others {
            let at = status.called_at;
            if status.is_following
                && at != 0
                && self.answered.insert(*id, at) != Some(at)
                && status.place().alternative == here
            {
                calls.push((at, *id));
            }
        }
        calls.into_iter().min().map(|(_, id)| id)
    }

    fn now(&self) -> Instant {
        self.time.unwrap_or_else(Instant::now)
    }

    /// I hold this now, or have just turned it.
    pub fn show_hand(&mut self, hand: Hand, here: ChangeId) {
        self.hand = Some((hand, here, self.now() + HOLDS_FOR));
    }

    /// What the others hold in the alternative that is open here. Of several at one number
    /// everybody sees the same one, because the order is the same for all.
    pub fn hands<'a>(&'a self, core: &'a Core) -> impl Iterator<Item = (Hand, &'a str)> {
        let (project, here) = (core.editor.project(), core.editor.alternative());
        self.others.iter().filter_map(move |(id, other)| {
            let is_here = other.status.place().alternative == here;
            let hand = other.status.hand.filter(|_| is_here)?;
            let name = project.person(*id).map_or(&other.name, |it| &it.name);
            Some((hand, name.as_str()))
        })
    }

    /// Tells the others what I am doing, if it is different.
    pub fn tell(&mut self, core: &Core, client: &Client, is_following: bool) {
        let (now, status) = (self.now(), self.my_status(core, is_following));
        if let Some((at, told)) = &self.told
            && (status.rest_after(told)).is_none_or(|rest| now.duration_since(*at) < rest)
        {
            return;
        }
        // These few bytes always have an encoding, and are far below the limit.
        let Ok(bytes) = postcard::to_stdvec(&status) else {
            return;
        };
        // It ends before `elsewhere` and `hand`, which are a byte each in Main.
        #[cfg(test)]
        let bytes = bytes[..bytes.len() - 2 * usize::from(core.is_older)].to_vec();
        if client.set_status(bytes).is_ok() {
            self.told = Some((now, status));
        }
    }

    fn my_status(&self, core: &Core, is_following: bool) -> Status {
        let place = Place {
            alternative: core.editor.alternative(),
            selected: core.mix.selected,
            recording: self.recording[0].or(self.recording[1]),
            also_recording: self.recording[0].and(self.recording[1]),
            is_playing: core.transport.playing,
            playhead: core.shared_playhead(),
        };
        let formats = moss_project_model::newest_format();
        let hand = self.hand.filter(|&(_, alternative, until)| {
            alternative == place.alternative && self.now() < until
        });
        let hand = hand.map(|(hand, ..)| hand);
        if place.alternative != ChangeId::MAIN {
            return Status {
                formats,
                elsewhere: Some(place),
                hand,
                ..Status::default()
            };
        }
        Status {
            selected: place.selected,
            recording: place.recording,
            is_playing: place.is_playing,
            is_following,
            playhead: place.playhead,
            called_at: self.called_at,
            also_recording: place.also_recording,
            formats,
            elsewhere: None,
            hand,
        }
    }

    /// Me first, then those who are there.
    pub fn list(&self, core: &Core, is_connected: bool, is_following: bool) -> Vec<PersonState> {
        let (project, me) = (core.editor.project(), core.editor.me());
        let mut people: Vec<_> = (self.everybody(project).into_iter())
            .map(|(id, name, colour)| {
                let is_me = id == me;
                let (status, is_online, knows_only_main) = match self.others.get(&id) {
                    _ if is_me => {
                        let status = self.my_status(core, is_following);
                        (Some(status), is_connected, false)
                    }
                    Some(other) => (Some(other.status), true, other.knows_only_main),
                    None => (None, false, false),
                };
                let place = status.map(|status| status.place());
                PersonState {
                    id,
                    name,
                    colour,
                    is_me,
                    is_online,
                    has_to_take_back: false,
                    alternative: place.map(|place| place.alternative),
                    knows_only_main,
                    selected_track: place.and_then(|place| place.selected),
                    recording: place.and_then(|place| place.recording),
                    also_recording: place.and_then(|place| place.also_recording),
                    is_playing: place.is_some_and(|place| place.is_playing),
                    is_following: status.is_some_and(|status| status.is_following),
                    playhead: place.map(|place| place.playhead),
                    hand: status.and_then(|status| status.hand),
                }
            })
            .collect();
        people.sort_by(|a, b| {
            let place = |person: &PersonState| (!person.is_me, !person.is_online);
            place(a).cmp(&place(b)).then_with(|| a.name.cmp(&b.name))
        });
        people
    }

    /// With name and colour. Of somebody who has just come, the project does not know them yet, and
    /// an alternative that began before they came never does.
    fn everybody(&self, project: &Project) -> Vec<(PersonId, String, Option<u32>)> {
        let known = project.people();
        let known = known.map(|person| (person.id, person.name.clone(), person.colour));
        let others = self.others.iter();
        let new = others.filter(|(id, _)| project.person(**id).is_none());
        // The greeting has 0 for somebody who has chosen none.
        let colour = |other: &Other| Some(other.colour).filter(|it| *it != 0);
        let new = new.map(|(id, other)| (*id, other.name.clone(), colour(other)));
        known.chain(new).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Somebody plays in Main and records on two tracks, as each version sends it. A new field
    /// goes to the end.
    const SENT: &[u8] = &[
        1, 0, 7, // selected
        1, 0, 8, // recording
        1, 0, // playing, alone
        0, 0, 0, 0, 0, 0, 0x16, 0x40, // at tick 5.5
        0x80, 0x89, 0x7a, // called after a second
        // 0.2.1 ends here.
        1, 0, 9, // also recording
        // 0.2.2 to 0.2.6 end here.
        4, // the newest changes that it reads
        // 0.2.10 to 0.2.14 end here, and 0.2.7 to 0.2.9 with a 3.
        0, // not elsewhere
        // Some that were never published end here.
        0, // no hand on anything
    ];
    const UP_TO_0_2_1: usize = 19;
    const UP_TO_0_2_6: usize = 22;
    const UP_TO_0_2_14: usize = 23;
    const UP_TO_ELSEWHERE: usize = 24;

    /// The same person in another alternative, all of it behind what 0.2.14 reads.
    const SENT_ELSEWHERE: &[u8] = &[
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 4, // nothing in Main
        1, 0xac, 2, 5, // elsewhere, in the one that began at 300 in session 5
        1, 0, 7, // selected
        1, 0, 8, // recording
        1, 0, 9, // also recording
        1, // playing
        0, 0, 0, 0, 0, 0, 0x16, 0x40, // at tick 5.5
        0,    // no hand on anything
    ];

    /// Instead of the last byte, with a hand on two numbers of a device.
    const WITH_A_HAND: &[u8] = &[
        1, 0, 6, // the device
        1, 0xb8, 0x17, // the number 3000
        1, 1, // and the number 1
    ];

    fn sent() -> Status {
        Status {
            selected: Some(TrackId::from_raw(7)),
            recording: Some(TrackId::from_raw(8)),
            is_playing: true,
            is_following: false,
            playhead: 5.5,
            called_at: 1_000_000,
            also_recording: Some(TrackId::from_raw(9)),
            formats: 4,
            elsewhere: None,
            hand: None,
        }
    }

    fn sent_elsewhere() -> Status {
        let mut alternative = [0; 16];
        (alternative[6], alternative[7], alternative[15]) = (1, 44, 5);
        Status {
            formats: 4,
            elsewhere: Some(Place {
                alternative: ChangeId::from_bytes(alternative),
                selected: Some(TrackId::from_raw(7)),
                recording: Some(TrackId::from_raw(8)),
                also_recording: Some(TrackId::from_raw(9)),
                is_playing: true,
                playhead: 5.5,
            }),
            ..Status::default()
        }
    }

    /// What is sent, and what it says.
    fn all_sent() -> [(Vec<u8>, Status); 4] {
        let with_a_hand = |(sent, status): (&[u8], Status)| {
            let sent = [&sent[..sent.len() - 1], WITH_A_HAND].concat();
            let hand = Hand {
                device: SlotId::from_raw(6),
                numbers: [Some(3000), Some(1)],
            };
            let hand = Some(hand);
            (sent, Status { hand, ..status })
        };
        let there = (SENT, sent());
        let elsewhere = (SENT_ELSEWHERE, sent_elsewhere());
        [
            (there.0.to_vec(), there.1),
            (elsewhere.0.to_vec(), elsewhere.1),
            with_a_hand(there),
            with_a_hand(elsewhere),
        ]
    }

    fn ben(status: &[u8]) -> Vec<moss_sharing::Person> {
        vec![moss_sharing::Person {
            id: PersonId::from_raw(2).to_bytes(),
            name: "Ben".into(),
            colour: 0,
            status: status.into(),
        }]
    }

    #[test]
    fn a_status_of_0_2_14_is_no_old_version() {
        let now = Instant::now();
        let warns = |status| People::default().set(ben(status), PersonId::from_raw(1), now);
        assert!(!warns(&[]));
        assert!(!warns(&SENT[..UP_TO_0_2_14]));
        assert!(!warns(SENT) && !warns(SENT_ELSEWHERE));
        assert!(warns(&SENT[..UP_TO_0_2_6]) && warns(&SENT[..UP_TO_0_2_1]));
        let of_0_2_9 = [&SENT[..UP_TO_0_2_6], &[3]].concat();
        assert!(warns(&of_0_2_9));
    }

    #[test]
    fn only_the_first_old_status_prompts_an_update() {
        let mut people = People::default();
        let now = Instant::now();
        let mut warns = |others| people.set(others, PersonId::from_raw(1), now);
        let old = ben(&SENT[..UP_TO_0_2_6]);
        assert!(!warns(ben(&[])));
        assert!(warns(old.clone()));
        assert!(!warns(old));
        assert!(!warns(vec![]));
        assert!(!warns(ben(SENT)));
    }

    #[test]
    fn nobody_is_there_only_when_the_server_has_said_so() {
        let mut people = People::default();
        let now = Instant::now();
        let is_alone = |people: &People| {
            [
                people.nobody_else_is_there(now),
                people.nobody_else_is_online(),
            ]
        };
        assert_eq!(is_alone(&people), [false; 2]);
        people.set(vec![], PersonId::from_raw(1), now);
        assert_eq!(is_alone(&people), [true; 2]);
        people.forget(now);
        assert_eq!(is_alone(&people), [false; 2]);
    }

    #[test]
    fn a_returning_listener_counts_until_they_send_their_status() {
        let mut people = People::default();
        let me = PersonId::from_raw(1);
        let follows = Status {
            is_following: true,
            ..Status::default()
        };
        let now = Instant::now();
        people.set(ben(&postcard::to_stdvec(&follows).unwrap()), me, now);
        people.forget(now);
        assert!(people.connected(now));
        people.set(ben(&[]), me, now);
        assert!(!people.nobody_else_is_there(now));

        people.set(ben(SENT), me, now);
        assert!(people.nobody_else_is_there(now));
    }

    #[test]
    fn a_greeting_does_not_say_that_the_room_is_empty() {
        let mut people = People::default();
        let me = PersonId::from_raw(1);
        let now = Instant::now();
        people.set(ben(&[]), me, now);
        let later = now + 2 * COMING_BACK;
        assert!(!people.nobody_else_is_there(later));

        people.set(ben(&SENT[..UP_TO_0_2_14]), me, later);
        assert!(people.nobody_else_is_there(later));
    }

    #[test]
    fn an_expired_report_keeps_a_listener_distinct_from_one_at_rest() {
        let mut people = People::default();
        let me = PersonId::from_raw(1);
        let main = ChangeId::MAIN;
        let now = Instant::now();
        let mut status = Status {
            is_following: true,
            hand: Some(Hand {
                device: SlotId::from_raw(6),
                numbers: [Some(1), None],
            }),
            ..sent()
        };
        let playing = postcard::to_stdvec(&status).unwrap();
        people.set(ben(&playing), me, now);
        people.set(ben(&[]), me, now);
        assert!(people.has_listener(main));
        assert!(people.may_be_playing(main, now));
        assert!(!people.somebody_follows(main));
        let last = &people.others[&PersonId::from_raw(2)].status;
        assert_eq!(last.playhead, status.playhead);
        assert_eq!(last.hand, None);

        status.is_playing = false;
        people.set(ben(&postcard::to_stdvec(&status).unwrap()), me, now);
        assert!(people.has_listener(main));
        assert!(!people.may_be_playing(main, now));

        people.set(ben(&playing), me, now);
        assert!(people.somebody_follows(main));
    }

    #[test]
    fn the_wait_for_missing_listeners_starts_at_the_new_connection() {
        let mut people = People::default();
        let me = PersonId::from_raw(1);
        let follows = Status {
            is_following: true,
            ..Status::default()
        };
        let now = Instant::now();
        people.set(ben(&postcard::to_stdvec(&follows).unwrap()), me, now);
        people.forget(now);
        people.forget(now + COMING_BACK);
        let reconnected = now + 2 * COMING_BACK;
        assert!(people.connected(reconnected));
        people.set(vec![], me, reconnected);
        let until = reconnected + COMING_BACK;
        assert!(!people.nobody_else_is_there(until - Duration::from_millis(1)));
        assert!(people.nobody_else_is_there(until));
    }

    #[test]
    fn each_press_counts_once_and_of_several_the_first() {
        let [me, anna, cleo] = [1, 2, 3].map(PersonId::from_raw);
        let mut people = People::default();
        let now = Instant::now();
        let mut called_by = |presses: &[(PersonId, i64)]| {
            let others = presses.iter().map(|&(id, called_at)| {
                let status = Status {
                    is_following: true,
                    called_at,
                    ..Status::default()
                };
                moss_sharing::Person {
                    id: id.to_bytes(),
                    name: String::new(),
                    colour: 0,
                    status: postcard::to_stdvec(&status).unwrap(),
                }
            });
            people.set(others.collect(), me, now);
            people.called_by(ChangeId::MAIN)
        };
        assert_eq!(called_by(&[(anna, 9), (cleo, 7)]), Some(cleo));
        assert_eq!(called_by(&[(anna, 9), (cleo, 7)]), None);
        // Anna was away. Cleo has pressed again.
        assert_eq!(called_by(&[(cleo, 7)]), None);
        assert_eq!(called_by(&[(anna, 9), (cleo, 12)]), Some(cleo));
        // 0 is somebody whom others have brought in.
        assert_eq!(called_by(&[(anna, 0), (cleo, 12)]), None);
    }

    #[test]
    fn a_status_of_another_version_is_no_error() {
        for (sent, status) in all_sent() {
            assert_eq!(postcard::to_stdvec(&status).unwrap(), sent);
            assert_eq!(Status::read(&sent), Some((status, false)));
            let newer = [&sent[..], &[1, 2, 3]].concat();
            assert_eq!(Status::read(&newer), Some((status, false)));
        }
        assert_eq!(Status::read(&[9, 9, 9]), None);
        let mut nowhere = [sent(), sent_elsewhere()];
        nowhere[0].playhead = f64::NAN;
        nowhere[1].elsewhere.as_mut().unwrap().playhead = f64::INFINITY;
        for status in nowhere {
            let bytes = postcard::to_stdvec(&status).unwrap();
            assert_eq!(Status::read(&bytes), None);
        }
    }

    /// Each server since 0.2.7 keeps 4096 bytes and refuses more.
    #[test]
    fn the_longest_status_is_short() {
        let (track, most) = (Some(TrackId::from_raw(u128::MAX)), i64::MIN);
        let place = Place {
            alternative: ChangeId::from_bytes([u8::MAX; 16]),
            selected: track,
            recording: track,
            also_recording: track,
            is_playing: true,
            playhead: f64::MAX,
        };
        let hand = Hand {
            device: SlotId::from_raw(u128::MAX),
            numbers: [Some(u32::MAX); 2],
        };
        let longest = Status {
            called_at: most,
            formats: u8::MAX,
            elsewhere: Some(place),
            hand: Some(hand),
            ..sent()
        };
        let length = |status: &Status| postcard::to_stdvec(status).unwrap().len();
        assert_eq!(
            length(&longest)
                - length(&Status {
                    hand: None,
                    ..longest
                }),
            32
        );
        assert!(length(&longest) < 200);
    }

    /// Cut anywhere else, it is nothing that a Moss has sent, and must not say something wrong.
    #[test]
    fn each_status_cut_at_each_byte_is_read_or_ignored() {
        for (sent, whole) in all_sent() {
            // Elsewhere, what older versions read is empty, and so one byte for each field.
            let (ends, before_hand) = match whole.elsewhere {
                None => ([UP_TO_0_2_1, UP_TO_0_2_6, UP_TO_0_2_14], UP_TO_ELSEWHERE),
                Some(_) => ([13, 14, 15], SENT_ELSEWHERE.len() - 1),
            };
            let without_hand = Status {
                hand: None,
                ..whole
            };
            let of_0_2_14 = Status {
                elsewhere: None,
                ..without_hand
            };
            let of_0_2_6 = Status {
                formats: 0,
                ..of_0_2_14
            };
            let of_0_2_1 = Status {
                also_recording: None,
                ..of_0_2_6
            };
            for length in 0..=sent.len() {
                let expected = match length {
                    _ if length == sent.len() => Some((whole, false)),
                    _ if length == before_hand => Some((without_hand, false)),
                    _ if length == ends[2] => Some((of_0_2_14, true)),
                    _ if length == ends[1] => Some((of_0_2_6, true)),
                    _ if length == ends[0] => Some((of_0_2_1, true)),
                    _ => None,
                };
                assert_eq!(Status::read(&sent[..length]), expected, "{length} bytes");
            }
        }
    }

    /// The bars of another alternative can be at other places.
    #[test]
    fn a_call_from_main_is_not_answered_elsewhere_and_not_later_either() {
        let slow = sent_elsewhere().place().alternative;
        let in_main = Status {
            is_following: true,
            ..sent()
        };
        let mut people = People::default();
        let mut seen_from = |alternative, status: &Status| {
            let bytes = postcard::to_stdvec(status).unwrap();
            people.set(ben(&bytes), PersonId::from_raw(1), Instant::now());
            let is_called = people.called_by(alternative).is_some();
            (people.somebody_follows(alternative), is_called)
        };
        assert_eq!(seen_from(slow, &in_main), (false, false));
        assert_eq!(seen_from(ChangeId::MAIN, &in_main), (true, false));
        assert_eq!(seen_from(ChangeId::MAIN, &sent_elsewhere()), (false, false));
    }

    /// A song that moves to another server waits for them, and takes all alternatives along.
    #[test]
    fn a_recording_counts_in_any_alternative() {
        for status in [SENT, SENT_ELSEWHERE] {
            let mut people = People::default();
            people.set(ben(status), PersonId::from_raw(1), Instant::now());
            assert!(people.is_recording(PersonId::from_raw(2)));
        }
    }

    #[test]
    fn a_playhead_that_goes_on_is_told_as_rarely_elsewhere_as_in_main() {
        let after = |status: Status, beats: f64| {
            let mut later = status;
            let playhead = match &mut later.elsewhere {
                Some(place) => &mut place.playhead,
                None => &mut later.playhead,
            };
            *playhead += beats * TICKS_PER_QUARTER as f64;
            later.rest_after(&status)
        };
        for status in [sent(), sent_elsewhere()] {
            assert_eq!(after(status, 0.0), None);
            assert_eq!(after(status, 0.1), Some(SOMETIMES));
            assert_eq!(after(status, 8.0), Some(OFTEN), "a jump");
        }
        assert_eq!(sent().rest_after(&sent_elsewhere()), Some(OFTEN));
        assert_eq!(sent_elsewhere().rest_after(&sent()), Some(OFTEN));
    }

    #[test]
    fn a_player_on_together_sends_status_even_at_the_same_place() {
        let status = Status {
            is_following: true,
            ..sent()
        };
        assert_eq!(status.rest_after(&status), Some(SOMETIMES));
        let stopped = Status {
            is_playing: false,
            ..status
        };
        assert_eq!(stopped.rest_after(&stopped), None);
    }

    /// The struct and how it is read are those of 0.2.7 to 0.2.14.
    #[test]
    fn an_older_moss_reads_the_new_status() {
        #[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize)]
        struct Old {
            selected: Option<TrackId>,
            recording: Option<TrackId>,
            is_playing: bool,
            is_following: bool,
            playhead: f64,
            called_at: i64,
            also_recording: Option<TrackId>,
            formats: u8,
        }
        let [main, elsewhere, hand_in_main, hand_elsewhere] =
            all_sent().map(|(sent, _)| postcard::from_bytes::<Old>(&sent).unwrap());
        let there = Old {
            selected: Some(TrackId::from_raw(7)),
            recording: Some(TrackId::from_raw(8)),
            is_playing: true,
            is_following: false,
            playhead: 5.5,
            called_at: 1_000_000,
            also_recording: Some(TrackId::from_raw(9)),
            formats: 4,
        };
        assert_eq!([main, hand_in_main], [there; 2]);
        // It draws nothing, and warns of nothing: 4 is the newest that it knows.
        let nothing = Old {
            formats: 4,
            ..Old::default()
        };
        assert_eq!([elsewhere, hand_elsewhere], [nothing; 2]);
    }
}
