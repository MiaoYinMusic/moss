//! Exercise a bundle on a worker. Only the child sees plug-in code.
use crate::{AudioConfig, Health, PluginError, PluginInfo, PluginProcess, wait_for};
use moss_engine::{AudioProcessor, NoteEvent, NoteKind, Transport};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io::{self, Read};
use std::os::{fd::OwnedFd, unix::net::UnixStream};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const RATE: usize = 48000;
const STEP: Duration = Duration::from_secs(5);
const QUIET: f32 = 1e-6;

#[derive(Default, Debug)]
pub struct Check {
    pub problems: Vec<String>,
    pub remarks: Vec<String>,
    pub parameters: Vec<CheckedParameter>,
    pub peak: f32,
    pub rms: f64,
    pub heard: bool,
    pub quiet: bool,
    pub repeatable: bool,
    pub settings_match: bool,
    pub latency: u32,
    pub tail: u32,
    pub outputs: Vec<String>,
    pub side_chain: bool,
    pub blocks: u64,
    pub mean: f64,
    pub worst: f64,
    pub step: String,
    pub ended: Option<String>,
    pub stderr: Vec<String>,
}

#[derive(Debug)]
pub struct CheckedParameter {
    pub id: u32,
    pub name: String,
    pub steps: u32,
    pub default: f64,
    pub text: [String; 3],
    writable: bool,
}

fn clean(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).take(128).collect()
}

type Run = Result<(), String>;
struct Instance {
    plugin: PluginProcess,
    audio: Box<dyn AudioProcessor>,
    position: i64,
}

struct Test {
    report: Check,
    deadline: Instant,
    log: Arc<Mutex<Vec<u8>>>,
    samples: u64,
}

pub fn check(info: &PluginInfo, previous: Option<&PluginInfo>) -> Check {
    let mut test = Test {
        report: Check::default(),
        deadline: Instant::now() + Duration::from_secs(60),
        log: Default::default(),
        samples: 0,
    };
    if let Err(why) = test.run(info, previous) {
        test.report.problems.push(format!(
            "Fix {} and rebuild. {}",
            test.report.step,
            clean(&why)
        ));
        test.report.stderr = last_lines(&test.log, test.deadline);
    }
    let r = &mut test.report;
    r.mean /= r.blocks.max(1) as f64;
    r.rms = (r.rms / test.samples.max(1) as f64).sqrt();
    r.heard = r.peak > QUIET;
    if r.blocks > 0 {
        if !r.heard {
            r.remarks
                .push("Check the output. Nothing was audible.".into())
        }
        if r.peak > 1. {
            r.remarks
                .push("Reduce gain. The peak exceeds 0 dBFS.".into())
        }
        if r.mean > 0.5 || r.worst > 1. {
            r.remarks
                .push("Profile the audio thread. Processing was slow.".into())
        }
    }
    test.report
}

// Let the reader reach EOF after a crash. A descendant may hold the pipe open.
pub(crate) fn last_lines(log: &Arc<Mutex<Vec<u8>>>, deadline: Instant) -> Vec<String> {
    let until = deadline.min(Instant::now() + Duration::from_millis(50));
    while Arc::weak_count(log) != 0 && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(1));
    }
    lines(&log.lock().unwrap())
}

fn lines(bytes: &[u8]) -> Vec<String> {
    let text = String::from_utf8_lossy(bytes);
    let mut left = 4096;
    let mut lines = Vec::new();
    for line in text.lines().rev().take(20) {
        let mut chars = Vec::new();
        for c in line.chars().rev().filter(|c| !c.is_control()) {
            if c.len_utf8() > left {
                break;
            }
            left -= c.len_utf8();
            chars.push(c);
        }
        lines.push(chars.into_iter().rev().collect());
        if left == 0 {
            break;
        }
    }
    lines.reverse();
    lines
}

// A helper may inherit stderr. Stop reading when the last test owner leaves.
pub(crate) fn capture(log: &Arc<Mutex<Vec<u8>>>) -> io::Result<std::process::Stdio> {
    let (mut read, write) = UnixStream::pair()?;
    read.set_read_timeout(Some(Duration::from_millis(50)))?;
    let log = Arc::downgrade(log);
    std::thread::Builder::new().spawn(move || {
        let mut buf = [0; 8192];
        while log.strong_count() != 0 {
            match read.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    let Some(log) = log.upgrade() else { break };
                    let mut bytes = log.lock().unwrap();
                    bytes.extend_from_slice(&buf[..n]);
                    let excess = bytes.len().saturating_sub(4096);
                    bytes.drain(..excess);
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::TimedOut
                            | io::ErrorKind::WouldBlock
                            | io::ErrorKind::Interrupted
                    ) => {}
                Err(_) => break,
            }
        }
    })?;
    Ok(OwnedFd::from(write).into())
}

impl Test {
    fn wait<T>(&mut self, f: impl Future<Output = Result<T, PluginError>>) -> Result<T, String> {
        let remaining = self.deadline.saturating_duration_since(Instant::now());
        if !remaining.is_zero()
            && let Some(reply) = wait_for(f, remaining.min(STEP))
        {
            return reply.map_err(|e| {
                if let PluginError::Ended(how) = &e {
                    self.report.ended = Some(clean(how))
                }
                e.to_string()
            });
        }
        self.report.ended = Some("Timed out".into());
        Err("Remove waits and check for loops.".into())
    }

    fn open(&mut self, info: &PluginInfo, step: &str) -> Result<Instance, String> {
        self.report.step = step.into();
        self.log = Default::default();
        let stderr = capture(&self.log).map_err(|e| e.to_string())?;
        let config = AudioConfig {
            sample_rate: RATE as f64,
            buffer_frames: 512,
        };
        let (plugin, audio) = self.wait(PluginProcess::open(
            info,
            config,
            true,
            false,
            u16::MAX,
            Some(stderr),
        ))?;
        Ok(Instance {
            plugin,
            audio,
            position: 0,
        })
    }

    fn close(&mut self, a: Instance) -> Run {
        self.report.step = "shutdown".into();
        a.plugin
            .finish_check(self.deadline.min(Instant::now() + STEP))
            .inspect_err(|how| {
                self.report.ended = Some(clean(how));
            })
    }

    fn parameters(&mut self, p: &PluginProcess) -> Result<Vec<CheckedParameter>, String> {
        let mut result = Vec::new();
        // Send a batch before waiting. The child reads requests once per main loop tick.
        for batch in self.wait(p.parameters())?.chunks(128) {
            let requests: Vec<_> = batch
                .iter()
                .map(|param| [0., 1., param.default_normalized].map(|v| p.text_of(param.id, v)))
                .collect();
            for (param, requests) in batch.iter().zip(requests) {
                let id = param.id;
                self.report.step = format!("parameter {id} text");
                let default = param.default_normalized;
                let mut text = [String::new(), String::new(), String::new()];
                for (s, request) in text.iter_mut().zip(requests) {
                    *s = clean(&self.wait(request)?);
                }
                result.push(CheckedParameter {
                    id,
                    name: clean(&param.title),
                    steps: param.step_count,
                    default,
                    text,
                    writable: !param.is_read_only,
                });
            }
        }
        Ok(result)
    }

    fn run(&mut self, info: &PluginInfo, previous: Option<&PluginInfo>) -> Run {
        let mut first = self.open(info, "loading")?;
        let p = &first.plugin;
        self.report.outputs = p.output_names().iter().map(|n| clean(n)).collect();
        self.report.side_chain = p.has_side_chain();
        self.report.parameters = self.parameters(p)?;
        self.report.step = "sound and release".into();
        let sound = self.play(&mut first, true)?;
        self.report.latency = first.plugin.latency();
        self.report.tail = first.plugin.tail_frames();
        if !self.report.quiet {
            self.report
                .remarks
                .push("Check release and tail. Output did not fall silent.".into())
        }
        self.close(first)?;
        let mut fresh = self.open(info, "fresh start")?;
        self.report.repeatable = self.play(&mut fresh, false)? == sound;
        if !self.report.repeatable {
            self.report
                .remarks
                .push("Seed random sources. A fresh start sounded different.".into())
        }
        let params = &self.report.parameters;
        let controls: Vec<_> = params
            .iter()
            .take(200)
            .filter(|p| p.writable)
            .map(|p| (p.id, p.default))
            .collect();
        let mut notes = chord(true);
        for &(id, default) in &controls {
            for value in [0., 1., default] {
                self.report.step = format!("parameter {id} at {value}");
                self.wait(fresh.plugin.set_parameter(id, value))?;
                self.block(&mut fresh, 512, true, &notes, None)?;
                notes.clear();
            }
        }
        for i in 0..5 {
            self.report.step = format!("parameter mix {}", i + 1);
            self.mix(&fresh.plugin, &controls, i)?;
            self.block(&mut fresh, 512, true, &notes, None)?;
            notes.clear();
        }
        self.close(fresh)?;
        self.settings(info, info, false)?;
        if let Some(old) = previous {
            self.settings(old, info, true)?
        }
        self.report.step = "complete".into();
        Ok(())
    }

    fn mix(&mut self, p: &PluginProcess, controls: &[(u32, f64)], i: usize) -> Run {
        let requests: Vec<_> = controls
            .iter()
            .enumerate()
            .map(|(j, &(id, _))| p.set_parameter(id, ((j * 37 + i * 23 + 17) % 101) as f64 / 100.))
            .collect();
        for request in requests {
            self.wait(request)?;
        }
        Ok(())
    }

    fn settings(&mut self, source: &PluginInfo, info: &PluginInfo, old: bool) -> Run {
        let mut a = self.open(
            source,
            if old {
                "loading former build"
            } else {
                "preparing settings"
            },
        )?;
        let previous = if old {
            self.parameters(&a.plugin)?
        } else {
            vec![]
        };
        if old {
            self.report
                .remarks
                .extend(changes(&previous, &self.report.parameters))
        }
        let params = if old {
            &previous
        } else {
            &self.report.parameters
        };
        let ids: Vec<_> = params.iter().map(|p| p.id).collect();
        let controls: Vec<_> = params
            .iter()
            .take(200)
            .filter(|p| p.writable)
            .map(|p| (p.id, p.default))
            .collect();
        self.report.step = if old {
            "saving former settings"
        } else {
            "saving settings"
        }
        .into();
        self.mix(&a.plugin, &controls, 2)?;
        let before = self.wait(a.plugin.parameter_values(&ids))?;
        let bytes = self.wait(a.plugin.save_state())?;
        let sound = if old {
            None
        } else {
            Some(self.play(&mut a, false)?)
        };
        self.close(a)?;
        let mut b = self.open(
            info,
            if old {
                "restoring former settings"
            } else {
                "restoring settings"
            },
        )?;
        self.wait(b.plugin.load_state(bytes))?;
        let now: Vec<_> = self.report.parameters.iter().map(|p| p.id).collect();
        let values: BTreeMap<_, _> = now
            .iter()
            .copied()
            .zip(self.wait(b.plugin.parameter_values(&now))?)
            .collect();
        for (id, value) in ids.into_iter().zip(before) {
            if values.get(&id).is_some_and(|v| (value - v).abs() > 1e-6) {
                return Err(format!("Save and restore parameter {id}."));
            }
        }
        if let Some(expected) = sound {
            self.report.settings_match = self.play(&mut b, false)? == expected;
            if !self.report.settings_match && self.report.repeatable {
                return Err("Restore the same sound after loading settings.".into());
            }
        }
        self.close(b)
    }

    fn play(&mut self, a: &mut Instance, measure: bool) -> Result<[u8; 32], String> {
        let mut hash = Sha256::new();
        for i in 0..24 {
            let notes = if i == 0 { chord(true) } else { vec![] };
            self.block(a, 512, true, &notes, Some((&mut hash, measure)))?;
        }
        for n in [1, 17, 511, 3, 129, 512] {
            self.block(a, n, true, &[], Some((&mut hash, measure)))?;
        }
        let mut off = chord(false);
        off.push(NoteEvent {
            offset: 0,
            key: 0,
            kind: NoteKind::Control {
                controller: 123,
                value: 0.,
            },
        });
        let mut left = if a.plugin.info().is_instrument() {
            10 * RATE
        } else {
            RATE + a.plugin.tail_frames() as usize
        };
        let mut i = 0;
        let mut quiet_frames = 0;
        while left > 0 {
            let n = (1 + (i * 127) % 512).min(left);
            let peak = self.block(a, n, false, &off, Some((&mut hash, measure)))?;
            off.clear();
            left -= n;
            i += 1;
            quiet_frames = if peak <= QUIET { quiet_frames + n } else { 0 };
            if measure && left == 0 {
                self.report.quiet = quiet_frames >= 512
            }
        }
        Ok(hash.finalize().into())
    }

    fn block(
        &mut self,
        a: &mut Instance,
        n: usize,
        sound: bool,
        notes: &[NoteEvent],
        mut record: Option<(&mut Sha256, bool)>,
    ) -> Result<f32, String> {
        let instrument = a.plugin.info().is_instrument();
        let mut left = [0.; 512];
        let mut right = [0.; 512];
        let (l, r) = (&mut left[..n], &mut right[..n]);
        if !instrument && sound {
            for (i, v) in l.iter_mut().enumerate() {
                let t = a.position as usize + i;
                let noise = (t as u32).wrapping_mul(2654435761).rotate_left(13);
                *v = 0.25118864
                    * if t < 2048 {
                        noise as i32 as f32 / 2147483648.
                    } else {
                        (t as f32 * 440. * std::f32::consts::TAU / RATE as f32).sin()
                    };
            }
            r.copy_from_slice(l);
        }
        let beats = a.position as f64 / 24000.;
        let clock = Transport {
            playing: true,
            bpm: 120.,
            position_samples: a.position,
            continuous_samples: a.position as _,
            position_beats: beats,
            bar_start_beats: beats - beats % 4.,
            bar: (beats / 4.) as i32,
            loop_beats: None,
            time_signature: (4, 4),
        };
        a.position += n as i64;
        let deadline = self.deadline.min(Instant::now() + STEP);
        a.audio.begin_callback(n);
        a.audio
            .begin(&clock, if instrument { notes } else { &[] }, deadline, l, r);
        if !a.audio.finish(deadline, l, r)
            || a.plugin.timing().late != 0
            || Instant::now() >= deadline
        {
            let how = match a.plugin.health() {
                Health::Ended(how) => how,
                _ => {
                    a.plugin.kill();
                    "Timed out".into()
                }
            };
            self.report.ended = Some(clean(&how));
            return Err(format!("Check processing of {n} frames. {how}"));
        }
        let load = a.plugin.block_nanos() as f64 * RATE as f64 / (1e9 * n as f64);
        let report = &mut self.report;
        report.blocks += 1;
        report.mean += load;
        report.worst = report.worst.max(load);
        let mut peak = 0f32;
        for pair in 0..a.plugin.output_names().len().max(1) {
            if pair > 0 {
                a.audio.output_pair(pair as u8, l, r)
            }
            for &sample in l.iter().chain(r.iter()) {
                if !sample.is_finite() {
                    return Err(format!("Remove non-finite output on pair {}.", pair + 1));
                }
                peak = peak.max(sample.abs());
                if let Some((hash, measure)) = &mut record {
                    hash.update(sample.to_le_bytes());
                    if *measure {
                        report.rms += f64::from(sample).powi(2);
                        self.samples += 1
                    }
                }
            }
        }
        report.peak = report.peak.max(peak);
        Ok(peak)
    }
}

fn chord(on: bool) -> Vec<NoteEvent> {
    [60, 64, 67]
        .map(|key| NoteEvent {
            key,
            offset: 0,
            kind: if on {
                NoteKind::On { velocity: 0.7 }
            } else {
                NoteKind::Off
            },
        })
        .to_vec()
}

fn changes(old: &[CheckedParameter], new: &[CheckedParameter]) -> Vec<String> {
    let mut before: BTreeMap<_, _> = old.iter().map(|p| (p.id, p)).collect();
    let mut notes = vec![];
    for p in new {
        let id = p.id;
        let Some(q) = before.remove(&id) else {
            notes.push(format!("Document new parameter {id}."));
            continue;
        };
        for (changed, what) in [
            (q.steps != p.steps, "steps"),
            (q.default != p.default, "default"),
            (q.text[..2] != p.text[..2], "range text"),
        ] {
            if changed {
                notes.push(format!("Check changed {what} for parameter {id}."))
            }
        }
    }
    notes.extend(
        before
            .keys()
            .map(|id| format!("Restore missing parameter {id}.")),
    );
    notes
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stderr_keeps_only_the_last_twenty_lines_and_four_kilobytes() {
        let s = (0..30).map(|i| format!("{i}\t\x1b\n")).collect::<String>();
        let tail = lines(s.as_bytes());
        assert_eq!(tail.len(), 20);
        assert_eq!(tail[0], "10");
        assert_eq!(tail[19], "29");
        assert!(lines("界".repeat(2000).as_bytes())[0].len() <= 4096);
    }

    #[test]
    fn changed_parameters_are_reported_by_id() {
        let param = |id| CheckedParameter {
            id,
            name: String::new(),
            steps: 0,
            default: 0.,
            text: Default::default(),
            writable: true,
        };
        let mut p = param(2);
        p.steps = 2;
        p.default = 0.5;
        p.text[1] = "high".into();
        let notes = changes(&[param(1), param(2)], &[p, param(3)]);
        assert_eq!(notes.len(), 5);
        for word in ["steps", "default", "range", "missing", "new"] {
            assert!(notes.iter().any(|s| s.contains(word)))
        }
    }
}
