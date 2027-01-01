//! Windows of MIDI effects for tests: one that hears a player without a song, and one in a song
//! that answers what a hand does.

use super::bench::Bench;
use super::*;
use crate::presenters::effects::Effects;
use ask_tests::Desk as Song;
use example::tests::open_example;
use family::tests::key;
use gpui::{KeyDownEvent, Modifiers, MouseButton, TestAppContext, VisualTestContext};
use moss_project_model::{MidiEffect, SlotId, UndoScope};
use std::marker::PhantomData;

/// The window of an effect, whose `Alive` is an `A`.
pub(in crate::effect_panel::family) struct Desk<'a, A> {
    pub panels: Entity<Panels>,
    pub panel: Entity<Panel>,
    pub bench: Bench,
    pub cx: &'a mut VisualTestContext,
    own: PhantomData<A>,
}

impl<'a, A: Alive> Desk<'a, A> {
    /// With these numbers, and else those of a new one.
    pub fn open(
        cx: &'a mut TestAppContext,
        (effect, family): (MidiEffect, &'static Family),
        own: &[(u16, f64)],
    ) -> Self {
        let (panels, cx) = open_example(cx, Face::Midi(effect), family);
        let panel = cx.read(|cx| panels.read(cx).get(7).unwrap().panel.clone());
        let mut desk = Self {
            panels,
            panel,
            bench: Bench::new(effect, own),
            cx,
            own: PhantomData,
        };
        desk.hear();
        desk
    }

    /// One tick of the project window.
    pub fn hear(&mut self) {
        let Self {
            panels, bench, cx, ..
        } = self;
        panels.update(*cx, |panels, cx| {
            panels.set_values(7, &bench.values, cx);
            panels.hear(7, &bench.news(), cx);
        });
        self.paint();
    }

    pub fn paint(&mut self) {
        self.cx.run_until_parked();
        self.cx.update(|w, cx| {
            w.refresh();
            w.draw(cx).clear(cx);
        });
    }

    /// A second later, when all that glides has arrived.
    pub fn rest(&mut self) {
        for _ in 0..3 {
            let clock = self.cx.executor();
            clock.advance_clock(std::time::Duration::from_secs(1));
            self.cx.update(|w, cx| w.simulate_next_frame(cx));
            self.paint();
        }
    }

    pub fn set(&mut self, own: &[(u16, f64)]) {
        self.bench.values.extend(own.iter().copied());
        self.hear();
    }

    pub fn play_to(&mut self, beat: f64) {
        self.bench.play_to(beat);
        self.hear();
    }

    pub fn own<T>(&self, read: impl Fn(&A) -> T) -> T {
        self.cx.read(|cx| read(self.panel.read(cx).own(cx)))
    }

    pub fn with_shown<T>(&self, read: impl Fn(&A, &Shown) -> T) -> T {
        self.cx.read(|cx| {
            let panel = self.panel.read(cx);
            let (_, live) = panel.family.as_ref().unwrap();
            read(panel.own(cx), &live.read(cx).shown())
        })
    }

    /// How often each picture was made.
    pub fn made(&self) -> Vec<usize> {
        self.cx.read(|cx| {
            let (_, live) = self.panel.read(cx).family.as_ref().unwrap();
            let live = live.read(cx);
            (0..8).map(|n| live.kept.times_made(n)).collect()
        })
    }
}

struct Root(Entity<Panels>);

impl Render for Root {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.0.clone()
    }
}

/// The same in a song, where the window has to wait for the answer.
pub(in crate::effect_panel::family) struct Hands<'a, A> {
    pub desk: Song,
    pub slot: SlotId,
    pub panel: Entity<Panel>,
    pub cx: &'a mut VisualTestContext,
    events: futures_channel::mpsc::UnboundedReceiver<PanelEvent>,
    own: PhantomData<A>,
}

impl<'a, A: Alive> Hands<'a, A> {
    /// `prepare` writes what is there before, such as the steps of a pattern.
    pub fn open(
        cx: &'a mut TestAppContext,
        (effect, family): (MidiEffect, &'static Family),
        prepare: impl FnOnce(&mut Song, SlotId),
    ) -> Self {
        let (mut desk, _) = Song::with(Instrument::Synth, cx);
        let slot = desk.rig.insert_midi_effect(desk.track, effect, None);
        let slot = slot.unwrap();
        prepare(&mut desk, slot);
        desk.open(slot, family, cx);
        // As in Moss, the first picture already shows what is heard.
        cx.update(|cx| desk.effects.frame(&desk.rig, cx));
        let panels = desk.effects.panels.clone();
        let (_, cx) = cx.add_window_view(|w, _| {
            w.activate_window();
            Root(panels.clone())
        });
        cx.simulate_resize(size(px(1000.), px(700.)));
        let panel = cx.read(|cx| panels.read(cx).get(slot.raw()).unwrap().panel.clone());
        let events = cx.events(&panels);
        let mut hands = Self {
            desk,
            slot,
            panel,
            events,
            cx,
            own: PhantomData,
        };
        hands.settle();
        hands
    }

    /// What the window says reaches the song, and the window gets what the song has then.
    pub fn answer(&mut self) {
        self.cx.run_until_parked();
        while let Ok(event) = self.events.try_recv() {
            Effects::event(&mut self.desk.rig, &event).unwrap();
        }
        let data = crate::presenters::effects::panel(&self.desk.rig, self.slot);
        (self.cx).update(|_, cx| self.desk.effects.answered(data, cx));
    }

    /// The same, and the window hears what the engine does with it.
    pub fn settle(&mut self) {
        self.answer();
        self.desk.frame(20, self.cx);
        self.cx.run_until_parked();
        self.cx.update(|w, cx| {
            w.refresh();
            w.draw(cx).clear(cx);
        });
    }

    /// This place of the frames of the layout, in the window.
    pub fn at(&self, x: f32, y: f32) -> Pos {
        let panels = self.desk.effects.panels.clone();
        let origin = (self.cx).read(|cx| panels.read(cx).get(self.slot.raw()).unwrap().origin);
        origin.unwrap() + point(px(x), px(y))
    }

    pub fn down(&mut self, at: Pos, keys: Modifiers) {
        self.cx.simulate_mouse_down(at, MouseButton::Left, keys);
        self.settle();
    }

    pub fn move_to(&mut self, at: Pos) {
        (self.cx).simulate_mouse_move(at, MouseButton::Left, Modifiers::none());
        self.settle();
    }

    pub fn up(&mut self, at: Pos) {
        (self.cx).simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
        self.settle();
    }

    pub fn press(&mut self, name: &'static str) {
        // An open menu has the keys first, as in the window of the project.
        let (panels, event) = (self.desk.effects.panels.clone(), key(name));
        let is_taken = (self.cx)
            .update(|w, cx| panels.update(cx, |panels, cx| panels.menu_key(&event, w, cx)));
        if !is_taken {
            self.cx.simulate_event::<KeyDownEvent>(event);
        }
        self.settle();
    }

    pub fn history(&self) -> usize {
        self.desk.rig.editor().history_len()
    }

    /// What Cmd-Z does, or what the History window does: that one takes single knobs back, too.
    pub fn undo(&mut self, scope: UndoScope) {
        self.desk.rig.undo(scope).unwrap();
        self.settle();
    }

    pub fn own<T>(&self, read: impl Fn(&A) -> T) -> T {
        self.cx.read(|cx| read(self.panel.read(cx).own(cx)))
    }

    pub fn with_shown<T>(&self, read: impl Fn(&A, &Shown) -> T) -> T {
        self.cx.read(|cx| {
            let panel = self.panel.read(cx);
            let (_, live) = panel.family.as_ref().unwrap();
            read(panel.own(cx), &live.read(cx).shown())
        })
    }
}
