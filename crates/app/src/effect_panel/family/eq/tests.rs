//! The EQ's fixed controls and the sound that reaches its window.

use super::live::Heard;
use super::*;
use crate::effect_panel::dynamics::bench::Bench;
use crate::effect_panel::family::ask_tests::Desk;
use crate::effect_panel::tests::{center, click, double};
use crate::presenters::effects::{self, Effects};
use gpui::{ScrollDelta, ScrollEvent, TestAppContext, VisualTestContext};
use homes::Look;
use moss_project_model::UndoScope;
use std::cell::RefCell;
use std::f32::consts::TAU;
use std::time::{Duration, Instant};

const DEVICE: Face = Face::Fx(Effect::Eq);
pub(super) const SLOT: u128 = 7;
pub(super) const BAND: EqBand = EqBand::of(5);

static BELLS: [(u16, f64); 8] = kinds(0.);
static CUTS: [(u16, f64); 8] = kinds(3.);

const fn kinds(kind: f64) -> [(u16, f64); 8] {
    let mut values = [(0, 0.); 8];
    let mut i = 0;
    while i < BANDS.len() {
        values[i] = (BANDS[i].kind, kind);
        i += 1;
    }
    values
}

fn looks() -> Vec<Look> {
    [&BELLS[..], &CUTS[..]]
        .into_iter()
        .flat_map(|values| {
            (1..=8).map(move |n| Look {
                open: Open {
                    chosen: Some(n),
                    ..Open::default()
                },
                values,
                ..Look::default()
            })
        })
        .collect()
}

pub(super) fn paint(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|w, cx| {
        w.refresh();
        w.draw(cx).clear(cx);
    });
}

pub(super) fn open(
    cx: &mut TestAppContext,
) -> (Entity<Panels>, Entity<Panel>, &mut VisualTestContext) {
    let (panels, cx) = cx.add_window_view(|_, cx| {
        let sound = Sound {
            device: Some(DEVICE),
            ..Sound::default()
        };
        let data = stand::data(DEVICE, SLOT, sound);
        let mut panels = Panels::default();
        panels.open(data, cx);
        panels
    });
    cx.simulate_resize(size(px(1120.), px(BELOW_TITLE_ROW + 480.)));
    let panel = cx.read(|cx| panels.read(cx).get(SLOT).unwrap().panel.clone());
    paint(cx);
    (panels, panel, cx)
}

pub(super) fn set(panels: &Entity<Panels>, values: &[(u16, f64)], cx: &mut VisualTestContext) {
    panels.update(cx, |p, cx| {
        p.set_values(SLOT, &values.iter().copied().collect(), cx)
    });
    paint(cx);
}

pub(super) fn turn(slot: u128, id: u16, value: f64) -> PanelEvent {
    PanelEvent::Turn {
        slot,
        knobs: vec![(id, value)],
        finished: true,
    }
}

#[gpui::test]
fn every_number_of_the_eq_has_one_place(cx: &mut TestAppContext) {
    const TEST: &str = "effect_panel::family::eq::tests::every_number_of_the_eq_has_one_place";
    homes::every_number_has_one_home(TEST, DEVICE, &EQ, &looks(), cx);
}

#[gpui::test]
fn nothing_vanishes_without_retina(cx: &mut TestAppContext) {
    static KINDS: [[(u16, f64); 1]; 7] = [
        [(BAND.kind, 0.)],
        [(BAND.kind, 1.)],
        [(BAND.kind, 2.)],
        [(BAND.kind, 3.)],
        [(BAND.kind, 4.)],
        [(BAND.kind, 5.)],
        [(BAND.kind, 6.)],
    ];
    static CHANNELS: [[(u16, f64); 1]; 5] = [
        [(BAND.channels, 0.)],
        [(BAND.channels, 1.)],
        [(BAND.channels, 2.)],
        [(BAND.channels, 3.)],
        [(BAND.channels, 4.)],
    ];
    let mut looks = looks();
    for values in KINDS.iter().chain(&CHANNELS) {
        looks.push(Look {
            values,
            ..Look::default()
        });
    }
    homes::nothing_vanishes_without_retina(DEVICE, &EQ, &looks, cx);
}

#[gpui::test]
fn another_band_moves_no_control(cx: &mut TestAppContext) {
    let (panels, _, cx) = open(cx);
    set(&panels, &BELLS, cx);
    let fixed = [
        "effect-power",
        "effect-close",
        "side-chain",
        "preset-name",
        "preset-previous",
        "preset-next",
        "analyzer",
        "scale",
        "card-band-power",
        "solo",
        "set-from-sound",
        "knob-0",
        "knob-1",
        "knob-2",
    ];
    let stage = fixed
        .into_iter()
        .map(str::to_owned)
        .chain((1..=8).map(|n| format!("band-{n}")))
        .chain(BANDS.map(|band| format!("knob-{}", band.on)))
        .collect::<Vec<_>>();
    let bounds = |cx: &mut VisualTestContext, band: EqBand| {
        let knobs = [
            band.kind,
            band.channels,
            band.frequency,
            band.q,
            band.range,
            band.threshold,
            band.attack,
            band.release,
        ];
        stage
            .iter()
            .cloned()
            .chain(knobs.map(|id| format!("knob-{id}")))
            .map(|key| {
                let key: &'static str = key.leak();
                cx.debug_bounds(key)
                    .unwrap_or_else(|| panic!("missing {key}"))
            })
            .collect::<Vec<_>>()
    };
    let expected = bounds(cx, BAND);
    let gain = cx.debug_bounds("knob-502").unwrap();
    for kind in 0..=6 {
        for (i, band) in BANDS.into_iter().enumerate() {
            set(&panels, &[(band.kind, f64::from(kind))], cx);
            click(cx, format!("band-{}", i + 1).leak());
            paint(cx);
            assert_eq!(bounds(cx, band), expected, "band {}, type {kind}", i + 1);
            if EqType::of(f64::from(kind)).is_cut() {
                assert!(
                    cx.debug_bounds(format!("knob-{}", band.gain).leak())
                        .is_none()
                );
                for item in 0..6 {
                    let tab = cx
                        .debug_bounds(format!("tab-{}-{item}", band.slope).leak())
                        .unwrap();
                    assert!(gain.contains(&tab.origin) && gain.contains(&tab.bottom_right()));
                }
            } else {
                assert_eq!(
                    cx.debug_bounds(format!("knob-{}", band.gain).leak()),
                    Some(gain),
                );
                assert!(
                    cx.debug_bounds(format!("tab-{}-0", band.slope).leak())
                        .is_none()
                );
            }
        }
    }
}

#[gpui::test]
fn a_new_type_brings_its_usual_q_in_one_step(cx: &mut TestAppContext) {
    let (mut desk, _) = Desk::with(Instrument::Synth, cx);
    let slot = desk
        .rig
        .insert_effect(desk.track, Effect::Eq, None)
        .unwrap();
    desk.rig.turn_knobs(slot, &[(BAND.q, Some(4.))]).unwrap();
    let data = effects::panel(&desk.rig, slot).unwrap();
    let history = desk.rig.editor().history_len();
    let (panels, cx) = cx.add_window_view(|_, cx| {
        let mut panels = Panels::default();
        panels.open_as(data, Some(&EQ), cx);
        panels
    });
    cx.simulate_resize(size(px(1120.), px(BELOW_TITLE_ROW + 480.)));
    paint(cx);
    let mut events = cx.events(&panels);
    click(cx, "knob-505");
    paint(cx);
    click(cx, "option-5");
    let event = events.try_recv().unwrap();
    assert_eq!(event, turn(slot.raw(), BAND.kind, 5.));
    assert!(events.try_recv().is_err());
    Effects::event(&mut desk.rig, &event).unwrap();
    assert_eq!(desk.rig.setting(slot, BAND.kind), Some(5.));
    assert_eq!(desk.rig.setting(slot, BAND.q), Some(10.));
    assert_eq!(desk.rig.editor().history_len(), history + 1);
    desk.rig.undo(UndoScope::Everything).unwrap();
    assert_eq!(desk.rig.setting(slot, BAND.kind), Some(0.));
    assert_eq!(desk.rig.setting(slot, BAND.q), Some(4.));
}

#[gpui::test]
fn a_dim_number_can_still_be_turned(cx: &mut TestAppContext) {
    let (panels, panel, cx) = open(cx);
    set(&panels, &[(BAND.kind, 5.)], cx);
    cx.read(|cx| {
        let params = panel.read(cx).parameters.read(cx);
        assert!(look::is_quiet(params, BAND.gain));
        assert!(look::is_quiet(params, BAND.threshold));
    });
    let mut events = cx.events(&panels);
    double(cx, "knob-502");
    cx.simulate_input("4");
    cx.simulate_keystrokes("enter");
    assert_eq!(events.try_recv().unwrap(), turn(SLOT, BAND.gain, 4.));

    set(&panels, &[(BAND.kind, 0.), (BAND.range, 0.)], cx);
    cx.read(|cx| {
        let params = panel.read(cx).parameters.read(cx);
        for id in [BAND.range, BAND.threshold, BAND.attack, BAND.release] {
            assert!(!look::is_quiet(params, id));
        }
    });
}

#[gpui::test]
fn each_slope_button_writes_its_own_number(cx: &mut TestAppContext) {
    let (panels, _, cx) = open(cx);
    set(&panels, &CUTS, cx);
    let mut events = cx.events(&panels);
    let slopes = [0.2, 0., 0.4, 1., 1.4, 2.];
    for (i, band) in BANDS.into_iter().enumerate() {
        click(cx, format!("band-{}", i + 1).leak());
        paint(cx);
        for (item, value) in slopes.into_iter().enumerate() {
            set(&panels, &[(band.slope, slopes[(item + 1) % 6])], cx);
            click(cx, format!("tab-{}-{item}", band.slope).leak());
            assert_eq!(events.try_recv().unwrap(), turn(SLOT, band.slope, value));
        }
    }
}

#[gpui::test]
fn the_lit_slope_is_grey_while_the_eq_is_off(cx: &mut TestAppContext) {
    let (panels, panel, cx) = open(cx);
    let green = gpui::Background::from(theme::accent_soft());
    for bypassed in [false, true] {
        let mut data = cx.read(|cx| panel.read(cx).data.clone());
        (data.values, data.bypassed) = (CUTS.into(), bypassed);
        panels.update(cx, |p, cx| p.set_data(vec![data], cx));
        paint(cx);
        let quads = cx.update(|w, _| w.painted_quads());
        assert_ne!(quads.iter().any(|quad| quad.background == green), bypassed);
    }
}

#[gpui::test]
fn a_curve_marks_the_slope_and_the_power_of_each_band(cx: &mut TestAppContext) {
    let (panels, panel, cx) = open(cx);
    let gold = gpui::Background::from(look::signal(true, look::GOLD));
    let mut data = cx.read(|cx| panel.read(cx).data.clone());
    data.values = CUTS.into();
    let mut marked = |automated: &[u16]| {
        data.automated = automated.iter().copied().collect();
        panels.update(cx, |p, cx| p.set_data(vec![data.clone()], cx));
        paint(cx);
        let place = |key: String, cx: &mut VisualTestContext| cx.debug_bounds(key.leak()).unwrap();
        let places = [
            place(format!("tab-{}-1", BAND.slope), cx),
            place("card-band-power".into(), cx),
            place(format!("knob-{}", BAND.on), cx),
            place(format!("knob-{}", BANDS[1].on), cx),
        ];
        let quads = cx.update(|w, _| w.painted_quads());
        let scale = cx.update(|w, _| w.scale_factor());
        places.map(|place| {
            let is_in = |quad: &&gpui::Quad| {
                let middle = quad.bounds.center().map(|at| at.0 / scale);
                place.contains(&middle.map(px))
            };
            let mut quads = quads.iter().filter(is_in);
            quads.any(|quad| quad.background == gold)
        })
    };
    assert_eq!(marked(&[]), [false; 4]);
    assert_eq!(marked(&[BAND.slope]), [true, false, false, false]);
    assert_eq!(marked(&[BAND.on]), [false, true, true, false]);
    assert_eq!(marked(&[BANDS[1].on]), [false, false, false, true]);
}

#[gpui::test]
fn the_power_in_the_card_and_the_one_in_the_strip_are_one_number(cx: &mut TestAppContext) {
    let (panels, panel, cx) = open(cx);
    let mut events = cx.events(&panels);
    for (i, band) in BANDS.into_iter().enumerate() {
        click(cx, format!("band-{}", i + 1).leak());
        set(&panels, &[(band.on, 0.)], cx);
        click(cx, "card-band-power");
        assert_eq!(events.try_recv().unwrap(), turn(SLOT, band.on, 1.));
        set(&panels, &[(band.on, 1.)], cx);
        click(cx, format!("knob-{}", band.on).leak());
        assert_eq!(events.try_recv().unwrap(), turn(SLOT, band.on, 0.));
        assert_eq!(
            cx.read(|cx| panel.read(cx).parameters.read(cx).homes()[&band.on]),
            1,
        );
    }
}

#[gpui::test]
fn a_source_without_a_range_says_what_is_missing(cx: &mut TestAppContext) {
    let (panels, panel, cx) = open(cx);
    assert!(cx.debug_bounds("side-chain-hint").is_none());
    let mut data = cx.read(|cx| panel.read(cx).data.clone());
    data.side_chain = Some("Kick".into());
    panels.update(cx, |p, cx| p.set_data(vec![data], cx));
    paint(cx);
    let has_hint = |cx: &mut VisualTestContext| cx.debug_bounds("side-chain-hint").is_some();
    assert!(has_hint(cx));
    set(&panels, &[(BAND.range, -6.), (BAND.on, 0.)], cx);
    assert!(has_hint(cx));
    set(&panels, &[(BAND.on, 1.)], cx);
    assert!(!has_hint(cx));
    set(&panels, &[(AMOUNT, 0.)], cx);
    assert!(has_hint(cx));
    set(&panels, &[(AMOUNT, 100.), (BAND.kind, 5.)], cx);
    assert!(has_hint(cx));
    set(&panels, &[(BANDS[3].range, -6.)], cx);
    assert!(!has_hint(cx));
}

/// How loud a tone gets in an EQ with these numbers, in dB.
fn loudness(numbers: &[(u16, f64)]) -> f64 {
    let mut values: BTreeMap<_, _> = DEVICE
        .parameters()
        .iter()
        .map(|p| (p.id, p.default))
        .collect();
    values.extend(numbers.iter().copied());
    let mut bench = Bench::new(Effect::Eq, &values);
    let tone = |frame: i64| [(TAU * (frame % 48) as f32 / 48.).sin() / 8.; 2];
    let out = bench.play(48_000, &tone, None);
    let power: f64 = out[24_000..]
        .iter()
        .map(|[l, _]| f64::from(*l).powi(2))
        .sum();
    10. * (power / 24_000. * 128.).log10()
}

#[gpui::test]
fn auto_gain_says_how_much_softer_the_engine_makes_it(cx: &mut TestAppContext) {
    let (panels, panel, cx) = open(cx);
    assert!(cx.debug_bounds("also-1").is_none());
    set(&panels, &[(AUTO_GAIN, 1.)], cx);
    assert!(cx.debug_bounds("also-1").is_some());
    let heard = BTreeMap::from([(BAND.gain, 12.)]);
    panels.update(cx, |p, cx| p.hear(SLOT, &News::quiet(&heard), cx));
    paint(cx);
    let softer = loudness(&[(AUTO_GAIN, 1.), (BAND.gain, 12.)]) - loudness(&[(BAND.gain, 12.)]);
    assert!(softer < -0.1);
    let says = cx.read(|cx| {
        let note = panel.read(cx).parameters.read(cx).note(AUTO_GAIN).cloned();
        note.and_then(|note| note.also)
    });
    assert_eq!(says, Some(decibels(softer)));
    set(&panels, &[(AUTO_GAIN, 0.)], cx);
    assert!(cx.debug_bounds("also-1").is_none());
}

#[gpui::test]
fn a_curve_says_whether_auto_gain_works_and_a_band_moves(cx: &mut TestAppContext) {
    let (panels, panel, cx) = open(cx);
    let mut data = cx.read(|cx| panel.read(cx).data.clone());
    data.side_chain = Some("Kick".into());
    data.automated = [AUTO_GAIN, BAND.range].into();
    panels.update(cx, |p, cx| p.set_data(vec![data], cx));
    let mut shown = |set_to: f64, heard: [f64; 2]| {
        set(&panels, &[(AUTO_GAIN, set_to), (BAND.gain, 12.)], cx);
        let heard = BTreeMap::from([(AUTO_GAIN, heard[0]), (BAND.range, heard[1])]);
        panels.update(cx, |p, cx| p.hear(SLOT, &News::quiet(&heard), cx));
        paint(cx);
        ["also-1", "side-chain-hint"].map(|key| cx.debug_bounds(key).is_some())
    };
    assert_eq!(shown(1., [0., 0.]), [false, true]);
    assert_eq!(shown(0., [1., -6.]), [true, false]);

    // Without another reason to draw the window again.
    for range in [0., -6.] {
        let heard = BTreeMap::from([(BAND.range, range)]);
        panels.update(cx, |p, cx| p.hear(SLOT, &News::quiet(&heard), cx));
        cx.run_until_parked();
        let has_hint = cx.debug_bounds("side-chain-hint").is_some();
        assert_eq!(has_hint, range == 0.);
    }
}

/// The band has no Range, so nothing else in the window follows that curve.
#[gpui::test]
fn the_solo_button_follows_a_curve_that_makes_it_useless(cx: &mut TestAppContext) {
    for (id, value) in [(BAND.on, 0.), (BAND.kind, f64::from(EqType::Tilt as u8))] {
        let (panels, panel, cx) = open(cx);
        let hear = |heard: BTreeMap<u16, f64>, cx: &mut VisualTestContext| {
            panels.update(cx, |p, cx| p.hear(SLOT, &News::quiet(&heard), cx));
            cx.run_until_parked();
        };
        hear(BTreeMap::new(), cx);
        let count = std::rc::Rc::new(std::cell::Cell::new(0));
        let counts = count.clone();
        let _watch =
            cx.update(|_, cx| cx.observe(&panel, move |_, _| counts.set(counts.get() + 1)));
        hear(BTreeMap::from([(id, value)]), cx);
        assert!(cx.read(|cx| live::solo_refusal(panel.read(cx), cx).is_some()));
        assert_eq!(count.get(), 1, "{id}: {value}");
        // And it does not go on being drawn.
        hear(BTreeMap::from([(id, value)]), cx);
        assert_eq!(count.get(), 1, "{id}: {value}");
    }
}

#[gpui::test]
fn one_sees_whose_hand_is_on_a_number(cx: &mut TestAppContext) {
    let (panels, _, cx) = open(cx);
    let hand = [((SLOT, BAND.frequency), "Anna".into())].into();
    panels.update(cx, |p, cx| p.set_hands(hand, cx));
    paint(cx);
    assert!(cx.debug_bounds("hand-501").is_some());
    assert!(cx.debug_bounds("hand-dot").is_none());
    let frequency = t!(
        "{group} {name}",
        group = t!("Band 5"),
        name = t!("Frequency")
    );
    assert!(homes::said(cx).contains(&frequency));
    click(cx, "band-1");
    paint(cx);
    assert!(cx.debug_bounds("hand-501").is_none());
    let dot = cx.debug_bounds("hand-dot").unwrap();
    assert!(cx.debug_bounds("band-5").unwrap().contains(&dot.center()));
    assert!(homes::said(cx).contains(t!("Somebody else is in there")));
}

#[gpui::test]
fn analyzer_and_scale_survive_escape_without_editing_the_song(cx: &mut TestAppContext) {
    let (panels, panel, cx) = open(cx);
    let data = cx.read(|cx| panel.read(cx).data.clone());
    let mut events = cx.events(&panels);
    for (key, item) in [("analyzer", "option-1"), ("scale", "option-2")] {
        click(cx, key);
        paint(cx);
        click(cx, item);
        paint(cx);
    }
    let read = |cx: &VisualTestContext, panel: &Entity<Panel>| {
        cx.read(|cx| {
            let panel = panel.read(cx);
            let own = panel.own::<Eq>(cx);
            (own.analyzer, own.scale, panel.data.values.clone())
        })
    };
    click(cx, "analyzer");
    paint(cx);
    panels.update(cx, |p, cx| assert!(p.escape(cx)));
    paint(cx);
    assert!(!cx.read(|cx| panels.read(cx).has_menu(cx)));
    let expected = (Analyzer::Before, 24, data.values.clone());
    assert_eq!(read(cx, &panel), expected);
    panels.update(cx, |p, cx| {
        assert!(p.escape(cx));
        assert!(p.get(SLOT).is_none());
        p.open_as(data, Some(&EQ), cx);
    });
    let reopened = cx.read(|cx| panels.read(cx).get(SLOT).unwrap().panel.clone());
    assert_eq!(read(cx, &reopened), expected);
    assert!(events.try_recv().is_err());
}

#[gpui::test]
fn the_solo_notice_ends_eight_points_before_analyzer(cx: &mut TestAppContext) {
    const TEST: &str =
        "effect_panel::family::eq::tests::the_solo_notice_ends_eight_points_before_analyzer";
    if !crate::ui_tests::automation::in_each_language(TEST, &["en", "zh-Hans"]) {
        return;
    }
    let (panels, panel, cx) = open(cx);
    set(&panels, &[(BAND.on, 1.)], cx);
    click(cx, "solo");
    paint(cx);
    let notice = cx.debug_bounds("solo-notice").unwrap();
    let analyzer = cx.debug_bounds("analyzer-label").unwrap();
    let preset = cx.debug_bounds("preset-next").unwrap();
    assert_eq!(notice.right() + px(8.), analyzer.left());
    assert!((notice.center().y - analyzer.center().y).abs() <= px(1.));
    assert_eq!(notice.size.height, px(24.));
    assert!(preset.right() < notice.left());

    let params = cx.read(|cx| panel.read(cx).parameters.clone());
    cx.update(|w, cx| w.blur(cx));
    let mut before = String::new();
    for _ in 0..100 {
        cx.update(|w, cx| assert!(Parameters::tab(&[&params], false, w, cx)));
        paint(cx);
        let name = crate::effect_panel::tests::name_in_focus(cx);
        if name == t!("Solo {n}", n = 5) {
            assert_eq!(before, t!("Next Preset"));
            cx.simulate_keystrokes("enter");
            paint(cx);
            assert!(cx.debug_bounds("solo-notice").is_none());
            return;
        }
        before = name;
    }
    panic!("Tab did not reach the Solo notice");
}

#[gpui::test]
fn long_listening_reasons_fit_inside_the_card(cx: &mut TestAppContext) {
    const TEST: &str =
        "effect_panel::family::eq::tests::long_listening_reasons_fit_inside_the_card";
    if !crate::ui_tests::automation::in_each_language(TEST, &["en", "zh-Hans"]) {
        return;
    }
    let (panels, _, cx) = open(cx);
    let card = cx.debug_bounds("eq-card").unwrap();
    for why in [
        t!(
            "You switched alternatives while the EQ was listening. Set the Threshold again in this alternative."
        ),
        t!(
            "The band has heard nothing. Play a part with sound, while the EQ is on and its track is not frozen."
        ),
    ] {
        panels.update(cx, |p, cx| {
            p.set_listening(SLOT, Some(Listening::Failed(why.into())), cx);
        });
        paint(cx);
        let message = cx.debug_bounds("listening").unwrap();
        assert_eq!(message.top(), card.top() + px(4.));
        assert_eq!(message.right(), card.left() + px(645.));
        assert_eq!(message.size.width, px(260.));
        assert!(message.bottom() <= card.bottom(), "{message:?} in {card:?}");
        assert!(homes::said(cx).contains(why));
    }
}

#[gpui::test]
fn listening_progress_fits_in_the_button(cx: &mut TestAppContext) {
    const TEST: &str = "effect_panel::family::eq::tests::listening_progress_fits_in_the_button";
    if !crate::ui_tests::automation::in_each_language(TEST, &["en", "zh-Hans"]) {
        return;
    }
    let (panels, _, cx) = open(cx);
    let action = cx.debug_bounds("set-from-sound").unwrap();
    panels.update(cx, |p, cx| {
        p.set_listening(SLOT, Some(Listening::Heard(2, 3)), cx)
    });
    paint(cx);
    assert_eq!(cx.debug_bounds("set-from-sound"), Some(action));
    let progress = "2 / 3 s";
    let run = gpui::TextRun {
        len: progress.len(),
        font: gpui::Font {
            weight: gpui::FontWeight::SEMIBOLD,
            ..widgets::font()
        },
        color: gpui::black(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let width = cx.update(|w, _| {
        w.text_system()
            .shape_line(progress.into(), px(11.), &[run], None)
            .width
    });
    assert!(width <= action.size.width - px(10.));
    let said = homes::said(cx);
    assert!(said.contains(progress));
    assert!(said.contains(t!("Set from Sound")));
}

#[derive(Default)]
pub(super) struct SoundAt {
    pub before: Vec<f32>,
    pub after: Vec<f32>,
    pub bands: Option<[(f32, f32); 8]>,
    pub asked: RefCell<Vec<&'static str>>,
}

impl Ask for SoundAt {
    fn output(&self, into: &mut [f32]) -> usize {
        self.asked.borrow_mut().push("output");
        into[..self.after.len()].copy_from_slice(&self.after);
        self.after.len()
    }

    fn input(&self, into: &mut [f32]) -> usize {
        self.asked.borrow_mut().push("input");
        into[..self.before.len()].copy_from_slice(&self.before);
        self.before.len()
    }

    fn bands(&self) -> Option<[(f32, f32); 8]> {
        self.asked.borrow_mut().push("bands");
        self.bands
    }
}

pub(super) fn sine(hz: f32) -> Vec<f32> {
    (0..4096_u16)
        .map(|n| 0.5 * (TAU * hz * f32::from(n) / 48_000.).sin())
        .collect()
}

pub(super) fn news<'a>(heard: &'a BTreeMap<u16, f64>, ask: &'a dyn Ask) -> News<'a> {
    let mut news = News::quiet(heard);
    news.song.rate = 48_000.;
    News { ask, ..news }
}

#[test]
fn the_two_spectra_show_their_own_sound() {
    let ask = SoundAt {
        before: sine(375.),
        after: sine(1500.),
        ..SoundAt::default()
    };
    let mut heard = Heard::default();
    let values = BTreeMap::new();
    assert!(heard.levels().is_none());
    assert!(heard.hear(&news(&values, &ask), Analyzer::Both));
    assert!(heard.is_live());
    assert_eq!(*ask.asked.borrow(), ["output", "input", "bands"]);
    let peak = |db: &[f32]| {
        assert_eq!(db.len(), 451);
        let (i, level) = db
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .unwrap();
        assert!(*level > -10.);
        20. * 1000_f64.powf(i as f64 / 450.)
    };
    let [before, after] = heard.levels().unwrap();
    assert!((peak(before) / 375. - 1.).abs() < 0.02);
    assert!((peak(after) / 1500. - 1.).abs() < 0.02);
}

#[gpui::test]
fn set_from_sound_lights_up_with_play_and_is_dim_after_stop(cx: &mut TestAppContext) {
    let (panels, _, cx) = open(cx);
    set(&panels, &[(BAND.range, -6.)], cx);
    let values = BTreeMap::new();
    let mut face = |is_playing| {
        let mut news = News::quiet(&values);
        news.song.is_playing = is_playing;
        panels.update(cx, |p, cx| p.hear(SLOT, &news, cx));
        cx.run_until_parked();
        let button = cx.debug_bounds("set-from-sound").unwrap();
        cx.update(|w, _| {
            let scale = w.scale_factor();
            let is_it = |quad: &&gpui::Quad| {
                quad.bounds.map(|edge| px(edge.0 / scale)).size == button.size
                    && button.contains(&quad.bounds.center().map(|at| px(at.0 / scale)))
            };
            let quads = w.painted_quads();
            quads.iter().find(is_it).unwrap().background
        })
    };
    let (stands, plays) = (face(false), face(true));
    assert_ne!(stands, plays);
    assert_eq!(face(false), stands);
}

#[test]
fn the_analyzer_asks_only_for_the_spectra_it_shows() {
    let ask = SoundAt::default();
    let mut heard = Heard::default();
    let values = BTreeMap::new();
    for (analyzer, calls) in [
        (Analyzer::Off, &["bands"][..]),
        (Analyzer::Before, &["input", "bands"][..]),
        (Analyzer::After, &["output", "bands"][..]),
    ] {
        assert!(!heard.hear(&news(&values, &ask), analyzer));
        assert_eq!(ask.asked.take(), calls);
        assert!(heard.levels().is_none());
        assert!(!heard.is_live());
    }
}

#[test]
fn the_last_sound_stays_dim_until_new_sound_comes_in() {
    let mut ask = SoundAt {
        after: sine(375.),
        ..SoundAt::default()
    };
    let mut heard = Heard::default();
    let values = BTreeMap::new();
    let begin = Instant::now();
    let listen = |heard: &mut Heard, ask: &SoundAt, is_playing, frame: u64| {
        let mut news = news(&values, ask);
        news.now = begin + Duration::from_millis(frame * 40);
        news.song.is_playing = is_playing;
        heard.hear(&news, Analyzer::After)
    };
    assert!(listen(&mut heard, &ask, true, 0));
    assert!(heard.is_live());
    let after = heard.levels().unwrap()[1].to_vec();
    // A large block of sound can be four pictures long.
    for frame in 1..4 {
        assert!(!listen(&mut heard, &ask, false, frame));
        assert!(heard.is_live());
    }
    assert!(listen(&mut heard, &ask, false, 4));
    assert!(!heard.is_live());
    for frame in 5..15 {
        assert!(!listen(&mut heard, &ask, false, frame));
        assert_eq!(heard.levels().unwrap()[1], after);
    }
    ask.after = vec![0.001; 4096];
    assert!(!listen(&mut heard, &ask, false, 15));
    assert!(!heard.is_live());
    ask.after = sine(1500.);
    assert!(listen(&mut heard, &ask, false, 16));
    assert!(heard.is_live());
    assert_ne!(heard.levels().unwrap()[1], after);
}

#[test]
fn a_spectrum_that_nobody_looked_at_does_not_come_back() {
    let mut ask = SoundAt {
        before: sine(375.),
        after: sine(375.),
        ..SoundAt::default()
    };
    let mut heard = Heard::default();
    let values = BTreeMap::new();
    let is_empty = |heard: &Heard, side: usize| {
        let levels = heard.levels().unwrap()[side];
        levels.iter().all(|db| *db <= -72.)
    };
    heard.hear(&news(&values, &ask), Analyzer::Both);
    heard.hear(&news(&values, &ask), Analyzer::After);
    assert!(!is_empty(&heard, 0), "nothing else has sounded");
    ask.after = sine(1500.);
    heard.hear(&news(&values, &ask), Analyzer::After);
    assert!(is_empty(&heard, 0));
    assert!(!is_empty(&heard, 1));
}

#[test]
fn a_low_level_is_said_as_it_is() {
    assert_eq!(decibels(-40.04), "−40 dB");
    assert_eq!(decibels(-3.55), "−3.6 dB");
    assert_eq!(decibels(-0.01), "0 dB");
}

#[test]
fn a_playing_spectrum_falls_during_silence() {
    let mut ask = SoundAt {
        after: vec![0.; 4096],
        ..SoundAt::default()
    };
    let mut heard = Heard::default();
    let values = BTreeMap::new();
    let begin = Instant::now();
    let listen = |heard: &mut Heard, ask: &SoundAt, elapsed: Duration| {
        let mut news = news(&values, ask);
        news.now = begin + elapsed;
        news.song.is_playing = true;
        heard.hear(&news, Analyzer::After)
    };
    listen(&mut heard, &ask, Duration::ZERO);
    ask.after = sine(375.);
    assert!(listen(&mut heard, &ask, Duration::from_millis(40)));
    let peak = |heard: &Heard| {
        heard.levels().unwrap()[1]
            .iter()
            .copied()
            .fold(-72., f32::max)
    };
    let high = peak(&heard);
    ask.after.fill(0.);
    assert!(listen(&mut heard, &ask, Duration::from_millis(540)));
    assert!(heard.is_live());
    assert!((peak(&heard) - high + 12.).abs() < 0.01);
}

#[test]
fn an_absent_detector_has_no_level() {
    let mut heard = Heard::default();
    assert_eq!(heard.level(4), None);
    let mut bands = [(-120., 0.); 8];
    bands[5] = (-29., -3.6);
    let mut ask = SoundAt {
        bands: Some(bands),
        ..SoundAt::default()
    };
    let values = BTreeMap::new();
    let hear = |heard: &mut Heard, ask: &SoundAt| {
        let mut news = news(&values, ask);
        news.song.is_playing = true;
        heard.hear(&news, Analyzer::Off)
    };
    assert!(hear(&mut heard, &ask));
    assert_eq!(heard.level(4), None);
    assert_eq!(heard.level(5), Some(-29.));
    assert!(!hear(&mut heard, &ask));
    ask.bands = None;
    assert!(hear(&mut heard, &ask));
    assert_eq!(heard.level(5), None);
}

#[gpui::test]
fn an_eq_behind_another_window_still_gets_news(cx: &mut TestAppContext) {
    let (mut desk, _) = Desk::with(Instrument::Synth, cx);
    let insert =
        |desk: &mut Desk, effect| desk.rig.insert_effect(desk.track, effect, None).unwrap();
    let eq = insert(&mut desk, Effect::Eq);
    let gain = insert(&mut desk, Effect::Gain);
    let other = insert(&mut desk, Effect::Reverb);
    for (slot, family) in [
        (eq, &EQ),
        (gain, &dynamics::gain::GAIN),
        (other, &reverb::REVERB),
    ] {
        desk.open(slot, family, cx);
    }
    let empty =
        |desk: &Desk, cx: &TestAppContext| desk.own(eq, cx, |eq: &Eq| eq.heard.levels().is_none());
    assert!(empty(&desk, cx));
    desk.play();
    for _ in 0..8 {
        desk.frame(100, cx);
        if !empty(&desk, cx) {
            return;
        }
    }
    panic!("the EQ behind two windows never heard sound");
}

/// The number of each picture, as `pictures` gives them.
pub(super) const AFTER: usize = 1;
pub(super) const BEFORE: usize = 2;
pub(super) const THRESHOLD: usize = 7;

#[gpui::test]
fn the_spectra_and_type_list_scroll_with_the_eq(cx: &mut TestAppContext) {
    let (_, panel, cx) = open(cx);
    cx.simulate_resize(size(px(1120.), px(BELOW_TITLE_ROW + 420.)));
    paint(cx);
    click(cx, "knob-505");
    paint(cx);
    let live = cx.read(|cx| panel.read(cx).family.as_ref().unwrap().1.clone());
    let spectra = |cx: &VisualTestContext| {
        cx.read(|cx| [BEFORE, AFTER].map(|i| live.read(cx).kept.bounds(i).unwrap().origin))
    };
    let before = spectra(cx);
    let field = center(cx, "knob-505");
    let option = center(cx, "option-0");
    let at = center(cx, "point-5") + point(px(40.), px(48.));
    cx.simulate_event(ScrollEvent {
        position: at,
        delta: ScrollDelta::Pixels(point(px(0.), px(-24.))),
        ..Default::default()
    });
    paint(cx);
    let movement = center(cx, "knob-505") - field;
    assert!(movement.y < px(0.));
    assert_eq!(spectra(cx), before.map(|at| at + movement));
    assert_eq!(center(cx, "option-0"), option + movement);
}

#[gpui::test]
fn the_spectra_and_detector_can_change_without_a_new_curve(cx: &mut TestAppContext) {
    let (panels, panel, cx) = open(cx);
    let live = cx.read(|cx| panel.read(cx).family.as_ref().unwrap().1.clone());
    let mut before = [0; THRESHOLD + 1];
    // Which pictures were made since the last time.
    let mut made = |cx: &mut VisualTestContext| -> Vec<usize> {
        paint(cx);
        let kept = |n| cx.read(|cx| live.read(cx).kept.times_made(n));
        assert_eq!(kept(before.len()), 0);
        let now = std::array::from_fn(kept);
        let last = std::mem::replace(&mut before, now);
        (0..now.len()).filter(|&n| now[n] != last[n]).collect()
    };
    assert_eq!(made(cx).len(), THRESHOLD + 1);

    let values = [(BAND.frequency, 3_200.), (BAND.range, -6.), (601, 6_000.)];
    set(&panels, &values, cx);
    made(cx);
    // Nothing here is as loud as that, so the band hears the sound but does not follow it.
    let more = [&values[..], &[(BAND.threshold, -1.)]].concat();
    set(&panels, &more, cx);
    assert_eq!(made(cx), [THRESHOLD], "a Threshold moves no line");

    let values = cx.read(|cx| panel.read(cx).parameters.read(cx).values().clone());
    let mut bench = Bench::new(Effect::Eq, &values);
    let sound = |frame: i64| [(TAU * 440. * (frame % 48_000) as f32 / 48_000.).sin() / 4.; 2];
    let tell = |bench: &Bench, cx: &mut VisualTestContext| {
        panels.update(cx, |p, cx| bench.tell(|news| p.hear(SLOT, news, cx)));
    };
    // The device keeps its sound for a window only once somebody has asked for it.
    tell(&bench, cx);
    made(cx);
    bench.play(4_800, &sound, None);
    tell(&bench, cx);
    assert_eq!(made(cx), [AFTER, BEFORE, THRESHOLD]);
    let heard = cx.read(|cx| {
        let levels = panel.read(cx).own::<Eq>(cx).heard.levels();
        levels.is_some_and(|sides| sides.iter().all(|side| side.iter().any(|db| *db > -30.)))
    });
    assert!(heard, "both sides have sound");
    for hertz in 1..4 {
        let sound = move |frame: i64| sound(frame * (hertz + 1));
        bench.play(1_920, &sound, None);
        tell(&bench, cx);
        let made = made(cx);
        assert!(made.starts_with(&[AFTER, BEFORE]), "{made:?}");
        assert!(made.iter().all(|n| [AFTER, BEFORE, THRESHOLD].contains(n)));
    }
    for _ in 0..8 {
        bench.stand(1_600, &|_| [0.; 2]);
        tell(&bench, cx);
    }
    made(cx);
    for _ in 0..10 {
        bench.stand(1_600, &|_| [0.; 2]);
        tell(&bench, cx);
        assert_eq!(made(cx), [0; 0], "the song stands");
    }
}

pub(super) const POINTS: [&str; 8] = [
    "point-1", "point-2", "point-3", "point-4", "point-5", "point-6", "point-7", "point-8",
];

fn point_of(band: usize, cx: &mut VisualTestContext) -> Point<Pixels> {
    cx.debug_bounds(POINTS[band]).expect("a point").center()
}

#[gpui::test]
fn a_press_on_a_point_chooses_its_band_and_writes_nothing(cx: &mut TestAppContext) {
    let (panels, panel, cx) = open(cx);
    let mut events = cx.events(&panels);
    for band in [0, 7, 3] {
        let at = point_of(band, cx);
        click(cx, POINTS[band]);
        paint(cx);
        let open = cx.read(|cx| panel.read(cx).open);
        assert_eq!(chosen(open), BANDS[band]);
        assert_eq!(point_of(band, cx), at, "the chosen point stays");
    }
    assert!(events.try_recv().is_err());
}

#[gpui::test]
fn a_point_stands_where_its_numbers_say(cx: &mut TestAppContext) {
    let (panels, _, cx) = open(cx);
    set(&panels, &[(BAND.frequency, 1_000.)], cx);
    let first = point_of(4, cx);
    set(&panels, &[(BAND.frequency, 2_000.), (BAND.gain, 6.)], cx);
    let at = point_of(4, cx);
    // From 1 kHz an octave to the right, and 6 dB of the 12 up to the edge.
    let octave = 730. * 2_f32.log10() / 3.;
    let (right, up) = (f32::from(at.x - first.x), f32::from(first.y - at.y));
    assert!((right - octave).abs() <= 0.5, "{right}");
    assert!((up - 44.).abs() <= 0.5, "{up}");
}
