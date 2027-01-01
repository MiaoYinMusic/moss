//! A song with all our own devices is the same file, bit for bit, on any number of threads.

mod player;

use moss_audio_engine::{
    AudioProcessor, Fade, MAX_SLOTS, NoteEvent, Plan, PlanClip, PlanNote, PlanParameter, PlanSend,
    PlanTrack, Tail, Tap, TrackKey, Transport, render_offline_with,
};
use moss_effects::Effect;
use moss_instruments::{Instrument, wave};
use moss_project_model::{
    Bpm, Curve, Editor, FileHash, MidiEffect, MidiScore, Motion, Performance, Person, PersonId,
    PlayNote, Sound, TICKS_PER_QUARTER as BEAT, TempoMap, Ticks, TrackKind, Zone, ZoneId,
};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering::Relaxed},
};
use std::thread::{self, ThreadId};
use std::time::{Duration, Instant};

const RATE: f64 = 16_000.;
const END: Ticks = 8 * BEAT;
/// Two of each instrument have the keys from 0. The others follow.
const AUDIO: TrackKey = 100;
const PAIRS: TrackKey = 101;
/// It plays the second pair of outputs of that one.
const SECOND: TrackKey = 200;
/// It gets all sends.
const ROOM: TrackKey = 201;
/// It gets the room and half of the tracks.
const GROUP: TrackKey = 202;

#[derive(Clone, Copy, Debug)]
enum Device {
    Instrument(Instrument, usize),
    Effect(Effect),
    Elsewhere,
    Pairs,
}

/// The last device of each strip. It leaves the sound alone, and waits before some of its blocks,
/// so that the strips are done in another order with each seed.
struct Pause {
    renderer: ThreadId,
    /// Whether another thread has ever played one of them.
    has_help: Arc<AtomicBool>,
    /// No pauses if it is 0.
    random: u64,
}

impl AudioProcessor for Pause {
    fn process(
        &mut self,
        _: &Transport,
        _: &[NoteEvent],
        _: Instant,
        _: &mut [f32],
        _: &mut [f32],
    ) {
        // Else a sound that dies away could end in other digits on a helper.
        #[cfg(target_arch = "aarch64")]
        assert_eq!(std::hint::black_box(f32::MIN_POSITIVE) * 0.5, 0.);
        if thread::current().id() != self.renderer {
            self.has_help.store(true, Relaxed);
        }
        self.random = self.random.wrapping_mul(0x5851_F42D_4C95_7F2D);
        let random = self.random >> 32;
        if self.random != 0 && random.is_multiple_of(43) {
            thread::sleep(Duration::from_micros(random % 301));
        }
    }
}

/// Like a plug-in in another process: it is done after it was asked a few times.
struct Elsewhere(u8);

impl AudioProcessor for Elsewhere {
    fn process(
        &mut self,
        _: &Transport,
        _: &[NoteEvent],
        _: Instant,
        _: &mut [f32],
        _: &mut [f32],
    ) {
        unreachable!("the engine uses begin and finish");
    }

    fn begin(&mut self, _: &Transport, _: &[NoteEvent], _: Instant, _: &[f32], _: &[f32]) -> bool {
        self.0 = 3;
        true
    }

    fn finish(&mut self, _: Instant, left: &mut [f32], _: &mut [f32]) -> bool {
        self.0 -= 1;
        if self.0 == 0 {
            left.iter_mut().for_each(|sample| *sample *= 0.75);
        }
        self.0 == 0
    }
}

/// Is silent, but its second pair of outputs gets quieter with each block.
struct Pairs(f32);

impl AudioProcessor for Pairs {
    fn process(
        &mut self,
        _: &Transport,
        _: &[NoteEvent],
        _: Instant,
        left: &mut [f32],
        right: &mut [f32],
    ) {
        left.fill(0.);
        right.fill(0.);
        self.0 *= 0.9;
    }

    fn output_pair(&self, _: u8, left: &mut [f32], right: &mut [f32]) {
        left.fill(self.0);
        right.fill(self.0 / 2.);
    }
}

fn processor(device: Device, sample: &Arc<[f32]>) -> Box<dyn AudioProcessor> {
    match device {
        Device::Elsewhere => Box::new(Elsewhere(0)),
        Device::Pairs => Box::new(Pairs(0.5)),
        Device::Effect(effect) => {
            let knobs: &[(u16, f64)] = match effect {
                Effect::Gain => &[(0, -4.), (2, 140.)],
                Effect::Eq => &[(302, 6.), (502, -5.)],
                Effect::Compressor => &[(0, -32.), (1, 6.), (6, 2.)],
                Effect::Reverb => &[(0, 0.), (2, 0.35), (3, 3.), (11, 35.)],
                Effect::Delay => &[(0, 0.), (2, 18.), (3, 22.), (4, 1.), (11, 30.)],
                Effect::Limiter => &[(0, 5.), (1, -5.)],
                Effect::Gate => &[(0, -18.), (3, 5.), (4, 30.), (5, 12.)],
            };
            moss_effects::create(effect, RATE, knobs).0
        }
        Device::Instrument(Instrument::WaveSynth, _) => {
            // Two oscillators, the filter and all effects. The first oscillator moves within its table.
            let mut knobs = vec![
                (4101, 2.),
                (4103, 6.),
                (4130, 1.),
                (4200, 1.),
                player::route("LFO 1", 4102, 50.),
                (6602, -26.),
            ];
            knobs.extend((6000..=6600).step_by(100).map(|id| (id, 1.)));
            moss_instruments::create(Instrument::WaveSynth, RATE, &knobs, vec![]).0
        }
        Device::Instrument(kind, patch) => {
            let mut zone = Zone::new(FileHash([0; 32]), (sample.len() / 2) as u64);
            zone.reverse = patch != 0;
            let samples = match kind {
                Instrument::Sampler => {
                    vec![(Sound::new(ZoneId::from_raw(1), zone), sample.clone())]
                }
                _ => vec![],
            };
            let knobs = kind.preset(patch).unwrap();
            moss_instruments::create(kind, RATE, &knobs, samples).0
        }
    }
}

/// What the notes become behind this effect.
fn score(effect: MidiEffect, notes: &[PlanNote]) -> Arc<MidiScore> {
    let mut editor = Editor::in_memory(Person {
        name: "Anna".into(),
        id: PersonId::from_raw(1),
        colour: None,
    });
    let kind = TrackKind::Instrument;
    let track = editor.add_track(kind, "MIDI", None).unwrap();
    let slot = editor.insert_midi_effect(track, effect, None).unwrap();
    let (knob, value) = match effect {
        MidiEffect::Arpeggiator => (3000, 3.),
        MidiEffect::Chord => (3012, 3.),
        MidiEffect::Transposer => (3020, 5.),
        MidiEffect::Velocity => (3030, 65.),
        MidiEffect::NoteRepeater => (3041, 7.),
        MidiEffect::Randomizer => (3050, 3.),
    };
    editor.turn_knobs(slot, &[(knob, Some(value))]).unwrap();
    let notes = notes.iter().map(|note| PlayNote {
        hold: Default::default(),
        start: note.start,
        end: note.end,
        key: note.key,
        velocity: (127. * note.velocity).round() as u8,
    });
    let music = Performance {
        notes: notes.collect(),
        ..Default::default()
    };
    let chain = editor.project().midi_chain(track).unwrap();
    Arc::new(chain.score(&music, [END]))
}

fn curve(motion: Motion, a: f64, b: f64, c: f64) -> Option<Curve> {
    Curve::new(motion, [(0, a), (BEAT / 3, b), (5 * BEAT, c)])
}

struct Song {
    plan: Plan,
    devices: Vec<(TrackKey, usize, Device)>,
    sample: Arc<[f32]>,
}

fn song() -> Song {
    let mut devices = Vec::new();
    let mut tracks = Vec::new();
    let mut midi = MidiEffect::ALL.into_iter();
    for kind in Instrument::ALL {
        for patch in 0..2 {
            let key = tracks.len() as TrackKey;
            let is_one_shot = kind == Instrument::Drums;
            let keys = match kind {
                Instrument::Drums => [36, 38],
                Instrument::Sampler => [60, 64],
                _ => [48 + key as u8, 55 + key as u8],
            };
            let notes = PlanNote::sorted((0..4).flat_map(|i| {
                keys.map(|key| PlanNote {
                    start: i * 2 * BEAT,
                    end: i * 2 * BEAT + 3 * BEAT / 4,
                    key,
                    velocity: (75 + 10 * i) as f32 / 127.,
                })
            }));
            let effect = if is_one_shot { None } else { midi.next() };
            let send = PlanSend {
                to: ROOM,
                gain: 0.35,
                curve: None,
                tap: [Tap::PreFader, Tap::PostFader, Tap::PostPan][patch + key as usize % 2],
                is_off: false,
            };
            devices.push((key, 0, Device::Instrument(kind, patch)));
            tracks.push(PlanTrack {
                key,
                midi_fx: effect.map(|effect| score(effect, &notes)),
                notes,
                is_instrument: true,
                is_one_shot,
                gain: 0.52,
                pan: (key as f32 - 4.) * 0.1,
                sends: [send].into(),
                output: key.is_multiple_of(2).then_some(GROUP),
                ..Default::default()
            });
        }
    }
    assert!(midi.next().is_none());
    // Two of each effect, too, on neighbours.
    for (i, &effect) in Effect::ALL.iter().enumerate() {
        for slot in [1, 2] {
            let track = &mut tracks[i + slot - 1];
            devices.push((track.key, slot, Device::Effect(effect)));
            if matches!(effect, Effect::Compressor | Effect::Gate) {
                track.side_chains[slot] = Some(AUDIO);
            }
        }
    }
    // The first of these stands between two effects, and the second is the last one.
    devices.push((1, 3, Device::Elsewhere));
    devices.push((1, 4, Device::Effect(Effect::Eq)));
    devices.push((2, 3, Device::Elsewhere));
    devices.push((PAIRS, 0, Device::Pairs));
    devices.push((SECOND, 1, Device::Effect(Effect::Delay)));
    devices.push((ROOM, 1, Device::Effect(Effect::Reverb)));
    devices.push((GROUP, 1, Device::Effect(Effect::Compressor)));

    let tone = |frame: usize, period: usize| (frame % period) as f32 / period as f32 - 0.5;
    let sound = |frames| (0..frames).flat_map(|i| [tone(i, 81), tone(i, 117)]);
    let sample: Arc<[f32]> = sound(8_000).collect();
    let clip = |start, reversed| PlanClip {
        start,
        end: start + BEAT,
        reversed,
        samples: sample.clone(),
        gain: 0.9,
        first_frame: if reversed { 8_000 } else { 0 },
        fade_in: Fade::over(91),
        fade_out: Fade::over(257),
    };
    let strip = |key, output| PlanTrack {
        key,
        output,
        ..Default::default()
    };
    tracks.extend([
        PlanTrack {
            clips: [clip(0, false), clip(5 * BEAT, true)].into(),
            ..strip(AUDIO, None)
        },
        PlanTrack {
            is_instrument: true,
            ..strip(PAIRS, None)
        },
        PlanTrack {
            input: Some((PAIRS, 1)),
            ..strip(SECOND, None)
        },
        strip(ROOM, Some(GROUP)),
        strip(GROUP, None),
    ]);

    let knob = |slot, parameter, curve: Option<Curve>| PlanParameter {
        slot,
        parameter,
        curve: curve.unwrap(),
    };
    let first = &mut tracks[0];
    first.automation.volume = curve(Motion::Fader, -8., -3., -12.);
    first.automation.pan = curve(Motion::Straight, -0.8, 0.6, 0.);
    first.automation.parameters = [
        knob(0, 2007, curve(Motion::Straight, 0.25, 0.8, 0.4)),
        knob(1, 0, curve(Motion::Straight, 0.4, 0.58, 0.5)),
    ]
    .into();
    let mut send = first.sends[0].clone();
    send.curve = curve(Motion::Fader, -10., -5., -16.);
    first.sends = [send].into();
    tracks[3].automation.mute = curve(Motion::Step, 0., 1., 0.);
    // The Wave Synth goes through three tables, which have to be there.
    let table = Instrument::WaveSynth.parameter(4101).unwrap();
    let [a, b, c] = [2., 4., 3.].map(|value| {
        wave::prepare(table.id, value);
        table.to_unit(value)
    });
    let tables = knob(0, table.id.into(), curve(Motion::Straight, a, b, c));
    tracks[6].automation.parameters = [tables].into();

    let bpm = |value| Bpm::new(value).unwrap();
    let plan = Plan {
        tempo: TempoMap::new(bpm(300.), [(4 * BEAT, bpm(260.), Some(0.))]),
        tracks,
        ..Default::default()
    };
    Song {
        plan,
        devices,
        sample,
    }
}

impl Song {
    /// Up to `end`, without the device in one slot. Returns whether helpers have played a part
    /// of it, too.
    fn bounce(
        &self,
        end: Ticks,
        helpers: usize,
        seed: u64,
        without: Option<(TrackKey, usize)>,
    ) -> (Vec<f32>, bool) {
        let has_help = Arc::new(AtomicBool::new(false));
        let devices = self.devices.iter();
        let devices = devices
            .filter(|(key, slot, _)| without != Some((*key, *slot)))
            .map(|&(key, slot, device)| (key, slot, processor(device, &self.sample)));
        let pauses = self.plan.tracks.iter().map(|track| {
            let pause: Box<dyn AudioProcessor> = Box::new(Pause {
                renderer: thread::current().id(),
                has_help: has_help.clone(),
                random: seed * (track.key as u64 + 1),
            });
            (track.key, MAX_SLOTS - 1, pause)
        });
        let (devices, tail) = (devices.chain(pauses).collect(), Tail::Stopped);
        let sound =
            render_offline_with(&self.plan, devices, 0..end, tail, helpers, RATE, |_| true)
                .unwrap();
        (sound.samples, has_help.load(Relaxed))
    }
}

/// The first frame that is not the same, bit for bit.
fn difference(a: &[f32], b: &[f32]) -> Option<usize> {
    let first = a
        .iter()
        .zip(b)
        .position(|(a, b)| a.to_bits() != b.to_bits());
    first.map(|sample| sample / 2)
}

#[test]
fn a_bounce_is_the_same_with_any_number_of_threads() {
    let song = song();
    let (expected, has_help) = song.bounce(END, 0, 0, None);
    assert!(!has_help);
    assert!(expected.iter().any(|sample| sample.abs() > 0.01));
    for seed in 0..3 {
        for helpers in [1, 3, 7] {
            let (sound, has_help) = song.bounce(END, helpers, seed, None);
            let what = format!("{helpers} helpers, seed {seed}");
            assert!(has_help || seed == 0, "{what}");
            assert_eq!(sound.len(), expected.len(), "{what}");
            assert_eq!(difference(&expected, &sound), None, "{what}");
        }
    }
}

/// If a device did nothing, the test above would say nothing about it.
#[test]
fn every_device_of_the_song_is_heard() {
    let mut song = song();
    let (whole, _) = song.bounce(BEAT, 0, 0, None);
    for &(key, slot, device) in &song.devices {
        let (without, _) = song.bounce(BEAT, 0, 0, Some((key, slot)));
        assert!(difference(&whole, &without).is_some(), "{key} {device:?}");
    }
    for i in 0..song.plan.tracks.len() {
        if let Some(effect) = song.plan.tracks[i].midi_fx.take() {
            let (without, _) = song.bounce(BEAT, 0, 0, None);
            assert!(difference(&whole, &without).is_some(), "{i}");
            song.plan.tracks[i].midi_fx = Some(effect);
        }
    }
}
