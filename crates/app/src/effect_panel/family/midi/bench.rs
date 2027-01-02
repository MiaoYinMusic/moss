//! A MIDI effect with a player that nobody hears, for the tests and the pictures of its window.

use super::*;
use live::{Ask, News, Song};
use moss_effects::Meters;
use moss_project_model::{
    KeySignature, MidiChain, MidiEffect, MidiInput, MidiLights, MidiPlayer, Performance, PlayNote,
    TICKS_PER_QUARTER, TICKS_PER_WHOLE, Ticks,
};
use std::cell::Cell;
use std::time::Instant;

/// The song ends here.
const END: Ticks = 64 * TICKS_PER_WHOLE;

/// The song of a track on which these keys are held.
pub(in crate::effect_panel::family) struct Bench {
    effect: MidiEffect,
    pub values: BTreeMap<u16, f64>,
    pub beat: f64,
    pub bpm: f64,
    pub is_playing: bool,
    /// What the song plays into it.
    pub notes: Vec<PlayNote>,
    /// The key changes of this song, for the picture and the score.
    pub keys: Vec<(Ticks, KeySignature)>,
    /// The chain of a song with curves. It is asked in place of `values`, which are then what the
    /// curves have now.
    pub song: Option<MidiChain>,
    /// How often the window has asked for the chain.
    pub asked: Cell<usize>,
    lights: MidiLights,
    player: MidiPlayer,
}

/// A key that is held from one beat to another.
pub(in crate::effect_panel::family) fn held(key: u8, from: f64, to: f64) -> PlayNote {
    let [start, end] = [from, to].map(|beat| (beat * TICKS_PER_QUARTER as f64) as Ticks);
    PlayNote {
        start,
        end,
        key,
        velocity: 100,
        hold: Default::default(),
    }
}

/// The chain of a song with these numbers in which a curve takes one of them from one place on
/// its knob to another at the first beat.
#[cfg(test)]
pub(in crate::effect_panel::family) fn jumping(
    effect: MidiEffect,
    own: &[(u16, f64)],
    knob: u16,
    [from, to]: [f64; 2],
) -> MidiChain {
    use moss_project_model::{Automated, Editor, Person, PersonId, TrackKind};
    let mut editor = Editor::in_memory(Person {
        id: PersonId::from_raw(1),
        name: String::new(),
        colour: None,
    });
    let track = editor.add_track(TrackKind::Instrument, "Keys", None);
    let slot = editor.insert_midi_effect(track.unwrap(), effect, None);
    let slot = slot.unwrap();
    let own: Vec<_> = own.iter().map(|(id, value)| (*id, Some(*value))).collect();
    editor.turn_knobs(slot, &own).unwrap();
    let beat = TICKS_PER_QUARTER;
    let points = [(0, from), (beat - 1, from), (beat, to)];
    editor
        .add_points(Automated::Knob(slot, knob), &points)
        .unwrap();
    let project = editor.project();
    let chain = project.midi_chain_of(project.slot(slot).unwrap(), |_| None, None);
    chain.unwrap()
}

/// A chord played by hand, with small gaps between its strikes.
#[cfg(test)]
pub(in crate::effect_panel::family) fn staggered_chord() -> [(Ticks, MidiInput); 6] {
    let beat = TICKS_PER_QUARTER;
    [
        (0, 60, 84),
        (beat / 100, 64, 84),
        (beat / 50, 67, 84),
        (beat, 60, 0),
        (beat, 64, 0),
        (beat, 67, 0),
    ]
    .map(|(tick, key, velocity)| (tick, MidiInput::Key { key, velocity }))
}

#[cfg(feature = "capture")]
impl Bench {
    /// The window on a preset of ours with these numbers over it, before anybody plays.
    pub fn show(
        effect: MidiEffect,
        panels: &mut Panels,
        mut data: PanelData,
        (name, own): (&str, &[(u16, f64)]),
        cx: &mut Context<Panels>,
    ) -> Self {
        let mut presets = Face::Midi(effect).presets().iter();
        if let Some(preset) = presets.find(|preset| preset.name == name) {
            data.sound = preset.to_sound().expect("one of ours");
            data.values = data.sound.knobs.clone();
        }
        data.track = t!("Lead").into();
        data.values.extend(own.iter().copied());
        let all: Vec<_> = (data.values.iter())
            .map(|(id, value)| (*id, *value))
            .collect();
        let bench = Self::new(effect, &all);
        data.values.clone_from(&bench.values);
        let slot = data.slot;
        panels.set_data(vec![data], cx);
        panels.hear(slot, &bench.news(), cx);
        bench
    }
}

/// Takes hold at the first of these places of the layout and goes on to the last one.
#[cfg(feature = "capture")]
pub(in crate::effect_panel::family) fn drag(
    panels: &Entity<Panels>,
    places: &[(f32, f32)],
    w: &mut Window,
    cx: &mut App,
) {
    use gpui::{MouseButton, MouseDownEvent, MouseMoveEvent, PlatformInput};
    w.draw(cx).clear(cx);
    let origin = panels.read(cx).get(1).expect("the window").origin;
    let origin = origin.expect("it has been placed");
    for (n, (x, y)) in places.iter().enumerate() {
        let position = origin + point(px(*x), px(*y));
        let event = if n == 0 {
            PlatformInput::MouseDown(MouseDownEvent {
                position,
                button: MouseButton::Left,
                click_count: 1,
                ..MouseDownEvent::default()
            })
        } else {
            PlatformInput::MouseMove(MouseMoveEvent {
                position,
                pressed_button: Some(MouseButton::Left),
                ..MouseMoveEvent::default()
            })
        };
        w.dispatch_event(event, cx);
        w.refresh();
        w.draw(cx).clear(cx);
    }
}

/// Goes on with the Tab key to one of the stops in the picture.
#[cfg(feature = "capture")]
pub(in crate::effect_panel::family) fn tab(w: &mut Window, cx: &mut App) {
    w.draw(cx).clear(cx);
    for _ in 0..6 {
        w.dispatch_keystroke(gpui::Keystroke::parse("tab").expect("the Tab key"), cx);
        w.focus_next(cx);
        w.refresh();
        w.draw(cx).clear(cx);
    }
}

#[cfg(feature = "capture")]
/// Lets go of what [`drag`] holds, at the place where its way ended.
pub(in crate::effect_panel::family) fn let_go(
    panels: &Entity<Panels>,
    (x, y): (f32, f32),
    w: &mut Window,
    cx: &mut App,
) {
    use gpui::{MouseButton, MouseUpEvent, PlatformInput};
    let window = panels.read(cx).get(1).expect("the window");
    let origin = window.origin.expect("the window has a place");
    let event = MouseUpEvent {
        position: origin + point(px(x), px(y)),
        button: MouseButton::Left,
        click_count: 1,
        ..MouseUpEvent::default()
    };
    w.dispatch_event(PlatformInput::MouseUp(event), cx);
    w.refresh();
    w.draw(cx).clear(cx);
}

impl Ask for Bench {
    fn song_key(&self, at: Ticks) -> KeySignature {
        self.chain_of_song().song_key(at)
    }

    fn chain(&self) -> Option<MidiChain> {
        self.asked.set(self.asked.get() + 1);
        Some(self.chain_of_song())
    }

    fn lights(&self) -> Option<&MidiLights> {
        Some(&self.lights)
    }

    fn place(&self) -> Option<usize> {
        Some(0)
    }
}

impl Bench {
    /// These numbers, and else those of a new one.
    pub fn new(effect: MidiEffect, own: &[(u16, f64)]) -> Self {
        let all = Face::Midi(effect).parameters().iter();
        let mut values: BTreeMap<_, _> = all.map(|p| (p.id, p.default)).collect();
        values.extend(own.iter().copied());
        Self {
            effect,
            values,
            beat: 0.,
            bpm: 120.,
            is_playing: false,
            notes: Vec::new(),
            keys: Vec::new(),
            song: None,
            asked: Cell::new(0),
            lights: MidiLights::default(),
            player: MidiPlayer::default(),
        }
    }

    /// Plays until this beat.
    pub fn play_to(&mut self, beat: f64) {
        self.play_with_keys(beat, &[]);
    }

    pub fn play_with_keys(&mut self, beat: f64, keys: &[(Ticks, MidiInput)]) {
        let score = self.score();
        let (until, lights) = (self.player_at(beat), Some(&self.lights));
        (self.player).run_lit(&score, until, true, keys, lights, |_, _, _| {});
        (self.beat, self.is_playing) = (beat, true);
    }

    #[cfg(test)]
    pub(in crate::effect_panel::family) fn play_from(&mut self, beat: f64) {
        let tick = (beat * TICKS_PER_QUARTER as f64).round() as Ticks;
        let score = self.score();
        self.player.seek(&score, tick);
        self.play_to(beat);
    }

    /// The song stands at once where it is.
    #[cfg(test)]
    pub fn stop(&mut self) {
        let score = self.score();
        self.player.reset();
        let (until, lights) = (self.player_at(self.beat), Some(&self.lights));
        (self.player).run_lit(&score, until, false, &[], lights, |_, _, _| {});
        self.is_playing = false;
    }

    fn chain_of_song(&self) -> MidiChain {
        let alone = || MidiChain::alone(self.effect, &self.values);
        let chain = self.song.clone().unwrap_or_else(alone);
        self.keys
            .iter()
            .fold(chain, |chain, &(at, key)| chain.with_key_at(at, key))
    }

    fn score(&self) -> moss_project_model::MidiScore {
        let music = Performance {
            notes: self.notes.clone(),
            ..Performance::default()
        };
        self.chain_of_song().score(&music, [END])
    }

    /// All that comes out of these notes.
    #[cfg(test)]
    pub fn sounds(&self) -> Vec<PlayNote> {
        self.score().notes()
    }

    /// It is a little ahead of what is heard.
    fn player_at(&self, beat: f64) -> Ticks {
        ((beat + 0.05) * TICKS_PER_QUARTER as f64) as Ticks
    }

    pub fn news(&self) -> News<'_> {
        News {
            heard: &self.values,
            meters: Meters::default(),
            song: Song {
                beat: self.beat,
                bpm: self.bpm,
                rate: 48_000.,
                is_playing: self.is_playing,
            },
            now: Instant::now(),
            ask: self,
        }
    }
}
