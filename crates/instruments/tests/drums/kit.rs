//! What the pads share: room, Lo-Fi, Glue, Drive, and what a window sees of all that.

use crate::measure::*;
use crate::song::{RATE, Song, hit, on};
use crate::sounds::{NO_KIT, number};
use moss_audio_engine::{NoteKind, allocation_violations};
use moss_instruments::{
    PADS,
    drums::{NAMES, pad_picture, uses},
};

const ROOM_LEVEL: u16 = 2182;
const GATE: u16 = 2183;
const GLUE: u16 = 2184;
const DRIVE: u16 = 2185;
const LO_FI: u16 = 2186;

type Events = Vec<(usize, u8, NoteKind)>;

/// Bars at 120 BPM: kick on 1, 8 and 11 of 16, snare on 5 and 13, and hats on eighths.
pub fn beat(bars: usize) -> Events {
    let sixteenth = |n: usize| {
        let at = n * 6000;
        let hat = on(at, 42, if n.is_multiple_of(4) { 127 } else { 104 });
        let kick = [0, 7, 10].contains(&(n % 16)).then_some(on(at, 36, 127));
        let snare = [4, 12].contains(&(n % 16)).then_some(on(at, 38, 127));
        let hat = n.is_multiple_of(2).then_some(hat);
        [kick, snare, hat].into_iter().flatten()
    };
    (0..16 * bars).flat_map(sixteenth).collect()
}

fn with(more: &[(u16, f64)]) -> Vec<(u16, f64)> {
    let mut knobs = NO_KIT.to_vec();
    knobs.retain(|knob| more.iter().all(|new| new.0 != knob.0));
    knobs.extend(more);
    knobs
}

#[test]
fn glue_and_drive_do_not_make_a_beat_louder() {
    let mut rows = Rows::default();
    let level = |more: &[(u16, f64)]| {
        let sound = Song::new(&with(more)).play(4 * 96000 + 48000, &beat(4));
        programme(&sound)
    };
    let wanted = level(&[]);
    for (id, name, values) in [
        (GLUE, "Glue", [15., 50., 100.]),
        (DRIVE, "Kit Drive", [6., 12., 24.]),
    ] {
        for value in values {
            let change = level(&[(id, value)]) - wanted;
            rows.near(&format!("{name} {value}"), change, -2.5..=2.5);
        }
    }
    // The same on a pad.
    for (sound, name) in NAMES.iter().enumerate() {
        let level = |drive| {
            let knobs = with(&[(2200, sound as f64), (2209, drive)]);
            loudness(&hit(&knobs, 36, 127, 0.5))
        };
        // One curve cannot keep a loud kick and a quiet brush at their levels with the most of it.
        for (drive, most) in [(12., 2.5), (24., 6.)] {
            let what = format!("{name} {drive}");
            rows.near(&what, level(drive) - level(0.), -most..=most);
        }
    }
}

/// What the room adds to a hit.
fn room_of(knobs: &[(u16, f64)], events: &Events, seconds: f64) -> Sides {
    let frames = (seconds * RATE) as usize;
    let mut wet = Song::new(knobs).play(frames, events);
    let mut dry = knobs.to_vec();
    dry.retain(|knob| knob.0 != ROOM_LEVEL);
    dry.push((ROOM_LEVEL, -60.));
    let dry = Song::new(&dry).play(frames, events);
    for (wet, dry) in wet.iter_mut().flatten().zip(dry.iter().flatten()) {
        *wet -= dry;
    }
    wet
}

fn gated_room() -> Vec<(u16, f64)> {
    with(&[
        (2181, 1.1),
        (ROOM_LEVEL, 0.),
        (GATE, 30.),
        (2211, 100.),
        (2231, 100.),
    ])
}

#[test]
fn reopening_a_closed_gate_keeps_the_earlier_room_silent() {
    let again = 2896;
    let events = vec![
        on(0, 36, 127),
        crate::song::turn(960, 2211, 0.),
        on(again, 38, 127),
    ];
    let room = room_of(&gated_room(), &events, 0.09);
    for side in &room {
        // The gate closes in 60 ms. The new send takes at least 443 frames to get out.
        assert!(side[again..again + 443].iter().all(|x| *x == 0.));
        assert!(side[again + 443..].iter().any(|x| x.abs() > 1e-4));
    }
}

#[test]
fn reopening_a_closing_gate_raises_the_room_gradually() {
    let knobs = gated_room();
    let mut events = vec![on(0, 36, 127)];
    let [closing, _] = room_of(&knobs, &events, 0.06);
    // Test at an audible part of the tail, with the gate between a third and a half open.
    let again = (2200..2400)
        .max_by(|&a, &b| closing[a].abs().total_cmp(&closing[b].abs()))
        .unwrap();
    events.push(on(again, 38, 127));
    let [reopened, _] = room_of(&knobs, &events, 0.06);
    let before = closing[again];
    let after = reopened[again];
    assert!(before.abs() > 1e-4);
    assert!(after.abs() > before.abs(), "{before} to {after}");
    assert!(
        (after - before).abs() < 0.08 * before.abs(),
        "{before} to {after}"
    );
}

#[test]
fn a_gate_cuts_the_room_though_hats_go_on() {
    let snare_only = [
        (2200 + 20 * 4 + 11, 20.),
        (2200 + 20 + 11, 70.),
        (ROOM_LEVEL, 0.),
    ];
    let hats = (0..8).map(|n| on(6000 * n, 42, 127));
    let mut events: Events = hits_and(hats);
    events.sort_by_key(|event| event.0);
    let level = |gate: f64| {
        let mut knobs = with(&snare_only);
        knobs.push((GATE, gate));
        let [l, _] = room_of(&knobs, &events, 1.);
        let part = |from: f64, to: f64| rms(&l[(from * 48.) as usize..(to * 48.) as usize]);
        db(part(215., 245.) / part(20., 180.))
    };
    assert!(level(0.) > -30., "{}", level(0.));
    assert!(level(180.) < -40., "{}", level(180.));
}

fn hits_and(hats: impl Iterator<Item = (usize, u8, NoteKind)>) -> Events {
    [on(0, 38, 127)].into_iter().chain(hats).collect()
}

/// The part of samples outside of the standard deviation, against that of noise, after Jonathan
/// Abel and Patty Huang, A simple, robust measure of reverberation echo density (2006).
#[test]
fn the_room_is_dense_after_40_milliseconds() {
    // A short click: only the strike of a Block.
    let knobs = with(&[
        (2200, number("Block") as f64),
        (2202, -60.),
        (2211, 100.),
        (ROOM_LEVEL, 0.),
        (2181, 1.),
    ]);
    let room = room_of(&knobs, &vec![on(0, 36, 127)], 0.2);
    for side in &room {
        let part = &side[1920 - 480..1920 + 480];
        let deviation = rms(part) as f32;
        let outside = part.iter().filter(|x| x.abs() > deviation).count();
        let density = outside as f64 / part.len() as f64 / 0.3173;
        assert!(density > 0.75, "{density}");
    }
}

/// As in a real one, where air and walls take what is high.
#[test]
fn what_is_high_leaves_the_room_first() {
    let knobs = with(&[
        (2200, number("Box Kick") as f64),
        (2202, -60.),
        (2211, 100.),
        (ROOM_LEVEL, 0.),
        (2181, 1.),
    ]);
    let [room, _] = room_of(&knobs, &vec![on(0, 36, 127)], 0.6);
    let [early, late] = [(1920, 6016), (13440, 17536)].map(|(from, to)| &room[from..to]);
    let falls = |part: &dyn Fn(&[f32]) -> f64| part(early) - part(late);
    let low = falls(&|x| below(x, 1000., RATE));
    let high = falls(&|x| db(rms(x)) + above(x, 8000., RATE));
    assert!((10. ..20.).contains(&low), "{low}");
    assert!(high > 2. * low, "{high} {low}");
}

#[test]
fn ten_seconds_after_the_last_hit_there_is_nothing() {
    for knobs in [
        vec![],
        vec![(GLUE, 100.), (DRIVE, 24.), (LO_FI, 50.), (2181, 1.1)],
    ] {
        let events: Events = PADS.iter().map(|pad| on(0, pad.0, 127)).collect();
        let sound = Song::new(&knobs).play(48000 * 11, &events);
        assert!(
            sound
                .iter()
                .all(|side| side[480000..].iter().all(|x| *x == 0.))
        );
        // And it ends so softly that nobody hears it.
        let last = sound[0].iter().rposition(|x| *x != 0.).unwrap();
        assert!(sound[0][last - 100..].iter().all(|x| x.abs() < 1e-3));
    }
}

/// Nothing of before counts.
#[test]
fn after_silence_all_begins_anew() {
    let mut song = Song::new(&[(LO_FI, 20.)]);
    song.is_playing = false;
    let first = song.hit_now(38);
    song.drums.silence();
    song.controls.set(DRIVE, 24.);
    song.play(5000, &[on(song.frame, 36, 127)]);
    song.controls.set(DRIVE, 8.);
    song.drums.silence();
    assert!(song.hit_now(38) == first);
}

#[test]
fn a_roll_on_all_pads_allocates_nothing() {
    let mut song = Song::new(&[(LO_FI, 20.), (GATE, 100.)]);
    let events: Events = (0..2000).map(|n| on(n * 48, PADS[n % 16].0, 100)).collect();
    song.play(2000 * 48, &events);
    let cymbals: Vec<_> = (0..16).map(|pad| (2200 + 20 * pad, 26.)).collect();
    let mut song = Song::new(&cymbals);
    let sound = song.play(2000 * 48, &events);
    assert!(peak(&sound) < 20.);
    assert_eq!(allocation_violations(), 0);
}

#[test]
fn no_block_changes_what_a_beat_sounds_like() {
    let mut events = beat(1);
    events.extend([
        crate::song::turn(5003, 2184, 0.9),
        crate::song::turn(9001, 2102, 0.1),
        crate::song::turn(20011, 2186, 0.4),
        crate::song::turn(33333, 2185, 0.),
        crate::song::turn(50001, 2186, 0.),
    ]);
    events.sort_by_key(|event| event.0);
    let play = |block| {
        let mut song = Song::new(&[(2181, 1.), (GATE, 120.)]);
        song.block = block;
        song.play(96000, &events)
    };
    let wanted = play(512);
    for block in [1, 31, 64, 333] {
        assert!(play(block) == wanted, "{block}");
    }
}

#[test]
fn the_picture_is_the_sound() {
    for (n, name) in NAMES.iter().enumerate() {
        let mut knobs = with(&[(2200, n as f64), (2101, 50.)]);
        let sound = hit(&knobs, 36, 127, 0.1);
        knobs.push((2104, 0.));
        let picture = pad_picture(&knobs, 0, 1., 200);
        let frames = (picture.seconds * RATE).round() as usize;
        for (column, [low, high]) in picture.columns.iter().enumerate() {
            let [from, to] = [column, column + 1].map(|c| c * frames / 200);
            if to > 4800 {
                break;
            }
            let part = &sound[0][from..to];
            let ends = [
                part.iter().copied().fold(f32::MAX, f32::min),
                part.iter().copied().fold(f32::MIN, f32::max),
            ];
            assert_eq!([*low, *high], ends, "{name} {column}");
        }
        let has_pitch = picture.pitch.iter().any(|hertz| *hertz > 0.);
        assert_eq!(has_pitch, uses(n) & 1 << 2 != 0, "{name}");
    }
    // The strongest band of a deep kick is that of its pitch.
    let picture = pad_picture(&with(&[(2200, 1.)]), 0, 1., 100);
    let bands = picture.spectrum.iter().enumerate();
    let (band, level) = bands.max_by(|a, b| a.1.total_cmp(b.1)).unwrap();
    let hertz = 20. * 1000_f64.powf((band as f64 + 0.5) / 96.);
    assert!((hertz / 50. - 1.).abs() < 0.15, "{hertz}");
    assert!((-30. ..0.).contains(level), "{level}");
}

/// What `uses` says is what one hears.
#[test]
fn a_knob_that_is_not_used_does_nothing() {
    let values = [
        None,
        Some(-20.),
        Some(-20.),
        Some(-20.),
        Some(50.),
        Some(12.),
        Some(300.),
    ];
    for (n, name) in NAMES.iter().enumerate() {
        let knobs = with(&[(2200, n as f64)]);
        // Sweep Time does something only where something sweeps.
        let swept = [&knobs[..], &[(2205, 5.)]].concat();
        for (k, value) in values.iter().enumerate() {
            let Some(value) = value else { continue };
            let base = if k == 6 { &swept } else { &knobs };
            let turned = [&base[..], &[(2200 + k as u16, *value)]].concat();
            let is_heard = hit(&turned, 36, 127, 0.1) != hit(base, 36, 127, 0.1);
            assert_eq!(is_heard, uses(n) & 1 << k != 0, "{name} {k}");
        }
    }
}

#[test]
fn a_window_sees_the_drums_only_while_it_looks() {
    let mut song = Song::new(&[]);
    assert_eq!(song.controls.drums_shown(), None);
    // The first time there is no answer yet.
    song.play(512, &[on(0, 36, 127)]);
    let view = song.controls.drums_shown().unwrap();
    assert_eq!((view.hits[0], view.hits[1]), (1, 0));
    song.play(4608, &[on(600, 38, 127)]);
    let view = song.controls.drums_shown().unwrap();
    assert_eq!((view.hits[0], view.hits[1]), (1, 1));
    assert!((view.ages[0] - 5120. / 48000.).abs() < 1e-4);
    assert!(view.levels[0] > 0.01 && view.output[0] > 0.1);
    assert_eq!(view.levels[2], 0.);
    assert_eq!(view.room, 1.);
    // Nobody has asked for more than a second.
    song.play(48000 * 2, &[]);
    assert_eq!(song.controls.drums_shown(), None);
    assert_eq!(allocation_violations(), 0);
}
