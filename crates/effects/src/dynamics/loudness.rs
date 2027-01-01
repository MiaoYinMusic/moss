//! How loud the song has been behind a Limiter, after ITU-R BS.1770 and EBU Tech 3341.

use crate::Frame;
use moss_sound_kit::level::{KFilter, lufs};
use std::sync::Arc;
use std::sync::atomic::{
    AtomicBool, AtomicU32,
    Ordering::{Acquire, Relaxed, Release},
};

/// Momentary and short-term are what one hears now. The others are of all that the song has
/// played since the Limiter was made, or since somebody has begun again. Stop, Play and jumps end
/// nothing, and neither silence counts nor what sounds while the song stands.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Loudness {
    /// LUFS of the last 0.4 and 3 seconds, and of all with both gates. Silence is negative
    /// infinity.
    pub momentary: f64,
    pub short_term: f64,
    pub integrated: f64,
    /// Linear. At most the ceiling, and with music never too low. Only noise that is loud right up
    /// to half the rate can pass the ceiling between the samples, by 0.2 dB. With Delta it is
    /// the highest output sample magnitude.
    pub true_peak: f32,
    /// dB, positive for attenuation.
    pub reduction: f32,
}

const LOWEST: f64 = -70.;
const WIDTH: f64 = 0.1;
const BINS: usize = 750;

/// What the audio thread writes for the window.
pub(crate) struct Board {
    momentary: AtomicU32,
    short_term: AtomicU32,
    true_peak: AtomicU32,
    lowest_gain: AtomicU32,
    /// Blocks of 0.4 seconds, by their loudness in steps of 0.1 LU.
    blocks: Box<[AtomicU32]>,
    restart: AtomicBool,
}

impl Default for Board {
    fn default() -> Self {
        let none = || AtomicU32::new(f32::NEG_INFINITY.to_bits());
        Self {
            momentary: none(),
            short_term: none(),
            true_peak: AtomicU32::new(0),
            lowest_gain: AtomicU32::new(1f32.to_bits()),
            blocks: (0..BINS).map(|_| AtomicU32::new(0)).collect(),
            restart: AtomicBool::new(false),
        }
    }
}

impl Board {
    pub fn restart(&self) {
        self.restart.store(true, Release);
    }

    fn clear(&self) {
        for count in &self.blocks {
            count.store(0, Relaxed);
        }
        self.true_peak.store(0, Relaxed);
        self.lowest_gain.store(1f32.to_bits(), Relaxed);
    }

    pub fn read(&self) -> Loudness {
        let get = |value: &AtomicU32| f32::from_bits(value.load(Relaxed));
        // The audio thread can be asleep or still closing a piece from before the restart.
        if self.restart.load(Acquire) {
            return Loudness {
                momentary: get(&self.momentary).into(),
                short_term: get(&self.short_term).into(),
                integrated: f64::NEG_INFINITY,
                true_peak: 0.,
                reduction: 0.,
            };
        }
        let blocks = self.blocks.iter().enumerate();
        let blocks: Vec<_> = blocks
            .map(|(i, count)| {
                let loudness = LOWEST + (i as f64 + 0.5) * WIDTH;
                (loudness, f64::from(count.load(Relaxed)))
            })
            .collect();
        let mean = |gate: f64| {
            let (mut energy, mut count) = (0., 0.);
            for (loudness, blocks) in blocks.iter().filter(|(loudness, _)| *loudness > gate) {
                energy += blocks * 10f64.powf(loudness / 10.);
                count += blocks;
            }
            10. * (energy / f64::max(count, 1.)).log10()
        };
        Loudness {
            momentary: get(&self.momentary).into(),
            short_term: get(&self.short_term).into(),
            integrated: mean(mean(LOWEST) - 10.),
            true_peak: get(&self.true_peak),
            reduction: -20. * get(&self.lowest_gain).log10() + 0.,
        }
    }
}

/// Pieces of 0.1 seconds.
const SHORT_TERM: usize = 30;
const MOMENTARY: usize = 4;

/// The audio thread's half.
pub(super) struct Meter {
    board: Arc<Board>,
    filters: [KFilter; 2],
    /// Frames in a piece, and in this one so far.
    piece: usize,
    frames: usize,
    energy: f64,
    pieces: [f64; SHORT_TERM],
    at: usize,
    /// Pieces since the start or since Play, as many as a block needs.
    known: usize,
    is_playing: bool,
    true_peak: f64,
    lowest_gain: f64,
}

impl Meter {
    pub fn new(rate: f64, board: Arc<Board>) -> Self {
        Self {
            board,
            filters: [KFilter::new(rate); 2],
            piece: (rate * 0.1).round() as usize,
            frames: 0,
            energy: 0.,
            pieces: [0.; SHORT_TERM],
            at: 0,
            known: 0,
            is_playing: false,
            true_peak: 0.,
            lowest_gain: 1.,
        }
    }

    /// Whether what comes now is the song.
    pub fn begin(&mut self, is_playing: bool) {
        if self.is_playing != is_playing {
            self.is_playing = is_playing;
            // A block of 0.4 seconds never has something of both.
            (self.energy, self.frames, self.known) = (0., 0, 0);
            self.tell_extremes();
        }
    }

    fn tell_extremes(&self) {
        let put = |place: &AtomicU32, value: f64| place.store((value as f32).to_bits(), Relaxed);
        put(&self.board.true_peak, self.true_peak);
        put(&self.board.lowest_gain, self.lowest_gain);
    }

    #[inline]
    pub fn add(&mut self, x: Frame, true_peak: f64, gain: f64) {
        if self.board.restart.load(Relaxed) {
            self.restart();
            // Publish the cleared counts before the window can read them again.
            self.board.restart.swap(false, Release);
        }
        let [l, r] = [self.filters[0].push(x[0]), self.filters[1].push(x[1])];
        self.energy += l * l + r * r;
        if self.is_playing {
            self.true_peak = self.true_peak.max(true_peak);
            self.lowest_gain = self.lowest_gain.min(gain);
        }
        self.frames += 1;
        if self.frames == self.piece {
            self.close();
        }
    }

    #[inline(never)]
    fn close(&mut self) {
        self.pieces[self.at] = self.energy / self.piece as f64;
        (self.energy, self.frames) = (0., 0);
        self.known = (self.known + 1).min(MOMENTARY);
        let mean = |n: usize| {
            let pieces = (0..n).map(|i| self.pieces[(self.at + SHORT_TERM - i) % SHORT_TERM]);
            lufs(pieces.sum::<f64>() / n as f64)
        };
        let momentary = mean(MOMENTARY);
        let put = |place: &AtomicU32, value: f64| place.store((value as f32).to_bits(), Relaxed);
        put(&self.board.momentary, momentary);
        put(&self.board.short_term, mean(SHORT_TERM));
        self.tell_extremes();
        if self.is_playing && self.known == MOMENTARY && momentary > LOWEST {
            let i = ((momentary - LOWEST) / WIDTH) as usize;
            self.board.blocks[i.min(BINS - 1)].fetch_add(1, Relaxed);
        }
        self.at = (self.at + 1) % SHORT_TERM;
    }

    /// Counts anew. The last three seconds stay, because they are what one hears.
    pub fn restart(&mut self) {
        self.board.clear();
        (self.energy, self.frames, self.known) = (0., 0, 0);
        (self.true_peak, self.lowest_gain) = (0., 1.);
    }

    /// Before a silence that nobody hears. What was counted stays.
    pub fn clear(&mut self) {
        self.filters.iter_mut().for_each(KFilter::clear);
        self.pieces.fill(0.);
        (self.energy, self.frames, self.known) = (0., 0, 0);
        let none = f32::NEG_INFINITY.to_bits();
        self.board.momentary.store(none, Relaxed);
        self.board.short_term.store(none, Relaxed);
        self.tell_extremes();
    }

    pub fn is_silent(&self) -> bool {
        self.energy == 0.
            && self.pieces == [0.; SHORT_TERM]
            && self.filters.iter().all(KFilter::is_silent)
    }
}
