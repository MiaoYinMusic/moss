//! The presets that come with the MIDI effects.
//!
//! A preset names every number of its effect, also those that stand where they do at first, and
//! every step of a pattern. So of two people who load two presets at once, one has theirs whole.
//! Only Root of the Transposer stays, and so do the pitches of Chord for single keys.

use super::{
    MIDI_STEPS, MidiEffect,
    StepLane::{self, Hits, Length, Pitch, Velocity},
    arp, chord, random, repeat, step, transpose, velocity,
};

/// A sound to begin with. Songs do not know which one was loaded, so a name can change.
#[derive(Debug)]
pub struct MidiPreset {
    pub name: &'static str,
    /// What it is good for, in a few words.
    pub good_for: &'static str,
    /// What differs from the defaults, by the place in [`MidiEffect::knobs`].
    knobs: &'static [(usize, i32)],
    /// Kinds of steps, as [`StepLane::LETTERS`]. Steps is as long as this.
    steps: &'static str,
    /// Velocity Steps and Pitch Steps are as long as their lanes.
    lanes: &'static [(StepLane, &'static [i32])],
}

const fn preset(
    name: &'static str,
    good_for: &'static str,
    knobs: &'static [(usize, i32)],
) -> MidiPreset {
    MidiPreset {
        name,
        good_for,
        knobs,
        steps: "",
        lanes: &[],
    }
}

const fn pattern(
    name: &'static str,
    good_for: &'static str,
    knobs: &'static [(usize, i32)],
    steps: &'static str,
    lanes: &'static [(StepLane, &'static [i32])],
) -> MidiPreset {
    MidiPreset {
        steps,
        lanes,
        ..preset(name, good_for, knobs)
    }
}

// The first eight are from the time before patterns. The strongest step of a pattern has the
// velocity of its key, so that the accents stay when somebody plays hard.
const ARPEGGIATOR: &[MidiPreset] = &[
    preset("Ascending", "A plain start for a pattern of your own", &[]),
    preset(
        "Falling Eighths",
        "Calm keys and bells",
        &[
            (arp::ORDER, 1),
            (arp::RATE, 4),
            (arp::OCTAVES, 2),
            (arp::LENGTH, 70),
        ],
    ),
    preset(
        "Pendulum",
        "Soft synths, up and down again",
        &[(arp::ORDER, 2), (arp::OCTAVES, 2), (arp::LENGTH, 90)],
    ),
    preset(
        "Skipping Stones",
        "Short plucks in triplets. Seed chooses their order",
        &[
            (arp::ORDER, 3),
            (arp::RATE, 5),
            (arp::OCTAVES, 2),
            (arp::LENGTH, 44),
            (arp::SEED, 73),
        ],
    ),
    preset(
        "In Order",
        "Melodies in the order in which you press the keys",
        &[(arp::ORDER, 4), (arp::RATE, 4), (arp::LENGTH, 100)],
    ),
    preset(
        "Shuffle",
        "Plucks with a swing",
        &[(arp::OCTAVES, 2), (arp::LENGTH, 66), (arp::SWING, 62)],
    ),
    preset(
        "Triplet Climb",
        "Leads over three octaves",
        &[(arp::RATE, 8), (arp::OCTAVES, 3), (arp::LENGTH, 76)],
    ),
    preset(
        "Held Pulse",
        "Fast lines that go on without your hands",
        &[
            (arp::ORDER, 2),
            (arp::RATE, 10),
            (arp::OCTAVES, 2),
            (arp::LENGTH, 58),
            (arp::LATCH, 1),
        ],
    ),
    pattern(
        "Pulse Chords",
        "Organs and plucks, for trance",
        &[(arp::LENGTH, 60)],
        "C.CC.CC.C.CC.CCC",
        &[(Velocity, &[100, 87, 70, 78])],
    ),
    pattern(
        "Off-Beat Bass",
        "House bass between the kicks",
        &[(arp::RATE, 4), (arp::LENGTH, 70)],
        ".L",
        &[],
    ),
    pattern(
        "Canter",
        "Rolling bass",
        &[(arp::LENGTH, 60)],
        "x.xx",
        &[(Velocity, &[100, 87, 65, 78])],
    ),
    pattern(
        "Three Three Two",
        "Piano and plucks",
        &[(arp::LENGTH, 90)],
        "x..x..x.",
        &[(Velocity, &[100, 100, 100, 87, 100, 100, 78, 100])],
    ),
    pattern(
        "Long Threes",
        "Figures that run over the bar line",
        &[(arp::RESTART, arp::SONG), (arp::LENGTH, 70)],
        "",
        &[(Velocity, &[100, 63, 75])],
    ),
    pattern(
        "Rubber Line",
        "A mono synth with Glide",
        &[(arp::ORDER, 4), (arp::LENGTH, 55)],
        "xx.xx-x.xxx.x-x.",
        &[
            (Velocity, &[100, 67, 83, 75, 96, 83, 67, 83]),
            (Length, &[200, 100, 100, 200, 100, 100, 100, 100, 100, 200]),
            (
                Pitch,
                &[0, 12, 0, 0, 0, 0, -12, 0, 0, 0, 12, 0, 0, 0, -12, 0],
            ),
        ],
    ),
    pattern(
        "Deep Thumb",
        "Bass and chord from one hand",
        &[(arp::VARIATION, 4), (arp::LENGTH, 60)],
        "",
        &[(Velocity, &[100, 65, 80, 65])],
    ),
    pattern(
        "Found Riff",
        "Hooks. Turn Seed until you like one",
        &[
            (arp::VARIATION, 8),
            (arp::RESTART, 1),
            (arp::OCTAVES, 2),
            (arp::LENGTH, 55),
        ],
        "xx.x.xx.x.xx.xx.",
        &[(Velocity, &[100, 70, 85]), (Pitch, &[0, 0, 0, 0, 12])],
    ),
    pattern(
        "Parade Turn",
        "Build-ups and fills at the end of a bar",
        &[(arp::OCTAVES, 2), (arp::LENGTH, 70)],
        "",
        &[(Hits, &[1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 3, 4])],
    ),
    preset(
        "Lantern Rain",
        "Bells and ambient",
        &[
            (arp::RATE, 5),
            (arp::OCTAVES, 3),
            (arp::VARIATION, 7),
            (arp::RESTART, arp::SONG),
            (arp::LENGTH, 100),
            (arp::LEGATO, 60),
            (arp::CHANCE, 70),
        ],
    ),
    preset(
        "Harp Sweep",
        "Runs into the next part",
        &[
            (arp::RATE, 10),
            (arp::OCTAVES, 4),
            (arp::VARIATION, 1),
            (arp::RESTART, arp::CHORD),
            (arp::LENGTH, 100),
            (arp::LEGATO, 100),
        ],
    ),
    pattern(
        "Left Hand, Right Hand",
        "Piano behind a voice",
        &[(arp::RATE, 4), (arp::LENGTH, 75)],
        "LCHC",
        &[(Velocity, &[100, 73, 86, 73])],
    ),
];

/// A voice that is off.
const OFF: i32 = 25;

macro_rules! voices {
    ($a:expr, $b:expr, $c:expr, $d:expr, $e:expr, $f:expr $(, $place:expr => $value:expr)*) => {
        &[(1, $a), (2, $b), (3, $c), (4, $d), (5, $e), (6, $f) $(, ($place, $value))*]
    };
}

// The first eight are from the time before voicings.
const CHORD: &[MidiPreset] = &[
    preset(
        "Major",
        "Major chords, or those of a key before a Transposer with Song Key",
        voices!(0, 4, 7, OFF, OFF, OFF),
    ),
    preset(
        "Minor",
        "Minor chords for each key",
        voices!(0, 3, 7, OFF, OFF, OFF),
    ),
    preset(
        "Major Seventh",
        "Warm keys, also before a Transposer with Song Key",
        voices!(0, 4, 7, 11, OFF, OFF),
    ),
    preset(
        "Minor Seventh",
        "House and soul chords",
        voices!(0, 3, 7, 10, OFF, OFF),
    ),
    preset(
        "Dominant Seventh",
        "Blues and funk",
        voices!(0, 4, 7, 10, OFF, OFF),
    ),
    preset(
        "Suspended Fourth",
        "Chords that want to move on",
        voices!(0, 5, 7, OFF, OFF, OFF),
    ),
    preset(
        "Open Fifth",
        "Guitars and big synths",
        voices!(0, 7, 12, OFF, OFF, OFF),
    ),
    preset(
        "Minor Ninth",
        "Deep house and ballads",
        voices!(0, 3, 7, 10, 14, OFF),
    ),
    preset(
        "Third in Key",
        "A second voice, before a Transposer with Song Key",
        voices!(0, 4, OFF, OFF, OFF, OFF),
    ),
    preset(
        "Sixth Below in Key",
        "A lower voice, before a Transposer with Song Key",
        voices!(0, -8, OFF, OFF, OFF, OFF),
    ),
    preset(
        "Ninth in Key",
        "Rich chords, before a Transposer with Song Key",
        voices!(0, 4, 7, 11, 14, OFF),
    ),
    preset(
        "Close Hands",
        "Keys that move little from chord to chord",
        voices!(0, 4, 7, OFF, OFF, OFF, chord::VOICING => 1),
    ),
    preset(
        "Warm Open",
        "Pads and strings with a bass",
        voices!(0, 4, 7, 11, OFF, OFF, chord::VOICING => 4, chord::LOWEST => 57),
    ),
    preset(
        "Six Strings",
        "Guitars",
        voices!(0, 7, 12, 16, 19, 24, chord::STRUM => 40, chord::TILT => -15),
    ),
    preset(
        "Strummed Eighths",
        "Rhythm guitar: every second 1/8 goes up again",
        voices!(0, 7, 12, 16, 19, 24, chord::STRUM => 36, chord::DIRECTION => 2),
    ),
    preset(
        "Slow Harp",
        "Intros and endings",
        voices!(0, 4, 7, 11, 14, 19, chord::STRUM => 480, chord::TILT => 20),
    ),
    preset(
        "Octaves",
        "Bass and lead",
        voices!(0, 12, OFF, OFF, OFF, OFF),
    ),
    preset(
        "Suspended Second",
        "Open chords that are neither major nor minor",
        voices!(0, 2, 7, OFF, OFF, OFF),
    ),
    preset(
        "Left-Hand Chords",
        "Chords below middle C, a melody above",
        voices!(0, 4, 7, OFF, OFF, OFF, chord::VOICING => 1, chord::LOWEST => 48, chord::LOW_KEY + 1 => 59),
    ),
];

// Middle C is 60, and Root is not named here.
const TRANSPOSER: &[MidiPreset] = &[
    preset(
        "Song Key",
        "Every note in the key of the song",
        &[(transpose::MORE, transpose::SONG_KEY)],
    ),
    preset(
        "Only Song Notes",
        "Wrong keys stay silent",
        &[
            (transpose::MORE, transpose::SONG_KEY),
            (transpose::OUTSIDE, 2),
        ],
    ),
    preset(
        "Up a Third",
        "A second voice above, on a track of its own",
        &[
            (transpose::MORE, transpose::SONG_KEY),
            (transpose::STEPS, 2),
        ],
    ),
    preset(
        "Down a Sixth",
        "A second voice below, on a track of its own",
        &[
            (transpose::MORE, transpose::SONG_KEY),
            (transpose::STEPS, -5),
        ],
    ),
    preset(
        "Major Scale",
        "Bright melodies. Set Root",
        &[(transpose::SCALE, 1)],
    ),
    preset(
        "Minor Scale",
        "Dark melodies. Set Root",
        &[(transpose::SCALE, 2)],
    ),
    preset(
        "Harmonic Minor",
        "Tension before the end of a phrase. Set Root",
        &[(transpose::MORE, 3)],
    ),
    preset(
        "Blues",
        "Solos over a blues. Set Root",
        &[(transpose::MORE, 9)],
    ),
    preset(
        "Five Notes",
        "Solos without a wrong note. Set Root",
        &[(transpose::SCALE, 4)],
    ),
    preset(
        "Dominant Desert",
        "Flamenco and metal lines. Set Root",
        &[(transpose::MORE, 10)],
    ),
    preset(
        "Whole Tones",
        "Dream scenes and effects. Set Root",
        &[(transpose::MORE, 12)],
    ),
    preset(
        "Octave Up",
        "Leads and doubled lines",
        &[(transpose::BY, 12)],
    ),
    preset(
        "Octave Down",
        "Low lines and basses",
        &[(transpose::BY, -12)],
    ),
];

const VELOCITY: &[MidiPreset] = &[
    preset(
        "Softer Touch",
        "A light hand on a keyboard that is too loud",
        &[(velocity::CURVE, -35)],
    ),
    preset(
        "Harder Touch",
        "A keyboard with stiff keys",
        &[(velocity::CURVE, 35)],
    ),
    preset(
        "Even Piano",
        "Ballads, and chords behind a voice",
        &[(velocity::DYNAMICS, 60), (velocity::CENTER, 78)],
    ),
    preset(
        "Even Drums",
        "Programmed kits that jump out",
        &[(velocity::DYNAMICS, 40), (velocity::CENTER, 96)],
    ),
    preset(
        "More Contrast",
        "Takes that sound flat",
        &[(velocity::DYNAMICS, 140), (velocity::CENTER, 76)],
    ),
    preset(
        "Quieter Ghosts",
        "Snares: soft strokes step back, accents stay",
        &[(velocity::DYNAMICS, 160), (velocity::CENTER, 100)],
    ),
    preset(
        "Pad Bed",
        "Pads under a voice",
        &[(velocity::DYNAMICS, 25), (velocity::CENTER, 64)],
    ),
    preset(
        "Organ",
        "One level for every key",
        &[(velocity::FIXED, 100)],
    ),
    preset(
        "No Whispers",
        "Soft notes that get lost in the mix",
        &[(velocity::LEAST, 45)],
    ),
    preset(
        "Gentle Top",
        "Samples that are harsh when you play hard",
        &[(velocity::MOST, 105)],
    ),
    preset(
        "Bright Highs",
        "A melody on top of its chords",
        &[(velocity::TRACK, 60)],
    ),
    preset(
        "Weighty Lows",
        "A strong left hand",
        &[(velocity::TRACK, -60)],
    ),
];

const REPEATER: &[MidiPreset] = &[
    preset(
        "Dotted Echo",
        "Plucks and short leads",
        &[
            (repeat::REPEATS, 4),
            (repeat::INTERVAL, 3),
            (repeat::VELOCITY, 0),
            (repeat::RATIO, 70),
        ],
    ),
    preset(
        "Quarter Echo",
        "Keys with room between the notes",
        &[
            (repeat::REPEATS, 3),
            (repeat::INTERVAL, 1),
            (repeat::VELOCITY, 0),
            (repeat::RATIO, 60),
        ],
    ),
    preset(
        "Slapback",
        "Bass and lead",
        &[
            (repeat::REPEATS, 1),
            (repeat::INTERVAL, 7),
            (repeat::VELOCITY, 0),
            (repeat::RATIO, 75),
        ],
    ),
    preset(
        "Double Stroke",
        "Snare, two strokes for one",
        &[
            (repeat::REPEATS, 1),
            (repeat::INTERVAL, 11),
            (repeat::VELOCITY, 0),
            (repeat::RATIO, 65),
        ],
    ),
    preset(
        "Triple Stroke",
        "Snare, three strokes for one",
        &[
            (repeat::REPEATS, 2),
            (repeat::INTERVAL, 11),
            (repeat::VELOCITY, 0),
            (repeat::RATIO, 70),
        ],
    ),
    preset(
        "Snare Roll",
        "Snares on keys 38 to 40. The clap on 39 of Drums rolls, too",
        &[
            (repeat::REPEATS, 8),
            (repeat::INTERVAL, 10),
            (repeat::VELOCITY, 0),
            (repeat::RATIO, 92),
            (repeat::LOW_KEY, 38),
            (repeat::LOW_KEY + 1, 40),
        ],
    ),
    preset(
        "Dropped Ball",
        "Effects: echoes that come closer and closer",
        &[
            (repeat::REPEATS, 14),
            (repeat::INTERVAL, 4),
            (repeat::VELOCITY, 0),
            (repeat::RATIO, 88),
            (repeat::SPACING, 82),
        ],
    ),
    preset(
        "Slowing Wheel",
        "Endings: echoes that slow down",
        &[
            (repeat::REPEATS, 7),
            (repeat::INTERVAL, 10),
            (repeat::VELOCITY, 0),
            (repeat::RATIO, 85),
            (repeat::SPACING, 130),
        ],
    ),
    preset(
        "Climbing Octaves",
        "Bells and synths",
        &[
            (repeat::REPEATS, 3),
            (repeat::INTERVAL, 4),
            (repeat::VELOCITY, 0),
            (repeat::PITCH, 12),
            (repeat::RATIO, 80),
        ],
    ),
    preset(
        "Falling Fifths",
        "Melodies with few notes",
        &[
            (repeat::REPEATS, 3),
            (repeat::INTERVAL, 5),
            (repeat::VELOCITY, 0),
            (repeat::PITCH, -7),
            (repeat::RATIO, 80),
        ],
    ),
    preset(
        "Dub Luck",
        "Stabs that never echo twice the same",
        &[
            (repeat::REPEATS, 8),
            (repeat::INTERVAL, 3),
            (repeat::VELOCITY, 0),
            (repeat::RATIO, 85),
            (repeat::CHANCE, 55),
        ],
    ),
    preset(
        "Hat Doubles",
        "Hi-hats on keys 42 to 46. The toms on 43 and 45 of Drums change, too",
        &[
            (repeat::REPEATS, 1),
            (repeat::INTERVAL, 10),
            (repeat::VELOCITY, 0),
            (repeat::RATIO, 80),
            (repeat::CHANCE, 40),
            (repeat::LOW_KEY, 42),
            (repeat::LOW_KEY + 1, 46),
        ],
    ),
];

// Only Dice uses the old Velocity, whose errors know nothing of each other.
// Human Timing is twice as many ticks as somebody is off by in milliseconds, at 120 BPM. The
// seeds are chosen so that Chance never takes the first beat of a song, on drums or in a chord.
const RANDOMIZER: &[MidiPreset] = &[
    preset(
        "Steady Drummer",
        "Kits that sound programmed. They play a little later",
        &[
            (random::VELOCITY, 0),
            (random::TIMING, 8),
            (random::TOUCH, 5),
        ],
    ),
    preset(
        "Loose Drummer",
        "Slow beats and lo-fi. They play later",
        &[
            (random::VELOCITY, 0),
            (random::TIMING, 20),
            (random::TOUCH, 9),
        ],
    ),
    preset(
        "Living Hi-Hat",
        "Hi-hats on keys 42 to 46. The toms on 43 and 45 of Drums change, too",
        &[
            (random::VELOCITY, 0),
            (random::TOUCH, 10),
            (random::LOW_KEY, 42),
            (random::LOW_KEY + 1, 46),
        ],
    ),
    preset(
        "Piano Hands",
        "Quantized piano. It plays a little later, but chords stay together",
        &[
            (random::VELOCITY, 0),
            (random::TIMING, 12),
            (random::TOUCH, 6),
        ],
    ),
    preset(
        "String Section",
        "Strings and pads. They play later",
        &[
            (random::VELOCITY, 0),
            (random::TIMING, 24),
            (random::TOUCH, 5),
        ],
    ),
    preset(
        "Breath",
        "Winds and voices",
        &[(random::VELOCITY, 0), (random::TOUCH, 8)],
    ),
    preset(
        "Drop a Few",
        "Busy hi-hats and arpeggios",
        &[
            (random::VELOCITY, 0),
            (random::CHANCE, 90),
            (random::SEED, 386),
        ],
    ),
    preset(
        "Half of Them",
        "A new, sparse rhythm from a full one",
        &[
            (random::VELOCITY, 0),
            (random::CHANCE, 50),
            (random::SEED, 28540),
        ],
    ),
    preset(
        "Two-Bar Luck",
        "Percussion that repeats every two bars",
        &[
            (random::VELOCITY, 0),
            (random::CHANCE, 75),
            (random::EVERY, 2),
            (random::SEED, 182),
        ],
    ),
    preset(
        "Wandering Tune",
        "Melodies, before a Transposer with Song Key",
        &[(random::VELOCITY, 0), (random::PITCH, 7)],
    ),
    preset(
        "Shimmer",
        "Bells, before a Transposer with Song Key",
        &[
            (random::VELOCITY, 0),
            (random::PITCH, 12),
            (random::CHANCE, 60),
            (random::TOUCH, 8),
            (random::SEED, 7910),
        ],
    ),
    preset(
        "Dice",
        "Experiments: every note has its own velocity",
        &[(random::VELOCITY, 40)],
    ),
];

impl MidiPreset {
    /// The number of each field that this preset sets.
    fn fields(&self, effect: MidiEffect) -> Vec<(u16, f64)> {
        let mut knobs: Vec<_> = effect.knobs().iter().map(|k| (k.id, k.default)).collect();
        for (place, value) in self.knobs {
            knobs[*place].1 = *value;
        }
        if effect == MidiEffect::Transposer {
            knobs.remove(transpose::ROOT);
        }
        if effect == MidiEffect::Arpeggiator {
            if !self.steps.is_empty() {
                knobs[arp::STEPS].1 = self.steps.len() as i32;
            }
            for lane in StepLane::ALL {
                let mut values = [lane.neutral(); MIDI_STEPS];
                if lane == StepLane::Kind {
                    for (value, letter) in values.iter_mut().zip(self.steps.chars()) {
                        *value = StepLane::kind(letter).unwrap_or(step::NOTE);
                    }
                }
                if let Some((_, drawn)) = self.lanes.iter().find(|(of, _)| *of == lane) {
                    values[..drawn.len()].copy_from_slice(drawn);
                    let own = match lane {
                        StepLane::Velocity => Some(arp::VELOCITY_STEPS),
                        StepLane::Pitch => Some(arp::PITCH_STEPS),
                        _ => None,
                    };
                    if let Some(own) = own {
                        knobs[own].1 = drawn.len() as i32;
                    }
                }
                let values = values.into_iter().enumerate();
                knobs.extend(values.map(|(step, value)| (lane.id(step), value)));
            }
        }
        let fields = knobs.into_iter().map(|(id, value)| (id, value.into()));
        fields.collect()
    }
}

impl MidiEffect {
    /// In the order of the menu. Their places are no part of a song.
    pub fn presets(self) -> &'static [MidiPreset] {
        match self {
            Self::Arpeggiator => ARPEGGIATOR,
            Self::Chord => CHORD,
            Self::Transposer => TRANSPOSER,
            Self::Velocity => VELOCITY,
            Self::NoteRepeater => REPEATER,
            Self::Randomizer => RANDOMIZER,
        }
    }

    /// What loading a preset writes: every field and its number.
    pub fn preset(self, index: usize) -> Option<Vec<(u16, f64)>> {
        Some(self.presets().get(index)?.fields(self))
    }
}
