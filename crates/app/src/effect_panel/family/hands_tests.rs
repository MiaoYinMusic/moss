//! Two people on one server have the window of the same device open, and one of them has a hand on
//! it. Nobody says that the hand is gone, so each test takes it away in another way.
//!
//! A hand is told for half a second after its last news. This time goes on only when a test says
//! so: on a busy computer a single look at both windows can take longer.

use super::*;
use crate::presenters::effects::Effects;
use crate::presenters::support::{LIMIT, Rig};
use crate::ui_tests::automation::in_each_language;
use gpui::{
    AnyWindowHandle, Modifiers, MouseUpEvent, ScrollDelta, ScrollEvent, TestAppContext,
    VisualTestContext,
};
use moss_project_model::{SlotId, TrackKind};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

const DECAY: u16 = 2;
/// How long a hand is told after its last news.
const TOLD: Duration = Duration::from_millis(500);
/// Longer than what is new has to wait after what was told before.
const STEP: Duration = Duration::from_millis(100);
const NONE: Modifiers = Modifiers {
    control: false,
    alt: false,
    shift: false,
    platform: false,
    function: false,
};

struct Root(Entity<Panels>);

impl Render for Root {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.0.clone()
    }
}

struct Person {
    rig: Rig,
    effects: Effects,
    events: Rc<RefCell<Vec<PanelEvent>>>,
    cx: VisualTestContext,
}

impl Person {
    fn new(rig: Rig, cx: &mut TestAppContext) -> Self {
        let effects = cx.update(Effects::new);
        let events = Rc::<RefCell<Vec<PanelEvent>>>::default();
        let keep = events.clone();
        cx.update(|cx| {
            let keep = move |_, event: &PanelEvent, _: &mut App| {
                keep.borrow_mut().push(event.clone());
            };
            cx.subscribe(&effects.panels, keep).detach();
        });
        let panels = effects.panels.clone();
        let window = cx.add_window(|_, _| Root(panels));
        let window: AnyWindowHandle = window.into();
        let cx = VisualTestContext::from_window(window, cx);
        cx.simulate_resize(size(px(1120.), px(BELOW_TITLE_ROW + 480.)));
        Self {
            rig,
            effects,
            events,
            cx,
        }
    }

    fn open(&mut self, slot: SlotId, family: Option<&'static Family>) {
        let data = crate::presenters::effects::panel(&self.rig, slot).unwrap();
        let panels = self.effects.panels.clone();
        self.cx.update(|_, cx| {
            panels.update(cx, |panels, cx| panels.open_as(data, family, cx));
        });
    }

    /// What the project window does several times a second.
    fn beat(&mut self) {
        let changed = self.rig.tick();
        for event in self.events.take() {
            Effects::event(&mut self.rig, &event).unwrap();
        }
        let (rig, effects) = (&mut self.rig, &mut self.effects);
        self.cx.update(|_, cx| {
            effects.changed(rig, &changed, cx);
            effects.hands(rig, cx);
            effects.frame(rig, cx);
        });
        self.cx.run_until_parked();
    }

    fn sees(&mut self, what: &str) -> bool {
        self.cx.debug_bounds(what.to_owned().leak()).is_some()
    }

    fn at(&mut self, id: &'static str) -> Pos {
        let bounds = self.cx.debug_bounds(id);
        bounds.unwrap_or_else(|| panic!("missing {id}")).center()
    }

    fn press(&mut self, id: &'static str) -> Pos {
        let at = self.at(id);
        self.cx.simulate_mouse_down(at, MouseButton::Left, NONE);
        at
    }

    fn release(&mut self, at: Pos) {
        self.cx.simulate_mouse_up(at, MouseButton::Left, NONE);
    }

    fn panel(&self, slot: SlotId) -> Entity<Panel> {
        let panels = self.effects.panels.clone();
        (self.cx).read(|cx| panels.read(cx).get(slot.raw()).unwrap().panel.clone())
    }
}

struct Both {
    anna: Person,
    ben: Person,
    slot: SlotId,
    /// What time it is for the hands.
    time: Instant,
}

impl Both {
    /// Ben's window is the one in front of this computer, or his pulls would end.
    fn with(effect: Effect, family: &'static Family, cx: &mut TestAppContext) -> Self {
        let mut a = Rig::new("Anna");
        let track = a.edit(|e| e.add_track(TrackKind::Audio, "Voice", None));
        let slot = a.insert_effect(track.unwrap(), effect, None).unwrap();
        Self::at(a, slot, Some(family), cx)
    }

    /// Both have this device of Anna's song open.
    fn at(
        mut a: Rig,
        slot: SlotId,
        family: Option<&'static Family>,
        cx: &mut TestAppContext,
    ) -> Self {
        a.share().unwrap();
        let mut b = Rig::without_project("Ben");
        b.join(a.sharing().invite.as_ref().unwrap());
        crate::presenters::support::until([&mut a, &mut b], "both have it all", |[a, b]| {
            // Ben introduces himself, which is a step in the history of both.
            let is_known = a.project().person(b.editor().me()).is_some();
            is_known && b.project().slot(slot).is_some() && a.people().len() == 2
        });
        let [mut anna, mut ben] = [a, b].map(|rig| Person::new(rig, cx));
        anna.open(slot, family);
        ben.open(slot, family);
        ben.cx.update(|w, _| w.activate_window());
        let time = Instant::now();
        let mut both = Self {
            anna,
            ben,
            slot,
            time,
        };
        both.pass(Duration::ZERO);
        both.beats(3);
        both
    }

    fn beats(&mut self, count: usize) {
        for _ in 0..count {
            self.anna.beat();
            self.ben.beat();
        }
    }

    fn pass(&mut self, time: Duration) {
        self.time += time;
        for person in [&mut self.anna, &mut self.ben] {
            person.rig.set_time_of_hands(self.time);
        }
    }

    /// `pace` is how far the time of the hands goes on between two looks.
    fn wait(&mut self, what: &str, pace: Duration, mut done: impl FnMut(&mut Self) -> bool) {
        let start = Instant::now();
        while !done(self) {
            assert!(start.elapsed() < LIMIT, "{what}");
            self.pass(pace);
            self.beats(1);
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// For something that stays when it has come about.
    fn until(&mut self, what: &str, done: impl FnMut(&mut Self) -> bool) {
        self.wait(what, STEP, done);
    }

    /// For something that can be over again. No time goes by until Anna knows of it.
    fn hears(&mut self, what: &str, done: impl FnMut(&mut Self) -> bool) {
        self.pass(STEP);
        self.wait(what, Duration::ZERO, done);
    }

    /// Looks again and again while a second goes by.
    fn a_second(&mut self, mut look: impl FnMut(&mut Self)) {
        for _ in 0..10 {
            self.pass(STEP);
            self.beats(3);
            look(self);
        }
    }

    fn anna_sees(&mut self, what: &str) {
        self.hears(&format!("Anna sees {what}"), |both| both.anna.sees(what));
        assert!(!self.ben.sees(what), "nobody sees one's own");
    }

    fn anna_sees_nothing_any_more(&mut self, of: &str, after: &str) {
        // With this beat Ben tells what is left.
        self.beats(1);
        self.pass(TOLD);
        self.wait(
            &format!("{of} is free after {after}"),
            Duration::ZERO,
            |both| !both.anna.sees(of),
        );
    }
}

/// From the press, before anything turns, for as long as it is held, and whatever ends it.
#[gpui::test]
fn a_name_stands_at_a_knob_until_the_hand_is_gone(cx: &mut TestAppContext) {
    type End = fn(&mut Both, Pos);
    let ends: [(&str, End); 5] = [
        ("he lets go", |both, at| both.ben.release(at)),
        ("Escape", |both, _| {
            let panels = both.ben.effects.panels.clone();
            let went = |cx: &mut App| panels.update(cx, |panels, cx| panels.escape(cx));
            assert!(both.ben.cx.update(|_, cx| went(cx)));
        }),
        ("his window closes", |both, _| {
            let effects = &both.ben.effects;
            both.ben.cx.update(|_, cx| effects.close(both.slot, cx));
        }),
        ("he goes to another app", |both, _| {
            both.ben.cx.deactivate_window();
        }),
        ("Ben removes the device", |both, _| {
            both.ben.rig.edit(|e| e.remove_slot(both.slot)).unwrap();
        }),
    ];
    for (name, end) in ends {
        let mut both = Both::with(Effect::Reverb, &example::REVERB, cx);
        let steps = both.anna.rig.history().len();
        let at = both.ben.press("knob-2");
        both.anna_sees("hand-2");
        // A pause is no end.
        both.a_second(|both| assert!(both.anna.sees("hand-2"), "it does not go and come"));
        assert_eq!(both.anna.rig.history().len(), steps);
        end(&mut both, at);
        both.anna_sees_nothing_any_more("hand-2", name);
        both.a_second(|both| assert!(!both.anna.sees("hand-2"), "{name}"));
    }
}

/// She opens hers while he holds something in his.
#[gpui::test]
fn a_window_that_opens_later_has_the_name_too(cx: &mut TestAppContext) {
    let mut both = Both::with(Effect::Reverb, &example::REVERB, cx);
    let (slot, effects) = (both.slot, &both.anna.effects);
    both.anna.cx.update(|_, cx| effects.close(slot, cx));
    both.ben.press("knob-2");
    both.hears("she knows of it", |both| {
        both.anna.rig.hands().next().is_some()
    });
    both.beats(2);
    both.anna.open(slot, Some(&example::REVERB));
    both.anna.cx.run_until_parked();
    assert!(both.anna.sees("hand-2"));
}

/// Anna removes the device under his hand.
#[gpui::test]
fn a_device_that_somebody_else_removes_leaves_no_hand(cx: &mut TestAppContext) {
    let mut both = Both::with(Effect::Reverb, &example::REVERB, cx);
    both.ben.press("knob-2");
    both.anna_sees("hand-2");
    let slot = both.slot;
    both.anna.rig.edit(|e| e.remove_slot(slot)).unwrap();
    both.until("no hand is told", |both| {
        both.anna.rig.hands().next().is_none() && both.ben.rig.project().slot(slot).is_none()
    });
}

/// Each is over before the others hear of it the next time.
#[gpui::test]
fn no_quick_touch_gets_lost(cx: &mut TestAppContext) {
    type Touch = fn(&mut Both);
    let mut both = Both::with(Effect::Reverb, &example::REVERB, cx);
    let touches: [(&str, &str, Touch); 5] = [
        ("a click", "hand-2", |both| {
            let at = both.ben.press("knob-2");
            both.ben.release(at);
        }),
        ("the wheel", "hand-1", |both| {
            let position = both.ben.at("knob-1");
            both.ben.cx.simulate_event(ScrollEvent {
                position,
                delta: ScrollDelta::Pixels(point(px(0.), px(12.))),
                ..Default::default()
            });
        }),
        ("a key", "hand-2", |both| {
            let panel = both.ben.panel(both.slot);
            both.ben.cx.update(|_, cx| {
                let params = panel.read(cx).parameters.clone();
                params.update(cx, |params, cx| params.set(vec![(DECAY, 1.)], cx));
            });
        }),
        ("a click that sets it back", "hand-1", |both| {
            let at = both.ben.at("knob-1");
            let alt = Modifiers { alt: true, ..NONE };
            both.ben.cx.simulate_click(at, alt);
        }),
        ("a grip", "hand-on-reverb-tail", |both| {
            let at = both.ben.press("reverb-tail");
            both.ben.release(at);
        }),
    ];
    for (name, seen, touch) in touches {
        touch(&mut both);
        both.anna_sees(seen);
        // Long enough to read the name.
        both.pass(TOLD - STEP);
        both.beats(10);
        assert!(both.anna.sees(seen), "{name}");
        both.anna_sees_nothing_any_more(seen, name);
    }
}

/// A field in which he types, and a list from which he chooses, for as long as they are open.
#[gpui::test]
fn who_types_or_chooses_is_at_the_number_too(cx: &mut TestAppContext) {
    let mut both = Both::with(Effect::Reverb, &example::REVERB, cx);
    let panel = both.ben.panel(both.slot);
    let params = both.ben.cx.read(|cx| panel.read(cx).parameters.clone());
    let at = both.ben.at("knob-2");
    both.ben.cx.simulate_event(MouseDownEvent {
        position: at,
        click_count: 2,
        button: MouseButton::Left,
        ..Default::default()
    });
    both.ben.cx.simulate_event(MouseUpEvent {
        position: at,
        click_count: 2,
        button: MouseButton::Left,
        ..Default::default()
    });
    assert!(both.ben.sees("text-field"));
    both.anna_sees("hand-2");
    both.a_second(|both| assert!(both.anna.sees("hand-2")));
    params.update(&mut both.ben.cx, |params, cx| assert!(params.escape(cx)));
    both.anna_sees_nothing_any_more("hand-2", "Escape");

    let at = both.ben.press("knob-0");
    both.ben.release(at);
    both.anna_sees("hand-0");
    both.a_second(|both| assert!(both.anna.sees("hand-0")));
    params.update(&mut both.ben.cx, |params, cx| params.close_menu(cx));
    both.anna_sees_nothing_any_more("hand-0", "the list");
}

/// Both pull the same knob: each sees the own hand, and whoever stays sees no name of oneself.
#[gpui::test]
fn ones_own_hand_wins(cx: &mut TestAppContext) {
    let mut both = Both::with(Effect::Reverb, &example::REVERB, cx);
    both.ben.press("knob-2");
    both.anna_sees("hand-2");
    let at = both.anna.press("knob-2");
    both.anna.cx.run_until_parked();
    assert!(!both.anna.sees("hand-2"), "at once");
    both.a_second(|both| assert!(!both.anna.sees("hand-2") && !both.ben.sees("hand-2")));
    both.anna.release(at);
    both.anna_sees("hand-2");
}

thread_local! {
    static PICTURES: Cell<usize> = const { Cell::new(0) };
}

/// Two hands come and go in each window, and a picture is made only for that.
#[gpui::test]
fn nothing_is_drawn_for_a_hand_that_is_not_seen(cx: &mut TestAppContext) {
    const COUNTED: Family = Family {
        cards: |panel, layout, cx| {
            PICTURES.set(PICTURES.get() + 1);
            (example::REVERB.cards)(panel, layout, cx)
        },
        ..example::REVERB
    };
    let mut both = Both::with(Effect::Reverb, &COUNTED, cx);
    both.beats(20);
    let pictures = |both: &mut Both| {
        PICTURES.set(0);
        both.a_second(|_| ());
        PICTURES.get()
    };
    assert_eq!(pictures(&mut both), 0, "at rest");

    // His window closes, and he holds something of a device that no window shows here.
    let effects = &both.ben.effects;
    let slot = both.slot;
    both.ben.cx.update(|_, cx| effects.close(slot, cx));
    both.beats(5);
    let elsewhere = moss_project_session::Hand {
        device: SlotId::from_raw(12345),
        numbers: [Some(2), None],
    };
    PICTURES.set(0);
    both.hears("she knows of somewhere else", |both| {
        both.ben.rig.show_hand(elsewhere);
        both.anna.rig.hands().count() == 1
    });
    both.a_second(|both| both.ben.rig.show_hand(elsewhere));
    assert_eq!(both.anna.rig.hands().count(), 1);
    assert_eq!(PICTURES.get(), 0);

    // It is there, and stays, and goes: that is new twice.
    let here = moss_project_session::Hand {
        device: slot,
        ..elsewhere
    };
    both.hears("she sees it here", |both| {
        both.ben.rig.show_hand(here);
        both.anna.sees("hand-2")
    });
    both.a_second(|both| {
        both.ben.rig.show_hand(here);
        assert!(both.anna.sees("hand-2"));
    });
    both.anna_sees_nothing_any_more("hand-2", "it is over");
    // A window with hands also asks what is on its closed pages, which is no picture.
    let drawn = PICTURES.get();
    assert!((2..=4).contains(&drawn), "{drawn} pictures");
}

/// A menu that stands for two numbers of the device, and says the same to somebody else.
#[gpui::test]
fn a_number_of_the_window_itself_stands_for_the_knobs_that_it_turns(cx: &mut TestAppContext) {
    const PAIR: u16 = 900;
    static PAIRS: [Parameter; 1] = [Parameter::new(
        PAIR,
        "Pair",
        moss_effects::Kind::Choice(&["Narrow", "Wide"]),
        0.,
    )];
    fn field(params: &Parameters, id: u16, y: f32) -> Div {
        area(20., y, 180., 24.).child(look::datum(params, id))
    }
    const OWN: Family = Family {
        title: |_, _, _| Vec::new(),
        stage: |panel, _, cx| div().child(field(panel.numbers(cx), PAIR, 120.)),
        cards: |panel, _, cx| div().child(field(panel.parameters.read(cx), 0, 340.)),
        notes: |_| BTreeMap::new(),
        live: || Box::new(preview::Still),
        own: Some(own::Own {
            parameters: || &PAIRS,
            values: |_| [(PAIR, 0.)].into(),
            about: |_| Vec::new(),
            turn: |numbers, shown| {
                let to = numbers[&PAIR];
                let gain = shown.values[&0];
                own::Turned::Knobs(vec![(0, gain), (1, to), (2, to)])
            },
        }),
        ..example::REVERB
    };
    let mut both = Both::with(Effect::Gain, &OWN, cx);
    let at = both.ben.press("knob-900");
    both.ben.release(at);
    both.anna_sees("hand-900");
    let hand = both.anna.rig.hands().next().unwrap().0;
    assert_eq!(hand.numbers, [Some(1), Some(2)], "it leaves the gain alone");
    assert!(!both.anna.sees("hand-0"));

    // Also if it is over before the others hear of it the next time.
    let panel = both.ben.panel(both.slot);
    let own = both
        .ben
        .cx
        .read(|cx| panel.read(cx).numbers.clone().unwrap());
    own.update(&mut both.ben.cx, |own, cx| own.close_menu(cx));
    both.anna_sees_nothing_any_more("hand-900", "the list");
    both.ben.press("knob-900");
    both.ben.release(at);
    own.update(&mut both.ben.cx, |own, cx| own.close_menu(cx));
    both.anna_sees("hand-900");
    both.anna_sees_nothing_any_more("hand-900", "a list that closes at once");
    own.update(&mut both.ben.cx, |own, cx| own.set(vec![(PAIR, 1.)], cx));
    both.anna_sees("hand-900");
}

/// A key of a keyboard is no control for a number, but a click on it changes one.
#[gpui::test]
fn a_click_on_a_key_that_changes_a_number_says_whose_it_is(cx: &mut TestAppContext) {
    use moss_project_model::MidiEffect;
    let tones: Vec<u16> = (4291..=4302).collect();
    let voices: Vec<u16> = (3011..=3016).collect();
    for (effect, keyboard, ids) in [
        (MidiEffect::Transposer, "transposer-keys", tones),
        (MidiEffect::Chord, "keys-below", voices),
    ] {
        let mut a = Rig::new("Anna");
        let track = a.edit(|e| e.add_track(TrackKind::Instrument, "Lead", None));
        let slot = a.insert_midi_effect(track.unwrap(), effect, None).unwrap();
        let mut both = Both::at(a, slot, Family::of(Face::Midi(effect)), cx);
        let sees = |person: &mut Person| ids.iter().any(|id| person.sees(&format!("hand-{id}")));
        assert!(!sees(&mut both.anna));
        let keys = both.ben.cx.debug_bounds(keyboard).unwrap();
        let at = point(keys.center().x, keys.bottom() - px(5.));
        (both.ben.cx).simulate_mouse_down(at, MouseButton::Left, NONE);
        both.ben.release(at);
        both.hears("Anna sees the click", |both| sees(&mut both.anna));
        assert!(!sees(&mut both.ben), "nobody sees one's own");
    }
}

/// The amounts of the Wave Synth are numbers of a set of their own.
#[gpui::test]
fn an_amount_in_the_matrix_says_whose_hand_it_is_in(cx: &mut TestAppContext) {
    use moss_project_session::wave_synth::{Part, assign, pair};
    use moss_project_session::{Instrument, offer_wave_synth};
    const TEST: &str =
        "effect_panel::family::hands_tests::an_amount_in_the_matrix_says_whose_hand_it_is_in";
    // The other tests must not see the Wave Synth.
    if !in_each_language(TEST, &["en"]) {
        return;
    }
    offer_wave_synth();
    cx.update(|cx| cx.set_global(widgets::Still));
    let mut a = Rig::new("Anna");
    let track = a.edit(|e| e.add_track(TrackKind::Instrument, "Lead", None));
    let slot = a.insert_instrument(track.unwrap(), Instrument::WaveSynth);
    let slot = slot.unwrap();
    a.edit(|e| assign(e, slot, (3, 0), 40., None, None))
        .unwrap();
    let mut both = Both::at(a, slot, None, cx);
    for person in [&mut both.anna, &mut both.ben] {
        person.cx.simulate_resize(size(px(1400.), px(900.)));
        person.cx.run_until_parked();
        let matrix = person.press("wave-Matrix");
        person.release(matrix);
    }
    let tag = format!("hand-{}", pair(3, 0, Part::Amount)).leak();
    let amount = "matrix-amount-0";
    let panel = both.ben.panel(slot);
    let amounts = both.ben.cx.read(|cx| panel.read(cx).amounts.clone());
    let id = pair(3, 0, Part::Amount);
    let set = |p: &mut Parameters, cx: &mut Context<Parameters>| p.set(vec![(id, 50.)], cx);
    amounts.unwrap().update(&mut both.ben.cx, set);
    both.anna_sees(tag);
    both.anna_sees_nothing_any_more(tag, "a key");

    let at = both.ben.press(amount);
    both.ben.release(at);
    both.anna_sees(tag);
    both.anna_sees_nothing_any_more(tag, "a click");

    both.ben.press(amount);
    both.anna_sees(tag);
    let is_said = homes::said(&mut both.anna.cx).contains("Ben is turning this control");
    assert!(is_said, "to a screen reader, too");
    both.a_second(|both| assert!(both.anna.sees(tag), "it does not go and come"));
    both.anna.press(amount);
    both.anna.cx.run_until_parked();
    assert!(!both.anna.sees(tag), "one's own hand wins");
    both.ben.release(at);
    both.until("his hand is gone", |both| {
        both.anna.rig.hands().next().is_none()
    });

    // A grip that turns only one of its two numbers, and is over at once, is still that grip.
    for door in ["wave-Sound", "wave-Env-1"] {
        let at = both.ben.press(door);
        both.ben.release(at);
    }
    let at = both.ben.press("envelope-4300-decay");
    let to = at + point(px(9.), px(0.));
    (both.ben.cx).simulate_mouse_move(to, MouseButton::Left, NONE);
    both.ben.release(to);
    both.hears("she hears of the grip", |both| {
        both.anna.rig.hands().next().is_some()
    });
    let hand = both.anna.rig.hands().next().unwrap().0;
    assert_eq!(hand.numbers, [Some(4302), Some(4303)], "decay and sustain");
}
