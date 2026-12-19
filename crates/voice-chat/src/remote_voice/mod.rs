//! Decode one participant’s voice and keep it playing smoothly when packets arrive late.

use std::time::{Duration, Instant};

use crate::jitter_buffer::{FADED, JitterBuffer, Pull};
use crate::opus::{Decoder, MAX_PACKET};
use crate::{CodecError, FRAME, SILENCE, level};

/// Longer than the pauses between words.
const HOLD: Duration = Duration::from_millis(300);
/// The change of a fade in one sample: 5 ms in, 40 ms out.
const FADE_IN: f32 = 1. / 240.;
const FADE_OUT: f32 = 1. / (FADED as usize * FRAME) as f32;
/// From one frame into another, 10 ms.
const CROSS: usize = 480;
/// A louder voice is turned down to this level, in dB of full scale. A
/// damaged packet can be very loud.
const LOUDEST: f32 = -10.;
/// So many dB below the voice, nobody hears that a frame is left out.
const QUIET: f32 = 15.;

/// The receiving side of one connection.
pub struct RemoteVoice {
    jitter: JitterBuffer,
    decoder: Decoder,
    /// As it was decoded.
    last: [f32; FRAME],
    /// 0 is silence, 1 is the full voice.
    fade: f32,
    /// How far a voice that is too loud is turned down.
    gain: f32,
    /// The level of the voice in dB. It falls by 5 dB in a second.
    voice: f32,
    is_quiet: bool,
    spoke_at: Option<Instant>,
}

impl RemoteVoice {
    pub fn new() -> Result<Self, CodecError> {
        Ok(Self {
            jitter: JitterBuffer::default(),
            decoder: Decoder::new()?,
            last: [0.; FRAME],
            fade: 0.,
            gain: 1.,
            voice: SILENCE,
            is_quiet: true,
            spoke_at: None,
        })
    }

    /// `number` counts frames of 20 ms on the sender's clock, also those that
    /// were silent and not sent. It may wrap.
    pub fn push(&mut self, number: u32, packet: &[u8], now: Instant) {
        if (1..=MAX_PACKET).contains(&packet.len()) {
            self.jitter.push(number, packet, now);
        }
    }

    /// The next 20 ms. False: silence, `out` is all zero.
    pub fn pull(&mut self, out: &mut [f32; FRAME], now: Instant) -> bool {
        let pull = self.jitter.pull(now, self.is_quiet);
        match &pull {
            Pull::Silence => {
                out.fill(0.);
                self.fade = 0.;
                return false;
            }
            Pull::Frame(packet) => self.decode(packet, out),
            Pull::Skip(from, to) => {
                let mut old = [0.; FRAME];
                self.decode(from, &mut old);
                self.decode(to, out);
                for (i, (new, old)) in out.iter_mut().zip(old).take(CROSS).enumerate() {
                    *new = old + (*new - old) * i as f32 / CROSS as f32;
                }
            }
            Pull::Conceal | Pull::FadeOut => self.decode(&[], out),
        }
        let level = level(out);
        if level > SILENCE {
            self.spoke_at = Some(now);
        }
        self.voice = level.max(self.voice - 0.1).max(SILENCE);
        self.is_quiet = level < self.voice - QUIET;

        let gain = 10f32.powf((LOUDEST - level) / 20.).min(1.);
        let fades = matches!(pull, Pull::FadeOut);
        for x in out {
            self.gain += (gain - self.gain).clamp(-FADE_IN, FADE_IN);
            self.fade = if fades {
                (self.fade - FADE_OUT).max(0.)
            } else {
                (self.fade + FADE_IN).min(1.)
            };
            *x *= self.gain * self.fade;
        }
        true
    }

    /// From what is heard, for at least 300 ms.
    pub fn is_speaking(&self, now: Instant) -> bool {
        self.spoke_at
            .is_some_and(|at| now.saturating_duration_since(at) < HOLD)
    }

    fn decode(&mut self, packet: &[u8], out: &mut [f32; FRAME]) {
        let decoded = self.decoder.decode(packet, out);
        if decoded.is_err() && (packet.is_empty() || self.decoder.decode(&[], out).is_err()) {
            // Apple does not promise that an empty packet hides a gap. The
            // last frame backwards at least begins where the sound ended.
            *out = self.last;
            out.reverse();
        }
        self.last = *out;
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests;
