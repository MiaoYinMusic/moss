//! Who is there, and what they are doing. Nothing of this is in the project.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use moss_project_model::{PersonId, Project, TICKS_PER_QUARTER, TrackId};
use moss_sharing::Client;
use serde::{Deserialize, Serialize};

use super::PersonState;
use crate::state::Core;

/// A selection is seen at once. Only who clicks very quickly is a little late.
const OFTEN: Duration = Duration::from_millis(50);
/// The playhead moves all the time.
const SOMETIMES: Duration = Duration::from_millis(250);

#[derive(Default)]
pub(super) struct People {
    /// Those who are connected, without me.
    others: BTreeMap<PersonId, Other>,
    /// The server has told who is connected, which it does a moment after the connection.
    is_known: bool,
    /// What they know of me.
    told: Option<(Instant, Status)>,
    /// The tracks on which I am recording notes and audio.
    pub recording: [Option<TrackId>; 2],
    /// When I switched on Play Together. 0 if somebody else has brought me in.
    called_at: i64,
    /// The same of the others, as far as I have reacted to it.
    answered: BTreeMap<PersonId, i64>,
}

struct Other {
    name: String,
    colour: u32,
    status: Status,
    older: bool,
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
    /// The newest changes that it reads. See [`moss_project_model::NEWEST_FORMAT`].
    formats: u8,
}

impl Status {
    fn read(bytes: &[u8]) -> (Self, bool) {
        if let Ok(status) = postcard::from_bytes::<Self>(bytes)
            && status.playhead.is_finite()
        {
            return (status, status.formats < moss_project_model::NEWEST_FORMAT);
        }
        // 0.2.2 to 0.2.6 end before `formats`, and 0.2.1 before `also_recording`. Supply
        // exactly what is missing. An empty greeting says nothing about the version.
        for missing in 1..=2 {
            let padded = [bytes, &[0; 2][..missing]].concat();
            if let Ok((status, [])) = postcard::take_from_bytes::<Self>(&padded)
                && status.playhead.is_finite()
            {
                return (status, true);
            }
        }
        (Self::default(), false)
    }
}

impl People {
    /// True once when somebody comes online whose Moss cannot read all my changes.
    pub fn set(&mut self, people: Vec<moss_sharing::Person>, me: PersonId) -> bool {
        let mut older_joined = false;
        let mut others = BTreeMap::new();
        for person in people {
            let id = PersonId::from_bytes(person.id);
            if id == me {
                continue;
            }
            let (status, older) = Status::read(&person.status);
            older_joined |= older && !self.others.get(&id).is_some_and(|other| other.older);
            others.insert(
                id,
                Other {
                    name: person.name,
                    colour: person.colour,
                    status,
                    older,
                },
            );
        }
        (self.others, self.is_known) = (others, true);
        older_joined
    }

    /// The connection is gone. A new one has to be told everything again.
    pub fn forget(&mut self) {
        self.others.clear();
        self.is_known = false;
        self.told = None;
    }

    pub fn online(&self) -> BTreeSet<PersonId> {
        self.others.keys().copied().collect()
    }

    pub fn is_recording(&self, person: PersonId) -> bool {
        let other = self.others.get(&person);
        other.is_some_and(|other| other.status.recording.is_some())
    }

    /// For sure, nobody else is in the room, not even to wait for the next command.
    pub fn nobody_else_is_there(&self) -> bool {
        self.is_known && !self.others.values().any(|other| other.status.is_following)
    }

    /// Somebody else is listening to what the room plays.
    pub fn somebody_follows(&self) -> bool {
        let mut others = self.others.values();
        others.any(|other| other.status.is_following && other.status.is_playing)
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
    /// other back for ever.
    pub fn called_by(&mut self) -> Option<PersonId> {
        let mut calls = Vec::new();
        for (id, Other { status, .. }) in &self.others {
            let at = status.called_at;
            if status.is_following && at != 0 && self.answered.insert(*id, at) != Some(at) {
                calls.push((at, *id));
            }
        }
        calls.into_iter().min().map(|(_, id)| id)
    }

    /// Tells the others what I am doing, if it is different.
    pub fn tell(&mut self, core: &Core, client: &Client, is_following: bool) {
        let status = self.my_status(core, is_following);
        if let Some((at, told)) = &self.told {
            let has_moved = (status.playhead - told.playhead).abs() > TICKS_PER_QUARTER as f64;
            let playhead = told.playhead;
            let is_same = Status { playhead, ..status } == *told;
            let rest = match is_same {
                true if status.playhead == playhead => return,
                // A jump is as important as a click. Going on is not.
                true if !has_moved => SOMETIMES,
                _ => OFTEN,
            };
            if at.elapsed() < rest {
                return;
            }
        }
        // These few bytes always have an encoding, and are far below the limit.
        if let Ok(bytes) = postcard::to_stdvec(&status)
            && client.set_status(bytes).is_ok()
        {
            self.told = Some((Instant::now(), status));
        }
    }

    fn my_status(&self, core: &Core, is_following: bool) -> Status {
        Status {
            selected: core.mix.selected,
            recording: self.recording[0].or(self.recording[1]),
            is_playing: core.transport.playing,
            is_following,
            playhead: core.shared_playhead(),
            called_at: self.called_at,
            also_recording: self.recording[0].and(self.recording[1]),
            formats: moss_project_model::NEWEST_FORMAT,
        }
    }

    /// Me first, then those who are there.
    pub fn list(&self, core: &Core, is_connected: bool, is_following: bool) -> Vec<PersonState> {
        let (project, me) = (core.editor.project(), core.editor.me());
        let mut people: Vec<_> = (self.everybody(project).into_iter())
            .map(|(id, name, colour)| {
                let is_me = id == me;
                let status = match self.others.get(&id) {
                    _ if is_me => Some(self.my_status(core, is_following)),
                    other => other.map(|other| other.status),
                };
                let is_online = match is_me {
                    true => is_connected,
                    false => status.is_some(),
                };
                PersonState {
                    id,
                    name,
                    colour,
                    is_me,
                    is_online,
                    selected_track: status.and_then(|status| status.selected),
                    recording: status.and_then(|status| status.recording),
                    also_recording: status.and_then(|status| status.also_recording),
                    is_playing: status.is_some_and(|status| status.is_playing),
                    is_following: status.is_some_and(|status| status.is_following),
                    playhead: status.map(|status| status.playhead),
                }
            })
            .collect();
        people.sort_by(|a, b| {
            let place = |person: &PersonState| (!person.is_me, !person.is_online);
            place(a).cmp(&place(b)).then_with(|| a.name.cmp(&b.name))
        });
        people
    }

    /// With name and colour. Of somebody who has just come, the project does not know
    /// them yet.
    fn everybody(&self, project: &Project) -> Vec<(PersonId, String, Option<u32>)> {
        let known = project.people();
        let known = known.map(|person| (person.id, person.name.clone(), person.colour));
        let others = self.others.iter();
        let new = others.filter(|(id, _)| project.person(**id).is_none());
        let new = new.map(|(id, other)| (*id, other.name.clone(), Some(other.colour)));
        known.chain(new).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_first_old_status_prompts_an_update() {
        let me = PersonId::from_raw(1);
        let mut people = People::default();
        let mut other = moss_sharing::Person {
            id: PersonId::from_raw(2).to_bytes(),
            name: "Lee".into(),
            colour: 0,
            status: vec![],
        };
        assert!(!people.set(vec![other.clone()], me));
        let status = Status {
            formats: moss_project_model::NEWEST_FORMAT,
            ..Status::default()
        };
        other.status = postcard::to_stdvec(&status).unwrap();
        let newest = other.status.pop().unwrap();
        assert!(people.set(vec![other.clone()], me));
        assert!(!people.set(vec![other.clone()], me));
        assert!(!people.set(vec![], me));
        other.status.push(newest);
        assert!(!people.set(vec![other], me));
    }

    #[test]
    fn nobody_is_there_only_when_the_server_has_said_so() {
        let mut people = People::default();
        assert!(!people.nobody_else_is_there());
        people.set(vec![], PersonId::from_raw(1));
        assert!(people.nobody_else_is_there());
        people.forget();
        assert!(!people.nobody_else_is_there());
    }

    #[test]
    fn each_press_counts_once_and_of_several_the_first() {
        let [me, anna, cleo] = [1, 2, 3].map(PersonId::from_raw);
        let mut people = People::default();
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
            people.set(others.collect(), me);
            people.called_by()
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
        let status = Status {
            selected: Some(TrackId::from_raw(7)),
            is_playing: true,
            playhead: 5.5,
            formats: moss_project_model::NEWEST_FORMAT,
            ..Status::default()
        };
        let mut bytes = postcard::to_stdvec(&status).unwrap();
        assert_eq!(Status::read(&bytes), (status, false));
        bytes.extend([1, 2, 3]);
        assert_eq!(Status::read(&bytes), (status, false));
        for bytes in [&[][..], &[9, 9, 9]] {
            assert_eq!(Status::read(bytes), (Status::default(), false));
        }
        // Moss 0.2.6 sends all but the last field, and 0.2.1 all but the last two. Each
        // is one byte here.
        let older = postcard::to_stdvec(&status).unwrap();
        let status = Status {
            formats: 0,
            ..status
        };
        for missing in 1..=2 {
            let read = Status::read(&older[..older.len() - missing]);
            assert_eq!(read, (status, true));
        }
        let nowhere = Status {
            playhead: f64::NAN,
            ..status
        };
        let bytes = postcard::to_stdvec(&nowhere).unwrap();
        assert_eq!(Status::read(&bytes), (Status::default(), false));
    }
}
