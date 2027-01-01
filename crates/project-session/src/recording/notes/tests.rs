//! Check note timing at loop boundaries and when playback stalls.
//!
//! Moments that are hard to meet with a real engine. Everything else is in
//! `tests/recording.rs`.

use moss_project_model::{ClipTarget, Person, PersonId};

use super::*;

const BEAT: Ticks = TICKS_PER_QUARTER;
const BAR: Ticks = 4 * BEAT;
const ON: NoteKind = NoteKind::On { velocity: 1.0 };
const PEDAL_DOWN: NoteKind = pedal(1.0);
const PEDAL_UP: NoteKind = pedal(0.0);

const fn pedal(value: f32) -> NoteKind {
    let controller = 64;
    NoteKind::Control { controller, value }
}

fn heard(pass: u32, tick: Ticks) -> Option<Heard> {
    Some(Heard {
        tick: tick as f64,
        pass,
        seeks: 0,
        playing: true,
    })
}

struct Player {
    editor: Editor,
    track: TrackId,
    cycle: Option<(Ticks, Ticks)>,
    take: NoteTake,
}

impl Player {
    /// Records from `from` on, after a bar of count-in, or while playing.
    fn new(from: Ticks, counts_in: bool, now: Option<Heard>) -> Self {
        let me = Person {
            id: PersonId::generate(),
            name: "Anna".into(),
            colour: None,
        };
        let mut editor = Editor::in_memory(me);
        let add = editor.add_track(TrackKind::Instrument, "Keys", None);
        let track = add.unwrap();
        let beginning = Beginning {
            track,
            track_name: "Keys".into(),
            from,
            punch: None,
            starts_at: counts_in.then_some(from - BAR),
            first_pass: if counts_in {
                0
            } else {
                now.map_or(0, |h| h.pass)
            },
            waits_for_old: counts_in && now.is_some_and(|h| h.playing),
            grid: None,
            overlapping: OverlappingMidi::Merge,
        };
        let bars = editor.project().bars().clone();
        Self {
            take: NoteTake::new(beginning, bars, &HeldMidiInput::default()),
            editor,
            track,
            cycle: None,
        }
    }

    /// Something is played while this is heard.
    fn play(&mut self, kind: NoteKind, key: u8, heard: Option<Heard>) {
        let sought = self.take.starts_at as f64;
        let playhead = heard.map_or(sought, |heard| heard.tick);
        self.play_at(kind, key, heard, playhead);
    }

    fn play_at(&mut self, kind: NoteKind, key: u8, heard: Option<Heard>, playhead: f64) {
        self.take.look(heard, playhead, self.cycle);
        self.take.play(&Played {
            kind,
            key,
            from: None,
            heard,
        });
    }

    fn played(&mut self) -> Vec<(Ticks, Ticks, u8)> {
        self.take.land(&mut self.editor).unwrap();
        self.music()
    }

    /// Records takes from the start of a cycle over `bars` bars on.
    fn of_takes(bars: Ticks) -> Self {
        let mut player = Self::new(0, true, None);
        player.take.overlapping = OverlappingMidi::TakeFolder;
        player.cycle = Some((0, bars * BAR));
        player
    }

    /// Plays a note for half a beat.
    fn tap(&mut self, key: u8, pass: u32, tick: Ticks) {
        self.play(ON, key, heard(pass, tick));
        self.play(NoteKind::Off, key, heard(pass, tick + BEAT / 2));
    }

    /// The keys of each take of each region, and the name of the one that plays.
    fn takes(&self) -> Vec<(Vec<Vec<u8>>, String)> {
        let project = self.editor.project();
        let mut clips: Vec<_> = project.clips_on(self.track).collect();
        clips.sort_by_key(|clip| clip.start);
        let keys = |source| project.notes(source).iter().map(|n| n.key).collect();
        let takes = clips.into_iter().map(|clip| match project.takes_of(clip) {
            Some(folder) => {
                let name = folder.name_of(clip.chosen.unwrap().choice).to_owned();
                (folder.takes.iter().map(|t| keys(t.source)).collect(), name)
            }
            None => (vec![keys(clip.source)], String::new()),
        });
        takes.collect()
    }

    fn regions(&self) -> Vec<(Ticks, Ticks)> {
        let clips = self.editor.project().clips_on(self.track);
        let mut places: Vec<_> = clips.map(|clip| (clip.start, clip.end())).collect();
        places.sort_unstable();
        places
    }
}

#[test]
fn what_is_still_heard_from_before_is_not_recorded() {
    // Somebody stops in the middle of the count-in to come, and records at once.
    let old = heard(0, BAR + 2 * BEAT);
    let mut player = Player::new(2 * BAR, true, old);
    let playhead = BAR as f64;
    player.play_at(ON, 50, old, playhead);
    player.play_at(NoteKind::Off, 50, heard(0, BAR + 3 * BEAT), playhead);
    player.play(ON, 60, heard(0, 2 * BAR));
    player.play(NoteKind::Off, 60, heard(0, 2 * BAR + BEAT));
    assert_eq!(player.played(), [(2 * BAR, 2 * BAR + BEAT, 60)]);
}

#[test]
fn what_is_played_while_the_output_is_gone_stays_where_the_music_stopped() {
    let mut player = Player::new(0, true, None);
    player.play(ON, 60, heard(0, BEAT));
    player.play(NoteKind::Off, 60, heard(0, 2 * BEAT));
    player.play(ON, 62, heard(0, 3 * BEAT));
    player.play(NoteKind::Off, 62, None);
    player.play(ON, 64, None);
    player.play(NoteKind::Off, 64, heard(0, BAR));
    let expected = [
        (BEAT, 2 * BEAT, 60),
        (3 * BEAT, 3 * BEAT + SHORTEST, 62),
        (3 * BEAT, BAR, 64),
    ];
    assert_eq!(player.played(), expected);
}

#[test]
fn a_key_that_is_held_over_a_whole_pass_sounds_until_the_jump() {
    let mut player = Player::new(0, true, None);
    player.cycle = Some((0, BAR));
    player.play(PEDAL_DOWN, 0, heard(0, BEAT));
    player.play(ON, 60, heard(0, 2 * BEAT));
    player.play(NoteKind::Off, 60, heard(2, BEAT));
    player.play(PEDAL_UP, 0, heard(2, BEAT));
    assert_eq!(player.take.pass(), 2);
    assert_eq!(player.played(), [(2 * BEAT, BAR, 60)]);
    // The pedal goes up at the jump, and is down again after it.
    let controls = player.editor.project().performance(player.track).controls;
    assert_eq!(controls.first().unwrap().amount, 1.0);
    assert_eq!(controls.last().unwrap().amount, 0.0);
}

#[test]
fn a_cycle_that_is_joined_on_the_way_is_filled_from_its_start() {
    // Two bars repeat, and recording begins in the second one, in a region.
    let mut player = Player::new(BAR + BEAT, false, heard(4, BAR + BEAT));
    player.cycle = Some((0, 2 * BAR));
    let region = player.editor.add_midi_clip(player.track, BAR, BAR, "");
    region.unwrap();
    for (key, pass, tick) in [(60, 4, BAR + 2 * BEAT), (62, 5, BEAT), (64, 5, BAR)] {
        player.play(ON, key, heard(pass, tick));
        player.play(NoteKind::Off, key, heard(pass, tick + BEAT));
    }
    let expected = [
        (BEAT, 2 * BEAT, 62),
        (BAR, BAR + BEAT, 64),
        (BAR + 2 * BEAT, BAR + 3 * BEAT, 60),
    ];
    assert_eq!(player.played(), expected);
    assert_eq!(player.regions(), [(0, 2 * BAR), (BAR, 2 * BAR)]);
}

#[test]
fn quantizing_a_recording_keeps_the_attack_inside_the_pass() {
    for looping in [true, false] {
        let mut player = Player::new(0, true, None);
        let region = player
            .editor
            .add_midi_clip(player.track, 0, BAR, "")
            .unwrap();
        let edge = if looping {
            player
                .editor
                .loop_clips(&[region], Loop::Until(4 * BAR))
                .unwrap();
            BAR
        } else {
            let edge = BAR - BEAT / 16;
            player.editor.trim_right(&[(region, edge)]).unwrap();
            edge
        };
        player.take.grid = Some(BEAT);
        let start = BAR - BEAT / 4;
        let end = BAR - BEAT / 8;
        player.play(ON, 60, heard(0, start));
        player.play(NoteKind::Off, 60, heard(0, end));
        let played = player.played();
        assert_eq!(played.len(), if looping { 4 } else { 1 });
        assert_eq!(played[0], (start, end, 60));
        assert_eq!(player.regions(), [(0, edge)]);
    }
}

#[test]
fn recording_behind_a_loop_does_not_make_the_loop_longer() {
    let mut player = Player::new(0, true, None);
    let region = player.editor.add_midi_clip(player.track, 0, BAR, "");
    let region = region.unwrap();
    (player.editor)
        .loop_clips(&[region], Loop::Until(4 * BAR))
        .unwrap();
    for (key, tick) in [(60, BEAT), (62, BAR + BEAT)] {
        player.play(ON, key, heard(0, tick));
        player.play(NoteKind::Off, key, heard(0, tick + BEAT));
    }
    let played = player.played();
    // The first note repeats in each pass of the loop, the second does not.
    let count = |key| played.iter().filter(|note| note.2 == key).count();
    assert_eq!((count(60), count(62)), (4, 1), "{played:?}");
    assert_eq!(player.regions(), [(0, BAR), (BAR, 2 * BAR)]);
}

#[test]
fn the_engine_gets_the_next_pass_before_it_begins() {
    let mut player = Player::new(0, true, None);
    player.cycle = Some((0, BAR));
    let repeated = |player: &Player| player.take.repeated().unwrap().notes;
    player.play(ON, 60, heard(0, 0));
    assert!(repeated(&player).is_empty(), "the engine works on it");
    player.take.look(heard(0, BEAT), 0.0, player.cycle);
    let held = repeated(&player);
    assert_eq!((held[0].start, held[0].length), (0, BAR));
    player.play(NoteKind::Off, 60, heard(0, 2 * BEAT));
    assert_eq!(repeated(&player)[0].length, 2 * BEAT);
    // Without a cycle, nothing comes again.
    let player = Player::new(0, true, None);
    assert!(player.take.repeated().is_none());
}

#[test]
fn messages_that_are_no_controllers_are_not_recorded() {
    let mut player = Player::new(0, true, None);
    let all_notes_off = NoteKind::Control {
        controller: 123,
        value: 0.0,
    };
    player.play(all_notes_off, 0, heard(0, BEAT));
    assert_eq!(player.take.land(&mut player.editor).unwrap(), []);
    assert!(player.regions().is_empty());
}

#[test]
fn quantizing_after_a_seam_respects_the_next_region_too() {
    let mut player = Player::new(0, true, None);
    for start in [0, BAR] {
        let id = player
            .editor
            .add_midi_clip(player.track, start, BAR, "")
            .unwrap();
        player.editor.loop_clips(&[id], Loop::UntilNext).unwrap();
    }
    player.take.grid = Some(BEAT);
    let start = 2 * BAR - BEAT / 4;
    let end = 2 * BAR - BEAT / 8;
    player.play(ON, 60, heard(0, start));
    player.play(NoteKind::Off, 60, heard(0, end));
    assert_eq!(player.played(), [(start, end, 60)]);
}

#[test]
fn quantizing_over_a_seam_plays_what_the_preview_showed() {
    let mut player = Player::new(0, true, None);
    for start in [0, BAR] {
        let id = player
            .editor
            .add_midi_clip(player.track, start, BAR, "")
            .unwrap();
        player.editor.loop_clips(&[id], Loop::UntilNext).unwrap();
    }
    player.take.grid = Some(BEAT);
    player.play(ON, 60, heard(0, BAR - BEAT / 4));
    player.play(NoteKind::Off, 60, heard(0, BAR + BEAT / 2));
    let shown: Vec<_> = (player.take.notes().iter()).map(|n| n.start).collect();
    assert_eq!(shown, [BAR]);
    let played: Vec<_> = player.played().iter().map(|n| n.0).collect();
    assert_eq!(played, shown);
}

#[test]
fn quantizing_an_early_note_over_a_whole_short_loop_does_not_lose_it() {
    let start = 3 * BEAT / 4;
    let mut player = Player::new(start, true, None);
    let id = player
        .editor
        .add_midi_clip(player.track, start, BEAT / 4, "")
        .unwrap();
    player.editor.loop_clips(&[id], Loop::UntilNext).unwrap();
    player.take.grid = Some(BEAT);
    player.play(ON, 60, heard(0, 5 * BEAT / 8));
    player.play(NoteKind::Off, 60, heard(0, 7 * BEAT / 8));
    assert!(!player.played().is_empty());
}

// ---- takes -----------------------------------------------------------------

#[test]
fn each_pass_that_was_played_is_a_take() {
    let mut player = Player::of_takes(2);
    player.tap(60, 0, BEAT);
    // In the third pass, somebody only listens and lets go of the pedal.
    player.play(PEDAL_DOWN, 0, heard(1, BEAT));
    player.tap(62, 1, 2 * BEAT);
    player.play(PEDAL_UP, 0, heard(2, BEAT));
    assert_eq!(player.take.shown(&mut player.editor, false).1, Some(2));
    player.tap(64, 3, BAR + 2 * BEAT);
    assert_eq!(player.take.shown(&mut player.editor, false).1, Some(3));
    let expected = [(BAR + 2 * BEAT, BAR + 2 * BEAT + BEAT / 2, 64)];
    assert_eq!(player.played(), expected);
    let takes = vec![vec![60], vec![62], vec![64]];
    assert_eq!(player.takes(), [(takes, "Take 3".to_owned())]);
    assert_eq!(player.regions(), [(0, 2 * BAR)]);
}

#[test]
fn the_preview_counts_a_controller_take_in_the_other_half_of_a_folder() {
    let mut p = Player::of_takes(2);
    let clip = p.editor.add_midi_clip(p.track, 0, 2 * BAR, "").unwrap();
    let first = NewMidiTake {
        start: 0,
        end: 2 * BAR,
        notes: vec![NewNote {
            hold: Default::default(),
            start: BEAT,
            length: BEAT,
            key: 40,
            velocity: 100,
        }],
        ..NewMidiTake::default()
    };
    p.editor
        .record_midi_takes(p.track, Some(clip), &[first], Some(0))
        .unwrap();
    let right = p.editor.split_clips(&[clip], BAR).unwrap()[0];
    p.tap(60, 0, BEAT);
    assert_eq!(p.take.shown(&mut p.editor, false).1, Some(3));
    let wheel = NoteKind::Control {
        controller: 1,
        value: 0.5,
    };
    p.play(wheel, 0, heard(0, BAR + BEAT));
    assert_eq!(p.take.shown(&mut p.editor, false).1, Some(4));
    assert_eq!(p.take.shown(&mut p.editor, true).1, Some(4));
    p.played();
    let project = p.editor.project();
    let folder = project.takes_of(project.clip(right).unwrap()).unwrap();
    assert_eq!(folder.takes.last().unwrap().name, "Take 4");
}

#[test]
fn the_preview_recounts_takes_when_a_region_is_deleted() {
    use moss_project_model::UndoScope;

    let mut p = Player::of_takes(1);
    let clip = p.region_with_note(0, 40);
    p.tap(60, 0, BEAT);
    assert_eq!(p.take.shown(&mut p.editor, false).1, Some(2));
    p.editor.delete_clips(&[clip]).unwrap();
    assert_eq!(p.take.shown(&mut p.editor, true).1, Some(1));
    p.editor.undo(UndoScope::Edits).unwrap();
    assert_eq!(p.take.shown(&mut p.editor, true).1, Some(2));
    p.editor.redo(UndoScope::Edits).unwrap();
    assert_eq!(p.take.shown(&mut p.editor, true).1, Some(1));
    p.played();
    assert_eq!(p.takes()[0], (vec![vec![60]], String::new()));
}

#[test]
fn a_last_pass_that_was_cut_off_in_its_first_bar_does_not_play() {
    let mut player = Player::of_takes(2);
    for (key, pass) in [(60, 0), (62, 1), (64, 2)] {
        player.tap(key, pass, BEAT);
    }
    let (shown, number) = player.take.shown(&mut player.editor, true);
    assert_eq!(shown[0].key, 62);
    assert_eq!(number, Some(3));
    let played = player.played();
    assert_eq!(played, [(BEAT, BEAT + BEAT / 2, 62)]);
    let takes = vec![vec![60], vec![62], vec![64]];
    assert_eq!(player.takes(), [(takes, "Take 2".to_owned())]);

    // Nor is the only one left out, or one that is longer.
    let mut player = Player::of_takes(2);
    player.tap(60, 0, BEAT);
    assert_eq!(player.played().len(), 1);
    let mut player = Player::of_takes(2);
    player.tap(60, 0, BEAT);
    player.tap(62, 1, BAR);
    assert_eq!(player.played(), [(BAR, BAR + BEAT / 2, 62)]);
}

#[test]
fn while_a_take_is_played_nothing_else_of_its_track_is_heard() {
    let mut player = Player::of_takes(1);
    player.play(ON, 60, heard(0, 0));
    let now = |player: &Player| player.take.repeated().unwrap();
    let silent = |start, end| Unsaved {
        silences: Some((start, end)),
        ..Unsaved::default()
    };
    assert_eq!(now(&player), silent(0, BAR));
    player.tap(62, 1, BEAT);
    assert_eq!(now(&player), silent(0, BAR), "not even the pass before");
    let shown = |player: &mut Player| -> Vec<u8> {
        let (notes, _) = player.take.shown(&mut player.editor, false);
        notes.into_iter().map(|note| note.key).collect()
    };
    assert_eq!(shown(&mut player), [62]);
    // Without a cycle, nobody knows yet where it will end.
    player.cycle = None;
    player.take.look(heard(1, 2 * BEAT), 0.0, None);
    let mut player = Player::new(BAR, true, None);
    player.take.overlapping = OverlappingMidi::TakeFolder;
    player.tap(60, 0, BAR + BEAT);
    assert_eq!(now(&player), silent(BAR, MAX_TIME));
    let (shown, _) = player.take.shown(&mut player.editor, true);
    assert_eq!((shown[0].start, shown[0].length), (BAR + BEAT, BEAT / 2));
}

#[test]
fn every_take_begins_with_the_controllers_as_they_are() {
    let mut player = Player::of_takes(1);
    let cutoff = NoteKind::Control {
        controller: 74,
        value: 0.5,
    };
    player.play(cutoff, 0, heard(0, BEAT));
    player.play(PEDAL_DOWN, 0, heard(0, BEAT));
    player.tap(60, 0, 2 * BEAT);
    player.tap(62, 1, 2 * BEAT);
    player.play(PEDAL_UP, 0, heard(1, 3 * BEAT));
    player.take.look(heard(2, BEAT), 0.0, player.cycle);
    player.played();
    let controls = player.editor.project().performance(player.track).controls;
    let controls: Vec<_> = controls
        .iter()
        .map(|c| (c.tick, c.kind, c.amount))
        .collect();
    let [cutoff, pedal] = [74, 64].map(ControlKind::Controller);
    for expected in [(0, cutoff, 0.5), (0, pedal, 1.0), (3 * BEAT, pedal, 0.0)] {
        assert!(controls.contains(&expected), "{expected:?} in {controls:?}");
    }
}

#[test]
fn a_recording_over_several_regions_makes_takes_of_each_of_them() {
    let mut player = Player::of_takes(4);
    for (start, length, key) in [(0, BAR, 40), (2 * BAR, 2 * BAR, 41)] {
        let clip = (player.editor).add_midi_clip(player.track, start, length, "");
        let clip = player.editor.project().clip(clip.unwrap()).unwrap().source;
        let note = NewNote {
            hold: Default::default(),
            start: 0,
            length: BEAT,
            key,
            velocity: 100,
        };
        player.editor.add_notes(clip, &[note]).unwrap();
    }
    for (pass, tick, key) in [(0, 0, 60), (0, 2 * BAR, 61), (1, BAR, 62), (1, 3 * BAR, 63)] {
        player.tap(key, pass, tick);
    }
    player.played();
    // Between the two, the first one grows.
    assert_eq!(player.regions(), [(0, 2 * BAR), (2 * BAR, 4 * BAR)]);
    let first = vec![vec![40], vec![60], vec![62]];
    let second = vec![vec![41], vec![61], vec![63]];
    let expected = [first, second].map(|takes| (takes, "Take 3".to_owned()));
    assert_eq!(player.takes(), expected);
}

#[test]
fn the_grid_moves_no_note_into_a_pass_that_nobody_played() {
    let mut player = Player::of_takes(1);
    player.take.grid = Some(BEAT);
    player.tap(60, 0, BEAT + 10);
    let late = BAR - BEAT / 4;
    player.play(ON, 62, heard(0, late));
    player.play(NoteKind::Off, 62, heard(0, BAR - 1));
    player.take.look(heard(1, 2 * BEAT), 0.0, player.cycle);
    let played = player.played();
    let expected = [(BEAT, BEAT + BEAT / 2, 60), (late, BAR - 1, 62)];
    assert_eq!(played, expected);
    // As with Merge, it is the downbeat of the next one if somebody goes on.
    let mut player = Player::of_takes(1);
    player.take.grid = Some(BEAT);
    player.play(ON, 62, heard(0, late));
    player.play(NoteKind::Off, 62, heard(0, BAR - 1));
    player.tap(64, 1, BEAT);
    player.tap(65, 2, BEAT);
    player.take.look(heard(2, BAR - 1), 0.0, player.cycle);
    player.played();
    assert_eq!(player.takes()[0].0, [vec![62, 64], vec![65]]);
}

#[test]
fn a_looped_region_gets_only_what_was_played_in_its_first_pass() {
    let mut player = Player::of_takes(2);
    let region = player
        .editor
        .add_midi_clip(player.track, 0, BAR, "")
        .unwrap();
    let until = Loop::Until(4 * BAR);
    player.editor.loop_clips(&[region], until).unwrap();
    for pass in [0, 1] {
        player.tap(60 + pass as u8, pass, BEAT);
        player.tap(70 + pass as u8, pass, BAR + BEAT);
    }
    player.played();
    assert_eq!(player.regions(), [(0, BAR), (BAR, 2 * BAR)]);
    let expected = [
        (vec![vec![], vec![60], vec![61]], "Take 3".to_owned()),
        (vec![vec![70], vec![71]], "Take 2".to_owned()),
    ];
    assert_eq!(player.takes(), expected);
}

#[test]
fn aliases_on_two_armed_tracks_get_their_own_takes_even_when_they_play_different_ones() {
    let mut p = Player::of_takes(1);
    p.tap(60, 0, 0);
    p.tap(62, 1, 0);
    p.tap(64, 2, 0);
    p.take.look(heard(2, BAR - 1), 0.0, p.cycle);
    p.played();
    let keys = p.track;
    let project = p.editor.project();
    let clip = project.clips_on(keys).next().unwrap();
    let deleted = project.takes_of(clip).unwrap().takes[0].id;
    let clip = clip.id;
    p.editor
        .delete_take(moss_project_model::Choice::Take(deleted))
        .unwrap();
    let pad = p
        .editor
        .add_track(TrackKind::Instrument, "Pad", None)
        .unwrap();
    let to = moss_project_model::ClipTarget {
        clip,
        track: pad,
        start: 0,
    };
    let alias = p.editor.copy_clips(&[to], true).unwrap()[0];
    let first = p
        .editor
        .project()
        .takes_of(p.editor.project().clip(alias).unwrap())
        .unwrap()
        .takes[0]
        .id;
    p.editor
        .choose_take(alias, moss_project_model::Choice::Take(first))
        .unwrap();
    let shared = shared_sources(
        p.editor.project(),
        &[keys, pad],
        OverlappingMidi::TakeFolder,
    );

    for (track, key) in [(keys, 70), (pad, 80)] {
        let mut q = Player::of_takes(1);
        q.take.track = track;
        q.take.shared = shared.get(&track).cloned().unwrap_or_default();
        q.tap(key, 0, 0);
        q.take.look(heard(0, BAR - 1), 0.0, q.cycle);
        assert_eq!(q.take.shown(&mut p.editor, false).1, Some(3));
        let clip = q.take.land(&mut p.editor).unwrap()[0];
        let project = p.editor.project();
        let folder = project.takes_of(project.clip(clip).unwrap()).unwrap();
        assert_eq!(folder.takes.last().unwrap().name, "Take 3");
    }
    for track in [keys, pad] {
        p.track = track;
        assert_eq!(p.takes()[0].0.len(), 3);
    }
}

#[test]
fn each_take_keeps_the_beats_before_the_zero_of_a_region_pulled_left() {
    let mut p = Player::of_takes(2);
    let clip = p.editor.add_midi_clip(p.track, BAR, BAR, "").unwrap();
    p.editor.trim_left(&[(clip, 0)]).unwrap();
    for pass in 0..2 {
        for beat in 0..5 {
            p.tap(60 + beat as u8, pass, beat * BEAT);
        }
    }
    assert_eq!(
        p.played().iter().map(|n| n.0).collect::<Vec<_>>(),
        [0, BEAT, 2 * BEAT, 3 * BEAT, BAR]
    );
    assert_eq!(p.takes()[0].0.len(), 3);
}

#[test]
fn a_take_keeps_a_last_note_that_would_snap_past_the_right_edge() {
    for existing in [true, false] {
        let mut p = Player::of_takes(1);
        p.cycle = None;
        p.take.grid = Some(BEAT);
        if existing {
            let id = p.editor.add_midi_clip(p.track, 0, BAR, "").unwrap();
            let source = p.editor.project().clip(id).unwrap().source;
            p.editor
                .add_notes(
                    source,
                    &[NewNote {
                        hold: Default::default(),
                        start: 0,
                        length: BEAT,
                        key: 40,
                        velocity: 100,
                    }],
                )
                .unwrap();
        }
        p.tap(60, 0, BEAT);
        p.play(ON, 62, heard(0, BAR - BEAT / 4));
        p.play(NoteKind::Off, 62, heard(0, BAR - BEAT / 8));
        assert_eq!(
            p.played(),
            [(BEAT, BEAT + BEAT / 2, 60), (BAR, BAR + BEAT / 8, 62)]
        );
    }
}

#[test]
fn the_last_take_keeps_the_intro_and_the_end_of_the_previous_pass_even_before_landing() {
    for count in [true, false] {
        let mut p = Player::new(0, count, (!count).then(|| heard(0, 0).unwrap()));
        p.take.overlapping = OverlappingMidi::TakeFolder;
        p.cycle = Some((BAR, 3 * BAR));
        p.tap(60, 0, BEAT);
        p.tap(61, 0, BAR);
        p.tap(62, 0, 2 * BAR + BEAT);
        p.tap(63, 1, BAR);
        p.take.look(heard(1, 2 * BAR), 0., p.cycle);
        let mut finished: Vec<_> = p
            .take
            .shown(&mut p.editor, true)
            .0
            .iter()
            .map(|n| n.key)
            .collect();
        finished.sort();
        let played = p.played();
        assert_eq!(played.iter().map(|n| n.2).collect::<Vec<_>>(), [60, 63, 62]);
        assert_eq!(finished, [60, 62, 63]);
    }
}

#[test]
fn a_pedal_held_over_two_regions_starts_the_second_take_down() {
    let mut p = Player::of_takes(2);
    for start in [0, BAR] {
        p.editor.add_midi_clip(p.track, start, BAR, "").unwrap();
    }
    p.play(PEDAL_DOWN, 0, heard(0, 3 * BEAT));
    p.tap(60, 0, 3 * BEAT);
    p.tap(62, 0, BAR + BEAT);
    p.play(PEDAL_UP, 0, heard(0, BAR + 2 * BEAT));
    p.played();
    let project = p.editor.project();
    let second = project.clips_on(p.track).find(|c| c.start == BAR).unwrap();
    let controls = project.controls(second.source);
    assert_eq!((controls[0].tick, controls[0].amount), (0, 1.));
}

#[test]
fn a_tied_sixteenth_and_an_early_downbeat_keep_their_own_attacks() {
    for early in [BEAT / 4, BEAT / 4 - 60, BEAT / 8] {
        for alone in [false, true] {
            let mut p = Player::of_takes(2);
            p.cycle = None;
            for start in [0, BAR] {
                p.editor.add_midi_clip(p.track, start, BAR, "").unwrap();
            }
            let mut expected = Vec::new();
            if !alone {
                p.tap(60, 0, 0);
                expected.push((0, BEAT / 2, 60));
            }
            p.play(ON, 62, heard(0, BAR - early));
            p.play(NoteKind::Off, 62, heard(0, BAR + BEAT));
            p.take.look(heard(0, 2 * BAR - 1), 0., None);
            let next = alone && early <= BEAT / 8;
            expected.push((if next { BAR } else { BAR - early }, BAR + BEAT, 62));
            assert_eq!(p.played(), expected);
            assert_eq!(p.takes()[0].0.len(), if next { 1 } else { 2 });
        }
    }
}

impl Player {
    fn region_with_note(&mut self, start: Ticks, key: u8) -> ClipId {
        let clip = self
            .editor
            .add_midi_clip(self.track, start, BAR, "")
            .unwrap();
        let source = self.editor.project().clip(clip).unwrap().source;
        let note = NewNote {
            hold: Default::default(),
            start: 0,
            length: BEAT,
            key,
            velocity: 100,
        };
        self.editor.add_notes(source, &[note]).unwrap();
        clip
    }
}

#[test]
fn a_short_pass_is_only_an_alternative_where_no_earlier_pass_played() {
    for existing in [true, false] {
        let mut p = Player::of_takes(2);
        if existing {
            p.region_with_note(0, 40);
        }
        p.region_with_note(BAR, 41);
        p.tap(60, 0, BAR);
        p.tap(62, 1, 0);
        let keys: Vec<_> = p.played().iter().map(|n| n.2).collect();
        let first = if existing { vec![40] } else { vec![] };
        assert_eq!(keys, [first.clone(), vec![60]].concat());
        assert_eq!(p.takes()[0], (vec![first, vec![62]], "Take 1".into()));
    }
}

#[test]
fn the_preview_counts_the_empty_first_take_of_a_new_folder() {
    let mut p = Player::of_takes(2);
    let clip = p.editor.add_midi_clip(p.track, BEAT, BEAT, "").unwrap();
    p.editor.loop_clips(&[clip], Loop::Until(2 * BAR)).unwrap();
    p.tap(60, 0, 3 * BEAT);
    assert_eq!(p.take.shown(&mut p.editor, false).1, Some(1));
    p.tap(62, 1, 0);
    assert_eq!(p.take.shown(&mut p.editor, false).1, Some(2));
    assert_eq!(p.take.shown(&mut p.editor, true).1, Some(2));

    let clips = p.take.land(&mut p.editor).unwrap();
    let [left, _] = clips[..] else {
        panic!("expected a new region on each side of the loop")
    };
    let project = p.editor.project();
    let folder = project.takes_of(project.clip(left).unwrap()).unwrap();
    assert_eq!(folder.takes.len(), 2);
    assert!(project.notes(folder.takes[0].source).is_empty());
    assert_eq!(folder.takes[1].name, "Take 2");
    assert_eq!(project.notes(folder.takes[1].source)[0].key, 62);
}

#[test]
fn a_pedal_alone_carries_the_take_across_every_region_until_its_release() {
    for bars in [2, 3] {
        let mut p = Player::of_takes(bars);
        p.cycle = None;
        for i in 0..bars {
            p.region_with_note(i * BAR, 40 + i as u8);
        }
        p.play(PEDAL_DOWN, 0, heard(0, BEAT));
        p.tap(60, 0, 2 * BEAT);
        let up = (bars - 1) * BAR + BEAT;
        p.play(PEDAL_UP, 0, heard(0, up));
        assert_eq!(p.played(), [(2 * BEAT, 2 * BEAT + BEAT / 2, 60)]);
        let project = p.editor.project();
        for clip in project.clips_on(p.track).filter(|c| c.start > 0) {
            let controls = project.controls(clip.source);
            assert_eq!((controls[0].tick, controls[0].amount), (0, 1.));
        }
        let controls = project.performance(p.track).controls;
        assert_eq!(controls.last().unwrap().tick, up);
        assert_eq!(controls.last().unwrap().amount, 0.);
    }
}

#[test]
fn a_wheel_repeated_after_a_jump_leaves_the_first_region_playing_the_previous_pass() {
    let mut p = Player::of_takes(2);
    p.region_with_note(0, 40);
    p.region_with_note(BAR, 41);
    p.play(
        NoteKind::Control {
            controller: 1,
            value: 0.5,
        },
        0,
        heard(0, BEAT),
    );
    p.tap(60, 0, 2 * BEAT);
    p.tap(62, 1, BAR);
    p.played();
    assert_eq!(p.takes()[0].0, [vec![40], vec![60]]);
    assert_eq!(p.takes()[1].0, [vec![41], vec![], vec![62]]);
}

#[test]
fn a_pass_emptied_by_the_grid_does_not_count_when_choosing_what_plays() {
    let mut p = Player::of_takes(1);
    p.take.grid = Some(BEAT);
    p.play(ON, 62, heard(0, BAR - BEAT / 4));
    p.play(NoteKind::Off, 62, heard(1, BEAT / 2));
    p.tap(64, 1, BEAT);
    let passes = p.take.passes();
    assert_eq!(p.take.plays(&passes), 1);
    assert_eq!(passes.len(), 1);
    assert_eq!(p.played(), [(0, BEAT / 2, 62), (BEAT, BEAT + BEAT / 2, 64)]);
}

#[test]
fn a_new_region_ends_at_the_next_one_and_keeps_the_whole_note() {
    let mut p = Player::of_takes(2);
    p.cycle = None;
    p.region_with_note(2 * BEAT, 41);
    p.play(ON, 60, heard(0, BEAT));
    p.play(NoteKind::Off, 60, heard(0, 3 * BEAT));
    p.tap(62, 0, BAR);
    assert_eq!(
        p.played(),
        [(BEAT, 3 * BEAT, 60), (BAR, BAR + BEAT / 2, 62)]
    );
    let project = p.editor.project();
    let clip = project.clips_on(p.track).find(|c| c.start == 0).unwrap();
    assert_eq!(clip.end(), 2 * BEAT);
    assert_eq!(project.notes(clip.source)[0].length, 2 * BEAT);
}

#[test]
fn new_regions_before_between_and_after_loops_stop_at_the_next_region() {
    let mut p = Player::of_takes(5);
    p.cycle = None;
    for start in [2 * BEAT, 2 * BAR + BEAT] {
        let clip = p.region_with_note(start, 40);
        p.editor.loop_clips(&[clip], Loop::UntilNext).unwrap();
    }
    for beat in [1, 3, 7, 10, 14] {
        p.tap(60, 0, beat * BEAT);
    }
    p.played();
    assert_eq!(
        p.regions(),
        [(0, 2), (2, 6), (4, 9), (9, 13), (12, 16)].map(|(a, b)| (a * BEAT, b * BEAT))
    );
}

#[test]
fn selecting_a_parameter_and_setting_it_at_the_same_tick_keeps_the_input_order() {
    let mut p = Player::of_takes(1);
    p.region_with_note(0, 40);
    for controller in [101, 100, 6, 38] {
        p.play(
            NoteKind::Control {
                controller,
                value: 0.5,
            },
            0,
            heard(0, BEAT),
        );
    }
    p.tap(60, 0, 2 * BEAT);
    p.played();
    let controls = p.editor.project().performance(p.track).controls;
    assert!(
        controls
            .iter()
            .map(|c| c.kind)
            .eq([101, 100, 6, 38].map(ControlKind::Controller))
    );
}

impl Player {
    fn compare_plans(mut self) {
        use crate::playback_plan::tests::live_track;
        let mut recording = crate::recording::Recording::default();
        recording.finishing.notes.push(self.take);
        recording.update_overlay();
        let overlay = recording.take_overlay();
        recording.preview_takes(&mut self.editor, false, &mut Vec::new());
        let project = recording.project_for_playback(&self.editor);
        let before = live_track(project, self.track, overlay.as_ref());
        let take = &recording.finishing.notes[0];
        take.land(&mut self.editor).unwrap();
        let after = live_track(self.editor.project(), self.track, None);
        assert_eq!(before.notes, after.notes);
        assert_eq!(before.controls, after.controls);
    }
}

#[test]
fn the_finishing_plan_plays_a_held_note_across_the_region_edge() {
    let mut p = Player::of_takes(2);
    p.cycle = None;
    for start in [0, BAR] {
        p.editor.add_midi_clip(p.track, start, BAR, "").unwrap();
    }
    p.play(ON, 60, heard(0, 3 * BEAT));
    p.play(NoteKind::Off, 60, heard(0, 5 * BEAT));
    p.tap(62, 0, 5 * BEAT);
    p.compare_plans();
}

#[test]
fn the_finishing_plan_keeps_the_attack_that_would_snap_past_the_end() {
    let mut p = Player::of_takes(1);
    p.cycle = None;
    p.take.grid = Some(BEAT);
    p.play(ON, 62, heard(0, 57_600));
    p.play(NoteKind::Off, 62, heard(0, 59_520));
    p.compare_plans();
}

#[test]
fn the_finishing_plan_plays_both_notes_after_the_grid_moves_one_across_the_jump() {
    let mut p = Player::of_takes(1);
    p.take.grid = Some(BEAT);
    p.play(ON, 62, heard(0, BAR - BEAT / 4));
    p.play(NoteKind::Off, 62, heard(1, BEAT / 2));
    p.tap(64, 1, BEAT);
    p.compare_plans();
}

#[test]
fn the_finishing_plan_matches_landing_for_random_keys_and_pedals() {
    let mut seed = 0x1273_506b_u64;
    let mut draw = |limit: Ticks| {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        (seed >> 32) as Ticks % limit
    };
    for _ in 0..400 {
        let bars = 1 + draw(3);
        let mut p = Player::of_takes(bars);
        if draw(2) == 0 {
            p.cycle = None;
        }
        p.take.grid = (draw(2) == 0).then_some(BEAT);
        for bar in 0..bars {
            if draw(3) != 0 {
                let clip = p.region_with_note(bar * BAR, 40 + bar as u8);
                let source = p.editor.project().clip(clip).unwrap().source;
                let pedal =
                    |tick, amount| NewControl::new(tick, ControlKind::Controller(64), amount);
                p.editor
                    .add_controls(source, &[pedal(0, 1.), pedal(3 * BEAT, 0.)])
                    .unwrap();
            }
        }
        let last = if p.cycle.is_some() { 2 } else { 0 };
        for pass in 0..=last {
            let end = if pass == last && last > 0 {
                BEAT + draw(2 * BEAT)
            } else {
                bars * BAR
            };
            for tick in (0..end).step_by((BEAT / 4) as usize) {
                let kind = match draw(8) {
                    0 => PEDAL_DOWN,
                    1 => PEDAL_UP,
                    2 | 3 => ON,
                    4 | 5 => NoteKind::Off,
                    _ => continue,
                };
                p.play(kind, 60 + draw(4) as u8, heard(pass, tick));
            }
            p.take.look(heard(pass, end), 0., p.cycle);
        }
        p.compare_plans();
    }
}

#[test]
fn edits_while_waiting_change_the_preview_and_losing_the_track_ends_it() {
    let mut p = Player::of_takes(2);
    p.cycle = None;
    p.play(ON, 60, heard(0, 3 * BEAT));
    p.play(NoteKind::Off, 60, heard(0, 5 * BEAT));
    let mut recording = crate::recording::Recording::default();
    recording.finishing.notes.push(p.take);
    let mut forget = Vec::new();
    recording.preview_takes(&mut p.editor, false, &mut forget);
    assert_eq!(forget, [p.track]);
    let project = recording.project_for_playback(&p.editor);
    assert_eq!(project.performance(p.track).notes[0].end, 5 * BEAT);
    forget.clear();
    recording.preview_takes(&mut p.editor, false, &mut forget);
    assert!(forget.is_empty());

    p.editor.add_midi_clip(p.track, BAR, BAR, "").unwrap();
    recording.preview_takes(&mut p.editor, true, &mut forget);
    assert_eq!(forget, [p.track]);
    let project = recording.project_for_playback(&p.editor);
    assert_eq!(project.performance(p.track).notes[0].end, 5 * BEAT);
    p.editor.delete_tracks(&[p.track]).unwrap();
    recording.preview_takes(&mut p.editor, true, &mut forget);
    assert_eq!(
        recording.project_for_playback(&p.editor),
        p.editor.project()
    );

    forget.clear();
    recording.finishing.notes.clear();
    recording.preview_takes(&mut p.editor, false, &mut forget);
    assert_eq!(forget, [p.track]);
}

#[test]
fn a_foot_on_the_pedal_while_listening_keeps_a_take_but_silences_nothing() {
    let mut p = Player::of_takes(2);
    p.tap(60, 0, BAR + BEAT);
    p.play(PEDAL_DOWN, 0, heard(1, BEAT));
    p.play(PEDAL_UP, 0, heard(1, 2 * BEAT));
    p.tap(62, 2, BEAT);
    let tail = (BAR + BEAT, BAR + BEAT + BEAT / 2, 60);
    assert_eq!(p.played(), [tail]);
    assert_eq!(
        p.takes(),
        [(vec![vec![60], vec![], vec![62, 60]], "Take 1".into())]
    );
    p.choose(0, 2);
    assert_eq!(p.music(), [(BEAT, BEAT + BEAT / 2, 62), tail]);
}

impl Player {
    fn music(&self) -> Vec<(Ticks, Ticks, u8)> {
        let notes = self.editor.project().performance(self.track).notes;
        notes.iter().map(|n| (n.start, n.end, n.key)).collect()
    }

    fn choose(&mut self, start: Ticks, index: usize) {
        let project = self.editor.project();
        let clip = project
            .clips_on(self.track)
            .find(|c| c.start == start)
            .unwrap();
        let id = project.takes_of(clip).unwrap().takes[index].id;
        self.editor
            .choose_take(clip.id, moss_project_model::Choice::Take(id))
            .unwrap();
    }

    fn controls(&self, kind: ControlKind) -> Vec<(Ticks, f32)> {
        self.editor
            .project()
            .performance(self.track)
            .controls
            .iter()
            .filter(|c| c.kind == kind)
            .map(|c| (c.tick, c.amount))
            .collect()
    }
}

#[test]
fn a_pass_with_only_a_wheel_or_a_bend_is_kept_but_does_not_play() {
    for bend in [false, true] {
        let mut p = Player::of_takes(1);
        p.play(ON, 60, heard(0, 0));
        p.play(NoteKind::Off, 60, heard(0, BEAT));
        for (tick, value) in [(BEAT, 0.7), (2 * BEAT, if bend { 0. } else { 0.2 })] {
            let event = if bend {
                NoteKind::PitchBend(value)
            } else {
                NoteKind::Control {
                    controller: 1,
                    value,
                }
            };
            p.play(event, 0, heard(1, tick));
        }
        p.take.look(
            if bend {
                heard(1, BAR - 1)
            } else {
                heard(2, 10)
            },
            0.,
            p.cycle,
        );
        assert_eq!(p.played(), [(0, BEAT, 60)]);
        assert_eq!(p.takes(), [(vec![vec![60], vec![]], "Take 1".into())]);
        p.choose(0, 1);
        let kind = if bend {
            ControlKind::PitchBend
        } else {
            ControlKind::Controller(1)
        };
        assert!(
            p.controls(kind)
                .starts_with(&[(BEAT, 0.7), (2 * BEAT, if bend { 0. } else { 0.2 })])
        );
    }
}

#[test]
fn a_region_where_only_the_wheel_was_moved_keeps_playing_its_notes() {
    let mut p = Player::of_takes(2);
    p.region_with_note(0, 40);
    p.region_with_note(BAR, 41);
    for i in 1..=8 {
        let wheel = NoteKind::Control {
            controller: 1,
            value: i as f32 / 8.,
        };
        p.play(wheel, 0, heard(0, i * BEAT / 4));
    }
    p.tap(60, 1, BAR);
    assert_eq!(p.played(), [(0, BEAT, 40), (BAR, BAR + BEAT / 2, 60)]);
    assert_eq!(p.takes()[0], (vec![vec![40], vec![]], "Take 1".into()));
    p.choose(0, 1);
    let moves = p.controls(ControlKind::Controller(1));
    let expected = (1..=8).map(|i| (i * BEAT / 4, i as f32 / 8.));
    assert!(moves.into_iter().take(8).eq(expected));
}

#[test]
fn the_grid_moves_the_only_key_to_the_next_pass_and_leaves_the_controls_in_their_own_take() {
    for pedal in [true, false] {
        let mut p = Player::of_takes(1);
        p.take.grid = Some(BEAT);
        if pedal {
            p.play(PEDAL_DOWN, 0, heard(0, BEAT));
        } else {
            p.play(NoteKind::Pressure(0.8), 0, heard(0, BEAT));
            p.play(NoteKind::Pressure(0.), 0, heard(0, 2 * BEAT));
        }
        p.play(ON, 60, heard(0, BAR - BEAT / 4));
        let end = if pedal {
            p.play(NoteKind::Off, 60, heard(1, BEAT / 2));
            BEAT / 2
        } else {
            p.play(NoteKind::Off, 60, heard(0, BAR - BEAT / 8));
            BEAT / 8
        };
        p.play(ON, 62, heard(1, BEAT));
        p.play(NoteKind::Off, 62, heard(1, 2 * BEAT));
        assert_eq!(p.played(), [(0, end, 60), (BEAT, 2 * BEAT, 62)]);
        assert_eq!(p.takes(), [(vec![vec![], vec![60, 62]], "Take 2".into())]);
        p.choose(0, 0);
        if pedal {
            assert_eq!(
                p.controls(ControlKind::Controller(64)),
                [(BEAT, 1.), (BAR, 0.)]
            );
        } else {
            assert_eq!(
                p.controls(ControlKind::Pressure),
                [(BEAT, 0.8), (2 * BEAT, 0.)]
            );
        }
    }
}

#[test]
fn turning_expression_volume_or_modulation_to_zero_counts_in_the_next_region() {
    for (controller, stop) in [(11, 5 * BEAT), (11, 6 * BEAT), (7, 6 * BEAT), (1, 6 * BEAT)] {
        let mut p = Player::of_takes(2);
        p.cycle = None;
        p.region_with_note(0, 40);
        p.region_with_note(BAR, 41);
        p.tap(60, 0, BEAT);
        for (tick, value) in [(2 * BEAT, 1.), (5 * BEAT, 0.)] {
            p.play(NoteKind::Control { controller, value }, 0, heard(0, tick));
        }
        p.take.look(heard(0, stop), 0., None);
        assert_eq!(p.played(), [(BEAT, BEAT + BEAT / 2, 60)]);
        assert!(
            p.controls(ControlKind::Controller(controller))
                .contains(&(5 * BEAT, 0.))
        );
    }
}

#[test]
fn an_early_chord_keeps_its_release_times_in_every_pass() {
    let chords = [[60, 64, 67], [62, 65, 69], [59, 63, 66]];
    let early = [DOWNBEAT, DOWNBEAT / 2, SHORTEST];
    let ends = [BAR + BEAT / 2, BAR + BEAT, BAR + 2 * BEAT];
    let expected = |chord: [u8; 3]| {
        chord
            .into_iter()
            .zip(ends)
            .map(|(key, end)| (BAR, end, key))
    };
    for mode in OverlappingMidi::ALL {
        for grid in [None, Some(BEAT)] {
            let mut p = Player::new(BAR, true, None);
            p.cycle = Some((BAR, 2 * BAR));
            p.take.overlapping = mode;
            p.take.grid = grid;
            for (pass, chord) in (0..).zip(chords) {
                let (before, edge) = if pass == 0 {
                    (0, BAR)
                } else {
                    (pass - 1, 2 * BAR)
                };
                for (key, early) in chord.into_iter().zip(early) {
                    p.play(ON, key, heard(before, edge - early));
                }
                for (key, end) in chord.into_iter().zip(ends) {
                    p.play(NoteKind::Off, key, heard(pass, end));
                }
            }
            p.take.look(heard(3, BAR), 0., p.cycle);
            let mut played = p.played();
            played.sort_unstable();
            if mode == OverlappingMidi::TakeFolder {
                assert_eq!(played, expected(chords[2]).collect::<Vec<_>>(), "{grid:?}");
                for (index, chord) in chords.into_iter().enumerate() {
                    p.choose(BAR, index);
                    let mut played = p.music();
                    played.sort_unstable();
                    assert_eq!(
                        played,
                        expected(chord).collect::<Vec<_>>(),
                        "{grid:?} take {index}"
                    );
                }
            } else {
                let mut expected: Vec<_> = chords.into_iter().flat_map(expected).collect();
                expected.sort_unstable();
                assert_eq!(played, expected, "{grid:?}");
            }
        }
    }
}

#[test]
fn only_the_grid_moves_a_note_struck_more_than_a_thirty_second_before_the_jump() {
    let start = BAR - DOWNBEAT - 1;
    let end = BEAT / 2;
    for mode in OverlappingMidi::ALL {
        for grid in [None, Some(BEAT)] {
            for played_next in [false, true] {
                let mut p = Player::of_takes(1);
                p.take.overlapping = mode;
                p.take.grid = grid;
                p.tap(50, 0, BEAT);
                p.play(ON, 60, heard(0, start));
                p.play(NoteKind::Off, 60, heard(1, end));
                if played_next {
                    p.tap(62, 1, 2 * BEAT);
                }
                p.take.look(heard(2, 0), 0., p.cycle);
                let mut played = p.played();
                if mode == OverlappingMidi::TakeFolder && grid.is_none() && played_next {
                    p.choose(0, 0);
                    played = p.music();
                }
                let note = played.into_iter().find(|&(_, _, key)| key == 60);
                let moves = grid.is_some() && (played_next || mode == OverlappingMidi::Merge);
                let expected = if moves {
                    (0, end, 60)
                } else {
                    (start, BAR, 60)
                };
                assert_eq!(note, Some(expected), "{mode:?} {grid:?} {played_next}");
            }
        }
    }
}

#[test]
fn a_pickup_or_a_late_release_stays_in_the_pass_where_it_was_played() {
    for mode in OverlappingMidi::ALL {
        for grid in [None, Some(BEAT)] {
            for (before, after) in [
                (BEAT / 4, BEAT / 4),
                (DOWNBEAT, DOWNBEAT),
                (DOWNBEAT, SHORTEST),
                (DOWNBEAT, 0),
            ] {
                let mut p = Player::of_takes(1);
                p.take.overlapping = mode;
                p.take.grid = grid;
                p.play(ON, 60, heard(0, BAR - before));
                p.play(NoteKind::Off, 60, heard(1, after));
                // This pass has a take of its own, even when the pickup stays behind.
                p.tap(62, 1, 2 * BEAT);
                p.take.look(heard(2, 0), 0., p.cycle);
                let mut played = p.played();
                if mode == OverlappingMidi::TakeFolder {
                    assert_eq!(played, [(2 * BEAT, 2 * BEAT + BEAT / 2, 62)]);
                    p.choose(0, 0);
                    played = p.music();
                }
                let pickup: Vec<_> = played
                    .into_iter()
                    .filter(|&(_, _, key)| key == 60)
                    .collect();
                assert_eq!(
                    pickup,
                    [(BAR - before, BAR, 60)],
                    "{mode:?} {grid:?} {before} {after}"
                );
            }
        }
    }
}

#[test]
fn a_short_note_released_before_the_jump_stays_in_its_pass_without_the_grid() {
    let mut p = Player::of_takes(1);
    p.play(ON, 60, heard(0, BAR - DOWNBEAT));
    p.play(NoteKind::Off, 60, heard(0, BAR - SHORTEST));
    p.take.look(heard(1, BEAT), 0., p.cycle);
    assert_eq!(p.played(), [(BAR - DOWNBEAT, BAR - SHORTEST, 60)]);
}

#[test]
fn an_early_attack_stays_in_its_pass_when_the_grid_puts_it_there() {
    let mut p = Player::of_takes(1);
    p.take.grid = Some(DOWNBEAT);
    p.play(ON, 60, heard(0, BAR - DOWNBEAT));
    p.play(NoteKind::Off, 60, heard(1, BEAT));
    assert_eq!(p.played(), [(BAR - DOWNBEAT, BAR, 60)]);
}

#[test]
fn an_early_note_still_held_after_the_jump_uses_the_recorded_cycle_start() {
    let mut p = Player::of_takes(1);
    p.tap(50, 0, BEAT);
    p.play(ON, 60, heard(0, BAR - DOWNBEAT));
    p.take.look(heard(1, BEAT), 0., p.cycle);
    p.cycle = Some((2 * BAR, 3 * BAR));
    p.take.look(heard(1, 2 * BEAT), 0., p.cycle);
    assert_eq!(p.played(), [(BEAT, BEAT + BEAT / 2, 50)]);
    p.choose(0, 1);
    assert_eq!(p.music(), [(0, 2 * BEAT, 60)]);
}

#[test]
fn an_early_attack_stays_before_a_capture_boundary() {
    for mode in OverlappingMidi::ALL {
        for grid in [None, Some(BEAT)] {
            let mut p = Player::of_takes(1);
            p.take.overlapping = mode;
            p.take.grid = grid;
            p.play(ON, 60, heard(0, BAR - DOWNBEAT));
            p.play(NoteKind::Off, 60, heard(1, BEAT));
            p.take
                .ended_at((1, BEAT as f64), false, [None, Some((1, DOWNBEAT as f64))]);
            assert_eq!(p.played(), [(BAR - DOWNBEAT, BAR, 60)]);
        }
    }
}

#[test]
fn an_early_note_held_through_another_jump_ends_at_that_jump() {
    let mut p = Player::of_takes(1);
    p.take.overlapping = OverlappingMidi::Merge;
    p.play(ON, 60, heard(0, BAR - DOWNBEAT));
    p.play(NoteKind::Off, 60, heard(2, BEAT));
    assert_eq!(p.played(), [(0, BAR, 60)]);
}

#[test]
fn an_early_note_needs_one_displayed_tick_in_the_next_pass() {
    for (after, start) in [(SHORTEST - 1, BAR - 1), (SHORTEST, 0)] {
        let mut p = Player::of_takes(1);
        p.play(ON, 60, heard(0, BAR - 1));
        p.play(NoteKind::Off, 60, heard(1, after));
        let notes = p.take.notes();
        assert_eq!(notes.len(), 1);
        assert_eq!((notes[0].start, notes[0].length), (start, SHORTEST));
    }
}

#[test]
fn a_short_next_pass_does_not_take_most_of_a_pickup() {
    let mut p = Player::of_takes(1);
    p.tap(48, 0, BEAT);
    p.play(ON, 60, heard(0, BAR - DOWNBEAT));
    p.take.look(heard(1, 0), 0., p.cycle);
    p.cycle = Some((0, DOWNBEAT));
    p.play(ON, 62, heard(1, 0));
    p.play(NoteKind::Off, 62, heard(1, SHORTEST));
    p.play(NoteKind::Off, 60, heard(2, BEAT));
    p.played();
    p.choose(0, 0);
    assert_eq!(
        p.music(),
        [(BEAT, BEAT + BEAT / 2, 48), (BAR - DOWNBEAT, BAR, 60)]
    );
}

#[test]
fn a_long_region_under_a_short_one_gets_one_take_with_both_its_parts() {
    let mut p = Player::of_takes(4);
    p.cycle = None;
    let id = p.editor.add_midi_clip(p.track, 0, 4 * BAR, "").unwrap();
    let source = p.editor.project().clip(id).unwrap().source;
    let old: Vec<_> = (0..16)
        .map(|i| NewNote {
            hold: Default::default(),
            start: i * BEAT,
            length: BEAT - 100,
            key: 40,
            velocity: 100,
        })
        .collect();
    p.editor.add_notes(source, &old).unwrap();
    p.region_with_note(BAR, 45);
    let expected: Vec<_> = (0..16)
        .map(|i| {
            let key = 60 + i as u8;
            p.tap(key, 0, i * BEAT);
            (i * BEAT, i * BEAT + BEAT / 2, key)
        })
        .collect();
    p.take.look(heard(0, 4 * BAR), 0., None);
    assert_eq!(p.played(), expected);
    assert_eq!(p.regions(), [(0, 4 * BAR), (BAR, 2 * BAR)]);
    let takes = p.takes();
    assert_eq!(takes[0].0.len(), 2);
    assert_eq!(takes[0].0[1].len(), 12);
    assert_eq!(takes[1].0[1], [64, 65, 66, 67]);
}

#[test]
fn a_key_goes_on_across_short_regions_until_only_a_sixteenth_is_left() {
    let mut p = Player::of_takes(2);
    p.cycle = None;
    let step = BEAT / 4;
    for i in 0..8 {
        p.editor
            .add_midi_clip(p.track, BAR + i * step, step, "")
            .unwrap();
    }
    p.play(ON, 60, heard(0, BAR));
    p.play(NoteKind::Off, 60, heard(0, BAR + 2 * BEAT));
    assert_eq!(p.played(), [(BAR, BAR + 7 * step, 60)]);
    assert_eq!(p.takes()[7].0.len(), 1);
}

#[test]
fn a_short_overhang_of_a_key_and_pedal_only_plays_if_the_next_region_gets_a_take() {
    for more in [false, true] {
        let mut p = Player::of_takes(2);
        p.cycle = None;
        p.region_with_note(0, 40);
        p.region_with_note(BAR, 41);
        p.play(ON, 60, heard(0, 3 * BEAT));
        p.play(PEDAL_DOWN, 0, heard(0, 3 * BEAT));
        let up = BAR + BEAT / 4;
        p.play(NoteKind::Off, 60, heard(0, up));
        p.play(PEDAL_UP, 0, heard(0, up));
        let (end, next) = if more {
            p.tap(62, 0, BAR + BEAT);
            (up, (BAR + BEAT, BAR + BEAT + BEAT / 2, 62))
        } else {
            (BAR, (BAR, BAR + BEAT, 41))
        };
        assert_eq!(p.played(), [(3 * BEAT, end, 60), next]);
        assert_eq!(p.pedal(), [(3 * BEAT, true), (end, false)]);
    }
}

#[test]
fn keys_struck_when_the_output_stops_are_all_inside_the_last_take() {
    let mut p = Player::of_takes(2);
    p.cycle = None;
    p.region_with_note(0, 40);
    p.tap(60, 0, BEAT);
    let stop = BAR + BEAT;
    let mut expected = vec![(BEAT, BEAT + BEAT / 2, 60)];
    for key in 61..=64 {
        p.play(ON, key, if key == 61 { heard(0, stop) } else { None });
        p.play(NoteKind::Off, key, None);
        expected.push((stop, stop + SHORTEST, key));
    }
    assert_eq!(p.played(), expected);
}

#[test]
fn a_key_struck_on_the_edge_at_stop_plays_in_the_region_that_begins_there() {
    for first in [false, true] {
        for advance in [0, 1] {
            let mut p = Player::of_takes(2);
            p.cycle = None;
            let mut expected = Vec::new();
            if first {
                p.region_with_note(0, 40);
                p.tap(58, 0, BEAT);
                expected.push((BEAT, BEAT + BEAT / 2, 58));
            }
            p.region_with_note(BAR, 41);
            p.play(ON, 60, heard(0, BAR));
            p.take.look(heard(0, BAR + advance), 0., None);
            expected.push((BAR, BAR + SHORTEST, 60));
            assert_eq!(p.played(), expected);
        }
    }
}

#[test]
fn the_last_attack_snapped_past_stop_plays_in_the_gap_even_when_chosen_later() {
    for (edge, next) in [
        (2 * BAR, 3 * BAR),
        (2 * BAR, 2 * BAR + BEAT),
        (BAR, BAR + BEAT),
    ] {
        for existing in [true, false] {
            let mut p = Player::of_takes(next / BAR + 1);
            p.take.grid = Some(BEAT);
            if existing {
                p.editor.add_midi_clip(p.track, 0, edge, "").unwrap();
            }
            p.region_with_note(next, 41);
            let first = next.max(6 * BEAT);
            p.play(ON, 61, heard(0, first));
            p.play(NoteKind::Off, 61, heard(0, first + BEAT));
            p.play(ON, 62, heard(1, edge - BEAT / 4));
            p.play(NoteKind::Off, 62, heard(1, edge - BEAT / 8));
            let mut played = p.played();
            if edge == BAR {
                assert_eq!(played, [(first, first + BEAT, 61)]);
                p.choose(0, 1);
                played = p.music();
            }
            assert_eq!(
                played,
                [(edge, edge + BEAT / 8, 62), (first, first + BEAT, 61)]
            );
        }
    }
}

#[test]
fn the_grid_can_grow_a_region_into_the_gap_after_a_shorter_last_pass() {
    let mut p = Player::of_takes(2);
    p.take.grid = Some(BEAT);
    let id = p.editor.add_midi_clip(p.track, 0, BAR, "").unwrap();
    p.editor.trim_right(&[(id, BAR)]).unwrap();
    let next = BAR + 3 * BEAT;
    p.editor.add_midi_clip(p.track, next, BEAT, "").unwrap();
    p.tap(60, 0, next);
    p.play(ON, 62, heard(1, BAR + BEAT * 5 / 8));
    p.play(NoteKind::Off, 62, heard(1, BAR + BEAT * 6 / 8));
    p.take.look(heard(1, BAR + BEAT * 7 / 8), 0., p.cycle);
    assert_eq!(
        p.played(),
        [
            (5 * BEAT, 5 * BEAT + BEAT / 8, 62),
            (next, next + BEAT / 2, 60)
        ]
    );
}

impl Player {
    /// Repeating the current value at a region edge leaves the pedal where it is.
    fn pedal(&self) -> Vec<(Ticks, bool)> {
        let mut down = false;
        self.controls(ControlKind::Controller(64))
            .into_iter()
            .filter_map(|(tick, value)| {
                let before = std::mem::replace(&mut down, value != 0.);
                (down != before).then_some((tick, down))
            })
            .collect()
    }
}

impl Player {
    /// Between the edges of what was played in a take lie its own strikes and no older ones.
    /// Each key is struck only once.
    fn check_played_parts(&self, seed: u64) {
        let project = self.editor.project();
        for clip in project.clips_on(self.track) {
            let mut before = BTreeSet::new();
            for take in project.takes_of(clip).into_iter().flat_map(|f| &f.takes) {
                let notes = project.notes(take.source);
                let struck = notes.iter().filter(|n| n.velocity > 0);
                if let Some((left, right)) = take.played {
                    for n in struck.clone() {
                        let is_new = !before.contains(&n.key);
                        assert_eq!(
                            (left..right).contains(&n.start),
                            is_new,
                            "{seed}: {left}..{right} {n:?}"
                        );
                    }
                }
                before.extend(struck.map(|n| n.key));
            }
        }
    }

    /// An edit that makes new sources or regions of the same music.
    fn rebuild(&mut self, dice: &mut Dice) -> &'static str {
        let e = &mut self.editor;
        let mut clips: Vec<_> = e.project().clips_on(self.track).cloned().collect();
        clips.sort_by_key(|c| (c.start, c.id));
        let mut ids: Vec<_> = clips.iter().map(|c| c.id).collect();
        match dice.draw(5) {
            0 => {
                e.make_independent(&ids).unwrap();
                "make independent"
            }
            1 => {
                clips.retain(|c| c.chosen.is_some());
                let ids: Vec<_> = clips.iter().map(|c| c.id).collect();
                if !ids.is_empty() {
                    e.flatten_takes(&ids).unwrap();
                }
                "flatten"
            }
            2 => {
                let track = e.add_track(TrackKind::Instrument, "Copy", None).unwrap();
                let to = clips.iter().map(|c| ClipTarget {
                    clip: c.id,
                    track,
                    start: c.start,
                });
                e.copy_clips(&to.collect::<Vec<_>>(), dice.draw(2) == 0)
                    .unwrap();
                self.track = track;
                "copy"
            }
            3 => {
                let at = dice.draw(24) * BEAT / 2;
                // What sounds here strikes again when only one half gets a new source, as with
                // Merge. And a half without its beginning says again how the pedal stood under
                // another region.
                let music = e.project().performance(self.track);
                let last = music.controls.iter().rfind(|c| c.tick < at);
                let is_whole = last.is_none_or(|c| c.amount == 0.)
                    && music.notes.iter().all(|n| at <= n.start || n.end <= at)
                    && clips.windows(2).all(|c| c[0].end() <= c[1].start);
                clips.retain(|c| is_whole && c.can_split_at(at));
                ids = clips.iter().map(|c| c.id).collect();
                if !ids.is_empty() {
                    e.split_clips(&ids, at).unwrap();
                }
                "split"
            }
            _ => {
                let pair = clips.windows(2).find(|pair| {
                    pair[0].end() == pair[1].start && pair.iter().all(|c| c.chosen.is_none())
                });
                if let Some([a, b]) = pair {
                    e.join_clips(&[a.id, b.id]).unwrap();
                }
                "join"
            }
        }
    }
}

struct Dice(u64);

impl Dice {
    fn draw(&mut self, limit: Ticks) -> Ticks {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1);
        (self.0 >> 32) as Ticks % limit
    }

    /// Old notes have keys below 60. Some lie behind a trimmed edge.
    fn player(&mut self) -> Player {
        let mut p = Player::of_takes(3);
        let mut left = self.draw(6);
        while left > 0 {
            let start = self.draw(20) * BEAT / 2;
            let length = (1 + self.draw(6)) * BEAT;
            let id = p.editor.add_midi_clip(p.track, start, length, "").unwrap();
            let clip = p.editor.project().clip(id).unwrap();
            let notes = [start, start + length / 2].map(|tick| NewNote {
                hold: Default::default(),
                start: clip.to_source(tick),
                length: BEAT / 4,
                key: 40 + left as u8,
                velocity: 90,
            });
            p.editor.add_notes(clip.source, &notes).unwrap();
            let middle = start + length / 2;
            match self.draw(5) {
                0 => p.editor.trim_left(&[(id, middle)]).unwrap(),
                1 => p.editor.trim_right(&[(id, middle)]).unwrap(),
                2 if left > 1 => {
                    p.editor.split_clips(&[id], middle).unwrap();
                    left -= 1;
                }
                _ => {}
            }
            left -= 1;
        }
        p
    }
}

#[test]
fn random_keys_and_pedals_play_once_at_their_own_times_across_regions() {
    for seed in 1..=2000 {
        let mut dice = Dice(seed);
        let mut p = dice.player();
        p.cycle = None;
        let regions = p.regions();
        let mut events = Vec::new();
        let mut expected = Vec::new();
        let stop = 3 * BAR;
        let mut foot = Vec::new();
        let mut tick = dice.draw(48);
        while tick < 192 {
            let down = foot.len() % 2 == 0;
            let at = tick * BEAT / 16;
            foot.push((at, down));
            events.push((at, 0, if down { PEDAL_DOWN } else { PEDAL_UP }));
            tick += 1 + dice.draw(96);
        }
        if foot.len() % 2 == 1 {
            foot.push((stop, false));
        }
        for key in 60..61 + dice.draw(9) as u8 {
            let start = dice.draw(192) * BEAT / 16;
            let end = (start + (1 + dice.draw(80)) * BEAT / 16).min(stop);
            events.extend([(start, key, ON), (end, key, NoteKind::Off)]);
            expected.push((start, end, key));
        }
        events.sort_by_key(|e| e.0);
        for (tick, key, kind) in events {
            p.play(kind, key, heard(0, tick));
        }
        p.take.look(heard(0, stop), 0., None);
        // A region under another only records from its first part to its last.
        let spans: BTreeMap<_, _> = p
            .take
            .regions(&mut p.editor, p.track, true)
            .into_iter()
            .filter_map(|r| Some((r.into?, r.start..r.until)))
            .collect();
        let played = p.played();
        let new: Vec<_> = played.iter().filter(|n| n.2 >= 60).collect();
        let edge = |tick| regions.iter().any(|&(a, b)| tick == a || tick == b);
        let ends =
            |heard, end| heard == end || (heard < end && end - heard <= EARLY && edge(heard));
        let once = |&(start, end, key): &(Ticks, Ticks, u8)| {
            new.iter().any(|&&(a, b, k)| {
                k == key
                    && ends(b, end)
                    && (a == start || (start < a && a < end && a - start <= DOWNBEAT && edge(a)))
            })
        };
        assert!(
            new.len() == expected.len() && expected.iter().all(once),
            "{seed}: {regions:?} {expected:?} played {played:?}"
        );
        let pedal = p.pedal();
        let right = pedal.iter().zip(&foot).all(|(&(a, down), &(b, pressed))| {
            down == pressed && if down { a == b } else { ends(a, b) }
        });
        assert!(
            right && foot.len() == pedal.len(),
            "{seed}: {regions:?} {expected:?} pedal {foot:?} played {pedal:?}"
        );
        p.check_played_parts(seed);
        let project = p.editor.project();
        for clip in project.clips_on(p.track).filter(|c| c.chosen.is_some()) {
            let old = project.performance_alone(&[clip]).notes;
            let span = &spans[&clip.id];
            assert!(
                old.iter()
                    .all(|n| n.start >= span.end || n.end <= span.start || n.key >= 60),
                "{seed}: {regions:?} old notes in {old:?}"
            );
        }
        let heard = (played, pedal);
        for _ in 0..4 {
            let edit = p.rebuild(&mut dice);
            assert_eq!((p.music(), p.pedal()), heard, "{seed}: {edit} {regions:?}");
        }
    }
}

#[test]
fn random_passes_keep_every_key_and_move_in_view_and_play_the_chosen_attacks() {
    for seed in 1..=1000 {
        let mut dice = Dice(seed);
        let mut p = dice.player();
        let grids = [None, Some(BEAT / 4), Some(BEAT), Some(BAR)];
        p.take.grid = grids[dice.draw(4) as usize];
        let start = dice.draw(5) * BEAT / 2;
        p.take.from = start;
        p.cycle = Some((start, 3 * BAR));
        let last = dice.draw(4) as u32;
        let mut key = 60;
        let mut moves = Vec::new();
        let mut held = Vec::<(Ticks, u8)>::new();
        for pass in 0..=last {
            let end = if pass == last {
                start + 1 + dice.draw(3 * BAR - start)
            } else {
                3 * BAR - 1
            };
            let late = held.drain(..);
            let late = late.map(|(over, key)| ((start + over).min(end), key, NoteKind::Off));
            let mut events: Vec<_> = late.collect();
            for _ in 0..dice.draw(7) {
                let down = start + dice.draw(end - start + 1);
                let up = down + dice.draw(BEAT);
                events.push((down, key, ON));
                match up > end && pass < last {
                    true => held.push((up - end, key)),
                    false => events.push((up.min(end), key, NoteKind::Off)),
                }
                key += 1;
            }
            let tick = start + dice.draw(end - start + 1);
            let value = (pass + 1) as f32 / 4.;
            moves.push((tick, value));
            events.push((
                tick,
                0,
                NoteKind::Control {
                    controller: 11,
                    value,
                },
            ));
            events.sort_by_key(|e| e.0);
            for (tick, key, kind) in events {
                p.play(kind, key, heard(pass, tick));
            }
            p.take.look(heard(pass, end), 0., p.cycle);
        }
        let passes = p.take.passes();
        let chosen = p.take.plays(&passes);
        let played = p.played();
        p.check_played_parts(seed);
        let project = p.editor.project();
        let mut visible = BTreeSet::new();
        let mut controls = Vec::new();
        for clip in project.clips_on(p.track) {
            let takes = project.takes_of(clip).into_iter().flat_map(|f| &f.takes);
            for source in takes.map(|t| t.source).chain([clip.source]) {
                let shown = clip.source_start..clip.source_end;
                let notes = project.notes(source);
                visible.extend(
                    notes
                        .iter()
                        .filter(|n| shown.contains(&n.start))
                        .map(|n| n.key),
                );
                let events = project.controls(source);
                controls.extend(
                    events
                        .iter()
                        .filter(|c| shown.contains(&c.tick))
                        .map(|c| (clip.to_timeline(c.tick), c.amount)),
                );
            }
        }
        assert!(
            (60..key).all(|k| visible.contains(&k)),
            "{seed}: {key} {visible:?}"
        );
        assert!(
            moves.iter().all(|m| controls.contains(m)),
            "{seed}: {moves:?} {controls:?}"
        );
        let pass = passes.iter().find(|pass| pass.number == chosen).unwrap();
        for note in &pass.notes {
            assert!(played.iter().any(|n| n.2 == note.key), "{seed}: {played:?}");
        }
    }
}

#[test]
fn even_one_tick_of_a_key_goes_on_if_the_next_region_has_an_attack() {
    let mut p = Player::of_takes(2);
    p.cycle = None;
    p.region_with_note(0, 40);
    p.region_with_note(BAR, 41);
    p.play(ON, 60, heard(0, BEAT));
    p.play(NoteKind::Off, 60, heard(0, BAR + 1));
    p.tap(62, 0, BAR + BEAT);
    assert_eq!(
        p.played(),
        [(BEAT, BAR + 1, 60), (BAR + BEAT, BAR + BEAT + BEAT / 2, 62)]
    );
}

#[test]
fn a_key_and_pedal_go_on_when_the_lower_region_ends_under_the_upper_one() {
    let mut p = Player::of_takes(2);
    p.cycle = None;
    p.region_with_note(0, 40);
    p.region_with_note(2 * BEAT, 41);
    p.play(ON, 60, heard(0, BEAT));
    p.play(PEDAL_DOWN, 0, heard(0, BEAT));
    p.play(NoteKind::Off, 60, heard(0, 5 * BEAT));
    p.play(PEDAL_UP, 0, heard(0, 5 * BEAT));
    assert_eq!(p.played(), [(BEAT, 5 * BEAT, 60)]);
    assert_eq!(p.pedal(), [(BEAT, true), (5 * BEAT, false)]);
}

#[test]
fn losing_one_of_two_tracks_while_finishing_leaves_the_other_take_in_the_preview() {
    let mut p = Player::of_takes(2);
    p.region_with_note(0, 40);
    p.region_with_note(BAR, 41);
    let mut q = Player::of_takes(1);
    q.take.track = p
        .editor
        .add_track(TrackKind::Instrument, "Pad", None)
        .unwrap();
    p.tap(60, 0, 0);
    q.tap(60, 0, 0);
    p.editor.delete_tracks(&[q.take.track]).unwrap();

    let mut recording = crate::recording::Recording::default();
    recording.finishing.notes = vec![p.take, q.take];
    recording.update_overlay();
    recording.preview_takes(&mut p.editor, true, &mut Vec::new());
    let preview = recording
        .project_for_playback(&p.editor)
        .performance(p.track);
    for take in &recording.finishing.notes {
        take.land(&mut p.editor).unwrap();
    }
    assert_eq!(preview, p.editor.project().performance(p.track));
}

#[test]
fn a_key_held_across_an_edge_is_drawn_only_inside_each_region_while_finishing() {
    let mut p = Player::of_takes(2);
    p.cycle = None;
    p.region_with_note(BAR, 41);
    p.play(ON, 62, heard(0, 3 * BEAT));
    p.play(NoteKind::Off, 62, heard(0, 5 * BEAT));
    let (shown, _) = p.take.shown(&mut p.editor, true);
    let spans: Vec<_> = shown
        .iter()
        .map(|n| (n.start, n.start + n.length))
        .collect();
    assert_eq!(spans, [(3 * BEAT, BAR), (BAR, 5 * BEAT)]);
    assert_eq!(p.played(), [(3 * BEAT, 5 * BEAT, 62)]);
}

#[test]
fn an_early_key_is_drawn_at_the_beginning_of_its_source_while_finishing() {
    let mut p = Player::new(BAR, true, None);
    p.take.overlapping = OverlappingMidi::TakeFolder;
    p.play(ON, 62, heard(0, BAR - BEAT / 8));
    p.play(NoteKind::Off, 62, heard(0, BAR + BEAT));
    let (shown, _) = p.take.shown(&mut p.editor, true);
    assert_eq!(p.played(), [(BAR, BAR + BEAT, 62)]);
    assert_eq!((shown[0].start, shown[0].length), (BAR, BEAT));
}

#[test]
fn recovery_after_a_change_of_signature_keeps_both_takes_even_if_the_other_one_plays() {
    let mut p = Player::of_takes(1);
    p.take.look(None, 0., p.cycle);
    let folder = crate::support::TempFolder::new("diary");
    p.take.write_to(folder.path()).unwrap();
    p.tap(60, 0, 0);
    p.tap(62, 1, 0);
    p.take.look(heard(1, 3 * BEAT), 0., p.cycle);
    p.take.save().unwrap();
    p.editor
        .set_bpm(moss_project_model::Bpm::new(90.).unwrap())
        .unwrap();
    p.editor
        .set_signature(0, moss_project_model::TimeSignature::new(3, 4))
        .unwrap();
    let recovered = read(p.take.path().unwrap(), &p.editor).unwrap();
    let live = p.played();
    let takes = p.takes()[0].0.clone();
    p.editor.undo(moss_project_model::UndoScope::Edits).unwrap();
    p.take = recovered;
    let restored = p.played();
    assert_eq!(takes, [vec![60], vec![62]]);
    assert_eq!(p.takes()[0].0, takes);
    // Recovery counts the first bar in the signature of the reopened project.
    assert_eq!(live, [(0, BEAT / 2, 60)]);
    assert_eq!(restored, [(0, BEAT / 2, 62)]);
}

#[test]
fn the_first_attack_snapped_before_a_loop_is_drawn_and_heard_where_it_lands() {
    let mut p = Player::new(BEAT, true, None);
    p.take.overlapping = OverlappingMidi::TakeFolder;
    p.take.grid = Some(BAR);
    let clip = p.editor.add_midi_clip(p.track, BEAT, BAR, "").unwrap();
    p.editor.loop_clips(&[clip], Loop::Until(3 * BAR)).unwrap();
    p.tap(60, 0, BEAT);
    let (shown, _) = p.take.shown(&mut p.editor, true);
    assert_eq!(p.played(), [(0, BEAT / 2, 60)]);
    assert_eq!((shown[0].start, shown[0].length), (0, BEAT / 2));
}

#[test]
fn an_early_attack_keeps_its_time_in_a_region_that_already_has_the_pedal() {
    let mut p = Player::of_takes(3);
    p.cycle = None;
    for start in [0, BAR, 2 * BAR] {
        p.editor.add_midi_clip(p.track, start, BAR, "").unwrap();
    }
    let start = 2 * BAR - BEAT / 8;
    let end = 2 * BAR + BEAT;
    p.play(PEDAL_DOWN, 0, heard(0, BEAT));
    p.play(ON, 60, heard(0, start));
    p.play(NoteKind::Off, 60, heard(0, end));
    p.play(PEDAL_UP, 0, heard(0, end));
    assert_eq!(p.played(), [(start, end, 60)]);
    assert_eq!(p.pedal(), [(BEAT, true), (end, false)]);
}

#[test]
fn a_repeated_attack_on_the_grid_survives_the_tail_of_the_first_note() {
    let mut results = vec![];
    for split in [false, true] {
        let mut p = Player::of_takes(2);
        p.take.grid = Some(BEAT);
        let clips = if split {
            vec![(0, BAR), (BAR, BAR)]
        } else {
            vec![(0, 2 * BAR)]
        };
        for (start, len) in clips {
            p.editor.add_midi_clip(p.track, start, len, "").unwrap();
        }
        for (tick, kind) in [
            (11 * BEAT / 4, ON),
            (31 * BEAT / 8, NoteKind::Off),
            (4 * BEAT, ON),
            (33 * BEAT / 8, NoteKind::Off),
        ] {
            p.play(kind, 60, heard(0, tick));
        }
        p.take.look(heard(1, 5), 5., p.cycle);
        let notes = p.played();
        results.push(notes);
    }
    assert_eq!(results[1], results[0]);
}

#[test]
fn an_early_downbeat_carries_the_pedal_as_far_as_one_on_the_beat() {
    for early in [0, BEAT / 8] {
        let mut p = Player::of_takes(3);
        p.cycle = None;
        for start in [0, BAR, 2 * BAR] {
            p.editor.add_midi_clip(p.track, start, BAR, "").unwrap();
        }
        p.play(PEDAL_DOWN, 0, heard(0, -BEAT));
        p.play(ON, 60, heard(0, BAR - early));
        p.play(NoteKind::Off, 60, heard(0, 5 * BEAT));
        p.play(PEDAL_UP, 0, heard(0, 10 * BEAT));
        p.take.look(heard(0, 3 * BAR), (3 * BAR) as f64, None);
        assert_eq!(p.played(), [(BAR, 5 * BEAT, 60)]);
        assert_eq!(p.pedal(), [(BAR, true), (10 * BEAT, false)], "{early}");
    }
}

impl Player {
    fn bars<const N: usize>(&mut self) -> [ClipId; N] {
        std::array::from_fn(|i| {
            self.editor
                .add_midi_clip(self.track, i as Ticks * BAR, BAR, "")
                .unwrap()
        })
    }

    fn hold_key(&mut self, end: Ticks) {
        self.play(ON, 60, heard(0, BEAT));
        self.play(NoteKind::Off, 60, heard(0, end));
        assert_eq!(self.played(), [(BEAT, end, 60)]);
    }
}

#[test]
fn choosing_an_unrelated_take_keeps_both_attacks_in_playback_and_export() {
    let mut p = Player::of_takes(2);
    let clips = p.bars::<2>();
    let source = p.editor.project().clip(clips[0]).unwrap().source;
    p.editor
        .add_notes(
            source,
            &[NewNote {
                hold: Default::default(),
                start: 2 * BEAT,
                length: 3 * BEAT,
                key: 60,
                velocity: 127,
            }],
        )
        .unwrap();
    p.editor.trim_right(&[(clips[0], BAR)]).unwrap();
    p.hold_key(5 * BEAT);
    p.choose(0, 0);
    assert_eq!(p.music(), [(2 * BEAT, BAR, 60), (BAR, 5 * BEAT, 60)]);
    let file = crate::midi_files::export(p.editor.project(), &clips).unwrap();
    let beat = u64::from(file.division);
    let notes = file.tracks[0].notes.iter();
    let notes: Vec<_> = notes.map(|n| (n.start, n.end)).collect();
    assert_eq!(notes, [(2 * beat, 4 * beat), (4 * beat, 5 * beat)]);
}

fn join_two_of_three_takes(first: usize) {
    use moss_project_model::UndoScope;
    let mut p = Player::of_takes(3);
    let clips = p.bars::<3>();
    p.hold_key(9 * BEAT);
    p.editor.flatten_takes(&clips).unwrap();
    let expected = [(BEAT, 9 * BEAT, 60)];
    assert_eq!(p.music(), expected);
    p.editor.join_clips(&clips[first..first + 2]).unwrap();
    assert_eq!(p.music(), expected);
    p.editor.undo(UndoScope::Edits).unwrap();
    assert_eq!(p.music(), expected);
    p.editor.redo(UndoScope::Edits).unwrap();
    assert_eq!(p.music(), expected);
}

#[test]
fn joining_the_last_two_takes_keeps_the_held_key() {
    join_two_of_three_takes(1);
}

#[test]
fn joining_the_first_two_takes_keeps_the_held_key() {
    join_two_of_three_takes(0);
}

#[test]
fn only_strokes_across_a_take_edge_get_numbers() {
    let mut p = Player::of_takes(4);
    let clips = p.bars::<4>();
    p.tap(50, 0, 0);
    p.play(ON, 60, heard(1, BEAT));
    p.play(PEDAL_DOWN, 0, heard(1, BEAT));
    p.tap(62, 1, 2 * BEAT);
    p.play(pedal(0.8), 0, heard(1, 5 * BEAT));
    p.play(NoteKind::Off, 60, heard(1, 9 * BEAT));
    p.play(PEDAL_UP, 0, heard(1, 9 * BEAT));
    p.play(ON, 60, heard(1, 10 * BEAT));
    p.play(PEDAL_DOWN, 0, heard(1, 10 * BEAT));
    p.play(NoteKind::Off, 60, heard(1, 13 * BEAT));
    p.play(PEDAL_UP, 0, heard(1, 13 * BEAT));
    p.played();
    assert_eq!(
        p.pedal(),
        [
            (BEAT, true),
            (9 * BEAT, false),
            (10 * BEAT, true),
            (13 * BEAT, false)
        ]
    );
    let project = p.editor.project();
    let clips = clips.map(|id| project.clip(id).unwrap());
    let earlier = project.takes_of(clips[0]).unwrap().takes[1].source;
    assert_eq!(project.notes(earlier)[0].key, 50);
    assert_eq!(project.notes(earlier)[0].hold, Default::default());
    let a = project.notes(clips[0].source)[0].hold.to;
    let b = project.notes(clips[1].source)[0].hold.to;
    let c = project.notes(clips[2].source)[1].hold.to;
    assert_eq!(BTreeSet::from([None, a, b, c]).len(), 4);
    let pieces = [(None, a), (a, b), (b, None), (None, c), (c, None)];
    let mut keys = Vec::new();
    let mut pedals = Vec::new();
    for clip in clips {
        for n in project.notes(clip.source).iter() {
            match n.key {
                60 => keys.push((n.hold.from, n.hold.to)),
                62 => assert_eq!(n.hold, Default::default()),
                _ => panic!("{n:?}"),
            }
        }
        for c in project.controls(clip.source).iter() {
            if c.amount == 0. {
                assert_eq!(c.hold, Default::default());
            } else {
                pedals.push((c.hold.from, c.hold.to));
            }
        }
    }
    assert_eq!(keys, pieces);
    let [a, b, c] = [0, 1, 4].map(|i| pedals[i].1);
    assert_eq!(
        BTreeSet::from([None, a, b, c, pieces[0].1, pieces[1].1, pieces[3].1]).len(),
        7
    );
    assert_eq!(
        pedals,
        [
            (None, a),
            (a, b),
            (None, b),
            (b, None),
            (None, c),
            (c, None)
        ]
    );
}

#[test]
fn merge_never_numbers_a_held_key_or_pedal() {
    let mut p = Player::new(0, true, None);
    p.bars::<2>();
    p.play(PEDAL_DOWN, 0, heard(0, BEAT));
    p.play(ON, 60, heard(0, BEAT));
    p.play(NoteKind::Off, 60, heard(0, 5 * BEAT));
    p.play(PEDAL_UP, 0, heard(0, 6 * BEAT));
    p.played();
    let project = p.editor.project();
    for clip in project.clips_on(p.track) {
        assert!(
            project
                .notes(clip.source)
                .iter()
                .all(|n| n.hold == Default::default())
        );
        assert!(
            project
                .controls(clip.source)
                .iter()
                .all(|c| c.hold == Default::default())
        );
    }
}

#[test]
fn the_end_of_a_lower_region_does_not_release_a_second_press_above_it() {
    let mut p = Player::of_takes(2);
    p.region_with_note(0, 40);
    p.region_with_note(2 * BEAT, 41);
    p.play(PEDAL_DOWN, 0, heard(0, BEAT));
    p.play(PEDAL_UP, 0, heard(0, 3 * BEAT));
    p.play(PEDAL_DOWN, 0, heard(0, BAR - BEAT / 2));
    p.play(PEDAL_UP, 0, heard(0, 5 * BEAT));
    p.played();
    assert_eq!(
        p.pedal(),
        [
            (BEAT, true),
            (3 * BEAT, false),
            (BAR - BEAT / 2, true),
            (5 * BEAT, false)
        ]
    );
}

#[test]
fn repeating_a_whole_pad_strikes_it_again() {
    for repeat in ["cycle", "copy", "aliases", "part", "section"] {
        let mut p = Player::of_takes(2);
        let clips = p.bars::<2>();
        let pass = if repeat == "cycle" {
            p.tap(62, 0, BEAT);
            1
        } else {
            p.cycle = None;
            0
        };
        p.play(ON, 60, heard(pass, 0));
        p.play(PEDAL_DOWN, 0, heard(pass, 0));
        let end = 2 * BAR;
        if pass == 1 {
            p.play(NoteKind::Off, 60, heard(2, BEAT / 20));
            p.play(PEDAL_UP, 0, heard(2, BEAT / 20));
        } else {
            p.take.look(heard(0, end), 0., None);
        }
        assert_eq!(p.played(), [(0, end, 60)]);
        let track = p.track;
        match repeat {
            "part" => {
                p.editor.duplicate_part(&[track], 0, end, end).unwrap();
            }
            "section" => {
                let section = p.editor.add_song_section("Verse", end).unwrap();
                p.editor.copy_song_sections(&[section], None).unwrap();
            }
            _ => {
                let to = |clip, start| ClipTarget { clip, track, start };
                let copies = [to(clips[0], end), to(clips[1], end + BAR)];
                p.editor.copy_clips(&copies, repeat == "aliases").unwrap();
            }
        }
        assert_eq!(p.music(), [(0, end, 60), (end, 2 * end, 60)], "{repeat}");
        assert_eq!(
            p.pedal(),
            [(0, true), (end, false), (end, true), (2 * end, false)]
        );
    }
}

#[test]
fn making_the_repeat_independent_keeps_both_attacks() {
    use moss_project_model::UndoScope;
    let mut p = Player::of_takes(2);
    let [clip, right] = p.bars();
    p.play(ON, 60, heard(0, 0));
    p.play(PEDAL_DOWN, 0, heard(0, 0));
    p.take.look(heard(0, 5 * BEAT), 0., p.cycle);
    assert_eq!(p.played(), [(0, 5 * BEAT, 60)]);
    p.editor.delete_clips(&[right]).unwrap();
    let to = ClipTarget {
        clip,
        track: p.track,
        start: BAR,
    };
    let alias = p.editor.copy_clips(&[to], true).unwrap();
    let check = |p: &Player| {
        assert_eq!(p.music(), [(0, BAR, 60), (BAR, 2 * BAR, 60)]);
        assert_eq!(
            p.pedal(),
            [(0, true), (BAR, false), (BAR, true), (2 * BAR, false)]
        );
    };
    check(&p);
    p.editor.make_independent(&alias).unwrap();
    check(&p);
    p.editor.undo(UndoScope::Edits).unwrap();
    check(&p);
    p.editor.redo(UndoScope::Edits).unwrap();
    check(&p);
}

#[test]
fn a_short_tail_left_alone_is_silent() {
    for edit in ["choose", "delete", "quantize"] {
        let mut p = Player::of_takes(2);
        let [left, _] = p.bars();
        let start = 2 * BEAT + BEAT / 20;
        p.play(ON, 60, heard(0, start));
        p.play(ON, 64, heard(0, BAR));
        p.play(NoteKind::Off, 60, heard(0, BAR + EARLY));
        p.play(NoteKind::Off, 64, heard(0, BAR + BEAT));
        let next = (BAR, BAR + BEAT, 64);
        assert_eq!(p.played(), [(start, BAR + EARLY, 60), next]);
        let s = p.editor.project().clip(left).unwrap().source;
        let id = p.editor.project().notes(s)[0].id;
        match edit {
            "choose" => p.choose(0, 0),
            "delete" => p.editor.delete_notes(s, &[id]).unwrap(),
            _ => p.editor.quantize_notes(s, &[id], BEAT, 1.).unwrap(),
        }
        let mut music = p.music();
        music.retain(|n| n.0 >= BAR);
        assert_eq!(music, [next], "{edit}");
    }
}

#[test]
fn quantizing_both_regions_does_not_move_the_middle_of_a_note() {
    let mut p = Player::of_takes(2);
    let edge = BAR + BEAT / 2;
    let clips = [(0, edge), (edge, BAR)]
        .map(|(at, len)| p.editor.add_midi_clip(p.track, at, len, "").unwrap());
    p.play(ON, 60, heard(0, 3 * BEAT + 100));
    p.play(NoteKind::Off, 60, heard(0, 7 * BEAT));
    p.played();
    for id in clips {
        let s = p.editor.project().clip(id).unwrap().source;
        let note = p.editor.project().notes(s)[0].id;
        p.editor
            .quantize_notes_in(id, &[note], BEAT, Default::default())
            .unwrap();
    }
    assert_eq!(p.music(), [(3 * BEAT, 7 * BEAT, 60)]);
}

#[test]
fn splitting_a_held_key_adds_an_attack_even_after_copying_or_recording() {
    let mut p = Player::of_takes(2);
    let [left, _] = p.bars();
    p.hold_key(5 * BEAT);
    let s = p.editor.project().clip(left).unwrap().source;
    let id = p.editor.project().notes(s)[0].id;
    p.editor.split_notes(s, &[id], &[2 * BEAT], None).unwrap();
    let split = [(BEAT, 2 * BEAT, 60), (2 * BEAT, 5 * BEAT, 60)];
    assert_eq!(p.music(), split);
    let right = p.editor.split_clips(&[left], 2 * BEAT).unwrap();
    p.editor.make_independent(&right).unwrap();
    assert_eq!(p.music(), split);
    p.editor.undo(moss_project_model::UndoScope::Edits).unwrap();
    let start = 3 * BEAT;
    let take = NewMidiTake {
        start,
        end: BAR,
        notes: vec![NewNote {
            start,
            length: BEAT,
            key: 70,
            velocity: 90,
            hold: Default::default(),
        }],
        ..Default::default()
    };
    p.editor
        .record_midi_takes(p.track, Some(right[0]), &[take], Some(0))
        .unwrap();
    assert_eq!(
        p.music(),
        [
            split[0],
            (2 * BEAT, start, 60),
            (start, BAR, 70),
            (BAR, 5 * BEAT, 60)
        ]
    );
}

#[test]
fn deleting_a_pedal_adjustment_keeps_the_pedal_down() {
    let mut p = Player::of_takes(2);
    let [left, _] = p.bars();
    p.play(pedal(0.75), 0, heard(0, BEAT));
    p.play(pedal(0.875), 0, heard(0, 3 * BEAT));
    p.play(PEDAL_UP, 0, heard(0, 6 * BEAT));
    p.played();
    let s = p.editor.project().clip(left).unwrap().source;
    let id = p.editor.project().controls(s)[1].id;
    p.editor.delete_controls(s, &[id]).unwrap();
    assert_eq!(p.pedal(), [(BEAT, true), (6 * BEAT, false)]);
}

#[test]
fn a_lower_region_releases_before_a_new_press_even_after_copying() {
    let mut p = Player::of_takes(2);
    let track = p.track;
    let clip = p.editor.add_midi_clip(track, 0, 6 * BEAT, "").unwrap();
    p.editor.add_midi_clip(track, BAR, BAR, "").unwrap();
    p.play(PEDAL_DOWN, 0, heard(0, BEAT));
    p.play(PEDAL_UP, 0, heard(0, BAR));
    p.play(PEDAL_DOWN, 0, heard(0, BAR));
    p.play(PEDAL_UP, 0, heard(0, 7 * BEAT));
    p.played();
    let to = ClipTarget {
        clip,
        track,
        start: 4 * BAR,
    };
    let alias = p.editor.copy_clips(&[to], true).unwrap();
    p.editor.mute_clips(&alias, true).unwrap();
    let expected = [(BEAT, true), (BAR, false), (BAR, true), (7 * BEAT, false)];
    assert_eq!(p.pedal(), expected);
    p.editor.make_independent(&[clip]).unwrap();
    assert_eq!(p.pedal(), expected);
}

#[test]
fn only_letting_go_leaves_the_region_alone() {
    for release in [PEDAL_UP, NoteKind::PitchBend(0.), NoteKind::Pressure(0.)] {
        let mut p = Player::of_takes(1);
        p.region_with_note(0, 40);
        if release == PEDAL_UP {
            p.play(PEDAL_DOWN, 0, heard(0, -BEAT));
        }
        p.play(release, 0, heard(0, 2 * BEAT));
        assert!(p.take.is_empty());
        assert!(p.take.passes().is_empty());
        let folder = crate::support::TempFolder::new("diary");
        p.take.write_to(folder.path()).unwrap();
        let path = p.take.path().unwrap();
        assert!(
            crate::recording::recovery::look_at(
                path,
                &p.editor,
                crate::recording::Unfinished::read
            )
            .unwrap()
            .is_none()
        );
        assert_eq!(p.take.land(&mut p.editor).unwrap(), []);
        assert_eq!(p.music(), [(0, BEAT, 40)]);
    }
}

#[test]
fn expression_at_zero_is_repeated_at_the_start_and_after_a_jump() {
    for pass in [0, 1] {
        let mut p = Player::of_takes(1);
        let zero = NoteKind::Control {
            controller: 11,
            value: 0.,
        };
        p.play(zero, 0, heard(0, if pass == 0 { -BEAT } else { 3 * BEAT }));
        p.tap(62, pass, BEAT);
        p.take.look(heard(pass + 1, 10), 10., p.cycle);
        p.played();
        assert_eq!(p.controls(ControlKind::Controller(11)), [(0, 0.)]);
    }
}

#[test]
fn expression_returns_to_zero_after_a_punch() {
    let mut p = Player::of_takes(2);
    let clip = p.editor.add_midi_clip(p.track, 0, 2 * BAR, "").unwrap();
    let s = p.editor.project().clip(clip).unwrap().source;
    let kind = ControlKind::Controller(11);
    p.editor
        .add_controls(s, &[NewControl::new(BEAT, kind, 0.)])
        .unwrap();
    p.tap(60, 0, BEAT);
    p.take.look(heard(0, BAR), 0., p.cycle);
    p.played();
    assert_eq!(p.controls(kind), [(BAR, 0.)]);
}

#[test]
fn an_early_attack_keeps_its_time_in_a_region_that_already_has_a_key() {
    let mut p = Player::of_takes(3);
    p.bars::<3>();
    let start = 2 * BAR - BEAT / 16;
    p.play(ON, 60, heard(0, BEAT));
    p.play(ON, 62, heard(0, start));
    p.play(NoteKind::Off, 60, heard(0, 9 * BEAT));
    p.play(NoteKind::Off, 62, heard(0, 10 * BEAT));
    assert_eq!(p.played(), [(BEAT, 9 * BEAT, 60), (start, 10 * BEAT, 62)]);
}

#[test]
fn transposing_the_second_region_never_joins_two_different_fingers() {
    let mut p = Player::of_takes(2);
    let [_, right] = p.bars();
    p.play(ON, 60, heard(0, 3 * BEAT));
    p.play(ON, 64, heard(0, 3 * BEAT + 48));
    p.play(NoteKind::Off, 60, heard(0, 5 * BEAT));
    p.play(NoteKind::Off, 64, heard(0, 6 * BEAT));
    p.played();
    p.editor.transpose_regions(&[right], 4).unwrap();
    assert_eq!(
        p.music(),
        [
            (3 * BEAT, BAR, 60),
            (3 * BEAT + 48, BAR, 64),
            (BAR, 5 * BEAT, 64),
            (BAR, 6 * BEAT, 68)
        ]
    );
}

fn beat(at: f64) -> Ticks {
    (at * BEAT as f64).round() as Ticks
}

impl Player {
    fn source(&self, id: ClipId) -> SourceId {
        self.editor.project().clip(id).unwrap().source
    }

    fn two_bars_with_a_held_key(rest: Ticks) -> (Self, [ClipId; 2]) {
        let mut p = Self::of_takes(2);
        let clips = p.bars();
        p.play(ON, 60, heard(0, 3 * BEAT));
        p.play(NoteKind::Off, 60, heard(0, BAR + rest));
        p.tap(72, 0, 6 * BEAT);
        p.played();
        p.choose(0, 0);
        (p, clips)
    }
}

#[test]
fn the_second_bar_of_drums_keeps_its_downbeat_on_its_own_and_on_every_repeat() {
    for edit in [
        "copy", "loop", "move", "delete", "mute", "take", "export", "join",
    ] {
        let mut p = Player::of_takes(2);
        let [a, b] = p.bars();
        for (at, key) in [(0., 36), (1., 38), (3.97, 36), (5., 38), (6., 36), (7., 38)] {
            p.play(ON, key, heard(0, beat(at)));
            p.play(
                NoteKind::Off,
                key,
                heard(0, beat(if at == 3.97 { 4.12 } else { at + 0.1 })),
            );
        }
        assert_eq!(p.played().len(), 6);
        let target = ClipTarget {
            clip: b,
            track: p.track,
            start: 2 * BAR,
        };
        match edit {
            "copy" => {
                p.editor.copy_clips(&[target], false).unwrap();
            }
            "loop" => p.editor.loop_clips(&[b], Loop::Until(3 * BAR)).unwrap(),
            "move" => p.editor.move_clips(&[target]).unwrap(),
            "delete" => p.editor.delete_clips(&[a]).unwrap(),
            "mute" => p.editor.mute_clips(&[a], true).unwrap(),
            "take" => p.choose(0, 0),
            "export" => {
                let file = crate::midi_files::export(p.editor.project(), &[b]).unwrap();
                let keys: Vec<_> = file.tracks[0].notes.iter().map(|n| n.key).collect();
                assert_eq!(keys, [36, 38, 36, 38]);
                continue;
            }
            _ => {
                p.choose(0, 0);
                let copy = p.editor.copy_clips(&[target], false).unwrap()[0];
                for id in [b, copy] {
                    let kick = NewNote {
                        start: 0,
                        length: beat(0.12),
                        key: 36,
                        velocity: 127,
                        hold: Default::default(),
                    };
                    p.editor.add_notes(p.source(id), &[kick]).unwrap();
                }
                p.editor.flatten_takes(&[b, copy]).unwrap();
                let before = p.music();
                p.editor.join_clips(&[b, copy]).unwrap();
                assert_eq!(p.music(), before);
            }
        }
        let at = if matches!(edit, "mute" | "delete" | "take") {
            BAR
        } else {
            2 * BAR
        };
        let hits: Vec<_> = p.music().into_iter().filter(|n| n.0 >= at).collect();
        assert_eq!(
            hits.iter().map(|n| n.2).collect::<Vec<_>>(),
            [36, 38, 36, 38],
            "{edit}"
        );
        assert_eq!(hits[0], (at, at + beat(0.12), 36));
    }
}

#[test]
fn the_greater_part_of_an_early_hit_makes_a_take_even_on_the_last_downbeat() {
    let mut dice = Dice(7);
    for _ in 0..500 {
        let mut p = Player::of_takes(2);
        let [_, b] = p.bars();
        p.tap(38, 0, BEAT);
        let before = 1 + dice.draw(DOWNBEAT);
        let after = 1 + dice.draw(EARLY);
        p.play(ON, 36, heard(0, BAR - before));
        p.play(NoteKind::Off, 36, heard(0, BAR + after));
        p.played();
        let target = ClipTarget {
            clip: b,
            track: p.track,
            start: 2 * BAR,
        };
        p.editor.copy_clips(&[target], false).unwrap();
        let hit = (2 * BAR, 2 * BAR + after, 36);
        assert_eq!(p.music().contains(&hit), after > before, "{before} {after}");
    }
}

#[test]
fn a_chord_struck_around_the_downbeat_keeps_all_three_keys_and_the_pedal() {
    let mut p = Player::of_takes(2);
    p.bars::<2>();
    p.tap(50, 0, BEAT);
    p.play(PEDAL_DOWN, 0, heard(0, beat(3.95)));
    for (key, at) in [(60, 3.97), (64, 3.985), (67, 4.01)] {
        p.play(ON, key, heard(0, beat(at)));
    }
    for key in [60, 64, 67] {
        p.play(NoteKind::Off, key, heard(0, beat(4.15)));
    }
    p.play(PEDAL_UP, 0, heard(0, beat(7.5)));
    p.played();
    p.choose(0, 0);
    let end = beat(4.15);
    assert_eq!(
        p.music(),
        [(BAR, end, 60), (BAR, end, 64), (beat(4.01), end, 67)]
    );
    assert_eq!(p.pedal(), [(BAR, true), (beat(7.5), false)]);
}

#[test]
fn a_late_release_stays_silent_when_the_region_is_joined_extended_or_stretched() {
    for edit in ["join", "extend", "trim", "stretch"] {
        let (mut p, [a, b]) = Player::two_bars_with_a_held_key(EARLY);
        let mut expected = p.music();
        assert_eq!(expected, [(6 * BEAT, beat(6.5), 72)]);
        match edit {
            "join" => {
                p.editor.flatten_takes(&[a, b]).unwrap();
                p.editor.join_clips(&[a, b]).unwrap();
            }
            "stretch" => {
                p.editor.stretch_regions(&[b], 2.).unwrap();
                expected = vec![(8 * BEAT, 9 * BEAT, 72)];
            }
            "trim" => p.editor.trim_left(&[(b, BAR - BEAT / 8)]).unwrap(),
            _ => {
                p.editor.trim_right(&[(a, 3 * BEAT)]).unwrap();
                p.editor.trim_left(&[(b, 3 * BEAT)]).unwrap();
            }
        }
        assert_eq!(p.music(), expected, "{edit}");
    }
}

#[test]
fn a_late_release_inside_a_lower_region_is_silent_after_choosing_another_take_above() {
    let mut p = Player::of_takes(2);
    p.editor.add_midi_clip(p.track, 0, 2 * BAR, "").unwrap();
    p.editor.add_midi_clip(p.track, BAR, 2 * BEAT, "").unwrap();
    p.play(ON, 60, heard(0, 5 * BEAT));
    p.play(NoteKind::Off, 60, heard(0, 6 * BEAT + BEAT / 8));
    p.tap(67, 0, 7 * BEAT);
    assert_eq!(p.played().len(), 2);
    p.choose(BAR, 0);
    assert_eq!(p.music(), [(7 * BEAT, beat(7.5), 67)]);
}

#[test]
fn a_short_window_or_a_shorter_note_keeps_the_attack_of_a_held_key() {
    for edit in ["shorten", "roll", "halve", "move", "loop"] {
        let (mut p, [_, b]) = Player::two_bars_with_a_held_key(2 * BEAT);
        let s = p.source(b);
        let id = p.editor.project().notes(s)[0].id;
        let short = BEAT / 8;
        let expected = match edit {
            "shorten" => {
                p.editor.resize_notes(s, &[id], short - 2 * BEAT).unwrap();
                vec![(BAR, BAR + short)]
            }
            "roll" => {
                p.editor.split_notes(s, &[id], &[], Some(8)).unwrap();
                (0..8)
                    .map(|i| (BAR + i * EARLY, BAR + (i + 1) * EARLY))
                    .collect()
            }
            "halve" => {
                p.editor.resize_notes(s, &[id], -3 * BEAT / 2).unwrap();
                p.editor.stretch_regions(&[b], 0.5).unwrap();
                vec![(BAR, BAR + EARLY)]
            }
            "move" => {
                let cut = 6 * BEAT - short;
                p.editor.split_clips(&[b], cut).unwrap();
                p.editor
                    .move_clips(&[ClipTarget {
                        clip: b,
                        track: p.track,
                        start: 2 * BAR,
                    }])
                    .unwrap();
                vec![(cut, 6 * BEAT), (2 * BAR, BAR + cut)]
            }
            _ => {
                p.editor
                    .loop_clips(&[b], Loop::Until(2 * BAR + short))
                    .unwrap();
                vec![(BAR, 6 * BEAT), (2 * BAR, 2 * BAR + short)]
            }
        };
        let heard: Vec<_> = p
            .music()
            .into_iter()
            .filter(|n| n.2 == 60)
            .map(|(a, b, _)| (a, b))
            .collect();
        assert_eq!(heard, expected, "{edit}");
    }
}

#[test]
fn joining_a_late_release_neither_cuts_nor_ties_a_written_unison() {
    for (at, length) in [(2 * BEAT, 5 * BEAT), (BAR, EARLY), (BAR + BEAT / 16, BEAT)] {
        let (mut p, clips) = Player::two_bars_with_a_held_key(BEAT / 8);
        let extra = p.editor.add_midi_clip(p.track, 0, 2 * BAR, "").unwrap();
        let n = NewNote {
            start: at,
            length,
            key: 60,
            velocity: 120,
            hold: Default::default(),
        };
        p.editor.add_notes(p.source(extra), &[n]).unwrap();
        p.editor.flatten_takes(&clips).unwrap();
        let before = p.music();
        let joined = p.editor.join_clips(&[clips[0], clips[1], extra]).unwrap();
        assert_eq!(p.music(), before);
        assert_eq!(
            p.editor.project().notes(p.source(joined))[0].hold.from,
            None
        );
    }
}

#[test]
fn a_late_release_needs_an_absolute_velocity_or_a_new_attack_to_sound() {
    let (mut p, [_, b]) = Player::two_bars_with_a_held_key(EARLY);
    let s = p.source(b);
    let n = p.editor.project().notes(s)[0];
    assert_eq!(n.velocity, 0);
    p.editor.change_velocity(s, &[n.id], 20).unwrap();
    assert_eq!(p.editor.project().notes(s)[0].velocity, 0);
    p.editor.split_notes(s, &[n.id], &[], Some(2)).unwrap();
    assert_eq!(p.music()[0], (BAR + EARLY / 2, BAR + EARLY, 60));
    p.editor.set_velocity(s, &[n.id], 90).unwrap();
    assert_eq!(p.music()[0], (BAR, BAR + EARLY / 2, 60));
}

#[test]
fn the_lower_region_lets_go_at_the_handover_if_the_upper_take_is_changed() {
    let mut p = Player::of_takes(2);
    let a = p.editor.add_midi_clip(p.track, 0, 6 * BEAT, "").unwrap();
    let b = p.editor.add_midi_clip(p.track, BAR, BAR, "").unwrap();
    p.play(PEDAL_DOWN, 0, heard(0, BEAT));
    p.play(PEDAL_UP, 0, heard(0, 5 * BEAT));
    p.played();
    assert_eq!(p.pedal(), [(BEAT, true), (5 * BEAT, false)]);
    let project = p.editor.project();
    let up = project.controls(p.source(a))[1];
    let down = project.controls(p.source(b))[0];
    assert_eq!((up.tick, up.amount), (BAR, 0.));
    assert!(up.hold.to.is_some());
    assert_eq!(up.hold.to, down.hold.from);
    p.choose(BAR, 0);
    assert_eq!(p.pedal(), [(BEAT, true), (BAR, false)]);
}

#[test]
fn a_press_and_release_on_the_same_tick_keep_their_order_after_an_edit_or_stretch() {
    for stretch in [false, true] {
        let mut p = Player::of_takes(2);
        let len = if stretch { 6 * BEAT } else { BAR };
        let a = p.editor.add_midi_clip(p.track, 0, len, "").unwrap();
        let b = p.editor.add_midi_clip(p.track, BAR, BAR, "").unwrap();
        if stretch {
            p.play(PEDAL_DOWN, 0, heard(0, BAR - 1));
            p.play(PEDAL_UP, 0, heard(0, BAR));
        } else {
            p.play(PEDAL_DOWN, 0, heard(0, BEAT));
            p.play(pedal(0.8), 0, heard(0, 2 * BEAT));
            p.play(PEDAL_UP, 0, heard(0, 5 * BEAT));
        }
        p.tap(65, 0, 6 * BEAT);
        p.played();
        p.editor.mute_clips(&[b], true).unwrap();
        if stretch {
            p.editor.stretch_regions(&[a], 0.25).unwrap();
        } else {
            let s = p.source(a);
            let mut release = p.editor.project().controls(s)[1];
            release.tick = BEAT;
            release.amount = 0.;
            p.editor
                .change_controls(s, &[release], "Change Controller")
                .unwrap();
        }
        assert_eq!(p.pedal(), [(BEAT, true), (BEAT, false)], "{stretch}");
    }
}

#[test]
fn a_take_replaces_the_bass_under_the_second_region_only_if_somebody_plays_there() {
    for both in [true, false] {
        let mut p = Player::of_takes(2);
        p.cycle = None;
        let [a, b] = p.bars();
        let notes = [(BEAT, 40), (6 * BEAT, 41)].map(|(start, key)| NewNote {
            start,
            key,
            length: BEAT / 2,
            velocity: 100,
            hold: Default::default(),
        });
        p.editor
            .record_midi(p.track, Some(a), 0, 2 * BAR, &notes, &[])
            .unwrap();
        assert_eq!(p.regions(), [(0, 2 * BAR), (BAR, 2 * BAR)]);
        p.tap(60, 0, BEAT);
        if both {
            p.tap(62, 0, 6 * BEAT);
        }
        p.take.look(heard(0, 2 * BAR), 0., None);
        let bass = if both { 62 } else { 41 };
        assert_eq!(
            p.played(),
            [(BEAT, beat(1.5), 60), (6 * BEAT, beat(6.5), bass)]
        );
        assert_eq!(p.editor.project().clip(b).unwrap().chosen.is_some(), both);
    }
}

#[test]
fn a_new_pass_replaces_the_pickup_and_pedal_under_the_next_region() {
    for end in [5 * BEAT, 2 * BAR] {
        for cycle in [true, false] {
            for wet in [false, true] {
                let mut p = Player::of_takes(2);
                p.editor.add_midi_clip(p.track, 0, end, "").unwrap();
                p.editor.add_midi_clip(p.track, BAR, BAR, "").unwrap();
                p.play(PEDAL_DOWN, 0, heard(0, BEAT));
                p.tap(50, 0, 2 * BEAT);
                p.play(ON, 72, heard(0, beat(3.9)));
                p.play(NoteKind::Off, 72, heard(0, 6 * BEAT));
                p.play(PEDAL_UP, 0, heard(0, 7 * BEAT));
                if !cycle {
                    p.take.look(heard(1, 10), 0., p.cycle);
                    p.played();
                    p.take = Player::of_takes(2).take;
                    p.take.track = p.track;
                }
                let pass = u32::from(cycle);
                if wet {
                    p.play(PEDAL_DOWN, 0, heard(pass, BEAT));
                }
                p.tap(60, pass, 2 * BEAT);
                p.tap(65, pass, BAR);
                p.tap(67, pass, 5 * BEAT);
                if wet {
                    p.play(PEDAL_UP, 0, heard(pass, 7 * BEAT));
                }
                p.take.look(heard(pass + 1, 10), 0., p.cycle);
                let (shown, _) = p.take.shown(&mut p.editor, true);
                let keys: Vec<_> = p.played().iter().map(|n| n.2).collect();
                assert_eq!(keys, [60, 65, 67], "{end} {cycle} {wet}");
                assert_eq!(shown.iter().map(|n| n.key).collect::<Vec<_>>(), keys);
                let pedal = if wet {
                    vec![(BEAT, true), (7 * BEAT, false)]
                } else {
                    vec![]
                };
                assert_eq!(p.pedal(), pedal);
            }
        }
    }
}

#[test]
fn humanizing_a_held_key_moves_only_its_attack_even_with_a_late_release() {
    use moss_project_model::{Moves, Onset, Retiming};
    for rest in [BEAT, BEAT / 8] {
        for by in [200, -200] {
            for moves in [Moves::Inside, Moves::Beginnings, Moves::Time] {
                let mut p = Player::of_takes(2);
                let clips = p.bars::<2>();
                p.play(ON, 60, heard(0, BEAT));
                p.play(NoteKind::Off, 60, heard(0, BAR + rest));
                p.tap(65, 0, beat(5.5));
                p.played();
                let s = p.source(clips[1]);
                let before = p.editor.project().notes(s)[0];
                let regions = clips.map(|clip| Retiming {
                    clip,
                    mode: None,
                    transients: vec![],
                });
                let result = p
                    .editor
                    .retime(&regions, moves, "Humanize", &|o| Onset {
                        at: o.at + by as f64,
                        strength: 0.5,
                    })
                    .unwrap();
                assert_eq!(result.stayed, 0);
                let after = p.editor.project().notes(s)[0];
                assert_eq!(
                    (after.start, after.velocity),
                    (before.start, before.velocity)
                );
                let end = BAR + rest + if moves == Moves::Time { by } else { 0 };
                let heard: Vec<_> = p.music().into_iter().filter(|n| n.2 == 60).collect();
                assert_eq!(heard, [(BEAT + by, end, 60)]);
            }
        }
    }
}

#[test]
fn an_attack_moved_back_to_the_quarter_note_still_reaches_the_next_region() {
    use moss_project_model::{Moves, Onset, Retiming};
    for quantize in [true, false] {
        let mut p = Player::of_takes(2);
        let clips = p.bars::<2>();
        p.play(ON, 60, heard(0, beat(3.4)));
        p.play(NoteKind::Off, 60, heard(0, beat(4.3)));
        p.played();
        if quantize {
            for clip in clips {
                let id = p.editor.project().notes(p.source(clip))[0].id;
                p.editor
                    .quantize_notes_in(clip, &[id], BEAT, Default::default())
                    .unwrap();
            }
        } else {
            let regions = clips.map(|clip| Retiming {
                clip,
                mode: None,
                transients: vec![],
            });
            p.editor
                .retime(&regions, Moves::Inside, "Align", &|o| Onset {
                    at: o.at - beat(0.4) as f64,
                    ..o
                })
                .unwrap();
        }
        assert_eq!(p.music(), [(3 * BEAT, beat(4.3), 60)]);
    }
}

#[test]
fn a_downbeat_moved_out_of_a_lower_region_goes_on_through_both_halves_above_it() {
    let mut p = Player::of_takes(2);
    for (at, len) in [
        (0, BAR),
        (3 * BEAT, BEAT / 2),
        (beat(3.5), BEAT / 2),
        (BAR, BAR),
    ] {
        p.editor.add_midi_clip(p.track, at, len, "").unwrap();
    }
    p.play(ON, 60, heard(0, 3 * BEAT - BEAT / 16));
    p.play(NoteKind::Off, 60, heard(0, 5 * BEAT));
    assert_eq!(p.played(), [(3 * BEAT, 5 * BEAT, 60)]);
}

#[test]
fn a_pedal_lifted_exactly_at_the_edge_does_not_press_again_in_the_next_take() {
    let mut p = Player::of_takes(2);
    p.bars::<2>();
    p.play(PEDAL_DOWN, 0, heard(0, BEAT));
    p.play(PEDAL_UP, 0, heard(0, BAR));
    p.tap(60, 0, 5 * BEAT);
    p.played();
    assert_eq!(p.pedal(), [(BEAT, true), (BAR, false)]);
    p.choose(0, 0);
    assert!(p.pedal().is_empty());
}

#[test]
fn a_dry_or_wet_first_bar_leaves_the_pedal_of_the_untouched_second_region_alone() {
    // The new pass does not touch it, or lets go before the edge, at it or a little late.
    for up in [None, Some(3 * BEAT), Some(BAR), Some(BAR + EARLY / 2)] {
        for end in [BAR, 2 * BAR] {
            let mut p = Player::of_takes(2);
            p.cycle = None;
            p.editor.add_midi_clip(p.track, 0, end, "").unwrap();
            let b = p.editor.add_midi_clip(p.track, BAR, BAR, "").unwrap();
            p.play(PEDAL_DOWN, 0, heard(0, BEAT));
            p.tap(50, 0, 2 * BEAT);
            p.tap(52, 0, 6 * BEAT);
            p.play(PEDAL_UP, 0, heard(0, 7 * BEAT));
            p.played();
            p.take = Player::of_takes(2).take;
            p.take.track = p.track;
            p.tap(60, 0, 2 * BEAT);
            if let Some(up) = up {
                p.play(PEDAL_DOWN, 0, heard(0, BEAT));
                p.play(PEDAL_UP, 0, heard(0, up));
            }
            p.take.look(heard(0, 2 * BAR), 0., None);
            let keys: Vec<_> = p.played().iter().map(|n| n.2).collect();
            assert_eq!(keys, [60, 52], "{end} {up:?}");
            assert_eq!(
                p.editor
                    .project()
                    .takes_of(p.editor.project().clip(b).unwrap())
                    .unwrap()
                    .takes
                    .len(),
                2
            );
            let pedal = p.pedal();
            let is_down = |tick| pedal.iter().rfind(|e| e.0 <= tick).is_some_and(|e| e.1);
            let down = [BEAT, BAR, 6 * BEAT, 7 * BEAT].map(is_down);
            assert_eq!(
                down,
                [up.is_some(), true, true, false],
                "{end} {up:?} {pedal:?}"
            );
        }
    }
}

#[test]
fn a_fill_before_the_jump_moves_only_if_more_of_the_hit_is_in_the_next_pass() {
    let check = |before, after| {
        let mut p = Player::of_takes(1);
        p.tap(38, 0, BEAT);
        p.play(ON, 45, heard(0, BAR - before));
        p.play(NoteKind::Off, 45, heard(1, after));
        p.tap(40, 1, 2 * BEAT);
        p.take.look(heard(2, SHORTEST), 0., p.cycle);
        let hit = |music: Vec<_>| music.into_iter().find(|&(_, _, key)| key == 45);
        let second = hit(p.played());
        p.choose(0, 0);
        let first = hit(p.music());
        let moved = before <= DOWNBEAT && after > before;
        assert_eq!(
            first,
            (!moved).then_some((BAR - before, BAR, 45)),
            "{before} {after}"
        );
        assert_eq!(second, moved.then_some((0, after, 45)), "{before} {after}");
    };
    for (bpm, early, late) in [
        (120, 60, 5),
        (120, 40, 20),
        (120, 10, 50),
        (60, 120, 10),
        (60, 100, 30),
        (120, 40, 40),
    ] {
        let ticks = |ms: Ticks| (ms * bpm * BEAT + 30_000) / 60_000;
        check(ticks(early), ticks(late));
    }
    let mut dice = Dice(7);
    for _ in 0..500 {
        check(SHORTEST + dice.draw(EARLY), dice.draw(EARLY));
    }
}

#[test]
fn a_key_released_at_the_jump_does_not_drown_out_a_quiet_restrike() {
    let mut p = Player::of_takes(1);
    p.tap(48, 0, BEAT);
    p.play(ON, 60, heard(0, BAR - DOWNBEAT));
    p.play(NoteKind::Off, 60, heard(1, 0));
    p.play(
        NoteKind::On {
            velocity: 40. / 127.,
        },
        60,
        heard(1, 0),
    );
    p.play(NoteKind::Off, 60, heard(1, BEAT / 2));
    p.tap(90, 1, 2 * BEAT);
    p.take.look(heard(2, SHORTEST), 0., p.cycle);
    p.played();
    let strikes = |p: &Player| {
        let music = p.editor.project().performance(p.track);
        music
            .notes
            .iter()
            .filter(|n| n.key == 60)
            .map(|n| (n.start, n.end, n.velocity))
            .collect::<Vec<_>>()
    };
    let second = strikes(&p);
    p.choose(0, 0);
    assert_eq!(
        (strikes(&p), second),
        (vec![(BAR - DOWNBEAT, BAR, 127)], vec![(0, BEAT / 2, 40)])
    );
}

#[test]
fn striking_before_the_jump_writes_a_different_recording_from_striking_on_it() {
    let record = |at| {
        let mut p = Player::of_takes(1);
        let me = Person {
            id: PersonId::from_raw(102),
            name: "Anna".into(),
            colour: None,
        };
        p.editor = Editor::with_session(me, 102 << 40, moss_project_model::Clock::fixed(1_000_000));
        p.track = p
            .editor
            .add_track(TrackKind::Instrument, "Keys", None)
            .unwrap();
        p.take.track = p.track;
        p.tap(48, 0, BEAT);
        p.play(ON, 60, at);
        p.play(NoteKind::Off, 60, heard(1, 154));
        p.tap(90, 1, 2 * BEAT);
        p.take.look(heard(2, SHORTEST), 0., p.cycle);
        p.played();
        p.editor.take_outgoing().pop().unwrap().to_bytes()
    };
    assert!(record(heard(0, BAR - 1690)) != record(heard(1, 0)));
}

#[test]
fn the_first_take_keeps_the_start_of_recording_inside_the_cycle() {
    let first = [0, BEAT].map(|from| {
        let mut p = Player::new(from, true, None);
        p.take.overlapping = OverlappingMidi::TakeFolder;
        p.cycle = Some((0, BAR));
        p.tap(60, 0, BEAT);
        p.tap(62, 1, 2 * BEAT);
        p.take.look(heard(2, SHORTEST), 0., p.cycle);
        p.played();
        let project = p.editor.project();
        let folder = project.takes_of(project.clips().next().unwrap()).unwrap();
        assert_eq!(folder.takes[1].played, Some((0, BAR)));
        folder.takes[0].played
    });
    assert_eq!(first, [Some((0, BAR)), Some((BEAT, BAR))]);
}

#[test]
fn legato_after_joining_two_bars_reaches_past_a_late_release_of_the_previous_take() {
    let mut p = Player::of_takes(2);
    let clips = p.bars::<2>();
    p.play(ON, 60, heard(0, 3 * BEAT));
    p.play(NoteKind::Off, 60, heard(0, BAR + EARLY / 2));
    p.tap(67, 0, 6 * BEAT);
    p.tap(62, 1, 0);
    p.tap(64, 1, 2 * BEAT);
    p.take.look(heard(1, BAR - 1), 0., None);
    p.cycle = None;
    p.played();
    p.editor.flatten_takes(&clips).unwrap();
    let joined = p.editor.join_clips(&clips).unwrap();
    let source = p.source(joined);
    let mut notes = p.editor.project().notes(source).to_vec();
    moss_project_model::Note::connect(&mut notes, true, None);
    p.editor
        .change_notes(source, &notes, "Force Legato")
        .unwrap();
    assert_eq!(p.music()[1], (2 * BEAT, 6 * BEAT, 64));
    assert_eq!(
        notes.iter().find(|n| n.velocity == 0).unwrap().length,
        EARLY / 2
    );
}

#[test]
fn stretching_a_single_tick_of_expression_keeps_the_control_even_when_the_range_rounds_to_zero() {
    use moss_project_model::UndoScope::Edits;
    let mut p = Player::of_takes(2);
    p.cycle = None;
    let [_, right] = p.bars();
    p.tap(60, 0, BEAT);
    p.play(
        NoteKind::Control {
            controller: 11,
            value: 0.5,
        },
        0,
        heard(0, BAR),
    );
    p.played();
    let range = |p: &Player| {
        let project = p.editor.project();
        let folder = project.takes_of(project.clip(right).unwrap()).unwrap();
        folder.takes[1].played
    };
    assert_eq!(range(&p), Some((0, 1)));
    p.editor.stretch_regions(&[right], 0.25).unwrap();
    assert!(
        p.controls(ControlKind::Controller(11))
            .contains(&(BAR, 0.5))
    );
    let stretched = range(&p);
    p.editor.undo(Edits).unwrap();
    assert_eq!(range(&p), Some((0, 1)));
    p.editor.redo(Edits).unwrap();
    assert_eq!((stretched, range(&p)), (Some((0, 0)), Some((0, 0))));
}

fn punching(overlapping: OverlappingMidi, left: Ticks, right: Ticks) -> Player {
    let mut p = Player::new(left, true, None);
    p.take.punch = Some(Punch { left, right });
    p.take.overlapping = overlapping;
    p
}

#[test]
fn autopunch_keeps_the_early_stroke_and_cuts_the_held_keys_and_pedal() {
    let (left, right) = (BEAT, 3 * BEAT);
    for mode in OverlappingMidi::ALL {
        let mut p = punching(mode, left, right);
        p.play(PEDAL_DOWN, 0, heard(0, 0));
        p.play(ON, 60, heard(0, 0));
        p.tap(61, 0, 0);
        p.play(ON, 62, heard(0, left - EARLY));
        p.play(NoteKind::Off, 62, heard(0, left - EARLY / 2));
        assert!(p.take.is_empty());
        p.play(NoteKind::Off, 60, heard(0, left + SHORTEST));
        p.play(ON, 64, heard(0, 2 * BEAT));
        p.play(ON, 65, heard(0, right - 1));
        p.play(ON, 67, heard(0, right));
        p.play(PEDAL_UP, 0, heard(0, BAR));
        let music = p.take.finished();
        let notes: Vec<_> = music
            .notes
            .iter()
            .map(|n| (n.start, n.length, n.key))
            .collect();
        assert_eq!(
            notes,
            [
                (left, SHORTEST, 60),
                (left, EARLY / 2, 62),
                (2 * BEAT, BEAT, 64)
            ]
        );
        let pedal: Vec<_> = music.controls.iter().map(|c| (c.tick, c.amount)).collect();
        assert_eq!(pedal, [(left, 1.), (right, 0.)]);
        assert_eq!(p.played().len(), 3);
        assert_eq!(p.regions(), [(left, right)]);
    }
}

#[test]
fn an_early_stroke_does_not_outlast_a_very_short_punch() {
    let (left, right) = (BEAT, BEAT + EARLY / 4);
    for mode in OverlappingMidi::ALL {
        let mut p = punching(mode, left, right);
        p.play(ON, 60, heard(0, left - EARLY / 2));
        p.play(NoteKind::Off, 60, heard(0, left));
        p.take.look(heard(0, BAR), 0., p.cycle);
        assert_eq!(p.played(), [(left, right, 60)]);
        assert_eq!(p.regions(), [(left, right)]);
    }
}

#[test]
fn a_wheel_after_punch_out_makes_no_take_for_an_older_reader() {
    let mut p = punching(OverlappingMidi::TakeFolder, BEAT, 2 * BEAT);
    let folder = crate::support::TempFolder::new("diary");
    p.take.write_to(folder.path()).unwrap();
    p.play(NoteKind::PitchBend(0.5), 0, heard(0, 2 * BEAT));
    p.play(PEDAL_DOWN, 0, heard(0, BAR));
    p.take.save().unwrap();
    let path = p.take.path().unwrap();
    let text = std::fs::read_to_string(path).unwrap();
    std::fs::write(path, text.replace("punch", "unknown")).unwrap();
    assert!(read(path, &p.editor).unwrap().is_empty());
}

#[test]
fn the_grid_cannot_move_an_attack_out_of_the_punch() {
    let (left, right) = (BEAT + EARLY, 3 * BEAT - EARLY);
    for mode in OverlappingMidi::ALL {
        let mut p = punching(mode, left, right);
        p.cycle = Some((0, BAR));
        p.take.grid = Some(BEAT);
        let folder = crate::support::TempFolder::new("diary");
        p.take.write_to(folder.path()).unwrap();
        p.tap(60, 0, left);
        p.play(ON, 62, heard(0, 2 * BEAT - EARLY));
        p.play(ON, 64, heard(0, right - SHORTEST));
        p.take.look(heard(0, right), 0., p.cycle);
        p.take.save().unwrap();
        let path = p.take.path().unwrap();
        let recovered = read(path, &p.editor).unwrap();
        assert_eq!(recovered.finished(), p.take.finished());
        let text = std::fs::read_to_string(path).unwrap();
        let older = text.replace("punch", "unknown");
        std::fs::write(path, older).unwrap();
        let old = read(path, &p.editor).unwrap();
        assert_eq!(old.grid, None);
        let notes = old.notes();
        assert_eq!(notes.len(), 3);
        assert!(
            notes
                .iter()
                .all(|n| n.start >= left && n.start + n.length <= right)
        );
        let expected = [
            (left, left + BEAT / 2, 60),
            (2 * BEAT, right, 62),
            (right - SHORTEST, right, 64),
        ];
        assert_eq!(p.played(), expected);
    }
}

#[test]
fn each_punch_begins_with_what_is_still_down_and_ends_before_the_gap() {
    let (left, right) = (BEAT, 3 * BEAT);
    for mode in OverlappingMidi::ALL {
        let mut p = punching(mode, left, right);
        p.cycle = Some((0, BAR));
        p.play(ON, 60, heard(0, 2 * BEAT));
        p.play(PEDAL_DOWN, 0, heard(0, 2 * BEAT));
        p.tap(61, 0, right);
        let repeated = p.take.repeated().unwrap();
        if p.take.makes_takes() {
            assert_eq!(repeated.silences, Some((left, right)));
        } else {
            assert_eq!(repeated.notes.len(), 1);
            assert_eq!(repeated.controls.last().unwrap().tick, right);
        }
        p.play(NoteKind::Off, 60, heard(1, 2 * BEAT));
        p.play(ON, 62, heard(1, right + EARLY));
        p.play(PEDAL_UP, 0, heard(1, right + EARLY));
        p.play(ON, 64, heard(2, left - EARLY));
        p.take.look(heard(2, right + 1), 0., p.cycle);
        assert_eq!(p.take.range(), (left, right));
        assert!((p.take.seconds(p.editor.project().tempo()) - 3.).abs() < 1e-6);
        let passes = p.take.passes();
        assert_eq!(passes.len(), 3);
        assert_eq!(p.take.plays(&passes), 2);
        for (pass, keys) in passes.iter().zip([vec![60], vec![60], vec![62, 64]]) {
            assert_eq!((pass.start, pass.end), (left, right));
            assert_eq!(pass.notes.iter().map(|n| n.key).collect::<Vec<_>>(), keys);
            let pedal: Vec<_> = pass.controls.iter().map(|c| (c.tick, c.amount)).collect();
            if pass.number < 2 {
                let down = if pass.number == 0 { 2 * BEAT } else { left };
                assert_eq!(pedal, [(down, 1.), (right, 0.)]);
            } else {
                assert!(pedal.is_empty());
            }
        }
        p.played();
        assert_eq!(p.regions(), [(left, right)]);
        if p.take.makes_takes() {
            let keys = vec![vec![60], vec![60], vec![62, 64]];
            assert_eq!(p.takes(), [(keys, "Take 3".into())]);
        }
    }
}

#[test]
fn moving_the_cycle_in_the_gap_moves_the_next_entry_in_the_log_too() {
    let mut p = punching(OverlappingMidi::TakeFolder, BEAT, 3 * BEAT);
    p.cycle = Some((2 * BEAT, BAR));
    let folder = crate::support::TempFolder::new("diary");
    p.take.write_to(folder.path()).unwrap();
    p.tap(60, 0, 2 * BEAT);
    p.take.look(heard(0, 3 * BEAT), 0., p.cycle);
    p.take.save().unwrap();
    p.cycle = Some((0, BAR));
    p.take.look(heard(0, 7 * BEAT / 2), 0., p.cycle);
    p.tap(62, 1, BEAT);
    // Too late for this pass, also in the log.
    p.cycle = Some((2 * BEAT, BAR));
    p.take.look(heard(1, 5 * BEAT / 2), 0., p.cycle);
    p.take.save().unwrap();
    let recovered = read(p.take.path().unwrap(), &p.editor).unwrap();
    assert_eq!(p.take.notes().len(), 2);
    assert_eq!(recovered.notes(), p.take.notes());
    assert_eq!(recovered.now, p.take.now);
}

#[test]
fn moving_the_cycle_behind_the_jump_leaves_this_pass_alone() {
    let mut p = punching(OverlappingMidi::Merge, BEAT, 3 * BEAT);
    p.cycle = Some((0, BAR));
    p.tap(60, 0, 2 * BEAT);
    p.take.look(heard(1, BEAT / 2), 0., p.cycle);
    p.cycle = Some((2 * BEAT, BAR));
    p.tap(62, 1, BEAT);
    assert_eq!(p.take.notes().len(), 2);
    // An event from before the jump can arrive late.
    p.take.play(&Played {
        kind: ON,
        key: 64,
        from: None,
        heard: heard(0, BAR - 1),
    });
    assert_eq!(p.take.jumps, [(3 * BEAT, BEAT)]);
}

#[test]
fn what_was_played_in_the_gap_stays_outside_when_the_cycle_moves() {
    let mut p = punching(OverlappingMidi::Merge, BEAT, 3 * BEAT);
    p.cycle = Some((2 * BEAT, BAR));
    p.tap(60, 0, 13 * BEAT / 4);
    p.take.look(heard(0, 7 * BEAT / 2 + 1), 0., p.cycle);
    p.cycle = Some((0, BAR));
    p.take.look(heard(0, 15 * BEAT / 4), 0., p.cycle);
    p.take.look(heard(1, 5 * BEAT / 2), 0., p.cycle);
    assert_eq!(p.take.notes(), []);
}

#[test]
fn a_cycle_shortened_behind_the_playhead_leaves_this_pass_going() {
    for mode in OverlappingMidi::ALL {
        let mut p = punching(mode, 0, BAR);
        p.cycle = Some((0, BAR));
        p.tap(60, 0, 2 * BEAT);
        p.play(NoteKind::PitchBend(0.5), 0, heard(0, 3 * BEAT));
        p.cycle = Some((0, 2 * BEAT));
        p.tap(62, 0, 13 * BEAT / 4);
        p.take.look(heard(0, 5 * BEAT), 0., p.cycle);
        let expected = [
            (2 * BEAT, 5 * BEAT / 2, 60),
            (13 * BEAT / 4, 15 * BEAT / 4, 62),
        ];
        assert_eq!(p.played(), expected, "{mode:?}");
    }
}

#[test]
fn the_grid_moves_an_attack_over_the_end_of_a_cycle_shortened_behind_the_playhead() {
    for mode in OverlappingMidi::ALL {
        let mut p = punching(mode, 0, BAR);
        p.take.grid = Some(BEAT);
        p.cycle = Some((0, BAR));
        p.tap(60, 0, 7 * BEAT / 4);
        p.take.look(heard(0, 3 * BEAT), 0., p.cycle);
        p.cycle = Some((0, 2 * BEAT));
        p.take.look(heard(0, 5 * BEAT), 0., p.cycle);
        assert_eq!(p.played(), [(2 * BEAT, 5 * BEAT / 2, 60)], "{mode:?}");
    }
}

#[test]
fn a_key_held_out_of_the_last_pass_stays_when_the_cycle_moves_away() {
    for mode in OverlappingMidi::ALL {
        let mut p = punching(mode, BEAT, 2 * BEAT);
        p.cycle = Some((0, BAR));
        p.tap(60, 0, BEAT);
        p.play(ON, 61, heard(1, 5 * BEAT / 4));
        p.cycle = Some((3 * BEAT, BAR));
        p.play(NoteKind::Off, 61, heard(1, 11 * BEAT / 4));
        p.take.look(heard(3, 7 * BEAT / 2), 0., p.cycle);
        let notes = p.take.notes().into_iter();
        let notes: Vec<_> = notes.map(|n| (n.start, n.length, n.key)).collect();
        let expected = [(BEAT, BEAT / 2, 60), (5 * BEAT / 4, 3 * BEAT / 4, 61)];
        assert_eq!(notes, expected, "{mode:?}");
        assert_eq!(p.take.passes().len(), 2);
    }
}

#[test]
fn a_release_that_waited_across_a_jump_behind_the_range_ends_the_right_stroke() {
    let mut p = punching(OverlappingMidi::Merge, BEAT, 2 * BEAT);
    p.cycle = Some((0, BAR));
    p.tap(60, 0, BEAT);
    p.play(ON, 61, heard(1, 5 * BEAT / 4));
    p.cycle = Some((3 * BEAT, BAR));
    p.take.look(heard(1, 5 * BEAT / 2), 0., p.cycle);
    p.take.look(heard(3, 7 * BEAT / 2), 0., p.cycle);
    p.take.play(&Played {
        kind: NoteKind::Off,
        key: 61,
        from: None,
        heard: heard(1, BAR - 1),
    });
    let notes = p.take.notes();
    assert_eq!(notes.len(), 2);
    assert_eq!(
        (notes[1].start, notes[1].length),
        (5 * BEAT / 4, 3 * BEAT / 4)
    );
}

#[test]
fn a_cycle_moved_away_before_the_punch_in_still_leaves_this_pass_its_punch() {
    for mode in OverlappingMidi::ALL {
        let mut p = punching(mode, 2 * BEAT, 3 * BEAT);
        p.cycle = Some((0, BAR));
        p.tap(60, 0, 2 * BEAT);
        p.take.look(heard(1, BEAT / 2), 0., p.cycle);
        p.cycle = Some((7 * BEAT / 2, 5 * BEAT));
        p.tap(61, 1, 9 * BEAT / 4);
        p.play(ON, 62, heard(1, 11 * BEAT / 4));
        for (pass, tick) in [(1, 9 * BEAT / 2), (2, BAR), (3, BAR)] {
            p.take.look(heard(pass, tick), 0., p.cycle);
        }
        p.cycle = None;
        p.take.look(heard(3, 6 * BEAT), 0., p.cycle);
        let notes = p.take.notes().into_iter();
        let notes: Vec<_> = notes.map(|n| (n.start, n.length, n.key)).collect();
        let expected = [
            (2 * BEAT, BEAT / 2, 60),
            (9 * BEAT / 4, BEAT / 2, 61),
            (11 * BEAT / 4, BEAT / 4, 62),
        ];
        assert_eq!(notes, expected, "{mode:?}");
    }
}

#[test]
fn a_punch_recovers_only_the_part_already_played() {
    let (left, right) = (BEAT, 3 * BEAT);
    for mode in OverlappingMidi::ALL {
        let mut p = punching(mode, left, right);
        p.cycle = Some((0, BAR));
        let folder = crate::support::TempFolder::new("diary");
        p.take.write_to(folder.path()).unwrap();
        p.play(PEDAL_DOWN, 0, heard(0, 1));
        p.tap(55, 0, 2);
        p.play(ON, 60, heard(0, left - EARLY));
        for (pass, tick) in [(0, left - 1), (0, 2 * BEAT), (0, right), (1, right + 1)] {
            p.take.look(heard(pass, tick), 0., p.cycle);
            p.take.save().unwrap();
            let path = p.take.path().unwrap();
            let text = std::fs::read_to_string(path).unwrap();
            assert!(text.contains(&format!("punch = 0 0 {left} {right}\n")));
            assert!(!text.contains(" 55 "));
            let recovered = read(path, &p.editor).unwrap();
            assert_eq!(recovered.range(), p.take.range());
            assert_eq!(recovered.finished(), p.take.finished());
            assert_eq!(recovered.is_empty(), tick < left);
            // Without the line about the range, as 0.2.10 reads it.
            let older = folder.path().join("Older.notes");
            std::fs::write(&older, text.replace("punch", "unknown")).unwrap();
            let older = read(&older, &p.editor).unwrap();
            assert_eq!(older.notes(), p.take.notes());
            // In the gap it has a pedal that goes down and up in one moment.
            let click = if tick < right { 0 } else { 2 };
            let pedal = p.take.finished().controls;
            let older = older.finished().controls;
            assert_eq!(older[..older.len() - click], pedal, "{pass} {tick}");
            if tick == right {
                p.play(PEDAL_UP, 0, heard(pass, right + 1));
            }
            if pass == 1 {
                assert_eq!(recovered.passes().len(), 2);
                assert!(recovered.played_moves().next().is_none());
                assert_eq!(text.matches("on = ").count(), 2);
                assert!(text.contains(&format!("jump = {right} {left}")));
            }
        }
    }
}
