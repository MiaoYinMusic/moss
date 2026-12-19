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
        let notes = self.editor.project().performance(self.track).notes;
        notes.iter().map(|n| (n.start, n.end, n.key)).collect()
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
    let repeated = |player: &Player| player.take.repeated().unwrap().0;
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
