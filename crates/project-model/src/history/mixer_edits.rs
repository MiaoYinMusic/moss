//! What a step of the history has done to faders, pan knobs, mute switches and sends.

use super::*;
use crate::MIN_VOLUME_DB;

/// One control that a step has moved.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MixerEdit {
    /// The volume, pan or mute of a track, or the level of a send.
    pub of: Automated,
    /// Where it stood for whoever moved it. That can differ from what the song had by then,
    /// if somebody else had moved it at the same time.
    pub from: f64,
    pub to: f64,
    /// Whether it did differ, or this move does not count because a newer one was there already.
    pub is_crossed: bool,
    /// Whether somebody else had put it there. They cannot undo that any more.
    pub was_theirs: bool,
}

/// All that has been written to one control, in the order of the history.
#[derive(Default)]
struct Moves {
    all: Vec<Move>,
    /// The last one of each person.
    own: HashMap<PersonId, usize>,
}

struct Move {
    /// From the server. Those that it does not have yet come last.
    number: u64,
    made: (ChangeId, f64),
    /// The one that counts among this and all before it.
    newest: (ChangeId, f64),
    /// Whose that is.
    by: PersonId,
}

impl Moves {
    /// Where the control stood for `person`, who had seen all up to the number `seen`.
    fn known_to(&self, person: PersonId, seen: u64) -> Option<f64> {
        let received = self.all.partition_point(|it| it.number <= seen);
        let received = received.checked_sub(1).map(|at| self.all[at].newest);
        let own = self.own.get(&person).map(|at| self.all[*at].made);
        let known = received.into_iter().chain(own).max_by_key(|(id, _)| *id);
        known.map(|(_, value)| value)
    }

    /// `whose` can be somebody else, as an undo gives back what they had put there.
    fn add(&mut self, person: PersonId, number: u64, made: (ChangeId, f64), whose: PersonId) {
        let (newest, by) = match self.all.last() {
            Some(last) if last.newest.0 > made.0 => (last.newest, last.by),
            _ => (made, whose),
        };
        self.own.insert(person, self.all.len());
        self.all.push(Move {
            number,
            made,
            newest,
            by,
        });
    }
}

/// Where a control stands that nobody has moved.
fn unwritten(of: Automated) -> f64 {
    match of {
        Automated::Level(_) => MIN_VOLUME_DB,
        _ => 0.0,
    }
}

impl Editor {
    /// The controls that each step has moved, for steps that have done nothing else. An undo
    /// of such a step is one, too. The labels do not say this, because they are shared and
    /// merging compares them.
    ///
    /// It reads the whole history, once for all steps.
    pub fn mixer_edits(&self) -> HashMap<ChangeId, Vec<MixerEdit>> {
        let mut controls = HashMap::<Automated, Moves>::new();
        let mut edits = HashMap::new();
        let known_until = self.history.known_until();
        for step in self.history.in_order() {
            let change = &step.change;
            let person = change.author.person;
            let number = step.number_here_or_before().unwrap_or(u64::MAX);
            let known = known_until(change);
            let mut moved = Vec::new();
            for write in &change.writes {
                let Some((of, to)) = self.mixer_write(write) else {
                    continue;
                };
                let moves = controls.entry(of).or_default();
                let from = moves.known_to(person, known);
                let from = from.unwrap_or_else(|| unwritten(of));
                let last = moves.all.last();
                let stood = last.map_or(unwritten(of), |last| last.newest.1);
                let is_older = last.is_some_and(|last| last.newest.0 > change.id);
                let was_theirs = last.is_some_and(|last| last.by != person);
                let origin = write.origin.and_then(|id| self.history.step(id));
                let whose = origin.map_or(person, |step| step.change.author.person);
                moves.add(person, number, (change.id, to), whose);
                moved.push(MixerEdit {
                    of,
                    from,
                    to,
                    is_crossed: from != stood || is_older,
                    was_theirs,
                });
            }
            let is_edit = matches!(
                change.kind,
                ChangeKind::Mixer | ChangeKind::Edit | ChangeKind::Undo(_) | ChangeKind::Redo(_)
            );
            if is_edit && !moved.is_empty() && moved.len() == change.writes.len() {
                edits.insert(change.id, moved);
            }
        }
        edits
    }

    fn mixer_write(&self, write: &Write) -> Option<(Automated, f64)> {
        let id = write.object;
        let of = match write.field {
            Field::VOLUME => Automated::Volume(TrackId(id)),
            Field::PAN => Automated::Pan(TrackId(id)),
            Field::MUTED => Automated::Mute(TrackId(id)),
            Field::LEVEL => Automated::Level(SendId(id)),
            _ => return None,
        };
        // Regions can be muted, too.
        let is_there = match (of, self.birth(id)) {
            (Automated::Level(_), birth) => matches!(birth, Some(Birth::Send { .. })),
            (_, birth) => id == TrackId::OUTPUT.0 || matches!(birth, Some(Birth::Track(_))),
        };
        // An undo can write that there is no value again.
        let value = match write.value {
            Value::Number(value) => value,
            Value::Flag(muted) => muted.into(),
            _ => unwritten(of),
        };
        is_there.then_some((of, value))
    }

    /// The tracks that a control belongs to, by their names now, also if they are deleted. A
    /// send has two: where it comes from and where it goes.
    pub fn names_of_control(&self, of: Automated) -> Vec<&str> {
        let tracks = match of {
            Automated::Volume(track) | Automated::Pan(track) | Automated::Mute(track) => {
                vec![track]
            }
            Automated::Level(send) => match self.birth(send.0) {
                Some(Birth::Send { track, to }) => {
                    let now = self.document.record(send.0);
                    let now = now.and_then(|record| record.object(Field::SEND_TO));
                    vec![*track, now.map_or(*to, TrackId)]
                }
                _ => Vec::new(),
            },
            _ => Vec::new(),
        };
        let name = |id: TrackId| match self.project.track(id) {
            Some(track) => track.name.as_str(),
            None => (self.document.record(id.0)).map_or("", |record| record.text(Field::NAME)),
        };
        tracks.into_iter().map(name).collect()
    }
}
