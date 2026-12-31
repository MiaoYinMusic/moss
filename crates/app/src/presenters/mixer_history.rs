//! Steps in the mixer, as the history shows them: which track, from where to where, and one
//! line for several moves of the same control.

use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasher, RandomState};

use moss_project_model::{
    Automated, ChangeId, ChangeKind, Editor, HistoryEntry, MIN_VOLUME_DB, MixerEdit,
};
use moss_ui_kit::words;

use crate::mixer::channel_strip::{db_text, pan_text};
use crate::project_window::history_panel::Detail;

/// After a longer pause, the next move is something new.
const PAUSE_MS: u64 = 2 * 60 * 1000;

/// Moves of the same controls, one soon after the other.
pub struct Fold {
    /// The oldest first.
    pub steps: Vec<ChangeId>,
    /// From where the first one began to where the last one ended.
    pub edits: Vec<MixerEdit>,
}

#[derive(Default)]
pub struct Folds {
    /// By the newest step. Each has at least two.
    pub folded: HashMap<ChangeId, Fold>,
    /// Tracks that somebody has muted and soon unmuted again, or the other way round.
    pub hidden: HashSet<ChangeId>,
}

/// Which steps can share a line. `history` is in its own order, the oldest first.
///
/// A line holds only steps with nothing else between them, so that Go Back to Here on it leaves
/// exactly what the lines below it say, and changes nothing on the line marked Current.
///
/// Only mute switches that are all as before leave no line, if nothing else has happened meanwhile.
/// A line can go on behind them, because that is still true then.
pub fn fold(
    history: &[HistoryEntry],
    edits: &HashMap<ChangeId, Vec<MixerEdit>>,
    conflicts: &HashSet<ChangeId>,
) -> Folds {
    let mut folds = Folds::default();
    let mut run = Run::default();
    let mut last: Option<&HistoryEntry> = None;
    for entry in history {
        let is_move = matches!(entry.kind, ChangeKind::Mixer | ChangeKind::Edit)
            && entry.author.agent.is_none()
            && !conflicts.contains(&entry.id);
        let moved = edits.get(&entry.id);
        let moved = moved.filter(|moved| is_move && !moved.iter().any(|edit| edit.is_crossed));
        let goes_on = last.is_some_and(|last| {
            last.author == entry.author
                && last.is_undone == entry.is_undone
                && last.made_in == entry.made_in
                && last.unix_ms.abs_diff(entry.unix_ms) <= PAUSE_MS
        });
        if !goes_on {
            run.end(&mut folds);
        }
        if let Some(moved) = moved {
            run.add(entry, moved, &mut folds.hidden);
        }
        last = moved.and(Some(entry));
    }
    run.end(&mut folds);
    folds
}

/// Moves that follow each other directly.
#[derive(Default)]
struct Run {
    /// Each with the state of the mute switches before it.
    lines: Vec<(u64, Fold)>,
    /// Which mute switches are not as they were first: the hashes of these, combined into one
    /// number. So a state that was there before is found at once, also in a very long run.
    switches: u64,
    /// Before which line they were in that state, if nothing else has moved since.
    states: HashMap<u64, usize>,
    hasher: RandomState,
}

impl Run {
    fn add(&mut self, entry: &HistoryEntry, moved: &[MixerEdit], hidden: &mut HashSet<ChangeId>) {
        let before = self.switches;
        let is_switch = |edit: &MixerEdit| matches!(edit.of, Automated::Mute(_));
        if !entry.is_undone && moved.iter().all(is_switch) {
            for edit in moved.iter().filter(|edit| edit.from != edit.to) {
                self.switches ^= self.hasher.hash_one(edit.of);
            }
            if let Some(&first) = self.states.get(&self.switches) {
                hidden.insert(entry.id);
                for (state, line) in self.lines.drain(first..) {
                    self.states.remove(&state);
                    hidden.extend(line.steps);
                }
                return;
            }
            self.states.insert(before, self.lines.len());
        } else {
            self.states.clear();
            let last = self.lines.last_mut().map(|(_, line)| line);
            if let Some(line) = last.filter(|line| have_same_controls(&line.edits, moved)) {
                line.steps.push(entry.id);
                for (edit, now) in line.edits.iter_mut().zip(moved) {
                    edit.to = now.to;
                }
                return;
            }
        }
        let line = Fold {
            steps: vec![entry.id],
            edits: moved.to_vec(),
        };
        self.lines.push((before, line));
    }

    fn end(&mut self, folds: &mut Folds) {
        self.states.clear();
        for (_, line) in self.lines.drain(..) {
            if let [_, .., newest] = line.steps[..] {
                folds.folded.insert(newest, line);
            }
        }
    }
}

/// In the same order, too, as when faders that belong together are moved again.
fn have_same_controls(a: &[MixerEdit], b: &[MixerEdit]) -> bool {
    (a.iter().map(|edit| edit.of)).eq(b.iter().map(|edit| edit.of))
}

pub fn detail(editor: &Editor, edits: &[MixerEdit]) -> Detail {
    let mut names: Vec<String> = Vec::new();
    for edit in edits {
        let name = match editor.names_of_control(edit.of)[..] {
            [track, bus] => t!("{track}, send to {bus}", track, bus),
            [track] => track.to_owned(),
            _ => continue,
        };
        if !name.is_empty() && !names.contains(&name) {
            names.push(name);
        }
    }
    let value = match edits {
        [edit] => value(edit),
        _ => String::new(),
    };
    Detail {
        of: words::listed(&names),
        value,
    }
}

fn value(edit: &MixerEdit) -> String {
    let change = |text: fn(f64) -> String| match (text(edit.from), text(edit.to)) {
        (from, to) if from == to => to,
        (from, to) => format!("{from} → {to}"),
    };
    match edit.of {
        Automated::Volume(_) | Automated::Level(_) => t!("{db} dB", db = change(decibels)),
        Automated::Pan(_) => change(|pan| pan_text(pan as f32)),
        // The label says whether it is on.
        _ => String::new(),
    }
}

fn decibels(value: f64) -> String {
    db_text(match value <= MIN_VOLUME_DB {
        true => f32::NEG_INFINITY,
        false => value as f32,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::presenters::people::People;
    use crate::presenters::support::Rig;
    use crate::project_window::history_panel::{self as panel, HistoryEvent, HistoryLine};
    use moss_project_model::demo::SplitMix64;
    use moss_project_model::{Change, EditError, Person, PersonId, TrackId, TrackKind, UndoScope};
    use std::collections::BTreeMap;

    /// With the parts of a line behind it, as an open one shows them. The newest comes first.
    fn lines(rig: &Rig) -> Vec<(HistoryLine, usize)> {
        let mut lines: Vec<(HistoryLine, usize)> = Vec::new();
        for line in People::default().history_lines(rig) {
            match (line.fold, lines.last_mut()) {
                (Some(panel::Fold::Part { .. }), Some((_, parts))) => *parts += 1,
                _ => lines.push((line, 0)),
            }
        }
        lines
    }

    fn go_back(rig: &mut Rig, line: &HistoryLine) {
        let back = HistoryEvent::GoBackTo { id: line.id };
        People::default().history_event(rig, &back).unwrap();
    }

    fn track(rig: &mut Rig, name: &str) -> TrackId {
        rig.edit(|e| e.add_track(TrackKind::Audio, name, None))
            .unwrap()
    }

    #[test]
    fn going_back_to_the_current_line_changes_nothing() {
        let mut rig = Rig::untitled("Anna");
        let (bass, keys) = (track(&mut rig, "Bass"), track(&mut rig, "Keys"));
        rig.edit(|e| e.mute_tracks(&[bass], true)).unwrap();
        rig.edit(|e| e.set_volume(keys, -3.0)).unwrap();
        rig.edit(|e| e.mute_tracks(&[bass], false)).unwrap();
        let (current, _) = &lines(&rig)[0];
        go_back(&mut rig, current);
        assert!(!rig.project().track(bass).unwrap().muted);
    }

    #[test]
    fn going_back_to_a_line_takes_back_all_lines_above_it() {
        let mut rig = Rig::untitled("Anna");
        let (bass, keys) = (track(&mut rig, "Bass"), track(&mut rig, "Keys"));
        rig.edit(|e| e.set_volume(bass, -3.0)).unwrap();
        rig.edit(|e| e.set_pan(keys, 1.0)).unwrap();
        rig.edit(|e| e.set_volume(bass, -6.0)).unwrap();
        let lines = lines(&rig);
        assert_eq!(lines[1].0.label, "Change Pan");
        go_back(&mut rig, &lines[1].0);
        let is_at = decibels(rig.project().track(bass).unwrap().volume_db);
        let says = lines[0].0.detail.clone().unwrap().value;
        assert!(
            says.starts_with(&format!("{is_at} →")),
            "{says}, not {is_at}"
        );
    }

    /// Whoever undoes the newest line there keeps what the alternative began with.
    #[test]
    fn a_line_ends_where_an_alternative_begins() {
        let mut rig = Rig::new("Anna");
        let bass = track(&mut rig, "Bass");
        rig.edit(|e| e.set_volume(bass, -3.0)).unwrap();
        for (name, db) in [("Slow", -6.0), ("Slower", -9.0)] {
            rig.new_alternative(name).unwrap();
            rig.edit(|e| e.set_volume(bass, db)).unwrap();
        }
        let mut people = People::default();
        let lines = people.history_lines(&rig);
        assert!(lines.iter().all(|line| line.fold.is_none()));
        let undo = HistoryEvent::Undo { id: lines[0].id };
        people.history_event(&mut rig, &undo).unwrap();
        assert_eq!(rig.project().track(bass).unwrap().volume_db, -6.0);
    }

    /// Where all faders, pan knobs, mute switches and sends stand.
    fn mixer(rig: &Rig) -> BTreeMap<Automated, f64> {
        let project = rig.project();
        let mut all = Vec::new();
        for track in project.strips_in_order() {
            let id = track.id;
            all.extend([
                Automated::Volume(id),
                Automated::Pan(id),
                Automated::Mute(id),
            ]);
            all.extend((project.sends(id).iter()).map(|send| Automated::Level(send.id)));
        }
        let value = |of| Some((of, project.fixed_value(of)?));
        all.into_iter().filter_map(value).collect()
    }

    fn do_something(e: &mut Editor, rng: &mut SplitMix64) -> Result<(), EditError> {
        let tracks: Vec<_> = (e.project().strips_in_order().iter().map(|it| it.id)).collect();
        // Mostly the same ones, so that some steps can share a line.
        let track = tracks[rng.below(2) as usize];
        let sends = tracks.iter().flat_map(|it| e.project().sends(*it));
        let sends: Vec<_> = sends.map(|send| send.id).collect();
        let db = -(rng.below(300) as f64) / 10.0;
        // Undo and Go Back must not take the tracks away.
        let edits = e.mixer_edits();
        let mut steps = e.history();
        steps.retain(|step| edits.contains_key(&step.id));
        let is_mine = |step: &HistoryEntry| step.author.person == e.me() && !step.is_undone;
        if !steps.iter().any(is_mine) {
            return e.set_volume(track, db);
        }
        let step = steps[rng.below(steps.len() as u64) as usize].id;
        match rng.below(24) {
            0..=4 => e.set_volume(track, db),
            5 => e.set_pan(track, db / 30.0),
            6..=12 => {
                let is_muted = e.project().track(track).is_some_and(|it| it.muted);
                e.mute_tracks(&[track], !is_muted)
            }
            13 => e.mute_tracks(&tracks[..2], rng.below(2) == 0),
            14..=16 => e.group_for_mixer("Change Volume", |e| {
                e.set_volume(tracks[0], db)?;
                e.set_volume(tracks[1], db - 1.0)
            }),
            17 => e.set_send_level(sends[0], db),
            18 | 19 => e.undo(UndoScope::Everything).map(drop),
            20 => e.redo(UndoScope::Everything).map(drop),
            21 => e.undo_changes(&[step]).map(drop),
            22 => e.go_back_to(step),
            _ => e.rename_track(tracks[2], &format!("Track {db}")),
        }
    }

    /// Sends what is new, and gets what the others have done.
    fn meet(server: &mut Vec<Change>, e: &mut Editor) -> Result<(), EditError> {
        server.extend(e.unsent().cloned().collect::<Vec<_>>());
        let news = (1..).zip(server.iter().cloned());
        e.receive(news.skip(e.seen() as usize).collect::<Vec<_>>())
    }

    /// Two people, who are not always connected. On the way up from line to line, the mixer
    /// changes as the lines say, and in no other way.
    #[test]
    fn each_line_says_what_has_changed_since_the_line_below_it() {
        let (mut together, mut hidden) = (0, 0);
        for seed in 0..600 {
            let mut rng = SplitMix64(seed);
            let mut rig = Rig::untitled("Anna");
            for name in ["Bass", "Drums", "Keys"] {
                let track = track(&mut rig, name);
                rig.edit(|e| e.add_send_to_new_bus(track, "Reverb"))
                    .unwrap();
            }
            let mut ben = Editor::in_memory(Person {
                id: PersonId::generate(),
                name: "Ben".into(),
                colour: None,
            });
            let mut server = Vec::new();
            rig.edit(|e| meet(&mut server, e)).unwrap();
            meet(&mut server, &mut ben).unwrap();
            for _ in 0..40 {
                // Some are refused, such as undo when there is nothing to undo.
                match rng.below(3) {
                    0 => drop(do_something(&mut ben, &mut rng)),
                    _ => drop(rig.edit(|e| do_something(e, &mut rng))),
                }
                match rng.below(6) {
                    0 => meet(&mut server, &mut ben).unwrap(),
                    1 => rig.edit(|e| meet(&mut server, e)).unwrap(),
                    _ => {}
                }
            }

            let now = mixer(&rig);
            let steps = rig.history().len();
            let edits = rig.editor().mixer_edits();
            let lines = lines(&rig);
            let parts: usize = lines.iter().map(|(_, parts)| parts.saturating_sub(1)).sum();
            together += parts;
            hidden += steps - lines.len() - parts;
            let (current, _) = lines.iter().find(|(line, _)| !line.undone).unwrap();
            go_back(&mut rig, current);
            assert_eq!(mixer(&rig), now, "seed {seed}: the current line");
            assert_eq!(rig.history().len(), steps, "seed {seed}");
            let mut below: Option<BTreeMap<_, _>> = None;
            for (line, _) in lines.iter().rev() {
                go_back(&mut rig, line);
                let here = mixer(&rig);
                let before = below.replace(here.clone()).unwrap_or_default();
                let moves = edits.get(&ChangeId::from_bytes(line.id));
                let is_known = moves.is_some() || line.label.starts_with("Rename Track");
                if !is_known {
                    continue;
                }
                let of: Vec<_> = moves.into_iter().flatten().map(|edit| edit.of).collect();
                let others = |at: &BTreeMap<Automated, f64>| {
                    let mut others = at.clone();
                    others.retain(|other, _| !of.contains(other));
                    others
                };
                let what = format!("seed {seed}: {} {:?}", line.label, line.detail);
                assert_eq!(others(&here), others(&before), "{what}");
                let is_crossed = moves.into_iter().flatten().any(|edit| edit.is_crossed);
                if line.conflict || is_crossed {
                    // It says what its author had in front of them.
                    continue;
                }
                let edit = |of: &Automated| MixerEdit {
                    of: *of,
                    from: before[of],
                    to: here[of],
                    is_crossed: false,
                };
                let is = of.iter().map(edit).collect::<Vec<_>>();
                let is = moves.map(|_| detail(rig.editor(), &is).value);
                let says = line.detail.as_ref().map(|detail| detail.value.clone());
                assert_eq!(says, is, "{what}");
            }
        }
        assert!(together > 100 && hidden > 100, "{together} and {hidden}");
    }
}
