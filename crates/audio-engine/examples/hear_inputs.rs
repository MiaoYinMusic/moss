//! Opens an audio input as the app does, and says which tone arrives in each channel. For the
//! virtual interface of scripts/virtual-interface, whose channels have a tone of their own.

#[cfg(target_os = "macos")]
fn main() -> std::process::ExitCode {
    macos::run().into()
}

#[cfg(not(target_os = "macos"))]
fn main() -> std::process::ExitCode {
    eprintln!("hear_inputs opens virtual audio inputs on macOS.");
    std::process::ExitCode::from(2)
}

#[cfg(any(target_os = "macos", test))]
mod tones {
    const TONES: usize = 64;
    const SILENCE_PEAK: f32 = 0.000_031_622_776;
    /// At 192 kHz a silent buffer of 32 frames takes only 0.0017 of a tenth of a second, and one that
    /// is missing near its edge even less.
    const RIGHT_SHARE: f64 = 0.999_999;

    pub fn frequency(channel: usize) -> usize {
        401 + 50 * channel
    }

    #[derive(Debug, PartialEq, Eq)]
    pub enum Verdict {
        Right,
        /// Its own tone, but parts of it are missing.
        Torn,
        Silent,
        Wrong,
        NotOpened,
    }

    #[cfg(target_os = "macos")]
    impl Verdict {
        pub fn label(&self) -> &'static str {
            match self {
                Self::Right => "right",
                Self::Torn => "torn",
                Self::Silent => "silent",
                Self::Wrong => "wrong",
                Self::NotOpened => "not opened",
            }
        }
    }

    #[derive(Debug)]
    pub struct Reading {
        pub peak: Option<f32>,
        /// Which tone it is, and its share of the energy as one unbroken wave.
        pub tone: Option<(usize, f64)>,
        /// In how many tenths of a second it is broken.
        pub tears: usize,
        pub verdict: Verdict,
    }

    fn goertzel(samples: &[f32], angle: f64) -> f64 {
        let (sin, cos) = angle.sin_cos();
        let coefficient = 2.0 * cos;
        let (mut previous, mut older) = (0.0, 0.0);
        for &sample in samples {
            let next = f64::from(sample) + coefficient * previous - older;
            (previous, older) = (next, previous);
        }
        let real = previous - cos * older;
        let imag = sin * older;

        // In a partial second the sine and cosine need not be orthogonal.
        let length = samples.len() as f64;
        let sum = (length * angle).sin() / sin;
        let (sin_sum, cos_sum) = ((length - 1.0) * angle).sin_cos();
        let cc = (length + sum * cos_sum) * 0.5;
        let ss = (length - sum * cos_sum) * 0.5;
        let cs = sum * sin_sum * 0.5;
        (ss * real * real + cc * imag * imag - 2.0 * cs * real * imag) / (cc * ss - cs * cs)
    }

    fn share(samples: &[f32], channel: usize, rate: f64) -> f64 {
        let energy: f64 = (samples.iter())
            .map(|&sample| f64::from(sample).powi(2))
            .sum();
        let angle = std::f64::consts::TAU * frequency(channel) as f64 / rate;
        if samples.len() < 2 || energy == 0.0 {
            return 0.0;
        }
        (goertzel(samples, angle) / energy).clamp(0.0, 1.0)
    }

    fn strongest(samples: &[f32], rate: f64) -> (usize, f64) {
        (0..TONES)
            .map(|channel| (channel, share(samples, channel, rate)))
            .max_by(|(_, a), (_, b)| a.total_cmp(b))
            .unwrap()
    }

    /// The tone of most tenths of a second. A lost buffer turns the phase, so in the sum of all
    /// of them the tone can cancel itself out.
    fn tone(samples: &[f32], rate: f64) -> (usize, f64, usize) {
        let tenth = ((rate / 10.0) as usize).min(samples.len()).max(1);
        let heard: Vec<_> = (samples.chunks_exact(tenth))
            .map(|part| strongest(part, rate))
            .collect();
        let mut votes = [0; TONES];
        for (channel, share) in &heard {
            votes[*channel] += usize::from(*share >= RIGHT_SHARE);
        }
        let channel = (0..TONES).max_by_key(|&channel| votes[channel]).unwrap();
        let whole = (heard.iter())
            .filter(|(other, share)| *other == channel && *share >= RIGHT_SHARE)
            .count();
        (channel, share(samples, channel, rate), heard.len() - whole)
    }

    pub fn measure(samples: Option<&[f32]>, channel: usize, rate: f64, window: usize) -> Reading {
        let Some(samples) = samples else {
            return Reading {
                peak: None,
                tone: None,
                tears: 0,
                verdict: Verdict::NotOpened,
            };
        };
        if samples.iter().any(|sample| !sample.is_finite()) {
            return Reading {
                peak: None,
                tone: None,
                tears: 0,
                verdict: Verdict::Wrong,
            };
        }
        let peak = samples
            .iter()
            .fold(0.0_f32, |peak, sample| peak.max(sample.abs()));
        let length = if window == 0 {
            samples.len()
        } else {
            window.min(samples.len())
        };
        let is_silent = peak < SILENCE_PEAK;
        let (heard, share, tears) = match is_silent {
            true => (channel, 0.0, 0),
            false => tone(&samples[..length], rate),
        };
        let tenths = (length as f64 / rate * 10.0).round() as usize;
        let verdict = match heard == channel {
            _ if is_silent => Verdict::Silent,
            true if share >= RIGHT_SHARE && tears == 0 => Verdict::Right,
            // Noise is broken everywhere.
            true if tears * 2 <= tenths => Verdict::Torn,
            _ => Verdict::Wrong,
        };
        Reading {
            peak: Some(peak),
            tone: (!is_silent).then_some((heard, share)),
            tears,
            verdict,
        }
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use std::thread::sleep;
    use std::time::Duration;

    use moss_audio_engine::{
        Engine, EngineOptions, Plan, Take, TakeHandle, input_devices, now_nanos,
    };
    use moss_project_model::InputChannels;

    use super::tones::{Verdict, frequency, measure};

    const POLL: Duration = Duration::from_micros(250);
    const WARMUP: Duration = Duration::from_millis(200);
    const MEASUREMENT: Duration = Duration::from_secs(2);
    const DRAIN_AND_METER_NS: u64 = 10_000_000;

    pub fn run() -> u8 {
        let mut args = std::env::args_os()
            .skip(1)
            .map(|arg| arg.into_string().unwrap_or_default());
        let Some(id) = args.next().filter(|id| id.starts_with("moss-test:")) else {
            eprintln!("The input ID must begin with \"moss-test:\".");
            return 2;
        };

        let mut buffer = 256;
        let mut output = None;
        while let Some(flag) = args.next() {
            let value = args.next().unwrap_or_default();
            match flag.as_str() {
                "--buffer" => match value.parse::<u32>() {
                    Ok(n) if n > 0 => buffer = n,
                    _ => return usage(),
                },
                "--output" if !value.is_empty() => output = Some(value),
                _ => return usage(),
            }
        }

        let shown = input_devices()
            .into_iter()
            .find(|device| device.id == id)
            .map_or(0, |device| device.channels);
        let engine = Engine::start(
            Plan::default(),
            EngineOptions {
                buffer_frames: buffer,
                output,
                muted: true,
                ..EngineOptions::default()
            },
        );
        let mut input = match engine.open_input(Some(&id)) {
            Ok(input) => input,
            Err(error) => {
                eprintln!("{error}");
                return 2;
            }
        };
        let info = input.info().clone();
        if usize::from(info.channels) > input.available_takes() || info.channels == 0 {
            eprintln!(
                "Cannot start one take for each of the {} opened channels.",
                info.channels
            );
            return 1;
        }

        let rate = info.sample_rate;
        let limit = (MEASUREMENT.as_secs_f64() * rate).ceil() as usize;
        let mut samples = Vec::with_capacity(usize::from(info.channels));
        for _ in 0..info.channels {
            let mut channel = Vec::new();
            if channel.try_reserve_exact(limit).is_err() {
                eprintln!("Cannot hold two seconds of input samples.");
                return 1;
            }
            samples.push(channel);
        }
        let mut skip = vec![(WARMUP.as_secs_f64() * rate).ceil() as usize; samples.len()];
        let mut scratch = vec![0.0; rate.ceil() as usize];
        let wanted: Vec<_> = (0..info.channels)
            .map(|first| InputChannels {
                first,
                stereo: false,
            })
            .collect();
        let mut takes = match input.start_takes(&wanted) {
            Ok(takes) => takes,
            Err(error) => {
                eprintln!("{error}");
                return 1;
            }
        };

        let warmup_start = now_nanos();
        while now_nanos().saturating_sub(warmup_start) < WARMUP.as_nanos() as u64 {
            drain(&mut takes, &mut samples, &mut skip, &mut scratch, limit);
            sleep(POLL);
        }

        // What Test Input shows.
        let mut meters = input.take_levels();
        meters.fill(0.0);
        let clock = takes[0].handle();
        let lost_before = clock.lost_frames();
        let frames_before = arrived(&clock);
        let start = now_nanos();
        let mut next_drain = start.saturating_add(DRAIN_AND_METER_NS);
        let mut last_arrival = start;
        let mut longest_pause = 0;
        let mut frames = frames_before;
        let mut arrivals = 0_u64;
        let elapsed = loop {
            let latest_frames = arrived(&clock);
            let now = now_nanos();
            if latest_frames > frames {
                longest_pause = longest_pause.max(now.saturating_sub(last_arrival));
                last_arrival = now;
                frames = latest_frames;
                arrivals += 1;
            }
            let elapsed = now.saturating_sub(start);
            if elapsed >= MEASUREMENT.as_nanos() as u64 {
                longest_pause = longest_pause.max(now.saturating_sub(last_arrival));
                break elapsed;
            }
            if now >= next_drain {
                drain(&mut takes, &mut samples, &mut skip, &mut scratch, limit);
                for (highest, level) in meters.iter_mut().zip(input.take_levels()) {
                    *highest = highest.max(level);
                }
                next_drain = now_nanos().saturating_add(DRAIN_AND_METER_NS);
            }
        };
        let lost_frames = clock.lost_frames().saturating_sub(lost_before);
        let connected = input.is_connected();
        drain(&mut takes, &mut samples, &mut skip, &mut scratch, limit);
        drop(takes);
        drop(input);
        drop(engine);

        let fps = frames.saturating_sub(frames_before) as f64 * 1e9 / elapsed as f64;
        // Buffers that came between two looks count as one. The frames of each show it.
        let buffers = arrivals as f64 * 1e9 / elapsed as f64;
        let summary = [
            ("shown", shown.to_string()),
            ("opened", info.channels.to_string()),
            ("rate", rate.to_string()),
            (
                "latency_ms",
                format!("{:.3}", info.latency.as_secs_f64() * 1e3),
            ),
            ("frames_per_second", format!("{fps:.3}")),
            ("buffers_per_second", format!("{buffers:.3}")),
            (
                "frames_per_buffer",
                format!("{:.1}", if arrivals > 0 { fps / buffers } else { 0.0 }),
            ),
            (
                "longest_pause_ms",
                format!("{:.3}", longest_pause as f64 / 1e6),
            ),
            ("lost_frames", lost_frames.to_string()),
            ("connected", connected.to_string()),
        ];
        let mut json: Vec<_> = summary
            .into_iter()
            .map(|(key, value)| format!("\"{key}\":{value}"))
            .collect();

        let window = (MEASUREMENT.as_secs_f64() * rate).round() as usize;
        let mut right = shown == info.channels;
        let mut channels = Vec::new();
        for channel in 0..usize::from(shown) {
            let reading = measure(
                samples.get(channel).map(Vec::as_slice),
                channel,
                rate,
                window,
            );
            right &= reading.verdict == Verdict::Right;
            let verdict = reading.verdict.label();
            let tears = reading.tears;
            let meter = (meters.get(channel)).map_or_else(|| "null".into(), f32::to_string);
            let peak = reading
                .peak
                .map_or_else(|| "null".into(), |peak| peak.to_string());
            let (tone_hz, tone_channel, share) = reading.tone.map_or_else(
                || ("null".into(), "null".into(), "null".into()),
                |(tone, share)| {
                    (
                        frequency(tone).to_string(),
                        tone.to_string(),
                        format!("{share:.8}"),
                    )
                },
            );
            channels.push(format!(
                "{{\"channel\":{channel},\"meter\":{meter},\"peak\":{peak},\"tone_hz\":{tone_hz},\
                 \"energy_share\":{share},\"tone_channel\":{tone_channel},\"tears\":{tears},\
                 \"verdict\":\"{verdict}\"}}"
            ));
        }
        json.push(format!("\"channels\":[{}]", channels.join(",")));
        println!("{{{}}}", json.join(","));
        u8::from(!right)
    }

    fn drain(
        takes: &mut [Take],
        samples: &mut [Vec<f32>],
        skip: &mut [usize],
        scratch: &mut [f32],
        limit: usize,
    ) {
        for ((take, channel), skip) in takes.iter_mut().zip(samples).zip(skip) {
            let n = take.read(scratch);
            let first = n.min(*skip);
            *skip -= first;
            let kept = (n - first).min(limit - channel.len());
            channel.extend_from_slice(&scratch[first..first + kept]);
        }
    }

    fn arrived(take: &TakeHandle) -> u64 {
        // The take includes time that the engine fills with silence.
        take.frames().saturating_sub(take.lost_frames())
    }

    fn usage() -> u8 {
        eprintln!("Usage: hear_inputs ID [--buffer N] [--output ID]");
        1
    }
}

#[cfg(test)]
mod tests {
    use super::tones::{Verdict, frequency, measure};

    const RATES: [usize; 4] = [44_100, 48_000, 96_000, 192_000];

    fn tone(rate: usize, channel: usize) -> Vec<f32> {
        (0..rate)
            .map(|frame| {
                let cycles = frequency(channel) as f64 * frame as f64 / rate as f64;
                let phase = 0.37 + std::f64::consts::TAU * cycles;
                0.25 * phase.sin() as f32
            })
            .collect()
    }

    #[test]
    fn a_pure_tone_is_right_in_a_partial_second() {
        for rate in RATES {
            let samples = tone(rate, 3);
            let reading = measure(Some(&samples[..rate / 37]), 3, rate as f64, rate);
            assert_eq!(reading.verdict, Verdict::Right, "{rate}: {reading:?}");
            assert!(reading.tone.unwrap().1 > 0.999_999);
        }
    }

    #[test]
    fn a_pure_tone_is_right() {
        for rate in RATES {
            let samples = tone(rate, 3);
            let reading = measure(Some(&samples), 3, rate as f64, rate);
            assert_eq!(reading.verdict, Verdict::Right, "{rate}: {reading:?}");
            assert!((reading.peak.unwrap() - 0.25).abs() < 0.0001);
        }
    }

    #[test]
    fn a_neighbours_tone_is_wrong_and_names_the_neighbour() {
        for rate in RATES {
            let samples = tone(rate, 4);
            let reading = measure(Some(&samples), 3, rate as f64, rate);
            assert_eq!(reading.verdict, Verdict::Wrong, "{rate}: {reading:?}");
            assert_eq!(reading.tone.unwrap().0, 4);
        }
    }

    #[test]
    fn noise_is_no_tone_of_a_channel() {
        let mut state = 1_u32;
        let noise: Vec<f32> = (0..48_000)
            .map(|_| {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (state >> 16) as f32 / 65_536.0 - 0.5
            })
            .collect();
        for channel in 0..18 {
            let reading = measure(Some(&noise), channel, 48_000.0, 48_000);
            assert_eq!(reading.verdict, Verdict::Wrong, "{reading:?}");
        }
    }

    #[test]
    fn a_short_hole_tears_a_tone_that_is_whole_in_the_sum() {
        for rate in RATES {
            let mut samples = tone(rate, 7);
            let start = rate / 2 + rate / 20;
            samples[start..start + rate / 500].fill(0.0);
            let reading = measure(Some(&samples), 7, rate as f64, rate);
            assert!(reading.tone.unwrap().1 >= 0.99, "{rate}: {reading:?}");
            assert_eq!(reading.verdict, Verdict::Torn, "{rate}: {reading:?}");
        }
    }

    /// Breaks each tone near the beginning, where only ten frames are out of step with the rest,
    /// and in the middle of a tenth of a second.
    fn verdicts_with_a_broken_block(break_it: fn(&mut Vec<f32>, usize)) -> Vec<Verdict> {
        let mut verdicts = Vec::new();
        for rate in RATES {
            for start in [10, rate / 2 + rate / 20] {
                for channel in 0..18 {
                    let mut samples = tone(rate, channel);
                    break_it(&mut samples, start);
                    let reading = measure(Some(&samples), channel, rate as f64, rate);
                    verdicts.push(reading.verdict);
                }
            }
        }
        verdicts
    }

    #[test]
    fn a_missing_block_of_32_frames_tears_every_tone() {
        let verdicts = verdicts_with_a_broken_block(|samples, start| {
            samples.drain(start..start + 32);
        });
        assert!(
            verdicts.iter().all(|it| *it == Verdict::Torn),
            "{verdicts:?}"
        );
    }

    #[test]
    fn a_silenced_block_of_32_frames_tears_every_tone() {
        let verdicts = verdicts_with_a_broken_block(|samples, start| {
            samples[start..start + 32].fill(0.0);
        });
        assert!(
            verdicts.iter().all(|it| *it == Verdict::Torn),
            "{verdicts:?}"
        );
    }

    #[test]
    fn a_missing_fiftieth_of_a_second_tears_every_tone() {
        for rate in RATES {
            for channel in 0..18 {
                let mut samples = tone(rate, channel);
                samples.drain(rate / 20..rate / 20 + rate / 50);
                let reading = measure(Some(&samples), channel, rate as f64, rate);
                assert_eq!(reading.verdict, Verdict::Torn, "{rate}: {reading:?}");
            }
        }
    }

    #[test]
    fn zeros_are_silent() {
        for rate in RATES {
            let reading = measure(Some(&vec![0.0; rate]), 3, rate as f64, rate);
            assert_eq!(reading.verdict, Verdict::Silent);
            assert_eq!(reading.peak, Some(0.0));
            assert_eq!(reading.tone, None);
        }
    }

    #[test]
    fn a_lost_buffer_puts_the_tone_below_ninety_nine_percent() {
        for rate in RATES {
            let mut samples = tone(rate, 0);
            // In the middle of a tenth. At its edge the tenth still looks whole.
            let start = rate / 2 + rate / 20;
            drop(samples.drain(start..start + 256));
            let reading = measure(Some(&samples), 0, rate as f64, rate);
            let (heard, share) = reading.tone.unwrap();
            assert_eq!(heard, 0);
            assert!(share < 0.99, "{rate}: {share}");
            assert_eq!(reading.tears, 1, "{rate}");
            assert_eq!(reading.verdict, Verdict::Torn);
        }
    }
}
