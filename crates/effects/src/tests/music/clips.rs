//! How loud a sound is, and files of it to listen to.

use super::*;
use std::path::Path;

/// The loudness of ITU-R BS.1770 without its gate, in LUFS.
pub fn loudness(sound: &[[f64; 2]]) -> f64 {
    // The head of a listener, then a low cut. The numbers are for 48 kHz.
    let filters = [
        (
            [1.53512485958697, -2.69169618940638, 1.19839281085285],
            [-1.69065929318241, 0.73248077421585],
        ),
        ([1., -2., 1.], [-1.99004745483398, 0.99007225036621]),
    ];
    let mut power = 0.;
    for side in 0..2 {
        let mut states = [[0.; 2]; 2];
        for frame in sound {
            let mut x = frame[side];
            for ([b0, b1, b2], [a1, a2], [s1, s2]) in filters
                .iter()
                .zip(&mut states)
                .map(|((b, a), state)| (*b, *a, state))
            {
                let y = b0 * x + *s1;
                *s1 = b1 * x - a1 * y + *s2;
                *s2 = b2 * x - a2 * y;
                x = y;
            }
            power += x * x;
        }
    }
    10. * (power / sound.len() as f64).log10() - 0.691
}

pub fn peak(sound: &[[f64; 2]]) -> f64 {
    let samples = sound.iter().flatten();
    20. * samples.fold(0_f64, |a, x| a.max(x.abs())).log10()
}

/// With 24 bits, at -16 LUFS, or less if a sample came above -1 dBFS.
pub fn write(folder: &Path, name: &str, sound: &[[f64; 2]]) {
    let louder = (-16. - loudness(sound)).min(-1. - peak(sound));
    let gain = 10_f64.powf(louder / 20.);
    println!(
        "{name}: {:.1} s, {:.1} LUFS, peak {:.1} dBFS",
        sound.len() as f64 / RATE,
        loudness(sound) + louder,
        peak(sound) + louder
    );
    let bytes = sound.len() as u32 * 6;
    let mut wav = Vec::new();
    wav.extend(b"RIFF");
    wav.extend((bytes + 36).to_le_bytes());
    wav.extend(b"WAVEfmt \x10\0\0\0\x01\0\x02\0");
    wav.extend((RATE as u32).to_le_bytes());
    wav.extend((RATE as u32 * 6).to_le_bytes());
    wav.extend(b"\x06\0\x18\0data");
    wav.extend(bytes.to_le_bytes());
    for x in sound.iter().flatten() {
        let x = (x * gain * 8388607.).round() as i32;
        wav.extend(&x.to_le_bytes()[..3]);
    }
    std::fs::create_dir_all(folder).unwrap();
    std::fs::write(folder.join(format!("{name}.wav")), wav).unwrap();
}
