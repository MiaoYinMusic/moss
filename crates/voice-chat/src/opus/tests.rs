//! Verify speech quality and packet handling.

use super::*;
use crate::tests::*;

fn encode(frames: &[[f32; FRAME]]) -> Vec<Vec<u8>> {
    let mut encoder = Encoder::new().unwrap();
    frames
        .iter()
        .map(|frame| {
            let mut packet = Vec::new();
            encoder.encode(frame, &mut packet).unwrap();
            packet
        })
        .collect()
}

/// None stands for a lost packet.
fn decode<'a>(packets: impl IntoIterator<Item = Option<&'a Vec<u8>>>) -> Vec<f32> {
    let mut decoder = Decoder::new().unwrap();
    let mut out = [0.; FRAME];
    packets
        .into_iter()
        .flat_map(|packet| {
            let packet = packet.map_or(&[][..], |p| p);
            decoder.decode(packet, &mut out).unwrap();
            out
        })
        .collect()
}

fn similarity(a: &[f32], b: &[f32]) -> f32 {
    let n = a.len().min(b.len());
    let sum: f32 = a.iter().zip(b).map(|(a, b)| a * b).sum();
    sum / n as f32 / rms(&a[..n]) / rms(&b[..n])
}

/// The shift in samples at which `b` is most like `a`.
fn shift(a: &[f32], b: &[f32], among: std::ops::Range<usize>) -> usize {
    among
        .max_by(|&x, &y| similarity(a, &b[x..]).total_cmp(&similarity(a, &b[y..])))
        .unwrap()
}

#[test]
fn a_voice_keeps_its_level_and_pitch() {
    let voice = voice(150);
    let packets = encode(&voice);
    let out = decode(packets.iter().map(Some));
    assert_eq!(out.len(), 150 * FRAME);
    let voice = voice.as_flattened();
    // 6.5 ms, which is less than one wave of the voice.
    let late = shift(&voice[4800..24000], &out[4800..], 0..320);
    assert!((300..320).contains(&late), "{late} samples late");
    // The encoder takes the very low tones out, which shifts the low ones a bit.
    assert!(similarity(&voice[4800..], &out[4800 + late..]) > 0.9);
    // In every tenth of a second, as the loudness changes.
    let (tenths, heard) = (
        voice.as_chunks::<4800>().0,
        out[late..].as_chunks::<4800>().0,
    );
    for (i, (a, b)) in tenths.iter().zip(heard).enumerate().skip(1) {
        let db = 20. * (rms(b) / rms(a)).log10();
        assert!(db.abs() < 1., "{db} dB after {i} tenths of a second");
    }
    for half in out[4800..].as_chunks::<24000>().0 {
        let wave = shift(&half[..9600], half, 250..400);
        assert!(wave.abs_diff(RATE as usize / PITCH as usize) <= 1, "{wave}");
    }
}

#[test]
fn packets_stay_small() {
    let loud = noise(100, 1.);
    for sound in [voice(100), loud, vec![[0.; FRAME]; 100]] {
        for packet in encode(&sound) {
            assert!((1..=200).contains(&packet.len()), "{} bytes", packet.len());
        }
    }
}

#[test]
fn a_lost_packet_is_concealed() {
    let voice = voice(100);
    let packets = encode(&voice);
    let whole = decode(packets.iter().map(Some));
    let lost = |i: usize| i % 10 == 7;
    let out = decode(
        packets
            .iter()
            .enumerate()
            .map(|(i, p)| (!lost(i)).then_some(p)),
    );
    assert_eq!(out.len(), whole.len());
    for i in (0..100).filter(|&i| lost(i)) {
        let frame = i * FRAME..(i + 1) * FRAME;
        let db = 20. * (rms(&out[frame.clone()]) / rms(&whole[frame])).log10();
        assert!(db.abs() < 6., "{db} dB in lost frame {i}");
    }
    assert!(step(&out) < 1.2 * step(&whole));
}

#[test]
fn what_is_not_a_number_does_not_stay_in_the_encoder() {
    let mut voice = voice(50);
    let whole = decode(encode(&voice).iter().map(Some));
    voice[3] = [f32::NAN; FRAME];
    voice[4] = [f32::INFINITY; FRAME];
    voice[5] = [f32::MIN; FRAME];
    let out = decode(encode(&voice).iter().map(Some));
    assert!(out.iter().all(|x| x.is_finite()));
    assert!(similarity(&whole[12000..], &out[12000..]) > 0.99);
    // This macOS copes with it, but that is not documented.
    assert_eq!(
        [f32::NAN, f32::INFINITY, -2., 0.5].map(clip),
        [0., 1., -1., 0.5]
    );
}

#[test]
fn damaged_packets_do_no_harm() {
    let voice = voice(50);
    let packets = encode(&voice);
    let mut decoder = Decoder::new().unwrap();
    let mut out = [0.; FRAME];
    let mut next = random(3);
    let mut refused = 0;
    for round in 0..20_000 {
        let packet: Vec<u8> = if round % 2 == 0 {
            (0..next() % 1300).map(|_| next() as u8).collect()
        } else {
            let mut packet = packets[next() as usize % 50].clone();
            for _ in 0..=next() % 4 {
                let at = next() as usize % packet.len();
                packet[at] = next() as u8;
            }
            packet
        };
        refused += usize::from(decoder.decode(&packet, &mut out).is_err());
        assert!(out.iter().all(|x| x.abs() <= 1.));
    }
    assert!(refused > 0);
    assert!(decoder.decode(&[0x78; FRAME * 4 + 1], &mut out).is_err());
    // Nothing of them is left after a tenth of a second.
    let mut after = Vec::new();
    for packet in &packets {
        decoder.decode(packet, &mut out).unwrap();
        after.extend(out);
    }
    let whole = decode(packets.iter().map(Some));
    assert!(similarity(&whole[4800..], &after[4800..]) > 0.99);
}

impl Decoder {
    /// It gives no sound for any packet.
    pub fn broken() -> Self {
        Self(Converter::new(pcm(), pcm()).unwrap())
    }
}
