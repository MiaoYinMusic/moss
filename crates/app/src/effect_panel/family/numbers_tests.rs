//! Exercise numbers that a window turns and that are no knobs of its device: the voices of one key
//! of a Chord, and a menu that stands for two knobs of a Transposer.

use super::own::{Own, Turned};
use super::*;
use crate::effect_panel::tests::{center, double, name_in_focus, tab_until};
use gpui::{Modifiers, TestAppContext, VisualTestContext};
use live::{Picture, Wants};
use moss_effects::{Kind, Unit};
use moss_project_model::chord_start;
use parts::over::{Card, Line};
use tests::{drag, key, page_key};

const VOICES: [u16; 2] = [1, 2];
const MENU: u16 = 3;
/// One above the highest key.
const OFF: f64 = 128.;

static VOICE: [Parameter; 2] = [voice(1, "Voice 1"), voice(2, "Voice 2")];
static SCALES: [Parameter; 1] = [Parameter::new(
    MENU,
    "Scale",
    Kind::Choice(&["Chromatic", "Major", "Phrygian", "Lydian"]),
    0.,
)];

const fn voice(id: u16, name: &'static str) -> Parameter {
    let kind = Kind::Range {
        min: 0.,
        mid: 64.,
        max: OFF,
        unit: Unit::Key,
    };
    Parameter::new(id, name, kind, OFF)
}

struct Quiet;

impl Alive for Quiet {
    fn hear(&mut self, _: &News, _: Open) -> Wants {
        Wants::default()
    }
    fn pictures(&self, _: &Shown, _: Layout) -> Vec<Picture> {
        Vec::new()
    }
}

fn chosen(open: Open) -> u8 {
    open.chosen.map_or(60, |key| key as u8)
}

fn fields(panel: &Panel, ids: &[u16], cx: &Context<Panel>) -> Div {
    let numbers = panel.numbers(cx);
    let field = |(n, &id): (usize, &u16)| {
        parts::placed((24. + 100. * n as f32, 200., 92., 24.)).child(look::datum(numbers, id))
    };
    div().children(ids.iter().enumerate().map(field))
}

static CHORD: Family = Family {
    sizes: |_| &[Layout::PLAIN],
    title: |_, _, _| Vec::new(),
    aside: |_| None,
    stage: |panel, _, cx| fields(panel, &VOICES, cx),
    cards: |_, _, _| div(),
    notes: |shown| {
        let off = |id: u16| {
            let says = (shown.values[&id] == OFF).then(|| t!("Off").to_owned());
            let note = Note {
                says,
                ..Note::default()
            };
            (id, note)
        };
        VOICES.map(off).into()
    },
    live: || Box::new(Quiet),
    sketch: |_, _| sketch::Sketch::default(),
    own: Some(Own {
        parameters: || &VOICE,
        values: |shown| {
            let from = chord_start(chosen(shown.open));
            let stored = |id| shown.data.values.get(&(from + id - 1)).copied();
            VOICES.map(|id| (id, stored(id).unwrap_or(OFF))).into()
        },
        about: |shown| {
            let from = chord_start(chosen(shown.open));
            shown
                .data
                .values
                .range(from..from + 6)
                .map(|(_, &pitch)| pitch)
                .collect()
        },
        turn: |numbers, shown| {
            let key = chosen(shown.open);
            let voices = numbers.values().filter(|&&key| key != OFF);
            // Those that this window has no room for.
            let rest = shown
                .data
                .values
                .range(chord_start(key) + 2..chord_start(key + 1));
            let notes = voices.chain(rest.map(|(_, key)| key));
            Turned::Chord(key, notes.map(|&key| key as u8).collect())
        },
    }),
};

/// Its Scale is one menu for Scale and More Scales.
static TRANSPOSER: Family = Family {
    stage: |panel, _, cx| fields(panel, &[MENU], cx),
    notes: |_| BTreeMap::new(),
    own: Some(Own {
        parameters: || &SCALES,
        values: |shown| {
            let [plain, more] = [3021, 4289].map(|id| shown.values[&id]);
            let at = if more == 0. { plain } else { more - 3. };
            [(MENU, at)].into()
        },
        about: |_| Vec::new(),
        turn: |numbers, _| {
            let to = numbers[&MENU];
            let knobs = if to < 2. { [to, 0.] } else { [0., to + 3.] };
            Turned::Knobs([3021, 4289].into_iter().zip(knobs).collect())
        },
    }),
    ..CHORD
};

fn data(device: MidiEffect, values: &[(u16, f64)]) -> PanelData {
    let device = Face::Midi(device);
    let sound = Sound {
        device: Some(device),
        ..Sound::default()
    };
    let mut data = stand::data(device, 7, sound);
    data.values.extend(values.iter().copied());
    data
}

fn open<'a>(
    cx: &'a mut TestAppContext,
    data: PanelData,
    family: &'static Family,
) -> (Entity<Panels>, &'a mut VisualTestContext) {
    let (panels, cx) = cx.add_window_view(|_, cx| {
        let mut panels = Panels::default();
        panels.open_as(data, Some(family), cx);
        panels
    });
    cx.simulate_resize(size(px(1000.), px(700.)));
    cx.update(|w, _| w.activate_window());
    cx.run_until_parked();
    (panels, cx)
}

fn numbers(cx: &VisualTestContext, panels: &Entity<Panels>) -> BTreeMap<u16, f64> {
    cx.read(|cx| {
        let panel = panels.read(cx).get(7).unwrap().panel.read(cx);
        panel.numbers(cx).values().clone()
    })
}

fn show_key(cx: &mut VisualTestContext, panels: &Entity<Panels>, key: u8) {
    let panel = cx.read(|cx| panels.read(cx).get(7).unwrap().panel.clone());
    let open = Open {
        chosen: Some(key.into()),
        ..Open::default()
    };
    panel.update(cx, |panel, cx| panel.show(open, cx));
    cx.run_until_parked();
}

fn stored(key: u8, notes: &[u8]) -> Vec<(u16, f64)> {
    (chord_start(key)..)
        .zip(notes.iter().map(|&note| f64::from(note)))
        .collect()
}

#[gpui::test]
fn own_numbers_are_written_as_what_they_mean(cx: &mut TestAppContext) {
    let song = data(MidiEffect::Chord, &stored(62, &[50, 57]));
    let (panels, cx) = open(cx, song, &CHORD);
    assert_eq!(
        numbers(cx, &panels),
        [(1, OFF), (2, OFF)].into(),
        "C3 has none"
    );
    show_key(cx, &panels, 62);
    assert_eq!(numbers(cx, &panels), [(1, 50.), (2, 57.)].into());

    // One hears the chord when the hand lets go, and that is one step.
    let mut events = cx.events(&panels);
    drag(cx, "knob-2", point(px(0.), px(-20.)));
    let PanelEvent::Chord(7, 62, notes) = events.try_recv().unwrap() else {
        panic!("a chord");
    };
    let [50, second] = notes[..] else {
        panic!("both voices: {notes:?}");
    };
    assert!(second > 57);
    assert!(events.try_recv().is_err());

    // Without one of them, the key plays the other.
    let position = center(cx, "knob-1");
    cx.simulate_event(MouseDownEvent {
        position,
        button: MouseButton::Left,
        modifiers: Modifiers::alt(),
        click_count: 1,
        ..MouseDownEvent::default()
    });
    assert_eq!(
        events.try_recv().unwrap(),
        PanelEvent::Chord(7, 62, vec![second])
    );

    // What the song says counts.
    let song = data(MidiEffect::Chord, &stored(62, &[40]));
    panels.update(cx, |panels, cx| panels.set_data(vec![song], cx));
    assert_eq!(numbers(cx, &panels), [(1, 40.), (2, OFF)].into());
}

/// The window shows two voices of three.
#[gpui::test]
fn a_turn_keeps_what_the_numbers_do_not_show(cx: &mut TestAppContext) {
    let song = data(MidiEffect::Chord, &stored(62, &[50, 57, 64]));
    let (panels, cx) = open(cx, song, &CHORD);
    show_key(cx, &panels, 62);
    let mut events = cx.events(&panels);
    drag(cx, "knob-1", point(px(0.), px(20.)));
    let PanelEvent::Chord(7, 62, notes) = events.try_recv().unwrap() else {
        panic!("a chord");
    };
    assert!(notes[0] < 50 && notes[1..] == [57, 64], "{notes:?}");
}

#[gpui::test]
fn a_pull_at_an_own_number_ends_with_the_page_and_escape_gives_it_up(cx: &mut TestAppContext) {
    let song = data(MidiEffect::Chord, &stored(62, &[50, 57]));
    let (panels, cx) = open(cx, song, &CHORD);
    show_key(cx, &panels, 62);
    let mut events = cx.events(&panels);
    let pull = |cx: &mut VisualTestContext| {
        let at = center(cx, "knob-1");
        cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_move(
            at - point(px(0.), px(20.)),
            MouseButton::Left,
            Modifiers::none(),
        );
    };
    pull(cx);
    assert!(panels.update(cx, |panels, cx| panels.escape(cx)));
    assert_eq!(numbers(cx, &panels)[&1], 50.);
    assert!(events.try_recv().is_err());
    let at = center(cx, "knob-1");
    cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());

    pull(cx);
    show_key(cx, &panels, 60);
    let event = events.try_recv().unwrap();
    assert!(
        matches!(&event, PanelEvent::Chord(7, 62, notes) if notes[0] > 50 && notes[1] == 57),
        "the key that was open then: {event:?}"
    );
}

#[gpui::test]
fn a_device_that_is_gone_gets_nothing_of_an_own_number(cx: &mut TestAppContext) {
    let song = data(MidiEffect::Chord, &stored(60, &[50, 57]));
    let (panels, cx) = open(cx, song, &CHORD);
    let mut events = cx.events(&panels);
    let (left, none) = (MouseButton::Left, Modifiers::none());
    let at = center(cx, "knob-1");
    cx.simulate_mouse_down(at, left, none);
    cx.simulate_mouse_move(at - point(px(0.), px(20.)), left, none);
    panels.update(cx, |panels, cx| panels.set_data(Vec::new(), cx));
    cx.simulate_mouse_up(at, left, none);
    assert!(events.try_recv().is_err());
}

#[gpui::test]
fn a_changed_chord_closes_its_field_and_shows_its_new_voice(cx: &mut TestAppContext) {
    let song = data(MidiEffect::Chord, &stored(60, &[60, 64]));
    let (panels, cx) = open(cx, song, &CHORD);
    double(cx, "knob-2");
    cx.run_until_parked();
    assert!(cx.debug_bounds("field-2").is_some());

    let song = data(MidiEffect::Chord, &stored(60, &[60, 69]));
    panels.update(cx, |panels, cx| panels.set_data(vec![song], cx));
    cx.run_until_parked();
    assert!(cx.debug_bounds("field-2").is_none());
    assert_eq!(numbers(cx, &panels)[&2], 69.);
}

#[gpui::test]
fn a_menu_that_stands_for_two_knobs_turns_both_in_one_step(cx: &mut TestAppContext) {
    let song = data(MidiEffect::Transposer, &[(3021, 0.), (4289, 5.)]);
    let (panels, cx) = open(cx, song, &TRANSPOSER);
    assert_eq!(numbers(cx, &panels), [(MENU, 2.)].into());
    let mut events = cx.events(&panels);
    let at = center(cx, "knob-3");
    cx.simulate_click(at, Modifiers::none());
    cx.run_until_parked();
    assert!(cx.read(|cx| panels.read(cx).has_menu(cx)));
    let field = cx.debug_bounds("knob-3").unwrap();
    assert_eq!(
        cx.debug_bounds("options").unwrap().top(),
        field.bottom() + px(4.)
    );
    let at = center(cx, "option-1");
    cx.simulate_click(at, Modifiers::none());
    let turn = PanelEvent::Turn {
        slot: 7,
        knobs: vec![(3021, 1.), (4289, 0.)],
        finished: true,
    };
    assert_eq!(events.try_recv().unwrap(), turn);
    assert!(!cx.read(|cx| panels.read(cx).has_menu(cx)));

    // A curve or another person turns the two knobs.
    let values = [(3021, 0.), (4289, 6.)].into();
    panels.update(cx, |panels, cx| panels.set_values(7, &values, cx));
    cx.run_until_parked();
    assert_eq!(numbers(cx, &panels), [(MENU, 3.)].into());
}

/// Its Fade is that of the first sample, and its Reverse has nothing in between.
static SAMPLE: Family = Family {
    stage: |panel, _, cx| fields(panel, &FADE, cx),
    notes: |_| BTreeMap::new(),
    own: Some(Own {
        parameters: || &OF_SAMPLE,
        values: |shown| {
            let zone = shown.data.zones[0].zone;
            let fade = zone.crossfade as f64;
            [(1, fade), (2, f64::from(u8::from(zone.reverse)))].into()
        },
        about: |_| Vec::new(),
        turn: |numbers, shown| {
            let ZoneView { id, mut zone, .. } = shown.data.zones[0];
            let reverse = numbers[&2] != 0.;
            if reverse != zone.reverse {
                zone.reverse = reverse;
                return Turned::Once(PanelEvent::Zone(id, zone));
            }
            zone.crossfade = numbers[&1] as u64;
            Turned::Zone(id, zone)
        },
    }),
    ..CHORD
};
const FADE: [u16; 2] = [1, 2];
static OF_SAMPLE: [Parameter; 2] = [
    Parameter::new(
        1,
        "Fade",
        Kind::Range {
            min: 0.,
            mid: 500.,
            max: 1000.,
            unit: Unit::Factor,
        },
        0.,
    ),
    Parameter::new(2, "Reverse", Kind::Switch, 0.),
];

#[gpui::test]
fn a_number_of_a_sample_is_heard_before_it_is_written(cx: &mut TestAppContext) {
    let mut song = data(MidiEffect::Chord, &[]);
    song.zones = vec![own_tests::zone()];
    let id = song.zones[0].id;
    let (panels, cx) = open(cx, song, &SAMPLE);
    let mut events = cx.events(&panels);
    let (left, none) = (MouseButton::Left, Modifiers::none());
    let at = center(cx, "knob-1");
    let pull = |cx: &mut VisualTestContext| {
        cx.simulate_mouse_down(at, left, none);
        cx.simulate_mouse_move(at - point(px(0.), px(20.)), left, none);
    };
    pull(cx);
    let Ok(PanelEvent::HoldZone(held, zone)) = events.try_recv() else {
        panic!("one hears it");
    };
    assert!(held == id && zone.crossfade > 0);
    cx.simulate_mouse_up(at, left, none);
    assert_eq!(events.try_recv().unwrap(), PanelEvent::Zone(id, zone));

    pull(cx);
    assert!(matches!(events.try_recv(), Ok(PanelEvent::HoldZone(..))));
    assert!(panels.update(cx, |panels, cx| panels.escape(cx)));
    assert_eq!(events.try_recv().unwrap(), PanelEvent::DropZones);
    cx.simulate_mouse_up(at, left, none);
    assert!(events.try_recv().is_err());

    let reverse = center(cx, "knob-2");
    cx.simulate_click(reverse, none);
    let Ok(PanelEvent::Zone(_, zone)) = events.try_recv() else {
        panic!("one step");
    };
    assert!(zone.reverse && events.try_recv().is_err());
}

#[gpui::test]
fn a_card_takes_the_keys_from_an_own_number_and_gives_them_back(cx: &mut TestAppContext) {
    static CARD: Card = Card {
        name: |_| crate::widgets::words::Text("Chords"),
        columns: |_| vec![vec![Line::Item(0, "Major".into())]],
        height: 26.,
        chosen: |_, _| None,
        draw: |_, _, _| div(),
        choose: |_, _, _| (),
        end: |_, _, _| (),
        head: |_, _| div(),
        foot: None,
        free: |_| Vec::new(),
    };
    let song = data(MidiEffect::Chord, &stored(60, &[50, 57]));
    let (panels, cx) = open(cx, song, &CHORD);
    tab_until(
        cx,
        |cx| assert!(page_key(cx, &panels, &key("tab"))),
        |cx| name_in_focus(cx) == "Voice 2",
    );
    let panel = cx.read(|cx| panels.read(cx).get(7).unwrap().panel.clone());
    let toggle = |cx: &mut VisualTestContext| {
        cx.update(|w, cx| panel.update(cx, |panel, cx| panel.toggle_card(&CARD, w, cx)));
        cx.run_until_parked();
    };
    toggle(cx);
    assert_eq!(name_in_focus(cx), "Chords");
    toggle(cx);
    assert_eq!(name_in_focus(cx), "Voice 2");
}

#[gpui::test]
fn tab_and_the_arrows_reach_own_numbers(cx: &mut TestAppContext) {
    let song = data(MidiEffect::Chord, &stored(60, &[50, 57]));
    let (panels, cx) = open(cx, song, &CHORD);
    let mut events = cx.events(&panels);
    for _ in 0..20 {
        assert!(page_key(cx, &panels, &key("tab")));
        if name_in_focus(cx) == "Voice 2" {
            break;
        }
    }
    assert!(page_key(cx, &panels, &key("up")));
    assert_eq!(
        events.try_recv().unwrap(),
        PanelEvent::Chord(7, 60, vec![50, 58])
    );
}
