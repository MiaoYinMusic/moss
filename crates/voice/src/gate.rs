//! Whether somebody speaks, so that silence is not sent.

use crate::{FRAME, SILENCE, level};

/// How far speech is above the noise of the room, in dB.
const ABOVE: f32 = 9.;
/// The noise that is expected at most. A louder room is sent.
const LOUDEST_ROOM: f32 = -30.;
/// 2 dB in a second.
const RISE: f32 = 0.04;
/// 300 ms, so that the ends of words and short pauses are sent as well.
const HOLD: u32 = 15;

pub struct Gate {
    /// The noise of the room in dB of full scale.
    room: f32,
    open_for: u32,
}

impl Default for Gate {
    fn default() -> Self {
        Self {
            room: SILENCE - ABOVE,
            open_for: 0,
        }
    }
}

impl Gate {
    /// Give it every frame of the microphone.
    pub fn hears_speech(&mut self, samples: &[f32; FRAME]) -> bool {
        // Some microphones add a constant offset, which is no sound.
        let offset = samples.iter().sum::<f32>() / FRAME as f32;
        // `max` also turns a level that is no number into silence.
        let level = level(&samples.map(|x| x - offset)).max(SILENCE - ABOVE);
        // Fall quickly in the pauses between words and rise slowly. This
        // follows the room and not the voice.
        let step = level - self.room;
        self.room += if step < 0. { step / 4. } else { step.min(RISE) };
        self.room = self.room.min(LOUDEST_ROOM);
        self.open_for = if level > self.room + ABOVE {
            HOLD
        } else {
            self.open_for.saturating_sub(1)
        };
        self.open_for > 0
    }
}

#[cfg(test)]
mod tests;
