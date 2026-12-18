//! Check voice activation and release.

use super::*;
use crate::tests::*;

/// How many of the frames it hears.
fn heard(gate: &mut Gate, frames: &[[f32; FRAME]]) -> usize {
    frames.iter().filter(|f| gate.hears_speech(f)).count()
}

#[test]
fn silence_is_not_speech() {
    let mut gate = Gate::default();
    assert_eq!(heard(&mut gate, &[[0.; FRAME]; 100]), 0);
    assert_eq!(heard(&mut gate, &noise(500, 0.003)), 0);
    // An offset of the microphone is no sound.
    assert_eq!(heard(&mut gate, &[[0.2; FRAME]; 100]), 0);
    assert_eq!(heard(&mut gate, &[[f32::NAN; FRAME]; 100]), 0);
    assert_eq!(heard(&mut gate, &voice(100)), 100);
}

#[test]
fn a_voice_is_heard_at_once_and_until_300_ms_after_its_end() {
    let mut gate = Gate::default();
    heard(&mut gate, &noise(100, 0.003));
    // The first frame is the softest.
    let voice = &voice(150)[2..];
    assert_eq!(heard(&mut gate, voice), voice.len());
    let after = noise(100, 0.003);
    assert_eq!(heard(&mut gate, &after[..14]), 14);
    assert_eq!(heard(&mut gate, &after[14..]), 0);
}

#[test]
fn the_noise_of_a_room_is_learned() {
    let mut gate = Gate::default();
    // 40 dB below full scale, as a fan.
    let fan = noise(400, 0.0173);
    let first = heard(&mut gate, &fan);
    assert!(first < 300, "the fan is sent for {first} frames");
    assert_eq!(heard(&mut gate, &fan), 0);
    assert_eq!(heard(&mut gate, &voice(50)[4..]), 46);
    // One empty frame does not make the fan a voice.
    heard(&mut gate, &fan);
    heard(&mut gate, &[[0.; FRAME]]);
    assert_eq!(heard(&mut gate, &fan), 0);
}

#[test]
fn a_long_talk_is_heard_to_its_end() {
    let mut gate = Gate::default();
    let (pause, words) = (noise(10, 0.003), voice(50));
    for _ in 0..100 {
        assert_eq!(heard(&mut gate, &words), 50);
        assert_eq!(heard(&mut gate, &pause), 10);
    }
    // A note that is held for half a minute has no pause.
    assert_eq!(heard(&mut gate, &sine(1500, 440., 0.2)), 1500);
}
