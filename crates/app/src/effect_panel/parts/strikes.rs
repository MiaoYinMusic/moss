//! What goes into a MIDI effect and what comes out of it, at the moment when one hears it.

use crate::effect_panel::News;
use moss_project_model::{
    MidiChain, MidiLight, MidiLightKind, PlayNote, TICKS_PER_QUARTER, TICKS_PER_WHOLE, Ticks,
};
use std::collections::VecDeque;

/// A window can look back at so many strikes.
const KEPT: usize = 16;
/// Of more strikes in one picture, only the last ones are worked out.
const AT_ONCE: usize = 8;
/// The player is less than this ahead of what is heard. A light further ahead comes from the
/// keyboard, whose clock is another one while the song stands.
const AHEAD: Ticks = TICKS_PER_WHOLE;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::effect_panel) enum State {
    /// Nobody has played yet.
    Example,
    Playing,
    LastPlayed,
}

impl State {
    /// The word in front of the notes.
    pub fn word(self) -> &'static str {
        match self {
            Self::Example => t!("Example"),
            Self::Playing => t!("Playing" as midi_effect),
            Self::LastPlayed => t!("Last Played"),
        }
    }
}

/// A note that is there now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::effect_panel) struct Down {
    pub key: u8,
    pub velocity: u8,
    /// When it was struck.
    pub tick: Ticks,
}

/// A note that has come in, and what the effect makes of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::effect_panel) struct Strike {
    pub note: Down,
    /// As the player has it, luck included. Nobody knows yet when the note ends, so the ends of
    /// these mean nothing.
    pub out: Vec<PlayNote>,
}

/// Follows the lights of the player for the window of one effect.
pub(in crate::effect_panel) struct Strikes {
    /// What comes in and has not been released, in the order of the strikes.
    pub held: Vec<Down>,
    /// What comes out of the effect. A note of a [`Strike`] sounds if it is among these.
    pub sounds: Vec<Down>,
    /// The step at which an arpeggiator is.
    pub step: Option<usize>,
    /// When the chord of an arpeggiator began. The key that began it can be up already.
    pub began: Option<Ticks>,
    /// The newest at the end.
    pub last: Vec<Strike>,
    /// The notes that were down together at the last strike, also when they are up again.
    pub chord: Vec<Down>,
    reach: Ticks,
    cursor: Option<u64>,
    /// These are not heard yet.
    waiting: VecDeque<MidiLight>,
    /// Where the last light was that counted.
    at: Ticks,
    /// Where the song was in the last picture.
    playhead: Ticks,
    was_playing: bool,
    /// Where the song stopped, until the player has said with a [`MidiLightKind::Clear`] that it
    /// knows of it.
    stopped: Option<Ticks>,
    /// What was held before the lights were cleared last, which was at this time.
    cleared: (Ticks, Vec<Down>),
}

impl Strikes {
    /// `reach` is how long after a strike the window still shows what comes of it. With 0 nothing
    /// is worked out: an arpeggiator plays all its keys together, and none of them alone.
    pub fn new(reach: Ticks) -> Self {
        Self {
            held: Vec::new(),
            sounds: Vec::new(),
            step: None,
            began: None,
            last: Vec::new(),
            chord: Vec::new(),
            reach,
            cursor: None,
            waiting: VecDeque::new(),
            at: Ticks::MIN,
            playhead: Ticks::MIN,
            was_playing: false,
            stopped: None,
            cleared: (Ticks::MIN, Vec::new()),
        }
    }

    pub fn state(&self) -> State {
        if !self.held.is_empty() || !self.sounds.is_empty() {
            State::Playing
        } else if self.last.is_empty() {
            State::Example
        } else {
            State::LastPlayed
        }
    }

    pub fn forget(&mut self) {
        *self = Self::new(self.reach);
    }

    /// For [`Alive::hear`], with each picture. Returns whether something is different now. It
    /// asks for the chain only if a note has come in.
    ///
    /// [`Alive::hear`]: crate::effect_panel::family::live::Alive::hear
    pub fn hear(&mut self, news: &News) -> bool {
        self.hear_strikes(news, AT_ONCE, |_, _, _| {})
    }

    /// Reports every new strike as it is heard, even when a chord is too large for the history.
    pub fn hear_each(
        &mut self,
        news: &News,
        mut each: impl FnMut(&Strike, Option<&MidiChain>),
    ) -> bool {
        self.hear_strikes(news, usize::MAX, |strike, chain, is_new| {
            if is_new {
                each(strike, chain);
            }
        })
    }

    /// The same, and also each note that sounds on behind a Clear. It can become something else
    /// then, because somebody has turned a knob.
    pub fn hear_each_again(
        &mut self,
        news: &News,
        mut each: impl FnMut(&Strike, Option<&MidiChain>),
    ) -> bool {
        self.hear_strikes(news, usize::MAX, |strike, chain, _| each(strike, chain))
    }

    /// A Clear and its replacement lights can arrive in separate frames.
    pub fn keeps(&self, note: Down) -> bool {
        self.held.contains(&note) || self.cleared.1.contains(&note)
    }

    fn hear_strikes(
        &mut self,
        news: &News,
        limit: usize,
        mut each: impl FnMut(&Strike, Option<&MidiChain>, bool),
    ) -> bool {
        let Some(lights) = news.ask.lights() else {
            return self.clear(Ticks::MIN);
        };
        let Some(place) = news.ask.place() else {
            self.cursor = Some(lights.now());
            self.waiting.clear();
            return self.clear(Ticks::MIN);
        };
        let cursor = self.cursor.get_or_insert_with(|| lights.now());
        if !lights.knows(*cursor) {
            // The track was made anew, and nobody will hear these.
            self.waiting.clear();
        }
        lights.read(cursor, |light| self.waiting.push_back(light));

        let playhead = (news.song.beat * TICKS_PER_QUARTER as f64).round() as Ticks;
        let before = std::mem::replace(&mut self.playhead, playhead);
        let has_jumped_back = playhead < before;
        let was_playing = std::mem::replace(&mut self.was_playing, news.song.is_playing);
        let is_clear = |light: &MidiLight| light.kind == MidiLightKind::Clear;
        let until_clear =
            |waiting: &VecDeque<_>| waiting.iter().rposition(is_clear).map_or(0, |n| n + 1);
        if news.song.is_playing {
            self.stopped = None;
        } else if was_playing {
            self.stopped = Some(before.max(playhead));
        }
        // Those that the player was ahead with when it stopped wait for its Clear.
        let stopping = self.stopped.filter(|_| until_clear(&self.waiting) == 0);
        // So many of them are over, wherever they are.
        let mut past = if let Some(stop) = stopping {
            let heard = self.waiting.iter().take_while(|light| light.tick <= stop);
            heard.count()
        } else if !news.song.is_playing {
            self.waiting.len()
        } else if has_jumped_back {
            until_clear(&self.waiting)
        } else {
            0
        };
        // Nobody heard those.
        let stop = self.stopped.take_if(|_| stopping.is_none());
        let mut stopped = stop.map_or(0, |_| until_clear(&self.waiting));
        let mut is_new = false;
        let mut struck = Vec::new();
        let mut again = Vec::new();
        let mut came = Vec::new();
        while let Some(&light) = self.waiting.front()
            && (past > 0 || stopping.is_none() && self.is_heard(light))
        {
            self.waiting.pop_front();
            past = past.saturating_sub(1);
            match light.kind {
                MidiLightKind::Begins => {}
                MidiLightKind::Clear => self.at = light.tick,
                // Behind a Clear it can have begun earlier.
                _ => self.at = self.at.max(light.tick),
            }
            if let MidiLightKind::Note { key, velocity } | MidiLightKind::Again { key, velocity } =
                light.kind
                && velocity != 0
                && light.passed == place + 1
            {
                came.push((light.tick, key, velocity));
            }
            let (count, restored) = (struck.len(), again.len());
            is_new |= self.take(light, place, &mut struck, &mut again);
            if stopped > 0 && stop.is_some_and(|stop| light.tick > stop) {
                struck.truncate(count);
                again.truncate(restored);
            }
            if let Some(&note) = struck.get(count) {
                let is_there = |old: &Down| old.tick == note.tick || self.held.contains(old);
                (self.chord).retain(|old| old.key != note.key && is_there(old));
                self.chord.push(note);
            }
            stopped = stopped.saturating_sub(1);
        }
        if !news.song.is_playing {
            self.at = Ticks::MIN;
        }

        let from = struck.len().saturating_sub(limit);
        let again = again.into_iter().map(|note| (note, false));
        let new = struck[from..].iter().map(|note| (*note, true));
        let mut notes = again.chain(new).peekable();
        let chain = (self.reach > 0 && notes.peek().is_some()).then(|| news.ask.chain());
        for (note, is_new) in notes {
            let end = note.tick + self.reach;
            let alone = PlayNote {
                start: note.tick,
                end,
                key: note.key,
                velocity: note.velocity,
                hold: Default::default(),
            };
            let chain = chain.clone().flatten().map(|chain| {
                // While the song stands, the clock of the keyboard goes on without its key.
                let key = chain.song_key(if news.song.is_playing {
                    note.tick
                } else {
                    playhead
                });
                chain.with_key_at(note.tick, key)
            });
            let out = chain.clone().map(|chain| chain.plays(&[alone], end));
            let mut out = out.unwrap_or_default();
            for note in &mut out {
                // A number can have been turned since. The lights say what the player played, and
                // an echo of an earlier strike can have the same key.
                let played = || came.iter().filter(|l| (l.0, l.1) == (note.start, note.key));
                if !played().any(|light| light.2 == note.velocity)
                    && let Some(light) = played().next()
                {
                    note.velocity = light.2;
                }
            }
            let strike = Strike { note, out };
            each(&strike, chain.as_ref(), is_new);
            if is_new {
                self.last.push(strike);
            } else if let Some(old) = self.last.iter_mut().rfind(|old| old.note == note) {
                // A cycle strikes the same note again, and the newest one sounds.
                *old = strike;
            }
        }
        self.last.drain(..self.last.len().saturating_sub(KEPT));
        is_new
    }

    fn is_heard(&self, light: MidiLight) -> bool {
        let ahead = |from| from..=from + AHEAD;
        if light.kind == MidiLightKind::Clear && light.tick < self.at {
            // The player has jumped back, and what is heard has not yet.
            return !ahead(self.at).contains(&self.playhead);
        }
        light.tick <= self.playhead || !ahead(self.playhead).contains(&light.tick)
    }

    /// Returns whether something is different now.
    fn take(
        &mut self,
        light: MidiLight,
        place: usize,
        struck: &mut Vec<Down>,
        again: &mut Vec<Down>,
    ) -> bool {
        let tick = light.tick;
        let (key, velocity) = match light.kind {
            MidiLightKind::Clear | MidiLightKind::RegionEnd => return self.clear(tick),
            MidiLightKind::Begins => {
                return light.passed == place && self.began.replace(tick) != Some(tick);
            }
            MidiLightKind::Step(step) => {
                let is_own = light.passed == place;
                let step = if is_own { Some(step) } else { self.step };
                return std::mem::replace(&mut self.step, step) != step;
            }
            MidiLightKind::Note { key, velocity } | MidiLightKind::Again { key, velocity } => {
                (key, velocity)
            }
        };
        let mut note = Down {
            key,
            velocity,
            tick,
        };
        let is_in = light.passed == place;
        if is_in && velocity != 0 {
            // Behind a Clear comes what is still held, and that is no new strike. But a jump can
            // lead into another note of the same key.
            let (cleared, before) = &mut self.cleared;
            let is_again = matches!(light.kind, MidiLightKind::Again { .. });
            let is_same =
                |old: &Down| is_again && old.key == key && (old.tick == tick || tick == *cleared);
            match before.iter().position(is_same) {
                Some(n) => {
                    note = before.remove(n);
                    again.push(note);
                }
                None => struck.push(note),
            }
        }
        let notes = if is_in {
            &mut self.held
        } else if light.passed == place + 1 {
            &mut self.sounds
        } else {
            return false;
        };
        let count = notes.len();
        notes.retain(|note| note.key != key);
        if velocity == 0 {
            return notes.len() != count;
        }
        let place = notes.partition_point(|old| old.tick <= note.tick);
        notes.insert(place, note);
        true
    }

    /// Nothing sounds any more. What was played last stays.
    fn clear(&mut self, tick: Ticks) -> bool {
        self.cleared = (tick, std::mem::take(&mut self.held));
        let had_sound = !self.sounds.is_empty();
        self.sounds.clear();
        let had_step = self.step.take().is_some();
        let had_chord = self.began.take().is_some();
        had_sound || had_step || had_chord || !self.cleared.1.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::effect_panel::{Ask, Song};
    use moss_project_model::{
        KeySignature, MidiChain, MidiEffect, MidiInput, MidiLights, MidiPlayer, MidiScore,
        Performance,
    };
    use std::cell::Cell;
    use std::collections::BTreeMap;

    const Q: Ticks = TICKS_PER_QUARTER;

    /// One effect whose player is ahead of what is heard.
    struct Stand {
        lights: MidiLights,
        chain: MidiChain,
        score: MidiScore,
        player: MidiPlayer,
        is_on: bool,
        asked: Cell<usize>,
    }

    impl Ask for Stand {
        fn chain(&self) -> Option<MidiChain> {
            self.asked.set(self.asked.get() + 1);
            Some(self.chain.clone())
        }
        fn lights(&self) -> Option<&MidiLights> {
            Some(&self.lights)
        }
        fn place(&self) -> Option<usize> {
            self.is_on.then_some(0)
        }
    }

    impl Stand {
        /// A Transposer that goes up by an octave, with these notes in the song: start, end and
        /// key.
        fn new(notes: &[(Ticks, Ticks, u8)]) -> Self {
            let chain = MidiChain::alone(MidiEffect::Transposer, &BTreeMap::from([(3020, 12.)]));
            Self::with(chain, notes)
        }

        fn with(chain: MidiChain, notes: &[(Ticks, Ticks, u8)]) -> Self {
            let notes = notes.iter().map(|&(start, end, key)| PlayNote {
                start,
                end,
                key,
                velocity: 100,
                hold: Default::default(),
            });
            let music = Performance {
                notes: notes.collect(),
                ..Performance::default()
            };
            Self {
                lights: MidiLights::default(),
                score: chain.clone().score(&music, [4 * Q]),
                chain,
                player: MidiPlayer::default(),
                is_on: true,
                asked: Cell::new(0),
            }
        }

        fn play(&mut self, until: Ticks) {
            let lights = Some(&self.lights);
            (self.player).run_lit(&self.score, until, true, &[], lights, |_, _, _| {});
        }

        fn stop(&mut self, at: Ticks) {
            self.player.reset();
            let lights = Some(&self.lights);
            (self.player).run_lit(&self.score, at, false, &[], lights, |_, _, _| {});
        }

        /// Somebody strikes a key, or lets it go.
        fn press(&mut self, tick: Ticks, key: u8, velocity: u8, is_playing: bool) {
            let input = [(tick, MidiInput::Key { key, velocity })];
            let lights = Some(&self.lights);
            let until = tick + 1;
            (self.player).run_lit(&self.score, until, is_playing, &input, lights, |_, _, _| {});
        }

        fn picture(&self, strikes: &mut Strikes, playhead: Option<Ticks>) -> bool {
            let heard = BTreeMap::new();
            let song = Song {
                beat: playhead.unwrap_or(0) as f64 / Q as f64,
                is_playing: playhead.is_some(),
                ..Song::default()
            };
            strikes.hear(&News {
                song,
                ask: self,
                ..News::quiet(&heard)
            })
        }
    }

    /// The window opens before anything has been played.
    fn open(stand: &Stand) -> Strikes {
        let mut strikes = Strikes::new(4 * Q);
        assert!(!stand.picture(&mut strikes, None));
        assert_eq!(strikes.state(), State::Example);
        strikes
    }

    fn keys(notes: &[Down]) -> Vec<u8> {
        notes.iter().map(|note| note.key).collect()
    }

    #[test]
    fn chinese_distinguishes_playing_notes_from_playing_the_song() {
        const TEST: &str = concat!(
            "effect_panel::parts::strikes::tests::",
            "chinese_distinguishes_playing_notes_from_playing_the_song"
        );
        if !crate::ui_tests::automation::in_each_language(TEST, &["zh-Hans"]) {
            return;
        }
        assert_eq!(State::Playing.word(), "演奏中");
        assert_eq!(t!("Playing"), "播放中");
        assert!(t!("Click a key below to add a note").starts_with("点按下方琴键"));
        assert!(t!("Click keys below to set Own Notes").starts_with("点按下方琴键"));
        assert!(t!("Click keys to build the chord").starts_with("点按琴键"));
    }

    #[test]
    fn an_example_becomes_the_played_notes_and_then_last_played() {
        let mut stand = Stand::new(&[(Q, 2 * Q, 60), (Q, 3 * Q, 64)]);
        let mut strikes = open(&stand);
        stand.play(4 * Q);
        assert!(stand.picture(&mut strikes, Some(Q)));
        assert_eq!(strikes.state(), State::Playing);
        assert_eq!(keys(&strikes.held), [60, 64]);
        assert_eq!(keys(&strikes.sounds), [72, 76]);
        let out = strikes.last.iter().map(|strike| strike.out[0]);
        let out: Vec<_> = out.map(|note| (note.start, note.key)).collect();
        assert_eq!(out, [(Q, 72), (Q, 76)]);
        assert!(stand.picture(&mut strikes, Some(2 * Q)));
        assert_eq!(keys(&strikes.held), [64]);
        assert!(stand.picture(&mut strikes, Some(3 * Q)));
        assert_eq!(strikes.state(), State::LastPlayed);
        assert_eq!(strikes.last.len(), 2);
    }

    #[test]
    fn last_played_keeps_only_the_keys_held_together_at_the_last_strike() {
        let mut stand = Stand::new(&[]);
        let mut strikes = open(&stand);
        for (tick, key, velocity) in [
            (0, 60, 100),
            (Q, 62, 100),
            (2 * Q, 60, 0),
            (3 * Q, 64, 100),
            (4 * Q, 62, 0),
            (4 * Q, 64, 0),
        ] {
            stand.press(tick, key, velocity, false);
            stand.picture(&mut strikes, None);
        }
        assert_eq!(strikes.state(), State::LastPlayed);
        assert_eq!(keys(&strikes.chord), [62, 64]);
    }

    #[test]
    fn a_light_waits_until_it_is_heard() {
        let mut stand = Stand::new(&[(Q, 2 * Q, 60)]);
        let mut strikes = open(&stand);
        stand.play(2 * Q);
        assert!(!stand.picture(&mut strikes, Some(Q - 1)));
        assert_eq!(strikes.state(), State::Example);
        assert!(stand.picture(&mut strikes, Some(Q)));
        assert_eq!(strikes.state(), State::Playing);

        // While the song stands, the keyboard has a clock of its own.
        let mut stand = Stand::new(&[]);
        let mut strikes = open(&stand);
        stand.press(70 * Q, 60, 100, false);
        assert!(stand.picture(&mut strikes, None));
        assert_eq!(strikes.held[0].tick, 70 * Q);
        // Also if the song begins before the next picture.
        stand.press(71 * Q, 64, 100, false);
        stand.press(72 * Q, 60, 0, false);
        assert!(stand.picture(&mut strikes, Some(0)));
        assert_eq!(keys(&strikes.held), [64]);
    }

    #[test]
    fn a_loop_is_shown_as_it_is_heard() {
        // The player is half a beat ahead, and a picture comes at each quarter of a beat.
        let mut stand = Stand::new(&[(0, Q / 2, 60), (Q, Q + Q / 2, 62), (2 * Q, 4 * Q, 64)]);
        let mut strikes = open(&stand);
        let (length, step) = (3 * Q, Q / 4);
        let mut seen = Vec::new();
        for n in 0..24 {
            let (heard, ahead) = (n * step % length, (n * step + Q / 2) % length);
            if ahead == 0 {
                stand.play(length);
                stand.player.seek(&stand.score, 0);
            } else {
                stand.play(ahead);
            }
            stand.picture(&mut strikes, Some(heard));
            seen.push(keys(&strikes.held));
        }
        let once = |n: i64| match n * step {
            at if at < Q / 2 => vec![60],
            at if at < Q => vec![],
            at if at < Q + Q / 2 => vec![62],
            at if at < 2 * Q => vec![],
            _ => vec![64],
        };
        let expected: Vec<_> = (0..24).map(|n| once(n % 12)).collect();
        assert_eq!(seen, expected);
        let struck: Vec<_> = strikes.last.iter().map(|strike| strike.note.key).collect();
        assert_eq!(struck, [60, 62, 64, 60, 62, 64]);
    }

    #[test]
    fn clear_takes_all_notes_away() {
        let mut stand = Stand::new(&[(0, 4 * Q, 60)]);
        let mut strikes = open(&stand);
        stand.play(Q);
        stand.picture(&mut strikes, Some(Q));
        assert_eq!(strikes.state(), State::Playing);
        // A jump to where nothing is.
        stand.player.seek(&stand.score, 5 * Q);
        stand.play(6 * Q);
        assert!(stand.picture(&mut strikes, Some(5 * Q)));
        assert!(strikes.held.is_empty() && strikes.sounds.is_empty());
        assert_eq!(strikes.state(), State::LastPlayed);
    }

    #[test]
    fn only_the_loop_strikes_a_held_note_again() {
        let start = Q / 2;
        let mut stand = Stand::new(&[(start, 3 * Q, 60)]);
        let mut strikes = open(&stand);
        stand.player.seek(&stand.score, Q);
        stand.play(Q + 1);
        stand.picture(&mut strikes, Some(Q));
        assert_eq!(strikes.last.len(), 1);
        assert_eq!(strikes.last[0].note.tick, start);

        // A jump within the note restores it without striking it again.
        stand.player.seek(&stand.score, 2 * Q);
        stand.play(2 * Q + 1);
        stand.picture(&mut strikes, Some(2 * Q));
        assert_eq!(strikes.last.len(), 1);
        assert_eq!(strikes.held, [strikes.last[0].note]);

        // The loop goes back to before the start, so the next attack counts.
        stand.player.seek(&stand.score, 0);
        stand.play(start + 1);
        stand.picture(&mut strikes, Some(start));
        assert_eq!(strikes.last.len(), 2);
        assert_eq!(strikes.last[1].note, strikes.last[0].note);
    }

    #[test]
    fn a_turned_knob_changes_what_comes_of_a_note_that_sounds() {
        let notes = [(0, 4 * Q, 60)];
        let mut stand = Stand::new(&notes);
        let mut strikes = open(&stand);
        stand.play(Q);
        stand.picture(&mut strikes, Some(Q));
        assert_eq!(strikes.last[0].out[0].key, 72);

        let chain = MidiChain::alone(MidiEffect::Transposer, &BTreeMap::from([(3020, 7.)]));
        let Stand { score, .. } = Stand::with(chain.clone(), &notes);
        (stand.chain, stand.score) = (chain, score);
        let sounding = stand.player.live_output(&stand.score);
        (stand.player).position(&stand.score, Q, true, None, sounding);
        stand.play(Q + 1);
        let mut all = Vec::new();
        let heard = BTreeMap::new();
        let song = Song {
            beat: 1.,
            is_playing: true,
            ..Song::default()
        };
        let news = News {
            song,
            ask: &stand,
            ..News::quiet(&heard)
        };
        strikes.hear_each_again(&news, |strike, _| all.push(strike.clone()));
        assert_eq!(keys(&strikes.sounds), [67]);
        assert_eq!(strikes.last.len(), 1, "it is no new strike");
        assert_eq!(
            (strikes.last[0].note.tick, strikes.last[0].out[0].key),
            (0, 67)
        );
        assert_eq!(all, strikes.last);
    }

    #[test]
    fn a_turned_knob_changes_the_newest_strike_of_a_cycle() {
        let notes = [(0, 4 * Q, 60)];
        let mut stand = Stand::new(&notes);
        let mut strikes = open(&stand);
        for _ in 0..2 {
            stand.player.seek(&stand.score, 0);
            stand.play(Q);
            stand.picture(&mut strikes, Some(Q));
            stand.play(4 * Q + 1);
            stand.picture(&mut strikes, Some(4 * Q));
            stand.player.seek(&stand.score, 0);
            stand.play(1);
            stand.picture(&mut strikes, Some(0));
        }
        let count = strikes.last.len();
        assert!(count > 1);
        let chain = MidiChain::alone(MidiEffect::Transposer, &BTreeMap::from([(3020, 7.)]));
        let Stand { score, .. } = Stand::with(chain.clone(), &notes);
        (stand.chain, stand.score) = (chain, score);
        let sounding = stand.player.live_output(&stand.score);
        (stand.player).position(&stand.score, Q, true, None, sounding);
        stand.play(Q + 1);
        stand.picture(&mut strikes, Some(Q));
        assert_eq!(strikes.last.len(), count);
        let out: Vec<_> = strikes.last.iter().map(|s| s.out[0].key).collect();
        assert_eq!(out.last(), Some(&67), "{out:?}");
    }

    #[test]
    fn a_jump_onto_the_next_note_of_a_held_key_strikes_it() {
        let mut stand = Stand::new(&[(0, 2 * Q, 60), (3 * Q, 4 * Q, 60)]);
        let mut strikes = open(&stand);
        stand.play(Q);
        stand.picture(&mut strikes, Some(Q));
        stand.player.seek(&stand.score, 3 * Q);
        stand.play(3 * Q + 1);
        stand.picture(&mut strikes, Some(3 * Q));
        let ticks: Vec<_> = strikes.last.iter().map(|strike| strike.note.tick).collect();
        assert_eq!(ticks, [0, 3 * Q]);
        assert_eq!(strikes.held, [strikes.last[1].note]);
    }

    #[test]
    fn a_loop_strikes_a_note_of_its_length_each_time_and_a_held_key_once() {
        let mut stand = Stand::new(&[(Q, 3 * Q, 60)]);
        let mut strikes = open(&stand);
        stand.play(2 * Q);
        stand.press(2 * Q, 67, 90, true);
        stand.picture(&mut strikes, Some(2 * Q));
        for _ in 0..2 {
            stand.play(3 * Q);
            let down = stand.player.live_output(&stand.score);
            (stand.player).position(&stand.score, Q, true, Some(3 * Q), down);
            stand.play(Q + 1);
            stand.picture(&mut strikes, Some(Q));
        }
        let struck: Vec<_> = strikes.last.iter().map(|strike| strike.note.key).collect();
        assert_eq!(struck, [60, 67, 60, 60]);
    }

    #[test]
    fn a_key_that_is_held_over_the_end_of_a_region_is_struck_once() {
        let mut stand = Stand::new(&[(0, 4 * Q, 60)]);
        let mut strikes = open(&stand);
        stand.play(Q);
        stand.press(Q, 67, 90, true);
        stand.picture(&mut strikes, Some(Q));
        stand.play(5 * Q);
        assert!(stand.picture(&mut strikes, Some(4 * Q)));
        assert_eq!(keys(&strikes.held), [67]);
        assert_eq!(strikes.held[0].tick, Q);
        assert_eq!(strikes.last.len(), 2);
    }

    #[test]
    fn nine_strikes_in_a_frame_ask_for_eight() {
        let notes: Vec<_> = (60..69).map(|key| (0, Q, key)).collect();
        let mut stand = Stand::new(&notes);
        let mut strikes = open(&stand);
        stand.play(Q / 2);
        stand.picture(&mut strikes, Some(Q / 2));
        assert_eq!(strikes.held.len(), 9);
        let struck: Vec<_> = strikes.last.iter().map(|strike| strike.note.key).collect();
        assert_eq!(struck, (61..69).collect::<Vec<_>>());
        assert_eq!(stand.asked.get(), 1, "one chain for all of them");
    }

    #[test]
    fn an_idle_frame_asks_nothing() {
        let mut stand = Stand::new(&[(0, Q, 60)]);
        let mut strikes = open(&stand);
        stand.play(Q / 2);
        stand.picture(&mut strikes, Some(0));
        let asked = stand.asked.get();
        for n in 1..=100 {
            assert!(!stand.picture(&mut strikes, Some(n)));
        }
        assert_eq!(stand.asked.get(), asked);
        // Also not when a key comes up, and never for an arpeggiator.
        stand.play(2 * Q);
        assert!(stand.picture(&mut strikes, Some(Q)));
        assert_eq!(stand.asked.get(), asked);
        let mut strikes = Strikes::new(0);
        stand.picture(&mut strikes, None);
        stand.press(3 * Q, 60, 100, false);
        assert!(stand.picture(&mut strikes, None));
        assert_eq!(keys(&strikes.held), [60]);
        assert_eq!(stand.asked.get(), asked);
    }

    /// The player is over the end of the region and in the next one, and nobody will hear that.
    #[test]
    fn the_end_of_a_region_is_not_taken_for_the_stop() {
        let mut stand = Stand::new(&[(0, Q, 60), (4 * Q, 5 * Q, 64)]);
        let mut strikes = open(&stand);
        stand.play(4 * Q + 1);
        stand.picture(&mut strikes, Some(4 * Q - 1));
        for _ in 0..2 {
            stand.picture(&mut strikes, None);
            assert_eq!(strikes.last.len(), 1);
            assert!(strikes.held.is_empty());
        }
        stand.stop(4 * Q);
        stand.picture(&mut strikes, None);
        assert_eq!(strikes.last.len(), 1);
        // Then a key of the keyboard counts again.
        stand.press(8 * Q, 67, 100, false);
        stand.picture(&mut strikes, None);
        assert_eq!(strikes.last.len(), 2);
    }

    /// Behind the end of a region, the player says once more what is down.
    #[test]
    fn a_note_behind_the_stop_changes_nothing_of_the_cycle_before() {
        let notes = [(0, Q, 60), (4 * Q, 6 * Q, 64)];
        let mut stand = Stand::new(&notes);
        let mut strikes = open(&stand);
        stand.play(4 * Q + 1);
        stand.picture(&mut strikes, Some(4 * Q));
        let out = |strikes: &Strikes| strikes.last.last().map(|strike| strike.out[0].key);
        assert_eq!(out(&strikes), Some(76));

        // The song begins anew, and somebody turns the knob where nothing sounds.
        stand.player.seek(&stand.score, 2 * Q);
        stand.play(2 * Q + 1);
        stand.picture(&mut strikes, Some(2 * Q));
        let chain = MidiChain::alone(MidiEffect::Transposer, &BTreeMap::from([(3020, 7.)]));
        let Stand { score, .. } = Stand::with(chain.clone(), &notes);
        (stand.chain, stand.score) = (chain, score);
        stand.play(4 * Q + 1);
        stand.picture(&mut strikes, Some(4 * Q - 1));
        stand.stop(4 * Q - 1);
        stand.picture(&mut strikes, None);
        assert_eq!(strikes.last.len(), 2);
        assert_eq!(out(&strikes), Some(76));
    }

    /// The song stands at once, and the player hears of it a little later.
    #[test]
    fn what_the_player_was_ahead_with_waits_for_its_clear() {
        let mut stand = Stand::new(&[(0, Q, 60), (Q, 2 * Q, 64)]);
        let mut strikes = open(&stand);
        stand.play(Q + 1);
        assert!(stand.picture(&mut strikes, Some(Q - 1)));
        for _ in 0..2 {
            stand.picture(&mut strikes, None);
            assert_eq!(strikes.last.len(), 1);
            assert_eq!(keys(&strikes.held), [60]);
        }
        stand.stop(Q);
        stand.picture(&mut strikes, None);
        assert!(strikes.held.is_empty());
        assert_eq!(strikes.last.len(), 1);
        // Then a key of the keyboard is a strike again, wherever its clock is.
        stand.press(8 * Q, 67, 100, false);
        stand.picture(&mut strikes, None);
        assert_eq!(keys(&strikes.held), [67]);
        assert_eq!(strikes.last.len(), 2);
    }

    #[test]
    fn a_strike_while_the_song_stands_meets_the_key_of_that_place() {
        let in_song_key = BTreeMap::from([(4289, 1.)]);
        let chain = MidiChain::alone(MidiEffect::Transposer, &in_song_key)
            .with_key_at(Q, KeySignature::parse("F# major").unwrap());
        let mut stand = Stand::with(chain, &[]);
        let mut strikes = open(&stand);
        stand.player.stand(Some(0));
        // The clock of the keyboard has long gone past the next key.
        stand.press(8 * Q, 66, 100, false);
        stand.picture(&mut strikes, None);
        assert_eq!(keys(&strikes.sounds), [65]);
        assert_eq!(strikes.last[0].out[0].key, 65);
    }

    #[test]
    fn a_track_that_was_made_anew_is_heard_from_its_beginning() {
        let mut stand = Stand::new(&[]);
        let mut strikes = open(&stand);
        for key in 60..64 {
            stand.press(Q, key, 100, false);
        }
        stand.picture(&mut strikes, None);
        let mut stand = Stand::new(&[]);
        stand.press(Q, 72, 100, false);
        assert!(stand.picture(&mut strikes, None));
        assert!(keys(&strikes.held).contains(&72));
    }

    #[test]
    fn a_track_that_was_made_anew_during_the_song_leaves_nothing_of_the_old_one() {
        let mut stand = Stand::new(&[(0, 4 * Q, 60)]);
        let mut strikes = open(&stand);
        stand.play(3 * Q);
        stand.press(3 * Q, 72, 100, true);
        stand.picture(&mut strikes, Some(Q));
        assert_eq!(keys(&strikes.held), [60]);
        assert!(!strikes.waiting.is_empty(), "the player is ahead");

        // Its player has already shown as much as the one before.
        let mut stand = Stand::new(&[(0, 4 * Q, 64)]);
        stand.player.seek(&stand.score, Q);
        stand.play(Q + 1);
        for key in [67, 71] {
            stand.press(Q + 1, key, 100, true);
        }
        stand.picture(&mut strikes, Some(Q + 2));
        assert_eq!(keys(&strikes.held), [64, 67, 71]);
        stand.picture(&mut strikes, Some(3 * Q + 2));
        assert_eq!(keys(&strikes.held), [64, 67, 71]);
    }

    #[test]
    fn an_effect_that_is_off_lets_all_notes_go() {
        let mut stand = Stand::new(&[]);
        let mut strikes = open(&stand);
        stand.press(Q, 60, 100, false);
        stand.picture(&mut strikes, None);
        stand.is_on = false;
        assert!(stand.picture(&mut strikes, None));
        assert_eq!(strikes.state(), State::LastPlayed);
        stand.press(2 * Q, 64, 100, false);
        assert!(!stand.picture(&mut strikes, None));
        stand.is_on = true;
        assert!(!stand.picture(&mut strikes, None));
        stand.press(3 * Q, 67, 100, false);
        assert!(stand.picture(&mut strikes, None));
        assert_eq!(keys(&strikes.held), [67]);
    }
}
