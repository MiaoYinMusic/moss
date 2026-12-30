//! How loud a sound is before and behind the curve of a Compressor, for Match Loudness.

use crate::Frame;
use moss_sound_kit::level::{KFilter, lufs};
use std::sync::Arc;
use std::sync::atomic::{
    AtomicBool, AtomicU32, AtomicU64,
    Ordering::{Acquire, Relaxed, Release},
    fence,
};

/// Weighted sums over 0.1 seconds: of the sound, of what the curve leaves of it, and of their
/// product. From these three follows the loudness at each Makeup Gain and each Mix.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Piece {
    pub dry: f32,
    pub both: f32,
    pub wet: f32,
}

/// 6 seconds.
const PIECES: usize = 60;

/// What the audio thread writes for whoever asks.
pub(crate) struct Pieces {
    wanted: AtomicBool,
    ring: Box<[[AtomicU32; 3]]>,
    written: AtomicU64,
}

impl Default for Pieces {
    fn default() -> Self {
        Self {
            wanted: AtomicBool::new(false),
            ring: (0..PIECES).map(|_| Default::default()).collect(),
            written: AtomicU64::new(0),
        }
    }
}

impl Pieces {
    /// Those behind the first `seen`, as [`crate::Controls::since`] does it. It makes the audio
    /// thread listen until the ring is full again.
    pub fn since(&self, seen: u64, into: &mut Vec<Piece>) -> u64 {
        self.wanted.store(true, Relaxed);
        let before = into.len();
        loop {
            into.truncate(before);
            let end = self.written.load(Acquire);
            // A Compressor that was started anew has written fewer than its reader has seen.
            let seen = if seen > end { 0 } else { seen };
            let first = seen.max(end.saturating_sub(PIECES as u64 - 1));
            for i in first..end {
                let of = &self.ring[(i % PIECES as u64) as usize];
                let [dry, both, wet] = of.each_ref().map(|v| f32::from_bits(v.load(Relaxed)));
                into.push(Piece { dry, both, wet });
            }
            fence(Acquire);
            if self.written.load(Relaxed) - first < PIECES as u64 {
                return end;
            }
        }
    }
}

/// The audio thread's half. It works only while somebody asks.
pub(super) struct Listener {
    pieces: Arc<Pieces>,
    /// Of the sound and of what is left of it, both for each side.
    filters: [[KFilter; 2]; 2],
    /// Frames in a piece, in this one so far, and until nobody asks any more.
    piece: usize,
    frames: usize,
    left: usize,
    sums: [f64; 3],
}

impl Listener {
    pub fn new(rate: f64, pieces: Arc<Pieces>) -> Self {
        Self {
            pieces,
            filters: [[KFilter::new(rate); 2]; 2],
            piece: (rate * 0.1).round() as usize,
            frames: 0,
            left: 0,
            sums: [0.; 3],
        }
    }

    pub fn is_on(&self) -> bool {
        self.left > 0
    }

    /// Asked now and then.
    pub fn look(&mut self) {
        if self.pieces.wanted.swap(false, Relaxed) {
            if self.left == 0 {
                self.clear();
            }
            self.left = PIECES * self.piece;
        }
    }

    /// The sound, and what the curve has left of each side.
    pub fn add(&mut self, x: Frame, left: Frame) {
        for side in 0..2 {
            let dry = self.filters[0][side].push(x[side]);
            let wet = self.filters[1][side].push(x[side] * left[side]);
            self.sums[0] += dry * dry;
            self.sums[1] += dry * wet;
            self.sums[2] += wet * wet;
        }
        self.left -= 1;
        self.frames += 1;
        if self.frames < self.piece {
            return;
        }
        self.frames = 0;
        let end = self.pieces.written.load(Relaxed);
        let place = &self.pieces.ring[(end % PIECES as u64) as usize];
        fence(Release); // A reader that sees an overwrite must see the preceding count.
        for (place, sum) in place.iter().zip(&mut self.sums) {
            let mean = std::mem::take(sum) / self.piece as f64;
            place.store((mean as f32).to_bits(), Relaxed);
        }
        self.pieces.written.store(end + 1, Release);
    }

    pub fn clear(&mut self) {
        self.filters.iter_mut().flatten().for_each(KFilter::clear);
        (self.frames, self.sums) = (0, [0.; 3]);
    }
}

/// The Makeup Gain in dB with which a Compressor at this Mix, from 0 to 1, is as loud as the sound
/// without it. It compares the same moments, those that ITU-R BS.1770 counts in the sound without
/// it: blocks of 0.4 seconds behind both gates. `None` if there was no sound, or if the Compressor
/// leaves none of it.
pub fn matching_makeup(pieces: &[Piece], mix: f64) -> Option<f64> {
    let block = |pieces: &[Piece]| {
        let sum = |of: fn(&Piece) -> f32| pieces.iter().map(|it| f64::from(of(it))).sum::<f64>();
        [sum(|it| it.dry), sum(|it| it.both), sum(|it| it.wet)].map(|sum| 0.25 * sum)
    };
    let blocks: Vec<_> = pieces.windows(4).map(block).collect();
    let over = |gate: f64| {
        let heard = blocks.iter().filter(move |[dry, ..]| lufs(*dry) > gate);
        heard.fold([0.; 4], |[n, x, both, y], block| {
            [n + 1., x + block[0], both + block[1], y + block[2]]
        })
    };
    let [n, dry, ..] = over(-70.);
    let [_, dry, both, wet] = over((lufs(dry / n) - 10.).max(-70.));
    // (1 - mix)² dry + 2 (1 - mix) mix gain both + (mix gain)² wet = dry
    let (a, b) = (mix * mix * wet, (1. - mix) * mix * both);
    let c = ((1. - mix) * (1. - mix) - 1.) * dry;
    let makeup = 20. * (((b * b - a * c).sqrt() - b) / a).log10();
    // Silence and a Mix of 0 give no number.
    makeup.is_finite().then_some(makeup)
}
