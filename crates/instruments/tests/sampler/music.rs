//! Samples like those that people load, and short pieces that play them. Everything is made
//! here, so that no test needs a file.

use super::*;

pub type Sides = [Vec<f32>; 2];

/// A file with two sides, on keys and velocities, with its pitch on `root`.
fn file(id: u8, seconds: f64, root: u8, mut f: impl FnMut(f64) -> [f64; 2]) -> Sample {
    let frames = (seconds * RATE) as usize;
    let data: Vec<f32> = (0..frames)
        .flat_map(|i| f(i as f64 / RATE).map(|x| x as f32))
        .collect();
    let mut zone = Zone::new(FileHash([id; 32]), frames as u64);
    zone.root = root;
    let sound = Sound {
        release: Some(true),
        ..Sound::new(ZoneId::from_raw(id.into()), zone)
    };
    (sound, data.into())
}

fn hertz(key: f64) -> f64 {
    440. * ((key - 69.) / 12.).exp2()
}
fn sin(turns: f64) -> f64 {
    (TAU * turns).sin()
}

/// Its corner is round (a polynomial step), so that little folds back.
fn saw(turns: f64, step: f64) -> f64 {
    let phase = turns.rem_euclid(1.);
    let corner = if phase < step {
        let t = phase / step;
        2. * t - t * t - 1.
    } else if phase > 1. - step {
        let t = (phase - 1.) / step;
        t * t + 2. * t + 1.
    } else {
        0.
    };
    2. * phase - 1. - corner
}

/// Turns white noise and other sounds into what a body lets through.
#[derive(Default, Clone, Copy)]
struct Band([f64; 2]);

impl Band {
    /// Low, band and high part.
    fn next(&mut self, x: f64, hz: f64, damping: f64) -> [f64; 3] {
        let g = (TAU * 0.5 * hz / RATE).tan();
        let high = (x - (damping + g) * self.0[0] - self.0[1]) / (1. + g * (g + damping));
        let band = g * high + self.0[0];
        let low = g * band + self.0[1];
        self.0 = [g * high + band, g * band + low];
        [low, band, high]
    }
}

struct Chance(u32);

impl Chance {
    /// From -1 to 1.
    fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_mul(1664525).wrapping_add(1013904223);
        f64::from(self.0 as i32) / 2147483648.
    }
}

/// Struck strings, soft and hard, on three keys.
pub fn piano() -> Vec<Sample> {
    let mut all = vec![];
    for (i, root) in [48, 60, 72].into_iter().enumerate() {
        for (layer, velocities) in [(1, 72), (73, 127)].into_iter().enumerate() {
            let id = 10 + 2 * i as u8 + layer as u8;
            let hz = hertz(root.into());
            let is_hard = layer == 1;
            let mut chance = Chance(id.into());
            let mut knock = Band::default();
            let mut sample = file(id, 4., root, |t| {
                let mut sides = [0.; 2];
                for n in 1..=if is_hard { 14 } else { 7 } {
                    let n = f64::from(n);
                    // Stiff strings, two for each key.
                    let of = hz * n * (1. + 0.0004 * n * n).sqrt();
                    let level = n.powf(if is_hard { -1.1 } else { -1.9 })
                        * (-t * (0.7 + 0.45 * n)).exp()
                        * (0.4 + 0.6 * (2.3 * n).sin().abs());
                    // Not all partials have their peak at once.
                    let turned = 0.37 * n * n;
                    sides[0] += level * sin(of * t + turned);
                    sides[1] += level * sin(of * 1.0007 * t + turned + 0.1 * n);
                }
                let [_, thud, _] = knock.next(chance.next(), 700., 0.8);
                let thud = 0.35 * thud * (-t * 70.).exp();
                let level = if is_hard { 0.3 } else { 0.26 };
                sides.map(|x| level * (x + thud) * (t * 700.).min(1.))
            });
            let zone = &mut sample.0.zone;
            zone.keys = [(0, 54), (55, 66), (67, 127)][i];
            zone.velocities = velocities;
            all.push(sample);
        }
    }
    all
}

/// A long, low drum with a pitch.
pub fn low_drum() -> Vec<Sample> {
    let hz = hertz(33.);
    vec![file(20, 2.6, 33, |t| {
        let turns = hz * t + 0.55 * (1. - (-t * 32.).exp());
        [0.75 * (1.25 * sin(turns)).tanh() * (-t * 0.9).exp() * ((2.6 - t) * 20.).min(1.); 2]
    })]
}

/// A plucked string that stays, with a loop.
pub fn string_bass() -> Vec<Sample> {
    let hz = hertz(33.);
    let mut sample = file(21, 3., 33, |t| {
        let part = |n: f64| sin(hz * n * t) / n * (0.45 + 0.55 * (-t * n * 0.8).exp());
        [0.4 * (1..=24).map(|n| part(f64::from(n))).sum::<f64>(); 2]
    });
    // 55 whole cycles, a second long.
    sample.0.zone.sustain = Some((72000, 120000));
    sample.0.zone.crossfade = 4800;
    vec![sample]
}

/// Somebody sings eight sounds, half a second each: a buzz behind two or three resonances. A
/// larger one, below 1, sings lower.
pub fn voice(size: f64) -> Vec<Sample> {
    /// Key, and the resonances of its vowel.
    const SUNG: [(f64, [f64; 3]); 8] = [
        (57., [730., 1090., 2440.]),
        (60., [570., 840., 2410.]),
        (64., [270., 2290., 3010.]),
        (62., [530., 1840., 2480.]),
        (60., [730., 1090., 2440.]),
        (64., [300., 870., 2240.]),
        (67., [530., 1840., 2480.]),
        (64., [730., 1090., 2440.]),
    ];
    let mut bands = [Band::default(); 3];
    let mut air = Band::default();
    let mut chance = Chance(5);
    let mut turns = 0.;
    let whole = file(22, 4., 60, |t| {
        let step = ((t * 2.) as usize).min(7);
        let (key, vowel) = SUNG[step];
        let since = t - step as f64 * 0.5;
        // It comes from a little below, and trembles later.
        let key = key - 0.8 * (-since * 30.).exp()
            + 0.25 * sin(5.6 * t) * ((since - 0.12) * 6.).clamp(0., 1.);
        turns += hertz(key + 60. * size.log2()) / RATE;
        let phase = turns % 1.;
        let buzz = (1. - phase).powi(4) - 0.2;
        let breath = 0.06 * chance.next();
        let level = (since * 45.).min(1.) * ((0.5 - since) * 22.).clamp(0., 1.);
        let mut sum = 0.;
        for (i, (band, hz)) in bands.iter_mut().zip(vowel).enumerate() {
            sum += band.next(buzz + breath, hz * size, 0.11)[1] * [1., 0.6, 0.35][i] * 0.35;
        }
        let consonant = 0.2 * air.next(chance.next(), 5200., 0.7)[1] * (-since * 55.).exp();
        [
            0.8 * sum * level + consonant,
            0.8 * sum * level + 0.8 * consonant,
        ]
    });
    slices(whole, 8)
}

fn kick(t: f64) -> f64 {
    0.95 * sin(46. * t + 1.9 * (1. - (-t * 38.).exp())) * (-t * 9.).exp()
}

/// One snare is not quite the other: the stick hits elsewhere.
fn snare(t: f64, place: f64, noise: f64, band: &mut [Band; 2]) -> f64 {
    let body = sin((186. + 7. * place) * t + 0.4 * (1. - (-t * 90.).exp()));
    let edge = sin((331. + 13. * place) * t) * (0.4 + 0.2 * place);
    let [_, wires, _] = band[0].next(noise, 3400. + 700. * place, 1.2);
    let [_, _, sizzle] = band[1].next(noise, 6500., 1.);
    (0.42 * (body + edge) * (-t * 28.).exp()
        + (0.75 * wires + 0.12 * sizzle) * (-t * (15. + 2. * place)).exp())
        * 0.8
}

/// Two bars of a drummer in a small room, at this tempo. More `press` makes it denser.
pub fn drum_loop(bpm: f64, press: f64) -> Vec<Sample> {
    const KICKS: &str = "X..x....x.X.....X..x....x.X...x.";
    const SNARES: &str = "....X..o.o..X.......X..o.o..X.oX";
    const HATS: &str = "X.x.X.x.X.x.X.x.X.x.X.x.X.x.X.x.";
    let sixteenth = 15. / bpm;
    let level = |row: &str, step: usize| match row.as_bytes()[step] {
        b'X' => 1.,
        b'x' => 0.6,
        b'o' => 0.22,
        _ => 0.,
    };
    let mut chance = Chance(77);
    let (mut wires, mut metal) = ([Band::default(); 2], [Band::default(); 2]);
    let mut room = [vec![0.; 1471], vec![0.; 1693]];
    let mut at = 0;
    // The last hit of each.
    let mut last = [(0., 0.); 3];
    let mut before = usize::MAX;
    let whole = file(23, 32. * sixteenth, 60, |t| {
        let step = ((t / sixteenth) as usize).min(31);
        if step != before {
            before = step;
            for (last, row) in last.iter_mut().zip([KICKS, SNARES, HATS]) {
                let level = level(row, step);
                if level > 0. {
                    *last = (step as f64 * sixteenth, level);
                }
            }
        }
        let noise = chance.next();
        let [(k, kl), (s, sl), (h, hl)] = last;
        let place = (s / sixteenth * 0.37).sin();
        let drums = kl * kick(t - k) + sl * snare(t - s, place, noise, &mut wires);
        let hat = metal[0].next(noise, 8200., 0.5)[2] * hl * 0.17 * (-(t - h) * 55.).exp();
        // Two walls, which hear each other.
        let i = at % room[0].len();
        let j = at % room[1].len();
        let [a, b] = [room[0][i], room[1][j]];
        let dull = metal[1].next(drums + hat, 3800., 1.4)[0];
        room[0][i] = 0.3 * dull + 0.62 * b;
        room[1][j] = 0.3 * dull - 0.62 * a;
        at += 1;
        // Pressed together, as a finished loop is.
        [drums + 1.2 * hat + 0.55 * a, drums + 0.8 * hat + 0.55 * b]
            .map(|x| 0.7 * (press * x).tanh())
    });
    slices(whole, 16)
}

/// Four recordings of one snare.
pub fn snares(count: u8) -> Vec<Sample> {
    let mut all = vec![];
    for i in 0..count {
        let place = [0., 1., -0.7, 0.45][usize::from(i)];
        let mut chance = Chance(100 + u32::from(i));
        let mut bands = [Band::default(); 2];
        let mut sample = file(30 + i, 0.7, 60, |t| {
            [0.8 * snare(t, place, chance.next(), &mut bands); 2]
        });
        if i > 0 {
            sample.0.turn_of = Some(ZoneId::from_raw(30));
        }
        all.push(sample);
    }
    all
}

/// Many strings hold a note, with a loop.
pub fn strings() -> Vec<Sample> {
    let hz = hertz(60.);
    let mut bands = [Band::default(); 2];
    let mut sample = file(24, 6., 60, |t| {
        let mut sides = [0.; 2];
        for voice in 0..7 {
            let beside = (f64::from(voice) - 3.) * 0.0021;
            let of = hz * (1. + beside + 0.0008 * sin(0.31 * t + f64::from(voice) * 0.17));
            let turns = of * t + f64::from(voice) * 0.37;
            let right = f64::from(voice) / 6.;
            let part = saw(turns, of / RATE);
            sides[0] += part * (1. - 0.8 * right);
            sides[1] += part * (0.2 + 0.8 * right);
        }
        for (side, band) in sides.iter_mut().zip(&mut bands) {
            *side = 0.12 * band.next(*side, 5200., 1.3)[0] * (t * 25.).min(1.);
        }
        sides
    });
    sample.0.zone.sustain = Some((96000, 264000));
    sample.0.zone.crossfade = 24000;
    vec![sample]
}

/// Bright strings that somebody plucks, close to full scale.
fn plucks() -> Vec<Sample> {
    let mut all = vec![];
    for (i, root) in [48, 60, 72].into_iter().enumerate() {
        let hz = hertz(root.into());
        let mut sample = file(40 + i as u8, 3., root, |t| {
            let part = |n: f64| sin(hz * n * t + 0.21 * n * n) / n * (-t * (1.4 + 0.5 * n)).exp();
            [0.62 * (1..=20).map(|n| part(f64::from(n))).sum::<f64>() * (t * 2000.).min(1.); 2]
        });
        sample.0.zone.keys = [(0, 54), (55, 66), (67, 127)][i];
        all.push(sample);
    }
    all
}

/// A short, hard low drum.
fn hard_drum() -> Vec<Sample> {
    let hz = hertz(33.);
    vec![file(43, 1.6, 33, |t| {
        let turns = hz * t + 1.1 * (1. - (-t * 45.).exp());
        [0.9 * (3. * sin(turns)).tanh() * (-t * 2.2).exp() * ((1.6 - t) * 20.).min(1.); 2]
    })]
}

/// A saw that stays as it is, as a synthesizer plays it.
fn saw_bass() -> Vec<Sample> {
    let hz = hertz(33.);
    let mut sample = file(44, 2., 33, |t| {
        [0.7 * saw(hz * t, hz / RATE) * (t * 500.).min(1.); 2]
    });
    sample.0.zone.sustain = Some((24000, 72000));
    vec![sample]
}

/// Four recordings of a drum with a pitch, without wires.
fn toms() -> Vec<Sample> {
    let of = |i: u8| {
        let place = [0., 0.8, -0.6, 0.3][usize::from(i)];
        let mut chance = Chance(200 + u32::from(i));
        let mut skin = Band::default();
        let mut sample = file(45 + i, 0.9, 60, |t| {
            let body = sin((118. + place) * t + 0.9 * (1. - (-t * 40.).exp())) * (-t * 7.).exp();
            let [_, stick, _] = skin.next(chance.next(), 1900. + 300. * place, 0.9);
            [0.8 * body + 0.5 * stick * (-t * 90.).exp(); 2]
        });
        sample.0.turn_of = (i > 0).then(|| ZoneId::from_raw(45));
        sample
    };
    (0..4).map(of).collect()
}

/// An organ, the same on both sides and close to full scale.
fn organ() -> Vec<Sample> {
    let hz = hertz(60.);
    let mut sample = file(50, 5., 60, |t| {
        let pipes = [
            (1., 0.4),
            (2., 0.24),
            (3., 0.12),
            (4., 0.1),
            (6., 0.05),
            (8., 0.03),
        ];
        let sum: f64 = pipes
            .iter()
            .map(|(n, level)| level * sin(hz * n * t + 0.13 * n))
            .sum();
        [sum * (t * 60.).min(1.); 2]
    });
    sample.0.zone.sustain = Some((48000, 192000));
    sample.0.zone.crossfade = 12000;
    vec![sample]
}

/// The same music with samples that are not like the others, so that a preset does not only fit
/// one of them.
pub fn other_piece(preset: &str) -> Piece {
    let samples = match preset {
        "Velocity Piano" | "Plain Notes" | "Glass Pluck" | "Worn Keys" => plucks(),
        "Sub Slide" => hard_drum(),
        "Legato Bass" => saw_bass(),
        "Vocal Chop" | "Telephone" => voice(0.8),
        "Loop Pieces" | "Tight Break" | "Crate Break" => drum_loop(94., 0.7),
        "Whole Hits" | "Living Hits" => toms(),
        _ => organ(),
    };
    Piece {
        samples,
        ..piece(preset)
    }
}

/// Cuts a file into equal parts from key 36 on.
fn slices((sound, data): Sample, count: u64) -> Vec<Sample> {
    let part = |i: u64| {
        let mut sound = sound;
        sound.id = ZoneId::from_raw(sound.id.raw() * 100 + u128::from(i));
        let zone = &mut sound.zone;
        let end = zone.end;
        (zone.start, zone.end) = (end * i / count, end * (i + 1) / count);
        zone.root = 36 + i as u8;
        zone.keys = (zone.root, zone.root);
        (sound, data.clone())
    };
    (0..count).map(part).collect()
}

/// A key at a beat, for so many beats, with a velocity.
pub type Note = (f64, f64, u8, u8);

pub struct Piece {
    pub samples: Vec<Sample>,
    pub notes: Vec<Note>,
    pub bpm: f64,
    /// How long it is with all that rings on.
    pub beats: f64,
}

impl Piece {
    pub fn play(&self, knobs: &[(u16, f64)]) -> Sides {
        let frame = |beat: f64| (beat * 60. / self.bpm * RATE).round() as usize;
        let mut events: Vec<_> = (self.notes.iter())
            .flat_map(|&(at, length, key, velocity)| {
                let velocity = f32::from(velocity) / 127.;
                [
                    event(frame(at), key, On { velocity }),
                    event(frame(at + length), key, Off),
                ]
            })
            .collect();
        // At the same frame a key goes up before the next one goes down.
        events.sort_by_key(|event| (event.offset, matches!(event.kind, On { .. })));
        let mut player = Player::new(knobs, self.samples.clone());
        player.bpm = self.bpm;
        player.play(frame(self.beats), &events)
    }
}

fn chords(at: &[(f64, &[u8])], length: f64) -> Vec<Note> {
    let of = |(at, keys): &(f64, &[u8])| -> Vec<Note> {
        // From low to high, as a hand does.
        let place = |i: usize| (*at + i as f64 * 0.02, length);
        let notes = keys.iter().enumerate();
        notes
            .map(|(i, key)| (place(i).0, place(i).1, *key, 92))
            .collect()
    };
    at.iter().flat_map(of).collect()
}

fn steps(row: &[(f64, u8, u8)], length: f64) -> Vec<Note> {
    let note = |&(at, key, velocity): &(f64, u8, u8)| (at, length, key, velocity);
    row.iter().map(note).collect()
}

/// What the preset of this name is made for.
pub fn piece(preset: &str) -> Piece {
    let (samples, notes, bpm, beats) = match preset {
        "Velocity Piano" => {
            let mut notes = vec![];
            // The same broken chords, first softly and then loudly.
            for (bar, keys) in [[45, 60, 64, 67, 71], [41, 57, 60, 64, 69]]
                .iter()
                .enumerate()
            {
                for (i, key) in [0, 1, 2, 3, 4, 3, 2, 1].into_iter().enumerate() {
                    let at = bar as f64 * 4. + i as f64 * 0.5;
                    let velocity = 30 + (bar * 8 + i) as u8 * 6;
                    notes.push((at, if i == 0 { 3.9 } else { 1.4 }, keys[key], velocity));
                }
            }
            (piano(), notes, 84., 9.)
        }
        "Plain Notes" | "Glass Pluck" | "Worn Keys" => {
            let row = [
                (0., 72, 96),
                (0.5, 79, 80),
                (1., 76, 88),
                (1.5, 83, 84),
                (2., 81, 96),
                (2.75, 79, 78),
                (3.25, 76, 90),
                (4., 74, 96),
                (4.5, 79, 80),
                (5., 72, 88),
                (5.5, 76, 84),
                (6., 79, 100),
            ];
            let mut notes = steps(&row, 0.45);
            // A pluck plays the melody alone.
            if preset != "Glass Pluck" {
                notes.extend(chords(&[(0., &[48, 55, 64]), (4., &[45, 57, 60])], 3.8));
            }
            (piano(), notes, 96., 9.)
        }
        "Sub Slide" => (
            low_drum(),
            vec![
                (0., 1.4, 33, 115),
                (1.5, 0.6, 33, 90),
                (2.5, 1.2, 36, 110),
                // These two are held together, so the pitch slides.
                (4., 2., 33, 115),
                (5., 1.4, 45, 110),
                (6.5, 1.4, 31, 115),
            ],
            140.,
            10.,
        ),
        "Legato Bass" => (
            string_bass(),
            vec![
                (0., 0.7, 33, 110),
                (0.75, 0.5, 33, 80),
                (1.5, 0.6, 45, 100),
                (2., 0.5, 43, 90),
                (2.5, 0.8, 40, 105),
                (3.25, 0.6, 38, 95),
                (3.75, 1.2, 36, 110),
                (4.75, 0.5, 36, 80),
                (5.5, 0.7, 48, 100),
                (6., 0.6, 47, 95),
                (6.5, 1.3, 43, 108),
            ],
            108.,
            8.5,
        ),
        "Vocal Chop" | "Telephone" => {
            let row = [
                (0., 36, 110),
                (0.5, 38, 100),
                (1., 38, 90),
                (1.5, 42, 112),
                (2.25, 41, 100),
                (3., 37, 104),
                (3.5, 39, 90),
                (4., 36, 110),
                (4.5, 38, 100),
                (4.75, 38, 90),
                (5., 38, 80),
                (5.5, 42, 112),
                (6.25, 41, 100),
                (7., 43, 110),
            ];
            (voice(1.), steps(&row, 0.42), 104., 8.5)
        }
        "Loop Pieces" | "Tight Break" | "Crate Break" => {
            let notes = (0..16).map(|i| {
                // The last bar goes its own way.
                let of = [0, 1, 2, 3, 4, 5, 6, 7, 0, 1, 1, 3, 2, 11, 14, 15][i];
                (i as f64 * 0.5, 0.42, 36 + of, 112)
            });
            (drum_loop(94., 1.6), notes.collect(), 94., 8.5)
        }
        "Whole Hits" | "Living Hits" => {
            // A roll that becomes louder.
            let notes = (0..24).map(|i| (f64::from(i) * 0.25, 0.2, 60, 60 + 2 * i as u8));
            (snares(4), notes.collect(), 112., 7.)
        }
        "Slow Pad" | "Gated Pad" | "Moving Start" | "Riser" => {
            let row: [(f64, &[u8]); 2] = [(0., &[48, 55, 63, 70]), (4., &[44, 56, 60, 67])];
            if preset == "Riser" {
                (strings(), chords(&[(0., &[48, 55, 60])], 8.), 120., 9.)
            } else {
                (strings(), chords(&row, 3.9), 100., 11.)
            }
        }
        _ => panic!("no piece for {preset}"),
    };
    Piece {
        samples,
        notes,
        bpm,
        beats,
    }
}

/// The filters of ITU-R BS.1770-4, for 48 kHz.
fn weighted(x: &[f32]) -> Vec<f64> {
    let filter = |x: Vec<f64>, [b0, b1, b2, a1, a2]: [f64; 5]| -> Vec<f64> {
        let [mut s1, mut s2] = [0.; 2];
        let next = |x: f64| {
            let y = b0 * x + s1;
            s1 = b1 * x - a1 * y + s2;
            s2 = b2 * x - a2 * y;
            y
        };
        x.into_iter().map(next).collect()
    };
    let shelf = [
        1.53512485958697,
        -2.69169618940638,
        1.19839281085285,
        -1.69065929318241,
        0.73248077421585,
    ];
    let high = [1., -2., 1., -1.99004745483398, 0.99007225036621];
    let x = x.iter().map(|x| f64::from(*x)).collect();
    filter(filter(x, shelf), high)
}

/// In LUFS, with both gates.
pub fn programme(sides: &Sides) -> f64 {
    let [l, r] = sides.each_ref().map(|side| weighted(side));
    let power = |from: usize| {
        let part = l[from..from + 19200].iter().chain(&r[from..from + 19200]);
        part.map(|x| x * x).sum::<f64>() / 19200.
    };
    let units = |power: f64| -0.691 + 10. * power.max(1e-20).log10();
    let mean = |x: &[f64]| x.iter().sum::<f64>() / x.len().max(1) as f64;
    let mut parts: Vec<_> = (0..=l.len() - 19200).step_by(4800).map(power).collect();
    parts.retain(|power| units(*power) > -70.);
    let least = units(mean(&parts)) - 10.;
    parts.retain(|power| units(*power) > least);
    units(mean(&parts))
}

/// In dBFS.
pub fn top(sides: &Sides) -> f64 {
    let most = sides
        .iter()
        .flatten()
        .fold(0f32, |most, x| most.max(x.abs()));
    db(most.into())
}
