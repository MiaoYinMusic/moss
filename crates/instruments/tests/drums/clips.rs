//! Writes the kits playing some bars as files, for people who want to hear them.

use crate::measure::*;
use crate::song::{BEAT, RATE, Song, on};
use moss_audio_engine::NoteKind;
use moss_instruments::{Instrument::Drums, PADS, drums::NAMES};

type Sides = [Vec<f32>; 2];

/// Two bars in 32 sixteenths: `.` is silence, and `o`, `x` and `X` are soft, usual and loud.
struct Beat {
    kit: &'static str,
    bpm: f64,
    /// How far each second sixteenth is behind, in parts of a sixteenth.
    swing: f64,
    pads: &'static [(&'static str, &'static str)],
}

const BEATS: [Beat; 14] = [
    Beat {
        kit: "Studio",
        bpm: 110.,
        swing: 0.,
        pads: &[
            ("Kick", "X..x..x...x.....X..x..x...x...x."),
            ("Snare", "....X..o.o..X.......X..o.o..X.oo"),
            ("Closed Hat", "x.o.x.o.x.o.x.o.x.o.x.o.x.o....."),
            ("Open Hat", "............................x..."),
        ],
    },
    Beat {
        kit: "Dry Pocket",
        bpm: 104.,
        swing: 0.12,
        pads: &[
            ("Kick", "X.x....x..X.....X.x....x..X..x.."),
            ("Snare", "....X..o.o.oX..o....X..o.o.oX..x"),
            ("Closed Hat", "xoxoxoxoxoxoxoxoxoxoxoxoxoxo..xo"),
            ("Open Hat", "............................x..."),
        ],
    },
    Beat {
        kit: "Deep Room",
        bpm: 112.,
        swing: 0.,
        pads: &[
            ("Kick", "X.......X.x.....X.......X......."),
            ("Snare", "....X.......X.......X..........."),
            ("Ride", "x...x...x...x...x...x..........."),
            ("High Tom", "........................XX......"),
            ("Mid Tom", "..........................XX...."),
            ("Low Tom", "............................X.X."),
            ("Crash", "X..............................."),
        ],
    },
    Beat {
        kit: "Brush Room",
        bpm: 126.,
        swing: 0.3,
        pads: &[
            ("Kick", "x.........o.....x.......o......."),
            ("Snare", "x..ox...x..ox..ox..ox...x..ox.oo"),
            ("Pedal Hat", "....x.......x.......x.......x..."),
            ("Ride", "x...x..xx...x..xx...x..xx...x..x"),
        ],
    },
    Beat {
        kit: "Soft Tape",
        bpm: 92.,
        swing: 0.1,
        pads: &[
            ("Kick", "X.....x.x.......X.....x.x..x...."),
            ("Rim", "....x.......x.......x..........."),
            ("Snare", "............................X..."),
            ("Closed Hat", "x.o.x.o.x.o.x.o.x.o.x.o.x.o.x.o."),
            ("Shaker", "oxooxooooxooxoooxxooxooooxooxooo"),
        ],
    },
    Beat {
        kit: "Long Low",
        bpm: 90.,
        swing: 0.18,
        pads: &[
            ("Kick", "X......x..X.....X......x..X....."),
            ("Snare", "....X.......X.......X.......X..."),
            ("Closed Hat", "x.x.x.x.x.x.x.xxx.x.x.x.x.x....."),
            ("Open Hat", "............................x..."),
            ("Cowbell", "..o..o....o.......o..o....o....."),
        ],
    },
    Beat {
        kit: "Sub Trap",
        bpm: 142.,
        swing: 0.,
        pads: &[
            ("Kick", "X.....X...........X...X........."),
            ("Snare", "........X...............X......."),
            ("Clap", "........X...............X......."),
            ("Closed Hat", "x.x.x.x.x.xxx.x.x.x.xxxxx.x.oxX."),
            ("Open Hat", "..............................x."),
        ],
    },
    Beat {
        kit: "Bright Club",
        bpm: 124.,
        swing: 0.08,
        pads: &[
            ("Kick", "X...X...X...X...X...X...X...X..."),
            ("Clap", "....X.......X.......X.......X..."),
            ("Open Hat", "..x...x...x...x...x...x...x...x."),
            ("Closed Hat", "xo.ox..ox..ox..oxo.ox..ox..ox.oo"),
            ("Tambourine", "...o..o....o..o....o..o....o..o."),
        ],
    },
    Beat {
        kit: "Warehouse",
        bpm: 134.,
        swing: 0.,
        pads: &[
            ("Kick", "X...X...X...X...X...X...X...X..."),
            ("Closed Hat", "..x...x...x...x...x...x...x...x."),
            ("Clap", "............X...............X..."),
            ("Mid Tom", "...x..x....x..x....x..x.x..x..x."),
            ("Ride", "................x...x...x...x..."),
        ],
    },
    Beat {
        kit: "Dusty Crate",
        bpm: 92.,
        swing: 0.22,
        pads: &[
            ("Kick", "X.x....x.xX.....X.x....x..X..x.."),
            ("Snare", "....X..o....X..o....X..o.o..X..."),
            ("Closed Hat", "x.x.x.x.x.x.x.x.x.x.x.x.x.x.x..."),
            ("Open Hat", "..............................x."),
        ],
    },
    Beat {
        kit: "Tin Roof",
        bpm: 136.,
        swing: 0.,
        pads: &[
            ("Kick", "X..x..x.X..x..x.X..x..x.X.x.x.x."),
            ("Snare", "....X.......X.......X.......X.XX"),
            ("Closed Hat", "x.xxx.x.x.xxx.x.x.xxx.x.x.xxx.x."),
            ("High Tom", "......x.......x.......x........."),
            ("Rim", "..o....o..o....o..o....o..o....."),
        ],
    },
    Beat {
        kit: "Gated Hall",
        bpm: 116.,
        swing: 0.,
        pads: &[
            ("Kick", "X.....x.X.......X.....x.X......."),
            ("Snare", "....X.......X.......X..........."),
            ("Closed Hat", "x.x.x.x.x.x.x.x.x.x.x.x........."),
            ("High Tom", "........................X.X....."),
            ("Mid Tom", "...........................X.X.."),
            ("Low Tom", "..............................X."),
        ],
    },
    Beat {
        kit: "Zap Electro",
        bpm: 122.,
        swing: 0.,
        pads: &[
            ("Kick", "X.....x...X.....X..x..x...X....."),
            ("Snare", "....X.......X.......X.......X..."),
            ("Closed Hat", "x.x.x.xxx.x.x.x.x.x.x.xxx.x....."),
            ("Open Hat", "............................x..."),
            ("Cowbell", "x..x..x.x..x..x................."),
            ("Mid Tom", "................x..x..x.x..x..x."),
        ],
    },
    Beat {
        kit: "Hand Drums",
        bpm: 110.,
        swing: 0.08,
        pads: &[
            ("Low Tom", "......XX......XX......XX......X."),
            ("Mid Tom", "X.o.X.o...o.X.o.X.o.X.o...o.X.o."),
            ("High Tom", "..o..o..X..o.....xo..o..X..o...."),
            ("Rim", "x..x..x...x.x...x..x..x...x.x..."),
            ("Closed Hat", "xooxxooxxooxxooxxooxxooxxooxxoox"),
            ("Open Hat", "....x.......x.......x.......x..."),
        ],
    },
];

fn beat(kit: &str) -> &'static Beat {
    BEATS.iter().find(|beat| beat.kit == kit).unwrap()
}

/// The two bars and half a second to end in.
fn play(beat: &Beat, kit: &str) -> Sides {
    let kit = Drums.presets().iter().position(|it| *it == kit).unwrap();
    let mut song = Song::new(&Drums.preset(kit).unwrap());
    song.bpm = beat.bpm;
    let mut hits: Vec<(usize, u8, NoteKind)> = vec![];
    for (pad, steps) in beat.pads {
        assert_eq!(steps.len(), 32, "{} {pad}", beat.kit);
        let key = PADS.iter().find(|it| it.1 == *pad).unwrap().0;
        for (n, step) in steps.chars().enumerate() {
            let velocity = match step {
                'o' => 50,
                'x' => 92,
                'X' => 124,
                _ => continue,
            };
            let late = beat.swing * (n % 2) as f64;
            let tick = (n as f64 + late) * BEAT as f64 / 4.;
            hits.push(on(song.frame_of(tick as i64), key, velocity));
        }
    }
    hits.sort_by_key(|hit| hit.0);
    let end = song.frame_of(8 * BEAT);
    song.play(end + 24000, &hits)
}

/// One after the other, and what still sounds goes on under the next one.
fn join(parts: Vec<Sides>) -> Sides {
    let mut all = [vec![], vec![]];
    for part in parts {
        let at = all[0].len().saturating_sub(12000);
        for (all, part) in all.iter_mut().zip(part) {
            all.resize(at + part.len(), 0.);
            for (n, x) in part.into_iter().enumerate() {
                all[at + n] += x;
            }
        }
    }
    all
}

/// Into `target/instruments/clips`, each at −16 LUFS and at most ten seconds long.
#[test]
#[ignore = "writes offline WAV examples"]
fn clips() {
    let dir =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/instruments/clips");
    std::fs::create_dir_all(&dir).unwrap();
    let own = |kit: &str| play(beat(kit), kit);
    let pair = |[a, b]: [&str; 2]| join(vec![own(a), own(b)]);
    let mut clips = vec![(String::from("Studio"), own("Studio"))];
    for kits in [
        ["Dry Pocket", "Deep Room"],
        ["Brush Room", "Soft Tape"],
        ["Long Low", "Sub Trap"],
        ["Bright Club", "Warehouse"],
        ["Dusty Crate", "Tin Roof"],
        ["Gated Hall", "Zap Electro"],
    ] {
        clips.push((kits.join(", then "), pair(kits)));
    }
    // Alone, and then beside the Studio.
    let hands = own("Hand Drums");
    let mut both = own("Hand Drums");
    for (both, kit) in both.iter_mut().zip(play(beat("Studio"), "Studio")) {
        for (x, more) in both.iter_mut().zip(kit) {
            *x = 0.7 * (*x + more);
        }
    }
    let name = String::from("Hand Drums, then beside Studio");
    clips.push((name, join(vec![hands, both])));
    let one = |n: usize| {
        let mut song = Song::new(&[(2200, n as f64), (2184, 0.)]);
        song.play(25000, &[on(0, 36, 120)])
    };
    let sounds = (0..NAMES.len()).map(one).collect();
    clips.push((String::from("All 32 sounds in their order"), join(sounds)));

    for (n, (name, mut sides)) in clips.into_iter().enumerate() {
        let gain = (-16. - programme(&sides)).min(-0.4 - peak(&sides));
        for x in sides.iter_mut().flatten() {
            *x *= 10_f64.powf(gain / 20.) as f32;
        }
        let seconds = sides[0].len() as f64 / RATE;
        let (level, top) = (programme(&sides), peak(&sides));
        println!(
            "{} {name}: {seconds:.1} s, {level:.1} LUFS, {top:.1} dBFS",
            n + 1
        );
        assert!(seconds <= 10.);
        let samples = sides[0].iter().zip(&sides[1]).flat_map(|(l, r)| [*l, *r]);
        moss_media_files::write_wav(
            dir.join(format!("{} {name}.wav", n + 1)),
            &samples.collect::<Vec<_>>(),
            RATE,
            2,
            moss_media_files::Format::Pcm24,
        )
        .unwrap();
    }
}
