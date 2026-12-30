//! Where the song is, counted so that blocks of every size agree.
//!
//! The text is that of the Wave Synth, which keeps its own as long as others work on it.

use moss_audio_engine::Transport;

/// Frames in a step. Whatever is not worked out for each frame is worked out for each step,
/// and the steps lie on the song.
pub(crate) const FRAMES: usize = 32;

#[derive(Default)]
pub(crate) struct Clock {
    /// Where the song is in the next block if it does not jump, in frames. `None` while it
    /// stands still.
    next: Option<i64>,
    /// Where it began, or got the tempo that it has.
    from: Option<Transport>,
}

impl Clock {
    /// Before each block of so many frames: where it begins, and whether the song starts to
    /// play there or has jumped. Nobody says so when a bounce goes back to its start, after it
    /// has given plug-ins the time to get ready.
    ///
    /// The engine rounds the place of the song for each block anew. From where it began, or got
    /// another tempo, it is counted here.
    pub fn begin(&mut self, transport: &Transport, frames: usize, rate: f64) -> (Transport, bool) {
        let mut here = *transport;
        // Each place is rounded to a frame.
        let next = (self.next).filter(|next| next.abs_diff(here.position_samples) <= 1);
        if !here.playing {
            self.next = None;
            return (here, false);
        }
        here.position_samples = next.unwrap_or(here.position_samples);
        let from = match self.from {
            Some(from) if next.is_some() && from.bpm == here.bpm => from,
            _ => *self.from.insert(here),
        };
        let gone = (here.position_samples - from.position_samples) as f64;
        here.position_beats = from.position_beats + gone * here.bpm / (60. * rate);
        self.next = Some(here.position_samples + frames as i64);
        (here, next.is_none())
    }

    /// The next block of a song that plays counts as a start.
    pub fn forget(&mut self) {
        self.next = None;
    }
}

/// So many frames behind the start of the block, in 1/64 beats, so that small differences
/// between two computers do not matter. Each has 240 ticks, and a note that is halfway goes
/// up. It begins in the frame in which it is due, so up to one frame early, and that is nearly
/// a tick at 180 BPM. The tick before halfway goes down, so there is room for it. The odd
/// digits keep all frames off the point where the rounding turns, at each usual rate and each
/// tempo with one decimal.
pub(crate) fn place(transport: &Transport, offset: u32, rate: f64) -> u32 {
    let beats = transport.position_beats + f64::from(offset) * transport.bpm / (60. * rate);
    (beats * 64. + 0.504_123_457) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    const START: Transport = Transport {
        playing: true,
        bpm: 97.3,
        position_beats: 0.,
        time_signature: (4, 4),
        bar_start_beats: 0.,
        bar: 0,
        position_samples: 0,
        continuous_samples: 0,
        loop_beats: None,
    };

    fn at(frame: i64) -> Transport {
        Transport {
            position_samples: frame,
            position_beats: frame as f64 * 97.3 / (60. * 48000.),
            ..START
        }
    }

    #[test]
    fn blocks_of_every_size_agree_where_a_note_begins() {
        let places = |block: usize| -> Vec<u32> {
            let mut clock = Clock::default();
            let blocks = (0..48000).step_by(block).flat_map(|start| {
                // The engine is a frame off now and then.
                let told = start as i64 + i64::from(start > 0 && start / block % 3 == 1);
                let (here, _) = clock.begin(&at(told), block, 48000.);
                (0..block as u32).map(move |offset| place(&here, offset, 48000.))
            });
            blocks.take(47000).collect()
        };
        let one = places(1);
        for block in [64, 441, 512] {
            assert!(places(block) == one, "{block}");
        }
    }

    #[test]
    fn a_start_and_a_jump_are_noticed() {
        let mut clock = Clock::default();
        let mut begin = |t: &Transport| clock.begin(t, 100, 48000.).1;
        assert!(begin(&at(0)));
        assert!(!begin(&at(100)));
        assert!(!begin(&at(201)));
        assert!(begin(&at(0)));
        let still = Transport {
            playing: false,
            ..at(100)
        };
        assert!(!begin(&still));
        assert!(begin(&at(100)));
        clock.forget();
        assert!(clock.begin(&at(200), 100, 48000.).1);
    }
}
