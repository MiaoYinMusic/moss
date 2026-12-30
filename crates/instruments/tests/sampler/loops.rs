//! Loops keep their length and their loudness.

use super::*;

/// A click in each turn of a loop, so that turns can be counted.
fn ticking(frames: usize, at: usize) -> Sample {
    sample(1, frames, |i| if i == at { 1. } else { 0. })
}

fn ticks(x: &[f64]) -> Vec<usize> {
    let loud = x.iter().enumerate().filter(|(_, x)| x.abs() > 0.4);
    loud.map(|(i, _)| i).collect()
}

#[test]
fn a_loop_has_exactly_its_length() {
    for (length, fade) in [
        (3000, 0),
        (3000, 1),
        (3000, 700),
        (3000, 1500),
        (20, 0),
        (20, 7),
    ] {
        for reverse in [false, true] {
            // In the middle, where no fade is.
            let mut file = ticking(9000, 4000 + length as usize / 2);
            file.0.zone.sustain = Some((4000, 4000 + length));
            file.0.zone.crossfade = fade;
            file.0.zone.reverse = reverse;
            let x = play(&[], vec![file], 60000, &[on(0, 60)]);
            let ticks = ticks(&x);
            assert!(ticks.len() >= 16);
            for pair in ticks.windows(2) {
                assert_eq!(pair[1] - pair[0], length as usize, "{length}, {fade}");
            }
        }
    }
}

/// Near a seam a reader needs up to 128 frames of the turns before. In its second turn it takes
/// them all from the loop, so a loop shorter than that is compared a little later.
#[test]
fn a_short_loop_sounds_like_the_same_turns_written_out() {
    let noise = noise(3000, 7);
    for (start, length) in [(40, 5), (40, 100), (900, 600), (900, 2048), (900, 2049)] {
        for reverse in [false, true] {
            for key in [60, 67, 84, 100] {
                // Nothing lies outside of the zone, or it would come in softly.
                let frames = start + length + 10;
                let mut short = sample(1, frames, |i| {
                    noise[if reverse { frames - 1 - i } else { i }]
                });
                short.0.zone.sustain = Some(match reverse {
                    false => (start as u64, (start + length) as u64),
                    true => (10, 10 + length as u64),
                });
                short.0.zone.reverse = reverse;
                let long = sample(2, 200_000, |i| match i < start {
                    true => noise[i],
                    false => noise[start + (i - start) % length],
                });
                let speed = 2f64.powf((f64::from(key) - 60.) / 12.);
                let from = match length {
                    ..128 => ((start + length + 128) as f64 / speed) as usize,
                    _ => 0,
                };
                let [short, long] =
                    [short, long].map(|it| play(&[], vec![it], 12000, &[on(0, key)]));
                let wrong = db(peak(&difference(&short[from..], &long[from..])));
                assert!(
                    wrong < -100.,
                    "{length} frames, {reverse}, key {key}: {wrong:.1} dB"
                );
            }
        }
    }
}

#[test]
fn a_zone_of_an_older_moss_loops_as_before() {
    for fade in [0, 700, 1500] {
        let mut file = ticking(9000, 6100);
        file.0.zone.sustain = Some((4000, 7000));
        file.0.zone.crossfade = fade;
        file.0.release = None;
        let x = play(&[], vec![file], 60000, &[on(0, 60), off(50000, 60)]);
        let ticks = ticks(&x[..50000]);
        // It leaves out the part that it has faded.
        let turns: Vec<_> = (0..ticks.len())
            .map(|n| 6100 + n * (3000 - fade as usize))
            .collect();
        assert!(ticks.len() >= 15);
        assert_eq!(ticks, turns, "{fade}");
    }
}

#[test]
fn a_loop_plays_on_after_the_key_or_to_the_end() {
    let play = |release| {
        let mut file = sample(1, 30000, |i| if i < 9000 { 0.5 } else { 0.25 });
        file.0.zone.sustain = Some((2000, 8000));
        file.0.release = release;
        play(
            &[(2009, 6000.)],
            vec![file],
            40000,
            &[on(0, 60), off(9000, 60)],
        )
    };
    let [on, off, old] = [Some(true), Some(false), None].map(play);
    assert_eq!(off, old);
    assert_eq!(on[..9000], off[..9000]);
    // At frame 9000 it is at 3000 of the file, and the quieter part begins 6000 later.
    let step = |x: &[f64]| x[15010] / x[14990];
    assert!((step(&on) - 1.).abs() < 0.02, "{}", step(&on));
    assert!((step(&off) - 0.5).abs() < 0.02, "{}", step(&off));
}

#[test]
fn a_whole_file_goes_around_without_a_seam() {
    for semitones in [0, 1, 5, 12, 24, 36] {
        let mut file = sample(1, 240, |i| 0.5 * (TAU * i as f64 / 240.).cos());
        file.0.zone.sustain = Some((0, 240));
        let x = play(&[], vec![file], 30000, &[on(0, 60 + semitones)]);
        let hz = 200. * 2f64.powf(f64::from(semitones) / 12.);
        let (level, rest) = fit(&x[6000..], hz, RATE);
        let rest = db(rest / level);
        assert!(rest <= -80., "{semitones} st: {rest:.1} dB");
    }
}

/// The least and the most of the loudness of short pieces, against that of all, in dB.
fn swing(x: &[f64], piece: usize) -> (f64, f64) {
    let whole = rms(x);
    let levels = x.chunks_exact(piece).map(|x| db(rms(x) / whole));
    levels.fold((0f64, 0f64), |(a, b), x| (a.min(x), b.max(x)))
}

#[test]
fn a_fade_is_as_loud_as_the_rest() {
    // Many notes with a seam each, so that chance does not count.
    let grains = noise(480000, 5);
    let mut file = sample(1, 480000, |i| grains[i]);
    file.0.zone.sustain = Some((100000, 200000));
    file.0.zone.crossfade = 40000;
    let x = play(&[], vec![file], 400000, &[on(0, 60)]);
    let (least, most) = swing(&x[100000..], 10000);
    assert!(least > -0.5 && most < 0.5, "noise {least:.2} {most:.2}");

    // The fade starts and ends on the same tone, which is the same on both sides.
    let mut file = tone(200., 48000, 0.5);
    file.0.zone.sustain = Some((12000, 24000));
    file.0.zone.crossfade = 6000;
    let x = play(&[], vec![file], 90000, &[on(0, 60)]);
    let (level, rest) = fit(&x, 200., RATE);
    assert!(
        (level - 0.5).abs() < 1e-3 && db(rest) < -80.,
        "{level} {rest}"
    );
}

#[test]
fn back_and_forth_turns_without_a_click() {
    for (start, end) in [(12000, 24200), (12200, 14100)] {
        for reverse in [false, true] {
            let mut file = tone(60., 48000, 0.7);
            file.0.zone.sustain = Some((start, end));
            file.0.zone.reverse = reverse;
            file.0.bounce = true;
            let x = play(&[], vec![file.clone()], 90000, &[on(0, 60)]);
            let click = click(&x, 1000, RATE);
            assert!(click < -65., "{start} to {end}: {click:.1} dB");
        }
    }
    // It runs back: one turn is twice as long.
    let mut file = ticking(9000, 4500);
    file.0.zone.sustain = Some((4000, 5200));
    file.0.bounce = true;
    let ticks = ticks(&play(&[], vec![file], 9000, &[on(0, 60)]));
    assert_eq!(ticks, [4500, 5900, 6900, 8300]);
}
