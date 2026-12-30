//! Check instrument sound and note release.

use moss_audio_engine::{AudioProcessor, NoteEvent, NoteKind, Transport};
use moss_audio_engine::{AudioThreadGuard, CheckedAllocator, allocation_violations};
use moss_instruments::*;
use moss_project_model::{Sound, Zone, ZoneId};
use std::f64::consts::TAU;
use std::{sync::Arc, time::Instant};
#[global_allocator]
static ALLOCATOR: CheckedAllocator = CheckedAllocator;
const T: Transport = Transport {
    playing: true,
    bpm: 120.,
    position_beats: 0.,
    time_signature: (4, 4),
    bar_start_beats: 0.,
    bar: 0,
    position_samples: 0,
    continuous_samples: 0,
    loop_beats: None,
};
const RATE: f64 = 48000.;
fn on(offset: u32, key: u8) -> NoteEvent {
    NoteEvent {
        key,
        offset,
        kind: NoteKind::On { velocity: 1. },
    }
}
fn sound(id: u128, zone: Zone) -> Sound {
    Sound::new(ZoneId::from_raw(id), zone)
}
fn tone(hz: f64) -> Sample {
    let z = Zone::new(moss_project_model::FileHash([1; 32]), 48000);
    (
        sound(1, z),
        (0..48000)
            .flat_map(|i| [(TAU * hz * i as f64 / RATE).sin() as f32; 2])
            .collect(),
    )
}
fn run(p: &mut dyn AudioProcessor, n: usize, block: usize, events: &[NoteEvent]) -> Vec<f32> {
    render(p, n, block, events).0
}

fn render(
    p: &mut dyn AudioProcessor,
    n: usize,
    block: usize,
    events: &[NoteEvent],
) -> (Vec<f32>, Vec<f32>) {
    let mut result = vec![0.; n];
    let mut events = events.iter().copied().peekable();
    let now = Instant::now();
    let mut buffer = [on(0, 0); 512];
    let mut right = vec![0.; n];
    for (i, l) in result.chunks_mut(block).enumerate() {
        let start = i * block;
        let mut count = 0;
        while let Some(mut event) = events.next_if(|e| (e.offset as usize) < start + l.len()) {
            event.offset -= start as u32;
            buffer[count] = event;
            count += 1;
        }
        let r = &mut right[start..start + l.len()];
        let transport = Transport {
            position_beats: start as f64 * T.bpm / (60. * RATE),
            position_samples: start as i64,
            ..T
        };
        let _guard = AudioThreadGuard::enter();
        p.process(&transport, &buffer[..count], now, l, r);
        assert!(l.iter().chain(r.iter()).all(|v| v.is_finite()));
    }
    (result, right)
}
fn rms(x: &[f32]) -> f64 {
    (x.iter().map(|v| f64::from(*v).powi(2)).sum::<f64>() / x.len() as f64).sqrt()
}
fn pitch(x: &[f32]) -> f64 {
    let crossings: Vec<_> = x
        .windows(2)
        .enumerate()
        .filter(|(_, v)| v[0] < 0. && v[1] >= 0.)
        .map(|(i, v)| i as f64 + f64::from(v[0] / (v[0] - v[1])))
        .collect();
    RATE * (crossings.len() - 1) as f64 / (crossings.last().unwrap() - crossings[0])
}
#[test]
fn every_block_and_extreme_knobs_are_realtime_safe() {
    let before = allocation_violations();
    for kind in Instrument::ALL {
        let mut events = vec![on(3, 36), on(41, 42), on(210, 39), on(346, 45)];
        for (i, p) in kind.parameters().iter().enumerate() {
            assert!(p.id >= 2000);
            assert_eq!(kind.parameter(p.id), Some(p));
            for t in [0., 0.25, 0.5, 0.75, 1.] {
                let v = p.from_unit(t);
                assert!(
                    v.is_finite() && p.from_unit(p.to_unit(v)) == v
                        || (p.from_unit(p.to_unit(v)) - v).abs() < 1e-7
                );
            }
            events.push(NoteEvent {
                offset: 110 + i as u32,
                key: 0,
                kind: NoteKind::Parameter {
                    id: p.id.into(),
                    value: 1.,
                },
            });
        }
        events.sort_by_key(|e| e.offset);
        let (mut p, c) = create(kind, RATE, &[], vec![tone(440.)]);
        let reference = render(&mut *p, 670, 512, &events);
        assert!(rms(&reference.0) > 0.001);
        for block in 1..=512 {
            {
                let _guard = AudioThreadGuard::enter();
                p.silence();
            }
            for param in kind.parameters() {
                c.set(param.id, param.default)
            }
            assert!(
                reference == render(&mut *p, 670, block, &events),
                "{kind:?} {block}"
            );
        }
        for extreme in [f64::INFINITY, f64::NEG_INFINITY, f64::NAN] {
            p.silence();
            for param in kind.parameters() {
                c.set(param.id, extreme)
            }
            let hits: Vec<_> = (0..110).map(|k| on(k as u32, k)).collect();
            run(&mut *p, 1600, 111, &hits);
        }
    }
    assert_eq!(before, allocation_violations());
}
#[test]
fn a4_level_release_and_stealing() {
    for kind in [Instrument::Synth, Instrument::Sampler] {
        let key = if kind == Instrument::Synth { 69 } else { 60 };
        let knobs = [
            (2016, 3.),
            (2018, 0.),
            (2022, 0.),
            (2000, 3.),
            (2008, 100.),
            (2014, 0.),
            (2006, 0.),
            (2009, 100.),
            (2015, 1.),
        ];
        let (mut p, _) = create(kind, RATE, &knobs, vec![tone(440.)]);
        let mut off = on(20000, key);
        off.kind = NoteKind::Off;
        let x = run(&mut *p, 26000, 257, &[on(0, key), off]);
        assert!((1200. * (pitch(&x[..18000]) / 440.).log2()).abs() < 1.);
        assert!((rms(&x[..19200]) - std::f64::consts::FRAC_1_SQRT_2).abs() < 0.001);
        // The Synth falls along a straight line and the Sampler like a discharge.
        let half_way = match kind {
            Instrument::Synth => 0.354,
            _ => 0.0537,
        };
        assert!((rms(&x[22100..22700]) - half_way).abs() < 0.01);
        assert_eq!(rms(&x[24801..]), 0.);
        p.silence();
        let x = run(&mut *p, 450, 128, &[on(0, key), on(298, key)]);
        assert!((x[298] - x[297]).abs() < 0.07);
    }
}
#[test]
fn full_scale_sample_at_a_voice_steal_has_no_step() {
    let mut sample = tone(440.);
    sample.1 = vec![0.7; 96000].into();
    let (mut p, _) = create(Instrument::Sampler, RATE, &[(2015, 1.)], vec![sample]);
    let mut x = run(&mut *p, 600, 64, &[on(0, 60), on(300, 60)]);
    // The new note begins as its file does, so without a fade.
    x[300..].iter_mut().for_each(|x| *x -= 0.7);
    assert!(x[299..].windows(2).all(|w| (w[1] - w[0]).abs() < 0.03));
    assert!(x[540..].iter().all(|x| x.abs() < 1e-6));
}

#[test]
fn fifth_semitone_has_low_images() {
    let ratio = 2f64.powf(5. / 12.);
    for hz in [440., 4357., 7312., 9970.] {
        let (mut p, _) = create(Instrument::Sampler, RATE, &[], vec![tone(hz)]);
        let x = run(&mut *p, 30000, 512, &[on(0, 65)]);
        let error: Vec<_> = x
            .iter()
            .enumerate()
            .skip(50)
            .map(|(i, v)| v - (TAU * i as f64 * ratio * hz / RATE).sin() as f32)
            .collect();
        let residual = 20. * (rms(&error) / rms(&x)).log10();
        eprintln!("{hz} Hz, all residual {residual:.1} dB");
        assert!(residual < -70.);
    }
}
#[test]
fn loop_reverse_velocity_one_shot_and_release() {
    let mut z = Zone::new(moss_project_model::FileHash([0; 32]), 8);
    z.reverse = true;
    z.sustain = Some((1, 7));
    z.crossfade = 2;
    z.velocities = (110, 127);
    let data: Arc<[f32]> = (1..=8).flat_map(|i| [i as f32; 2]).collect();
    // A zone as 0.2.14 makes it: the loop is shorter by its fade.
    let mut event = on(0, 60);
    let (mut p, _) = create(
        Instrument::Sampler,
        RATE,
        &[],
        vec![(sound(1, z), data.clone())],
    );
    event.kind = NoteKind::On { velocity: 0.25 };
    assert_eq!(rms(&run(&mut *p, 10, 1, &[event])), 0.);
    let x = run(&mut *p, 10, 4, &[on(0, 60)]);
    // In the middle of the fade it is a little louder, because the two sides are not the same.
    assert!((4. ..4.01).contains(&x[6]));
    let whole = [&x[..6], &x[7..]].concat();
    assert_eq!(whole, [8., 7., 6., 5., 4., 3., 5., 4., 3.]);
    let (mut p, _) = create(
        Instrument::Sampler,
        RATE,
        &[(2040, 1.), (2009, 0.)],
        vec![(sound(1, z), data)],
    );
    let mut off = on(2, 60);
    off.kind = NoteKind::Off;
    let x = run(&mut *p, 260, 4, &[on(0, 60), off]);
    assert_eq!(x[..8], [8., 7., 6., 5., 4., 3., 2., 1.]);
    assert_eq!(rms(&x[248..]), 0.);
}

#[test]
fn drum_balance_spectrum_and_choke() {
    let mut levels = Vec::new();
    // Without Vary and without the room.
    let plain = [(2180, 0.), (2182, -60.)];
    for (key, name) in PADS {
        let (mut p, _) = create(Instrument::Drums, RATE, &plain, vec![]);
        let x = run(&mut *p, 48000, 512, &[on(0, key)]);
        let level = rms(&x[0..2400]);
        let brightness = rms(&x.windows(2).map(|w| w[1] - w[0]).collect::<Vec<_>>()) / rms(&x);
        eprintln!(
            "{name} {level:.4} high {brightness:.3} late {:.4}",
            rms(&x[24000..])
        );
        if key == 36 {
            assert!(brightness < 0.22);
            let hz = pitch(&x[10000..21000]);
            // The higher modes of the skin move it a little.
            assert!((1200. * (hz / 52.).log2()).abs() < 3., "{hz}");
        }
        if key == 42 {
            assert!(brightness > 0.9)
        }
        assert!(rms(&x[24000..]) < level * 0.55);
        levels.push(level);
    }
    assert!(levels.iter().all(|v| (0.025..0.6).contains(v)));
    let (mut p, _) = create(Instrument::Drums, RATE, &plain, vec![]);
    let x = run(&mut *p, 16000, 512, &[on(0, 46), on(1500, 42)]);
    assert!(rms(&x[12000..]) < 1e-5);
}

#[test]
#[ignore = "writes offline WAV examples"]
fn examples() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/instruments");
    std::fs::create_dir_all(&dir).unwrap();
    for kind in Instrument::ALL {
        for (index, name) in kind.presets().iter().enumerate() {
            let (mut p, _) = create(kind, RATE, &kind.preset(index).unwrap(), vec![tone(220.)]);
            let mut notes = Vec::new();
            for i in 0..16 {
                let t = i * 12000;
                if kind == Instrument::Drums {
                    notes.push(on(
                        t,
                        [
                            36, 42, 38, 46, 36, 44, 39, 42, 36, 42, 38, 54, 45, 41, 40, 49,
                        ][i as usize],
                    ));
                    if i % 4 == 0 {
                        notes.push(on(t, 42))
                    }
                } else if i % 2 == 0 {
                    let key = if index == 1 || index == 2 { 36 } else { 60 }
                        + [0, 7, 10, 14, 5, 9, 12, 7][i as usize / 2];
                    notes.push(on(t, key));
                    notes.push(NoteEvent {
                        key,
                        offset: t + 21100,
                        kind: NoteKind::Off,
                    });
                }
            }
            let (left, right) = render(&mut *p, 240000, 512, &notes);
            let x: Vec<_> = left
                .into_iter()
                .zip(right)
                .flat_map(|(l, r)| [l, r])
                .collect();
            assert!(rms(&x) > 0.001);
            moss_media_files::write_wav(
                dir.join(format!("{} - {name}.wav", kind.name())),
                &x,
                RATE,
                2,
                moss_media_files::Format::Pcm24,
            )
            .unwrap();
        }
    }
}

/// Compare the first 50 ms in three frequency bands, then scan 10 ms
/// windows for the last one above -40 dB relative to the loudest window.
#[test]
#[ignore = "writes an offline drum measurement table"]
fn measure_pads() {
    use std::fmt::Write;
    let mut table = String::from(
        "Pad,Key,Attack RMS dBFS,Peak dBFS,Decay ms,Below 250 Hz %,250 Hz to 4 kHz %,Above 4 kHz %\n",
    );
    for (key, name) in PADS {
        let (mut p, _) = create(Instrument::Drums, RATE, &[], vec![]);
        let (left, right) = render(&mut *p, 144000, 512, &[on(0, key)]);
        let samples: Vec<_> = left.iter().zip(right).map(|(l, r)| (l + r) * 0.5).collect();
        let peak = samples.iter().map(|v| v.abs()).fold(0f32, f32::max);
        let levels: Vec<_> = samples.chunks(480).map(rms).collect();
        let top = levels.iter().copied().fold(0f64, f64::max);
        let decay = (1 + levels.iter().rposition(|v| *v > top * 0.01).unwrap()) * 10;
        let attack = &samples[..2400];
        let mut bands = [0.; 3];
        for bin in 0..=1200 {
            let hz = bin as f64 * 20.;
            let coefficient = 2. * (TAU * hz / RATE).cos();
            let (mut a, mut b) = (0., 0.);
            for &v in attack {
                (a, b) = (f64::from(v) + coefficient * a - b, a);
            }
            let index = usize::from(hz >= 250.) + usize::from(hz >= 4000.);
            let weight = if bin == 0 || bin == 1200 { 0.5 } else { 1. };
            bands[index] += weight * (a * a + b * b - coefficient * a * b);
        }
        let sum = bands.iter().sum::<f64>();
        let [bass, mid, high] = bands.map(|v| 100. * v / sum);
        writeln!(
            table,
            "{name},{key},{:.2},{:.2},{decay},{bass:.2},{mid:.2},{high:.2}",
            20. * rms(attack).log10(),
            20. * peak.log10()
        )
        .unwrap();
    }
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/instruments");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("Drums.csv"), table).unwrap();
}

/// How many frames a note has left when all sound has to stop.
fn cut(kind: Instrument) -> usize {
    if kind == Instrument::Sampler { 240 } else { 0 }
}

#[test]
fn reset_releases_voices_but_silence_cuts_them() {
    let before = allocation_violations();
    for (kind, key) in [
        (Instrument::Drums, 49),
        (Instrument::Synth, 60),
        (Instrument::Sampler, 60),
    ] {
        let (mut p, _) = create(kind, RATE, &[], vec![tone(440.)]);
        run(&mut *p, 2400, 128, &[on(0, key)]);
        {
            let _guard = AudioThreadGuard::enter();
            p.reset();
        }
        assert!(rms(&run(&mut *p, 512, 128, &[])) > 0.001, "{kind:?}");
        p.silence();
        assert_eq!(rms(&run(&mut *p, 512, 128, &[])), 0.);
        let mute = NoteEvent {
            offset: 512,
            key: 0,
            kind: NoteKind::Control {
                controller: 120,
                value: 0.,
            },
        };
        let x = run(&mut *p, 1024, 128, &[on(0, key), mute]);
        assert_eq!(rms(&x[512 + cut(kind)..]), 0.);
    }
    assert_eq!(before, allocation_violations());
}

#[test]
fn classic_does_not_loop_a_released_one_shot() {
    for mode in [1., 2.] {
        let mut sample = tone(440.);
        sample.0.zone.sustain = Some((500, 1200));
        let (mut p, controls) = create(Instrument::Sampler, RATE, &[(2040, mode)], vec![sample]);
        let off = NoteEvent {
            offset: 100,
            key: 60,
            kind: NoteKind::Off,
        };
        assert!(rms(&run(&mut *p, 512, 128, &[on(0, 60), off])[200..]) > 0.1);
        controls.set(2040, 0.);
        let x = run(&mut *p, 50000, 128, &[]);
        assert_eq!(rms(&x[49000..]), 0.);
    }
}

#[test]
fn all_notes_off_is_key_up_even_with_the_pedal_and_wheels_held() {
    for (kind, mode) in [
        (Instrument::Synth, 0.),
        (Instrument::Sampler, 0.),
        (Instrument::Sampler, 1.),
        (Instrument::Sampler, 2.),
    ] {
        let control = |controller, value| NoteKind::Control { controller, value };
        let play = |release| {
            let (mut p, _) = create(kind, RATE, &[(2040, mode)], vec![tone(440.)]);
            let event = |offset, kind| NoteEvent {
                offset,
                key: 60,
                kind,
            };
            run(
                &mut *p,
                6000,
                127,
                &[
                    event(0, control(64, 1.)),
                    event(0, control(1, 0.7)),
                    event(0, NoteKind::PitchBend(0.4)),
                    on(0, 60),
                    event(600, release),
                    on(1200, 60),
                    event(1600, NoteKind::Off),
                    event(3400, control(64, 0.)),
                    event(5500, control(120, 0.)),
                ],
            )
        };
        let expected = play(NoteKind::Off);
        assert!(rms(&expected[700..1100]) > 0.001);
        assert!(play(control(123, 0.)) == expected, "{kind:?}, mode {mode}");
        assert_eq!(rms(&expected[5500 + cut(kind)..]), 0.);
    }
}

#[test]
fn sampler_panel_hears_only_the_chosen_layer() {
    for mode in [0., 1., 2.] {
        let make = |samples| create(Instrument::Sampler, RATE, &[(2040, mode)], samples);
        let mut low = tone(220.);
        low.0.id = ZoneId::from_raw(2);
        let (mut both, _) = make(vec![low, tone(440.)]);
        let (mut one, _) = make(vec![tone(440.)]);
        let expected = run(&mut *one, 4096, 128, &[on(0, 60)]);
        let layered = run(&mut *both, 4096, 128, &[on(0, 60)]);
        assert_ne!(layered, expected);
        let (mut player, playing) = preview(tone(440.), &[(2040, mode)]);
        let before = allocation_violations();
        let heard = run(&mut *player, 4096, 128, &[]);
        assert!(playing.load(std::sync::atomic::Ordering::Acquire));
        run(&mut *player, 48000, 128, &[]);
        assert!(!playing.load(std::sync::atomic::Ordering::Acquire));
        assert_eq!(allocation_violations(), before);
        assert!(heard == expected, "mode {mode} played another layer");
    }
}

#[test]
fn ordinary_sampler_notes_still_render_both_layers_sample_for_sample() {
    for mode in [0., 1., 2.] {
        let mut low = tone(220.);
        let mut high = tone(440.);
        low.0.id = ZoneId::from_raw(2);
        low.0.zone.pan = -1.;
        high.0.zone.pan = 1.;
        let events = [
            on(0, 60),
            on(512, 62),
            NoteEvent {
                offset: 980,
                key: 60,
                kind: NoteKind::Off,
            },
        ];
        let play = |samples, block| {
            let (mut player, _) = create(Instrument::Sampler, RATE, &[(2040, mode)], samples);
            render(&mut *player, 4096, block, &events)
        };
        let (l, r) = play(vec![low.clone(), high.clone()], 128);
        assert_eq!(l, play(vec![low], 37).0);
        assert_eq!(r, play(vec![high], 73).1);
    }
}

// These hashes must match on every platform. The render path uses fixed
// polynomials for sine, pitch and curved automation, including the sinc kernel.
// Loop wrap uses % (fmod on macOS), and drums use sqrt. Neither needs
// a platform-specific approximation to a transcendental function.
#[test]
fn instrument_samples_match_at_every_block_size() {
    use Instrument::*;
    use NoteKind::*;
    let event = |offset, key, kind| NoteEvent { offset, key, kind };
    let automate = |offset, id, value| event(offset, 0, Parameter { id, value });
    let control = |offset, controller, value| event(offset, 0, Control { controller, value });
    let notes = [
        automate(0, 2006, 0.217),
        event(3, 60, On { velocity: 0.38 }),
        automate(97, 2001, 0.623),
        control(173, 1, 0.71),
        event(253, 0, PitchBend(-0.37)),
        on(623, 67),
        control(750, 64, 1.),
        event(811, 67, Off),
        event(1279, 60, Off),
        automate(1340, 2009, 0.31),
        control(1793, 64, 0.),
        on(2145, 53),
        on(2145, 64),
        on(2718, 69),
        on(2718, 73),
    ];
    let drums = [
        on(0, 36),
        on(92, 46),
        on(710, 42),
        on(827, 38),
        on(1234, 46),
        on(1999, 44),
    ];
    let mut wrong = Vec::new();
    for (kind, preset, expected) in [
        (Synth, 0, [0x452dc40aed80eb81u64, 0xc3708d9c846bc205]),
        (Synth, 1, [0xe6e9ff54a4b62361u64, 0xf3c8d168770b37a5]),
        (Synth, 3, [0xec1167c1ed283d52u64, 0xabd17a0392c900eb]),
        (Drums, 0, [0x6dacc6b4b363f8d6u64, 0x50055740b7e01fab]),
        (Sampler, 0, [0x914e875c275fa3fdu64, 0xad97af886630c529]),
        (Sampler, 1, [0x604535feff3f78c7u64, 0x832f8a7029c29000]),
        (Sampler, 2, [0x2b3424dabc830928u64, 0x42c64d0ef8ad369e]),
    ] {
        let mut values = kind.preset(preset).unwrap();
        if kind == Synth && preset == 0 {
            values.push((2015, 2.)); // Steal both voices on the last chord.
        }
        let samples = if kind == Sampler {
            layers(preset == 2)
        } else {
            vec![]
        };
        for (rate, reference) in [44100., 48000.].into_iter().zip(expected) {
            for block in [1, 64, 512] {
                let (mut player, controls) = create(kind, rate, &values, samples.clone());
                let events = if kind == Drums {
                    &drums[..]
                } else {
                    &notes[..]
                };
                let mut hash = 0xcbf29ce484222325_u64;
                let mut start = 0;
                for (end, cutoff) in [
                    (3072, None),
                    (3085, Some(340.)),
                    (3106, Some(7400.)),
                    (3172, Some(7400.)),
                    (6144, Some(220.)),
                ] {
                    if let Some(value) = cutoff {
                        controls.set(2001, value);
                    }
                    let (left, right) = render(
                        &mut *player,
                        end - start,
                        block,
                        if start == 0 { events } else { &[] },
                    );
                    for sample in left.into_iter().zip(right).flat_map(|(l, r)| [l, r]) {
                        for b in sample.to_bits().to_le_bytes() {
                            hash = (hash ^ u64::from(b)).wrapping_mul(0x100000001b3);
                        }
                    }
                    start = end;
                }
                if hash != reference {
                    let case = format!("{kind:?} preset {preset} at {rate} Hz, block {block}");
                    wrong.push(format!("{case}: {hash:#x}"));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

fn layers(slice: bool) -> Vec<Sample> {
    let mut soft = Zone::new(moss_project_model::FileHash([1; 32]), 1536);
    soft.sustain = Some((173, 712));
    soft.crossfade = 93;
    soft.velocities = (1, 63);
    let mut loud = soft;
    loud.velocities = (64, 127);
    loud.reverse = true;
    loud.pan = 0.43;
    let data: Arc<[f32]> = (0..3072)
        .map(|i| ((i * 79 % 257) - 128) as f32 / 256.)
        .collect();
    if slice {
        soft.keys = (0, 63);
        loud.keys = (64, 127);
        soft.velocities = (1, 127);
        loud.velocities = (1, 127);
        loud.start = 712;
        loud.sustain = None;
        loud.crossfade = 0;
        loud.choke = 1;
        soft.choke = 1;
    }
    assert!(soft.valid() && loud.valid());
    vec![(sound(1, soft), data.clone()), (sound(2, loud), data)]
}
