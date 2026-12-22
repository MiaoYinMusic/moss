//! Check note timing at loop boundaries and when playback stalls.
//!
//! Moments that are hard to meet with a real engine. Everything else is in
//! `tests/recording.rs`.

use moss_project_model::{Person, PersonId};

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
            starts_at: counts_in.then_some(from - BAR),
            heard: now,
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
    assert!(!player.take.land(&mut player.editor).unwrap());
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
    player.tap(64, 3, BAR + 2 * BEAT);
    let expected = [(BAR + 2 * BEAT, BAR + 2 * BEAT + BEAT / 2, 64)];
    assert_eq!(player.played(), expected);
    let takes = vec![vec![60], vec![62], vec![64]];
    assert_eq!(player.takes(), [(takes, "Take 3".to_owned())]);
    assert_eq!(player.regions(), [(0, 2 * BAR)]);
}

#[test]
fn a_last_pass_that_was_cut_off_in_its_first_bar_does_not_play() {
    let mut player = Player::of_takes(2);
    for (key, pass) in [(60, 0), (62, 1), (64, 2)] {
        player.tap(key, pass, BEAT);
    }
    assert_eq!(player.take.shown(&player.editor, true)[0].key, 62);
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
    let shown = |player: &Player| -> Vec<u8> {
        let notes = player.take.shown(&player.editor, false).into_iter();
        notes.map(|note| note.key).collect()
    };
    assert_eq!(shown(&player), [62]);
    // Without a cycle, nobody knows yet where it will end.
    player.cycle = None;
    player.take.look(heard(1, 2 * BEAT), 0.0, None);
    let mut player = Player::new(BAR, true, None);
    player.take.overlapping = OverlappingMidi::TakeFolder;
    player.tap(60, 0, BAR + BEAT);
    assert_eq!(now(&player), silent(BAR, MAX_TIME));
    let shown = player.take.shown(&player.editor, true);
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
    p.take.look(heard(1, BAR - 1), 0.0, p.cycle);
    p.played();
    let keys = p.track;
    let clip = p.editor.project().clips_on(keys).next().unwrap().id;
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
        .takes[1]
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
        q.take.land(&mut p.editor).unwrap();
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
        assert_eq!(p.played().last().unwrap().0, BAR - BEAT / 4);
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
            .shown(&p.editor, true)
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
fn a_note_a_little_before_the_next_region_is_a_note_of_that_region() {
    let mut p = Player::of_takes(2);
    p.cycle = None;
    for start in [0, BAR] {
        p.editor.add_midi_clip(p.track, start, BAR, "").unwrap();
    }
    p.tap(60, 0, 0);
    p.play(ON, 62, heard(0, BAR - BEAT / 8));
    p.play(NoteKind::Off, 62, heard(0, BAR + BEAT));
    p.take.look(heard(0, 2 * BAR - 1), 0.0, None);
    let played = p.played();
    assert_eq!(played.len(), 2);
    assert_eq!(
        (played[1].0, played[1].1, played[1].2),
        (BAR, BAR + BEAT, 62)
    );
    let starts: Vec<_> = p.regions().iter().map(|region| region.0).collect();
    assert_eq!(starts, [0, BAR]);
}

impl Player {
    fn region_with_note(&mut self, start: Ticks, key: u8) -> ClipId {
        let clip = self
            .editor
            .add_midi_clip(self.track, start, BAR, "")
            .unwrap();
        let source = self.editor.project().clip(clip).unwrap().source;
        let note = NewNote {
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
        [(BEAT, 2 * BEAT, 60), (BAR, BAR + BEAT / 2, 62)]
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
fn the_finishing_plan_ends_a_held_note_at_the_region_edge() {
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
                let pedal = |tick, amount| NewControl {
                    tick,
                    amount,
                    kind: ControlKind::Controller(64),
                };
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
    assert_eq!(project.performance(p.track).notes[0].end, BAR);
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
fn a_key_held_from_a_thirty_second_before_the_jump_belongs_to_the_next_pass_if_played() {
    for (early, more) in [(BEAT / 8, false), (BEAT / 8, true), (BEAT / 20, true)] {
        let mut p = Player::of_takes(1);
        p.play(ON, 50, heard(0, 0));
        p.play(NoteKind::Off, 50, heard(0, BEAT));
        p.play(ON, 60, heard(0, BAR - early));
        p.play(NoteKind::Off, 60, heard(1, BEAT));
        if more {
            p.play(ON, 62, heard(1, 2 * BEAT));
            p.play(NoteKind::Off, 62, heard(1, 3 * BEAT));
        }
        p.take.look(heard(2, 10), 0., p.cycle);
        if more {
            assert_eq!(p.played(), [(0, BEAT, 60), (2 * BEAT, 3 * BEAT, 62)]);
        } else {
            assert_eq!(p.played(), [(0, BEAT, 50), (BAR - early, BAR, 60)]);
        }
    }
}
