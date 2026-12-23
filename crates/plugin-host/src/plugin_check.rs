//! Exercise a bundle on a worker. Only the child sees plug-in code.
use crate::{AudioConfig, Health, PluginError, PluginInfo, PluginProcess, wait_for};
use moss_audio_engine::{AudioProcessor, NoteEvent, NoteKind, Transport};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io::{self, Read};
use std::os::{fd::OwnedFd, unix::net::UnixStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const RATE: usize = 48000;
const STEP: Duration = Duration::from_secs(5);
const LOAD: Duration = Duration::from_secs(15);
const SWEEP: Duration = Duration::from_secs(20);
const MAX_TAIL: u32 = 10 * RATE as u32;
const QUIET: f32 = 1e-6;

#[derive(Default, Debug)]
pub struct Check {
    pub problems: Vec<String>,
    pub remarks: Vec<String>,
    pub parameters: Vec<CheckedParameter>,
    pub parameters_swept: usize,
    pub parameters_eligible: usize,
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
    pub takes_notes: bool,
    pub sends_notes: bool,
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

struct Test<'a> {
    cancelled: &'a AtomicBool,
    report: Check,
    deadline: Instant,
    log: Arc<Mutex<Vec<u8>>>,
    samples: u64,
}

pub fn check(info: &PluginInfo, previous: Option<&PluginInfo>) -> Check {
    check_until_cancelled(info, || previous, &AtomicBool::new(false))
}

/// Asks for the previous build right before it opens. Its files may have changed since
/// the check began.
pub fn check_until_cancelled<'a>(
    info: &PluginInfo,
    previous: impl FnOnce() -> Option<&'a PluginInfo>,
    cancelled: &AtomicBool,
) -> Check {
    let mut test = Test {
        cancelled,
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
    finish(&mut test.report, test.samples);
    test.report
}

fn finish(r: &mut Check, samples: u64) {
    r.mean /= r.blocks.max(1) as f64;
    r.rms = (r.rms / samples.max(1) as f64).sqrt();
    r.heard = r.peak > QUIET;
    if r.blocks > 0 && r.problems.is_empty() {
        if !r.quiet && r.tail <= MAX_TAIL {
            r.remarks
                .push("Check release and tail. Output did not fall silent.".into());
        }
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

impl Test<'_> {
    fn running(&self) -> Run {
        if self.cancelled.load(Ordering::Relaxed) {
            Err("Cancelled".into())
        } else {
            Ok(())
        }
    }

    fn wait<T>(&mut self, f: impl Future<Output = Result<T, PluginError>>) -> Result<T, String> {
        self.wait_for(f, STEP)
    }

    fn wait_for<T>(
        &mut self,
        f: impl Future<Output = Result<T, PluginError>>,
        limit: Duration,
    ) -> Result<T, String> {
        let deadline = self.deadline.min(Instant::now() + limit);
        let mut future = std::pin::pin!(f);
        loop {
            self.running()?;
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                self.report.ended = Some("Timed out".into());
                return Err("Remove waits and check for loops.".into());
            }
            if let Some(reply) = wait_for(future.as_mut(), left.min(Duration::from_millis(50))) {
                return reply.map_err(|e| {
                    if let PluginError::Ended(how) = &e {
                        self.report.ended = Some(clean(how))
                    }
                    e.to_string()
                });
            }
        }
    }

    fn text(
        &mut self,
        id: u32,
        request: impl Future<Output = Result<String, PluginError>>,
    ) -> Result<String, String> {
        let text = self.wait(async {
            match request.await {
                Err(PluginError::Refused(_)) => Ok(String::new()),
                result => result,
            }
        })?;
        if text.is_empty() {
            let note = format!("Check missing text for parameter {id}.");
            if self.report.remarks.last() != Some(&note) {
                self.report.remarks.push(note);
            }
        }
        Ok(text)
    }

    fn open(&mut self, info: &PluginInfo, step: &str) -> Result<Instance, String> {
        self.running()?;
        self.report.step = step.into();
        self.log = Default::default();
        let stderr = capture(&self.log).map_err(|e| e.to_string())?;
        let config = AudioConfig {
            sample_rate: RATE as f64,
            buffer_frames: 512,
        };
        let (plugin, audio) = self.wait_for(
            PluginProcess::open(info, config, true, false, u16::MAX, Some(stderr)),
            LOAD,
        )?;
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
        let (parameters, helpers) = self.wait(p.check_parameters())?;
        for batch in parameters.chunks(128) {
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
                    *s = clean(&self.text(id, request)?);
                }
                result.push(CheckedParameter {
                    id,
                    name: clean(&param.title),
                    steps: param.step_count,
                    default,
                    text,
                    writable: !param.is_read_only && !param.is_hidden && !helpers.contains(&id),
                });
            }
        }
        Ok(result)
    }

    fn run<'a>(
        &mut self,
        info: &PluginInfo,
        previous: impl FnOnce() -> Option<&'a PluginInfo>,
    ) -> Run {
        let mut first = self.open(info, "loading")?;
        let p = &first.plugin;
        self.report.outputs = p.output_names().iter().map(|n| clean(n)).collect();
        self.report.side_chain = p.has_side_chain();
        self.report.takes_notes = p.takes_notes();
        self.report.sends_notes = p.sends_notes();
        self.report.parameters = self.parameters(p)?;
        self.report.parameters_eligible =
            self.report.parameters.iter().filter(|p| p.writable).count();
        self.report.step = "sound and release".into();
        let sound = self.play(&mut first, true)?;
        self.report.latency = first.plugin.latency();
        self.report.tail = first.plugin.tail_frames();
        self.close(first)?;
        let mut fresh = self.open(info, "fresh start")?;
        self.report.repeatable = self.play(&mut fresh, false)? == sound;
        if !self.report.repeatable {
            self.report
                .remarks
                .push("Seed random sources. A fresh start sounded different.".into())
        }
        let controls = controls(&self.report.parameters);
        let until = Instant::now() + SWEEP;
        let mut notes = chord(true);
        'sweep: for &(id, default, steps) in &controls {
            for value in [0., 1., snap(default, steps)] {
                if Instant::now() >= until {
                    break 'sweep;
                }
                self.report.step = format!("parameter {id} at {value}");
                self.wait(fresh.plugin.set_parameter(id, value))?;
                self.block(&mut fresh, 512, true, &notes, None)?;
                notes.clear();
            }
            self.report.parameters_swept += 1;
        }
        for i in 0..5 {
            if Instant::now() >= until {
                self.report
                    .remarks
                    .push("The sweep time limit cut short the parameter mixes.".into());
                break;
            }
            self.report.step = format!("parameter mix {}", i + 1);
            self.mix(&fresh.plugin, &controls, i)?;
            self.block(&mut fresh, 512, true, &notes, None)?;
            notes.clear();
        }
        self.close(fresh)?;
        let saved = self.save(info, false)?;
        self.restore(info, saved, sound)?;
        if let Some(old) = previous() {
            match self.save(old, true) {
                Ok(saved) => self.restore(info, saved, sound)?,
                Err(why) => {
                    self.running()?;
                    self.report.former_failure(&why);
                }
            }
        }
        self.report.step = "complete".into();
        Ok(())
    }

    fn mix(&mut self, p: &PluginProcess, controls: &[Control], i: usize) -> Run {
        let requests: Vec<_> = controls
            .iter()
            .enumerate()
            .map(|(j, &(id, _, steps))| {
                let value = ((j * 37 + i * 23 + 17) % 101) as f64 / 100.;
                p.set_parameter(id, snap(value, steps))
            })
            .collect();
        for request in requests {
            self.wait(request)?;
        }
        Ok(())
    }

    fn save(&mut self, source: &PluginInfo, old: bool) -> Result<Saved, String> {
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
        let ids = comparable(params, &self.report.parameters);
        let controls = controls(params);
        self.report.step = if old {
            "saving former settings"
        } else {
            "saving settings"
        }
        .into();
        self.mix(&a.plugin, &controls, 2)?;
        let bytes = self.wait(a.plugin.save_state())?;
        // Some know the new values on the main thread only after saving.
        let before = self.wait(a.plugin.parameter_values(&ids))?;
        let sound = if old {
            None
        } else {
            Some(self.play(&mut a, false)?)
        };
        self.close(a)?;
        Ok(Saved {
            ids,
            before,
            bytes,
            sound,
        })
    }

    fn restore(&mut self, info: &PluginInfo, saved: Saved, default: [u8; 32]) -> Run {
        let Saved {
            ids,
            before,
            bytes,
            sound,
        } = saved;
        let old = sound.is_none();
        let mut b = self.open(
            info,
            if old {
                "restoring former settings"
            } else {
                "restoring settings"
            },
        )?;
        self.wait_for(b.plugin.load_state(bytes), LOAD)?;
        let values = self.wait(b.plugin.parameter_values(&ids))?;
        for ((id, value), restored) in ids.into_iter().zip(before).zip(values) {
            if !same_value(value, restored, |v| self.text(id, b.plugin.text_of(id, v)))? {
                return Err(format!("Save and restore parameter {id}."));
            }
        }
        if let Some(expected) = sound {
            let restored = self.play(&mut b, false)?;
            self.report.compare_sound(default, expected, restored)?;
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
        let mut left = release_frames(a.plugin.info().is_instrument(), a.plugin.tail_frames());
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
        self.running()?;
        let instrument = a.plugin.info().is_instrument();
        let hears_notes = instrument || a.plugin.takes_notes();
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
        a.audio.begin(
            &clock,
            if hears_notes { notes } else { &[] },
            deadline,
            l,
            r,
        );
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
        report.timing(n, load);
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
        report.level(peak, matches!(record, Some((_, true))));
        Ok(peak)
    }
}

fn release_frames(instrument: bool, tail: u32) -> usize {
    if instrument {
        10 * RATE
    } else {
        RATE + tail.min(MAX_TAIL) as usize
    }
}

type Control = (u32, f64, u32);

fn controls(params: &[CheckedParameter]) -> Vec<Control> {
    params
        .iter()
        .filter(|p| p.writable)
        .take(200)
        .map(|p| (p.id, p.default, p.steps))
        .collect()
}

fn same_value(
    before: f64,
    after: f64,
    mut text: impl FnMut(f64) -> Result<String, String>,
) -> Result<bool, String> {
    if (before - after).abs() <= 1e-3 {
        return Ok(true);
    }
    let first = text(before)?;
    let second = text(after)?;
    Ok(!first.is_empty() && first == second)
}

fn snap(value: f64, steps: u32) -> f64 {
    if steps == 0 {
        value
    } else {
        (value * steps as f64).round() / steps as f64
    }
}

struct Saved {
    ids: Vec<u32>,
    before: Vec<f64>,
    bytes: Vec<u8>,
    sound: Option<[u8; 32]>,
}

fn comparable(params: &[CheckedParameter], current: &[CheckedParameter]) -> Vec<u32> {
    let now: BTreeMap<_, _> = current
        .iter()
        .filter(|p| p.writable)
        .map(|p| (p.id, p))
        .collect();
    params
        .iter()
        .filter(|p| {
            p.writable
                && now
                    .get(&p.id)
                    .is_some_and(|q| p.steps == q.steps && p.text[..2] == q.text[..2])
        })
        .map(|p| p.id)
        .collect()
}

impl Check {
    fn level(&mut self, peak: f32, measured: bool) {
        if measured {
            self.peak = self.peak.max(peak);
        }
    }

    fn timing(&mut self, frames: usize, load: f64) {
        self.blocks += 1;
        self.mean += load;
        if frames == 512 {
            self.worst = self.worst.max(load);
        }
    }

    fn former_failure(&mut self, why: &str) {
        self.ended = None;
        self.remarks.push(format!(
            "Could not compare the former build during {}. {}",
            self.step,
            clean(why)
        ));
    }

    fn compare_sound(&mut self, default: [u8; 32], expected: [u8; 32], restored: [u8; 32]) -> Run {
        self.settings_match = expected == restored;
        if !self.settings_match {
            if self.repeatable && restored == default {
                return Err("Restore the changed sound after loading settings.".into());
            }
            self.remarks.push(
                "Sound differed after loading settings. Check smoothing and random sources.".into(),
            );
        }
        Ok(())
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
    fn lists_use_exact_steps_and_continuous_values_are_unchanged() {
        assert_eq!(snap(0.36, 3), 1. / 3.);
        assert_eq!(snap(0.63, 1), 1.);
        assert_eq!(snap(0.36, 0), 0.36);
        assert!(same_value(snap(0.36, 3), 1. / 3., |_| unreachable!()).unwrap());
    }

    #[test]
    fn normalized_rounding_is_allowed_but_a_lost_setting_is_not() {
        assert!(same_value(0.45, 0.4501, |_| unreachable!()).unwrap());
        assert!(same_value(0.44, 0.4, |v| Ok(format!("{v:.1}"))).unwrap());
        assert!(!same_value(0.44, 0., |v| Ok(format!("{v:.1}"))).unwrap());
        assert!(!same_value(0.44, 0., |_| Ok(String::new())).unwrap());
    }

    fn parameter(id: u32) -> CheckedParameter {
        CheckedParameter {
            id,
            name: String::new(),
            steps: 0,
            default: 0.,
            text: Default::default(),
            writable: true,
        }
    }

    #[test]
    fn vst_midi_helpers_and_program_changes_are_neither_swept_nor_compared() {
        use vst3::Steinberg::Vst::ParameterInfo_::ParameterFlags_::{
            kCanAutomate, kIsProgramChange,
        };
        let params = [0, kCanAutomate | kIsProgramChange, kCanAutomate].map(|flags| {
            let mut p = parameter(flags as u32);
            p.writable = !crate::parameters::vst_helper(flags);
            p
        });
        assert_eq!(controls(&params), [(kCanAutomate as u32, 0., 0)]);
        assert_eq!(comparable(&params, &params), [kCanAutomate as u32]);
    }

    #[test]
    fn smoothing_can_change_the_attack_after_restoring_a_parameter() {
        let mut r = Check {
            repeatable: true,
            ..Default::default()
        };
        let hash = |samples: &[u8]| Sha256::digest(samples).into();
        r.compare_sound(hash(&[0, 0, 0]), hash(&[1, 2, 3]), hash(&[3, 3, 3]))
            .unwrap();
        assert!(!r.settings_match && r.remarks[0].contains("smoothing"));
    }

    #[test]
    fn randomness_enabled_by_a_parameter_is_a_remark_even_with_repeatable_defaults() {
        let mut r = Check {
            repeatable: true,
            ..Default::default()
        };
        r.compare_sound([0; 32], [1; 32], [2; 32]).unwrap();
        assert!(r.remarks[0].contains("random"));
        assert!(r.compare_sound([0; 32], [1; 32], [0; 32]).is_err());
    }

    #[test]
    fn changed_ranges_and_steps_are_excluded_and_old_failures_are_remarks() {
        let old = [parameter(1), parameter(2), parameter(3)];
        let mut new = [parameter(1), parameter(2), parameter(3)];
        new[0].text[1] = "24 dB".into();
        new[1].steps = 4;
        assert_eq!(comparable(&old, &new), [3]);
        let mut r = Check {
            ended: Some("Timed out".into()),
            ..Default::default()
        };
        r.former_failure("timeout");
        assert!(r.ended.is_none() && r.problems.is_empty());
        assert!(r.remarks[0].contains("former build"));
    }

    #[test]
    fn an_infinite_tail_is_bounded_without_a_silence_warning() {
        assert_eq!(release_frames(false, u32::MAX), 11 * RATE);
        assert_eq!(release_frames(false, 1234), RATE + 1234);
        let mut r = Check {
            blocks: 1,
            peak: 0.5,
            tail: u32::MAX,
            ..Default::default()
        };
        finish(&mut r, 1);
        assert!(r.remarks.is_empty());
        assert_eq!(
            controls(&(0..230).map(parameter).collect::<Vec<_>>()).len(),
            200
        );
    }

    #[test]
    fn swept_levels_and_short_blocks_do_not_raise_peak_or_worst() {
        let mut r = Check::default();
        r.level(0.5, true);
        r.level(4., false);
        r.timing(1, 3.);
        r.timing(512, 0.2);
        assert_eq!((r.peak, r.worst), (0.5, 0.2));
    }

    #[test]
    fn failed_checks_do_not_give_sound_advice() {
        let mut r = Check {
            blocks: 1,
            worst: 4.,
            problems: vec!["non-finite".into()],
            ..Default::default()
        };
        finish(&mut r, 0);
        assert!(r.remarks.is_empty());
    }

    #[test]
    fn refused_text_is_optional_but_death_and_cancellation_stop_waits() {
        let cancelled = AtomicBool::new(false);
        let mut test = Test {
            report: Check::default(),
            log: Default::default(),
            samples: 0,
            deadline: Instant::now() + STEP,
            cancelled: &cancelled,
        };
        assert_eq!(
            test.text(1, async { Err(PluginError::Refused("missing".into())) })
                .unwrap(),
            ""
        );
        assert_eq!(test.report.remarks.len(), 1);
        assert!(
            test.text(1, async { Err(PluginError::Ended("crash".into())) })
                .is_err()
        );
        cancelled.store(true, Ordering::Relaxed);
        assert_eq!(test.wait(async { Ok(()) }).unwrap_err(), "Cancelled");
    }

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
        let mut p = parameter(2);
        p.steps = 2;
        p.default = 0.5;
        p.text[1] = "high".into();
        let notes = changes(&[parameter(1), parameter(2)], &[p, parameter(3)]);
        assert_eq!(notes.len(), 5);
        for word in ["steps", "default", "range", "missing", "new"] {
            assert!(notes.iter().any(|s| s.contains(word)))
        }
    }
}
