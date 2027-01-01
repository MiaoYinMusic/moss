//! What comes out for one key, and what a click on a key below changes, without a window.

use super::*;
use moss_project_model::{MidiChain, PlayNote};

/// So long the key is held. The slowest strum takes half of it.
const LONG: Ticks = 2 * TICKS_PER_QUARTER;
/// As loud as the example of each MIDI effect.
const LOUD: u8 = 96;

/// The numbers and the chords of the keys, as the song or a curve has them.
#[derive(Clone, Copy)]
pub(super) struct Numbers<'a>(pub &'a BTreeMap<u16, f64>);

impl Numbers<'_> {
    pub fn get(self, id: u16) -> f64 {
        let usual = || parameter(id).default;
        self.0.get(&id).copied().unwrap_or_else(usual)
    }

    fn key(self, id: u16) -> u8 {
        self.get(id).round().clamp(0., 127.) as u8
    }

    pub fn is_per_key(self) -> bool {
        self.get(MODE) == 1.
    }

    /// Low Key and High Key.
    pub fn range(self) -> (u8, u8) {
        (self.key(RANGE[0]), self.key(RANGE[1]))
    }

    /// A key that is not goes through as it is.
    pub fn is_inside(self, key: u8) -> bool {
        let (low, high) = self.range();
        (low..=high).contains(&key)
    }

    /// The chord that this key has for itself in Per Key.
    pub fn of_key(self, key: u8) -> Vec<u8> {
        let from = chord_start(key);
        let own = self.0.range(from..from + VOICES.len() as u16);
        own.map(|(_, pitch)| *pitch as u8).collect()
    }

    /// The pitch at which each voice is set for this key, before Voicing. `None` is Off.
    pub fn voices(self, key: u8) -> [Option<i32>; VOICES.len()] {
        if self.is_per_key() {
            let mut own = self.of_key(key).into_iter().map(i32::from);
            return std::array::from_fn(|_| own.next());
        }
        VOICES.map(|id| {
            let shift = self.get(id).round();
            (shift < OFF).then(|| i32::from(key) + shift as i32)
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Tone {
    pub key: u8,
    pub velocity: u8,
    /// So long after the key was struck.
    pub start: Ticks,
}

/// What one key plays now.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Stroke {
    pub key: u8,
    /// The lowest first, and none twice.
    pub tones: Vec<Tone>,
    /// When the same ones start in the stroke after this one, if that goes the other way.
    pub back: Vec<Ticks>,
}

impl Stroke {
    pub fn of(numbers: Numbers, key: u8) -> Self {
        let chain = MidiChain::alone(MidiEffect::Chord, numbers.0);
        let play = |from: Ticks| {
            let end = from + LONG;
            let held = PlayNote {
                start: from,
                end,
                key,
                velocity: LOUD,
                hold: Default::default(),
            };
            let notes = chain.clone().plays(&[held], end).into_iter();
            let tone = |note: PlayNote| Tone {
                key: note.key,
                velocity: note.velocity,
                start: note.start - from,
            };
            let mut tones: Vec<_> = notes.map(tone).collect();
            tones.sort_by_key(|tone| (tone.key, tone.start));
            tones.dedup_by_key(|tone| tone.key);
            tones
        };
        let tones = play(0);
        let after = match numbers.get(DIRECTION) {
            2. => Some(TICKS_PER_QUARTER / 2),
            3. => Some(TICKS_PER_QUARTER / 4),
            _ => None,
        };
        let back = after.map(play).filter(|back| *back != tones);
        let back = back.into_iter().flatten().map(|tone| tone.start);
        Self {
            key,
            back: back.collect(),
            tones,
        }
    }

    pub fn has(&self, key: u8) -> bool {
        self.tones.iter().any(|tone| tone.key == key)
    }
}

/// Why no voice can be at the key that was clicked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Refused {
    SixVoices,
    TooFar,
}

impl Refused {
    pub fn word(self) -> &'static str {
        match self {
            Self::SixVoices => t!("Six Voices at Most"),
            Self::TooFar => t!("Too Far for a Voice"),
        }
    }
}

/// A voice and where it goes. `None` is Off.
pub(super) type Move = (usize, Option<u8>);

/// What a click on this key below does to the chord of the key that `stroke` is about. The other
/// voices keep their places, because a curve can turn each of them. Nothing happens to the bass
/// that Voicing adds, which is no voice.
pub(super) fn click(numbers: Numbers, stroke: &Stroke, key: u8) -> Result<Option<Move>, Refused> {
    let pitch = i32::from(key);
    let sounds = stroke.has(key);
    let has_bass = numbers.get(VOICING).round() >= CLOSE_AND_BASS;
    let lowest = parameter(LOWEST).clamp(numbers.get(LOWEST).round());
    // Only the added bass can sound below the player's Lowest Note.
    if sounds && has_bass && f64::from(key) < lowest {
        return Ok(None);
    }
    let voices = numbers.voices(stroke.key);
    let first = |is_it: &dyn Fn(i32) -> bool| voices.iter().position(|v| v.is_some_and(is_it));
    if let Some(voice) = first(&|voice| voice == pitch) {
        return Ok(Some((voice, None)));
    }
    if sounds {
        // Voicing has brought a voice here from another octave.
        let voice = first(&|voice| (voice - pitch) % 12 == 0);
        return Ok(voice.map(|voice| (voice, None)));
    }
    let free = voices.iter().position(Option::is_none);
    let free = free.ok_or(Refused::SixVoices)?;
    if !numbers.is_per_key() && (pitch - i32::from(stroke.key)).abs() > FARTHEST {
        return Err(Refused::TooFar);
    }
    Ok(Some((free, Some(key))))
}

/// The chord of the key itself after this.
pub(super) fn moved(voices: [Option<i32>; VOICES.len()], (voice, to): Move) -> Vec<u8> {
    let mut voices = voices.map(|pitch| pitch.and_then(|pitch| u8::try_from(pitch).ok()));
    voices[voice] = to;
    voices.into_iter().flatten().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(own: &[(u16, f64)]) -> BTreeMap<u16, f64> {
        own.iter().copied().collect()
    }

    fn clicked(own: &[(u16, f64)], pressed: u8, key: u8) -> Result<Option<Move>, Refused> {
        let knobs = set(own);
        let numbers = Numbers(&knobs);
        click(numbers, &Stroke::of(numbers, pressed), key)
    }

    #[test]
    fn a_click_finds_the_voice_that_it_means() {
        // C E G, as a new Chord has it.
        assert_eq!(clicked(&[], 60, 64), Ok(Some((1, None))));
        assert_eq!(clicked(&[], 60, 71), Ok(Some((3, Some(71)))));
        // Voice 2 is Off, so it is the first that is free.
        assert_eq!(clicked(&[(3012, OFF)], 60, 71), Ok(Some((1, Some(71)))));
        // Two voices at one key: the first of them goes.
        assert_eq!(clicked(&[(3014, 7.)], 60, 67), Ok(Some((2, None))));
    }

    #[test]
    fn the_bass_of_close_has_no_voice() {
        // G2 is the G of Voice 3, an octave lower. The bass C2 is no voice.
        let close = [(VOICING, CLOSE_AND_BASS)];
        let knobs = set(&close);
        let sounds = Stroke::of(Numbers(&knobs), 60).tones;
        let sounds: Vec<_> = sounds.iter().map(|tone| tone.key).collect();
        assert_eq!(sounds, [48, 55, 60, 64]);
        assert_eq!(clicked(&close, 60, 48), Ok(None));
        assert_eq!(clicked(&close, 60, 55), Ok(Some((2, None))));
        // Voice 3 is set to G3, where nothing sounds now, and a click there finds it too.
        assert_eq!(clicked(&close, 60, 67), Ok(Some((2, None))));
    }

    #[test]
    fn a_sounding_bass_never_takes_away_a_voice_set_to_its_pitch() {
        for voicing in [CLOSE_AND_BASS, 4.] {
            let own = [(VOICING, voicing), (LOWEST, 72.)];
            let sounds = Stroke::of(Numbers(&set(&own)), 60);
            assert!(sounds.has(60));
            assert_eq!(clicked(&own, 60, 60), Ok(None));
            assert!(!sounds.has(64));
            assert_eq!(clicked(&own, 60, 64), Ok(Some((1, None))));

            // The player limits Lowest Note to 24, so the bass sounds even at the given limit.
            let low = [(VOICING, voicing), (LOWEST, 12.)];
            assert!(Stroke::of(Numbers(&set(&low)), 12).has(12));
            assert_eq!(clicked(&low, 12, 12), Ok(None));
            assert_eq!(clicked(&low, 24, 24), Ok(Some((0, None))));
        }
    }

    #[test]
    fn what_no_voice_can_have_is_refused() {
        assert_eq!(clicked(&[], 60, 84), Ok(Some((3, Some(84)))));
        assert_eq!(clicked(&[], 60, 85), Err(Refused::TooFar));
        assert_eq!(clicked(&[], 60, 35), Err(Refused::TooFar));
        let six = [(3014, 11.), (3015, 14.), (3016, 19.)];
        assert_eq!(clicked(&six, 60, 62), Err(Refused::SixVoices));
        assert_eq!(clicked(&six, 60, 74), Ok(Some((4, None))));
        // The chord of a key can have any pitch.
        let own = [(MODE, 1.), (chord_start(60), 60.)];
        assert_eq!(clicked(&own, 60, 120), Ok(Some((1, Some(120)))));
        assert_eq!(clicked(&own, 60, 60), Ok(Some((0, None))));
    }

    #[test]
    fn the_way_back_is_there_only_if_it_is_another_one() {
        let back = |own: &[(u16, f64)]| Stroke::of(Numbers(&set(own)), 60).back;
        assert!(back(&[(STRUM, 30.)]).is_empty());
        assert!(back(&[(DIRECTION, 2.)]).is_empty());
        for direction in [2., 3.] {
            let own = [(STRUM, 30.), (DIRECTION, direction)];
            assert_eq!(back(&own), [480, 240, 0]);
        }
    }
}
