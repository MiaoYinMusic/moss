//! Built-in effects. The parameter tables, knob laws and DSP are part of the song format.
//! Values are plain except for normalized engine events. Meters show block peaks in
//! linear units and the greatest gain reduction in dB during that block. [`Slice`]s show the
//! same over time.

mod cells;
mod delay;
mod ducker;
mod dynamics;
mod eq;
mod gain;
mod parameter;
mod presets;
mod reverb;

pub use delay::{Echo, delay_echoes, delay_times};
pub use dynamics::{
    Loudness, Piece, TRUE_PEAK_PHASES, answer, compressor_curve, compressor_knee, matching_makeup,
    side_filter_response,
};
pub use eq::{EqChannels, EqCurve, EqType};
pub use gain::gain_matrix;
pub use moss_sound_kit::{Kind, Parameter, Unit, level::KFilter, level::lufs};
pub use parameter::{Effect, EqBand};
pub use presets::{CATEGORIES, Preset};
pub use reverb::{Echoes, reverb_cuts, reverb_decay, reverb_echoes, reverb_wash};

use dynamics::{Board, Pieces};
use moss_audio_engine::{AudioProcessor, NoteEvent, NoteKind, Transport};
use moss_sound_kit::{Manual, sample_rate_or_default};
use std::sync::{
    Arc,
    atomic::{
        AtomicBool, AtomicI64, AtomicU32, AtomicU64,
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
    /// Freeze holds a sound.
    pub held: bool,
}

/// The highest values of [`Slice::FRAMES`] frames of any effect but an EQ and a Reverb, in the
/// units of [`Meters`]. The input is that of now, the output comes later by the latency. Play,
/// Stop and a jump end a slice early, so that each lies at one place of the song.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Slice {
    /// The frame of the song that its first input belongs to. `None` while the song stands.
    pub at: Option<i64>,
    pub input: f32,
    pub output: f32,
    pub level: f32,
    pub reduction: f32,
}

impl Slice {
    pub const FRAMES: usize = 256;

    /// Takes in what comes behind it.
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

/// A [`Slice`] on its way to the reader.
#[derive(Default)]
struct Kept {
    /// [`STANDING`] without a place.
    at: AtomicI64,
    values: [AtomicU32; 4],
}

const STANDING: i64 = i64::MIN;

struct Shared {
    /// See [`Controls::number`].
    number: u64,
    effect: Effect,
    knobs: Box<[Knob]>,
    rate: f64,
    /// Goes up with each knob that somebody turns, so that a block need not look at all of them.
    turns: AtomicU64,
    /// See [`Controls::only_move`].
    only_move: AtomicBool,
    peaks: [AtomicU32; 6],
    held: AtomicBool,
    /// Where each number stands in the table, by its id. An EQ gets hundreds of events in a
    /// block after a jump.
    places: Box<[Option<u8>]>,
    requested: AtomicBool,
    history: Box<[AtomicU32]>,
    /// The sound that has come in, only for an EQ.
    input: Box<[AtomicU32]>,
    /// Half of the difference of both sides beside `history`, only for a Gain, a Reverb and a
    /// Delay.
    sides: Box<[AtomicU32]>,
    written: AtomicU64,
    /// None for an EQ and a Reverb.
    slices: Box<[Kept]>,
    sliced: AtomicU64,
    /// Those before this one are of another song.
    first: AtomicU64,
    /// Only for a Limiter.
    loudness: Option<Arc<Board>>,
    /// Only for a Compressor.
    pieces: Option<Arc<Pieces>>,
    eq: Arc<eq::Shown>,
}

impl Shared {
    fn place(&self, id: u32) -> Option<usize> {
        self.places.get(id as usize)?.map(usize::from)
    }
    fn latency(&self) -> u32 {
        let knob = |id: u16| {
            let place = self.place(id.into());
            place.map_or(0., |place| self.knobs[place].manual.get())
        };
        dynamics::latency(self.effect, knob, self.rate) as u32
    }
}

impl Controls {
    fn knob(&self, id: u16) -> Option<&Knob> {
        Some(&self.0.knobs[self.0.place(id.into())?])
    }
    /// A write, even of the previous value, takes this parameter out of automation.
    pub fn set(&self, parameter: u16, plain: f64) {
        if let Some(k) = self.knob(parameter) {
            k.manual.set(plain);
            self.0.turns.fetch_add(1, Release);
        }
    }
    /// Tells that what turns the knobs from now on only moves them, such as the LFO of a synth.
    /// Otherwise four knobs that are set at the same moment are settings that somebody has loaded
    /// as a whole, and a Delay jumps to them.
    pub fn only_move(&self) {
        self.0.only_move.store(true, Relaxed);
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
            held: self.0.held.load(Relaxed),
        }
    }
    /// How many frames late the sound is, with the knobs of now.
    pub fn latency(&self) -> u32 {
        self.0.latency()
    }
    /// Counts the devices that this program has made, from 1 on. So a reader finds out that there
    /// is another device now, whose slices count from 0 again.
    pub fn number(&self) -> u64 {
        self.0.number
    }
    /// Another song is open, and this device goes on in it.
    pub fn begin_history(&self) {
        self.0.first.store(self.0.sliced.load(Relaxed), Relaxed);
    }
    /// How many slices are not of this song. A reader asks [`Self::since`] for none of them.
    pub fn history_begins(&self) -> u64 {
        self.0.first.load(Relaxed)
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
                let [input, output, level, reduction] = of
                    .values
                    .each_ref()
                    .map(|v| f32::from_bits(v.load(Relaxed)));
                *slice = Slice {
                    at: Some(of.at.load(Relaxed)).filter(|at| *at != STANDING),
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
    /// How loud a Limiter's sound is now, and how loud the song has been since the Limiter was
    /// made or since the last [`Self::restart_loudness`]. Stop, Play and jumps end nothing.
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
    /// Request one second of capture and read the latest available mono frames, oldest first: of
    /// a Reverb its space before Wet, of a Delay its echoes behind Wet and Ducking, of the others
    /// all that comes out.
    /// The first request after inactivity may return zero. A slow reader can miss a block.
    pub fn recent(&self, into: &mut [f32]) -> usize {
        self.read([&self.0.history], into.len(), |i, [mono]| into[i] = mono)
    }
    /// The same for what comes into an EQ. Other effects have none.
    pub fn recent_input(&self, into: &mut [f32]) -> usize {
        self.read([&self.0.input], into.len(), |i, [mono]| into[i] = mono)
    }
    /// The same for both sides of a Gain, of the space of a Reverb and of the echoes of a Delay.
    /// Others give nothing.
    pub fn recent_pair(&self, left: &mut [f32], right: &mut [f32]) -> usize {
        let rings: [&[AtomicU32]; 2] = [&self.0.history, &self.0.sides];
        self.read(rings, left.len().min(right.len()), |i, [mono, side]| {
            (left[i], right[i]) = (mono + side, mono - side);
        })
    }

    fn read<const N: usize>(
        &self,
        rings: [&[AtomicU32]; N],
        most: usize,
        mut put: impl FnMut(usize, [f32; N]),
    ) -> usize {
        if rings.iter().any(|ring| ring.is_empty()) {
            return 0;
        }
        self.0.requested.store(true, Relaxed);
        let end = self.0.written.load(Acquire);
        let n = most.min(HISTORY).min(end as usize);
        for i in 0..n {
            let at = (end as usize - n + i) % RING;
            put(i, rings.map(|ring| f32::from_bits(ring[at].load(Relaxed))));
        }
        if self.0.written.load(Acquire) != end {
            0
        } else {
            n
        }
    }

    /// What each band of an EQ hears and how far that moves it now, in dB. A band that does not
    /// listen says -120.
    pub fn bands(&self) -> [(f32, f32); 8] {
        self.0.eq.bands()
    }
    /// The highest level that a band of an EQ has heard since the last call, which can be a
    /// little above that of its sound. After a call, the band listens for a second, also if
    /// nothing moves it. `None` as long as there has been no sound.
    pub fn loudest(&self, band: usize) -> Option<f32> {
        self.0.eq.loudest(band)
    }
    /// Lets one hear only what this band of an EQ, from 0 on, works on. It ends a second after
    /// the last call, so call it again and again while it should go on.
    pub fn listen(&self, band: Option<usize>) {
        self.0.eq.listen(band);
    }
}

type Frame = [f64; 2];

/// A knob takes 20 ms to its new value.
fn glide_frames(rate: f64) -> usize {
    (rate * 0.020).round() as usize
}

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
    let parameters = effect.parameters();
    let last = parameters.iter().map(|p| p.id).max().unwrap_or(0);
    let mut places = vec![None; usize::from(last) + 1];
    for (i, p) in parameters.iter().enumerate() {
        places[usize::from(p.id)] = u8::try_from(i).ok();
    }
    let ring = |frames| (0..frames).map(|_| AtomicU32::new(0)).collect();
    let has_slices = !matches!(effect, Effect::Eq | Effect::Reverb);
    let loudness = Arc::new(Board::default());
    let pieces = Arc::new(Pieces::default());
    static MADE: AtomicU64 = AtomicU64::new(0);
    let shared = Arc::new(Shared {
        number: MADE.fetch_add(1, Relaxed) + 1,
        effect,
        knobs,
        rate,
        turns: AtomicU64::new(0),
        only_move: AtomicBool::new(false),
        peaks: Default::default(),
        held: AtomicBool::new(false),
        places: places.into(),
        requested: AtomicBool::new(false),
        history: ring(RING),
        input: ring(if effect == Effect::Eq { RING } else { 0 }),
        sides: ring(match effect {
            Effect::Gain | Effect::Reverb | Effect::Delay => RING,
            _ => 0,
        }),
        written: AtomicU64::new(0),
        slices: (0..if has_slices { SLICES } else { 0 })
            .map(|_| Kept::default())
            .collect(),
        sliced: AtomicU64::new(0),
        first: AtomicU64::new(0),
        loudness: (effect == Effect::Limiter).then(|| loudness.clone()),
        pieces: (effect == Effect::Compressor).then(|| pieces.clone()),
        eq: Arc::default(),
    });
    let processor = match effect {
        Effect::Gain => processor(&shared, rate, gain::Gain::default()),
        Effect::Eq => processor(&shared, rate, eq::Eq::new(rate, shared.eq.clone())),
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
    /// Whether the song plays.
    playing: bool,
    /// Zero means initialise immediately, including after a transport reset.
    glide: usize,
    /// Somebody has given it other settings as a whole, such as a preset. Nobody has turned a
    /// knob then, so nothing goes on a way that is heard.
    is_other: bool,
}

/// No hand turns so many knobs at the same moment.
const AS_A_WHOLE: usize = 4;

trait Dsp: Send {
    /// Settings count from the next multiple of this many frames. Above 1, `run` works in place
    /// of `tick`: a control that costs much is then worked out once for each cell.
    const CELL: usize = 1;
    /// Called once for each callback, for a device whose cells lie on the song. `song` is the
    /// place of the song that is heard in the next frame, while it plays, and `clock` where the
    /// device takes it to be. If this gives a place, the device goes on from there with a new
    /// cell.
    fn begin_cells(&mut self, _song: Option<i64>, _clock: i64) -> Option<i64> {
        None
    }
    /// For a device that works frame by frame, but does something in steps: which place of the
    /// song is heard in the next frame, if it plays. Called before each block.
    fn begin(&mut self, _song: Option<i64>) {}
    /// The same after it has slept, before the sound or a knob wakes it: `song` can be any place.
    fn wake(&mut self, song: Option<i64>) {
        self.begin(song);
    }
    /// Before each block, also while the effect sleeps: what a window wants to know.
    fn show(&mut self, _frames: usize) {}
    fn configure(&mut self, v: &[f64], s: Settings);
    fn tick(&mut self, x: Frame) -> Frame;
    /// Works in place on a part of one cell. `clock` counts the frames since the start or the
    /// last `silence`, also while the device sleeps. Behind an effect with latency, a song begins
    /// below 0. A callback can cut a cell anywhere, so nothing may depend on where a part begins
    /// or ends.
    fn run(&mut self, _clock: i64, _l: &mut [f32], _r: &mut [f32]) {
        unreachable!("this device works frame by frame");
    }
    /// What `Controls::recent` shows of the part that has just run.
    fn picture(&self, i: usize, l: &[f32], r: &[f32]) -> [f32; 2] {
        [l[i], r[i]]
    }
    /// Whether another tempo is another sound with these settings.
    fn listens_to_tempo(&self, _v: &[f64]) -> bool {
        false
    }
    /// The same for Play and Stop.
    fn listens_to_transport(&self, _v: &[f64]) -> bool {
        false
    }
    fn keyed(&mut self, x: Frame, _key: Frame) -> Frame {
        self.tick(x)
    }
    /// Whether the side chain changes anything now.
    fn hears_key(&self) -> bool {
        true
    }
    fn reset(&mut self);
    /// A device with cells is at rest and is not run until it hears something again.
    fn sleep(&mut self) {
        self.reset();
    }
    /// Called only after at least 1024 consecutive zero inputs. A device with cells is asked
    /// after each cell of them, and is told before it sleeps. From then on it must give silence
    /// for silence, because it may wake a few frames before the first sound.
    fn at_rest(&self) -> bool {
        true
    }
    fn has_pending_echo(&self) -> bool {
        false
    }
    /// The highest values since the last call.
    fn seen(&mut self) -> Seen {
        Seen::default()
    }
    fn is_held(&self) -> bool {
        false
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
    turns: u64,
    settings: Settings,
    capture: usize,
    quiet: usize,
    /// Only for devices with cells: the frames so far, and whether settings wait for a cell.
    clock: i64,
    waiting: bool,
    /// The frames of the slice so far, and its values.
    frames: usize,
    slice: Slice,
    detector: Option<Box<[[f32; moss_audio_engine::MAX_BLOCK]; 2]>>,
    connected: bool,
    /// Frames by which the sound is later than the position in the transport.
    late: i64,
    dsp: D,
}

fn processor<D: Dsp + 'static>(shared: &Arc<Shared>, rate: f64, dsp: D) -> Box<dyn AudioProcessor> {
    Box::new(Processor {
        shared: shared.clone(),
        values: shared.knobs.iter().map(|k| k.manual.get()).collect(),
        revisions: vec![0; shared.knobs.len()].into_boxed_slice(),
        turns: 0,
        settings: Settings {
            rate,
            bpm: 0.,
            playing: false,
            glide: 0,
            is_other: false,
        },
        detector: matches!(
            shared.effect,
            Effect::Compressor | Effect::Gate | Effect::Eq
        )
        .then(|| Box::new([[0.; moss_audio_engine::MAX_BLOCK]; 2])),
        connected: false,
        late: 0,
        capture: 0,
        quiet: 0,
        clock: 0,
        waiting: false,
        frames: 0,
        slice: Slice::default(),
        dsp,
    })
}

impl<D: Dsp> Processor<D> {
    fn update(&mut self, t: &Transport) -> bool {
        let bpm = if t.bpm.is_finite() {
            t.bpm.clamp(20., 400.)
        } else {
            120.
        };
        let mut change = self.settings.glide == 0
            || self.settings.bpm != bpm && self.dsp.listens_to_tempo(&self.values)
            || self.settings.playing != t.playing && self.dsp.listens_to_transport(&self.values);
        self.settings.bpm = bpm;
        self.settings.playing = t.playing;
        let turns = self.shared.turns.load(Acquire);
        if self.turns == turns {
            return change;
        }
        self.turns = turns;
        let mut turned = 0;
        for (i, k) in self.shared.knobs.iter().enumerate() {
            if let Some(value) = k.manual.changed(&mut self.revisions[i]) {
                k.heard.store(value.to_bits(), Relaxed);
                turned += usize::from(self.values[i] != value);
                self.values[i] = value;
            }
        }
        change |= turned > 0;
        let is_whole = turned >= AS_A_WHOLE && !self.shared.only_move.load(Relaxed);
        self.settings.is_other |= is_whole;
        change
    }

    fn automate(&mut self, note: &NoteEvent) -> bool {
        let NoteKind::Parameter { id, value } = note.kind else {
            return false;
        };
        let Some(i) = self.shared.place(id) else {
            return false;
        };
        let parameter = self.shared.knobs[i].manual.param;
        let v = parameter.from_unit(value.into());
        if parameter.fixed || v == self.values[i] {
            return false;
        }
        self.values[i] = v;
        self.shared.knobs[i].heard.store(v.to_bits(), Relaxed);
        true
    }

    /// Whether somebody wants to see the sound.
    fn is_watched(&mut self) -> bool {
        if self.shared.requested.swap(false, Relaxed) {
            self.capture = self.settings.rate as usize;
        }
        self.capture != 0
    }

    /// The next frames of a ring, if this effect has it.
    fn write(&self, ring: &[AtomicU32], frames: usize, sound: impl Fn(usize) -> f32) {
        if ring.is_empty() {
            return;
        }
        let start = self.shared.written.load(Relaxed) as usize;
        for i in 0..frames.min(self.capture) {
            ring[(start + i) % RING].store(sound(i).to_bits(), Relaxed);
        }
    }

    fn capture(&mut self, frames: usize, sound: impl Fn(&D, usize) -> [f32; 2]) {
        let n = frames.min(self.capture);
        if n == 0 {
            return;
        }
        let half = |i| sound(&self.dsp, i).map(|x| x * 0.5);
        self.write(&self.shared.history, n, |i| half(i)[0] + half(i)[1]);
        self.write(&self.shared.sides, n, |i| half(i)[0] - half(i)[1]);
        let start = self.shared.written.load(Relaxed) as usize;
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

    /// The next frame belongs to this place of the song.
    fn go_on(&mut self, song: Option<i64>) {
        let next = self.slice.at.map(|at| at + self.frames as i64);
        // The engine rounds the place of each block to a frame.
        let goes_on = match (next, song) {
            (Some(next), Some(song)) => next.abs_diff(song) <= 2,
            (next, song) => next == song,
        };
        if goes_on {
            return;
        }
        if self.frames != 0 {
            self.publish();
        }
        self.slice.at = song;
    }

    /// Takes a piece of a block, which ends with it or with a slice, into both.
    fn close(&mut self, frames: usize, [l, r, a, b]: [f32; 4], seen: Seen, block: &mut [f32; 6]) {
        let Seen { level, reduction } = seen;
        for (most, now) in block.iter_mut().zip([l, r, a, b, level, reduction]) {
            *most = most.max(now);
        }
        if self.shared.slices.is_empty() {
            return;
        }
        self.slice.merge(Slice {
            at: None,
            input: l.max(r),
            output: a.max(b),
            level,
            reduction,
        });
        self.frames += frames;
        if self.frames == Slice::FRAMES {
            self.publish();
        }
    }

    /// Gives the slice to the reader and begins the one behind it.
    fn publish(&mut self) {
        let frames = std::mem::take(&mut self.frames) as i64;
        let next = Slice {
            at: self.slice.at.map(|at| at + frames),
            ..Slice::default()
        };
        let slice = std::mem::replace(&mut self.slice, next);
        let end = self.shared.sliced.load(Relaxed);
        let place = &self.shared.slices[(end % SLICES as u64) as usize];
        let values = [slice.input, slice.output, slice.level, slice.reduction];
        fence(Release); // A reader that sees an overwrite must see the preceding count.
        place.at.store(slice.at.unwrap_or(STANDING), Relaxed);
        for (place, value) in place.values.iter().zip(values) {
            place.store(value.to_bits(), Relaxed);
        }
        self.shared.sliced.store(end + 1, Release);
    }
}

impl<D: Dsp> Processor<D> {
    /// The same as `process`, for a device with cells.
    fn process_cells(
        &mut self,
        t: &Transport,
        mut notes: &[NoteEvent],
        l: &mut [f32],
        r: &mut [f32],
    ) {
        const ASLEEP: usize = usize::MAX;
        self.waiting |= self.update(t);
        let song = t.playing.then_some(t.position_samples - self.late);
        let place = self.dsp.begin_cells(song, self.clock);
        self.clock = place.unwrap_or(self.clock);
        self.go_on(song);
        let is_watched = self.is_watched();
        let mut peaks = [0f32; 6];
        let mut from = 0;
        while from < l.len() {
            let at = self.clock.rem_euclid(D::CELL as i64) as usize;
            if at == 0 || from == 0 && place.is_some() {
                while let Some((note, rest)) = notes.split_first() {
                    if note.offset as usize > from {
                        break;
                    }
                    self.waiting |= self.automate(note);
                    notes = rest;
                }
                if self.quiet != ASLEEP && self.quiet >= D::CELL && self.dsp.at_rest() {
                    self.dsp.sleep();
                    self.quiet = ASLEEP;
                }
                if std::mem::take(&mut self.waiting) {
                    self.dsp.configure(&self.values, self.settings);
                    self.settings.glide = glide_frames(self.settings.rate);
                    self.settings.is_other = false;
                }
            }
            let to = l.len().min(from + D::CELL - at);
            let to = to.min(from + Slice::FRAMES - self.frames);
            let (l, r) = (&mut l[from..to], &mut r[from..to]);
            for x in l.iter_mut().chain(&mut *r) {
                *x = clean(*x);
            }
            let input = [peak(l), peak(r)];
            if input != [0.; 2] {
                self.quiet = 0;
            } else if self.quiet != ASLEEP {
                self.quiet += to - from;
            }
            let is_asleep = self.quiet == ASLEEP;
            if !is_asleep {
                self.dsp.run(self.clock, l, r);
                for x in l.iter_mut().chain(&mut *r) {
                    *x = clean(*x);
                }
            }
            let seen = match is_asleep {
                true => Seen::default(),
                false => self.dsp.seen(),
            };
            let piece = [input[0], input[1], peak(l), peak(r)];
            self.close(to - from, piece, seen, &mut peaks);
            if is_watched {
                self.capture(l.len(), |dsp, i| match is_asleep {
                    true => [0.; 2],
                    false => dsp.picture(i, l, r),
                });
            }
            self.clock += (to - from) as i64;
            from = to;
        }
        // The rest lies inside a cell and counts from the next one.
        for note in notes {
            self.waiting |= self.automate(note);
        }
        self.shared.held.store(self.dsp.is_held(), Relaxed);
        for (p, v) in self.shared.peaks.iter().zip(peaks) {
            p.store(v.to_bits(), Relaxed);
        }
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
        if self.frames != 0 {
            self.publish();
        }
        self.dsp.reset();
        self.settings.playing = false;
        self.settings.glide = 0;
        self.quiet = 0;
        self.clock = 0;
        self.shared.written.store(0, Release);
        self.shared.held.store(false, Relaxed);
        for peak in &self.shared.peaks {
            peak.store(0, Relaxed);
        }
    }

    fn sound_is_late(&mut self, frames: usize) {
        self.late = frames as i64;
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
        if D::CELL > 1 {
            return self.process_cells(t, notes, l, r);
        }
        let mut dirty = self.update(t);
        let connected = std::mem::take(&mut self.connected);
        let song = t.playing.then_some(t.position_samples - self.late);
        self.dsp.begin(song);
        self.go_on(song);
        self.dsp.show(l.len());
        let is_watched = self.is_watched();
        if is_watched {
            let mono = |i| clean(l[i]) * 0.5 + clean(r[i]) * 0.5;
            self.write(&self.shared.input, l.len(), mono);
        }
        let mut block = [0f32; 6];
        let mut piece = [0f32; 4];
        // Where this piece begins, and where its slice is full.
        let mut start = 0;
        let mut full = Slice::FRAMES - self.frames;
        for i in 0..l.len() {
            if i == full {
                let seen = self.dsp.seen();
                self.close(i - start, piece, seen, &mut block);
                piece = [0.; 4];
                (start, full) = (i, i + Slice::FRAMES);
            }
            let mut was_asleep = self.quiet == usize::MAX;
            while let Some((note, rest)) = notes.split_first() {
                if note.offset as usize > i {
                    break;
                }
                dirty |= self.automate(note);
                notes = rest;
            }
            if dirty {
                if was_asleep {
                    self.dsp.wake(song.map(|song| song + i as i64));
                    was_asleep = false;
                }
                self.dsp.configure(&self.values, self.settings);
                self.settings.glide = glide_frames(self.settings.rate);
                self.settings.is_other = false;
                self.quiet = 0;
                dirty = false;
            }
            let key = self.detector.as_deref();
            let key = key.filter(|_| connected && self.dsp.hears_key());
            let key = key.map(|k| [clean(k[0][i]), clean(k[1][i])]);
            let x = [clean(l[i]), clean(r[i])];
            // Check at fixed sample intervals, independent of callback size.
            // Allow two complete tap fades before pausing a silent processor.
            if x == [0.; 2] && key.is_none_or(|key| key == [0.; 2]) {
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
            if was_asleep {
                self.dsp.wake(song.map(|song| song + i as i64));
            }
            let y = match key {
                Some(key) => self.dsp.keyed(x.map(f64::from), key.map(f64::from)),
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
        let seen = self.dsp.seen();
        self.close(l.len() - start, piece, seen, &mut block);
        for (p, v) in self.shared.peaks.iter().zip(block) {
            p.store(v.to_bits(), Relaxed);
        }
        if is_watched {
            self.capture(l.len(), |dsp, i| dsp.picture(i, l, r));
        }
    }
}

/// The greatest sample. There is no NaN in what has been through `clean`.
fn peak(x: &[f32]) -> f32 {
    let mut lanes = [0f32; 8];
    let (chunks, rest) = x.as_chunks::<8>();
    for chunk in chunks {
        for (peak, x) in lanes.iter_mut().zip(chunk) {
            *peak = if x.abs() > *peak { x.abs() } else { *peak };
        }
    }
    rest.iter().chain(&lanes).fold(0., |a, x| a.max(x.abs()))
}

/// The engine plays nothing louder either, and in a loop it could get too large for its number.
fn clean(x: f32) -> f32 {
    if moss_audio_engine::is_usable(x) && x.abs() > 1e-25 {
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
