//! Automation, buses, sends and Moss's own effects, as they are heard.

mod support;

#[path = "support/freezing.rs"]
mod freezing;

use std::path::Path;
use std::time::Duration;

use moss_media_files::{Sound, Store, write_wav};
use moss_project_model::{
    Automated, Bend, Bpm, Device, FileHash, MIN_VOLUME_DB, MidiEffect, NewNote, NewRecording,
    Point, SlotId, StackKind, TICKS_PER_QUARTER as BEAT, Tap, Ticks, TrackId, TrackKind, UndoScope,
    fader_decibels, fader_position, gain_of,
};
use moss_project_session::eq_bands::take_band;
use moss_project_session::instrument_presets::{
    InstrumentPreset, Sound as DeviceSound, preset_there,
};
use moss_project_session::{
    AutomationMode, BounceRange, Effect, EqBand, EqChannels, EqCurve, EqType, ExportOptions,
    FactoryDevice, FileState, Format, Instrument, Session, SharingStatus, Silence,
};
use support::{Rig, TICK, difference, peak, until};

const BAR: Ticks = 4 * BEAT;
/// At 120 bpm.
const BAR_TIME: Duration = Duration::from_secs(2);
const LEVEL: f32 = 0.25;

// ---- helpers ------------------------------------------------------------------

/// A track with a sound that is the same everywhere, for 16 bars. Whatever the
/// mixer does with it can be read from a single frame.
fn steady(rig: &mut Rig, name: &str) -> TrackId {
    track_with(rig, name, &vec![LEVEL; 2 * 16 * 96_000])
}

/// A track with these samples from the beginning, left and right in turn.
fn track_with(rig: &mut Rig, name: &str, samples: &[f32]) -> TrackId {
    let path = rig.folder().join("steady.wav");
    write_wav(&path, samples, 48_000.0, 2, Format::Float32).unwrap();
    let store = Store::open(rig.song().join("files")).unwrap();
    let file = FileHash(store.put_file(&path).unwrap().0);
    let recording = NewRecording {
        file,
        frames: samples.len() as u64 / 2,
        beat_zero: 0,
        bpm: None,
        follow_tempo: false,
    };
    let track = rig.edit(|editor| {
        editor.group("Record", |editor| {
            let track = editor.add_track(TrackKind::Audio, name, None)?;
            editor.add_recording(track, recording, 0, 0, name)?;
            Ok(track)
        })
    });
    rig.until("the sound is there", |session| {
        session.file_state(file) == FileState::Ready
    });
    track.unwrap()
}

/// What is heard at the end of this time, as a share of the steady sound. Left and
/// right.
fn heard(rig: &mut Rig, time: Duration) -> [f32; 2] {
    let sound = rig.play_for(time);
    [sound[sound.len() - 2], sound[sound.len() - 1]].map(|sample| sample / LEVEL)
}

#[track_caller]
fn assert_heard(rig: &mut Rig, expected: f32) {
    let found = heard(rig, Duration::from_millis(150));
    for side in found {
        assert!((side - expected).abs() < 0.01, "{found:?}, not {expected}");
    }
}

fn samples(path: &Path) -> Vec<f32> {
    let sound = Sound::load(path, 48_000.0, |_| true).unwrap();
    sound.samples.to_vec()
}

fn values(rig: &Rig, of: Automated) -> Vec<f64> {
    let points = rig.project().points(of);
    points.iter().map(|point| point.value).collect()
}

fn at(rig: &Rig, of: Automated, tick: Ticks) -> f64 {
    let curve = rig.project().curve(of).expect("it has a curve");
    curve.at(tick as f64)
}

/// Moves a fader in a straight line while the song plays.
fn ride(rig: &mut Rig, of: Automated, from: f64, to: f64, time: Duration) {
    let steps = (time.as_secs_f64() / TICK.as_secs_f64()).round() as usize;
    for step in 0..steps {
        let share = step as f64 / (steps - 1) as f64;
        rig.hold(of, from + (to - from) * share);
        rig.play_for(TICK);
    }
}

// ---- faders and curves -----------------------------------------------------------

#[test]
fn without_a_curve_a_fader_stays_where_it_is_left() {
    let mut rig = Rig::new("Anna");
    let track = steady(&mut rig, "Voice");
    let volume = Automated::Volume(track);
    for mode in [AutomationMode::Read, AutomationMode::Touch] {
        rig.set_automation_mode(&[track], mode);
        rig.hold(volume, -12.0);
        rig.release(volume).unwrap();
        assert_eq!(rig.project().track(track).unwrap().volume_db, -12.0);
        assert!(rig.project().curve(volume).is_none());
        rig.edit(|e| e.set_volume(track, 0.0)).unwrap();
    }
    rig.set_automation_mode(&[track], AutomationMode::Read);
    rig.play_from(0);
    assert_heard(&mut rig, 1.0);
    rig.hold(volume, -12.0);
    assert_heard(&mut rig, gain_of(-12.0));
    rig.cancel_hold(volume);
    assert_heard(&mut rig, 1.0);
}

#[test]
fn a_curve_moves_the_fader_and_read_never_writes() {
    let mut rig = Rig::new("Anna");
    let track = steady(&mut rig, "Voice");
    let volume = Automated::Volume(track);
    rig.edit(|e| e.add_points(volume, &[(0, -20.0), (BAR, -20.0), (BAR + 1, 0.0)]))
        .unwrap();
    rig.play_from(0);
    assert_heard(&mut rig, gain_of(-20.0));
    assert_eq!(rig.value_of(volume), Some(-20.0));
    rig.hold(volume, -6.0);
    assert_heard(&mut rig, gain_of(-6.0));
    rig.release(volume).unwrap();
    assert_heard(&mut rig, gain_of(-20.0));
    rig.play_for(BAR_TIME);
    assert_heard(&mut rig, 1.0);
    assert_eq!(rig.value_of(volume), Some(0.0));
    rig.stop();
    assert_eq!(values(&rig, volume), [-20.0, -20.0, 0.0]);

    rig.edit(|e| e.ignore_automation(&[track], true)).unwrap();
    rig.edit(|e| e.set_volume(track, -3.0)).unwrap();
    rig.play_from(0);
    assert_heard(&mut rig, gain_of(-3.0));
}

#[test]
fn touch_writes_while_the_fader_is_held() {
    let mut rig = Rig::new("Anna");
    let track = steady(&mut rig, "Voice");
    let volume = Automated::Volume(track);
    rig.set_automation_mode(&[track], AutomationMode::Touch);
    rig.play_from(0);
    rig.play_for(BAR_TIME);
    let begin = rig.playhead() as Ticks;
    ride(&mut rig, volume, 0.0, -18.0, BAR_TIME);
    assert!(rig.is_writing(volume) && rig.project().curve(volume).is_none());
    let end = rig.playhead() as Ticks;
    rig.release(volume).unwrap();
    assert!(!rig.is_writing(volume));
    let points = rig.project().points(volume).len();
    assert!(points < 12, "{points} points for a straight line");
    assert_eq!(at(&rig, volume, begin - 100), 0.0);
    assert_eq!(at(&rig, volume, end + BEAT), 0.0, "it has gone back");
    for share in [0.25, 0.5, 0.75] {
        let tick = begin + ((end - begin) as f64 * share) as Ticks;
        let found = at(&rig, volume, tick);
        assert!((found + 18.0 * share).abs() < 0.5, "{share}: {found}");
    }
    assert_eq!(rig.project().track(track).unwrap().volume_db, 0.0);

    // It sounds as it did, and it was one step.
    rig.stop();
    rig.play_from(end - 10);
    let found = heard(&mut rig, Duration::from_millis(10))[0];
    assert!((found - gain_of(-18.0)).abs() < 0.03, "{found}");
    rig.stop();
    rig.undo(UndoScope::Edits).unwrap();
    assert!(rig.project().curve(volume).is_none());
}

#[test]
fn latch_goes_on_until_the_song_stops() {
    let mut rig = Rig::new("Anna");
    let track = steady(&mut rig, "Voice");
    let pan = Automated::Pan(track);
    rig.set_automation_mode(&[track], AutomationMode::Latch);
    rig.play_from(0);
    rig.play_for(BAR_TIME);
    rig.hold(pan, 0.5);
    rig.play_for(TICK);
    rig.release(pan).unwrap();
    rig.play_for(BAR_TIME);
    assert_eq!(rig.value_of(pan), Some(0.5));
    assert!(rig.project().curve(pan).is_none());
    rig.stop();
    rig.tick();
    assert_eq!(at(&rig, pan, 2 * BAR - 100), 0.5);
    assert_eq!(at(&rig, pan, 0), 0.0);
    assert_eq!(at(&rig, pan, 3 * BAR), 0.0);
    assert!(!rig.is_writing(pan));
}

#[test]
fn write_also_writes_over_what_nobody_touches() {
    let mut rig = Rig::new("Anna");
    let track = steady(&mut rig, "Voice");
    let (volume, pan) = (Automated::Volume(track), Automated::Pan(track));
    let zigzag: Vec<_> = (0..32)
        .map(|i| (i * BEAT, -f64::from(i as u8 % 2)))
        .collect();
    rig.edit(|e| e.add_points(volume, &zigzag)).unwrap();
    rig.edit(|e| e.add_points(pan, &zigzag)).unwrap();
    rig.set_automation_mode(&[track], AutomationMode::Write);
    rig.play_from(BAR);
    rig.play_for(TICK);
    rig.hold(volume, -9.0);
    rig.play_for(2 * BAR_TIME);
    rig.stop();
    rig.tick();
    // The fader is still in the hand, and nothing plays any more.
    rig.cancel_hold(volume);
    assert_eq!(at(&rig, volume, 2 * BAR), -9.0);
    assert_eq!(at(&rig, volume, 2 * BAR + BEAT / 2), -9.0);
    assert!(at(&rig, pan, 2 * BAR).abs() < 0.05);
    assert!(at(&rig, pan, 2 * BAR + BEAT).abs() < 0.05);
    // Before and after it, all is as it was.
    for tick in [BEAT, 5 * BAR + BEAT] {
        assert_eq!((at(&rig, volume, tick), at(&rig, pan, tick)), (-1.0, -1.0));
    }
    rig.undo(UndoScope::Edits).unwrap();
    assert_eq!(values(&rig, pan).len(), 32, "both in one step");
    assert_eq!(values(&rig, volume).len(), 32);
}

#[test]
fn a_ride_around_the_cycle_is_written_for_each_pass() {
    let mut rig = Rig::new("Anna");
    let track = steady(&mut rig, "Voice");
    let volume = Automated::Volume(track);
    rig.set_automation_mode(&[track], AutomationMode::Latch);
    rig.set_cycle(Some((BAR, 2 * BAR)), true);
    rig.play();
    rig.play_for(BAR_TIME / 2);
    rig.hold(volume, -6.0);
    rig.play_for(BAR_TIME / 4);
    rig.play_for(BAR_TIME / 2);
    // It went around, and the first pass is there.
    assert_eq!(at(&rig, volume, 2 * BAR - 100), -6.0);
    assert_eq!(at(&rig, volume, BAR + BEAT), 0.0);
    assert_eq!(at(&rig, volume, 2 * BAR + 1), 0.0);
    rig.hold(volume, -12.0);
    rig.play_for(BAR_TIME / 8);
    rig.stop();
    rig.tick();
    rig.release(volume).unwrap();
    assert_eq!(at(&rig, volume, BAR + BEAT / 2), -6.0, "the second pass");
    assert_eq!(at(&rig, volume, 2 * BAR - 100), -6.0);
    assert_eq!(at(&rig, volume, 2 * BAR + 1), 0.0);
}

/// The loudness of each half second, in decibels.
fn levels(sound: &[f32]) -> Vec<f64> {
    let level = |part: &[f32; 48_000]| {
        let power: f64 = part.iter().map(|x| f64::from(*x).powi(2)).sum();
        10. * (power / 48_000.).max(1e-12).log10()
    };
    sound.as_chunks().0.iter().map(level).collect()
}

#[test]
fn a_bounce_plays_on_while_a_delay_holds_the_last_note() {
    let mut rig = Rig::new("Anna");
    let track = rig.edit(|e| e.add_track(TrackKind::Instrument, "Keys", None));
    let track = track.unwrap();
    rig.insert_instrument(track, moss_project_session::Instrument::Synth)
        .unwrap();
    let delay = rig.insert_effect(track, Effect::Delay, None).unwrap();
    // One echo after a quarter of a second, and nothing else.
    let knobs = [(0, 0.), (2, 250.), (3, 0.), (10, 0.), (11, 100.)];
    rig.turn_knobs(delay, &knobs.map(|(id, value)| (id, Some(value))))
        .unwrap();
    let freeze = Automated::Knob(delay, 22);
    let note = NewNote {
        hold: Default::default(),
        start: 0,
        length: 2 * BEAT,
        key: 60,
        velocity: 100,
    };
    // The note ends, the hold begins, the region ends, and a bar later the hold.
    let points = [
        (0, 0.),
        (2 * BEAT - 1, 0.),
        (2 * BEAT, 1.),
        (2 * BAR - 1, 1.),
        (2 * BAR, 0.),
    ];
    let made = rig.edit(|e| {
        e.group("Song", |e| {
            let clip = e.add_midi_clip(track, 0, BAR, "Line")?;
            let source = e.project().clip(clip).unwrap().source;
            e.add_notes(source, &[note])?;
            e.add_points(freeze, &points)
        })
    });
    made.unwrap();
    rig.tick();
    rig.play_from(0);
    let live = levels(&rig.play_for(5 * BAR_TIME / 2));
    rig.stop();
    let path = rig.folder().join("Bounce.wav");
    rig.bounce(&path, BounceRange::Song, Format::Float32)
        .unwrap();
    rig.until("the bounce is done", |s| s.bounce_jobs().next().is_none());
    let bounce = samples(&path);
    let seconds = bounce.len() as f64 / 96_000.;
    assert!((4.0..7.0).contains(&seconds), "{seconds} s");
    let bounce = levels(&bounce);
    assert!(live[7] > live[4] - 3., "it is held: {live:.1?}");
    assert!(live[9] < live[7] - 30., "and then it dies away: {live:.1?}");
    for (live, bounce) in live.iter().zip(&bounce) {
        assert!((live - bounce).abs() < 1., "{live:.1} {bounce:.1}");
    }
}

#[test]
fn a_bounce_keeps_the_echo_that_a_late_hold_brings_back() {
    let mut rig = Rig::new("Anna");
    let track = rig
        .edit(|e| e.add_track(TrackKind::Instrument, "Keys", None))
        .unwrap();
    let synth = rig.insert_instrument(track, Instrument::Synth).unwrap();
    rig.turn_knobs(synth, &[(2009, Some(20.))]).unwrap();
    let delay = rig.insert_effect(track, Effect::Delay, None).unwrap();
    // At 60 BPM the first echo comes after a quarter of a second.
    let knobs = [
        (0, 1.),
        (1, 7.),
        (3, 0.),
        (6, 20.),
        (7, 20_000.),
        (10, 0.),
        (11, 100.),
    ];
    rig.turn_knobs(delay, &knobs.map(|(id, value)| (id, Some(value))))
        .unwrap();
    let note = NewNote {
        hold: Default::default(),
        start: 13 * BEAT / 4,
        length: 13 * BEAT / 20,
        key: 60,
        velocity: 100,
    };
    let on = BAR + 3 * BEAT;
    let off = BAR + 5 * BEAT;
    // After the short echo is over, a whole note can still reach the sound.
    let times = [(on - 1, 7. / 20.), (on, 19. / 20.)];
    let hold = [(on - 1, 0.), (on, 1.), (off - 1, 1.), (off, 0.)];
    rig.edit(|e| {
        e.group("Song", |e| {
            e.set_bpm(Bpm::new(60.).unwrap())?;
            let clip = e.add_midi_clip(track, 0, BAR, "Line")?;
            let source = e.project().clip(clip).unwrap().source;
            e.add_notes(source, &[note])?;
            e.add_points(Automated::Knob(delay, 1), &times)?;
            e.add_points(Automated::Knob(delay, 22), &hold)
        })
    })
    .unwrap();
    rig.tick();
    rig.play_from(0);
    let live = levels(&rig.play_for(Duration::from_secs(8)));
    rig.stop();
    assert!(live[12] < -70. && live[14] > -45., "{live:.1?}");

    let path = rig.folder().join("Bounce.wav");
    rig.bounce(&path, BounceRange::Song, Format::Float32)
        .unwrap();
    rig.until("the bounce is done", |s| s.bounce_jobs().next().is_none());
    let bounce = levels(&samples(&path));
    let echo = bounce.get(14).copied().unwrap_or(-120.);
    assert!(echo > -45., "{bounce:.1?}");
}

#[test]
fn a_ride_over_the_types_of_a_reverb_plays_back_each_of_them() {
    let mut rig = Rig::new("Anna");
    let track = steady(&mut rig, "Voice");
    let reverb = rig.insert_effect(track, Effect::Reverb, None).unwrap();
    let of = Automated::Knob(reverb, 0);
    let kind = Effect::Reverb.parameter(0).unwrap();
    rig.set_automation_mode(&[track], AutomationMode::Latch);
    rig.play();
    rig.play_for(BAR_TIME / 2);
    let mut chosen = Vec::new();
    for space in [0., 3., 0., 4., 3., 5., 1.] {
        rig.turn_by_hand(reverb, &[(0, space)], true).unwrap();
        rig.play_for(BAR_TIME / 2);
        chosen.push((rig.playhead() as Ticks - BEAT, kind.text(space)));
        rig.play_for(BAR_TIME / 2);
    }
    rig.stop();
    rig.tick();
    let mut heard = chosen.clone();
    for (tick, space) in &mut heard {
        *space = kind.text(kind.from_unit(at(&rig, of, *tick)));
    }
    assert_eq!(heard, chosen);
}

#[test]
fn thinning_keeps_each_choice_and_undoes_all_curves_together() {
    // The two points in the middle lie next to the line between the others: those of the Type at
    // 1/3072 of the range, those of the Character at a third of the way to the next item.
    for (effect, knob, items) in [
        (Effect::Reverb, 0, [0., 3., 3., 4.]),
        (Effect::Delay, 12, [0., 1., 1., 2.]),
    ] {
        let mut rig = Rig::untitled("Anna");
        let track = rig
            .edit(|e| e.add_track(TrackKind::Audio, "Voice", None))
            .unwrap();
        let slot = rig.insert_effect(track, effect, None).unwrap();
        let parameter = effect.parameter(knob).unwrap();
        let choice = Automated::Knob(slot, knob);
        let places = items.map(|item| parameter.to_unit(item));
        let points = [0, 1, 2, 3].map(|i| (2 * i as i64 * BEAT, places[i]));
        let pans = [Automated::Pan(track), Automated::Pan(TrackId::OUTPUT)];
        let pan = [(0, -1.), (BEAT, 0.0005), (2 * BEAT, 1.)];
        rig.edit(|e| {
            e.add_points(choice, &points)?;
            for of in pans {
                e.add_points(of, &pan)?;
            }
            Ok(())
        })
        .unwrap();
        let curves = [choice, pans[0], pans[1]];
        let removed = rig
            .edit(|e| moss_project_session::thin_automation(e, &curves, 0.05))
            .unwrap();
        assert_eq!(values(&rig, choice), places, "{}", parameter.name);
        assert_eq!(removed, 2);
        for of in pans {
            assert_eq!(values(&rig, of), [-1., 1.]);
        }
        assert_eq!(rig.undo(UndoScope::Edits).unwrap(), "Thin Out Automation");
        for of in pans {
            assert_eq!(values(&rig, of), [-1., 0.0005, 1.]);
        }
    }
}

fn reverb_holding_a_note(rig: &mut Rig, off: Ticks) -> moss_project_model::SlotId {
    let track = rig.edit(|e| e.add_track(TrackKind::Instrument, "Keys", None));
    let track = track.unwrap();
    rig.insert_instrument(track, moss_project_session::Instrument::Synth)
        .unwrap();
    let reverb = rig.insert_effect(track, Effect::Reverb, None).unwrap();
    // A Decay of one second, and nothing but the reverb.
    rig.turn_knobs(reverb, &[(2, Some(1.)), (10, Some(0.)), (11, Some(100.))])
        .unwrap();
    let freeze = Automated::Knob(reverb, 20);
    let note = NewNote {
        hold: Default::default(),
        start: 0,
        length: 2 * BEAT,
        key: 60,
        velocity: 100,
    };
    // The hold starts as the note ends and goes on behind the end of the region.
    let points = [
        (0, 0.),
        (2 * BEAT - 1, 0.),
        (2 * BEAT, 1.),
        (off - 1, 1.),
        (off, 0.),
    ];
    let made = rig.edit(|e| {
        e.group("Song", |e| {
            let clip = e.add_midi_clip(track, 0, BAR, "Line")?;
            let source = e.project().clip(clip).unwrap().source;
            e.add_notes(source, &[note])?;
            e.add_points(freeze, &points)
        })
    });
    made.unwrap();
    reverb
}

#[test]
fn a_bounce_plays_on_while_a_reverb_holds_the_last_note() {
    let mut rig = Rig::new("Anna");
    reverb_holding_a_note(&mut rig, 2 * BAR);
    rig.tick();
    rig.play_from(0);
    let live = levels(&rig.play_for(5 * BAR_TIME / 2));
    rig.stop();
    let path = rig.folder().join("Bounce.wav");
    rig.bounce(&path, BounceRange::Song, Format::Float32)
        .unwrap();
    rig.until("the bounce is done", |s| s.bounce_jobs().next().is_none());
    let bounce = samples(&path);
    let seconds = bounce.len() as f64 / 96_000.;
    assert!((5.0..7.0).contains(&seconds), "{seconds} s");
    let bounce = levels(&bounce);
    assert!(live[7] > live[4] - 3., "it is held: {live:.1?}");
    assert!(live[9] < live[7] - 30., "and then it dies away: {live:.1?}");
    for (live, bounce) in live.iter().zip(&bounce) {
        assert!((live - bounce).abs() < 1., "{live:.1} {bounce:.1}");
    }
}

#[test]
fn a_bounce_keeps_a_hold_that_returns_after_silence() {
    let mut rig = Rig::new("Anna");
    let reverb = reverb_holding_a_note(&mut rig, 3 * BAR);
    let wet = [
        (0, 1.),
        (3 * BEAT, 1.),
        (7 * BEAT / 2, 0.),
        (19 * BEAT / 2, 0.),
        (10 * BEAT, 1.),
    ];
    rig.edit(|e| e.add_points(Automated::Knob(reverb, 11), &wet))
        .unwrap();
    let path = rig.folder().join("Bounce.wav");
    rig.bounce(&path, BounceRange::Song, Format::Float32)
        .unwrap();
    rig.until("the bounce is done", |s| s.bounce_jobs().next().is_none());
    let bounce = levels(&samples(&path));
    // The tail is silent from 2 to 4.5 seconds. The held sound is back at 5 seconds.
    assert!(bounce.len() >= 12, "{bounce:.1?}");
    assert!(bounce[4..9].iter().all(|&db| db < -100.), "{bounce:.1?}");
    assert!(
        bounce[2] > -80. && bounce[10] > bounce[2] - 6.,
        "{bounce:.1?}"
    );
}

/// The second hold keeps what the first one has kept, so the bounce listens far enough back to
/// find the note itself.
#[test]
fn a_range_in_a_hold_has_what_an_earlier_hold_kept() {
    let second = |seconds: f64| (seconds * 2. * BEAT as f64) as Ticks;
    let hold = |on: Ticks, off: Ticks| [(0, 0.), (on - 1, 0.), (on, 1.), (off - 1, 1.), (off, 0.)];
    for effects in [
        [Effect::Delay, Effect::Reverb],
        [Effect::Delay, Effect::Delay],
        [Effect::Reverb, Effect::Reverb],
    ] {
        let mut rig = Rig::new("Anna");
        let track = rig.edit(|e| e.add_track(TrackKind::Instrument, "Keys", None));
        let track = track.unwrap();
        rig.insert_instrument(track, Instrument::Synth).unwrap();
        let note = NewNote {
            hold: Default::default(),
            start: second(40.5),
            length: BEAT / 2,
            key: 69,
            velocity: 100,
        };
        rig.edit(|e| {
            let clip = e.add_midi_clip(track, 0, 60 * BAR, "Line")?;
            let source = e.project().clip(clip).unwrap().source;
            e.add_notes(source, &[note])
        })
        .unwrap();
        let holds = [(41., 69.75), (71.25, 105.)];
        for (effect, (on, off)) in effects.into_iter().zip(holds) {
            let slot = rig.insert_effect(track, effect, None).unwrap();
            // Only the echoes, and a Reverb that does not move.
            let (knobs, freeze) = match effect {
                Effect::Delay => ([(0, 0.), (2, 1000.), (10, 0.), (11, 100.)], 22),
                _ => ([(2, 20.), (7, 0.), (10, 0.), (11, 100.)], 20),
            };
            rig.turn_knobs(slot, &knobs.map(|(id, value)| (id, Some(value))))
                .unwrap();
            let points = hold(second(on), second(off));
            rig.edit(|e| e.add_points(Automated::Knob(slot, freeze), &points))
                .unwrap();
        }
        let mut bounce = |range| {
            let path = rig.folder().join("Bounce.wav");
            rig.bounce(&path, range, Format::Float32).unwrap();
            rig.until("the bounce is done", |s| s.bounce_jobs().next().is_none());
            freezing::samples(&path)
        };
        let whole = bounce(BounceRange::Ticks(0, second(101.)));
        let part = bounce(BounceRange::Ticks(second(100.), second(101.)));
        let expected = &whole[2 * 48_000 * 100..2 * 48_000 * 101];
        let loud = peak(expected);
        assert!(loud > 0.01, "{effects:?}: {loud}");
        let most = difference(expected, &part[..2 * 48_000]);
        assert!(most < 0.01 * loud, "{effects:?}: {most} of {loud}");
    }
}

#[test]
fn when_nothing_plays_a_fader_puts_one_point() {
    let mut rig = Rig::new("Anna");
    let track = steady(&mut rig, "Voice");
    let volume = Automated::Volume(track);
    rig.edit(|e| e.add_points(volume, &[(0, 0.0)])).unwrap();
    rig.seek(BAR);
    rig.tick();
    rig.hold(volume, -6.0);
    rig.release(volume).unwrap();
    assert_eq!(values(&rig, volume), [0.0], "not in Read");
    rig.set_automation_mode(&[track], AutomationMode::Touch);
    for db in [-6.0, -9.0] {
        rig.hold(volume, db);
        rig.release(volume).unwrap();
        assert_eq!(values(&rig, volume), [0.0, db]);
    }
    assert_eq!(rig.project().points(volume)[1].tick, BAR);
}

#[test]
fn a_mute_is_written_until_the_next_click() {
    let mut rig = Rig::new("Anna");
    let track = steady(&mut rig, "Voice");
    let mute = Automated::Mute(track);
    rig.set_value(mute, 1.0).unwrap();
    assert!(rig.project().track(track).unwrap().muted);
    rig.set_value(mute, 0.0).unwrap();
    rig.set_automation_mode(&[track], AutomationMode::Touch);
    rig.play_from(0);
    rig.play_for(BAR_TIME);
    rig.set_value(mute, 1.0).unwrap();
    assert_heard(&mut rig, 0.0);
    rig.play_for(BAR_TIME);
    rig.set_value(mute, 0.0).unwrap();
    rig.play_for(BAR_TIME);
    rig.stop();
    rig.tick();
    let curve: Vec<_> = (0..8).map(|i| at(&rig, mute, i * BAR / 2 + BEAT)).collect();
    assert_eq!(curve, [0.0, 0.0, 1.0, 1.0, 0.0, 0.0, 0.0, 0.0]);
    rig.play_from(0);
    assert_heard(&mut rig, 1.0);
    rig.play_for(BAR_TIME + BAR_TIME / 4);
    assert_heard(&mut rig, 0.0);
}

/// A knob that is written until playback stops, as after a click, hid where a preset puts it.
#[test]
fn a_preset_ends_what_goes_on_as_a_hand_has_left_it() {
    let (threshold, preset, by_hand) = (0, 1, -50.);
    let put = Effect::Compressor.preset(preset).unwrap();
    let put = put.iter().find(|knob| knob.0 == threshold).unwrap().1;
    for mode in [AutomationMode::Touch, AutomationMode::Latch] {
        let mut rig = Rig::new("Anna");
        let (track, _) = rig.add_instrument("Organ");
        let slot = rig.insert_effect(track, Effect::Compressor, None).unwrap();
        let of = Automated::Knob(slot, threshold);
        let (volume, fader) = (Automated::Volume(track), -6.);
        let usual = rig.knob(slot, threshold);
        rig.set_automation_mode(&[track], mode);
        rig.play_from(0);
        rig.play_for(BAR_TIME);
        rig.turn_by_hand(slot, &[(threshold, by_hand)], true)
            .unwrap();
        rig.set_value(volume, fader).unwrap();
        rig.play_for(BAR_TIME);

        assert!(rig.load_preset(slot, usize::MAX).is_err());
        assert_eq!(rig.knob(slot, threshold), Some(by_hand), "{mode:?}");
        rig.load_preset(slot, preset).unwrap();
        rig.play_for(BAR_TIME);
        let heard = rig.knob(slot, threshold).unwrap();
        assert!((heard - put).abs() < 1e-6, "{mode:?}: {heard}, not {put}");
        // What the hand has written stays, and what it has done elsewhere goes on.
        let knob = Effect::Compressor.parameter(threshold).unwrap();
        for (tick, value) in [(BAR / 2, put), (BAR * 3 / 2, by_hand), (BAR * 5 / 2, put)] {
            let there = knob.from_unit(at(&rig, of, tick));
            assert!((there - value).abs() < 1e-6, "{mode:?}, {tick}: {there}");
        }
        assert_eq!(rig.value_of(volume), Some(fader), "{mode:?}");

        // One step for Cmd-Z.
        assert_eq!(rig.undo(UndoScope::Edits).unwrap(), "Load Preset");
        assert!(rig.project().points(of).is_empty(), "{mode:?}");
        assert_eq!(rig.knob(slot, threshold), usual, "{mode:?}");
    }
}

/// Write goes on over a curve with what the preset has, and not with what the hand had.
#[test]
fn a_preset_moves_the_knobs_that_write_writes() {
    let mut rig = Rig::new("Anna");
    let (track, _) = rig.add_instrument("Organ");
    let slot = rig.insert_effect(track, Effect::Compressor, None).unwrap();
    let of = Automated::Knob(slot, 0);
    let knob = Effect::Compressor.parameter(0).unwrap();
    rig.edit(|e| e.add_points(of, &[(0, knob.to_unit(-30.))]))
        .unwrap();
    rig.set_automation_mode(&[track], AutomationMode::Write);
    rig.play_from(0);
    rig.play_for(BAR_TIME);
    rig.turn_by_hand(slot, &[(0, -50.)], true).unwrap();
    rig.play_for(BAR_TIME);
    rig.load_preset(slot, 1).unwrap();
    rig.play_for(BAR_TIME);
    let put = Session::standing_knob(rig.project().slot(slot).unwrap(), 0).unwrap();
    assert!(put > -20. && (rig.knob(slot, 0).unwrap() - put).abs() < 1e-6);
    rig.stop();
    rig.tick();
    for (tick, value) in [(BAR / 2, -30.), (BAR * 3 / 2, -50.), (BAR * 5 / 2, put)] {
        let there = knob.from_unit(at(&rig, of, tick));
        assert!((there - value).abs() < 1e-6, "{tick}: {there}");
    }
}

/// A preset of this device and a knob that it puts far from where it is in a new one, as a share of
/// its way.
fn moved_by_a_preset(rig: &mut Rig, slot: SlotId) -> (usize, Automated, f64) {
    let share = |rig: &Rig, id: u16| {
        let slot = rig.project().slot(slot).unwrap();
        let device = FactoryDevice::of(&slot.device).unwrap();
        let knob = device.parameter(id).unwrap();
        knob.to_unit(Session::standing_knob(slot, id).unwrap())
    };
    let device = FactoryDevice::of(&rig.project().slot(slot).unwrap().device).unwrap();
    let is_smooth = |knob: &&moss_project_session::Parameter| {
        use moss_effects::Kind;
        !knob.fixed
            && !matches!(
                knob.kind,
                Kind::Choice(_) | Kind::List { .. } | Kind::Switch
            )
    };
    let knobs = device.parameters().iter().filter(is_smooth);
    let ids: Vec<_> = knobs.map(|knob| knob.id).collect();
    let before: Vec<_> = ids.iter().map(|&id| share(rig, id)).collect();
    for preset in 0..device.presets().len() {
        rig.load_preset(slot, preset).unwrap();
        let moved = ids.iter().zip(&before).find_map(|(&id, before)| {
            let after = share(rig, id);
            ((after - before).abs() > 0.05).then_some((id, after))
        });
        rig.undo(UndoScope::Edits).unwrap();
        if let Some((id, after)) = moved {
            return (preset, Automated::Knob(slot, id), after);
        }
    }
    panic!("no preset of {} moves a knob", device.name())
}

#[track_caller]
fn assert_written(rig: &Rig, of: Automated, wanted: &[(Ticks, f64)], what: &str) {
    for &(tick, value) in wanted {
        let there = at(rig, of, tick);
        assert!(
            (there - value).abs() < 0.005,
            "{what}, {tick}: {there}, not {value}"
        );
    }
}

/// Write went on with the preset until playback stopped, although nobody saw it in the song.
#[test]
fn undo_of_a_preset_also_takes_it_from_what_write_writes() {
    for device in ["Compressor", "Transposer", "Drums", "Wave Synth"] {
        let mut rig = Rig::new("Anna");
        let (track, _) = rig.add_instrument("Organ");
        let slot = match device {
            "Compressor" => rig.insert_effect(track, Effect::Compressor, None),
            "Transposer" => rig.insert_midi_effect(track, MidiEffect::Transposer, None),
            "Drums" => rig.insert_instrument(track, Instrument::Drums),
            _ => rig.insert_instrument(track, Instrument::WaveSynth),
        };
        let slot = slot.unwrap();
        let (preset, of, put) = moved_by_a_preset(&mut rig, slot);
        let curve = if put < 0.5 { 0.9 } else { 0.1 };
        rig.edit(|e| e.add_points(of, &[(0, curve)])).unwrap();
        rig.set_automation_mode(&[track], AutomationMode::Write);
        rig.play_from(0);
        rig.play_for(BAR_TIME);
        rig.set_value(of, 0.5).unwrap();
        rig.play_for(BAR_TIME);
        rig.load_preset(slot, preset).unwrap();
        rig.play_for(BAR_TIME);
        assert_eq!(rig.undo(UndoScope::Edits).unwrap(), "Load Preset");
        rig.play_for(BAR_TIME);
        assert!((rig.value_of(of).unwrap() - 0.5).abs() < 0.005, "{device}");
        assert!(rig.is_writing(of), "{device}");
        rig.redo(UndoScope::Edits).unwrap();
        rig.play_for(BAR_TIME);
        rig.undo(UndoScope::Edits).unwrap();
        rig.play_for(BAR_TIME);
        rig.stop();
        rig.tick();
        let wanted = [
            (BAR / 2, curve),
            (BAR * 3 / 2, 0.5),
            (BAR * 5 / 2, put),
            (BAR * 7 / 2, 0.5),
            (BAR * 9 / 2, put),
            (BAR * 11 / 2, 0.5),
        ];
        assert_written(&rig, of, &wanted, device);
        // The whole pass is one step, and below it there is none of the preset.
        assert_eq!(rig.undo(UndoScope::Edits).unwrap(), "Write Automation");
        assert_eq!(values(&rig, of), [curve], "{device}");
    }
}

/// The cycle has written its first pass by then, which is the newest step.
#[test]
fn undo_of_a_preset_counts_also_when_the_cycle_has_begun_again() {
    let mut rig = Rig::new("Anna");
    let (track, _) = rig.add_instrument("Organ");
    let slot = rig.insert_effect(track, Effect::Compressor, None).unwrap();
    let of = Automated::Knob(slot, 0);
    rig.edit(|e| e.add_points(of, &[(0, 0.5)])).unwrap();
    rig.set_automation_mode(&[track], AutomationMode::Write);
    rig.set_cycle(Some((0, 2 * BAR)), true);
    rig.play_from(0);
    rig.play_for(BAR_TIME);
    rig.load_preset(slot, 1).unwrap();
    let put = rig.value_of(of).unwrap();
    assert!((put - 0.5).abs() > 0.05);
    rig.play_for(BAR_TIME + BAR_TIME / 2);
    assert_written(&rig, of, &[(BAR / 2, 0.5), (BAR * 3 / 2, put)], "first");
    assert_eq!(rig.undo(UndoScope::Edits).unwrap(), "Write Automation");
    rig.play_for(BAR_TIME / 4);
    assert_eq!(rig.value_of(of), Some(put));
    assert_eq!(rig.undo(UndoScope::Edits).unwrap(), "Load Preset");
    rig.play_for(BAR_TIME / 2);
    rig.stop();
    rig.tick();
    let wanted = [(BAR / 2, put), (BAR, 0.5), (BAR * 3 / 2, 0.5)];
    assert_written(&rig, of, &wanted, "second");
}

/// A busy computer notices the new lap and the Undo in the same tick.
#[test]
fn undo_right_after_the_cycle_has_begun_again_leaves_what_the_preset_played() {
    let mut rig = Rig::new("Anna");
    let (track, _) = rig.add_instrument("Organ");
    let slot = rig.insert_effect(track, Effect::Compressor, None).unwrap();
    let of = Automated::Knob(slot, 0);
    rig.edit(|e| e.add_points(of, &[(0, 0.5)])).unwrap();
    rig.set_automation_mode(&[track], AutomationMode::Write);
    rig.set_cycle(Some((0, 2 * BAR)), true);
    rig.play_from(0);
    rig.play_for(BAR_TIME);
    rig.load_preset(slot, 1).unwrap();
    let put = rig.value_of(of).unwrap();
    assert!((put - 0.5).abs() > 0.05);
    rig.play_for(BAR_TIME - BAR_TIME / 16);
    rig.let_pass(BAR_TIME / 4);
    assert!(rig.playhead() < BAR as f64);
    assert_eq!(rig.undo(UndoScope::Edits).unwrap(), "Load Preset");
    rig.play_for(BAR_TIME / 2);
    rig.stop();
    rig.tick();
    let wanted = [(0, put), (BAR / 8, put), (BAR / 4, 0.5), (BAR / 2, 0.5)];
    assert_written(&rig, of, &wanted, "the second lap");
}

/// Go Back can bring back a preset that was undone, and an undo that was done again.
#[test]
fn go_back_behind_an_undo_gives_write_what_the_song_has_again() {
    let mut rig = Rig::new("Anna");
    let (track, _) = rig.add_instrument("Organ");
    let slot = rig.insert_effect(track, Effect::Compressor, None).unwrap();
    let of = Automated::Knob(slot, 0);
    rig.edit(|e| e.add_points(of, &[(0, 0.5)])).unwrap();
    rig.set_automation_mode(&[track], AutomationMode::Write);
    rig.play_from(0);
    rig.play_for(BAR_TIME);
    rig.load_preset(slot, 1).unwrap();
    let load = rig.history().last().unwrap().id;
    let put = rig.value_of(of).unwrap();
    assert!((put - 0.5).abs() > 0.05);
    rig.play_for(BAR_TIME);
    rig.undo(UndoScope::Edits).unwrap();
    let undo = rig.history().last().unwrap().id;
    rig.play_for(BAR_TIME);
    for to in [load, undo] {
        rig.edit(|e| e.go_back_to(to)).unwrap();
        rig.play_for(BAR_TIME);
    }
    rig.stop();
    rig.tick();
    let wanted = [0.5, put, 0.5, put, 0.5].into_iter().enumerate();
    let wanted: Vec<_> = wanted
        .map(|(bar, value)| (BAR * bar as Ticks + BAR / 2, value))
        .collect();
    assert_written(&rig, of, &wanted, "the pass");
}

/// Go Back to the moment of a Go Back that was undone since takes the preset out again.
#[test]
fn go_back_behind_the_undo_of_go_back_takes_the_preset_from_what_write_writes() {
    let mut rig = Rig::new("Anna");
    let (track, _) = rig.add_instrument("Organ");
    let slot = rig.insert_effect(track, Effect::Compressor, None).unwrap();
    let of = Automated::Knob(slot, 0);
    rig.edit(|e| e.add_points(of, &[(0, 0.5)])).unwrap();
    let last = |rig: &Rig| rig.history().last().unwrap().id;
    let start = last(&rig);
    rig.set_automation_mode(&[track], AutomationMode::Write);
    rig.play_from(0);
    rig.play_for(BAR_TIME);
    rig.load_preset(slot, 1).unwrap();
    let put = rig.value_of(of).unwrap();
    assert!((put - 0.5).abs() > 0.05);
    rig.play_for(BAR_TIME);
    rig.edit(|e| e.go_back_to(start)).unwrap();
    let back = last(&rig);
    rig.play_for(BAR_TIME);
    rig.undo(UndoScope::Edits).unwrap();
    rig.play_for(BAR_TIME);
    rig.edit(|e| e.go_back_to(back)).unwrap();
    rig.play_for(BAR_TIME);
    rig.stop();
    rig.tick();
    let wanted = [0.5, put, 0.5, put, 0.5].into_iter().enumerate();
    let wanted: Vec<_> = wanted
        .map(|(bar, value)| (BAR * bar as Ticks + BAR / 2, value))
        .collect();
    assert_written(&rig, of, &wanted, "the pass");
}

/// The second load is no step, because the song has the preset already.
#[test]
fn undo_of_a_preset_that_was_loaded_again_over_a_hand_gives_back_the_hand() {
    let mut rig = Rig::new("Anna");
    let (track, _) = rig.add_instrument("Organ");
    let slot = rig.insert_effect(track, Effect::Compressor, None).unwrap();
    let of = Automated::Knob(slot, 0);
    rig.edit(|e| e.add_points(of, &[(0, 0.5)])).unwrap();
    rig.set_automation_mode(&[track], AutomationMode::Write);
    rig.play_from(0);
    rig.play_for(BAR_TIME);
    rig.load_preset(slot, 1).unwrap();
    let put = rig.value_of(of).unwrap();
    rig.play_for(BAR_TIME);
    rig.set_value(of, 0.25).unwrap();
    rig.play_for(BAR_TIME);
    let steps = rig.history().len();
    rig.load_preset(slot, 1).unwrap();
    assert_eq!(rig.history().len(), steps);
    rig.play_for(BAR_TIME);
    assert_eq!(rig.undo(UndoScope::Edits).unwrap(), "Load Preset");
    rig.play_for(BAR_TIME);
    rig.stop();
    rig.tick();
    let wanted = [0.5, put, 0.25, put, 0.25].into_iter().enumerate();
    let wanted: Vec<_> = wanted
        .map(|(bar, value)| (BAR * bar as Ticks + BAR / 2, value))
        .collect();
    assert_written(&rig, of, &wanted, "the pass");
}

/// Each preset gives back the one before it, and only its own undo does.
#[test]
fn undo_of_something_else_leaves_the_preset_that_write_writes() {
    let mut rig = Rig::new("Anna");
    let (track, _) = rig.add_instrument("Organ");
    let slot = rig.insert_effect(track, Effect::Compressor, None).unwrap();
    let of = Automated::Knob(slot, 0);
    rig.edit(|e| e.add_points(of, &[(0, 0.5)])).unwrap();
    rig.set_automation_mode(&[track], AutomationMode::Write);
    let now = |rig: &Rig| rig.value_of(of).unwrap();
    rig.play_from(0);
    rig.play_for(BAR_TIME);
    rig.load_preset(slot, 1).unwrap();
    let first = now(&rig);
    rig.play_for(BAR_TIME);
    rig.load_preset(slot, 2).unwrap();
    let second = now(&rig);
    assert!(first != second && first != 0.5 && second != 0.5);
    rig.play_for(BAR_TIME);
    rig.edit(|e| e.rename_track(track, "Choir")).unwrap();
    rig.play_for(BAR_TIME / 2);
    assert_eq!(rig.undo(UndoScope::Edits).unwrap(), "Rename Track");
    rig.play_for(BAR_TIME / 2);
    assert_eq!(now(&rig), second);
    rig.undo(UndoScope::Edits).unwrap();
    rig.play_for(BAR_TIME);
    assert_eq!(now(&rig), first);
    // The hand comes after the preset, so that no undo of it moves the knob.
    rig.set_value(of, 0.25).unwrap();
    rig.play_for(BAR_TIME);
    rig.undo(UndoScope::Edits).unwrap();
    rig.play_for(BAR_TIME);
    assert_eq!(now(&rig), 0.25);
    rig.stop();
    rig.tick();
    let wanted = [0.5, first, second, second, first, 0.25, 0.25];
    let wanted = wanted.into_iter().enumerate();
    let wanted: Vec<_> = wanted
        .map(|(bar, value)| (BAR * bar as Ticks + BAR / 2, value))
        .collect();
    assert_written(&rig, of, &wanted, "the pass");
}

/// The hand that pulls hears nothing of it, but what goes on after Escape is without the preset.
#[test]
fn a_pull_that_is_given_up_goes_back_behind_a_preset_that_was_undone() {
    let mut rig = Rig::new("Anna");
    let (track, _) = rig.add_instrument("Organ");
    let slot = rig.insert_effect(track, Effect::Compressor, None).unwrap();
    let of = Automated::Knob(slot, 0);
    let knob = Effect::Compressor.parameter(0).unwrap();
    rig.edit(|e| e.add_points(of, &[(0, knob.to_unit(-30.))]))
        .unwrap();
    rig.set_automation_mode(&[track], AutomationMode::Write);
    rig.play_from(0);
    rig.play_for(BAR_TIME);
    rig.turn_by_hand(slot, &[(0, -50.)], false).unwrap();
    rig.play_for(BAR_TIME);
    rig.load_preset(slot, 1).unwrap();
    let put = Session::standing_knob(rig.project().slot(slot).unwrap(), 0).unwrap();
    rig.play_for(BAR_TIME);
    rig.undo(UndoScope::Edits).unwrap();
    rig.play_for(BAR_TIME);
    assert_eq!(rig.knob(slot, 0), Some(-50.), "the hand goes on");
    rig.drop_hold(slot, &[0]);
    rig.play_for(BAR_TIME);
    rig.stop();
    rig.tick();
    let wanted = [(1, -30.), (3, -30.), (5, put), (7, -30.), (9, -30.)];
    let wanted = wanted.map(|(half, value)| (half * BAR / 2, knob.to_unit(value)));
    assert_written(&rig, of, &wanted, "the pass");
}

/// Somebody who still holds the knob hears what the hand does, and the preset after that.
#[test]
fn a_hand_that_holds_a_knob_goes_on_over_a_preset() {
    let mut rig = Rig::new("Anna");
    let (track, _) = rig.add_instrument("Organ");
    let slot = rig.insert_effect(track, Effect::Compressor, None).unwrap();
    rig.set_automation_mode(&[track], AutomationMode::Touch);
    rig.play_from(0);
    rig.play_for(BAR_TIME);
    rig.turn_by_hand(slot, &[(0, -50.)], false).unwrap();
    rig.play_for(BAR_TIME / 2);
    rig.load_preset(slot, 1).unwrap();
    rig.play_for(BAR_TIME / 2);
    assert_eq!(rig.knob(slot, 0), Some(-50.));
    rig.turn_by_hand(slot, &[(0, -50.)], true).unwrap();
    rig.play_for(BAR_TIME);
    let put = Session::standing_knob(rig.project().slot(slot).unwrap(), 0).unwrap();
    assert!(put > -20. && (rig.knob(slot, 0).unwrap() - put).abs() < 1e-6);
}

/// Escape gives the knob back to what went on before the hand took it, but not past a preset.
#[test]
fn a_pull_that_is_given_up_does_not_bring_back_what_a_preset_has_ended() {
    let knob = Effect::Compressor.parameter(0).unwrap();
    for mode in [AutomationMode::Latch, AutomationMode::Write] {
        let mut rig = Rig::new("Anna");
        let (track, _) = rig.add_instrument("Organ");
        let slot = rig.insert_effect(track, Effect::Compressor, None).unwrap();
        let of = Automated::Knob(slot, 0);
        if mode == AutomationMode::Write {
            rig.edit(|e| e.add_points(of, &[(0, knob.to_unit(-30.))]))
                .unwrap();
        }
        rig.set_automation_mode(&[track], mode);
        rig.play_from(0);
        rig.play_for(BAR_TIME);
        rig.turn_by_hand(slot, &[(0, -50.)], true).unwrap();
        rig.play_for(BAR_TIME);
        rig.turn_by_hand(slot, &[(0, -10.)], false).unwrap();
        rig.play_for(BAR_TIME / 2);
        rig.load_preset(slot, 1).unwrap();
        assert_eq!(rig.knob(slot, 0), Some(-10.), "{mode:?}: the hand goes on");
        rig.play_for(BAR_TIME / 2);
        rig.drop_hold(slot, &[0]);
        rig.play_for(BAR_TIME);

        let put = Session::standing_knob(rig.project().slot(slot).unwrap(), 0).unwrap();
        let heard = rig.knob(slot, 0).unwrap();
        assert!(
            put > -20. && (heard - put).abs() < 1e-6,
            "{mode:?}: {heard}"
        );
        rig.stop();
        rig.tick();
        for (tick, value) in [(BAR * 3 / 2, -50.), (BAR * 7 / 2, put)] {
            let there = knob.from_unit(at(&rig, of, tick));
            assert!((there - value).abs() < 1e-6, "{mode:?}, {tick}: {there}");
        }
    }
}

/// Escape writes what would be there without the pull: each preset from where it was loaded.
#[test]
fn presets_that_are_loaded_in_a_pull_stand_from_their_places_on() {
    let knob = Effect::Compressor.parameter(0).unwrap();
    let mut rig = Rig::new("Anna");
    let (track, _) = rig.add_instrument("Organ");
    let slot = rig.insert_effect(track, Effect::Compressor, None).unwrap();
    let of = Automated::Knob(slot, 0);
    rig.edit(|e| e.add_points(of, &[(0, knob.to_unit(-30.))]))
        .unwrap();
    rig.set_automation_mode(&[track], AutomationMode::Write);
    let stands = |rig: &Rig| Session::standing_knob(rig.project().slot(slot).unwrap(), 0).unwrap();
    rig.play_from(0);
    rig.play_for(BAR_TIME / 2);
    rig.turn_by_hand(slot, &[(0, -50.)], true).unwrap();
    rig.play_for(BAR_TIME / 2);
    rig.turn_by_hand(slot, &[(0, -10.)], false).unwrap();
    rig.play_for(BAR_TIME);
    rig.load_preset(slot, 1).unwrap();
    let first = stands(&rig);
    rig.play_for(BAR_TIME);
    rig.load_preset(slot, 2).unwrap();
    let second = stands(&rig);
    rig.play_for(BAR_TIME);
    rig.drop_hold(slot, &[0]);
    rig.play_for(BAR_TIME / 2);
    rig.stop();
    rig.tick();
    assert!(first != second && ![first, second].contains(&-50.));
    let wanted = [
        (BAR * 3 / 2, -50.),
        (BAR * 5 / 2, first),
        (BAR * 7 / 2, second),
        (BAR * 17 / 4, second),
    ];
    for (tick, value) in wanted {
        let there = knob.from_unit(at(&rig, of, tick));
        assert!((there - value).abs() < 1e-6, "{tick}: {there}, not {value}");
    }
}

/// No preset has the Root of a Transposer, so none changes what is written there.
#[test]
fn a_preset_leaves_a_knob_alone_that_it_does_not_have() {
    let transposer = MidiEffect::Transposer;
    let index = transposer.knobs().iter().position(|it| it.name == "Root");
    let id = transposer.knobs()[index.unwrap()].id;
    for mode in [AutomationMode::Latch, AutomationMode::Write] {
        let mut rig = Rig::new("Anna");
        let (track, _) = rig.add_instrument("Organ");
        let slot = rig.insert_midi_effect(track, transposer, None).unwrap();
        let (root, by_hand) = (Automated::Knob(slot, id), 7. / 11.);
        rig.edit(|e| e.add_points(root, &[(0, 1.)])).unwrap();
        rig.set_automation_mode(&[track], mode);
        rig.play_from(0);
        rig.play_for(BAR_TIME);
        rig.set_value(root, by_hand).unwrap();
        rig.play_for(BAR_TIME);
        rig.load_preset(slot, 1).unwrap();
        rig.play_for(BAR_TIME);
        assert_eq!(rig.value_of(root), Some(by_hand), "{mode:?}");
        rig.stop();
        rig.tick();
        let there = at(&rig, root, BAR * 5 / 2);
        assert!((there - by_hand).abs() < 1e-6, "{mode:?}: {there}");
    }
}

// ---- ways --------------------------------------------------------------------------

#[test]
fn buses_and_sends_are_heard() {
    let mut rig = Rig::new("Anna");
    let voice = steady(&mut rig, "Voice");
    let group = rig.edit(|e| e.group_into_bus(&[voice], "Group")).unwrap();
    rig.edit(|e| e.set_volume(group, -6.0)).unwrap();
    rig.play_from(0);
    assert_heard(&mut rig, gain_of(-6.0));
    let (send, echo) = rig.edit(|e| e.add_send_to_new_bus(voice, "Echo")).unwrap();
    assert_heard(&mut rig, gain_of(-6.0));
    rig.edit(|e| e.set_send_level(send, -12.0)).unwrap();
    assert_heard(&mut rig, gain_of(-6.0) + gain_of(-12.0));

    // Only before the fader does it matter where that is.
    rig.edit(|e| e.set_volume(voice, MIN_VOLUME_DB)).unwrap();
    assert_heard(&mut rig, 0.0);
    rig.edit(|e| e.set_send_tap(send, Tap::PreFader)).unwrap();
    assert_heard(&mut rig, gain_of(-12.0));
    rig.edit(|e| e.set_volume(voice, 0.0)).unwrap();

    rig.solo_tracks(&[echo], true);
    assert_heard(&mut rig, gain_of(-12.0));
    assert!(!rig.track_state(voice).silenced_by_solo);
    assert!(rig.track_state(group).silenced_by_solo);
    rig.solo_tracks(&[echo], false);
    rig.solo_tracks(&[voice], true);
    assert_heard(&mut rig, gain_of(-6.0) + gain_of(-12.0));
    rig.solo_nothing();

    rig.edit(|e| e.set_volume(TrackId::OUTPUT, -20.0)).unwrap();
    assert_heard(&mut rig, (gain_of(-6.0) + gain_of(-12.0)) * gain_of(-20.0));
    rig.edit(|e| e.delete_tracks(&[group, echo])).unwrap();
    assert_heard(&mut rig, gain_of(-20.0));
}

// ---- silence -----------------------------------------------------------------------

/// `track` is the only one with a sound, so what is heard is what is heard of it.
#[track_caller]
fn assert_silence(rig: &mut Rig, track: TrackId, why: Option<Silence>) {
    assert_eq!(rig.silence(track), why);
    let [left, right] = heard(rig, Duration::from_millis(150));
    assert_eq!(left.max(right) < 0.001, why.is_some(), "{left} {right}");
}

fn mute(rig: &mut Rig, track: TrackId, on: bool) {
    rig.edit(|e| e.mute_tracks(&[track], on)).unwrap();
}

fn stack(rig: &mut Rig, tracks: &[TrackId], kind: StackKind) -> TrackId {
    rig.edit(|e| e.create_track_stack(tracks, kind, ""))
        .unwrap()
}

#[test]
fn a_track_knows_that_a_folder_around_it_is_muted() {
    let mut rig = Rig::new("Anna");
    let voice = steady(&mut rig, "Voice");
    let folder = stack(&mut rig, &[voice], StackKind::Folder);
    let outer = stack(&mut rig, &[folder], StackKind::Folder);
    rig.play_from(0);
    assert_silence(&mut rig, voice, None);

    mute(&mut rig, voice, true);
    assert_silence(&mut rig, voice, Some(Silence::Muted));
    assert_eq!([folder, outer].map(|id| rig.silence(id)), [None; 2]);
    mute(&mut rig, voice, false);
    assert_silence(&mut rig, voice, None);

    mute(&mut rig, folder, true);
    assert_silence(&mut rig, voice, Some(Silence::Stack(folder)));
    assert_eq!(rig.silence(folder), Some(Silence::Muted));
    assert_eq!(rig.silence(outer), None);
    // Its own mute is the first thing to look at.
    mute(&mut rig, voice, true);
    assert_silence(&mut rig, voice, Some(Silence::Muted));
    mute(&mut rig, voice, false);
    mute(&mut rig, folder, false);

    mute(&mut rig, outer, true);
    assert_silence(&mut rig, voice, Some(Silence::Stack(outer)));
    assert_eq!(rig.silence(folder), Some(Silence::Stack(outer)));
    mute(&mut rig, outer, false);
    assert_silence(&mut rig, voice, None);

    // On a curve and in a hand.
    let of = Automated::Mute(folder);
    let from = [(0, 0.0), (BAR, 1.0), (2 * BAR, 0.0)];
    rig.edit(|e| e.add_points(of, &from)).unwrap();
    for (bar, why) in [(0, None), (1, Some(Silence::Stack(folder))), (2, None)] {
        rig.play_from(bar * BAR + BEAT);
        rig.play_for(TICK);
        assert_silence(&mut rig, voice, why);
    }
    rig.set_automation_mode(&[folder], AutomationMode::Touch);
    rig.hold(of, 1.0);
    assert_silence(&mut rig, voice, Some(Silence::Stack(folder)));
}

/// Its mute shuts only the way through its bus.
#[test]
fn a_track_in_a_muted_summing_stack_is_silent_unless_it_goes_somewhere_else() {
    let mut rig = Rig::new("Anna");
    let voice = steady(&mut rig, "Voice");
    let folder = stack(&mut rig, &[voice], StackKind::Folder);
    let sum = stack(&mut rig, &[folder], StackKind::Summing);
    let silent = Some(Silence::Stack(sum));
    mute(&mut rig, sum, true);
    rig.play_from(0);
    assert_silence(&mut rig, voice, silent);
    assert_eq!(rig.silence(folder), silent);

    let (send, echo) = rig.edit(|e| e.add_send_to_new_bus(voice, "Echo")).unwrap();
    assert_silence(&mut rig, voice, silent);
    rig.edit(|e| e.set_send_level(send, -6.0)).unwrap();
    assert_silence(&mut rig, voice, None);
    assert_eq!([folder, echo].map(|id| rig.silence(id)), [None; 2]);
    rig.edit(|e| e.bypass_send(send, true)).unwrap();
    assert_silence(&mut rig, voice, silent);
    rig.edit(|e| e.bypass_send(send, false)).unwrap();
    mute(&mut rig, echo, true);
    assert_silence(&mut rig, voice, silent);
    assert_eq!(rig.silence(echo), Some(Silence::Muted));

    rig.edit(|e| e.set_output(&[voice], Some(TrackId::OUTPUT)))
        .unwrap();
    assert_silence(&mut rig, voice, None);
    rig.edit(|e| e.set_output(&[voice], Some(sum))).unwrap();
    // One sees where the fader is, but not that the stack is muted.
    rig.edit(|e| e.set_volume(voice, MIN_VOLUME_DB)).unwrap();
    assert_silence(&mut rig, voice, silent);
    rig.edit(|e| e.set_volume(voice, 0.0)).unwrap();
    mute(&mut rig, sum, false);
    assert_silence(&mut rig, voice, None);

    // This folder shuts the bus, but not what goes past it.
    let outer = stack(&mut rig, &[sum], StackKind::Folder);
    mute(&mut rig, outer, true);
    assert_silence(&mut rig, voice, Some(Silence::Stack(outer)));
    mute(&mut rig, echo, false);
    assert_silence(&mut rig, voice, None);
    assert_eq!(rig.silence(sum), Some(Silence::Stack(outer)));
}

#[test]
fn a_solo_somewhere_else_is_the_last_reason_for_silence() {
    let mut rig = Rig::new("Anna");
    let voice = steady(&mut rig, "Voice");
    let folder = stack(&mut rig, &[voice], StackKind::Folder);
    let (other, _) = rig.add_instrument("Organ");
    rig.play_from(0);
    rig.solo_tracks(&[other], true);
    assert_silence(&mut rig, voice, Some(Silence::Solo));
    assert_eq!(rig.silence(folder), Some(Silence::Solo));
    assert_eq!(rig.silence(other), None);
    mute(&mut rig, folder, true);
    assert_silence(&mut rig, voice, Some(Silence::Stack(folder)));
    // A solo does not open what is muted.
    rig.solo_nothing();
    rig.solo_tracks(&[voice], true);
    assert_silence(&mut rig, voice, Some(Silence::Stack(folder)));
    mute(&mut rig, folder, false);
    assert_silence(&mut rig, voice, None);
}

/// Whoever solos a stack does not want the sends of what is in it.
#[test]
fn a_solo_of_a_muted_summing_stack_also_shuts_the_ways_past_it() {
    let mut rig = Rig::new("Anna");
    let voice = steady(&mut rig, "Voice");
    let sum = stack(&mut rig, &[voice], StackKind::Summing);
    let (send, _) = rig.edit(|e| e.add_send_to_new_bus(voice, "Echo")).unwrap();
    rig.edit(|e| e.set_send_level(send, -6.0)).unwrap();
    mute(&mut rig, sum, true);
    rig.play_from(0);
    rig.solo_tracks(&[sum], true);
    assert_silence(&mut rig, voice, Some(Silence::Stack(sum)));
    // The voice alone takes its echo along.
    rig.solo_nothing();
    rig.solo_tracks(&[voice], true);
    assert_silence(&mut rig, voice, None);
}

#[test]
fn a_bounce_has_the_whole_mix_but_not_how_loud_it_is_played_here() {
    let mut rig = Rig::new("Anna");
    let voice = steady(&mut rig, "Voice");
    let group = rig.edit(|e| e.group_into_bus(&[voice], "Group")).unwrap();
    let gain = rig.insert_effect(group, Effect::Gain, None).unwrap();
    rig.turn_knobs(gain, &[(0, Some(-6.0))]).unwrap();
    let volume = Automated::Volume(TrackId::OUTPUT);
    let fade = [(0, 0.0), (BAR, 0.0), (BAR + 1, -20.0)];
    rig.edit(|e| e.add_points(volume, &fade)).unwrap();
    rig.set_master_volume(-40.0);
    rig.hold(Automated::Volume(voice), -50.0);
    let path = rig.folder().join("Mix.wav");
    let range = BounceRange::Ticks(0, 2 * BAR);
    rig.bounce(&path, range, Format::Float32).unwrap();
    rig.until("the bounce is done", |session| session.jobs().is_empty());
    let sound = samples(&path);
    let level = |frame: usize| sound[2 * frame] / LEVEL;
    assert!((level(48_000) - gain_of(-6.0)).abs() < 0.01);
    assert!((level(150_000) - gain_of(-26.0)).abs() < 0.01);
}

/// A fader, a knob of Moss and a plug-in parameter in a region: after half of the time a bent
/// line has made 72.5 % of its way, whatever plays it.
#[test]
fn a_bent_line_is_the_same_played_bounced_exported_and_opened_again() {
    for kind in 0..3 {
        let mut rig = Rig::new("Anna");
        let (track, of, [from, to]) = match kind {
            0 => {
                let track = steady(&mut rig, "Voice");
                (track, Automated::Volume(track), [-20.0, 0.0])
            }
            1 => {
                let track = steady(&mut rig, "Voice");
                let gain = rig.insert_effect(track, Effect::Gain, None).unwrap();
                // Not too steep, because the effect glides to each new height.
                (track, Automated::Knob(gain, 0), [0.5, 0.6])
            }
            _ => {
                let (track, _) = rig.add_instrument("Organ");
                let gain = rig.insert_plugin(track, support::effect(), None).unwrap();
                rig.edit(|e| {
                    let clip = e.add_midi_clip(track, 0, 2 * BAR, "")?;
                    let source = e.project().clip(clip).unwrap().source;
                    let note = NewNote {
                        start: 0,
                        length: 2 * BAR,
                        key: 60,
                        velocity: 100,
                        hold: Default::default(),
                    };
                    e.add_notes(source, &[note])
                })
                .unwrap();
                rig.until("the plug-in", |s| s.plugin_parameters(gain).is_some());
                (track, Automated::Parameter(gain, 7), [1.0, 0.0])
            }
        };
        let bounce = |rig: &mut Rig| {
            let path = rig.folder().join("Mix.wav");
            let _ = std::fs::remove_file(&path);
            rig.bounce(&path, BounceRange::Ticks(0, 2 * BAR), Format::Float32)
                .unwrap();
            rig.until("the bounce", |s| s.jobs().is_empty());
            samples(&path)
        };
        rig.edit(|e| e.add_points(of, &[(0, from), (2 * BAR - 1, to)]))
            .unwrap();
        let straight = bounce(&mut rig);
        let point = Point {
            bend: Bend::new(0.5).unwrap(),
            ..rig.project().points(of)[0]
        };
        rig.edit(|e| e.change_points(of, &[point], "Bend Automation"))
            .unwrap();
        let bent = bounce(&mut rig);

        // Both have the same music, so the quotient of the two is that of the gains.
        let gain = |way: f64| match kind {
            0 => {
                let [from, to] = [from, to].map(fader_position);
                gain_of(fader_decibels(from + (to - from) * way))
            }
            1 => {
                let knob = Effect::Gain.parameter(0).unwrap();
                gain_of(knob.from_unit(from + (to - from) * way))
            }
            _ => way as f32,
        };
        let expected = gain(0.725) / gain(0.5);
        let around = 2 * 95_950..2 * 96_050;
        let loudest = |sound: &[f32]| peak(&sound[around.clone()]);
        let found = loudest(&bent) / loudest(&straight);
        assert!(
            (found - expected).abs() < 0.01,
            "{of:?}: {found}, not {expected}"
        );

        let same = |sound: &[f32], what: &str| {
            let length = 2 * 192_000;
            let most = difference(&sound[..length], &bent[..length]);
            assert!(most < 1e-5, "{of:?} {what}: {most}");
        };
        rig.play_from(0);
        rig.tick();
        same(&rig.advance(2 * BAR_TIME), "played");
        rig.stop();
        let folder = rig.folder().join("Tracks");
        std::fs::create_dir(&folder).unwrap();
        let mut options = ExportOptions {
            format: Format::Float32.into(),
            ..ExportOptions::default()
        };
        options.render.include_volume_pan = true;
        let job = rig.export_tracks(&[track], &folder, options).unwrap();
        rig.until("the export", |s| s.bounce_jobs().next().is_none());
        let files = rig.take_finished_job(job).unwrap().unwrap().files;
        same(&samples(&files[0]), "exported");
        rig.open();
        rig.until("the sound is there again", |s| s.jobs().is_empty());
        same(&bounce(&mut rig), "opened again");
    }
}

// ---- Moss's own effects ---------------------------------------------------------------

#[test]
fn knobs_are_heard_at_once_and_can_move_by_themselves() {
    let mut rig = Rig::new("Anna");
    let voice = steady(&mut rig, "Voice");
    let gain = rig.insert_effect(voice, Effect::Gain, None).unwrap();
    assert_eq!(rig.effect(gain), Some(Effect::Gain));
    assert_eq!(rig.project().slot(gain).unwrap().owner, None);
    rig.play_from(0);
    assert_heard(&mut rig, 1.0);
    rig.turn_knobs(gain, &[(0, Some(-6.0))]).unwrap();
    assert_heard(&mut rig, gain_of(-6.0));
    assert!(rig.effect_meters(gain).unwrap().output[0] > 0.0);
    rig.turn_knobs(gain, &[(0, Some(-900.0))]).unwrap();
    assert_eq!(rig.knob(gain, 0), Some(-96.0), "to the end and not further");
    rig.turn_knobs(gain, &[(0, None)]).unwrap();
    assert_eq!(rig.knob(gain, 0), Some(0.0));

    let knob = Automated::Knob(gain, 0);
    let parameter = Effect::Gain.parameter(0).unwrap();
    let position = |db| parameter.to_unit(db);
    rig.hold(knob, position(-9.0));
    assert_heard(&mut rig, gain_of(-9.0));
    assert!((rig.knob(gain, 0).unwrap() + 9.0).abs() < 1e-6);
    rig.cancel_hold(knob);
    assert_heard(&mut rig, 1.0);

    let curve = [(0, position(-20.0)), (4 * BAR, position(-20.0))];
    rig.edit(|e| e.add_points(knob, &curve)).unwrap();
    assert_heard(&mut rig, gain_of(-20.0));
    assert!((rig.knob(gain, 0).unwrap() + 20.0).abs() < 1e-6);
    rig.edit(|e| e.delete_automation(&[knob])).unwrap();
    assert_heard(&mut rig, 1.0);
    assert_heard(&mut rig, 1.0);
    rig.undo(UndoScope::Edits).unwrap();
    assert_heard(&mut rig, gain_of(-20.0));

    // A second one in front of it: its curve goes along.
    let first = rig.insert_effect(voice, Effect::Gain, Some(0)).unwrap();
    rig.turn_knobs(first, &[(0, Some(-6.0))]).unwrap();
    // It takes a moment in real time until they have changed places.
    rig.until("both are heard", |session| {
        let level = session.effect_meters(gain).unwrap().output[0] / LEVEL;
        (level - gain_of(-26.0)).abs() < 0.001
    });
    assert_heard(&mut rig, gain_of(-26.0));
    rig.bypass_plugin(gain, true).unwrap();
    assert_heard(&mut rig, gain_of(-6.0));
}

#[test]
fn moving_an_effect_back_mid_fade_does_not_leave_it_bypassed() {
    let mut rig = Rig::new("Anna");
    let voice = steady(&mut rig, "Voice");
    let guitar = rig
        .edit(|e| e.add_track(TrackKind::Audio, "Guitar", None))
        .unwrap();
    let gain = rig.insert_effect(voice, Effect::Gain, None).unwrap();
    rig.turn_knobs(gain, &[(0, Some(-6.0))]).unwrap();
    rig.play_from(0);
    assert_heard(&mut rig, gain_of(-6.0));

    rig.move_plugin(gain, guitar, 0).unwrap();
    rig.tick();
    // Restore the original position before the next tick can detach it.
    rig.move_plugin(gain, voice, 0).unwrap();
    assert_heard(&mut rig, gain_of(-6.0));
}

/// The tracks that send to it are heard already.
#[test]
fn a_reverb_on_a_bus_for_sends_gives_only_its_own_sound() {
    let mut rig = Rig::new("Anna");
    let voice = steady(&mut rig, "Voice");
    let (_, room) = rig.edit(|e| e.add_send_to_new_bus(voice, "Room")).unwrap();
    let group = rig.edit(|e| e.group_into_bus(&[voice], "Group")).unwrap();
    let mix = |rig: &Rig, slot| [10, 11].map(|id| rig.knob(slot, id).unwrap());
    for effect in [Effect::Reverb, Effect::Delay] {
        let new = rig.insert_effect(room, effect, None).unwrap();
        assert_eq!(mix(&rig, new), [0.0, 100.0]);
        for track in [voice, group] {
            let new = rig.insert_effect(track, effect, None).unwrap();
            assert_eq!(mix(&rig, new), [100.0, 25.0]);
        }
    }
    let first = rig.project().slots(room)[0].id;
    let new = rig.replace_with_effect(first, Effect::Reverb).unwrap();
    assert_eq!(mix(&rig, new), [0.0, 100.0]);
    // One step each.
    let undone = rig.undo(UndoScope::Everything).unwrap();
    assert_eq!(undone, "Replace with Reverb");
    assert_eq!(rig.project().slots(room)[0].id, first);
}

fn presets(device: &Device) -> &'static [InstrumentPreset] {
    FactoryDevice::of(device).unwrap().presets()
}

#[test]
fn only_the_presets_of_an_effect_and_of_the_wave_synth_have_a_category() {
    for device in FactoryDevice::all() {
        let has_one = match device {
            FactoryDevice::Fx(effect) => effect != Effect::Gain,
            FactoryDevice::Midi(_) => false,
            FactoryDevice::Instrument(it) => it == Instrument::WaveSynth,
        };
        for preset in device.presets() {
            assert_eq!(!preset.category().is_empty(), has_one, "{}", preset.name);
        }
    }
}

/// Cmd-Z after a preset brings back every number, and a preset that is there already is no step.
#[test]
fn a_preset_of_any_device_is_one_step() {
    let mut rig = Rig::new("Anna");
    for slot in rig.every_device() {
        let device = rig.project().slot(slot).unwrap().device.clone();
        let count = presets(&device).len();
        let name = device.name();
        assert!(rig.load_preset(slot, count).is_err(), "{name}");
        if count < 2 {
            continue;
        }
        let knobs = |rig: &Rig| rig.project().slot(slot).unwrap().knobs.clone();
        rig.load_preset(slot, count - 1).unwrap();
        let before = knobs(&rig);
        rig.load_preset(slot, 0).unwrap();
        for (id, value) in presets(&device)[0].knobs() {
            // A drawn step of the Arpeggiator is no knob.
            let stands = rig.knob(slot, id).unwrap_or(value);
            assert_eq!(stands, value, "{name}, {id}");
        }
        rig.load_preset(slot, 0).unwrap();
        assert_ne!(knobs(&rig), before, "{name}");
        let undone = rig.undo(UndoScope::Edits).unwrap();
        assert_eq!(undone, "Load Preset", "{name}");
        assert_eq!(knobs(&rig), before, "{name}");
    }
}

fn preset_of(rig: &Rig, slot: SlotId) -> Option<(usize, bool)> {
    let slot = rig.project().slot(slot).unwrap();
    preset_there(presets(&slot.device), &DeviceSound::of(rig.project(), slot))
}

/// The same for a song in which nobody has written down which preset it was.
fn preset_by_knobs(rig: &Rig, slot: SlotId) -> Option<(usize, bool)> {
    let slot = rig.project().slot(slot).unwrap();
    let mut now = DeviceSound::of(rig.project(), slot);
    now.name.clear();
    preset_there(presets(&slot.device), &now)
}

#[test]
fn the_stored_knobs_say_which_preset_is_there() {
    let mut rig = Rig::new("Anna");
    let mut new = vec![];
    for slot in rig.every_device() {
        let device = rig.project().slot(slot).unwrap().device.clone();
        let (name, all) = (device.name(), presets(&device));
        if let Some((index, is_edited)) = preset_of(&rig, slot) {
            assert!(!is_edited, "a new {name}");
            new.push((name.to_string(), all[index].name.as_str()));
        }
        for (index, preset) in all.iter().enumerate() {
            rig.load_preset(slot, index).unwrap();
            let there = preset_of(&rig, slot);
            assert_eq!(there, Some((index, false)), "{name}: {}", preset.name);
            // A Wave Synth has always written down its name.
            if rig.instrument(slot) == Some(Instrument::WaveSynth) {
                continue;
            }
            assert_eq!(
                preset_by_knobs(&rig, slot),
                there,
                "{name}: {}",
                preset.name
            );
            // An older Moss loads the knobs and leaves the name of the preset before.
            let other = &all[(index + 1) % all.len()].name;
            rig.edit(|e| e.set_preset_name(slot, other)).unwrap();
            assert_eq!(preset_of(&rig, slot), there, "{name}: {}", preset.name);
        }
    }
    // Some new devices are a preset.
    let is = |device: &str, preset| (device.to_string(), preset);
    let wanted = [
        is("Synth", "Soft Saw Keys"),
        is("Drums", "Studio"),
        is("Sampler", "Plain Notes"),
        is("Arpeggiator", "Ascending"),
        is("Chord", "Major"),
    ];
    assert_eq!(new, wanted);
}

#[test]
fn a_preset_that_nobody_wrote_down_has_no_name_if_a_new_device_is_as_close() {
    let mut rig = Rig::new("Anna");
    let track = rig.edit(|e| e.add_track(TrackKind::Audio, "Voice", None));
    let track = track.unwrap();
    let slot = rig.insert_effect(track, Effect::Compressor, None).unwrap();
    rig.turn_knobs(slot, &[(0, Some(-21.5))]).unwrap();
    assert_eq!(preset_of(&rig, slot), None);
    rig.load_preset(slot, 0).unwrap();
    rig.turn_knobs(slot, &[(0, Some(-21.5))]).unwrap();
    assert_eq!(preset_of(&rig, slot), Some((0, true)));
    assert_eq!(preset_by_knobs(&rig, slot), Some((0, true)));
    // Many disks take “rock” and “Rock” for the same file, so somebody can have changed the letters.
    let name = presets(&rig.project().slot(slot).unwrap().device)[0]
        .name
        .to_uppercase();
    rig.edit(|e| e.set_preset_name(slot, &name)).unwrap();
    assert_eq!(preset_of(&rig, slot), Some((0, true)));

    // Headroom only sets Gain to -6 dB. So -7 dB is one knob away from it, and from a new Gain.
    let slot = rig.insert_effect(track, Effect::Gain, None).unwrap();
    rig.load_preset(slot, 0).unwrap();
    assert_eq!(preset_by_knobs(&rig, slot), Some((0, false)));
    rig.turn_knobs(slot, &[(0, Some(-7.))]).unwrap();
    assert_eq!(preset_by_knobs(&rig, slot), None);
    assert_eq!(preset_of(&rig, slot), Some((0, true)));
}

/// Many presets of the MIDI effects differ in one or two knobs. So one that is turned can be as
/// close to another preset, and nobody has loaded that one.
#[test]
fn one_turned_knob_never_gives_a_preset_the_name_of_another_one() {
    let mut rig = Rig::new("Anna");
    let mut wrong = vec![];
    for slot in rig.every_device() {
        let slot = rig.project().slot(slot).unwrap();
        let mut now = DeviceSound::of(rig.project(), slot);
        let all = presets(&slot.device);
        for (index, preset) in all.iter().enumerate() {
            now.knobs = preset.knobs().into_iter().collect();
            for (id, value) in now.knobs.clone() {
                now.knobs.insert(id, value + 1.);
                let there = preset_there(all, &now);
                if let Some((other, true)) = there.filter(|there| there.0 != index) {
                    let (device, other) = (slot.device.name(), &all[other].name);
                    wrong.push(format!("{device}: {}, {id}: {other}", preset.name));
                }
                now.knobs.insert(id, value);
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// On a bus that only gets sends, a preset puts Dry and Wet elsewhere.
#[test]
fn a_preset_on_a_bus_keeps_its_name_also_when_a_track_plays_into_it_later() {
    for effect in [Effect::Delay, Effect::Reverb] {
        let mut rig = Rig::new("Anna");
        let voice = rig.edit(|e| e.add_track(TrackKind::Audio, "Voice", None));
        let voice = voice.unwrap();
        let (_, room) = rig.edit(|e| e.add_send_to_new_bus(voice, "Room")).unwrap();
        let slot = rig.insert_effect(room, effect, None).unwrap();
        assert_eq!(preset_of(&rig, slot), None, "a new {}", effect.name());
        for index in 0..effect.presets().len() {
            rig.load_preset(slot, index).unwrap();
            assert_eq!(preset_of(&rig, slot), Some((index, false)));
        }
        rig.load_preset(slot, 1).unwrap();
        rig.edit(|e| e.set_output(&[voice], room)).unwrap();
        assert_eq!(preset_of(&rig, slot), Some((1, false)));
        // Now it puts them elsewhere, and one of them alone where they were is an edit.
        rig.load_preset(slot, 1).unwrap();
        assert_ne!(rig.knob(slot, 11), Some(100.));
        assert_eq!(preset_of(&rig, slot), Some((1, false)));
        rig.turn_knobs(slot, &[(11, Some(100.))]).unwrap();
        assert_eq!(preset_of(&rig, slot), Some((1, true)));
    }
}

/// The room of a bus gets only sends, and the tracks that send to it are heard already.
#[test]
fn a_preset_of_an_effect_sets_every_knob_in_one_step() {
    for (effect, name, turned, curved) in [
        (Effect::Delay, "Vocal Throw", [(22, 1.), (5, 30.)], 21),
        (Effect::Reverb, "Vocal Hall", [(20, 1.), (2, 9.)], 1),
    ] {
        let mut rig = Rig::new("Anna");
        let voice = rig.edit(|e| e.add_track(TrackKind::Audio, "Voice", None));
        let voice = voice.unwrap();
        let (_, room) = rig.edit(|e| e.add_send_to_new_bus(voice, "Room")).unwrap();
        let preset = effect.presets().iter().position(|it| it.name == name);
        let preset = preset.unwrap();
        let wanted = effect.preset(preset).unwrap();

        let slot = rig.insert_effect(voice, effect, None).unwrap();
        rig.turn_knobs(slot, &turned.map(|(id, value)| (id, Some(value))))
            .unwrap();
        let curve = Automated::Knob(slot, curved);
        rig.edit(|e| e.add_points(curve, &[(0, 0.75)])).unwrap();
        let knobs = |rig: &Rig, slot| rig.project().slot(slot).unwrap().knobs.clone();
        let before = knobs(&rig, slot);
        rig.load_preset(slot, preset).unwrap();
        for (id, value) in &wanted {
            let usual = effect.parameter(*id).unwrap().default;
            let is = knobs(&rig, slot).get(id).copied().unwrap_or(usual);
            assert_eq!(is, *value, "{name}: {id}");
        }
        // A curve goes on moving its knob.
        assert_eq!(rig.project().points(curve).len(), 1);
        // The same once more is no step of its own.
        rig.load_preset(slot, preset).unwrap();
        assert_eq!(rig.undo(UndoScope::Edits).unwrap(), "Load Preset");
        assert_eq!(knobs(&rig, slot), before);

        let slot = rig.insert_effect(room, effect, None).unwrap();
        rig.load_preset(slot, preset).unwrap();
        for (id, value) in &wanted {
            let is = rig.knob(slot, *id).unwrap();
            match id {
                10 => assert_eq!(is, 0.),
                11 => assert_eq!(is, 100.),
                _ => assert_eq!(is, *value, "{name}: {id}"),
            }
        }
    }
}

#[test]
fn a_delay_preset_keeps_the_direct_sound_of_an_extra_instrument_output() {
    let mut rig = Rig::new("Anna");
    rig.plugins
        .outputs
        .replace(vec!["Main".into(), "Room".into()]);
    let (kit, instrument) = rig.add_instrument("Kit");
    rig.until("output names", |s| {
        s.project()
            .slot(instrument)
            .is_some_and(|s| s.output_names.len() == 2)
    });
    let room = rig.edit(|e| e.add_output_bus(kit)).unwrap();
    let (_, echo) = rig.edit(|e| e.add_send_to_new_bus(kit, "Echo")).unwrap();
    let preset = Effect::Delay
        .presets()
        .iter()
        .position(|preset| preset.name == "Vocal Slap")
        .unwrap();
    for (bus, expected) in [(echo, [0., 100.]), (room, [100., 22.])] {
        let delay = rig.insert_effect(bus, Effect::Delay, None).unwrap();
        rig.load_preset(delay, preset).unwrap();
        assert_eq!([10, 11].map(|id| rig.knob(delay, id).unwrap()), expected);
    }
}

/// What the window of a Delay draws: the echoes of its knobs at this tempo, how loud the input is
/// just now, how far Ducking has turned the echoes down, and whether Freeze holds something.
#[test]
fn a_window_sees_what_a_delay_hears_and_does() {
    let mut rig = Rig::new("Anna");
    let note = NewNote {
        start: 0,
        length: 4 * BAR,
        key: 57,
        velocity: 100,
        hold: Default::default(),
    };
    let track = rig.edit(|e| {
        let track = e.add_track(TrackKind::Instrument, "Organ", None)?;
        let clip = e.add_midi_clip(track, 0, 4 * BAR, "Note")?;
        let source = e.project().clip(clip).unwrap().source;
        e.add_notes(source, &[note])?;
        Ok(track)
    });
    let track = track.unwrap();
    rig.insert_instrument(track, Instrument::Synth).unwrap();
    let slot = rig.insert_effect(track, Effect::Delay, None).unwrap();
    let (feedback, ducking, freeze) = (3, 23, 22);
    rig.turn_knobs(slot, &[(feedback, Some(50.)), (ducking, Some(9.))])
        .unwrap();
    // Freeze goes on in the middle of the note.
    let of = Automated::Knob(slot, freeze);
    let points = [(0, 0.), (BAR - 1, 0.), (BAR, 1.)];
    rig.edit(|e| e.add_points(of, &points)).unwrap();
    rig.tick();

    let echoes = |rig: &Rig| {
        let bpm = rig.project().tempo().bpm_at(rig.playhead()).get();
        moss_effects::delay_echoes(&|id| rig.knob(slot, id).unwrap(), bpm)
    };
    let drawn = echoes(&rig);
    assert_eq!((drawn[0].ms, drawn[1].ms, drawn[2].ms), (250., 250., 500.));
    assert!((drawn[2].gain_db - drawn[0].gain_db + 6.02).abs() < 0.01);
    rig.edit(|e| e.set_bpm(Bpm::new(100.).unwrap())).unwrap();
    assert_eq!(echoes(&rig)[0].ms, 300.);

    rig.play_from(0);
    rig.play_for(Duration::from_secs(2));
    let now = rig.effect_meters(slot).unwrap();
    assert!(now.input.iter().all(|x| *x > 0.01), "{now:?}");
    assert!((now.reduction - 9.).abs() < 0.1, "{now:?}");
    assert!(!now.held);
    rig.play_for(Duration::from_secs(1));
    assert!(rig.effect_meters(slot).unwrap().held);
    // Stop ends it, and the switch stands on without holding anything.
    rig.stop();
    rig.play_for(Duration::from_millis(500));
    assert!(!rig.effect_meters(slot).unwrap().held);
}

#[test]
fn a_bad_knob_leaves_automation_untouched() {
    let mut rig = Rig::new("Anna");
    let voice = steady(&mut rig, "Voice");
    let eq = rig.insert_effect(voice, Effect::Eq, None).unwrap();
    let of = Automated::Knob(eq, 302);
    rig.edit(|e| e.add_points(of, &[(0, 0.75)])).unwrap();
    for finished in [true, false] {
        assert!(
            rig.turn_by_hand(eq, &[(302, -9.), (u16::MAX, 0.)], finished)
                .is_err()
        );
        assert!(!rig.is_held(of));
    }
}

#[test]
fn a_new_type_of_a_band_brings_its_q() {
    let mut rig = Rig::new("Anna");
    let voice = rig.edit(|e| e.add_track(TrackKind::Audio, "Voice", None));
    let voice = voice.unwrap();
    let eq = rig.insert_effect(voice, Effect::Eq, None).unwrap();
    let band = EqBand::of(3);
    let usual = EqType::LowCut.usual_q();
    let [bell, cut] = [EqType::Bell, EqType::LowCut].map(|kind| f64::from(kind as u8));
    rig.turn_knobs(eq, &[(band.q, Some(8.))]).unwrap();
    // A narrow bell would ring as a cut.
    rig.turn_knobs(eq, &[(band.kind, Some(cut))]).unwrap();
    assert_eq!(rig.knob(eq, band.q), Some(usual));
    rig.undo(UndoScope::Everything).unwrap();
    assert_eq!(rig.knob(eq, band.kind), Some(bell));
    assert_eq!(rig.knob(eq, band.q), Some(8.));
    // The same type again changes nothing, and who gives a Q gets it.
    rig.turn_knobs(eq, &[(band.kind, Some(bell))]).unwrap();
    assert_eq!(rig.knob(eq, band.q), Some(8.));
    rig.turn_knobs(eq, &[(band.kind, Some(cut)), (band.q, Some(2.))])
        .unwrap();
    assert_eq!(rig.knob(eq, band.q), Some(2.));
    rig.undo(UndoScope::Everything).unwrap();

    // By hand, through some types and back to the first one. A knob in a hand is a little off.
    let is_q = |rig: &Rig, wanted: f64| (rig.knob(eq, band.q).unwrap() - wanted).abs() < 1e-5;
    let notch = f64::from(EqType::Notch as u8);
    rig.turn_by_hand(eq, &[(band.kind, cut)], false).unwrap();
    assert!(is_q(&rig, usual));
    rig.turn_by_hand(eq, &[(band.kind, notch)], false).unwrap();
    assert!(is_q(&rig, EqType::Notch.usual_q()));
    rig.turn_by_hand(eq, &[(band.kind, bell)], true).unwrap();
    assert_eq!(rig.knob(eq, band.kind), Some(bell));
    assert!(is_q(&rig, 8.));
}

#[test]
fn a_type_curve_in_read_leaves_q_alone() {
    let mut rig = Rig::new("Anna");
    let track = rig
        .edit(|e| e.add_track(TrackKind::Audio, "Voice", None))
        .unwrap();
    let eq = rig.insert_effect(track, Effect::Eq, None).unwrap();
    let band = EqBand::of(3);
    let [notch, cut] = [EqType::Notch, EqType::HighCut].map(|kind| f64::from(kind as u8));
    rig.turn_knobs(eq, &[(band.kind, Some(notch)), (band.q, Some(10.))])
        .unwrap();
    let of = Automated::Knob(eq, band.kind);
    let unit = Effect::Eq.parameter(band.kind).unwrap().to_unit(notch);
    rig.edit(|e| e.add_points(of, &[(0, unit)])).unwrap();
    rig.set_automation_mode(&[track], AutomationMode::Read);
    let steps = rig.history().len();
    for finished in [false, true, true] {
        rig.turn_by_hand(eq, &[(band.kind, cut)], finished).unwrap();
        assert_eq!(rig.knob(eq, band.q), Some(10.));
        assert!(!rig.is_held(Automated::Knob(eq, band.q)));
        assert_eq!(rig.history().len(), steps);
    }
    assert_eq!(rig.knob(eq, band.kind), Some(notch));
}

#[test]
fn a_new_band_takes_one_that_nobody_hears() {
    let mut rig = Rig::new("Anna");
    let voice = rig.edit(|e| e.add_track(TrackKind::Audio, "Voice", None));
    let voice = voice.unwrap();
    let eq = rig.insert_effect(voice, Effect::Eq, None).unwrap();
    let take = |rig: &mut Rig, kind: EqType, channels: EqChannels| {
        rig.edit(|e| take_band(e, eq, kind, channels, |band| vec![(band.gain, 3.)]))
            .ok()
    };
    // Each has the place that it had up to 0.2.13, also for somebody who has that version.
    assert_eq!(take(&mut rig, EqType::HighCut, EqChannels::Stereo), Some(8));
    assert_eq!(
        take(&mut rig, EqType::LowShelf, EqChannels::Stereo),
        Some(2)
    );
    // A curve would move it as soon as it plays.
    let of = Automated::Knob(eq, EqBand::of(3).frequency);
    rig.edit(|e| e.add_points(of, &[(0, 0.5)])).unwrap();
    assert_eq!(take(&mut rig, EqType::Bell, EqChannels::Stereo), Some(4));
    // That version would cut both channels with the first band.
    assert_eq!(take(&mut rig, EqType::LowCut, EqChannels::Side), Some(5));
    assert_eq!(take(&mut rig, EqType::HighShelf, EqChannels::Left), Some(7));
    assert_eq!(take(&mut rig, EqType::Notch, EqChannels::Stereo), Some(6));
    // The last one is only a cut of both.
    assert_eq!(take(&mut rig, EqType::LowCut, EqChannels::Mid), None);
    let error = rig
        .edit(|e| take_band(e, eq, EqType::LowCut, EqChannels::Mid, |_| vec![]))
        .unwrap_err();
    assert!(error.to_string().contains("bands 3 to 6"), "{error}");
    assert_eq!(take(&mut rig, EqType::LowCut, EqChannels::Stereo), Some(1));
    let before = rig.project().slot(eq).unwrap().knobs.clone();
    assert_eq!(take(&mut rig, EqType::Bell, EqChannels::Stereo), None);
    assert_eq!(rig.project().slot(eq).unwrap().knobs, before);
    // One that is off is free again, and keeps nothing of what it was.
    let shelf = EqBand::of(7);
    rig.turn_knobs(eq, &[(shelf.on, Some(0.)), (shelf.range, Some(6.))])
        .unwrap();
    assert_eq!(take(&mut rig, EqType::Bell, EqChannels::Stereo), Some(7));
    let numbers = [shelf.on, shelf.kind, shelf.channels, shelf.range, shelf.q];
    let numbers = numbers.map(|id| rig.knob(eq, id).unwrap());
    assert_eq!(numbers, [1., 0., 0., 0., 1.]);
}

/// Up to 0.2.13, a band plays its first role whatever its type is. A bell on a shelf does little
/// there, but one on a cut takes most of the song away.
#[test]
fn many_bells_take_the_two_cuts_last() {
    let mut rig = Rig::new("Anna");
    let voice = rig.edit(|e| e.add_track(TrackKind::Audio, "Voice", None));
    let voice = voice.unwrap();
    let eq = rig.insert_effect(voice, Effect::Eq, None).unwrap();
    let bands = [(); 8].map(|()| {
        rig.edit(|e| {
            take_band(e, eq, EqType::Bell, EqChannels::Stereo, |band| {
                vec![(band.gain, 3.)]
            })
        })
        .unwrap()
    });
    assert_eq!(bands, [3, 4, 5, 6, 2, 7, 1, 8]);
}

/// Somebody switches a band off to compare, and wants its numbers back.
#[test]
fn a_new_band_takes_one_that_somebody_has_set_last() {
    let mut rig = Rig::new("Anna");
    let voice = rig.edit(|e| e.add_track(TrackKind::Audio, "Voice", None));
    let voice = voice.unwrap();
    let eq = rig.insert_effect(voice, Effect::Eq, None).unwrap();
    let (off, flat) = (EqBand::of(3), EqBand::of(4));
    let numbers = [
        (off.on, 0.),
        (off.gain, -6.),
        (off.q, 3.),
        (flat.frequency, 500.),
    ];
    rig.turn_knobs(eq, &numbers.map(|(id, value)| (id, Some(value))))
        .unwrap();
    // One that is off, but as at first, is as good as any other.
    rig.turn_knobs(eq, &[(EqBand::of(5).on, Some(0.))]).unwrap();
    let bands = [(); 8].map(|()| {
        rig.edit(|e| {
            take_band(e, eq, EqType::Bell, EqChannels::Stereo, |band| {
                vec![(band.gain, 3.)]
            })
        })
        .unwrap()
    });
    assert_eq!(bands, [5, 6, 2, 7, 1, 8, 4, 3]);
}

#[test]
fn a_preset_of_an_eq_is_one_step_and_leaves_its_side_chain_and_its_curves() {
    let mut rig = Rig::new("Anna");
    let track =
        |e: &mut moss_project_model::Editor, name| e.add_track(TrackKind::Audio, name, None);
    let bass = rig.edit(|e| track(e, "Bass")).unwrap();
    let kick = rig.edit(|e| track(e, "Kick")).unwrap();
    let eq = rig.insert_effect(bass, Effect::Eq, None).unwrap();
    rig.edit(|e| e.set_side_chain(&[eq], Some(kick))).unwrap();
    let volume = Automated::Knob(eq, 0);
    rig.edit(|e| e.add_points(volume, &[(0, 0.75)])).unwrap();
    rig.turn_knobs(eq, &[(EqBand::of(5).gain, Some(9.))])
        .unwrap();
    let before = rig.project().slot(eq).unwrap().clone();

    let presets = Effect::Eq.presets();
    let index = presets.iter().position(|p| p.name == "Room for the Kick");
    rig.load_preset(eq, index.unwrap()).unwrap();
    let after = rig.project().slot(eq).unwrap().clone();
    let all = Effect::Eq.preset(index.unwrap()).unwrap();
    let stands = |id| Session::knob_in(rig.project(), eq, id, None).unwrap();
    for (id, value) in all {
        assert_eq!(stands(id), value, "{id}");
    }
    assert_eq!(stands(EqBand::of(5).gain), 0.);
    assert_eq!(stands(EqBand::of(3).range), -8.);
    assert_eq!(after.side_chain, Some(kick));
    assert_eq!(rig.project().points(volume).len(), 1);

    assert_eq!(rig.undo(UndoScope::Everything).unwrap(), "Load Preset");
    assert_eq!(rig.project().slot(eq), Some(&before));
    assert!(rig.load_preset(eq, presets.len()).is_err());
}

/// What the window of an EQ draws: the curve that the sound goes through just now, and the sound
/// before and after it.
#[test]
fn a_window_sees_what_an_eq_hears_and_does() {
    let mut rig = Rig::new("Anna");
    let tone = |i: usize| 0.5 * (std::f32::consts::TAU * (i / 2) as f32 / 48.).sin();
    let samples: Vec<f32> = (0..2 * 4 * 96_000).map(tone).collect();
    let voice = track_with(&mut rig, "Voice", &samples);
    let eq = rig.insert_effect(voice, Effect::Eq, None).unwrap();
    let band = EqBand::of(4);
    let numbers = [(band.frequency, 1000.), (band.gain, 3.), (band.range, -9.)];
    rig.turn_knobs(eq, &numbers.map(|(id, value)| (id, Some(value))))
        .unwrap();
    rig.tick();
    assert_eq!(rig.loudest_in_band(eq, 4), None, "nothing plays yet");

    rig.play();
    let (mut before, mut after) = ([0.; 2048], [0.; 2048]);
    let mut frames = (0, 0);
    for _ in 0..20 {
        rig.play_for(Duration::from_millis(50));
        frames = (
            rig.effect_input(eq, &mut before),
            rig.effect_output(eq, &mut after),
        );
    }
    assert_eq!(frames, (2048, 2048));
    assert!((peak(&before) - 0.5).abs() < 0.01, "{}", peak(&before));
    let bands = rig.eq_bands(eq).unwrap();
    let moved = bands.map(|(_, moved)| f64::from(moved));
    assert!((-9.0..-6.).contains(&moved[3]), "{moved:?}");
    assert!((0..8).all(|i| i == 3 || moved[i] == 0.), "{moved:?}");
    let curve = EqCurve::new(|id| rig.knob(eq, id).unwrap(), 48_000.).moved(moved);
    let drawn = curve.sum(EqChannels::Stereo, 1000.);
    let heard = 20. * f64::from(peak(&after) / peak(&before)).log10();
    assert!((drawn - heard).abs() < 0.1, "{drawn} dB, not {heard}");
    let loudest = rig.loudest_in_band(eq, 4).unwrap();
    assert!((loudest + 6.).abs() < 1., "{loudest} dBFS");

    // Only the low band is heard, and not for longer than the window asks.
    rig.listen_to_band(eq, Some(2));
    let alone = peak(&rig.play_for(Duration::from_millis(500))[24_000..]);
    let all = peak(&rig.play_for(Duration::from_secs(1))[72_000..]);
    assert!(alone < 0.1 * all, "{alone} of {all}");
}

#[test]
fn a_gesture_with_two_knobs_is_one_step_of_the_history() {
    let mut rig = Rig::new("Anna");
    let voice = steady(&mut rig, "Voice");
    let eq = rig.insert_effect(voice, Effect::Eq, None).unwrap();
    let [frequency, gain] = [301, 302];
    for (hertz, db) in [(300.0, 1.0), (400.0, 4.0)] {
        rig.turn_by_hand(eq, &[(frequency, hertz), (gain, db)], false)
            .unwrap();
        assert!((rig.knob(eq, gain).unwrap() - db).abs() < 1e-6);
        assert!(rig.project().slot(eq).unwrap().knobs.is_empty());
    }
    rig.turn_by_hand(eq, &[(frequency, 500.0), (gain, 6.0)], true)
        .unwrap();
    let knobs = &rig.project().slot(eq).unwrap().knobs;
    assert_eq!((knobs[&frequency], knobs[&gain]), (500.0, 6.0));
    assert_eq!(rig.undo(UndoScope::Everything).unwrap(), "Change EQ");
    assert!(rig.project().slot(eq).unwrap().knobs.is_empty());

    // The one with a curve goes back to it in Read, and the other one stays.
    let of = Automated::Knob(eq, gain);
    rig.edit(|e| e.add_points(of, &[(0, 0.75)])).unwrap();
    let on_curve = rig.knob(eq, gain).unwrap();
    rig.turn_by_hand(eq, &[(frequency, 700.0), (gain, -9.0)], false)
        .unwrap();
    assert!((rig.knob(eq, gain).unwrap() + 9.0).abs() < 1e-6);
    rig.turn_by_hand(eq, &[(frequency, 700.0), (gain, -9.0)], true)
        .unwrap();
    assert_eq!(rig.knob(eq, gain), Some(on_curve));
    assert_eq!(rig.knob(eq, frequency), Some(700.0));
    assert_eq!(rig.project().points(of).len(), 1);
}

#[test]
fn dropping_a_touch_leaves_no_points_or_history_step() {
    let mut rig = Rig::new("Anna");
    let track = TrackId::OUTPUT;
    let slot = rig.insert_effect(track, Effect::Gain, None).unwrap();
    let knob = Automated::Knob(slot, 0);
    let before = rig.knob(slot, 0);
    let steps = rig.history().len();
    rig.set_automation_mode(&[track], AutomationMode::Touch);
    rig.play();
    rig.play_for(5 * TICK);
    rig.turn_by_hand(slot, &[(0, -6.)], false).unwrap();
    rig.play_for(10 * TICK);
    assert!(rig.is_writing(knob));
    assert_ne!(rig.knob(slot, 0), before);

    rig.drop_hold(slot, &[0]);
    assert!(!rig.is_held(knob) && !rig.is_writing(knob));
    assert_eq!(rig.knob(slot, 0), before);
    assert!(rig.project().points(knob).is_empty());
    assert_eq!(rig.history().len(), steps);
}

#[test]
fn dropping_a_second_pull_restores_the_latched_ride() {
    let mut rig = Rig::new("Anna");
    let track = TrackId::OUTPUT;
    let slot = rig.insert_effect(track, Effect::Gain, None).unwrap();
    let knob = Automated::Knob(slot, 0);
    let parameter = Effect::Gain.parameter(0).unwrap();
    let first = parameter.to_unit(-6.);
    let second = parameter.to_unit(-24.);
    rig.set_automation_mode(&[track], AutomationMode::Latch);
    rig.play();
    rig.play_for(5 * TICK);
    let start = rig.playhead() as Ticks;
    rig.turn_by_hand(slot, &[(0, -6.)], false).unwrap();
    rig.turn_by_hand(slot, &[(0, -6.)], true).unwrap();
    rig.play_for(10 * TICK);
    rig.turn_by_hand(slot, &[(0, -24.)], false).unwrap();
    rig.play_for(10 * TICK);
    assert_eq!(rig.value_of(knob), Some(second));

    let steps = rig.history().len();
    rig.drop_hold(slot, &[0]);
    rig.drop_hold(slot, &[0]);
    assert!(!rig.is_held(knob) && rig.is_writing(knob));
    assert_eq!(rig.history().len(), steps);
    assert_eq!(rig.value_of(knob), Some(first));
    rig.play_for(10 * TICK);
    let end = rig.playhead() as Ticks;
    rig.stop();
    rig.tick();
    assert_eq!(at(&rig, knob, start), first);
    assert_eq!(at(&rig, knob, end - 1), first);
    assert!(!values(&rig, knob).contains(&second));
}

#[test]
fn dropping_a_pull_keeps_the_pass_that_the_cycle_closed() {
    let mut rig = Rig::new("Anna");
    let track = TrackId::OUTPUT;
    let slot = rig.insert_effect(track, Effect::Gain, None).unwrap();
    let knob = Automated::Knob(slot, 0);
    let value = Effect::Gain.parameter(0).unwrap().to_unit(-6.);
    rig.set_automation_mode(&[track], AutomationMode::Touch);
    rig.set_cycle(Some((BAR, 2 * BAR)), true);
    rig.play();
    rig.play_for(BAR_TIME / 2);
    rig.turn_by_hand(slot, &[(0, -6.)], false).unwrap();
    rig.play_for(3 * BAR_TIME / 4);
    assert_eq!(at(&rig, knob, 2 * BAR - 1), value);
    let before = rig.project().points(knob);
    let steps = rig.history().len();

    rig.turn_by_hand(slot, &[(0, -24.)], false).unwrap();
    rig.play_for(5 * TICK);
    rig.drop_hold(slot, &[0]);
    assert!(!rig.is_held(knob) && !rig.is_writing(knob));
    assert_eq!(rig.project().points(knob), before);
    assert_eq!(rig.history().len(), steps);
}

#[test]
fn dropping_a_pull_after_wrap_resumes_write_from_the_cycle_start() {
    let mut rig = Rig::new("Anna");
    let track = TrackId::OUTPUT;
    let slot = rig.insert_effect(track, Effect::Gain, None).unwrap();
    let knob = Automated::Knob(slot, 0);
    let parameter = Effect::Gain.parameter(0).unwrap();
    let first = parameter.to_unit(-6.);
    let second = parameter.to_unit(-24.);
    rig.edit(|e| e.add_points(knob, &[(0, first)])).unwrap();
    rig.set_automation_mode(&[track], AutomationMode::Write);
    rig.set_cycle(Some((BAR, 2 * BAR)), true);
    rig.play_from(BAR + BEAT);
    rig.play_for(BAR_TIME / 4);
    assert!(!rig.is_held(knob) && rig.is_writing(knob));
    rig.turn_by_hand(slot, &[(0, -24.)], false).unwrap();
    rig.play_for(3 * BAR_TIME / 4);
    assert_eq!(at(&rig, knob, 2 * BAR - 1), second);

    rig.drop_hold(slot, &[0]);
    let points = rig.being_written(knob).unwrap();
    assert_eq!(points[0], (BAR, first));
    assert!(points.iter().all(|&(_, value)| value == first));
    assert_eq!(at(&rig, knob, 2 * BAR - 1), second);
}

#[test]
fn dropping_a_stopped_knob_keeps_its_setting_without_an_edit() {
    let mut rig = Rig::new("Anna");
    let slot = rig
        .insert_effect(TrackId::OUTPUT, Effect::Gain, None)
        .unwrap();
    let before = rig.knob(slot, 0);
    let steps = rig.history().len();
    rig.turn_by_hand(slot, &[(0, -6.)], false).unwrap();
    assert_ne!(rig.knob(slot, 0), before);

    rig.drop_hold(slot, &[0]);
    assert_eq!(rig.knob(slot, 0), before);
    assert_eq!(rig.history().len(), steps);
}

#[test]
fn an_effect_of_a_newer_moss_is_left_alone() {
    let mut rig = Rig::new("Anna");
    let voice = steady(&mut rig, "Voice");
    let device = moss_project_model::Device::BuiltIn(moss_project_model::BuiltIn {
        effect: 999,
        name: "Time Machine".into(),
    });
    let slot = rig.edit(|e| e.add_slot(voice, device, None, None)).unwrap();
    rig.tick();
    let moss_project_session::SlotStatus::Crashed(why) = rig.slot_state(slot).status else {
        panic!("{:?}", rig.slot_state(slot));
    };
    assert!(why.contains("Update Moss"), "{why}");
    assert!(rig.turn_knobs(slot, &[(0, Some(1.0))]).is_err());
    rig.play_from(0);
    assert_heard(&mut rig, 1.0);
}

// ---- two people -----------------------------------------------------------------------

/// Anna shares her project, and Ben has joined it.
fn together() -> (Rig, Rig, TrackId) {
    let mut a = Rig::new("Anna");
    let mut b = Rig::without_project("Ben");
    let voice = steady(&mut a, "Voice");
    a.share().unwrap();
    a.until("Anna can copy the invitation", |a| {
        a.sharing().status == SharingStatus::Connected && a.sharing().unsent == 0
    });
    b.join(&a.sharing().invite.clone().unwrap());
    agree(&mut a, &mut b);
    (a, b, voice)
}

/// Waits until both have the same project and all files.
fn agree(a: &mut Rig, b: &mut Rig) {
    let is_done = |rig: &Rig| {
        rig.sharing().status == SharingStatus::Connected
            && rig.sharing().unsent == 0
            && rig.jobs().is_empty()
            && rig.files_on_their_way() == 0
    };
    let same = |[a, b]: &mut [&mut Rig; 2]| {
        is_done(a) && is_done(b) && a.editor().document() == b.editor().document()
    };
    until([a, b], "both have the same project", same);
    for _ in 0..5 {
        a.tick();
        b.tick();
    }
    // A new plug-in can have told meanwhile how it has started.
    until([a, b], "both have the same project", same);
    assert_eq!(a.project(), b.project());
}

/// Anna undoes her preset while both write, and Ben goes back to before the next one. That takes it
/// from what Anna writes, and what Ben writes has nothing of it.
#[test]
fn a_preset_that_leaves_a_shared_song_ends_where_it_is_written_and_nowhere_else() {
    let (mut a, mut b, voice) = together();
    let slot = a.insert_effect(voice, Effect::Compressor, None).unwrap();
    let (preset, of, put) = moved_by_a_preset(&mut a, slot);
    a.edit(|e| e.add_points(of, &[(0, 0.5)])).unwrap();
    agree(&mut a, &mut b);
    let now = |rig: &Rig| rig.value_of(of).unwrap();
    let play = |a: &mut Rig, b: &mut Rig| {
        for _ in 0..10 {
            a.play_for(TICK);
            b.play_for(TICK);
        }
    };
    for rig in [&mut a, &mut b] {
        rig.set_automation_mode(&[voice], AutomationMode::Write);
        rig.play_from(0);
    }
    play(&mut a, &mut b);
    b.set_value(of, 0.25).unwrap();
    for way in ["undo", "go back"] {
        a.load_preset(slot, preset).unwrap();
        agree(&mut a, &mut b);
        play(&mut a, &mut b);
        assert_eq!([now(&a), now(&b)], [put, 0.25], "{way}");
        if way == "undo" {
            assert_eq!(a.undo(UndoScope::Edits).unwrap(), "Load Preset");
        } else {
            let history = b.history();
            let place = history.iter().rposition(|it| it.label == "Load Preset");
            let before = history[place.unwrap() - 1].id;
            b.edit(|e| e.go_back_to(before)).unwrap();
        }
        agree(&mut a, &mut b);
        play(&mut a, &mut b);
        assert_eq!([now(&a), now(&b)], [0.5, 0.25], "{way}");
        assert!(a.is_writing(of) && b.is_writing(of), "{way}");
    }
    for rig in [&mut a, &mut b] {
        rig.stop();
        rig.tick();
    }
    agree(&mut a, &mut b);
}

#[test]
fn both_hear_the_same_mix_and_both_can_change_it() {
    let (mut a, mut b, voice) = together();
    // Ben has none of it on his computer, and mixes.
    let (send, hall) = b.edit(|e| e.add_send_to_new_bus(voice, "Hall")).unwrap();
    b.edit(|e| e.set_send_level(send, -6.0)).unwrap();
    b.insert_effect(hall, Effect::Reverb, None).unwrap();
    let eq = b.insert_effect(voice, Effect::Eq, None).unwrap();
    agree(&mut a, &mut b);

    // Both turn knobs of the same effect, and each writes a curve of their own.
    a.turn_knobs(eq, &[(0, Some(-3.0))]).unwrap();
    b.turn_knobs(eq, &[(301, Some(400.0)), (302, Some(6.0))])
        .unwrap();
    a.set_automation_mode(&[voice], AutomationMode::Touch);
    a.play_from(BAR);
    let volume = Automated::Volume(voice);
    ride(&mut a, volume, 0.0, -18.0, BAR_TIME);
    a.release(volume).unwrap();
    a.stop();
    assert_eq!(b.automation_mode(voice), AutomationMode::Read);
    let width = Automated::Level(send);
    b.edit(|e| e.add_points(width, &[(0, -30.0), (4 * BAR, 0.0)]))
        .unwrap();
    agree(&mut a, &mut b);

    let mix = |rig: &mut Rig| {
        let path = rig.folder().join("Mix.wav");
        let range = BounceRange::Ticks(0, 4 * BAR);
        rig.bounce(&path, range, Format::Float32).unwrap();
        rig.until("the bounce is done", |session| session.jobs().is_empty());
        samples(&path)
    };
    let (anna, ben) = (mix(&mut a), mix(&mut b));
    assert!(peak(&anna) > 0.1);
    assert!(anna == ben, "the same, to the last bit");

    // Ben takes his own work back, and not hers.
    b.undo(UndoScope::Edits).unwrap();
    agree(&mut a, &mut b);
    assert!(a.project().curve(width).is_none());
    assert!(a.project().curve(volume).is_some());
}

#[test]
fn an_audio_effect_follows_the_curve_on_the_same_frame_live_and_in_a_bounce() {
    let mut rig = Rig::new("Anna");
    let voice = steady(&mut rig, "Voice");
    let slot = rig.insert_plugin(voice, support::effect(), None).unwrap();
    let of = Automated::Parameter(slot, 7);
    rig.until("the plug-in", |s| s.plugin_parameters(slot).is_some());
    rig.edit(|e| e.add_points(of, &[(0, 0.0), (BEAT - 1, 0.0), (BEAT, 1.0)]))
        .unwrap();
    let check_step = |sound: &[f32]| {
        let first_silent = (1000..sound.len() / 2).find(|i| sound[2 * i] == 0.0);
        assert_eq!(first_silent, Some(24_000));
        // A tick spans 1.5625 frames. The last frame before the beat is
        // 36% into the ramp. The fake effect rounds its knob to a byte.
        assert!((sound[2 * 23_998] - LEVEL).abs() < 1e-6);
        let gain = 1.0 - (0.36_f32 * 255.0).round() / 255.0;
        assert!(
            (sound[2 * 23_999] - LEVEL * gain).abs() < 1e-6,
            "{}",
            sound[2 * 23_999]
        );
    };
    rig.play_from(0);
    rig.tick();
    check_step(&rig.advance(Duration::from_millis(700)));
    rig.tick();
    assert_eq!(rig.value_of(of), Some(1.0));
    rig.hold(of, 0.0);
    assert!(rig.is_held(of) && rig.held_tracks().contains(&voice));
    assert_heard(&mut rig, 1.0);
    assert_eq!(rig.value_of(of), Some(0.0));
    rig.release(of).unwrap();
    assert_heard(&mut rig, 0.0);
    assert_eq!(rig.value_of(of), Some(1.0));
    rig.stop();
    let path = rig.folder().join("Gain.wav");
    rig.bounce(&path, BounceRange::Ticks(0, 2 * BEAT), Format::Float32)
        .unwrap();
    rig.until("the bounce", |s| s.jobs().is_empty());
    check_step(&samples(&path));
}

#[test]
fn releasing_before_the_next_tick_keeps_the_last_move() {
    let mut rig = Rig::new("Anna");
    let track = TrackId::OUTPUT;
    let pan = Automated::Pan(track);
    rig.set_automation_mode(&[track], AutomationMode::Touch);
    rig.play();
    rig.tick();
    rig.hold(pan, 0.25);
    rig.play_for(10 * TICK);
    let end = rig.playhead() as Ticks;
    rig.hold(pan, 0.75);
    rig.release(pan).unwrap();
    assert_eq!(at(&rig, pan, end), 0.75);
    assert_eq!(at(&rig, pan, 0), 0.25);
}

#[test]
fn a_seek_between_the_last_move_and_release_leaves_the_gap_alone() {
    let mut rig = Rig::new("Anna");
    let track = TrackId::OUTPUT;
    let pan = Automated::Pan(track);
    rig.edit(|e| e.add_points(pan, &[(0, 0.0), (BAR, -1.0)]))
        .unwrap();
    rig.set_automation_mode(&[track], AutomationMode::Touch);
    rig.play();
    rig.tick();
    rig.hold(pan, 0.5);
    rig.play_for(10 * TICK);
    rig.seek(2 * BAR);
    rig.release(pan).unwrap();
    assert_eq!(at(&rig, pan, 0), 0.5);
    assert_eq!(at(&rig, pan, BAR), -1.0);
}

#[test]
fn a_ride_ending_beyond_the_last_tick_keeps_what_fits() {
    let mut rig = Rig::new("Anna");
    let track = TrackId::OUTPUT;
    let pan = Automated::Pan(track);
    rig.set_automation_mode(&[track], AutomationMode::Touch);
    rig.play_from(moss_project_model::MAX_TIME - 100);
    rig.tick();
    rig.hold(pan, 0.5);
    rig.play_for(2 * TICK);
    rig.release(pan).unwrap();
    assert_eq!(at(&rig, pan, moss_project_model::MAX_TIME - 1), 0.5);
}

#[test]
fn write_at_the_end_of_the_song_does_not_change_earlier_points() {
    let mut rig = Rig::new("Anna");
    let track = TrackId::OUTPUT;
    let pan = Automated::Pan(track);
    rig.edit(|e| e.add_points(pan, &[(0, 0.5)])).unwrap();
    rig.set_automation_mode(&[track], AutomationMode::Write);
    rig.play_from(moss_project_model::MAX_TIME);
    rig.play_for(TICK);
    rig.stop();
    rig.tick();
    assert_eq!(values(&rig, pan), [0.5]);
}

#[test]
fn turning_automation_off_ends_a_latched_ride() {
    let mut rig = Rig::new("Anna");
    let track = TrackId::OUTPUT;
    let pan = Automated::Pan(track);
    rig.edit(|e| e.add_points(pan, &[(0, 0.0), (BAR, -1.0)]))
        .unwrap();
    rig.set_automation_mode(&[track], AutomationMode::Latch);
    rig.play();
    rig.tick();
    rig.hold(pan, 0.5);
    rig.release(pan).unwrap();
    rig.play_for(10 * TICK);
    rig.edit(|e| e.ignore_automation(&[track], true)).unwrap();
    rig.play_for(2 * BAR_TIME);
    assert_eq!(rig.value_of(pan), Some(0.0));
    rig.stop();
    rig.tick();
    assert_eq!(at(&rig, pan, BAR), -1.0);
    assert_eq!(at(&rig, pan, 0), 0.5);
}

#[test]
fn clearing_latch_releases_the_fader_immediately() {
    let mut rig = Rig::new("Anna");
    let track = TrackId::OUTPUT;
    let pan = Automated::Pan(track);
    rig.set_automation_mode(&[track], AutomationMode::Latch);
    rig.play();
    rig.tick();
    rig.hold(pan, 0.5);
    rig.release(pan).unwrap();
    rig.play_for(10 * TICK);
    rig.cancel_hold(pan);
    assert!(!rig.is_writing(pan));
    assert!(!rig.held_tracks().contains(&track));
    assert_eq!(at(&rig, pan, 0), 0.5);
}

#[test]
fn a_touch_near_the_cycle_end_leaves_the_next_bar_alone() {
    let mut rig = Rig::new("Anna");
    let track = TrackId::OUTPUT;
    let pan = Automated::Pan(track);
    rig.edit(|e| e.add_points(pan, &[(0, 0.0), (BAR + 1, -1.0)]))
        .unwrap();
    rig.set_automation_mode(&[track], AutomationMode::Touch);
    rig.set_cycle(Some((0, BAR)), true);
    rig.play_from(BAR - BEAT / 4);
    rig.tick();
    rig.hold(pan, 0.5);
    rig.play_for(5 * TICK);
    rig.release(pan).unwrap();
    assert_eq!(at(&rig, pan, BAR + 1), -1.0);
}

#[test]
fn a_switch_can_be_written_as_soon_as_play_is_pressed() {
    let mut rig = Rig::new("Anna");
    let track = TrackId::OUTPUT;
    let mute = Automated::Mute(track);
    rig.set_automation_mode(&[track], AutomationMode::Touch);
    rig.play_from(BEAT);
    rig.set_value(mute, 1.0).unwrap();
    rig.play_for(10 * TICK);
    rig.stop();
    rig.tick();
    assert_eq!(at(&rig, mute, BEAT), 1.0);
    assert_eq!(at(&rig, mute, 0), 0.0);
}

#[test]
fn a_release_just_after_wrap_writes_both_sides_without_an_intervening_tick() {
    let mut rig = Rig::new("Anna");
    let track = TrackId::OUTPUT;
    let pan = Automated::Pan(track);
    rig.set_automation_mode(&[track], AutomationMode::Touch);
    rig.set_cycle(Some((BAR, 2 * BAR)), true);
    rig.play_from(2 * BAR - BEAT / 4);
    rig.tick();
    rig.hold(pan, 0.5);
    rig.play_for(12 * TICK);
    rig.advance(2 * TICK);
    assert!((BAR..BAR + BEAT / 8).contains(&(rig.playhead() as Ticks)));
    rig.release(pan).unwrap();
    assert_eq!(at(&rig, pan, 2 * BAR - 1), 0.5);
    assert_eq!(at(&rig, pan, BAR), 0.5);
    assert_eq!(at(&rig, pan, BAR - 1), 0.0);
    assert_eq!(at(&rig, pan, 2 * BAR), 0.0);
}

#[test]
fn overlapping_rides_survive_either_release_order_and_each_undo() {
    let (mut a, mut b, voice) = together();
    overlapping_rides(voice, Automated::Pan(voice), &mut a, &mut b);
    overlapping_rides(voice, Automated::Pan(voice), &mut b, &mut a);
}

fn overlapping_rides(track: TrackId, of: Automated, first: &mut Rig, second: &mut Rig) {
    for (rig, value) in [(&mut *first, -0.5), (&mut *second, 0.5)] {
        rig.set_automation_mode(&[track], AutomationMode::Touch);
        rig.play_from(0);
        rig.play_for(Duration::from_millis(100));
        rig.hold(of, value);
        rig.play_for(Duration::from_millis(300));
    }
    first.release(of).unwrap();
    first.stop();
    agree(first, second);
    let theirs = first.project().points(of);
    assert!(theirs.iter().any(|p| p.value == -0.5));
    second.play_for(Duration::from_millis(400));
    second.release(of).unwrap();
    second.stop();
    agree(first, second);
    let both = first.project().points(of);
    assert!(theirs.iter().all(|p| both.contains(p)), "{both:?}");
    assert!(both.iter().any(|p| p.value == 0.5));
    first.undo(UndoScope::Edits).unwrap();
    agree(first, second);
    let ours = second.project().points(of);
    assert!(ours.iter().all(|p| !theirs.contains(p)));
    assert_eq!(at(second, of, 0), 0.0);
    first.redo(UndoScope::Edits).unwrap();
    agree(first, second);
    assert_eq!(second.project().points(of), both);
    second.undo(UndoScope::Edits).unwrap();
    agree(first, second);
    assert_eq!(first.project().points(of), theirs);
    first.undo(UndoScope::Edits).unwrap();
    agree(first, second);
    assert!(first.project().points(of).is_empty());
}

#[test]
fn a_plugin_ride_preserves_a_partners_drawing_on_the_same_strip() {
    let (mut a, mut b, voice) = together();
    let slot = a.insert_plugin(voice, support::effect(), None).unwrap();
    let of = Automated::Parameter(slot, 7);
    agree(&mut a, &mut b);
    a.set_automation_mode(&[voice], AutomationMode::Latch);
    a.play_from(0);
    a.play_for(Duration::from_millis(100));
    a.hold(of, 0.75);
    a.play_for(Duration::from_millis(100));
    a.release(of).unwrap();
    assert!(a.is_writing(of));
    b.edit(|e| e.write_automation(of, BEAT..BEAT + 100, &[(BEAT, 0.25)], 0.0))
        .unwrap();
    agree(&mut a, &mut b);
    let drawing = a.project().points(of);
    a.play_for(Duration::from_millis(600));
    a.stop();
    a.tick();
    agree(&mut a, &mut b);
    let written = b.project().points(of);
    assert!(written.iter().any(|p| p.value == 0.75));
    assert!(drawing.iter().all(|p| written.contains(p)));
    a.undo(UndoScope::Edits).unwrap();
    agree(&mut a, &mut b);
    assert_eq!(b.project().points(of), drawing);
}

#[test]
fn one_undo_restores_both_knobs_after_a_drag_or_reset() {
    for mode in [AutomationMode::Touch, AutomationMode::Latch] {
        for playing in [false, true] {
            for mixed in [false, true] {
                for drag in [true, false] {
                    let mut rig = Rig::new("Anna");
                    let track = rig
                        .edit(|e| e.add_track(TrackKind::Instrument, "Keys", None))
                        .unwrap();
                    let slot = rig
                        .insert_instrument(track, moss_project_session::Instrument::Sampler)
                        .unwrap();
                    let targets = [2007, 2008].map(|id| Automated::Knob(slot, id));
                    for of in targets.into_iter().take(if mixed { 1 } else { 2 }) {
                        rig.edit(|e| e.add_points(of, &[(0, 0.25)])).unwrap();
                    }
                    rig.set_automation_mode(&[track], mode);
                    if playing {
                        rig.play_from(0);
                    }
                    let before = targets.map(|of| rig.project().points(of));
                    let knobs = [(2007, 380.), (2008, 100.)];
                    if drag {
                        rig.turn_by_hand(slot, &knobs, false).unwrap();
                    }
                    rig.turn_by_hand(slot, &knobs, true).unwrap();
                    if playing {
                        rig.stop();
                        rig.tick();
                    }
                    assert_ne!(rig.project().points(targets[0]), before[0]);
                    if mixed && !playing {
                        assert_eq!(rig.project().slot(slot).unwrap().knobs[&2008], 100.);
                    } else {
                        assert_ne!(rig.project().points(targets[1]), before[1]);
                    }
                    rig.undo(UndoScope::Everything).unwrap();
                    assert_eq!(
                        targets.map(|of| rig.project().points(of)),
                        before,
                        "{mode:?} {playing} {mixed} {drag}"
                    );
                    assert!(rig.project().slot(slot).unwrap().knobs.is_empty());
                }
            }
        }
    }
}

/// The other track has no device, so it shows whether the latency is known from the first
/// frame on: a bounce cuts it off at its end, and what came before would stay late.
#[test]
fn a_bounce_with_lookahead_begins_at_the_same_frame() {
    let mut rig = Rig::new("Anna");
    let voice = steady(&mut rig, "Voice");
    let plain = steady(&mut rig, "Plain");
    rig.edit(|e| e.set_volume(voice, MIN_VOLUME_DB)).unwrap();
    let bounce = |rig: &mut Rig| {
        let path = rig.folder().join("Mix.wav");
        let _ = std::fs::remove_file(&path);
        rig.bounce(&path, BounceRange::Ticks(0, BAR), Format::Float32)
            .unwrap();
        rig.until("the bounce", |s| s.jobs().is_empty());
        samples(&path)
    };
    let dry = bounce(&mut rig);
    assert!(peak(&dry) > 0.9 * LEVEL);
    for effect in [Effect::Compressor, Effect::Gate, Effect::Limiter] {
        let slot = rig.insert_effect(voice, effect, None).unwrap();
        let last = effect.parameter(26).unwrap().clamp(f64::MAX);
        rig.turn_knobs(slot, &[(26, Some(last))]).unwrap();
        for times in 0..2 {
            let wet = bounce(&mut rig);
            assert_eq!(wet.len(), dry.len());
            assert!(difference(&wet, &dry) < 1e-4, "{effect:?} {times}");
            rig.bypass_plugin(slot, true).unwrap();
            assert!(difference(&bounce(&mut rig), &dry) < 1e-4);
            rig.bypass_plugin(slot, false).unwrap();
        }
        rig.remove_plugin(slot).unwrap();
    }
    // In front of the other track, it is as late as everything else.
    let slot = rig.insert_effect(plain, Effect::Compressor, None).unwrap();
    rig.turn_knobs(slot, &[(26, Some(2.)), (0, Some(0.))])
        .unwrap();
    assert!(difference(&bounce(&mut rig), &dry) < 1e-4);
}
