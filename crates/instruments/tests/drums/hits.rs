//! How one hit differs from the next, and how they end each other.

use crate::measure::*;
use crate::song::{BEAT, RATE, Song, on, turn};
use crate::sounds::{NO_KIT, number};
use moss_audio_engine::NoteKind;
use moss_instruments::{PADS, drums::NAMES};

const VARY: u16 = 2180;

/// Sixteenths of a bar, each alone.
fn bar(knobs: &[(u16, f64)], key: u8) -> Vec<Vec<f32>> {
    let sixteenth = |n: i64| {
        let mut song = Song::new(knobs);
        song.start = n * BEAT / 4;
        louder(&song.hit(key, 127, 0.4)).to_vec()
    };
    (0..16).map(sixteenth).collect()
}

#[test]
fn hits_differ_as_much_as_they_should() {
    let mut knobs = NO_KIT.to_vec();
    knobs[0] = (VARY, 35.);
    for (n, name) in NAMES.iter().enumerate() {
        knobs.retain(|knob| knob.0 != 2200);
        knobs.push((2200, n as f64));
        let bar = bar(&knobs, 36);
        let name = *name;
        let [most, least, apart] = match name {
            "Studio Kick" | "Punch Kick" | "Hard Kick" => [-12., -30., 1.5],
            "Deep Kick" | "Box Kick" => [-25., -45., 1.5],
            "Shaker" | "Tambourine" => [6., -12., 3.5],
            _ if name.contains("Hat") || name.contains("Snare") => [6., -12., 1.5],
            "Crash" | "Thin Cymbal" | "Clap" | "Brush" => [6., -12., 1.5],
            // Neither only a tone nor only noise.
            _ => [6., -45., 1.5],
        };
        let mean = bar
            .windows(2)
            .map(|w| difference(&w[0], &w[1]))
            .sum::<f64>()
            / 15.;
        assert!((least..=most).contains(&mean), "{name}: {mean:.1} dB");
        let levels: Vec<_> = bar.iter().map(|hit| db(rms(hit))).collect();
        let of = |pick: fn(f64, f64) -> f64| levels.iter().copied().reduce(pick).unwrap();
        let spread = of(f64::max) - of(f64::min);
        assert!(spread <= 2. * apart, "{name}: {spread:.1} dB");
    }
}

/// Some computers would draw a stream that is only zeros.
#[test]
fn no_place_of_a_bar_leaves_a_hit_without_its_noise() {
    for (key, name) in PADS {
        // Only noise and metal.
        let pad = PADS.iter().position(|pad| pad.0 == key).unwrap() as u16;
        let mut knobs = NO_KIT.to_vec();
        knobs[0] = (VARY, 35.);
        knobs.extend([(2201 + 20 * pad, -60.), (2202 + 20 * pad, -60.)]);
        let levels: Vec<_> = (0..256)
            .map(|place| {
                let mut song = Song::new(&knobs);
                song.start = place * BEAT / 64;
                db(rms(louder(&song.hit(key, 127, 0.05))))
            })
            .collect();
        let has_noise = levels.iter().any(|level| *level > -100.);
        let is_whole = levels.iter().all(|level| *level > -50.);
        assert!(!has_noise || is_whole, "{name}: {levels:.0?}");
        assert_eq!(has_noise, !["Rim", "Cowbell"].contains(&name), "{name}");
    }
}

fn largest_step(x: &[f32]) -> f32 {
    x.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0., f32::max)
}

#[test]
fn a_choked_hat_is_gone_at_once_and_without_a_click() {
    let mut knobs = NO_KIT.to_vec();
    // The pedal itself is silent.
    knobs.push((2128, -60.));
    let play = |events: &[_]| Song::new(&knobs).play(24000, events);
    let at = 9600;
    let choked = play(&[on(0, 46, 127), on(at, 44, 127)]);
    let free = play(&[on(0, 46, 127)]);
    for (choked, free) in choked.iter().zip(&free) {
        assert_eq!(choked[..at], free[..at]);
        let [before, after] = [&choked[at - 480..at], &choked[at + 240..]].map(rms);
        assert!(db(after) < db(before) - 50., "{} {}", db(before), db(after));
        assert!(largest_step(&choked[at - 1..]) <= largest_step(&free[at - 480..]));
    }
    // One in no group rings on.
    knobs.push((2214 + 20 * 6, 0.));
    let rings = Song::new(&knobs).play(24000, &[on(0, 46, 127), on(at, 44, 127)]);
    assert_eq!(rings, free);
}

#[test]
fn a_pad_replaces_its_own_hit_but_cymbals_ring_together() {
    let level = |key: u8, gap: usize| {
        let play = |events: &[_]| Song::new(&NO_KIT).play(48000, events);
        let both = play(&[on(0, key, 127), on(gap, key, 127)]);
        let mut second = play(&[on(gap, key, 127)]);
        let first = play(&[on(0, key, 127)]);
        // What is left of the first one.
        for (side, both) in second.iter_mut().zip(&both) {
            for (x, both) in side.iter_mut().zip(both) {
                *x = both - *x;
            }
        }
        let from = gap + 480;
        db(rms(&second[0][from..]) / rms(&first[0][from..]))
    };
    assert!(level(41, 4800) < -90.);
    assert!(level(49, 4800).abs() < 0.1);
}

#[test]
fn attack_and_hold_come_before_all_that_falls() {
    for name in [
        "Studio Kick",
        "Closed Hat",
        "Studio Snare",
        "Clap",
        "Shaker",
    ] {
        let level = |attack: f64, hold: f64| {
            let mut knobs = NO_KIT.to_vec();
            knobs.extend([
                (2200, number(name) as f64),
                (2201, -60.),
                (2207, attack),
                (2208, hold),
            ]);
            let [x, _] = Song::new(&knobs).hit(36, 127, 1.);
            let from = ((attack + hold) * 48.) as usize;
            (
                db(rms(&x[from..])),
                db(rms(&x[..from.max(1)])),
                largest_step(&x[..48]),
            )
        };
        let plain = level(0., 0.).0;
        let slow = level(30., 0.);
        assert!(
            (-3. ..7.).contains(&(slow.0 - plain)),
            "{name}: {} {plain}",
            slow.0
        );
        assert!(slow.2 < 0.02, "{name}: {}", slow.2);
        let held = level(0., 200.);
        assert!(
            (-3. ..7.).contains(&(held.0 - plain)),
            "{name}: {} {plain}",
            held.0
        );
        assert!(held.1 > plain, "{name}: {} {plain}", held.1);
    }
}

type Event = (usize, u8, NoteKind);

const TURNS: [usize; 4] = [4817, 9643, 14439, 19211];

fn turned(id: u16, ends: [f32; 2]) -> impl Iterator<Item = Event> {
    let frames = TURNS.into_iter().enumerate();
    frames.map(move |(n, frame)| turn(frame, id, ends[n % 2]))
}

/// The highest sample over 3 kHz in the 12 ms behind each turn, because a click is over at once.
fn clicks(knobs: &[(u16, f64)], events: &[Event]) -> f64 {
    let [sound, _] = Song::new(knobs).play(24000, events);
    let new = high(&sound, 3000., RATE);
    let parts = TURNS.map(|at| new[at..at + 576].iter().fold(0_f32, |m, x| m.max(x.abs())));
    db(parts.into_iter().fold(0., f32::max).into())
}

/// While four pads ring, each knob jumps from one end to the other and back.
#[test]
fn no_knob_clicks() {
    let mut rows = Rows::default();
    let table = moss_instruments::Instrument::Drums.parameters();
    let ends = (0..5).chain(80..88 + 15).map(|place| (place, [0., 1.]));
    // From a filter that is only a little closed to one that is only a little open.
    let ways: Vec<_> = ends.chain([(98, [0.4, 0.6])]).collect();
    // Only tones, and skins, so that all that is high is new.
    for sounds in [[16., 17., 18., 16.], [13., 14., 15., 1.]] {
        let mut plain = NO_KIT.to_vec();
        plain[1] = (2182, 0.);
        for (pad, sound) in (0..).zip(sounds) {
            plain.extend([(2200 + 20 * pad, sound), (2201 + 20 * pad, -60.)]);
            plain.extend([(2203 + 20 * pad, -60.), (2214 + 20 * pad, 0.)]);
            plain.push((2211 + 20 * pad, 50.));
        }
        for (place, ends) in &ways {
            let knob = &table[*place];
            let mut knobs = plain.clone();
            // A Drive that begins at 0 comes only with the next hit.
            if knob.id == 2209 {
                knobs.push((2209, 1.));
            }
            let hits: Vec<_> = PADS[..4].iter().map(|pad| on(0, pad.0, 127)).collect();
            let mut events = hits.clone();
            events.extend(turned(knob.id, *ends));
            let new = clicks(&knobs, &events);
            // Some ends of a knob have more that is high, such as those of a Drive.
            let still = ends.map(|end| {
                knobs.retain(|(id, _)| *id != knob.id);
                knobs.push((knob.id, knob.from_unit(end.into())));
                clicks(&knobs, &hits)
            });
            let most = still.into_iter().fold(-53., f64::max) + 3.;
            let what = format!("{} {} of {sounds:?}", knob.group, knob.name);
            rows.near(&what, new, -300. ..=most);
        }
    }
}

/// From one end to the other, while the sound is as loud as it gets. On a way that is even in
/// decibels, nearly all of the jump would fall into the last moment.
#[test]
fn a_level_that_jumps_up_from_silence_does_not_click() {
    let mut rows = Rows::default();
    let mut knobs = NO_KIT.to_vec();
    knobs.extend([(2200, number("Deep Kick") as f64), (2208, 510.)]);
    // The Body only to 0 dB, because more of it drives what is inside the sound.
    for (name, id, end) in [
        ("Level", 2103, 1.),
        ("Body", 2202, 5. / 6.),
        ("Level of the kit", 2187, 1.),
    ] {
        let events: Vec<_> = [on(0, 36, 127)]
            .into_iter()
            .chain(turned(id, [0., end]))
            .collect();
        rows.near(name, clicks(&knobs, &events), -300. ..=-50.);
    }
}
