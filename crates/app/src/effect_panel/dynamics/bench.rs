//! A device that nobody hears, for the tests and the pictures of the windows. It works as in a
//! song, and a window asks it as it asks a session.

use super::*;
use moss_audio_engine::{AudioProcessor, Transport};
use moss_effects::Controls;
use std::time::{Duration, Instant};

pub(in crate::effect_panel) const RATE: f64 = 48_000.;
const BPM: f64 = 120.;

/// The two sides of a sound at a frame of the song.
pub(in crate::effect_panel) type Sound = dyn Fn(i64) -> [f32; 2];

pub(in crate::effect_panel) struct Bench {
    effect: Effect,
    device: Box<dyn AudioProcessor>,
    pub controls: Controls,
    pub bars: Bars,
    /// The frame of the song that comes next.
    pub at: i64,
    is_playing: bool,
    /// The transport moves, and the device is not told yet that the song plays.
    counts_in: bool,
    /// Its own clock, which goes as fast as it plays. It begins a minute ahead, because a window
    /// can have heard other news with the real time before.
    now: Instant,
}

impl Bench {
    pub fn new(effect: Effect, values: &BTreeMap<u16, f64>) -> Self {
        let values: Vec<_> = values.iter().map(|(&id, &value)| (id, value)).collect();
        let (device, controls) = moss_effects::create(effect, RATE, &values);
        Self {
            effect,
            device,
            controls,
            bars: Bars::default(),
            at: 0,
            is_playing: false,
            counts_in: false,
            now: Instant::now() + Duration::from_secs(60),
        }
    }

    /// The song goes on for so many frames. Gives what comes out.
    pub fn play(&mut self, frames: usize, sound: &Sound, key: Option<&Sound>) -> Vec<[f32; 2]> {
        self.is_playing = true;
        self.hear(frames, sound, key)
    }

    /// The song stands, and somebody plays this.
    pub fn stand(&mut self, frames: usize, sound: &Sound) {
        self.is_playing = false;
        self.hear(frames, sound, None);
    }

    /// Bars are counted before a recording, and somebody plays this already.
    #[cfg(test)]
    pub fn count_in(&mut self, frames: usize, sound: &Sound) {
        self.stand(frames, sound);
        self.counts_in = true;
    }

    fn hear(&mut self, frames: usize, sound: &Sound, key: Option<&Sound>) -> Vec<[f32; 2]> {
        self.counts_in = false;
        let mut out = Vec::with_capacity(frames);
        while out.len() < frames {
            let block = (frames - out.len()).min(480);
            let sides = |sound: &Sound| -> (Vec<f32>, Vec<f32>) {
                (0..block as i64).map(|n| sound(self.at + n).into()).unzip()
            };
            let (mut left, mut right) = sides(sound);
            if let Some((left, right)) = key.map(sides) {
                self.device.side_chain(&left, &right);
            }
            let beat = self.beat();
            let transport = Transport {
                playing: self.is_playing,
                bpm: BPM,
                position_beats: beat,
                time_signature: (4, 4),
                bar_start_beats: (beat / 4.).floor() * 4.,
                bar: (beat / 4.) as i32,
                position_samples: self.at,
                continuous_samples: 0,
                loop_beats: None,
            };
            let now = Instant::now();
            (self.device).process(&transport, &[], now, &mut left, &mut right);
            if self.is_playing {
                self.at += block as i64;
            }
            self.now += Duration::from_secs_f64(block as f64 / RATE);
            out.extend(left.into_iter().zip(right).map(|(l, r)| [l, r]));
        }
        out
    }

    /// The song goes on for so many quarters, and the window of `slot` hears it, picture by picture.
    pub fn show(
        &mut self,
        quarters: f64,
        (sound, key): (&Sound, Option<&Sound>),
        slot: u128,
        panels: &mut Panels,
        cx: &mut App,
    ) {
        let end = self.at + (quarters * 60. / BPM * RATE) as i64;
        while self.at < end {
            let picture = (RATE / 30.) as i64;
            self.play(picture.min(end - self.at) as usize, sound, key);
            self.tell(|news| panels.hear(slot, news, cx));
        }
    }

    /// What the engine does with a bypassed device.
    #[cfg(test)]
    pub fn silence(&mut self) {
        self.device.silence();
    }

    /// Time goes on, and the device is not asked for a sound.
    #[cfg(test)]
    pub fn wait(&mut self, time: Duration) {
        self.now += time;
    }

    fn beat(&self) -> f64 {
        self.at as f64 / RATE * BPM / 60.
    }

    /// What a window hears of it now.
    pub fn tell<R>(&self, hear: impl FnOnce(&News) -> R) -> R {
        let knobs = self.effect.parameters().iter();
        let heard = knobs.map(|p| (p.id, self.controls.get(p.id))).collect();
        hear(&News {
            meters: self.controls.meters(),
            song: Song {
                beat: self.beat(),
                bpm: BPM,
                rate: RATE,
                is_playing: self.is_playing || self.counts_in,
            },
            now: self.now,
            ask: self,
            ..News::quiet(&heard)
        })
    }
}

impl Ask for Bench {
    fn slices(&self, seen: &mut u64) -> Vec<(Option<f64>, EffectSlice)> {
        let mut slices = vec![EffectSlice::default(); 1023];
        let known = self.controls.history_begins().max(*seen);
        let count = self.controls.since(known, &mut slices);
        slices.truncate((count - known) as usize);
        *seen = count;
        let quarters = |at: i64| at as f64 / RATE * BPM / 60.;
        let placed = |slice: EffectSlice| (slice.at.map(quarters), slice);
        slices.into_iter().map(placed).collect()
    }

    fn output(&self, into: &mut [f32]) -> usize {
        self.controls.recent(into)
    }

    fn input(&self, into: &mut [f32]) -> usize {
        self.controls.recent_input(into)
    }

    fn pair(&self, left: &mut [f32], right: &mut [f32]) -> usize {
        self.controls.recent_pair(left, right)
    }

    fn bands(&self) -> Option<[(f32, f32); 8]> {
        Some(self.controls.bands())
    }

    fn latency(&self) -> u32 {
        self.controls.latency()
    }

    fn loudness(&self) -> Option<moss_effects::Loudness> {
        self.controls.loudness()
    }

    fn bars(&self) -> &Bars {
        &self.bars
    }
}

/// Bars that all have this signature.
#[cfg(test)]
pub(in crate::effect_panel) fn bars_of(beats: u8, unit: u8) -> Bars {
    let signature = moss_project_model::TimeSignature::new(beats, unit).expect("a signature");
    let mut editor = moss_project_model::Editor::in_memory(moss_project_model::Person {
        id: moss_project_model::PersonId::from_raw(1),
        name: "Anna".into(),
        colour: None,
    });
    let set = editor.set_signature(0, Some(signature));
    set.expect("a new song takes a signature");
    editor.project().bars().clone()
}

/// A hit that begins at this level and falls by so many dB in a second.
fn fall(since: f64, level: f64, speed: f64) -> f64 {
    10_f64.powf((level - speed * since) / 20.)
}

/// How many seconds ago the last of these hits was, each with its beat in two bars and its level.
fn last(hits: &[(f64, f64)], beat: f64) -> (f64, f64) {
    let ago = |&(at, level): &(f64, f64)| ((beat - at).rem_euclid(8.) * 60. / BPM, level);
    let all = hits.iter().map(ago);
    all.min_by(|a, b| a.0.total_cmp(&b.0)).expect("a hit")
}

pub(super) fn noise(n: i64, side: i64) -> f64 {
    let mixed = (n * 2 + side).wrapping_mul(0x5851_f42d_4c95_7f2d);
    let mixed = (mixed ^ (mixed >> 29)).wrapping_mul(0x2545_f491_4f6c_dd1d);
    (mixed >> 32) as f64 / f64::from(i32::MAX)
}

fn beat_of(frame: i64) -> f64 {
    (frame as f64 / RATE * BPM / 60.).rem_euclid(8.)
}

/// The kick of [`drums`].
pub(in crate::effect_panel) fn kick(frame: i64) -> [f32; 2] {
    const HITS: [(f64, f64); 7] = [
        (0., -7.),
        (1.5, -11.),
        (2.5, -8.),
        (4., -7.),
        (5.5, -10.),
        (6.5, -8.),
        (7.25, -13.),
    ];
    let (since, level) = last(&HITS, beat_of(frame));
    // From 190 down to 55 Hz.
    let turns = 55. * since + 135. * 0.03 * (1. - (-since / 0.03).exp());
    let phase = std::f64::consts::TAU * turns;
    let gain = fall(since, level, 105.);
    // The sides are a quarter of a wave apart, so their peak falls without a ripple.
    [phase.sin(), phase.cos()].map(|x| (x * gain) as f32)
}

/// Two bars of drums at 120 BPM, again and again.
pub(in crate::effect_panel) fn drums(frame: i64) -> [f32; 2] {
    let beat = beat_of(frame);
    let snare = last(&[(1., -8.), (3., -6.5), (5., -8.), (7., -5.5)], beat);
    let snare = fall(snare.0, snare.1, 88.);
    let since = beat.rem_euclid(0.5) * 60. / BPM;
    let is_off_beat = beat.rem_euclid(1.) >= 0.5;
    let hat = fall(since, if is_off_beat { -21. } else { -25. }, 190.);
    let room = 10_f64.powf(-50. / 20.);
    let kick = kick(frame);
    std::array::from_fn(|side| {
        let hiss = noise(frame, side as i64);
        let bright = hiss - noise(frame - 1, side as i64);
        let sound = (snare.max(room)) * hiss + 0.5 * hat * bright;
        (f64::from(kick[side]) + sound).clamp(-1., 1.) as f32
    })
}

/// A drum mix whose quieter stretches have a pad under them.
#[cfg(feature = "capture")]
pub(in crate::effect_panel) fn mix(frame: i64) -> [f32; 2] {
    const HITS: [(f64, f64); 16] = [
        (0., -2.6),
        (0.5, -10.),
        (1., -3.2),
        (1.5, -6.),
        (2., -8.5),
        (2.5, -4.2),
        (3., -2.1),
        (3.5, -11.),
        (4., -2.8),
        (4.5, -7.),
        (5., -3.2),
        (5.5, -10.),
        (6., -4.8),
        (6.5, -3.8),
        (7., -2.4),
        (7.5, -8.),
    ];
    let (since, level) = last(&HITS, beat_of(frame));
    let time = frame as f64 / RATE;
    let drum = 190. * since + 2. * (1. - (-since * 48.).exp());
    // The sides are a quarter of a wave apart, and no wave is longer than a slice, so the line of
    // the peaks has no ripple.
    let tone = |turns: f64, gain: f64| {
        let (sin, cos) = (std::f64::consts::TAU * turns).sin_cos();
        [sin * gain, cos * gain]
    };
    let parts = [
        tone(drum, fall(since, level - 1.5, 61.)),
        tone(440. * time, 0.06),
        tone(660. * time, 0.03),
    ];
    let room = fall(since, level - 26., 44.);
    std::array::from_fn(|side| {
        let sound = parts.iter().map(|part| part[side]).sum::<f64>();
        (sound + room * noise(frame, side as i64)) as f32
    })
}

/// Snare on two and four, with ghost notes and hats in the same room.
pub(super) fn snare(frame: i64) -> [f32; 2] {
    let beat = beat_of(frame);
    let main = last(&[(1., -8.), (3., -7.), (5., -8.), (7., -7.)], beat);
    let ghost = last(&[(0.5, -28.), (2.5, -30.), (4.5, -28.), (6.5, -30.)], beat);
    let snare = fall(main.0, main.1, 105.).max(fall(ghost.0, ghost.1, 155.));
    let hat = fall(beat.rem_euclid(0.5) * 60. / BPM, -32., 180.);
    let room = 10_f64.powf(-58. / 20.);
    std::array::from_fn(|side| {
        let hiss = noise(frame, side as i64);
        let bright = hiss - noise(frame - 1, side as i64);
        (snare.max(room) * hiss + 0.5 * hat * bright) as f32
    })
}

/// A bass under the kick, with a note on each beat.
pub(super) fn bass(frame: i64) -> [f32; 2] {
    let beat = beat_of(frame);
    let hertz = [55., 55., 65.4, 49.][beat as usize % 4];
    let ago = beat.fract() * 60. / BPM;
    let phase = std::f64::consts::TAU * hertz * ago;
    let gain = fall(ago, -8., 12.);
    [phase.sin(), phase.cos()].map(|x| (gain * x) as f32)
}

/// A factory preset on a track, with some of its numbers changed.
#[cfg(feature = "capture")]
pub(super) fn preset(
    mut data: PanelData,
    (name, track): (&str, &str),
    changes: &[(u16, f64)],
) -> PanelData {
    let mut presets = data.effect.presets().iter();
    let preset = presets.find(|preset| preset.name == name);
    data.sound = preset.and_then(|p| p.to_sound().ok()).expect("a preset");
    data.sound.knobs.extend(changes.iter().copied());
    data.values = data.sound.knobs.clone();
    data.track = track.into();
    data
}

/// A hand takes hold of the place that `at` finds in the window.
#[cfg(feature = "capture")]
pub(super) fn press(
    panels: &Entity<Panels>,
    at: impl FnOnce(&Panel, &Window, &App) -> Pos,
    w: &mut Window,
    cx: &mut App,
) {
    let floating = panels.read(cx).get(1).expect("the window");
    let origin = floating.origin.expect("the window has been placed");
    let press = MouseDownEvent {
        position: origin + at(floating.panel.read(cx), w, cx),
        button: MouseButton::Left,
        click_count: 1,
        ..MouseDownEvent::default()
    };
    w.dispatch_event(gpui::PlatformInput::MouseDown(press), cx);
}

/// Two bars of a singer who comes near and goes away again.
#[cfg(feature = "capture")]
pub(in crate::effect_panel) fn voice(frame: i64) -> [f32; 2] {
    const WORDS: [(f64, f64, f64, f64); 9] = [
        (0., 0.45, -20., 220.),
        (0.5, 0.45, -14., 247.),
        (1., 1.3, -8., 294.),
        (2.5, 0.4, -17., 247.),
        (3., 0.8, -12., 220.),
        (4., 0.45, -23., 196.),
        (4.5, 0.45, -15., 220.),
        (5., 1.6, -6., 330.),
        (7., 0.8, -16., 294.),
    ];
    let beat = beat_of(frame);
    let breath = noise(frame, 0) * 10_f64.powf(-54. / 20.);
    let word = |&(at, length, level, hertz): &(f64, f64, f64, f64)| {
        let since = beat - at;
        if !(0. ..length + 0.3).contains(&since) {
            return [0.; 2];
        }
        let swell = (since / 0.12).min(1.) * (1. - (since - length).max(0.) / 0.3);
        let gain = 10_f64.powf(level / 20.) * swell * (1. - 0.25 * (since * 9.).sin().abs());
        let turn = std::f64::consts::TAU * hertz * frame as f64 / RATE;
        [turn.sin(), turn.cos()].map(|x| x * gain)
    };
    let words = WORDS.iter().map(word);
    let all = words.fold([breath; 2], |sum, x| [sum[0] + x[0], sum[1] + x[1]]);
    all.map(|x| x as f32)
}

/// Two plucked sounds with a common middle and a little more level on the left.
#[cfg(feature = "capture")]
pub(super) fn guitars(frame: i64) -> [f32; 2] {
    const PARTIALS: [f64; 12] = [6., 3., 9., 4., 18., 25., 35., 49., 68., 95., 129., 181.];
    const PERIOD: usize = 2048;
    static BLOCK: std::sync::OnceLock<[[f32; 2]; PERIOD]> = std::sync::OnceLock::new();
    let block = BLOCK.get_or_init(|| {
        let samples: [[f64; 2]; PERIOD] = std::array::from_fn(|frame| {
            let turn = std::f64::consts::TAU * frame as f64 / PERIOD as f64;
            let mut pair = [0.; 2];
            for (i, partial) in PARTIALS.into_iter().enumerate() {
                let phase = (i * i) as f64 * 1.7;
                let amplitude = 0.91_f64.powi((i / 2) as i32);
                pair[i % 2] += amplitude * (turn * partial + phase).sin();
            }
            let [mid, side] = pair;
            let side = 0.464 * side;
            [mid - side, mid + side]
        });
        let most = samples.iter().fold([0_f64; 2], |[l, r], &[a, b]| {
            [l.max(a.abs()), r.max(b.abs())]
        });
        let gain = fall(0., -1.8, 0.);
        let trim = [gain / most[0], 0.94 * gain / most[1]];
        samples.map(|[l, r]| [(l * trim[0]) as f32, (r * trim[1]) as f32])
    });
    block[frame.rem_euclid(PERIOD as i64) as usize]
}
