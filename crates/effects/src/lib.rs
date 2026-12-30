//! Built-in effects. The parameter tables, knob laws and DSP are part of the song format.
//! Values are plain except for normalized engine events. Meters show block peaks in
//! linear units and the greatest gain reduction in dB during that block. [`Slice`]s show the
//! same over time.

mod delay;
mod dynamics;
mod eq;
mod gain;
mod parameter;
mod presets;
mod reverb;

pub use dynamics::{
    Loudness, Piece, TRUE_PEAK_PHASES, compressor_curve, matching_makeup, side_filter_response,
};
pub use eq::eq_response;
pub use moss_sound_kit::{Kind, Parameter, Unit, level::KFilter, level::lufs};
pub use parameter::Effect;
pub use presets::Preset;

use dynamics::{Board, Pieces};
use moss_audio_engine::{AudioProcessor, NoteEvent, NoteKind, Transport};
use moss_sound_kit::{Manual, sample_rate_or_default};
use std::sync::{
    Arc,
    atomic::{
        AtomicBool, AtomicU32, AtomicU64,
        Ordering::{Acquire, Relaxed, Release},
        fence,
    },
};
use std::time::Instant;

#[derive(Clone)]
pub struct Controls(Arc<Shared>);

#[derive(Clone, Copy, Debug, Default)]
pub struct Meters {
    pub input: [f32; 2],
    pub output: [f32; 2],
    /// What the detector has found, after its filters. For a Compressor it is the level that
    /// its curve sees.
    pub level: f32,
    /// dB, positive for attenuation.
    pub reduction: f32,
}

/// The highest values of [`Slice::FRAMES`] frames of a Compressor, Gate or Limiter, in the
/// units of [`Meters`]. The input is that of now, the output comes later by the latency.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Slice {
    pub input: f32,
    pub output: f32,
    pub level: f32,
    pub reduction: f32,
}

impl Slice {
    pub const FRAMES: usize = 256;

    fn merge(&mut self, other: Self) {
        self.input = self.input.max(other.input);
        self.output = self.output.max(other.output);
        self.level = self.level.max(other.level);
        self.reduction = self.reduction.max(other.reduction);
    }
}

struct Knob {
    manual: Manual,
    heard: AtomicU64,
}

const HISTORY: usize = 16384;
// Keep a whole unpublished block outside the reader's window.
const RING: usize = HISTORY + moss_audio_engine::MAX_BLOCK;
/// 5.5 seconds at 48 kHz.
const SLICES: usize = 1024;

struct Shared {
    effect: Effect,
    knobs: Box<[Knob]>,
    rate: f64,
    peaks: [AtomicU32; 6],
    requested: AtomicBool,
    history: Box<[AtomicU32]>,
    /// Half of the difference of both sides beside `history`, only for a Gain.
    sides: Box<[AtomicU32]>,
    written: AtomicU64,
    /// Only for a Compressor, a Gate and a Limiter.
    slices: Box<[[AtomicU32; 4]]>,
    sliced: AtomicU64,
    /// Only for a Limiter.
    loudness: Option<Arc<Board>>,
    /// Only for a Compressor.
    pieces: Option<Arc<Pieces>>,
}

impl Controls {
    fn knob(&self, id: u16) -> Option<&Knob> {
        self.0.knobs.iter().find(|k| k.manual.param.id == id)
    }
    /// A write, even of the previous value, takes this parameter out of automation.
    pub fn set(&self, parameter: u16, plain: f64) {
        if let Some(k) = self.knob(parameter) {
            k.manual.set(plain);
        }
    }
    pub fn get(&self, parameter: u16) -> f64 {
        self.knob(parameter).map_or(0., |k| k.manual.get())
    }
    /// Effective target at the last event, before de-zippering.
    pub fn heard(&self, parameter: u16) -> f64 {
        self.knob(parameter)
            .map_or(0., |k| f64::from_bits(k.heard.load(Relaxed)))
    }
    pub fn meters(&self) -> Meters {
        let [l, r, a, b, level, reduction] = self
            .0
            .peaks
            .each_ref()
            .map(|v| f32::from_bits(v.load(Relaxed)));
        Meters {
            input: [l, r],
            output: [a, b],
            level,
            reduction,
        }
    }
    /// How many frames late the sound is, with the knobs of now.
    pub fn latency(&self) -> u32 {
        self.0.latency()
    }
    /// What has happened since the `seen` slices that a reader knows. Gives how many there are
    /// now, for the next call, and fills in the newest of the others, the oldest first: as many
    /// as are new, as there is room for and as are kept, which is 1023.
    pub fn since(&self, seen: u64, into: &mut [Slice]) -> u64 {
        let slices = &self.0.slices;
        let kept = slices.len().saturating_sub(1) as u64;
        loop {
            let end = self.0.sliced.load(Acquire);
            let n = (end.saturating_sub(seen)).min(kept).min(into.len() as u64);
            for (i, slice) in (end - n..end).zip(into.iter_mut()) {
                let of = &slices[(i % SLICES as u64) as usize];
                let [input, output, level, reduction] =
                    of.each_ref().map(|v| f32::from_bits(v.load(Relaxed)));
                *slice = Slice {
                    input,
                    output,
                    level,
                    reduction,
                };
            }
            // Read again if the writer has come round to the oldest of them.
            fence(Acquire);
            if self.0.sliced.load(Relaxed) - (end - n) <= kept {
                return end;
            }
        }
    }
    /// How loud a Limiter's sound has been since playing began.
    pub fn loudness(&self) -> Option<Loudness> {
        Some(self.0.loudness.as_ref()?.read())
    }
    /// Lets the loudness count anew.
    pub fn restart_loudness(&self) {
        if let Some(board) = &self.0.loudness {
            board.restart();
        }
    }
    /// How loud the sound is before and behind the curve of a Compressor, in pieces of 0.1 seconds:
    /// adds those behind the first `seen` and gives how many there are now. The Compressor listens
    /// for 6 seconds after each call, so nothing comes from the first one. See [`matching_makeup`].
    pub fn pieces(&self, seen: u64, into: &mut Vec<Piece>) -> u64 {
        let pieces = self.0.pieces.as_ref();
        pieces.map_or(0, |pieces| pieces.since(seen, into))
    }
    /// Request one second of capture and read the latest available mono frames, oldest first.
    /// The first request after inactivity may return zero. A slow reader can miss a block.
    pub fn recent(&self, into: &mut [f32]) -> usize {
        self.read(into.len(), |i, mono, _| into[i] = mono)
    }
    /// The same for both sides of a Gain. Others give nothing.
    pub fn recent_pair(&self, left: &mut [f32], right: &mut [f32]) -> usize {
        if self.0.sides.is_empty() {
            return 0;
        }
        self.read(left.len().min(right.len()), |i, mono, side| {
            (left[i], right[i]) = (mono + side, mono - side);
        })
    }

    fn read(&self, most: usize, mut put: impl FnMut(usize, f32, f32)) -> usize {
        self.0.requested.store(true, Relaxed);
        let end = self.0.written.load(Acquire);
        let n = most.min(HISTORY).min(end as usize);
        for i in 0..n {
            let at = (end as usize - n + i) % RING;
            let get = |ring: &[AtomicU32]| {
                let value = ring.get(at).map_or(0, |v| v.load(Relaxed));
                f32::from_bits(value)
            };
            put(i, get(&self.0.history), get(&self.0.sides));
        }
        if self.0.written.load(Acquire) != end {
            0
        } else {
            n
        }
    }
}

impl Shared {
    fn latency(&self) -> u32 {
        let knob = |id| {
            let of = self.knobs.iter().find(|k| k.manual.param.id == id);
            of.map_or(0., |k| k.manual.get())
        };
        dynamics::latency(self.effect, knob, self.rate) as u32
    }
}

type Frame = [f64; 2];

/// Allocate all state on the control thread. Last occurrence of a known ID wins.
pub fn create(
    effect: Effect,
    sample_rate: f64,
    values: &[(u16, f64)],
) -> (Box<dyn AudioProcessor>, Controls) {
    let rate = sample_rate_or_default(sample_rate);
    let knobs = effect
        .parameters()
        .iter()
        .map(|p| {
            let manual = Manual::new(p, values);
            Knob {
                heard: AtomicU64::new(manual.get().to_bits()),
                manual,
            }
        })
        .collect();
    let has_slices = matches!(effect, Effect::Compressor | Effect::Gate | Effect::Limiter);
    let ring = |frames| (0..frames).map(|_| AtomicU32::new(0)).collect();
    let loudness = Arc::new(Board::default());
    let pieces = Arc::new(Pieces::default());
    let shared = Arc::new(Shared {
        effect,
        knobs,
        rate,
        peaks: Default::default(),
        requested: AtomicBool::new(false),
        history: ring(RING),
        sides: ring(if effect == Effect::Gain { RING } else { 0 }),
        written: AtomicU64::new(0),
        slices: (0..if has_slices { SLICES } else { 0 })
            .map(|_| Default::default())
            .collect(),
        sliced: AtomicU64::new(0),
        loudness: (effect == Effect::Limiter).then(|| loudness.clone()),
        pieces: (effect == Effect::Compressor).then(|| pieces.clone()),
    });
    let processor = match effect {
        Effect::Gain => processor(&shared, rate, gain::Gain::default()),
        Effect::Eq => processor(&shared, rate, eq::Eq::default()),
        Effect::Gate => processor(&shared, rate, dynamics::Gate::new(rate)),
        Effect::Compressor => processor(&shared, rate, dynamics::Compressor::new(rate, pieces)),
        Effect::Reverb => processor(&shared, rate, reverb::Reverb::new(rate)),
        Effect::Delay => processor(&shared, rate, delay::Delay::new(rate)),
        Effect::Limiter => processor(&shared, rate, dynamics::Limiter::new(rate, loudness)),
    };
    (processor, Controls(shared))
}

#[derive(Clone, Copy)]
struct Settings {
    rate: f64,
    bpm: f64,
    /// Zero means initialise immediately, including after a transport reset.
    glide: usize,
}

trait Dsp: Send {
    fn configure(&mut self, v: &[f64], s: Settings);
    fn tick(&mut self, x: Frame) -> Frame;
    fn keyed(&mut self, x: Frame, _key: Frame) -> Frame {
        self.tick(x)
    }
    fn reset(&mut self);
    /// Called only after at least 1024 consecutive zero inputs.
    fn at_rest(&self) -> bool {
        true
    }
    fn has_pending_echo(&self) -> bool {
        false
    }
    /// The song begins to play.
    fn begin(&mut self) {}
    /// The highest values since the last call.
    fn seen(&mut self) -> Seen {
        Seen::default()
    }
}

/// See [`Meters`].
#[derive(Clone, Copy, Default)]
struct Seen {
    level: f32,
    reduction: f32,
}

struct Processor<D> {
    shared: Arc<Shared>,
    values: Box<[f64]>,
    revisions: Box<[u64]>,
    settings: Settings,
    capture: usize,
    quiet: usize,
    playing: bool,
    /// The frames of the slice so far, and its values.
    frames: usize,
    slice: Slice,
    detector: Option<Box<[[f32; moss_audio_engine::MAX_BLOCK]; 2]>>,
    connected: bool,
    dsp: D,
}

fn processor<D: Dsp + 'static>(shared: &Arc<Shared>, rate: f64, dsp: D) -> Box<dyn AudioProcessor> {
    Box::new(Processor {
        shared: shared.clone(),
        values: shared.knobs.iter().map(|k| k.manual.get()).collect(),
        revisions: vec![0; shared.knobs.len()].into_boxed_slice(),
        settings: Settings {
            rate,
            bpm: 0.,
            glide: 0,
        },
        detector: matches!(shared.effect, Effect::Compressor | Effect::Gate)
            .then(|| Box::new([[0.; moss_audio_engine::MAX_BLOCK]; 2])),
        connected: false,
        capture: 0,
        quiet: 0,
        playing: false,
        frames: 0,
        slice: Slice::default(),
        dsp,
    })
}

impl<D: Dsp> Processor<D> {
    fn update(&mut self, bpm: f64) -> bool {
        let bpm = if bpm.is_finite() {
            bpm.clamp(20., 400.)
        } else {
            120.
        };
        let mut change = self.settings.glide == 0
            || (self.shared.effect == Effect::Delay && self.settings.bpm != bpm);
        self.settings.bpm = bpm;
        for (i, k) in self.shared.knobs.iter().enumerate() {
            if let Some(value) = k.manual.changed(&mut self.revisions[i]) {
                k.heard.store(value.to_bits(), Relaxed);
                change |= self.values[i] != value;
                self.values[i] = value;
            }
        }
        change
    }

    fn automate(&mut self, note: &NoteEvent) -> bool {
        let NoteKind::Parameter { id, value } = note.kind else {
            return false;
        };
        let params = self.shared.effect.parameters();
        let Some(i) = params.iter().position(|p| u32::from(p.id) == id) else {
            return false;
        };
        let v = params[i].from_unit(value.into());
        if params[i].fixed || v == self.values[i] {
            return false;
        }
        self.values[i] = v;
        self.shared.knobs[i].heard.store(v.to_bits(), Relaxed);
        true
    }

    fn capture(&mut self, l: &[f32], r: &[f32]) {
        if self.shared.requested.swap(false, Relaxed) {
            self.capture = self.settings.rate as usize;
        }
        if self.capture == 0 {
            return;
        }
        let n = l.len().min(self.capture);
        let start = self.shared.written.load(Relaxed) as usize;
        for i in 0..n {
            let at = (start + i) % RING;
            self.shared.history[at].store((l[i] * 0.5 + r[i] * 0.5).to_bits(), Relaxed);
            if let Some(side) = self.shared.sides.get(at) {
                side.store((l[i] * 0.5 - r[i] * 0.5).to_bits(), Relaxed);
            }
        }
        self.capture -= n;
        self.shared.written.store(
            if self.capture == 0 {
                0
            } else {
                (start + n) as u64
            },
            Release,
        );
    }

    /// Takes a piece of a block, which ends with it or with a slice, into both.
    fn close(&mut self, frames: usize, [l, r, a, b]: [f32; 4], block: &mut [f32; 6]) {
        let Seen { level, reduction } = self.dsp.seen();
        for (most, now) in block.iter_mut().zip([l, r, a, b, level, reduction]) {
            *most = most.max(now);
        }
        if self.shared.slices.is_empty() {
            return;
        }
        self.slice.merge(Slice {
            input: l.max(r),
            output: a.max(b),
            level,
            reduction,
        });
        self.frames += frames;
        if self.frames < Slice::FRAMES {
            return;
        }
        self.frames = 0;
        let slice = std::mem::take(&mut self.slice);
        let end = self.shared.sliced.load(Relaxed);
        let place = &self.shared.slices[(end % SLICES as u64) as usize];
        let values = [slice.input, slice.output, slice.level, slice.reduction];
        fence(Release); // A reader that sees an overwrite must see the preceding count.
        for (place, value) in place.iter().zip(values) {
            place.store(value.to_bits(), Relaxed);
        }
        self.shared.sliced.store(end + 1, Release);
    }
}

impl<D: Dsp> AudioProcessor for Processor<D> {
    fn has_pending_echo(&self) -> bool {
        self.dsp.has_pending_echo()
    }
    fn latency(&self) -> u32 {
        self.shared.latency()
    }
    /// The knobs stay where a curve has put them. The engine only tells changes.
    fn silence(&mut self) {
        self.dsp.reset();
        self.playing = false;
        self.settings.glide = 0;
        self.quiet = 0;
        self.shared.written.store(0, Release);
        for peak in &self.shared.peaks {
            peak.store(0, Relaxed);
        }
    }

    fn side_chain(&mut self, l: &[f32], r: &[f32]) {
        if let Some(buffer) = &mut self.detector {
            buffer[0][..l.len()].copy_from_slice(l);
            buffer[1][..r.len()].copy_from_slice(r);
            self.connected = true;
        }
    }

    fn process(
        &mut self,
        t: &Transport,
        mut notes: &[NoteEvent],
        _: Instant,
        l: &mut [f32],
        r: &mut [f32],
    ) {
        let mut dirty = self.update(t.bpm);
        let connected = std::mem::take(&mut self.connected);
        if t.playing && !self.playing {
            self.dsp.begin();
        }
        self.playing = t.playing;
        let mut block = [0f32; 6];
        let mut piece = [0f32; 4];
        // Where this piece begins, and where its slice is full.
        let mut start = 0;
        let mut full = Slice::FRAMES - self.frames;
        for i in 0..l.len() {
            if i == full {
                self.close(i - start, piece, &mut block);
                piece = [0.; 4];
                (start, full) = (i, i + Slice::FRAMES);
            }
            while let Some((note, rest)) = notes.split_first() {
                if note.offset as usize > i {
                    break;
                }
                dirty |= self.automate(note);
                notes = rest;
            }
            if dirty {
                self.dsp.configure(&self.values, self.settings);
                self.settings.glide = (self.settings.rate * 0.020).round() as usize;
                self.quiet = 0;
                dirty = false;
            }
            let key = self.detector.as_deref().filter(|_| connected);
            let x = [clean(l[i]), clean(r[i])];
            // Check at fixed sample intervals, independent of callback size.
            // Allow two complete tap fades before pausing a silent processor.
            if x == [0.; 2] && key.is_none() {
                if self.quiet == usize::MAX {
                    l[i] = 0.;
                    r[i] = 0.;
                    continue;
                }
                self.quiet += 1;
                if self.quiet.is_multiple_of(1024)
                    && self.quiet >= 2 * self.settings.glide
                    && self.dsp.at_rest()
                {
                    self.quiet = usize::MAX;
                }
            } else {
                self.quiet = 0;
            }
            let y = match key {
                Some(k) => self.dsp.keyed(
                    x.map(f64::from),
                    [clean(k[0][i]), clean(k[1][i])].map(f64::from),
                ),
                None => self.dsp.tick(x.map(f64::from)),
            }
            .map(|v| clean(v as f32));
            l[i] = y[0];
            r[i] = y[1];
            piece[0] = piece[0].max(x[0].abs());
            piece[1] = piece[1].max(x[1].abs());
            piece[2] = piece[2].max(y[0].abs());
            piece[3] = piece[3].max(y[1].abs());
        }
        self.close(l.len() - start, piece, &mut block);
        for (p, v) in self.shared.peaks.iter().zip(block) {
            p.store(v.to_bits(), Relaxed);
        }
        self.capture(l, r);
    }
}

fn clean(x: f32) -> f32 {
    if x.is_finite() && x.abs() > 1e-25 {
        x
    } else {
        0.
    }
}
fn flush(x: f64) -> f64 {
    if x.abs() > 1e-30 { x } else { 0. }
}
fn db(x: f64) -> f64 {
    (x * std::f64::consts::LOG2_10 / 20.).exp2()
}
fn millis(ms: f64, rate: f64) -> usize {
    (ms * 0.001 * rate).round() as usize
}

/// Lower cutoffs let a filter ring in silence for minutes.
const LOWEST_CUTOFF: f64 = 10.;

fn pole(hz: f64, rate: f64) -> f64 {
    1. - (-std::f64::consts::TAU * hz / rate).exp()
}

/// Interpolate in the DSP's working units. The last step lands exactly on target.
struct Ramp<const N: usize> {
    value: [f64; N],
    target: [f64; N],
    step: [f64; N],
    left: usize,
}

impl<const N: usize> Default for Ramp<N> {
    fn default() -> Self {
        Self {
            value: [0.; N],
            target: [0.; N],
            step: [0.; N],
            left: 0,
        }
    }
}
impl<const N: usize> Ramp<N> {
    fn set(&mut self, target: [f64; N], frames: usize) {
        if frames == 0 {
            self.value = target;
        } else if self.target == target {
            return;
        } else {
            self.step = std::array::from_fn(|i| (target[i] - self.value[i]) / frames as f64);
        }
        self.target = target;
        self.left = frames;
    }
    fn next(&mut self) -> &[f64; N] {
        if self.left != 0 {
            self.left -= 1;
            if self.left == 0 {
                self.value = self.target;
            } else {
                for i in 0..N {
                    self.value[i] += self.step[i];
                }
            }
        }
        &self.value
    }
}

#[cfg(test)]
mod tests;
