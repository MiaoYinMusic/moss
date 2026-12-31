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
/// A line can go on behind them, because that is still true then. A switch that somebody else had
/// put there is not as before, because they cannot undo that any more.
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
            match moved.iter().any(|edit| edit.was_theirs) {
                true => self.states.clear(),
                false => drop(self.states.insert(before, self.lines.len())),
            }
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
            [track, bus] => t!("{track} to {bus}", track, bus),
            [track] => track.to_owned(),
            _ => continue,
        };
        if !name.is_empty() && !names.contains(&name) {
            names.push(name);
        }
    }
    Detail {
        of: words::listed(&names),
        value: value(edits),
    }
}

/// Mute switches that belong together go the same way in one step, which is only called
/// “Change Mute”. That label is shared, so the better one is just for the window.
pub fn label_of_switches(label: &str, edits: &[MixerEdit]) -> Option<String> {
    let is_muted = edits.first().filter(|_| label == "Change Mute")?.to;
    let all = edits.iter().all(|edit| edit.to == is_muted);
    all.then(|| Editor::mute_label(edits.len(), is_muted > 0.0))
}

/// Several controls say it if it is true of all: from where to where, or else how far.
fn value(edits: &[MixerEdit]) -> String {
    let Some(first) = edits.first() else {
        return String::new();
    };
    let is_fader = |edit: &MixerEdit| matches!(edit.of, Automated::Volume(_) | Automated::Level(_));
    let is_pan = |edit: &MixerEdit| matches!(edit.of, Automated::Pan(_));
    let is_near = |a: f64, b: f64| (a - b).abs() < 0.001;
    let is_same = |edit: &MixerEdit| is_near(edit.from, first.from) && is_near(edit.to, first.to);
    let change = |text: fn(f64) -> String| match (text(first.from), text(first.to)) {
        (from, to) if from == to => to,
        (from, to) => format!("{from} → {to}"),
    };
    let way = first.to - first.from;
    // There is none from silence.
    let is_as_far = |edit: &MixerEdit| {
        edit.from.min(edit.to) > MIN_VOLUME_DB && is_near(edit.to - edit.from, way)
    };
    if edits.iter().all(|edit| is_fader(edit) && is_same(edit)) {
        t!("{db} dB", db = change(decibels))
    } else if edits.iter().all(|edit| is_pan(edit) && is_same(edit)) {
        change(|pan| pan_text(pan as f32))
    } else if edits.iter().all(|edit| is_fader(edit) && is_as_far(edit)) {
        t!("by {db} dB", db = format!("{way:+.1}"))
    } else {
        // The label says whether a mute switch is on.
        String::new()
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
    use moss_project_model::{
        Agent, Author, Change, EditError, Person, PersonId, TrackId, TrackKind, UndoScope,
    };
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

    #[test]
    fn faders_that_move_together_show_how_far() {
        let mut rig = Rig::untitled("Anna");
        let tracks = ["Bass", "Drums", "Keys"].map(|name| track(&mut rig, name));
        let mut newest = |label: &str, edits: &dyn Fn(&mut Editor) -> Result<(), EditError>| {
            rig.edit(|e| e.group_for_mixer(label, edits)).unwrap();
            let (line, _) = lines(&rig).swap_remove(0);
            (line.label, line.detail.unwrap().value)
        };
        let mut moved = |to: [f64; 3]| {
            let all = |e: &mut Editor| {
                let mut faders = tracks.iter().zip(to);
                faders.try_for_each(|(track, db)| e.set_volume(*track, db))
            };
            newest("Change Volume", &all).1
        };
        assert_eq!(moved([-3.0; 3]), "0.0 → -3.0 dB");
        assert_eq!(moved([-3.0, -6.0, -9.0]), "");
        assert_eq!(moved([-1.5, -4.5, -7.5]), "by +1.5 dB");
        // This one shares a line with the one before.
        assert_eq!(moved([-2.5, -5.5, -8.5]), "by +0.5 dB");
        assert_eq!(moved([-2.5, -6.5, f64::NEG_INFINITY]), "");
        // Silence is at -96 dB, but nobody would say so.
        assert_eq!(moved([-1.5, -5.5, -95.0]), "");
        assert_eq!(moved([-1.5, -5.5, -5.0]), "-95.0 → -5.0 dB");
        let mut switched = |to: [bool; 3]| {
            let all = |e: &mut Editor| {
                let mut switches = tracks.iter().zip(to);
                switches.try_for_each(|(track, muted)| e.mute_tracks(&[*track], muted))
            };
            newest("Change Mute", &all).0
        };
        assert_eq!(switched([true, true, true]), "Mute 3 Tracks");
        assert_eq!(switched([false, true, false]), "Unmute 2 Tracks");
        assert_eq!(switched([true, true, false]), "Mute Track");
        assert_eq!(switched([false, true, true]), "Change Mute");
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

    fn ben() -> Editor {
        Editor::in_memory(Person {
            id: PersonId::generate(),
            name: "Ben".into(),
            colour: None,
        })
    }

    /// Otherwise nothing in the window says why Anna cannot undo hers.
    #[test]
    fn a_switch_of_somebody_else_is_not_as_before_once_it_has_been_moved() {
        let mut rig = Rig::untitled("Anna");
        let bass = track(&mut rig, "Bass");
        let (mut server, mut ben) = (Vec::new(), ben());
        let mut both_meet = |rig: &mut Rig, ben: &mut Editor| {
            meet(&mut server, ben).unwrap();
            rig.edit(|e| meet(&mut server, e)).unwrap();
            meet(&mut server, ben).unwrap();
        };
        both_meet(&mut rig, &mut ben);
        rig.edit(|e| e.mute_tracks(&[bass], true)).unwrap();
        both_meet(&mut rig, &mut ben);
        for muted in [false, true, false, true] {
            ben.mute_tracks(&[bass], muted).unwrap();
        }
        both_meet(&mut rig, &mut ben);
        let mut people = People::default();
        let lines = people.history_lines(&rig);
        let shown = lines
            .iter()
            .map(|line| (line.label.as_str(), line.person.you));
        // Ben has done the same twice, and the second time changes nothing.
        let ends = [("Mute Track", false), ("Unmute Track", false)];
        let expected = [ends[0], ends[1], ("Mute Track", true)];
        assert_eq!(shown.take(3).collect::<Vec<_>>(), expected);
        let undo = HistoryEvent::Undo { id: lines[2].id };
        let refused = people.history_event(&mut rig, &undo).unwrap_err();
        assert!(refused.contains("Ben has "), "{refused}");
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
            let (mut server, mut ben) = (Vec::new(), ben());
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
                    was_theirs: false,
                };
                let is = of.iter().map(edit).collect::<Vec<_>>();
                let is = moves.map(|_| detail(rig.editor(), &is).value);
                let says = line.detail.as_ref().map(|detail| detail.value.clone());
                assert_eq!(says, is, "{what}");
            }
        }
        assert!(together > 100 && hidden > 100, "{together} and {hidden}");
    }

    fn step(n: u8, moved: &[(Automated, f64, f64)]) -> (HistoryEntry, Vec<MixerEdit>) {
        let entry = HistoryEntry {
            id: ChangeId::from_bytes([n; 16]),
            author: Author {
                person: PersonId::from_bytes([1; 16]),
                agent: None,
            },
            kind: ChangeKind::Mixer,
            label: String::new(),
            is_undone: false,
            unix_ms: 0,
            made_in: ChangeId::MAIN,
        };
        let edit = |&(of, from, to)| MixerEdit {
            of,
            from,
            to,
            is_crossed: false,
            was_theirs: false,
        };
        (entry, moved.iter().map(edit).collect())
    }

    /// Of steps that follow each other: how many each line with several of them has, and the
    /// place of those without a line.
    fn folded(steps: Vec<(HistoryEntry, Vec<MixerEdit>)>, conflict: bool) -> (Vec<usize>, Vec<u8>) {
        let edits = steps.iter().map(|(entry, edits)| (entry.id, edits.clone()));
        let edits = edits.collect();
        let history: Vec<_> = steps.into_iter().map(|(entry, _)| entry).collect();
        let last = history.last().filter(|_| conflict).map(|entry| entry.id);
        let folds = fold(&history, &edits, &last.into_iter().collect());
        let mut hidden: Vec<_> = folds.hidden.iter().map(|id| id.to_bytes()[0]).collect();
        hidden.sort_unstable();
        let folded = folds.folded.values().map(|fold| fold.steps.len());
        (folded.collect(), hidden)
    }

    #[test]
    fn what_ends_a_line() {
        let track = TrackId::OUTPUT;
        let (volume, pan) = (Automated::Volume(track), Automated::Pan(track));
        let steps = || {
            vec![
                step(1, &[(volume, 0., -3.)]),
                step(2, &[(volume, -3., -6.)]),
            ]
        };
        let nobody: [usize; 0] = [];
        assert_eq!(folded(steps(), false).0, [2]);
        assert_eq!(folded(steps(), true).0, nobody, "a conflict");
        let mut short = steps();
        short[1].0.unix_ms = PAUSE_MS;
        assert_eq!(folded(short, false).0, [2], "a short pause");

        type Change = fn(&mut [(HistoryEntry, Vec<MixerEdit>)]);
        let changes: [(&str, Change); 8] = [
            ("a long pause", |it| it[1].0.unix_ms = PAUSE_MS + 1),
            ("two people", |it| {
                it[1].0.author.person = PersonId::from_bytes([2; 16]);
            }),
            ("an agent", |it| {
                for (entry, _) in it {
                    entry.author.agent = Some(Agent {
                        task: 1,
                        name: "Claude".into(),
                    });
                }
            }),
            ("the newer one is undone", |it| it[1].0.is_undone = true),
            ("the older one is undone", |it| it[0].0.is_undone = true),
            ("the author did not know it", |it| {
                it[1].1[0].is_crossed = true
            }),
            ("an alternative begins", |it| {
                it[1].0.made_in = ChangeId::from_bytes([9; 16]);
            }),
            ("no edit", |it| it[1].0.kind = ChangeKind::Save),
        ];
        for (what, change) in changes {
            let mut steps = steps();
            change(&mut steps);
            assert_eq!(folded(steps, false).0, nobody, "{what}");
        }
        let both = step(2, &[(volume, -3., -6.), (pan, 0., 1.)]);
        let one = step(3, &[(volume, -6., -9.)]);
        let steps = vec![steps().remove(0), both, one];
        assert_eq!(
            folded(steps, false).0,
            nobody,
            "not all of the same controls"
        );
    }

    #[test]
    fn only_mute_switches_that_are_as_before_leave_no_line() {
        let [a, b] = [1, 2].map(|raw| Automated::Mute(TrackId::from_raw(raw)));
        let muted = |of| [(of, 0., 1.)];
        let heard = |of| [(of, 1., 0.)];
        let volume = Automated::Volume(TrackId::OUTPUT);
        let none = (vec![], vec![]);
        for (steps, expected) in [
            (vec![muted(a), heard(a)], (vec![], vec![1, 2])),
            (vec![heard(a), muted(a)], (vec![], vec![1, 2])),
            (vec![muted(a), heard(a), muted(a)], (vec![], vec![1, 2])),
            (
                vec![muted(a), muted(b), heard(a), heard(b)],
                (vec![], vec![1, 2, 3, 4]),
            ),
            (vec![muted(a), muted(b), heard(b)], (vec![], vec![2, 3])),
            (vec![muted(a), muted(b), heard(a)], none.clone()),
            (vec![muted(a), [(volume, 0., -3.)], heard(a)], none),
            // It has been somewhere else, and somebody may want to go there again.
            (
                vec![[(volume, 0., -3.)], [(volume, -3., 0.)]],
                (vec![2], vec![]),
            ),
        ] {
            let what = format!("{steps:?}");
            let steps = (1..).zip(&steps).map(|(n, moved)| step(n, moved));
            assert_eq!(folded(steps.collect(), false), expected, "{what}");
        }
        let mut undone = vec![step(1, &muted(a)), step(2, &heard(a))];
        undone
            .iter_mut()
            .for_each(|(entry, _)| entry.is_undone = true);
        assert_eq!(folded(undone, false), (vec![2], vec![]));
    }
}
