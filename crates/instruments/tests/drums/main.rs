//! Check how the Drums sound.

mod clips;
mod hits;
mod kit;
mod kits;
mod measure;
mod song;
mod sounds;

use moss_audio_engine::{CheckedAllocator, allocation_violations};
use moss_instruments::{PADS, drums::NAMES};
use song::{BEAT, Song, hit, on};

#[global_allocator]
static ALLOCATOR: CheckedAllocator = CheckedAllocator;

const VARY: u16 = 2180;

#[test]
fn no_two_hits_of_a_bar_are_alike_but_each_bar_is_like_the_others() {
    for (key, name) in PADS {
        // One sixteenth after the other for two bars, each alone.
        let bars: [Vec<_>; 2] = [0, 1].map(|bar| {
            let sixteenths = (0..16).map(|n| {
                let mut song = Song::new(&[]);
                song.start = (4 * bar + 8) * BEAT + n * BEAT / 4;
                song.hit(key, 127, 0.1)
            });
            sixteenths.collect()
        });
        assert!(bars[0] == bars[1], "{name}");
        for n in 0..16 {
            assert!(!bars[0][..n].contains(&bars[0][n]), "{name} {n}");
        }
        let same = hit(&[(VARY, 0.)], key, 127, 0.1);
        let mut later = Song::new(&[(VARY, 0.)]);
        later.start = BEAT;
        assert!(later.hit(key, 127, 0.1) == same, "{name}");
    }
}

/// Which bar a block tells, and in which frame a hit begins, depends on where the blocks are.
#[test]
fn a_hit_sounds_the_same_in_blocks_of_each_size_and_from_each_start() {
    let signatures = [
        vec![(0, 4, 4)],
        vec![(0, 7, 8)],
        vec![(0, 4, 4), (32 * BEAT, 3, 4)],
    ];
    // On the bar lines and all beats of eight bars, and on the finest places that a grid has.
    let beats = (12..48).map(|beat| beat * BEAT);
    let others = (0..60).map(|n| 12 * BEAT + n * 7 * BEAT / 32 + n % 3 * 240);
    let ticks: Vec<_> = beats.chain(others).collect();
    for signatures in signatures {
        for bpm in [40., 90., 120., 121., 127.3, 174., 300.] {
            for tick in ticks.iter().copied() {
                let play = |start: i64, block| {
                    let mut song = Song::new(&[]);
                    song.signatures = signatures.clone();
                    song.bpm = bpm;
                    song.block = block;
                    song.start = start;
                    let frame = song.frame_of(tick);
                    // The block in which it begins, as the song would have come to it.
                    song.frame = frame / block * block;
                    let gone = frame - song.frame;
                    let [left, _] = song.play(gone + 64, &[on(frame, 38, 127)]);
                    left[gone..].to_vec()
                };
                let wanted = play(0, 1);
                for start in [0, 12 * BEAT, 5 * BEAT + 1234] {
                    for block in [1, 64, 511, 512] {
                        let what = format!("{signatures:?} {bpm} {tick} {start} {block}");
                        assert!(play(start.min(tick), block) == wanted, "{what}");
                    }
                }
            }
        }
    }
    assert_eq!(allocation_violations(), 0);
}

#[test]
fn hits_differ_while_the_song_stands_still_and_begin_anew_after_silence() {
    let mut song = Song::new(&[]);
    song.is_playing = false;
    let four = |song: &mut Song| [0; 4].map(|_| song.hit_now(42));
    let first = four(&mut song);
    for n in 0..4 {
        assert!(!first[..n].contains(&first[n]));
    }
    song.drums.silence();
    assert!(four(&mut song) == first);
}

/// Others hear a file that one computer has made of a track, so all have to make the same one.
#[test]
fn each_computer_makes_the_same_sounds() {
    let mut hash = 0xcbf29ce484222325_u64;
    for sound in 0..NAMES.len() {
        // With Drive and Filter on the pad, and with the gate and Lo-Fi of the kit.
        let pad = [(2200, sound as f64), (2209, 6.), (2210, 30.)];
        let kit = [(2183, 100.), (2186, 20.)];
        let sides = hit(&[&pad[..], &kit].concat(), 36, 100, 0.25);
        for x in sides.iter().flatten() {
            hash = (hash ^ u64::from(x.to_bits())).wrapping_mul(0x100000001b3);
        }
    }
    assert_eq!(hash, 0x1f66_6f1d_bbe7_0887, "{hash:#x}");
}
