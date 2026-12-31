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
    const RIGHT_SHARE: f64 = 0.99;

    pub fn frequency(channel: usize) -> usize {
        400 + 50 * channel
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
        pub tone: Option<(usize, f64)>,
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

    fn strongest(samples: &[f32], rate: f64) -> Option<(usize, f64)> {
        let energy: f64 = samples
            .iter()
            .map(|&sample| f64::from(sample).powi(2))
            .sum();
        if samples.len() < 2 || energy == 0.0 {
            return None;
        }
        (0..TONES)
            .map(|channel| {
                let angle = std::f64::consts::TAU * frequency(channel) as f64 / rate;
                (channel, goertzel(samples, angle) / energy)
            })
            .filter(|(_, share)| share.is_finite())
            .max_by(|(_, a), (_, b)| a.total_cmp(b))
            .map(|(channel, share)| (channel, share.clamp(0.0, 1.0)))
    }

    pub fn measure(samples: Option<&[f32]>, channel: usize, rate: f64, window: usize) -> Reading {
        let Some(samples) = samples else {
            return Reading {
                peak: None,
                tone: None,
                verdict: Verdict::NotOpened,
            };
        };
        if samples.iter().any(|sample| !sample.is_finite()) {
            return Reading {
                peak: None,
                tone: None,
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
        let tone = strongest(&samples[..length], rate);
        let verdict = if peak < SILENCE_PEAK {
            Verdict::Silent
        } else {
            match tone {
                Some((heard, share)) if heard == channel && share >= RIGHT_SHARE => Verdict::Right,
                // One lost buffer in a second leaves four fifths, noise far less than a half.
                Some((heard, share)) if heard == channel && share >= 0.5 => Verdict::Torn,
                _ => Verdict::Wrong,
            }
        };
        Reading {
            peak: Some(peak),
            tone,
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
    const DRAIN_AND_METER_NS: u64 = 10_000_000;

    pub fn run() -> u8 {
        let mut args = std::env::args().skip(1);
        let Some(id) = args.next() else {
            for device in input_devices() {
                let rates: Vec<_> = device.sample_rates.iter().map(f64::to_string).collect();
                println!(
                    "{}\t{}\t{}\t{}\t{}",
                    device.id,
                    device.name.escape_debug(),
                    device.channels,
                    device.sample_rate,
                    rates.join(",")
                );
            }
            return 0;
        };

        let mut buffer = 256;
        let mut seconds = 2.0;
        let mut output = None;
        while let Some(flag) = args.next() {
            let value = args.next().unwrap_or_default();
            match flag.as_str() {
                "--buffer" => match value.parse::<u32>() {
                    Ok(n) if n > 0 => buffer = n,
                    _ => return usage(),
                },
                "--output" if !value.is_empty() => output = Some(value),
                "--seconds" => match value.parse::<f64>() {
                    Ok(s) => seconds = s,
                    _ => return usage(),
                },
                _ => return usage(),
            }
        }
        let Ok(duration) = Duration::try_from_secs_f64(seconds) else {
            return usage();
        };
        let Ok(duration_ns) = u64::try_from(duration.as_nanos()) else {
            return usage();
        };
        if duration_ns == 0 {
            return usage();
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
        let limit = (duration.as_secs_f64() * rate).ceil() as usize;
        let mut samples = Vec::with_capacity(usize::from(info.channels));
        for _ in 0..info.channels {
            let mut channel = Vec::new();
            if channel.try_reserve_exact(limit).is_err() {
                eprintln!("Cannot hold {seconds} seconds of input samples.");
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
            if elapsed >= duration_ns {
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
        let mut json = Vec::new();
        for (key, value) in summary {
            println!("{key:<20} {value}");
            json.push(format!("\"{key}\":{value}"));
        }

        let window = (duration.as_secs() as f64 * rate).round() as usize;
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
            println!(
                "channel {channel:>2}  meter {meter:>12}  peak {peak:>12}  tone_hz {tone_hz:>4}  \
                 energy_share {share:>10}  tone_channel {tone_channel:>4}  {verdict}"
            );
            channels.push(format!(
                "{{\"channel\":{channel},\"meter\":{meter},\"peak\":{peak},\"tone_hz\":{tone_hz},\
                 \"energy_share\":{share},\"tone_channel\":{tone_channel},\
                 \"verdict\":\"{verdict}\"}}"
            ));
        }
        json.push(format!("\"channels\":[{}]", channels.join(",")));
        println!("JSON {{{}}}", json.join(","));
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
        eprintln!("Usage: hear_inputs [ID [--buffer N] [--seconds S] [--output ID]]");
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
            let start = (rate / 2 / 256) * 256;
            drop(samples.drain(start..start + 256));
            let reading = measure(Some(&samples), 0, rate as f64, rate);
            let (heard, share) = reading.tone.unwrap();
            assert_eq!(heard, 0);
            assert!(share < 0.99, "{rate}: {share}");
            assert_eq!(reading.verdict, Verdict::Torn);
        }
    }
}
