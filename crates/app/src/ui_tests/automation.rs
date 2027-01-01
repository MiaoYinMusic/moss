//! Editing automation in the tracks area.

use super::*;
use crate::commands;
use crate::menus::OpenMenu;
use crate::mixer::channel_strip::WIDTH;
use crate::presenters::wave_synth::change_label;
use crate::project_window::layout::Lower;
use crate::settings::MoveAutomation;
use crate::timeline::automation::{LANE_HEIGHT, Lane, control_text, course};
use crate::timeline::global_tracks::Selected;
use gpui::Focusable;
use moss_project_model::{Automated, Bend, ChangeId, Chord, Point as CurvePoint, Tap, UndoScope};
use moss_project_session::{AutomationMode, wave_synth};
use moss_ui_kit::words;

const BEAT: Ticks = TICKS_PER_QUARTER;
const FIRST: TrackId = TrackId::from_raw(1);
const VOLUME: Automated = Automated::Volume(FIRST);
const PAN: Automated = Automated::Pan(FIRST);

impl Rig<'_> {
    fn move_automation(&mut self, choice: MoveAutomation) {
        self.cx.update(|_, cx| {
            settings_window::change_settings(cx, |s| s.move_automation = choice).unwrap();
        });
    }

    fn saved_choice(&self) -> MoveAutomation {
        let (settings, _) = crate::settings::Settings::load(self.parts.folder()).unwrap();
        settings.move_automation
    }

    fn ride(&mut self) {
        self.add_points(PAN, &[(0, 0.), (BEAT, 1.), (2 * BEAT, 0.)]);
        let region = self.at(BEAT, 0);
        self.click(region);
    }

    fn pan_at(&mut self, tick: Ticks) -> f64 {
        self.project(|p| p.curve(PAN).unwrap().at(tick as f64))
    }

    fn asks(&mut self) -> bool {
        self.cx.debug_bounds("automation-yes").is_some()
    }

    pub(super) fn lanes(&self, row: usize) -> Vec<Lane> {
        self.cx.read(|cx| {
            let editor = self.document.read(cx).session().editor();
            let track = editor.project().tracks_in_order()[row].id;
            self.timeline.read(cx).automation_lanes(row, track, editor)
        })
    }

    pub(super) fn add_points(&mut self, of: Automated, points: &[(Ticks, f64)]) {
        self.document.update(self.cx, |w, cx| {
            w.edit(cx, |e| e.add_points(of, points)).unwrap();
        });
        self.cx.run_until_parked();
    }

    pub(super) fn points(&mut self, of: Automated) -> Vec<CurvePoint> {
        self.project(|p| p.points(of).to_vec())
    }

    fn ticks(&mut self, of: Automated) -> Vec<Ticks> {
        self.points(of).iter().map(|p| p.tick).collect()
    }

    pub(super) fn selected_ticks(&mut self, of: Automated) -> Vec<Ticks> {
        let points = self.points(of);
        self.timeline(|t| {
            points
                .iter()
                .filter(|p| t.automation.is_selected(of, p.id))
                .map(|p| p.tick)
                .collect()
        })
    }

    fn notice_text(&self) -> String {
        self.cx.read(|cx| {
            self.document
                .read(cx)
                .notices
                .banner()
                .expect("missing notice")
                .text
                .to_string()
        })
    }
    fn value(&self, of: Automated) -> f64 {
        self.cx
            .read(|cx| self.document.read(cx).session().value_of(of).unwrap())
    }

    fn history_len(&self) -> usize {
        self.cx
            .read(|cx| self.document.read(cx).session().editor().history().len())
    }

    pub(super) fn on_curve(&mut self, lane: Lane, tick: Ticks, value: f64) -> Point<Pixels> {
        point(self.at(tick, 0).x, lane.y_of(value))
    }

    fn title(&mut self, tick: Ticks, row: usize) -> Point<Pixels> {
        point(
            self.at(tick, row).x,
            self.timeline(|t| t.lane_bounds(row).top()) + px(10.),
        )
    }

    pub(super) fn lift(&mut self, at: Point<Pixels>) {
        self.cx
            .simulate_mouse_up(at, MouseButton::Left, Modifiers::default());
    }

    fn open_menu(&mut self, popup: Popup) {
        let at = point(px(490.), px(200.));
        self.cx.update(|window, cx| {
            self.shell
                .update(cx, |s, cx| s.open_menu(&OpenMenu { popup, at }, window, cx));
        });
        self.frames();
        assert_eq!(self.shell(|s| s.open_popup), Some(popup));
    }

    pub(super) fn labels(&mut self, popup: Popup) -> Vec<String> {
        let shell = self.shell.clone();
        self.cx
            .update(|window, cx| shell.update(cx, |shell, cx| shell.labels(popup, window, cx)))
    }

    pub(super) fn keys_in_menu(&mut self, popup: Popup) -> Vec<String> {
        let shell = self.shell.clone();
        self.cx
            .update(|window, cx| shell.update(cx, |shell, cx| shell.keys(popup, window, cx)))
    }

    pub(super) fn choose(&mut self, popup: Popup, label: &'static str) {
        self.open_menu(popup);
        self.click_widget(label);
    }

    fn triangle(&mut self, row: usize) {
        let at = self.header(row, 17., 63.);
        self.click(at);
    }

    /// Instead of the instrument that the first track has.
    pub(super) fn wave_synth(&mut self) -> moss_project_model::SlotId {
        // Its pages open at once.
        self.cx.update(|_, cx| cx.set_global(crate::widgets::Still));
        self.document.update(self.cx, |w, cx| {
            let insert = |s: &mut Session| {
                s.insert_instrument(FIRST, moss_project_session::Instrument::WaveSynth)
            };
            w.with_session(cx, insert).unwrap()
        })
    }

    pub(super) fn pan_lane(&mut self) -> Lane {
        self.press("a", false);
        self.choose(
            Popup::Parameters {
                track: FIRST,
                lane: 0,
            },
            "Pan",
        );
        let lane = self.lanes(0)[0];
        assert_eq!(lane.of, PAN);
        lane
    }
}

/// Runs a test again in a process for each language, because a process has only one. Returns
/// whether this is such a process.
pub(crate) fn in_each_language(test: &str, languages: &[&str]) -> bool {
    const CHILD: &str = "MOSS_TEST_LANGUAGE";
    if let Ok(language) = std::env::var(CHILD) {
        assert!(words::start(&language));
        return true;
    }
    for language in languages {
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([test, "--exact"])
            .env(CHILD, language)
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&child.stdout);
        assert!(
            child.status.success() && said.contains("1 passed"),
            "{language}: {said}"
        );
    }
    false
}

/// The same for a test of the window, named as in this folder.
pub(super) fn speaks(test: &str, languages: &[&str]) -> bool {
    in_each_language(&format!("ui_tests::{test}"), languages)
}

/// The same with the Wave Synth, which the other tests must not see.
pub(super) fn has_wave_synth(test: &str, languages: &[&str]) -> bool {
    let is_child = speaks(test, languages);
    if is_child {
        moss_project_session::offer_wave_synth();
    }
    is_child
}

fn close(a: f64, b: f64) {
    assert!((a - b).abs() < 0.0001, "{a} should be {b}");
}

/// The list has room for tables of later versions, which nobody can choose here.
#[gpui::test]
fn the_top_of_the_lane_is_the_last_table(cx: &mut TestAppContext) {
    if !has_wave_synth("automation::the_top_of_the_lane_is_the_last_table", &["en"]) {
        return;
    }
    let mut r = Rig::new(cx);
    let table = Automated::Knob(r.wave_synth(), 4101);
    r.press("a", false);
    r.timeline
        .update(r.cx, |t, cx| t.show_in_lane(FIRST, 0, table, cx));
    let lane = r.lanes(0)[0];
    assert_eq!(lane.of, table);
    let text = |r: &Rig, value| {
        (r.cx).read(|cx| control_text(r.document.read(cx).session(), table, value))
    };
    let x = r.at(BEAT, 0).x;
    r.double_click(point(x, lane.bounds.top() + px(5.)));
    // The first click has made a curve that changes nothing yet.
    let top = r.points(table)[1].value;
    assert_eq!(text(&r, top), "Grain");
    assert!(top < 0.5);
    // Down to the middle and to the bottom, over the whole height of the lane.
    let middle = lane.bounds.center().y;
    r.drag(point(x, lane.y_of(top)), point(x, middle));
    close(r.points(table)[1].value, top / 2.);
    r.drag(point(x, middle), point(x, lane.bounds.bottom() - px(5.)));
    assert_eq!(r.points(table)[1].value, 0.);
    assert_eq!(text(&r, 0.), "Basic Shapes");
}

/// Nobody has chosen another value for the tables that only a newer Moss knows. Points of
/// another knob stop at the last table that is known here.
#[gpui::test]
fn copied_points_keep_the_tables_of_a_newer_moss(cx: &mut TestAppContext) {
    if !has_wave_synth(
        "automation::copied_points_keep_the_tables_of_a_newer_moss",
        &["en"],
    ) {
        return;
    }
    let mut r = Rig::new(cx);
    let slot = r.wave_synth();
    let [table, cutoff] = [4101, 4202].map(|id| Automated::Knob(slot, id));
    let (far, last) = (100. / 127., 39. / 127.);
    let show = |r: &mut Rig, of| {
        (r.timeline).update(r.cx, |t, cx| t.show_in_lane(FIRST, 0, of, cx));
        r.lanes(0)[0]
    };
    r.edit(|e| e.set_knob_end(|_, _| 1.));
    r.add_points(table, &[(0, far), (4 * BEAT, far)]);
    r.edit(|e| e.set_knob_end(|_, id| if id == 4101 { 39. / 127. } else { 1. }));
    r.press("a", false);
    let lane = show(&mut r, table);
    let [first, second, between, free] =
        [0, 4, 2, 10].map(|beat| r.on_curve(lane, beat * BEAT, far));
    r.click(first);
    r.cx.simulate_click(second, Modifiers::shift());
    r.press("cmd-c", false);
    (r.cx).simulate_keystrokes(&crate::commands::pressed(". . . . cmd-v"));
    assert_eq!(r.ticks(table), [0, 4, 16, 20].map(|beat| beat * BEAT));
    r.modified_drag(first, free, Modifiers::alt());
    assert_eq!(r.points(table).len(), 5);
    // On the line, where a click makes a point that changes nothing.
    r.press("escape", false);
    r.click(between);
    let points = r.points(table);
    assert_eq!(points.len(), 6);
    assert!(points.iter().all(|it| it.value == far), "{points:?}");

    r.add_points(cutoff, &[(0, 1.)]);
    let lane = show(&mut r, cutoff);
    let top = r.on_curve(lane, 0, 1.);
    r.click(top);
    r.press("cmd-c", false);
    show(&mut r, table);
    (r.cx).simulate_keystrokes(&crate::commands::pressed(". . . . cmd-v"));
    let points = r.points(table);
    assert_eq!(points.len(), 7);
    close(points[6].value, last);
}

/// Five menus have as many items and as much room as Play Mode. A newer Moss may know a place
/// in one of them only.
#[gpui::test]
fn copied_points_keep_a_later_item_only_in_the_same_menu(cx: &mut TestAppContext) {
    if !has_wave_synth(
        "automation::copied_points_keep_a_later_item_only_in_the_same_menu",
        &["en"],
    ) {
        return;
    }
    let mut r = Rig::new(cx);
    let slot = r.wave_synth();
    let [lfo_1, lfo_2, play_mode] = [4404, 4504, 4002].map(|id| Automated::Knob(slot, id));
    let (later, last) = (7. / 15., 2. / 15.);
    r.edit(|e| e.set_knob_end(|_, _| 1.));
    r.add_points(lfo_1, &[(0, later)]);
    r.edit(|e| e.set_knob_end(|_, _| 2. / 15.));
    r.press("a", false);
    let show = |r: &mut Rig, of| {
        (r.timeline).update(r.cx, |t, cx| t.show_in_lane(FIRST, 0, of, cx));
        r.lanes(0)[0]
    };
    let lane = show(&mut r, lfo_1);
    let first = r.on_curve(lane, 0, later);
    r.click(first);
    r.press("cmd-c", false);
    for (to, value) in [(lfo_2, later), (play_mode, last)] {
        show(&mut r, to);
        r.press("cmd-v", false);
        let points = r.points(to);
        assert_eq!(points.len(), 1);
        close(points[0].value, value);
    }
}

/// Two of 128 places lie closer together than a drawn curve may be from the hand.
#[gpui::test]
fn the_pencil_keeps_each_table_that_the_hand_has_chosen(cx: &mut TestAppContext) {
    if !has_wave_synth(
        "automation::the_pencil_keeps_each_table_that_the_hand_has_chosen",
        &["en"],
    ) {
        return;
    }
    let mut r = Rig::new(cx);
    let table = Automated::Knob(r.wave_synth(), 4101);
    r.press("a", false);
    (r.timeline).update(r.cx, |t, cx| t.show_in_lane(FIRST, 0, table, cx));
    let lane = r.lanes(0)[0];
    r.click_widget("tool-pencil");
    // A hand does not hit the middle of an item. It stays on each for half a beat.
    let hand = [5.4, 5.7, 5.4, 6.3, 5.6, 5.4];
    let way = hand.iter().enumerate().flat_map(|(n, item)| {
        let start = n as Ticks * BEAT / 2;
        [start, start + BEAT / 2 - BEAT / 16].map(|tick| (tick, item / 127.))
    });
    let way: Vec<_> = way
        .map(|(tick, value)| r.on_curve(lane, tick, value))
        .collect();
    let none = Modifiers::default();
    (r.cx).simulate_mouse_down(way[0], MouseButton::Left, none);
    for to in &way[1..] {
        (r.cx).simulate_mouse_move(*to, MouseButton::Left, none);
    }
    r.lift(way[way.len() - 1]);
    let curve = r.project(|p| p.curve(table).unwrap().clone());
    let heard: Vec<_> = (0..hand.len() as Ticks)
        .map(|n| (curve.at((n * BEAT / 2 + BEAT / 5) as f64) * 127.).round())
        .collect();
    assert_eq!(heard, hand.map(f64::round));
    // Two points hold an item, and more say nothing.
    assert!(r.points(table).len() <= 2 * hand.len() + 2);
}

#[gpui::test]
fn an_amount_has_a_name_everywhere(cx: &mut TestAppContext) {
    if !has_wave_synth(
        "automation::an_amount_has_a_name_everywhere",
        &["en", "zh-Hans"],
    ) {
        return;
    }
    let is_english = words::is_english();
    let either = |english: &'static str, chinese| if is_english { english } else { chinese };
    let mut r = Rig::new(cx);
    let slot = r.wave_synth();
    // LFO 1 and Macro 2 move the cutoff, and an amount for LFO 2 has only a curve.
    let cutoff = wave_synth::TARGETS.iter().position(|id| *id == 4202);
    let amount = |source| wave_synth::pair(source, cutoff.unwrap(), wave_synth::Part::Amount);
    let [lfo, second, wobble] = [3, 4, 8].map(|source| Automated::Knob(slot, amount(source)));
    r.edit(|e| wave_synth::assign(e, slot, (3, cutoff.unwrap()), 40., None, None).unwrap());
    r.edit(|e| wave_synth::assign(e, slot, (8, cutoff.unwrap()), 40., None, None).unwrap());
    r.edit(|e| e.name_macro(slot, 1, "Up to Eleven").unwrap());
    r.add_points(second, &[(BEAT, 0.7)]);
    // An agent can move this one. It has the name that it has in the menu and in the Matrix.
    let both = wave_synth::pair(3, cutoff.unwrap(), wave_synth::Part::BothWays);
    let both = Automated::Knob(slot, both);
    r.add_points(both, &[(BEAT, 1.)]);

    r.press("a", false);
    let (track, lane) = (FIRST, 0);
    let items = r.labels(Popup::Knobs { track, lane, slot });
    let items: Vec<_> = items.iter().map(|it| it.trim_end_matches(" ●")).collect();
    let names = [
        either("LFO 1 to Filter Cutoff", "LFO 1 到滤音器 截频"),
        either("LFO 2 to Filter Cutoff", "LFO 2 到滤音器 截频"),
        either(
            "Up to Eleven to Filter Cutoff",
            "Up to Eleven 到滤音器 截频",
        ),
        "Up to Eleven",
        either("Macro 1", "宏 1"),
        either("LFO 1 Point 3 Level", "LFO 1 点 3 电平"),
        either("LFO 1 Point 3 Curve", "LFO 1 点 3 曲线"),
        either("Osc A Table", "振荡器 A 波表"),
        // Names of effects are English, as everywhere in Moss.
        either("Reverb Mix", "Reverb 混合"),
        either("Compressor Ratio", "Compressor 比率"),
    ];
    for name in names {
        assert!(items.contains(&name), "{name}");
    }
    assert!(!items.contains(&either("Macro 2", "宏 2")));
    let both_ways = either(
        "LFO 1 to Filter Cutoff Both Ways",
        "LFO 1 到滤音器 截频 双向",
    );
    let amounts = [lfo, second, wobble].into_iter().zip(names);
    for (of, name) in amounts.chain([(both, both_ways)]) {
        r.timeline
            .update(r.cx, |t, cx| t.show_in_lane(track, lane, of, cx));
        let said = r.timeline(|t| t.automation.name_of(of).0.to_owned());
        assert_eq!(said, name);
    }

    // The two points, the name and the second source.
    for _ in 0..4 {
        r.press("cmd-z", false);
    }
    let said = r.cx.read(|cx| {
        let history = r.document.read(cx).session().history();
        let labels = history.iter().map(|entry| change_label(&entry.label));
        labels.collect::<Vec<_>>()
    });
    let blocked = |label: &str| moss_project_model::EditError::UndoBlocked {
        label: label.into(),
        who: "Ben".into(),
        what: "has changed the plug-in “Wave Synth” since".into(),
        blocking: None,
    };
    for (label, notice) in [
        (
            "Undo Assign LFO 1 to Filter Cutoff",
            "无法执行“撤销‘分配 LFO 1 到滤音器 截频’”：Ben 后来更改了插件“Wave Synth”。",
        ),
        (
            "Undo Remove Wobble to Reverb Mix",
            "无法执行“撤销‘移除 Wobble 到 Reverb 混合’”：Ben 后来更改了插件“Wave Synth”。",
        ),
    ] {
        let english = moss_project_session::SessionError::from(blocked(label)).to_string();
        r.document
            .update(r.cx, |w, cx| w.complain(blocked(label), cx));
        assert_eq!(r.notice_text(), if is_english { &*english } else { notice });
    }
    for label in [
        either("Assign LFO 1 to Filter Cutoff", "分配 LFO 1 到滤音器 截频"),
        either(
            "Undo Assign Macro 2 to Filter Cutoff",
            "撤销“分配宏 2 到滤音器 截频”",
        ),
        either("Undo Name Macro", "撤销“给宏命名”"),
    ] {
        assert!(said.iter().any(|it| it == label), "{label} in {said:?}");
    }
}

#[gpui::test]
fn a_drag_waits_for_one_answer_and_undo_puts_both_back(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.ride();
    let before = r.points(PAN);
    let (from, to) = (r.at(BEAT, 0), r.at(3 * BEAT, 0));
    r.drag(from, to);
    assert!(r.asks());
    assert!(r.timeline(|t| t.preview.is_empty()));
    assert_eq!(r.clip(MIDI), (FIRST, 0));
    assert_eq!(r.points(PAN), before);
    r.press("enter", false);
    assert!(!r.asks());
    assert_eq!(r.clip(MIDI), (FIRST, 2 * BEAT));
    close(r.pan_at(BEAT), 0.);
    close(r.pan_at(3 * BEAT), 1.);
    r.press("cmd-z", false);
    assert_eq!(r.clip(MIDI), (FIRST, 0));
    assert_eq!(r.points(PAN), before);

    r.drag(from, to);
    r.click_widget("cancel-track");
    assert_eq!(r.clip(MIDI), (FIRST, 0));
    assert_eq!(r.points(PAN), before);
    r.drag(from, to);
    r.click_widget("automation-no");
    assert_eq!(r.clip(MIDI), (FIRST, 2 * BEAT));
    assert_eq!(r.points(PAN), before);
}

#[gpui::test]
fn nothing_to_move_or_a_choice_already_made_needs_no_question(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let (from, to) = (r.at(BEAT, 0), r.at(3 * BEAT, 0));
    for flat in [false, true] {
        if flat {
            r.add_points(VOLUME, &[(BEAT, -6.)]);
        }
        r.drag(from, to);
        assert!(!r.asks());
        assert_eq!(r.clip(MIDI).1, 2 * BEAT);
        r.press("cmd-z", false);
    }
    r.ride();
    for (setting, pan) in [(MoveAutomation::Never, 0.), (MoveAutomation::Always, 1.)] {
        r.move_automation(setting);
        r.drag(from, to);
        assert!(!r.asks());
        assert_eq!(r.clip(MIDI).1, 2 * BEAT);
        close(r.pan_at(3 * BEAT), pan);
        r.press("cmd-z", false);
    }
}

#[gpui::test]
fn only_an_answer_is_remembered(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.ride();
    let (from, to) = (r.at(BEAT, 0), r.at(3 * BEAT, 0));
    r.drag(from, to);
    r.click_widget("automation-remember");
    r.press("escape", false);
    assert_eq!(r.clip(MIDI).1, 0);
    assert_eq!(r.saved_choice(), MoveAutomation::Ask);
    for (answer, setting) in [
        ("automation-no", MoveAutomation::Never),
        ("automation-yes", MoveAutomation::Always),
    ] {
        r.drag(from, to);
        r.click_widget("automation-remember");
        r.click_widget(answer);
        assert_eq!(r.saved_choice(), setting);
        r.press("cmd-z", false);
        r.drag(from, to);
        assert!(!r.asks());
        assert_eq!(r.clip(MIDI).1, 2 * BEAT);
        r.press("cmd-z", false);
        r.move_automation(MoveAutomation::Ask);
    }
}

#[gpui::test]
fn cut_asks_once_and_each_paste_has_its_own_undo(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.ride();
    let length = r.project(|p| p.clip(MIDI).unwrap().length);
    r.press("cmd-x", false);
    assert!(r.asks());
    assert_eq!(r.clip(MIDI).1, 0);
    close(r.pan_at(BEAT), 1.);
    r.click_widget("automation-yes");
    assert!(r.project(|p| p.clip(MIDI).is_none()));
    close(r.pan_at(BEAT), 0.);
    r.press(".", false);
    let mut copies = Vec::new();
    for start in [BAR, BAR + length] {
        r.press("cmd-v", false);
        assert!(!r.asks());
        let copy = r.selected()[0];
        assert_eq!(r.clip(copy), (FIRST, start));
        close(r.pan_at(start + BEAT), 1.);
        close(r.playhead(), (start + length) as f64);
        copies.push((copy, start));
    }
    for (copy, start) in copies.into_iter().rev() {
        r.press("cmd-z", false);
        assert!(r.project(|p| p.clip(copy).is_none()));
        close(r.pan_at(start + BEAT), 0.);
        close(r.playhead(), start as f64);
    }
    r.press("cmd-z", false);
    assert_eq!(r.clip(MIDI).1, 0);
    close(r.pan_at(BEAT), 1.);
}

#[gpui::test]
fn only_a_new_escape_cancels_the_automation_question(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.ride();
    let (from, to) = (r.at(BEAT, 0), r.at(3 * BEAT, 0));
    r.drag(from, to);
    assert!(r.asks());
    for is_held in [true, true, false] {
        r.press("escape", is_held);
        r.frames();
        assert_eq!(r.asks(), is_held);
        assert_eq!(r.clip(MIDI), (FIRST, 0));
    }
}

#[gpui::test]
fn copy_keeps_the_ride_and_paste_asks_even_if_the_setting_changed(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.ride();
    let end = r.project(|p| p.clip(MIDI).unwrap().end());
    r.move_automation(MoveAutomation::Never);
    r.press("cmd-c", false);
    assert!(!r.asks());
    r.document.update(r.cx, |w, cx| {
        w.edit(cx, |e| e.delete_automation(&[PAN])).unwrap();
    });
    r.move_automation(MoveAutomation::Ask);
    r.press("cmd-v", false);
    assert!(r.asks());
    close(r.playhead(), 0.);
    assert_eq!(r.selected(), [MIDI]);
    r.click_widget("automation-yes");
    assert_eq!(r.clip(r.selected()[0]).1, end);
    close(r.pan_at(end + BEAT), 1.);
    close(r.pan_at(BEAT), 0.);
}

#[gpui::test]
fn paste_asks_again_if_the_original_moves_into_its_place(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.ride();
    let length = r.project(|p| p.clip(MIDI).unwrap().length);
    let at = length + BAR;
    r.press("cmd-c", false);
    r.timeline.update(r.cx, |t, cx| t.go_to(at, cx));
    r.press("cmd-v", false);
    assert!(r.asks());

    r.document.update(r.cx, |w, cx| {
        let target = ClipTarget {
            clip: MIDI,
            track: FIRST,
            start: at,
        };
        w.edit(cx, |e| e.move_clips(&[target])).unwrap();
    });
    r.add_points(PAN, &[(at, 0.), (at + BEAT, -1.), (at + 2 * BEAT, 0.)]);
    // The song may play on until somebody answers.
    r.timeline.update(r.cx, |t, cx| t.go_to(at + 20 * BAR, cx));
    let before = r.history_len();
    r.click_widget("automation-remember");
    r.click_widget("automation-yes");
    assert!(r.asks());
    assert_eq!(r.history_len(), before);
    assert_eq!(r.saved_choice(), MoveAutomation::Ask);
    r.click_widget("automation-yes");
    assert_eq!(r.clip(MIDI), (FIRST, at));
    assert_eq!(r.clip(r.selected()[0]), (FIRST, at + length));
    close(r.pan_at(at + BEAT), -1.);
    close(r.pan_at(at + length + BEAT), 1.);
    close(r.playhead(), (at + 2 * length) as f64);
}

#[gpui::test]
fn a_waiting_paste_keeps_its_tracks_if_another_one_comes_between(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let add_track = |r: &mut Rig| {
        r.document.update(r.cx, |w, cx| {
            w.edit(cx, |e| e.add_track(TrackKind::Instrument, "", Some(FIRST)))
                .unwrap()
        })
    };
    let below = add_track(&mut r);
    let second = r.document.update(r.cx, |w, cx| {
        w.edit(cx, |e| e.add_midi_clip(below, 0, BAR, "Low"))
            .unwrap()
    });
    r.ride();
    r.document
        .update(r.cx, |w, cx| w.select(Some(FIRST), vec![MIDI, second], cx));
    let at = r.project(|p| p.clip(MIDI).unwrap().length) + BAR;
    r.press("cmd-c", false);
    r.timeline.update(r.cx, |t, cx| t.go_to(at, cx));
    r.press("cmd-v", false);
    assert!(r.asks());

    let between = add_track(&mut r);
    r.document.update(r.cx, |w, cx| {
        let targets = [(MIDI, FIRST), (second, below)].map(|(clip, track)| ClipTarget {
            clip,
            track,
            start: at,
        });
        w.edit(cx, |e| e.move_clips(&targets)).unwrap();
    });
    r.click_widget("automation-yes");
    assert!(r.asks());
    r.click_widget("automation-yes");
    let tracks: Vec<_> = r.selected().into_iter().map(|id| r.clip(id).0).collect();
    assert_eq!(tracks, [FIRST, below]);
    r.project(|p| assert_eq!(p.clips_on(between).count(), 0));
}

#[gpui::test]
fn a_failed_paste_does_not_remember_the_answer(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.ride();
    // Notes cannot be pasted on the audio track below.
    r.cx.simulate_keystrokes(&crate::commands::pressed("cmd-c down cmd-v"));
    r.click_widget("automation-remember");
    r.click_widget("automation-yes");
    assert!(r.cx.debug_bounds("notice").is_some());
    assert_eq!(r.project(|p| p.clips().len()), 40);
    assert_eq!(r.saved_choice(), MoveAutomation::Ask);
}

#[gpui::test]
fn a_deletion_while_the_question_is_open_explains_why_it_closed(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.ride();
    r.press("cmd-x", false);
    r.click_widget("automation-remember");
    r.document.update(r.cx, |w, cx| {
        w.edit(cx, |e| e.delete_clips(&[MIDI])).unwrap();
    });
    r.frames();
    assert!(!r.asks());
    assert_eq!(r.notice_text(), "This region has been deleted.");
    close(r.pan_at(BEAT), 1.);
    assert_eq!(r.saved_choice(), MoveAutomation::Ask);

    r.press("cmd-z", false);
    let region = r.at(BEAT, 0);
    r.click(region);
    r.cx.simulate_keystrokes(&crate::commands::pressed("cmd-c down cmd-v"));
    assert!(r.asks());
    let track = r.clip(DRUMS).0;
    r.document.update(r.cx, |w, cx| {
        w.edit(cx, |e| e.delete_tracks(&[track])).unwrap();
    });
    r.frames();
    assert!(!r.asks());
    assert_eq!(r.notice_text(), "This track has been deleted.");
}

/// Enter chooses Cut in the menus of the window, stays down and repeats.
#[cfg(target_os = "linux")]
#[gpui::test]
fn a_key_for_the_menus_does_not_answer_the_question(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.cx.update(|_, cx| {
        let menus = crate::commands::app_menus(&[], &[], &[], None, Default::default());
        cx.set_menus(menus);
    });
    r.ride();
    // File, Edit: Undo, Undo History, Cut.
    r.cx.simulate_keystrokes("f10 right down down enter");
    assert!(r.asks());
    r.cx.simulate_keystrokes("enter enter");
    assert!(r.asks());
    r.cx.simulate_keystrokes("f10 escape");
    assert!(r.asks());
    r.cx.simulate_keystrokes("enter");
    assert!(!r.asks());
}

#[gpui::test]
fn declining_at_cut_leaves_the_ride_out_of_every_paste(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.ride();
    r.press("cmd-x", false);
    r.click_widget("automation-no");
    close(r.pan_at(BEAT), 1.);
    r.cx.simulate_keystrokes(&crate::commands::pressed(". cmd-v"));
    assert!(!r.asks());
    assert_eq!(r.clip(r.selected()[0]).1, BAR);
    close(r.pan_at(BAR + BEAT), 0.);
}

#[gpui::test]
fn answering_repeat_keeps_focus_in_the_audio_editor(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let track = r.clip(DRUMS).0;
    r.add_points(
        Automated::Pan(track),
        &[(0, 0.), (BEAT, 1.), (2 * BEAT, 0.)],
    );
    let region = r.at(BEAT, 1);
    r.click(region);
    r.press("e", false);
    let audio = r.cx.read(|cx| r.shell.read(cx).audio.focus_handle(cx));
    assert!(r.cx.update(|window, _| audio.is_focused(window)));
    let before = r.project(|p| p.clips().len());
    for answer in [
        "cancel-track",
        "escape",
        "outside",
        "automation-yes",
        "automation-no",
    ] {
        r.press("cmd-r", false);
        assert!(r.asks());
        match answer {
            "escape" => r.press("escape", false),
            "outside" => r.click(region),
            _ => r.click_widget(answer),
        }
        assert!(!r.asks());
        assert!(
            r.cx.update(|window, _| audio.is_focused(window)),
            "{answer}"
        );
    }
    assert_eq!(r.project(|p| p.clips().len()), before + 2);
}

#[gpui::test]
fn repeat_nudge_and_move_to_playhead_wait_even_if_a_key_is_held(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.ride();
    r.press(".", false);
    let end = r.project(|p| p.clip(MIDI).unwrap().end());
    let both = end.max(r.project(|p| p.clip(DRUMS).unwrap().end()));
    for (key, ids, start, label) in [
        ("cmd-r", vec![MIDI], end, "Copy Region"),
        (";", vec![MIDI], BAR, "Move Region"),
        ("alt-right", vec![MIDI], BEAT, "Move Region"),
        ("cmd-r", vec![MIDI, DRUMS], both, "Copy 2 Regions"),
        (";", vec![MIDI, DRUMS], BAR, "Move 2 Regions"),
        ("alt-right", vec![MIDI, DRUMS], BEAT, "Move 2 Regions"),
    ] {
        r.document
            .update(r.cx, |w, cx| w.select(Some(FIRST), ids.clone(), cx));
        r.frames();
        r.press(key, false);
        assert!(r.asks(), "{key}");
        r.click_widget("automation-remember");
        r.press("alt-right", true);
        r.press("backspace", false);
        r.press("alt-enter", false);
        assert_eq!(r.clip(MIDI).1, 0);
        r.press("enter", false);
        assert!(!r.asks());
        assert_eq!(r.saved_choice(), MoveAutomation::Always);
        r.cx.read(|cx| {
            let editor = r.document.read(cx).session().editor();
            assert_eq!(editor.undo_label(UndoScope::Edits), Some(label));
        });
        let placed = r.selected();
        assert_eq!(placed.len(), ids.len());
        for (id, original) in placed.into_iter().zip(ids) {
            assert_eq!(r.clip(id).1, start);
            if key == "cmd-r" {
                assert_eq!(r.clip(original).1, 0);
            } else {
                assert_eq!(id, original);
            }
        }
        close(r.pan_at(start + BEAT), 1.);
        r.press("cmd-z", false);
        r.move_automation(MoveAutomation::Ask);
    }
}

#[gpui::test]
fn option_drag_copies_the_ride_and_leaves_the_original(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.ride();
    let source = r.project(|p| p.clip(MIDI).unwrap().source);
    let (from, to) = (r.at(BEAT, 0), r.at(3 * BEAT, 0));
    for shift in [false, true] {
        r.modified_drag(
            from,
            to,
            Modifiers {
                shift,
                ..Modifiers::alt()
            },
        );
        r.click_widget("automation-yes");
        assert_eq!(r.clip(MIDI).1, 0);
        let copy = r.selected()[0];
        assert_eq!(r.clip(copy).1, 2 * BEAT);
        assert_eq!(r.project(|p| p.clip(copy).unwrap().source == source), shift);
        close(r.pan_at(BEAT), 1.);
        close(r.pan_at(3 * BEAT), 1.);
        r.press("cmd-z", false);
    }
}

#[gpui::test]
fn a_send_that_cannot_go_along_is_named_even_if_it_is_the_only_lane(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let drums = r.clip(DRUMS).0;
    for (bus, names, pronoun) in [
        ("Room", "Send to Room", "it"),
        ("Hall", "Send to Room and Send to Hall", "them"),
    ] {
        let send = r.document.update(r.cx, |w, cx| {
            w.edit(cx, |e| e.add_send_to_new_bus(drums, bus)).unwrap().0
        });
        r.add_points(Automated::Level(send), &[(0, -12.), (BEAT, -3.)]);
        let (from, to) = (r.at(BEAT, 1), r.at(3 * BEAT, 3));
        r.drag(from, to);
        assert!(!r.asks());
        assert_eq!(r.clip(DRUMS).1, 2 * BEAT);
        assert_eq!(
            r.notice_text(),
            format!(
                "{names} did not go along. Guitar has no matching control that can take {pronoun}."
            )
        );
        r.press("cmd-z", false);
    }
}

#[gpui::test]
fn the_lane_menu_and_settings_window_share_one_choice(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.press("a", false);
    let menu = Popup::Curve {
        track: FIRST,
        of: VOLUME,
        at: BEAT,
    };
    assert!(
        r.labels(menu)
            .contains(&"Move Track Automation with Regions".to_owned())
    );
    r.choose(menu, "Always");
    assert_eq!(r.saved_choice(), MoveAutomation::Always);
    r.cx.simulate_keystrokes(&crate::commands::pressed("cmd-,"));
    let settings =
        r.cx.windows()
            .into_iter()
            .find(|w| w.downcast::<SettingsWindow>().is_some())
            .unwrap();
    let cx = &mut r.cx.cx;
    let mut view = VisualTestContext::from_window(settings, cx);
    let tab = view.debug_bounds("Automation").unwrap().center();
    view.simulate_click(tab, Modifiers::default());
    assert!(view.debug_bounds("move-automation-Always").is_some());
}

#[gpui::test]
fn automation_can_be_shown_three_ways_and_a_still_types(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    assert!(r.lanes(0).is_empty());
    r.press("a", false);
    let tracks = r.project(|p| p.tracks_in_order().iter().map(|t| t.id).collect::<Vec<_>>());
    for (row, track) in tracks.into_iter().enumerate() {
        assert_eq!(r.lanes(row)[0].of, Automated::Volume(track));
    }
    let button = r.timeline(|t| point(t.areas.headers.left() + px(86.), t.areas.seek.top()));
    r.click(button);
    assert!(r.lanes(0).is_empty());
    r.click_widget("menu-view");
    r.click_widget("Show/Hide Automation");
    assert_eq!(r.lanes(0).len(), 1);
    r.edit_tempo();
    r.cx.simulate_input("a");
    assert_eq!(r.typed(), "a");
    assert_eq!(r.lanes(0).len(), 1);
}

#[gpui::test]
fn a_region_moves_only_by_its_title_and_leaves_the_curve_behind(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.press("a", false);
    let (track, start) = r.clip(DRUMS);
    let (from, to) = (r.at(BEAT, 1), r.at(3 * BEAT, 1));
    r.drag(from, to);
    assert_eq!(r.clip(DRUMS), (track, start));
    // The narrow gap below the paint is still below the title.
    let bottom = r.timeline(|t| t.lane_bounds(1).bottom()) - px(1.);
    r.drag(point(from.x, bottom), point(to.x, bottom));
    assert_eq!(r.clip(DRUMS), (track, start));
    let of = Automated::Volume(track);
    let fixed = r.value(of);
    r.click(from);
    assert_eq!(r.ticks(of), [0]);
    assert_eq!(r.value(of), fixed);
    assert_eq!(r.points(of)[0].value, fixed);
    let (from, to) = (r.title(BEAT, 1), r.title(3 * BEAT, 1));
    r.drag(from, to);
    assert_eq!(r.clip(DRUMS), (track, start + 2 * BEAT));
    assert_eq!(r.ticks(of), [0]);
}

#[gpui::test]
fn double_click_on_a_line_keeps_the_point_created_by_the_first_click(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.press("a", false);
    r.add_points(VOLUME, &[(0, -6.)]);
    let at = r.on_curve(r.lanes(0)[0], 2 * BEAT, -6.);
    r.double_click(at);
    assert_eq!(r.ticks(VOLUME), [0, 2 * BEAT]);
    r.double_click(at);
    assert_eq!(r.ticks(VOLUME), [0]);
    r.press("cmd-z", false);
    assert_eq!(r.ticks(VOLUME), [0, 2 * BEAT]);
    r.press("cmd-z", false);
    assert_eq!(r.ticks(VOLUME), [0]);
}

#[gpui::test]
fn double_click_sets_a_value_and_a_line_click_keeps_the_slope(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.press("a", false);
    let lane = r.lanes(0)[0];
    let at = r.on_curve(lane, 6 * BEAT + 10 * T, -24.);
    r.double_click(at);
    assert_eq!(r.ticks(VOLUME), [0, 6 * BEAT]);
    close(r.points(VOLUME)[1].value, -24.);
    let curve = r.project(|p| p.curve(VOLUME).unwrap().clone());
    let tick = 2 * BEAT + 20 * T;
    let middle = r.on_curve(lane, tick, curve.at(tick as f64));
    r.click(middle);
    assert_eq!(r.selected_ticks(VOLUME), [2 * BEAT]);
    for tick in [BEAT, 2 * BEAT, 3 * BEAT] {
        close(
            r.project(|p| p.curve(VOLUME).unwrap().at(tick as f64)),
            curve.at(tick as f64),
        );
    }
    r.press("cmd-z", false);
    let to = r.on_curve(lane, 3 * BEAT, -35.);
    r.drag(middle, to);
    assert_eq!(r.ticks(VOLUME), [0, 3 * BEAT, 6 * BEAT]);
    assert!(r.points(VOLUME)[1].value < -30.);
    r.press("cmd-z", false);
    assert_eq!(r.ticks(VOLUME), [0, 6 * BEAT]);
    // The second click does not take away what the first one has made.
    let before = r.history_len();
    r.double_click(middle);
    assert_eq!(r.ticks(VOLUME), [0, 2 * BEAT, 6 * BEAT]);
    assert_eq!(r.history_len(), before + 1);
    let value = r.points(VOLUME)[1].value;
    let point = r.on_curve(lane, 2 * BEAT, value);
    r.double_click(point);
    assert_eq!(r.ticks(VOLUME), [0, 6 * BEAT]);
}

#[cfg(not(target_os = "macos"))]
#[gpui::test]
fn ctrl_click_toggles_a_point_without_changing_other_points(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let lane = r.pan_lane();
    r.add_points(PAN, &[(BEAT, 0.), (2 * BEAT, 0.)]);
    let a = r.on_curve(lane, BEAT, 0.);
    let b = r.on_curve(lane, 2 * BEAT, 0.);
    r.click(a);
    r.cx.simulate_click(b, Modifiers::control());
    assert_eq!(r.selected_ticks(PAN), [BEAT, 2 * BEAT]);
    assert_eq!(r.shell(|s| s.open_popup), None);
    r.cx.simulate_click(b, Modifiers::control());
    assert_eq!(r.selected_ticks(PAN), [BEAT]);
    // Twice in quick succession selects it and takes it out again. It is no double-click.
    r.cx.simulate_click(b, Modifiers::control());
    r.second_click_with(b, Modifiers::control());
    assert_eq!(r.ticks(PAN), [BEAT, 2 * BEAT]);
    assert_eq!(r.selected_ticks(PAN), [BEAT]);
    r.right_click(b);
    assert!(r.shell(|s| s.open_popup).is_some());
}

/// The Menu key does not know that of a point yet, and that of the track would be the wrong one.
#[cfg(not(target_os = "macos"))]
#[gpui::test]
fn the_menu_key_does_not_open_the_menu_of_the_track_for_a_point(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let lane = r.pan_lane();
    r.add_points(PAN, &[(BEAT, 0.)]);
    let point = r.on_curve(lane, BEAT, 0.);
    r.click(point);
    assert_eq!(r.selected_ticks(PAN), [BEAT]);
    r.press("menu", false);
    r.frames();
    assert_eq!(r.shell(|s| s.open_popup), None);
}

#[cfg(not(target_os = "macos"))]
#[gpui::test]
fn ctrl_dragging_a_range_keeps_the_points_already_selected(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let lane = r.pan_lane();
    r.add_points(PAN, &[(BEAT, -0.25), (2 * BEAT, 0.25), (4 * BEAT, 0.5)]);
    let a = r.on_curve(lane, BEAT, -0.25);
    let from = r.on_curve(lane, 5 * BEAT, -0.9);
    let to = r.on_curve(lane, 3 * BEAT, -0.9);
    r.click(a);
    r.modified_drag(from, to, Modifiers::control());
    assert_eq!(r.selected_ticks(PAN), [BEAT, 4 * BEAT]);
    assert_eq!(r.shell(|s| s.open_popup), None);
}

#[gpui::test]
fn shift_toggles_points_and_option_selects_the_tail(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let lane = r.pan_lane();
    r.add_points(PAN, &[(BEAT, 0.), (2 * BEAT, 0.), (3 * BEAT, 0.)]);
    let a = r.on_curve(lane, BEAT, 0.);
    let b = r.on_curve(lane, 2 * BEAT, 0.);
    r.click(a);
    assert_eq!(r.selected_ticks(PAN), [BEAT]);
    r.cx.simulate_click(b, Modifiers::shift());
    assert_eq!(r.selected_ticks(PAN), [BEAT, 2 * BEAT]);
    r.cx.simulate_click(a, Modifiers::shift());
    assert_eq!(r.selected_ticks(PAN), [2 * BEAT]);
    r.cx.simulate_click(b, Modifiers::alt());
    assert_eq!(r.selected_ticks(PAN), [2 * BEAT, 3 * BEAT]);
    r.press("backspace", false);
    assert_eq!(r.ticks(PAN), [BEAT]);
    r.double_click(a);
    assert!(r.points(PAN).is_empty());
}

#[gpui::test]
fn an_automation_point_can_finish_a_pixel_from_its_start(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let lane = r.pan_lane();
    let tick = BEAT + 3;
    r.add_points(PAN, &[(tick, -0.5)]);
    let old = r.points(PAN)[0];
    let from = r.on_curve(lane, tick, old.value);
    let scale = r.view().ticks_per_px();
    let none = Modifiers::default();
    let free = Modifiers {
        control: true,
        shift: true,
        ..none
    };
    for (snap_on, modifiers, moves_freely) in [
        (true, none, false),
        (true, free, true),
        (false, none, true),
        (false, Modifiers::control(), false),
    ] {
        if !snap_on && modifiers == none {
            r.press("cmd-g", false);
            r.frames();
        }
        for (first_x, first_y, last, went_aside) in [
            (10., 0., 1., true),
            (10., 0., -2., true),
            (-10., 0., 3., true),
            (10., 0., 0., false),
            (3., 0., 3., false),
            (2., -12., 2., false),
        ] {
            let to = from + point(px(last), px(0.));
            let history = r.history_len();
            r.drag_moves(from, from + point(px(first_x), px(first_y)), modifiers);
            r.cx.simulate_mouse_move(to, MouseButton::Left, modifiers);
            let shown = r.shown(lane);
            r.lift(to);
            assert_eq!(r.points(PAN), shown);
            if moves_freely && went_aside {
                let wanted = tick as f64 + f64::from(last) * scale;
                assert!((shown[0].tick as f64 - wanted).abs() <= T as f64);
                assert_eq!(shown[0].id, old.id);
                assert_eq!(shown[0].value, old.value);
                r.press("cmd-z", false);
                assert_eq!(r.points(PAN), [old]);
            } else {
                assert_eq!(shown, [old]);
                assert_eq!(r.history_len(), history);
            }
        }
    }
}

#[gpui::test]
fn a_one_pixel_adjustment_can_move_away_from_a_nearby_point(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let lane = r.pan_lane();
    r.press("cmd-g", false);
    r.frames();
    let tick = 2 * BEAT;
    let scale = r.view().ticks_per_px();
    let near = tick - (4. * scale) as Ticks;
    r.add_points(PAN, &[(near, 0.5), (tick, -0.5)]);
    let before = r.points(PAN);
    let from = r.on_curve(lane, tick, -0.5);
    let to = from + point(px(1.), px(0.));
    let none = Modifiers::default();
    r.drag_moves(from, from + point(px(10.), px(0.)), none);
    r.cx.simulate_mouse_move(to, MouseButton::Left, none);
    let shown = r.shown(lane);
    r.lift(to);

    assert_eq!(shown.len(), 2);
    let wanted = tick as f64 + scale;
    assert!((shown[1].tick as f64 - wanted).abs() <= T as f64);
    assert_eq!(shown[0], before[0]);
    assert_eq!(shown[1].id, before[1].id);
    assert_eq!(r.points(PAN), shown);
    r.press("cmd-z", false);
    assert_eq!(r.points(PAN), before);
    r.press("cmd-shift-z", false);
    assert_eq!(r.points(PAN), shown);
}

#[gpui::test]
fn a_new_automation_point_can_finish_a_pixel_from_its_start(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let lane = r.pan_lane();
    r.press("cmd-g", false);
    r.frames();
    r.add_points(PAN, &[(BEAT, -0.5), (3 * BEAT, -0.5)]);
    let from = r.on_curve(lane, 2 * BEAT, -0.5);
    let to = from + point(px(1.), px(0.));
    let none = Modifiers::default();
    r.drag_moves(from, from + point(px(10.), px(0.)), none);
    r.cx.simulate_mouse_move(to, MouseButton::Left, none);
    let shown = r.shown(lane);
    r.lift(to);
    assert_eq!(r.ticks(PAN), [BEAT, shown[1].tick, 3 * BEAT]);
    let wanted = (2 * BEAT) as f64 + r.view().ticks_per_px();
    assert!((shown[1].tick as f64 - wanted).abs() <= T as f64);
    close(r.points(PAN)[1].value, -0.5);
}

#[gpui::test]
fn passing_points_is_reversible_until_release(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let lane = r.pan_lane();
    r.add_points(PAN, &[(BEAT, -0.5), (3 * BEAT, 0.), (4 * BEAT, 0.5)]);
    let old = r.points(PAN);
    let from = r.on_curve(lane, BEAT, -0.5);
    let far = r.on_curve(lane, 5 * BEAT + 30 * T, 0.5);
    let back = r.on_curve(lane, 2 * BEAT, -0.5);
    r.drag_moves(from, far, Modifiers::default());
    assert_eq!(r.points(PAN), old);
    r.press("escape", false);
    r.lift(far);
    assert_eq!(r.points(PAN), old);
    r.drag_moves(from, far, Modifiers::default());
    r.cx.simulate_mouse_move(back, MouseButton::Left, Modifiers::default());
    r.lift(back);
    assert_eq!(r.ticks(PAN), [2 * BEAT, 3 * BEAT, 4 * BEAT]);
    let near = r.on_curve(lane, 3 * BEAT, -0.5);
    r.drag(back, near);
    assert_eq!(r.ticks(PAN), [3 * BEAT - 1, 3 * BEAT, 4 * BEAT]);
    r.drag(near, far);
    assert_eq!(r.ticks(PAN), [5 * BEAT]);
    close(r.points(PAN)[0].value, 0.5);
    r.press("cmd-z", false);
    assert_eq!(&r.points(PAN)[1..], &old[1..]);
}

#[gpui::test]
fn select_all_leaves_the_point_in_the_hand(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let lane = r.pan_lane();
    r.add_points(PAN, &[(BEAT, -0.5), (6 * BEAT, 0.5)]);
    let before = r.points(PAN);
    let [from, middle, to] = [BEAT, 2 * BEAT, 3 * BEAT].map(|tick| r.on_curve(lane, tick, -0.5));
    r.drag_moves(from, middle, Modifiers::default());
    let mut expected = before.clone();
    expected[0].tick = 2 * BEAT;
    assert_eq!(r.shown(lane), expected);

    r.press("cmd-a", false);
    assert_eq!(r.selected().len(), r.project(|p| p.clips().len()));
    assert_eq!(r.shown(lane), expected);
    r.cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::default());
    expected[0].tick = 3 * BEAT;
    assert_eq!(r.shown(lane), expected);
    assert_eq!(r.points(PAN), before);
    r.lift(to);
    assert_eq!(r.points(PAN), expected);
    r.press("cmd-z", false);
    assert_eq!(r.points(PAN), before);
}

#[gpui::test]
fn select_all_before_moving_keeps_the_bend_in_the_copy(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let lane = r.pan_lane();
    r.bend_course(PAN, &[(BEAT, -0.5, 0.5), (3 * BEAT, 0.5, 0.)]);
    let first = r.on_curve(lane, BEAT, -0.5);
    let last = r.on_curve(lane, 3 * BEAT, 0.5);
    r.click(first);
    r.cx.simulate_click(last, Modifiers::shift());
    assert_eq!(r.selected_ticks(PAN), [BEAT, 3 * BEAT]);
    let from = r.on_curve(lane, 2 * BEAT, -0.9);
    let to = r.on_curve(lane, 6 * BEAT, -0.9);
    r.cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
    r.press("cmd-a", false);
    r.cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::alt());

    let ticks = [1, 3, 5, 7].map(|beat| beat * BEAT);
    let shown = r.shown(lane);
    assert_eq!(shown.iter().map(|p| p.tick).collect::<Vec<_>>(), ticks);
    assert_eq!(shown[2].bend.get(), 0.5);
    r.lift(to);
    assert_eq!(r.ticks(PAN), ticks);
    assert_eq!(r.bends(PAN)[2], 0.5);
}

#[gpui::test]
fn a_point_that_replaces_one_in_the_hand_stays_where_it_is(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let lane = r.pan_lane();
    r.add_points(PAN, &[(BEAT, -0.5), (3 * BEAT, 0.5)]);
    let from = r.on_curve(lane, BEAT, -0.5);
    let other = r.on_curve(lane, 3 * BEAT, 0.5);
    let to = r.on_curve(lane, 2 * BEAT, -0.5);
    r.click(from);
    r.cx.simulate_click(other, Modifiers::shift());
    let id = r.points(PAN)[1].id;
    r.drag_moves(from, to, Modifiers::default());
    r.press("cmd-a", false);
    r.document.update(r.cx, |w, cx| {
        w.edit(cx, |e| e.delete_points(PAN, &[id])).unwrap();
    });
    r.add_points(PAN, &[(3 * BEAT, 0.25)]);
    let mut expected = r.points(PAN);
    assert_ne!(expected[1].id, id);
    expected[0].tick = 2 * BEAT;
    assert_eq!(r.shown(lane), expected);
    r.lift(to);
    assert_eq!(r.points(PAN), expected);
}

#[gpui::test]
fn a_copy_with_no_points_left_keeps_the_point_at_the_start(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let lane = r.pan_lane();
    r.add_points(PAN, &[(0, 0.), (BEAT, -0.5)]);
    let id = r.points(PAN)[1].id;
    let from = r.on_curve(lane, BEAT, -0.5);
    let to = r.on_curve(lane, 3 * BEAT, -0.5);
    r.drag_moves(from, to, Modifiers::alt());
    r.press("cmd-a", false);
    r.document.update(r.cx, |w, cx| {
        w.edit(cx, |e| e.delete_points(PAN, &[id])).unwrap();
    });
    let remaining = r.points(PAN);
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].tick, 0);
    assert_eq!(r.shown(lane), remaining);
    r.lift(to);
    assert_eq!(r.points(PAN), remaining);
}

#[gpui::test]
fn control_during_a_drag_moves_a_tenth_as_far(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let lane = r.pan_lane();
    r.add_points(PAN, &[(BEAT, -0.75)]);
    let a = r.on_curve(lane, BEAT, -0.75);
    let b = r.on_curve(lane, BEAT, 0.25);
    r.drag_moves(a, b, Modifiers::control());
    r.lift(b);
    close(r.points(PAN)[0].value, -0.65);
    r.press("cmd-z", false);
    r.drag(a, b);
    close(r.points(PAN)[0].value, 0.25);
    // Fine adjustment must also work from the centre detent.
    r.add_points(PAN, &[(2 * BEAT, 0.)]);
    let center = r.on_curve(lane, 2 * BEAT, 0.);
    let to = center - point(px(0.), px(10.));
    r.drag_moves(center, to, Modifiers::control());
    r.lift(to);
    assert!(r.points(PAN)[1].value > 0.);
}

#[gpui::test]
fn a_range_extends_and_moves_on_the_first_axis_until_one_point_stops(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let lane = r.pan_lane();
    r.add_points(PAN, &[(BEAT, -0.25), (2 * BEAT, 0.25), (4 * BEAT, 0.5)]);
    let background = |r: &mut Rig, tick| r.on_curve(lane, tick, -0.9);
    let (a, b) = (
        background(&mut r, BEAT / 2),
        background(&mut r, 5 * BEAT / 2),
    );
    r.drag(a, b);
    assert_eq!(r.selected_ticks(PAN), [BEAT, 2 * BEAT]);
    let (c, d) = (background(&mut r, 5 * BEAT), background(&mut r, 3 * BEAT));
    r.modified_drag(c, d, Modifiers::shift());
    assert_eq!(r.selected_ticks(PAN), [BEAT, 2 * BEAT, 4 * BEAT]);

    let from = r.on_curve(lane, BEAT, -0.25);
    let up = from - point(px(0.), px(60.));
    r.drag_moves(from, up, Modifiers::default());
    // Keep the first axis even when the hand has gone farther sideways.
    let to = point(c.x, up.y);
    r.cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::default());
    r.lift(to);
    assert_eq!(r.ticks(PAN), [BEAT, 2 * BEAT, 4 * BEAT]);
    for (p, value) in r.points(PAN).iter().zip([0.25, 0.75, 1.]) {
        close(p.value, value);
    }
    // Moving the first point almost to the centre must not bend the curve.
    let down = r.on_curve(lane, BEAT, -0.04);
    let up = r.on_curve(lane, BEAT, 0.25);
    r.drag(up, down);
    close(r.points(PAN)[0].value, -0.04);
    close(r.points(PAN)[1].value, 0.46);
    let from = background(&mut r, 3 * BEAT);
    r.drag(from, from - point(px(100.), px(15.)));
    assert_eq!(r.ticks(PAN), [0, BEAT, 3 * BEAT]);
    close(r.points(PAN)[0].value, -0.04);
}

#[gpui::test]
fn option_drag_replaces_only_the_destination_in_one_step(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let lane = r.pan_lane();
    r.add_points(
        PAN,
        &[
            (BEAT, -0.5),
            (3 * BEAT, 0.5),
            (5 * BEAT, 0.),
            (6 * BEAT, 0.),
            (8 * BEAT, 1.),
        ],
    );
    let old = r.points(PAN);
    let a = r.on_curve(lane, BEAT, -0.5);
    let b = r.on_curve(lane, 3 * BEAT, 0.5);
    let to = r.on_curve(lane, 5 * BEAT, -0.5);
    r.click(a);
    r.cx.simulate_click(b, Modifiers::shift());
    r.modified_drag(a, to, Modifiers::alt());
    assert_eq!(r.ticks(PAN), [BEAT, 3 * BEAT, 5 * BEAT, 7 * BEAT, 8 * BEAT]);
    assert_eq!(r.selected_ticks(PAN), [5 * BEAT, 7 * BEAT]);
    assert_eq!(r.points(PAN)[2].value, -0.5);
    r.press("cmd-z", false);
    assert_eq!(r.points(PAN), old);
}

#[gpui::test]
fn the_pencil_thins_a_straight_stroke_and_leaves_the_rest_alone(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let lane = r.pan_lane();
    r.add_points(PAN, &[(0, -0.5), (3 * BEAT, 0.5), (6 * BEAT, -0.5)]);
    let old = r.project(|p| p.curve(PAN).unwrap().clone());
    r.click_widget("tool-pencil");
    let a = r.on_curve(lane, BEAT, 0.75);
    let b = r.on_curve(lane, 5 * BEAT, -0.75);
    r.drag(a, b);
    assert_eq!(
        r.ticks(PAN),
        [0, BEAT - 1, BEAT, 5 * BEAT, 5 * BEAT + 1, 6 * BEAT]
    );
    let new = r.project(|p| p.curve(PAN).unwrap().clone());
    for tick in [BEAT / 2, BEAT - 1, 5 * BEAT + 1, 6 * BEAT] {
        close(new.at(tick as f64), old.at(tick as f64));
    }
    close(new.at(BEAT as f64), 0.75);
    close(new.at((3 * BEAT) as f64), 0.);
    r.press("cmd-z", false);
    assert_eq!(r.ticks(PAN), [0, 3 * BEAT, 6 * BEAT]);
}

#[gpui::test]
fn the_pencil_preview_returns_to_the_curve_behind_the_stroke(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let lane = r.pan_lane();
    r.edit(|e| {
        let bend = Bend::new(0.6).unwrap();
        e.add_course(PAN, &[(0, -0.5, bend), (6 * BEAT, 0.5, Bend::STRAIGHT)])
            .unwrap();
    });
    r.click_widget("tool-pencil");
    let a = r.on_curve(lane, BEAT, 0.75);
    let b = r.on_curve(lane, 3 * BEAT, -0.75);
    let none = Modifiers::default();
    r.cx.simulate_mouse_down(a, MouseButton::Left, none);
    r.cx.simulate_mouse_move(b, MouseButton::Left, none);
    let points = r
        .timeline
        .update(r.cx, |t, cx| t.shown_curve(&lane, cx).points);
    let preview = moss_project_model::Curve::bent(
        PAN.motion(),
        points.iter().map(|p| (p.tick, p.value, p.bend)),
    )
    .unwrap();
    r.lift(b);
    let saved = r.project(|p| p.curve(PAN).unwrap().clone());
    let end = saved.points().iter().rev().nth(1).unwrap().0;
    for tick in [end - 1, end, end + 1, 4 * BEAT, 6 * BEAT] {
        close(preview.at(tick as f64), saved.at(tick as f64));
    }
}

#[gpui::test]
fn a_pencil_preview_returns_to_the_fader_setting_without_an_old_curve(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.press("a", false);
    r.frames();
    let lane = r.lanes(0)[0];
    assert_eq!(lane.of, VOLUME);
    assert!(r.points(VOLUME).is_empty());
    let fixed = r.value(VOLUME);
    r.click_widget("tool-pencil");
    let a = r.on_curve(lane, BEAT, -6.);
    let b = r.on_curve(lane, 2 * BEAT, -12.);
    let none = Modifiers::default();
    r.cx.simulate_mouse_down(a, MouseButton::Left, none);
    r.cx.simulate_mouse_move(b, MouseButton::Left, none);
    let points = r
        .timeline
        .update(r.cx, |t, cx| t.shown_curve(&lane, cx).points);
    r.lift(b);
    let saved = r.points(VOLUME);
    let right = saved.last().unwrap().tick;
    let boundary: Vec<_> = points.iter().filter(|p| p.tick == right).collect();
    assert_eq!(boundary.len(), 2);
    close(boundary[0].value, saved[saved.len() - 2].value);
    close(boundary[1].value, fixed);
}

#[gpui::test]
fn a_pencil_preview_keeps_the_right_sides_of_existing_jumps(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.press("a", false);
    r.frames();
    let lane = r.lanes(0)[0];
    assert_eq!(lane.of, VOLUME);
    r.click_widget("tool-pencil");
    let step = r.timeline(|t| t.grid.division_length());
    let right = 2 * BEAT + step;
    let bend = Bend::new(0.6).unwrap();
    r.edit(|e| {
        e.add_course(
            VOLUME,
            &[
                (0, -6., bend),
                (BEAT, -18., Bend::STRAIGHT),
                (BEAT, -2., Bend::STRAIGHT),
                (right, -18., Bend::STRAIGHT),
                (right, -4., bend),
                (4 * BEAT, -10., Bend::STRAIGHT),
            ],
        )
        .unwrap();
    });
    let a = r.on_curve(lane, BEAT + step / 2, -6.);
    let b = r.on_curve(lane, 2 * BEAT + step / 2, -12.);
    let alt = Modifiers::alt();
    r.cx.simulate_mouse_down(a, MouseButton::Left, alt);
    r.cx.simulate_mouse_move(b, MouseButton::Left, alt);
    let points = r
        .timeline
        .update(r.cx, |t, cx| t.shown_curve(&lane, cx).points);
    r.lift(b);
    let preview = moss_project_model::Curve::bent(
        VOLUME.motion(),
        points.iter().map(|p| (p.tick, p.value, p.bend)),
    )
    .unwrap();
    let saved = r.project(|p| p.curve(VOLUME).unwrap().clone());
    assert_eq!(saved.points().iter().filter(|p| p.0 == right).count(), 2);
    for tick in [
        BEAT as f64 - 0.5,
        right as f64 - 0.5,
        right as f64,
        (3 * BEAT) as f64,
    ] {
        close(preview.at(tick), saved.at(tick));
    }
}

#[gpui::test]
fn a_fast_option_pencil_stroke_holds_each_grid_step(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let lane = r.pan_lane();
    r.click_widget("tool-pencil");
    let step = r.timeline(|t| t.grid.division_length());
    let a = r.on_curve(lane, BEAT + step / 2, -0.75);
    let b = r.on_curve(lane, 2 * BEAT + step / 2, 0.75);
    // One mouse move crosses several divisions, in either direction.
    for (from, to) in [(a, b), (b, a)] {
        r.modified_drag(from, to, Modifiers::alt());
        let curve = r.project(|p| p.curve(PAN).unwrap().clone());
        for i in 0..=4 {
            let tick = BEAT + i * step;
            let value = curve.at(tick as f64);
            close(value, curve.at((tick + step - 1) as f64));
        }
        close(curve.at(BEAT as f64), -0.75);
        close(curve.at((2 * BEAT) as f64), 0.75);
        close(curve.at((BEAT - 1) as f64), 0.);
        close(curve.at((2 * BEAT + step) as f64), 0.);
        r.press("cmd-z", false);
    }
}

/// As long as a beat, and not as a triplet that has no lines there.
#[gpui::test]
fn the_steps_of_the_option_pencil_are_beats_if_the_division_does_not_fit(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.edit(|e| e.set_signature(0, TimeSignature::new(6, 8)).unwrap());
    r.timeline.update(r.cx, |t, _| t.grid.division = 12);
    let lane = r.pan_lane();
    r.click_widget("tool-pencil");
    let eighth = BEAT / 2;
    let at = r.on_curve(lane, eighth + eighth / 4, 0.75);
    r.modified_drag(at, at + point(px(1.), px(0.)), Modifiers::alt());
    let curve = r.project(|p| p.curve(PAN).unwrap().clone());
    for (tick, value) in [
        (eighth - 1, 0.),
        (eighth, 0.75),
        (2 * eighth - 1, 0.75),
        (2 * eighth, 0.),
    ] {
        close(curve.at(tick as f64), value);
    }
}

#[gpui::test]
fn cut_after_pasting_automation_leaves_chords_and_tempo_alone(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.cx.simulate_keystrokes("g a");
    r.edit(|e| {
        e.add_chord(0, None, Chord::parse("Am").unwrap()).unwrap();
        e.add_points(Automated::Tempo, &[(2 * BAR, 90.)]).unwrap();
    });
    r.add_points(VOLUME, &[(BEAT, -6.)]);
    let point = r.on_curve(r.lanes(0)[0], BEAT, -6.);
    let chord = r.global(GlobalTrack::Chord, BEAT);
    let tempo = r.on_tempo(2 * BAR, 90.);
    for at in [chord, tempo] {
        r.click(point);
        r.press("cmd-c", false);
        r.click(at);
        assert!(r.timeline(|t| t.globals.can_copy() && !t.automation.has_selection()));
        r.cx.simulate_keystrokes(&crate::commands::pressed(". cmd-v"));
        let tick = r.playhead() as Ticks;
        assert_eq!(r.selected_ticks(VOLUME), [tick]);
        assert_eq!(
            r.timeline(|t| t.globals.selected.clone()),
            Selected::Nothing
        );
        r.press("cmd-x", false);
        assert_eq!(r.ticks(VOLUME), [BEAT]);
        r.press("cmd-v", false);
        assert_eq!(r.selected_ticks(VOLUME), [tick]);
        r.press("backspace", false);
        assert_eq!(r.project(|p| p.chords().len()), 1);
        assert_eq!(r.ticks(Automated::Tempo), [2 * BAR]);
    }
}

#[gpui::test]
fn clipboard_and_delete_follow_the_selection(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.move_automation(MoveAutomation::Never);
    r.press("a", false);
    r.triangle(0);
    let lane = r.lanes(0)[1];
    r.add_points(PAN, &[(BEAT, -0.5), (2 * BEAT, 0.5)]);
    let title = r.title(BEAT, 0);
    r.click(title);
    r.press("cmd-c", false);
    let first = r.on_curve(lane, BEAT, -0.5);
    r.cx.simulate_click(first, Modifiers::alt());
    assert!(r.selected().is_empty());
    r.cx.simulate_keystrokes(&crate::commands::pressed("cmd-c . cmd-v"));
    assert_eq!(r.selected_ticks(PAN), [BAR, BAR + BEAT]);
    assert_eq!(r.project(|p| p.clips().len()), 40);
    r.press("cmd-x", false);
    assert_eq!(r.ticks(PAN), [BEAT, 2 * BEAT]);
    r.cx.simulate_keystrokes(&crate::commands::pressed(". cmd-v"));
    assert_eq!(r.selected_ticks(PAN), [2 * BAR, 2 * BAR + BEAT]);
    r.click(title);
    assert!(r.selected_ticks(PAN).is_empty());
    let before = r.points(PAN);
    r.press("cmd-x", false);
    assert!(r.project(|p| p.clip(MIDI).is_none()));
    r.press("cmd-v", false);
    let pasted = r.selected()[0];
    assert_eq!(r.clip(pasted), (FIRST, 2 * BAR));
    r.press("backspace", false);
    assert!(r.project(|p| p.clip(pasted).is_none()));
    assert_eq!(r.points(PAN), before);
}

#[gpui::test]
fn lanes_swap_parameters_and_closing_them_keeps_the_curve(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.press("a", false);
    let next = r.at(BEAT, 1);
    r.triangle(0);
    let pan = r.lanes(0)[1];
    assert_eq!(pan.of, PAN);
    assert_eq!(r.at(BEAT, 1).y, next.y + px(LANE_HEIGHT));
    let at = r.on_curve(pan, BEAT, -0.5);
    r.click(at);
    let plus = r.header(0, 209., 84. + LANE_HEIGHT / 2.);
    r.click(plus);
    assert_eq!(r.lanes(0)[2].of, Automated::Mute(FIRST));
    let parameter = r.header(0, 100., 63.);
    r.click(parameter);
    r.frames();
    r.click_widget("Pan ●");
    assert_eq!(r.lanes(0)[0].of, PAN);
    assert_eq!(r.lanes(0)[1].of, VOLUME);
    let parameter = point(parameter.x, plus.y);
    r.click(parameter);
    r.frames();
    r.click_widget("Pan ●");
    assert_eq!(r.lanes(0)[0].of, VOLUME);
    assert_eq!(r.lanes(0)[1].of, PAN);
    let remove = plus + point(px(22.), px(0.));
    let dot = r.on_curve(pan, 0, 0.) + point(px(2.), px(0.));
    r.click(dot);
    assert_eq!(r.selected_ticks(PAN), [0]);
    r.click(remove);
    assert!(r.selected_ticks(PAN).is_empty());
    assert_eq!(r.lanes(0)[1].of, Automated::Mute(FIRST));
    assert_eq!(r.ticks(PAN), [0]);
    r.triangle(0);
    assert_eq!(r.at(BEAT, 1), next);
    r.cx.dispatch_action(commands::ToggleAutomationLanes);
    assert_eq!(r.lanes(0).len(), 2);
}

#[gpui::test]
fn a_lower_track_can_be_muted_reordered_and_receive_regions(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let track = r.clip(DRUMS).0;
    let below = r.project(|p| p.tracks_in_order()[2].id);
    r.press("a", false);
    r.triangle(0);
    r.triangle(1);
    let mute = r.header(2, 77., 38.);
    r.click(mute);
    assert!(r.project(|p| p.track(below).unwrap().muted));
    let from = r.title(BEAT, 1);
    let to = r.at(2 * BEAT, 2);
    r.drag(from, to);
    assert_eq!(r.clip(DRUMS), (below, BEAT));
    r.press("cmd-z", false);
    // Make a gap for starting the marquee above both audio tracks.
    let a = r.title(BEAT / 2, 0);
    r.click(a);
    r.press("backspace", false);
    let b = r.at(BEAT, 2);
    r.drag(a, b);
    assert_eq!(r.selected(), [DRUMS, ClipId::from_raw(0x1002)]);
    let from = r.header(1, 90., 14.);
    let to = r.header(2, 90., 75.);
    r.drag(from, to);
    assert_eq!(r.project(|p| p.tracks_in_order()[2].id), track);
    assert_eq!(r.lanes(2)[1].track, track);
    let end = r.timeline(|t| t.areas.lanes.center());
    r.scroll(end, point(px(0.), px(-3000.)), Modifiers::default());
    let last = r.project(|p| p.track_count() - 1);
    let name = r.header(last, 90., 16.);
    assert!(r.timeline(|t| t.areas.headers.contains(&name)));
    r.click(name);
    assert_eq!(
        r.selected_track(),
        r.project(|p| p.tracks_in_order()[last].id)
    );
}

#[gpui::test]
fn take_lanes_come_before_automation_and_both_work(cx: &mut TestAppContext) {
    use crate::timeline::takes::TAKE_HEIGHT;
    use moss_project_model::{FileHash, NewTake, NewTakes};
    let mut r = Rig::new(cx);
    let track = r.clip(DRUMS).0;
    let passes = NewTakes {
        file: FileHash([77; 32]),
        frames: 384_000,
        bpm: r.project(Project::bpm),
        takes: [0., 192_000.]
            .map(|frame| NewTake {
                start: 0,
                end: BAR,
                frame,
            })
            .into(),
    };
    let id = r.document.update(r.cx, |w, cx| {
        let ids = w.edit(cx, |e| e.record_takes(track, &passes, "")).unwrap();
        w.select(Some(track), ids.clone(), cx);
        ids[0]
    });
    r.cx.run_until_parked();
    let below = r.at(BEAT, 2);
    r.press("alt-f", false);
    r.press("a", false);
    r.triangle(1);
    let lane = r.lanes(1)[1];
    // The drums already there become the first of three takes.
    assert_eq!(
        r.at(BEAT, 2).y,
        below.y + px(3. * TAKE_HEIGHT + LANE_HEIGHT)
    );
    let first = r.project(|p| p.takes_of(p.clip(id).unwrap()).unwrap().takes[0].id);
    let at = point(below.x, lane.bounds.top() - px(TAKE_HEIGHT / 2.));
    r.click(at);
    assert_eq!(
        r.project(|p| p.sections(p.clip(id).unwrap())[0].take),
        Some(first)
    );
    let at = point(at.x, lane.bounds.center().y);
    r.click(at);
    assert_eq!(r.ticks(Automated::Pan(track)), [0]);
    let title = r.title(BEAT, 2);
    r.click(title);
    assert_eq!(r.selected(), [ClipId::from_raw(0x1002)]);
}

#[gpui::test]
fn a_header_drag_commits_once_on_release_or_cancels(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.press("a", false);
    for (of, x, dx) in [(VOLUME, 200., -30.), (PAN, 231., 32.)] {
        let from = r.header(0, x, 38.);
        let to = from + point(px(dx), px(0.));
        let old = r.value(of);
        let before = r.history_len();
        r.drag_moves(from, to, Modifiers::default());
        let held = r.value(of);
        assert_ne!(held, old);
        assert_eq!(r.project(|p| p.fixed_value(of)), Some(old));
        assert_eq!(r.history_len(), before);
        r.press("escape", false);
        r.lift(to);
        assert_eq!(r.value(of), old);
        assert_eq!(r.history_len(), before);
        r.drag(from, to);
        assert_eq!(r.project(|p| p.fixed_value(of)), Some(held));
        assert_eq!(r.history_len(), before + 1);
    }
    let mute = r.header(0, 78., 38.);
    r.click(mute);
    assert!(r.project(|p| p.track(FIRST).unwrap().muted));
    r.press("m", false);
    assert!(!r.project(|p| p.track(FIRST).unwrap().muted));
}

#[gpui::test]
fn read_returns_to_the_curve_and_off_is_in_the_project(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.press("a", false);
    for (of, value, x, dx) in [(VOLUME, -6., 200., -30.), (PAN, -0.5, 231., 32.)] {
        r.add_points(of, &[(0, value)]);
        let before = r.history_len();
        let from = r.header(0, x, 38.);
        let to = from + point(px(dx), px(0.));
        r.drag_moves(from, to, Modifiers::default());
        assert_ne!(r.value(of), value);
        r.lift(to);
        close(r.value(of), value);
        assert_eq!(r.history_len(), before);
    }
    let mode = Popup::AutomationMode(FIRST);
    let before = r.history_len();
    for (label, expected) in [
        ("Touch", AutomationMode::Touch),
        ("Latch", AutomationMode::Latch),
        ("Write", AutomationMode::Write),
        ("Read", AutomationMode::Read),
    ] {
        r.choose(mode, label);
        assert_eq!(
            r.cx.read(|cx| r.document.read(cx).session().automation_mode(FIRST)),
            expected
        );
    }
    assert_eq!(r.history_len(), before);
    r.choose(mode, "Off");
    assert!(r.project(|p| p.track(FIRST).unwrap().ignores_automation));
    close(r.value(PAN), 0.);
    assert_eq!(r.history_len(), before + 1);
    r.choose(mode, "Read");
    assert!(!r.project(|p| p.track(FIRST).unwrap().ignores_automation));
    close(r.value(PAN), -0.5);
}

#[gpui::test]
fn touch_writes_the_fader_ride_and_returns_to_the_old_line(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.press("a", false);
    r.add_points(VOLUME, &[(0, -6.)]);
    let button = r.header(0, 210., 63.);
    r.click(button);
    r.frames();
    r.click_widget("Touch");
    r.press("space", false);
    r.advance(100);
    let a = r.header(0, 165., 38.);
    let b = r.header(0, 202., 38.);
    r.cx.simulate_mouse_down(a, MouseButton::Left, Modifiers::default());
    let quiet = r.value(VOLUME);
    let at = r.playhead();
    r.advance(100);
    r.cx.simulate_mouse_move(b, MouseButton::Left, Modifiers::default());
    let loud = r.value(VOLUME);
    r.advance(100);
    let end = r.playhead();
    assert!(quiet < loud && at > 0. && end > at);
    assert_eq!(r.ticks(VOLUME), [0]);
    r.lift(b);
    r.advance(300);
    let curve = r.project(|p| p.curve(VOLUME).unwrap().clone());
    close(curve.at(at.floor()), quiet);
    close(curve.at(end.floor()), loud);
    close(r.value(VOLUME), -6.);
    r.press("space", false);
    r.press("cmd-z", false);
    assert_eq!(r.ticks(VOLUME), [0]);
}

impl Rig<'_> {
    /// The control in the strip of the first track: at the left in the inspector, or in the
    /// Mixer if that is open. All strips have the same names, and the last one counts.
    fn in_first_strip(&mut self, control: &'static str) -> Point<Pixels> {
        let last = self.center(control);
        let left = match self
            .cx
            .debug_bounds("mixer")
            .filter(|_| self.mixer_is_open())
        {
            Some(mixer) => mixer.left(),
            None => px(0.),
        };
        let strips = ((last.x - left) / px(WIDTH)).floor();
        last - point(px(strips * WIDTH), px(0.))
    }

    fn mixer_is_open(&self) -> bool {
        self.cx
            .read(|cx| self.shell.read(cx).layout.lower == Some(Lower::Mixer))
    }

    fn is_held(&self, of: Automated) -> bool {
        self.cx
            .read(|cx| self.document.read(cx).session().is_held(of))
    }

    fn fixed(&mut self, of: Automated) -> f64 {
        self.project(|p| p.fixed_value(of).unwrap())
    }
}

/// The strip is not painted any more when the button comes up: another track is selected, or its
/// panel is closed. None of these keys waits for the button.
#[gpui::test]
fn a_fader_keeps_its_level_although_its_strip_goes_away(cx: &mut TestAppContext) {
    let ways = [
        ("volume", false, "down"),
        ("pan", false, "down"),
        ("send-level", false, "down"),
        ("volume", false, "i"),
        ("volume", true, "x"),
        ("volume", true, "p"),
        // The Mixer still has it.
        ("volume", true, "down"),
    ];
    let mut wrong = Vec::new();
    for (control, in_mixer, key) in ways {
        let mut cx = cx.new_app();
        let mut r = Rig::new(&mut cx);
        r.choose(
            Popup::Sends {
                track: FIRST,
                send: None,
            },
            "New Bus",
        );
        let of = match control {
            "volume" => VOLUME,
            "pan" => PAN,
            _ => Automated::Level(r.project(|p| p.sends(FIRST)[0].id)),
        };
        let header = r.header(0, 90., 29.);
        r.click(header);
        if in_mixer {
            r.press("i", false);
            r.press("x", false);
        }
        r.tick();
        r.frames();
        assert_eq!(r.selected_track(), FIRST);
        let steps = r.history_len();
        let from = r.in_first_strip(control);
        // A new send is still at the bottom.
        let way = if control == "send-level" { -30. } else { 30. };
        let to = from + point(px(0.), px(way));
        r.drag_moves(from, to, Modifiers::default());
        r.tick();
        let heard = r.value(of);
        assert!(r.is_held(of) && heard != r.fixed(of), "{control} moves");

        r.press(key, false);
        r.tick();
        r.frames();
        r.lift(to);
        r.tick();
        let found = (r.fixed(of), r.is_held(of), r.history_len() - steps);
        if found != (heard, false, 1) {
            wrong.push(format!(
                "{control}, then {key}: {heard} is heard, and then (saved, held, steps) is {found:?}"
            ));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Cmd-W and Cmd-Q do not wait for the button either. As in `close_session`, all of it is one
/// update, and what a view emits meanwhile arrives when there is no song any more.
#[gpui::test]
fn a_song_that_closes_keeps_the_level_in_the_hand(cx: &mut TestAppContext) {
    let mut wrong = Vec::new();
    for control in ["volume in the inspector", "volume in the header"] {
        let mut cx = cx.new_app();
        let mut r = alternatives::song(&[], &mut cx);
        let of = Automated::Volume(r.project(|p| p.tracks_in_order()[0].id));
        let header = r.header(0, 90., 29.);
        r.click(header);
        r.tick();
        r.frames();
        let (from, to) = match control {
            "volume in the header" => (r.header(0, 170., 53.), r.header(0, 190., 53.)),
            _ => {
                let from = r.in_first_strip("volume");
                (from, from + point(px(0.), px(30.)))
            }
        };
        r.drag_moves(from, to, Modifiers::default());
        let heard = r.value(of);
        assert!(r.is_held(of) && heard != r.fixed(of), "{control} moves");
        let (shell, document) = (r.shell.clone(), r.document.clone());
        let closed = r.cx.update(|window, cx| {
            shell.update(cx, |shell, cx| shell.put_away(window, cx));
            document.update(cx, |w, _| w.close())
        });
        closed.unwrap();
        let (again, _) = Session::open(&r.parts.song(), r.parts.setup()).unwrap();
        let saved = again.project().fixed_value(of).unwrap();
        if saved != heard {
            wrong.push(format!("{control}: {heard} is heard, and {saved} is saved"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[gpui::test]
fn a_strip_that_was_hidden_does_not_bring_back_its_level(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let header = r.header(0, 90., 29.);
    r.click(header);
    r.tick();
    r.frames();
    let from = r.in_first_strip("volume");
    let to = from + point(px(0.), px(30.));
    r.drag_moves(from, to, Modifiers::default());
    r.press("i", false);
    r.tick();
    r.frames();
    r.lift(to);
    r.tick();
    // The fader in the header is still there.
    let (a, b) = (r.header(0, 170., 53.), r.header(0, 210., 53.));
    r.drag(a, b);
    r.tick();
    let newer = r.fixed(VOLUME);
    assert!(!r.is_held(VOLUME) && newer > 0., "{newer}");

    r.press("i", false);
    r.tick();
    r.frames();
    let steps = r.history_len();
    r.cx.simulate_mouse_move(b, None, Modifiers::default());
    r.tick();
    assert_eq!((r.fixed(VOLUME), r.history_len()), (newer, steps));
}

/// Somebody else can do that at any time. Then there is nothing to keep, and no error either.
#[gpui::test]
fn a_track_that_is_deleted_under_the_hand_takes_its_strip_along_in_silence(
    cx: &mut TestAppContext,
) {
    let mut r = Rig::new(cx);
    let header = r.header(0, 90., 29.);
    r.click(header);
    r.tick();
    r.frames();
    let from = r.in_first_strip("volume");
    let to = from + point(px(0.), px(30.));
    r.drag_moves(from, to, Modifiers::default());
    assert!(r.is_held(VOLUME));
    r.document.update(r.cx, |w, cx| {
        w.edit(cx, |e| e.delete_tracks(&[FIRST])).unwrap();
    });
    r.tick();
    r.frames();
    r.lift(to);
    r.tick();
    let notice = (r.cx).read(|cx| (r.document.read(cx).notices.banner()).map(|n| n.text.clone()));
    assert!(!r.is_held(VOLUME) && notice.is_none(), "{notice:?}");
}

#[gpui::test]
fn touch_ends_although_the_strip_goes_away(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let header = r.header(0, 90., 29.);
    r.click(header);
    r.add_points(VOLUME, &[(0, -6.)]);
    r.choose(Popup::AutomationMode(FIRST), "Touch");
    r.press("space", false);
    r.advance(100);
    r.frames();
    let from = r.in_first_strip("volume");
    let to = from + point(px(0.), px(30.));
    r.drag_moves(from, to, Modifiers::default());
    r.advance(100);
    assert!(r.is_held(VOLUME) && r.value(VOLUME) < -7.);
    r.press("down", false);
    r.advance(20);
    r.lift(to);
    let end = r.playhead();
    r.advance(1000);
    let is_writing = (r.cx).read(|cx| r.document.read(cx).session().is_writing(VOLUME));
    assert!(!is_writing, "nobody holds it since {end}");
    close(r.value(VOLUME), -6.);
}

#[gpui::test]
fn playback_moves_the_painted_faders_in_all_three_views(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.add_points(VOLUME, &[(0, -40.), (BEAT, 0.)]);
    r.tick();
    if !r.shell(|s| s.layout.inspector) {
        r.press("i", false);
    }
    r.press("x", false);
    r.press("space", false);
    // Read the actual handles. The header moves right, the two strips move up.
    let handles = |r: &mut Rig| {
        // The strips look at the values only in every third tick.
        for _ in 0..3 {
            r.tick();
        }
        let row = r.header(0, 160., 53.);
        let left = r.timeline(|t| t.areas.headers.left());
        r.cx.update(|window, _| {
            let mut header = None;
            let mut inspector = Vec::new();
            let mut mixer = Vec::new();
            for q in window.painted_quads() {
                if q.background.as_solid() != Some(gpui::rgb(0xc9cdcf).into()) {
                    continue;
                }
                let b = q.bounds.map(|v| px(v.0 / window.scale_factor()));
                let at = b.center();
                if b.size == size(px(12.), px(12.))
                    && (at.y - row.y).abs() < px(2.)
                    && at.x >= row.x
                {
                    header = Some(at.x);
                }
                if b.size == size(px(22.), px(22.)) {
                    if at.x < left {
                        inspector.push(at);
                    } else {
                        mixer.push(at);
                    }
                }
            }
            let first =
                |points: Vec<Point<Pixels>>| points.into_iter().min_by_key(|p| p.x).unwrap().y;
            (header.unwrap(), first(inspector), first(mixer))
        })
    };
    r.advance(40);
    let before = handles(&mut r);
    r.advance(350);
    let after = handles(&mut r);
    assert!(
        after.0 > before.0 && after.1 < before.1 && after.2 < before.2,
        "{before:?} to {after:?}"
    );
}

#[gpui::test]
fn sends_can_change_tap_bus_and_bypass_without_losing_their_level_curve(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let send = |send| Popup::Sends { track: FIRST, send };
    r.choose(send(None), "New Bus");
    let read = |r: &mut Rig| r.project(|p| p.sends(FIRST)[0]);
    let old = read(&mut r);
    assert_eq!(r.project(|p| p.track(old.to).unwrap().kind), TrackKind::Bus);
    let menu = send(Some(old.id));
    let level = Automated::Level(old.id);
    r.add_points(level, &[(0, -12.)]);
    for (label, tap) in [
        ("Pre Fader", Tap::PreFader),
        ("Post Fader", Tap::PostFader),
        ("Post Pan", Tap::PostPan),
    ] {
        r.choose(menu, label);
        assert_eq!(read(&mut r).tap, tap);
    }
    for bypass in [true, false] {
        r.choose(menu, "Bypass");
        assert_eq!(read(&mut r).bypassed, bypass);
    }
    r.choose(menu, "New Bus");
    assert_ne!(read(&mut r).to, old.to);
    r.choose(menu, "Bus 1");
    assert_eq!(read(&mut r).to, old.to);
    r.press("a", false);
    r.choose(
        Popup::Parameters {
            track: FIRST,
            lane: 0,
        },
        "Send to Bus 1 ●",
    );
    assert_eq!(r.lanes(0)[0].of, level);
    assert_eq!(r.ticks(level), [0]);
    // Leave a send lane above a main parameter, then remove the send.
    r.choose(
        Popup::Parameters {
            track: FIRST,
            lane: 0,
        },
        "Volume",
    );
    r.triangle(0);
    let plus = r.header(0, 209., 84. + LANE_HEIGHT / 2.);
    r.click(plus);
    assert_eq!(r.lanes(0)[1].of, level);
    assert_eq!(r.lanes(0)[2].of, PAN);
    r.choose(menu, "No Send");
    assert!(r.project(|p| p.sends(FIRST).is_empty()));
    assert_eq!(r.lanes(0)[0].of, VOLUME);
    assert_eq!(r.lanes(0)[1].of, PAN);
    r.choose(
        Popup::Parameters {
            track: FIRST,
            lane: 1,
        },
        "Mute",
    );
    assert_eq!(r.lanes(0)[1].of, Automated::Mute(FIRST));
    assert_eq!(r.lanes(0).len(), 2);
    r.choose(send(None), "Bus 2");
    assert_ne!(read(&mut r).to, old.to);
}

#[gpui::test]
fn outputs_and_sends_leave_out_every_path_back_to_the_bus(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let output = |r: &mut Rig, track| r.project(|p| p.track(track).unwrap().output.unwrap());
    r.choose(Popup::Outputs(FIRST), "New Bus");
    let a = output(&mut r, FIRST);
    assert_ne!(a, TrackId::OUTPUT);
    r.choose(Popup::Outputs(a), "New Bus");
    let b = output(&mut r, a);
    r.choose(
        Popup::Sends {
            track: b,
            send: None,
        },
        "New Bus",
    );
    let c = r.project(|p| p.sends(b)[0].to);
    for popup in [
        Popup::Sends {
            track: c,
            send: None,
        },
        Popup::Outputs(c),
    ] {
        r.open_menu(popup);
        for name in ["Bus 1", "Bus 2", "Bus 3"] {
            assert!(r.cx.debug_bounds(name).is_none(), "{name}");
        }
        assert!(r.cx.debug_bounds("New Bus").is_some());
        r.press("escape", false);
    }
    r.choose(Popup::Outputs(FIRST), "Bus 2");
    assert_eq!(output(&mut r, FIRST), b);
    r.choose(Popup::Outputs(FIRST), "Stereo Out");
    assert_eq!(output(&mut r, FIRST), TrackId::OUTPUT);
}

#[gpui::test]
fn an_effect_knob_and_its_parameter_menu_show_the_same_curve(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let slot = r.document.update(r.cx, |w, cx| {
        w.change(cx, |s| {
            s.insert_effect(FIRST, moss_project_session::Effect::Gain, None)
        })
        .unwrap()
    });
    let of = Automated::Knob(slot, 0);
    r.choose(Popup::Knob(of), "Show Automation");
    let lane = r.lanes(0)[0];
    assert_eq!(lane.of, of);
    r.click(lane.bounds.center());
    assert_eq!(r.ticks(of), [0]);
    let parameters = Popup::Parameters {
        track: FIRST,
        lane: 0,
    };
    let knobs = Popup::Knobs {
        track: FIRST,
        lane: 0,
        slot,
    };
    r.choose(parameters, "Mute");
    assert_eq!(r.lanes(0)[0].of, Automated::Mute(FIRST));
    r.choose(parameters, "1 Gain");
    assert_eq!(r.shell(|s| s.open_popup), Some(knobs));
    r.click_widget("Gain ●");
    assert_eq!(r.lanes(0)[0].of, of);
    for knob in &moss_project_session::Effect::Gain.parameters()[1..] {
        r.choose(knobs, knob.name);
        assert_eq!(r.lanes(0)[0].of, Automated::Knob(slot, knob.id));
    }
    r.choose(Popup::Knob(of), "Delete Automation");
    assert!(r.points(of).is_empty());
    r.open_menu(Popup::Knob(of));
    assert!(r.cx.debug_bounds("Delete Automation").is_none());
}

#[gpui::test]
fn lookahead_offers_only_to_delete_an_existing_curve(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let slot = r.document.update(r.cx, |w, cx| {
        w.change(cx, |s| {
            s.insert_effect(FIRST, moss_project_session::Effect::Compressor, None)
        })
        .unwrap()
    });
    r.shell.update(r.cx, |s, cx| {
        let doc = s.document.clone();
        doc.update(cx, |w, cx| s.effects.open(w.session(), slot, cx));
    });
    r.frames();
    let of = Automated::Knob(slot, 26);
    let at = r.center("knob-26");
    r.right_click(at);
    assert_eq!(r.shell(|s| s.open_popup), None);
    r.add_points(of, &[(0, 0.5)]);
    r.right_click(at);
    assert_eq!(r.shell(|s| s.open_popup), Some(Popup::Knob(of)));
    assert_eq!(r.labels(Popup::Knob(of)), ["Delete Automation"]);
    r.click_widget("Delete Automation");
    assert!(r.points(of).is_empty());
    r.right_click(at);
    assert_eq!(r.shell(|s| s.open_popup), None);
}

#[gpui::test]
fn escape_puts_a_pulled_knob_of_a_compressor_back(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let slot = r.document.update(r.cx, |w, cx| {
        w.change(cx, |s| {
            s.insert_effect(FIRST, moss_project_session::Effect::Compressor, None)
        })
        .unwrap()
    });
    r.shell.update(r.cx, |s, cx| {
        let doc = s.document.clone();
        doc.update(cx, |w, cx| s.effects.open(w.session(), slot, cx));
    });
    r.frames();
    let now = |r: &Rig| {
        r.cx.read(|cx| {
            let session = r.document.read(cx).session();
            (session.knob(slot, 0), session.editor().history().len())
        })
    };
    let before = now(&r);
    let at = r.center("knob-0");
    let up = at - point(px(0.), px(40.));
    let none = Modifiers::none();
    r.cx.simulate_mouse_down(at, MouseButton::Left, none);
    r.cx.simulate_mouse_move(up, MouseButton::Left, none);
    r.tick();
    assert_ne!(now(&r).0, before.0);
    r.press("escape", false);
    r.tick();
    assert_eq!(now(&r), before);
    r.cx.simulate_mouse_up(up, MouseButton::Left, none);
    r.tick();
    assert_eq!(now(&r), before);
    assert!(r.is_shown("knob-0"));
}

#[gpui::test]
fn the_curve_menu_creates_copies_and_deletes_at_the_pointer(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.press("a", false);
    let menu = Popup::Curve {
        track: FIRST,
        of: VOLUME,
        at: BEAT,
    };
    r.choose(menu, "Create Automation Point");
    assert_eq!(r.ticks(VOLUME), [BEAT]);
    let at = r.on_curve(r.lanes(0)[0], BEAT, 0.);
    r.right_click(at);
    assert_eq!(r.selected_ticks(VOLUME), [BEAT]);
    r.click_widget("Copy");
    r.press(".", false);
    r.choose(menu, "Paste");
    assert_eq!(r.selected_ticks(VOLUME), [BAR]);
    r.choose(menu, "Cut");
    assert_eq!(r.ticks(VOLUME), [BEAT]);
    r.choose(menu, "Paste");
    r.choose(menu, "Delete");
    assert_eq!(r.ticks(VOLUME), [BEAT]);
    r.choose(menu, "Automation Off");
    assert!(r.project(|p| p.track(FIRST).unwrap().ignores_automation));
    r.choose(menu, "Delete Volume Automation");
    assert!(r.points(VOLUME).is_empty());
    r.triangle(0);
    let lower = r.lanes(0)[1];
    r.right_click(lower.bounds.center());
    r.click_widget("Create 1 Automation Point at Every Region Border");
    assert!(!r.points(PAN).is_empty());
    assert!(r.points(VOLUME).is_empty());
    r.choose(menu, "Show/Hide Automation");
    assert!(r.lanes(0).is_empty());
}

#[gpui::test]
fn deleting_redundant_visible_track_and_project_automation(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.press("a", false);
    let other = Automated::Pan(TrackId::OUTPUT);
    r.add_points(VOLUME, &[(0, -6.), (BEAT, -6.), (2 * BEAT, -6.)]);
    r.add_points(PAN, &[(BEAT, 0.5)]);
    r.add_points(other, &[(0, -0.75)]);
    let menu = Popup::Curve {
        track: FIRST,
        of: VOLUME,
        at: BEAT,
    };
    r.choose(menu, "Delete Redundant Automation Points");
    assert_eq!(r.ticks(VOLUME), [0, 2 * BEAT]);
    assert!(r.notice_text().contains("1 automation point"));
    r.cx.dispatch_action(commands::ThinAutomation);
    assert!(r.notice_text().contains("no redundant"));
    r.cx.dispatch_action(commands::DeleteVisibleAutomation);
    assert!(r.points(VOLUME).is_empty());
    assert_eq!(r.ticks(PAN), [BEAT]);
    r.cx.dispatch_action(commands::DeleteVisibleAutomation);
    assert!(r.notice_text().contains("no automation"));
    r.press("cmd-z", false);
    r.choose(menu, "Delete All Automation on Selected Track");
    assert!(r.points(VOLUME).is_empty() && r.points(PAN).is_empty());
    assert_eq!(r.ticks(other), [0]);
    r.press("cmd-z", false);
    r.cx.dispatch_action(commands::DeleteAllAutomation);
    assert!(r.points(VOLUME).is_empty() && r.points(PAN).is_empty() && r.points(other).is_empty());
    r.press("cmd-z", false);
    assert_eq!(r.ticks(VOLUME), [0, 2 * BEAT]);
    assert_eq!(r.ticks(other), [0]);
}

#[gpui::test]
fn points_at_both_borders_preserve_a_volume_ramp(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let title = r.title(BEAT, 0);
    r.click(title);
    r.press("right", false);
    let id = r.selected()[0];
    let (start, end) = r.project(|p| {
        let clip = p.clip(id).unwrap();
        (clip.start, clip.repeats_until)
    });
    let last = end + BAR;
    r.add_points(VOLUME, &[(0, -44.), (last, 3.)]);
    let old = r.project(|p| p.curve(VOLUME).unwrap().clone());
    let menu = Popup::Curve {
        track: FIRST,
        of: VOLUME,
        at: start,
    };
    r.choose(menu, "Create 1 Automation Point at Every Region Border");
    assert_eq!(r.ticks(VOLUME), [0, start, end, last]);
    r.choose(menu, "Create 2 Automation Points at Every Region Border");
    let ticks = r.ticks(VOLUME);
    assert_eq!(ticks.len(), 6);
    assert!(ticks[1] < start && ticks[4] > end);
    assert_eq!(&ticks[2..4], &[start, end]);
    let new = r.project(|p| p.curve(VOLUME).unwrap().clone());
    for tick in ticks
        .into_iter()
        .chain([start / 2, (start + end) / 2, end + BEAT])
    {
        close(new.at(tick as f64), old.at(tick as f64));
    }
    r.press("cmd-z", false);
    assert_eq!(r.ticks(VOLUME), [0, start, end, last]);
}

#[gpui::test]
fn zoom_leaves_the_extra_lane_usable_even_when_the_main_curve_is_hidden(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.press("a", false);
    r.triangle(0);
    for _ in 0..10 {
        r.press("cmd-up", false);
    }
    assert!(r.timeline(|t| t.viewport.track_height()) < 44.);
    let lanes = r.lanes(0);
    assert_eq!(lanes.len(), 1);
    assert_eq!(lanes[0].of, PAN);
    r.click(lanes[0].bounds.center());
    assert_eq!(r.ticks(PAN), [0]);
    for _ in 0..20 {
        r.press("cmd-down", false);
    }
    let center = r.timeline(|t| t.areas.lanes.center());
    r.scroll(center, point(px(0.), px(5000.)), Modifiers::default());
    let tall = r.lanes(0)[0];
    assert!(tall.bounds.size.height > px(300.));
    let at = r.on_curve(tall, BEAT, -40.);
    r.double_click(at);
    close(r.points(VOLUME)[1].value, -40.);
    assert_eq!(r.lanes(0)[1].bounds.size.height, px(LANE_HEIGHT));
}

#[gpui::test]
fn undo_during_a_drag_does_not_commit_the_preview_on_release(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let lane = r.pan_lane();
    r.add_points(PAN, &[(BEAT, -0.5)]);
    r.add_points(PAN, &[(3 * BEAT, 0.)]);
    let a = r.on_curve(lane, BEAT, -0.5);
    let b = r.on_curve(lane, 2 * BEAT, 0.5);
    r.drag_moves(a, b, Modifiers::default());
    r.press("cmd-z", false);
    r.lift(b);
    assert_eq!(r.ticks(PAN), [BEAT]);
    r.press("cmd-shift-z", false);
    assert_eq!(r.ticks(PAN), [BEAT, 3 * BEAT]);
    let fader = r.header(0, 200., 38.);
    let quiet = r.header(0, 160., 38.);
    r.drag_moves(fader, quiet, Modifiers::default());
    assert!(r.value(VOLUME) < -20.);
    r.press("cmd-z", false);
    r.lift(quiet);
    close(r.value(VOLUME), 0.);
    assert_eq!(r.ticks(PAN), [BEAT]);
    let line = r.on_curve(lane, 2 * BEAT, -0.5);
    r.drag_moves(line, b, Modifiers::default());
    r.press("a", false);
    r.lift(b);
    assert_eq!(r.ticks(PAN), [BEAT]);
}

#[gpui::test]
fn a_track_disappears_under_the_pointer_then_the_project_is_empty(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let lane = r.pan_lane();
    r.add_points(PAN, &[(BEAT, -0.5)]);
    let a = r.on_curve(lane, BEAT, -0.5);
    let b = r.on_curve(lane, 2 * BEAT, 0.5);
    r.drag_moves(a, b, Modifiers::default());
    r.document.update(r.cx, |w, cx| {
        w.edit(cx, |e| e.delete_tracks(&[FIRST])).unwrap();
    });
    r.cx.run_until_parked();
    assert!(r.timeline(|t| t.gesture.is_none() && !t.automation.has_selection()));
    r.lift(b);
    assert!(r.points(r.lanes(0)[0].of).is_empty());
    let from = r.header(0, 200., 38.);
    let to = r.header(0, 165., 38.);
    r.drag_moves(from, to, Modifiers::default());
    r.document.update(r.cx, |w, cx| {
        let all: Vec<_> = w.project().tracks_in_order().iter().map(|t| t.id).collect();
        w.edit(cx, |e| e.delete_tracks(&all)).unwrap();
    });
    r.cx.run_until_parked();
    assert!(r.timeline(|t| t.gesture.is_none()));
    r.lift(to);
    for _ in 0..2 {
        r.cx.dispatch_action(commands::ToggleAutomation);
    }
    r.double_click(b);
    r.cx.dispatch_action(commands::DeleteAllAutomation);
    assert_eq!(r.project(Project::track_count), 0);
    assert!(r.notice_text().contains("no automation"));
}

#[gpui::test]
fn a_bus_can_have_a_row_and_a_curve_but_no_regions(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let bus = r.document.update(r.cx, |w, cx| {
        let bus = w
            .edit(cx, |e| e.add_track(TrackKind::Bus, "", Some(FIRST)))
            .unwrap();
        w.select(Some(bus), vec![], cx);
        bus
    });
    r.choose(Popup::Track, "Show in Tracks Area");
    assert_eq!(r.project(|p| p.tracks_in_order()[1].id), bus);
    r.press("a", false);
    r.add_points(VOLUME, &[(BEAT, -6.)]);
    let selected = r.on_curve(r.lanes(0)[0], BEAT, -6.);
    r.click(selected);
    let name = r.header(1, 90., 15.);
    r.click(name);
    assert!(r.selected_ticks(VOLUME).is_empty());
    let at = r.at(BEAT, 1);
    r.click(at);
    assert_eq!(r.ticks(Automated::Volume(bus)), [0]);
    r.press("a", false);
    let from = r.at(BEAT, 0);
    let to = r.at(3 * BEAT, 1);
    r.drag(from, to);
    assert_eq!(r.clip(MIDI), (FIRST, 0));
    assert!(r.notice_text().contains("region"));
    r.click(from);
    r.press("cmd-c", false);
    r.click(at);
    assert_eq!(r.selected_track(), bus);
    r.press("cmd-v", false);
    assert!(r.notice_text().contains("region"));
    r.click_widget("tool-pencil");
    r.click(at);
    assert!(r.notice_text().contains("region"));
    assert!(
        !r.cx
            .update(|w, cx| w.is_action_available(&commands::ArmTrack, cx))
    );
    r.press("r", false);
    assert!(!r.transport().recording);
    assert!(r.notice_text().contains("track to record"));
    assert_eq!(r.project(|p| p.clips_on(bus).count()), 0);
    assert_eq!(r.project(|p| p.clips().len()), 40);
}

#[gpui::test]
fn dropping_an_audio_file_on_a_bus_imports_on_a_new_audio_track(cx: &mut TestAppContext) {
    use gpui::{ExternalPaths, FileDropEvent};
    let parts = support::Rig::without_project("bus-import");
    let path = parts.folder().join("Room.wav");
    moss_media_files::write_wav(
        &path,
        &[0.; 4800],
        moss_project_model::SAMPLE_RATE,
        1,
        moss_media_files::Format::Float32,
    )
    .unwrap();
    let mut session = Session::create(&parts.song(), parts.setup()).unwrap();
    let bus = session
        .edit(|e| e.add_track(TrackKind::Bus, "Room", None))
        .unwrap();
    let mut r = Rig::with(session, parts, cx);
    r.choose(Popup::Knob(Automated::Volume(bus)), "Show Automation");
    assert_eq!(r.selected_track(), bus);
    let row = r.project(|p| {
        p.tracks_in_order()
            .iter()
            .position(|t| t.id == bus)
            .unwrap()
    });
    let position = r.at(BEAT, row);
    let paths = ExternalPaths([path].into_iter().collect());
    r.cx.simulate_event(FileDropEvent::Entered { position, paths });
    r.cx.simulate_event(FileDropEvent::Pending { position });
    r.cx.simulate_event(FileDropEvent::Submit { position });
    let start = std::time::Instant::now();
    while r.project(|p| p.clips().len()) == 0 {
        assert!(start.elapsed() < support::LIMIT, "file did not arrive");
        std::thread::sleep(Duration::from_millis(2));
        r.tick();
    }
    r.project(|p| {
        let clip = p.clips().next().unwrap();
        assert_eq!(p.track(clip.track).unwrap().kind, TrackKind::Audio);
        assert_eq!(clip.start, BEAT);
        assert_ne!(clip.track, bus);
    });
}

/// An effect with many knobs, and more so a plug-in, has a field to find one.
#[gpui::test]
fn one_of_many_knobs_is_found_by_typing(cx: &mut TestAppContext) {
    use moss_project_session::Effect;
    let mut r = Rig::new(cx);
    let eq = r.document.update(r.cx, |w, cx| {
        w.with_session(cx, |session| {
            session.insert_effect(FIRST, Effect::Eq, None).unwrap()
        })
    });
    let knob = |name: &str| {
        let mut knobs = Effect::Eq.parameters().iter();
        let found = knobs.find(|p| format!("{} {}", p.group, p.name) == name);
        Automated::Knob(eq, found.unwrap().id)
    };
    r.add_points(knob("Band 5 Gain"), &[(0, 0.5)]);
    r.press("a", false);
    let parameters = Popup::Parameters {
        track: FIRST,
        lane: 0,
    };
    let names = |r: &mut Rig| {
        let popup = r.shell(|s| s.open_popup).unwrap();
        r.labels(popup)
    };
    r.choose(parameters, "1 EQ");
    r.frames();
    assert!(r.shell(|s| s.parameter_search.is_some()));
    assert_eq!(names(&mut r).len(), Effect::Eq.parameters().len());
    r.cx.simulate_input("GAIN 5");
    r.frames();
    assert_eq!(names(&mut r), ["Band 5 Gain ●"]);
    // The arrow keys mark what has been found, without leaving the field. The mark
    // goes when one types on, and Return takes the first one again.
    r.cx.simulate_keystrokes("backspace backspace down down space");
    r.frames();
    assert!(names(&mut r).len() > 2);
    r.cx.simulate_keystrokes("4 enter");
    r.frames();
    assert_eq!(r.shell(|s| s.open_popup), None);
    assert!(r.shell(|s| s.parameter_search.is_none()));
    assert_eq!(r.lanes(0)[0].of, knob("Band 4 Gain"));
    // The keys belong to the tracks area again.
    r.press("a", false);
    assert!(r.lanes(0).is_empty());

    r.press("a", false);
    r.choose(parameters, "1 EQ");
    r.frames();
    r.cx.simulate_keystrokes("escape");
    r.frames();
    assert_eq!(r.shell(|s| s.open_popup), None);
    assert_eq!(r.lanes(0)[0].of, knob("Band 4 Gain"));

    // Return opens the next menu. While it is held, nothing is chosen there.
    r.open_menu(parameters);
    let line = names(&mut r).iter().position(|name| name == "1 EQ");
    for _ in 0..=line.unwrap() {
        r.press("down", false);
    }
    r.press("enter", false);
    r.frames();
    let popup = r.shell(|s| s.open_popup);
    assert!(matches!(popup, Some(Popup::Knobs { .. })), "{popup:?}");
    r.press("enter", true);
    r.press("down", false);
    r.press("enter", true);
    assert_eq!(r.shell(|s| s.open_popup), popup);
    r.cx.simulate_input("GAIN");
    r.frames();
    let second = names(&mut r)[1].trim_end_matches(" ●").to_owned();
    r.cx.simulate_keystrokes("down down enter");
    r.frames();
    assert_eq!(r.shell(|s| s.open_popup), None);
    assert_eq!(r.lanes(0)[0].of, knob(&second));

    // The menu keeps the keys even if its field has lost the focus.
    r.choose(parameters, "1 EQ");
    r.frames();
    let shell = r.shell.clone();
    (r.cx).update(|window, cx| shell.read(cx).focus.clone().focus(window, cx));
    r.frames();
    r.press("space", false);
    assert!(!r.is_playing());
    r.press("escape", false);
    assert_eq!(r.shell(|s| s.open_popup), None);

    // A dialog from the menu bar takes the place of the menu, and then gives the
    // keys back to the tracks area.
    r.choose(parameters, "1 EQ");
    r.frames();
    r.cx.dispatch_action(crate::commands::GoToPosition);
    r.frames();
    assert_eq!(r.shell(|s| s.open_popup), None);
    r.cx.simulate_input("3");
    assert_eq!(r.typed(), "3");
    r.press("escape", false);
    r.frames();
    r.press("a", false);
    assert!(r.lanes(0).is_empty());
}

#[gpui::test]
fn a_removed_main_send_does_not_duplicate_the_volume_lane(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.choose(
        Popup::Sends {
            track: FIRST,
            send: None,
        },
        "New Bus",
    );
    let send = r.project(|p| p.sends(FIRST)[0].id);
    let level = Automated::Level(send);
    r.add_points(level, &[(0, -12.)]);
    r.press("a", false);
    r.triangle(0);
    r.choose(
        Popup::Parameters {
            track: FIRST,
            lane: 0,
        },
        "Send to Bus 1 ●",
    );
    let lanes = |r: &Rig| {
        r.lanes(0)
            .into_iter()
            .map(|lane| lane.of)
            .collect::<Vec<_>>()
    };
    assert_eq!(lanes(&r), [level, VOLUME]);
    r.choose(
        Popup::Sends {
            track: FIRST,
            send: Some(send),
        },
        "No Send",
    );
    assert_eq!(lanes(&r), [VOLUME]);
    r.press("cmd-z", false);
    assert_eq!(lanes(&r), [level, VOLUME]);
}

#[gpui::test]
fn dragging_a_selection_spanning_the_entire_song_stops_at_the_edges(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let lane = r.pan_lane();
    r.add_points(PAN, &[(0, 0.), (moss_project_model::MAX_TIME, 0.)]);
    let first = r.on_curve(lane, 0, 0.) + point(px(2.), px(0.));
    r.cx.simulate_click(first, Modifiers::alt());
    assert_eq!(r.selected_ticks(PAN), [0, moss_project_model::MAX_TIME]);
    let to = r.on_curve(lane, BEAT, 0.);
    r.drag(first, to);
    assert_eq!(r.ticks(PAN), [0, moss_project_model::MAX_TIME]);
}

const BENDS: Modifiers = Modifiers {
    control: true,
    shift: true,
    alt: false,
    platform: false,
    function: false,
};

impl Rig<'_> {
    fn dots(&mut self, lane: Lane) -> Vec<Point<Pixels>> {
        let shown = self.shown(lane);
        self.cx
            .read(|cx| self.timeline.read(cx).dots(&lane, &shown, cx))
    }

    fn shown(&mut self, lane: Lane) -> Vec<CurvePoint> {
        self.timeline
            .update(self.cx, |t, cx| t.shown_curve(&lane, cx).points)
    }

    fn bends(&mut self, of: Automated) -> Vec<f64> {
        self.points(of).iter().map(|p| p.bend.get()).collect()
    }

    /// Where the curve of the project is at this time.
    fn on_line(&mut self, lane: Lane, tick: Ticks) -> Point<Pixels> {
        let value = self.project(|p| p.curve(lane.of).unwrap().at(tick as f64));
        self.on_curve(lane, tick, value)
    }

    fn bend_course(&mut self, of: Automated, points: &[(Ticks, f64, f64)]) {
        let points = points.iter();
        let points = points.map(|&(tick, value, bend)| (tick, value, Bend::new(bend).unwrap()));
        let points: Vec<_> = points.collect();
        self.document.update(self.cx, |w, cx| {
            w.edit(cx, |e| e.add_course(of, &points)).unwrap();
        });
        self.cx.run_until_parked();
    }
}

#[gpui::test]
fn the_dot_bends_a_line_and_a_double_click_makes_it_straight(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let lane = r.pan_lane();
    r.add_points(PAN, &[(0, -1.), (8 * BEAT, 1.)]);
    let before = r.points(PAN);
    let steps = r.history_len();
    let middle = r.on_curve(lane, 4 * BEAT, 0.);
    let dots = r.dots(lane);
    assert_eq!(dots.len(), 1);
    assert!((dots[0] - middle).magnitude() < 0.5);
    let up = middle - point(px(0.), px(8.));
    r.drag_moves(middle, up, Modifiers::default());
    // The line and its dot follow the hand, and the project waits for the release.
    let label = r.timeline(|t| t.bend_label(&lane)).unwrap();
    assert_eq!(label.0, up);
    let percent: f64 = label.1["Bend  +".len()..label.1.len() - 2].parse().unwrap();
    assert!((r.dots(lane)[0] - up).magnitude() < 0.5);
    assert_eq!(r.points(PAN), before);
    r.lift(up);
    assert_eq!(r.bends(PAN), [percent / 100., 0.]);
    assert!((r.on_line(lane, 4 * BEAT) - up).magnitude() < 0.5);
    assert_eq!(r.ticks(PAN), [0, 8 * BEAT]);
    assert_eq!(r.history_len(), steps + 1);

    // Somebody else puts a point into the line, so there is no such line any more.
    let held = r.bends(PAN);
    let further = up - point(px(0.), px(5.));
    r.drag_moves(up, further, Modifiers::default());
    r.add_points(PAN, &[(BEAT, 0.)]);
    assert!(r.timeline(|t| t.gesture.is_none()));
    r.lift(further);
    r.press("cmd-z", false);
    assert_eq!(r.bends(PAN), held);
    // Or they move its end.
    let mut end = r.points(PAN)[1];
    r.drag_moves(up, further, Modifiers::default());
    end.tick = 0;
    r.document.update(r.cx, |w, cx| {
        w.edit(cx, |e| e.change_points(PAN, &[end], "Move"))
            .unwrap();
    });
    r.lift(further);
    assert_eq!(r.bends(PAN), held);
    r.press("cmd-z", false);

    // As far as it goes, and back near the middle, where it is straight again.
    let far = middle - point(px(0.), px(500.));
    r.drag(up, far);
    assert_eq!(r.bends(PAN), [1., 0.]);
    let dot = r.dots(lane)[0];
    r.drag(dot, middle + point(px(0.), px(1.)));
    assert_eq!(r.points(PAN), before);

    r.drag(middle, up);
    let dot = r.dots(lane)[0];
    r.double_click(dot);
    assert_eq!(r.points(PAN), before);
    r.press("cmd-z", false);
    assert_eq!(r.bends(PAN), [percent / 100., 0.]);
    // A click alone does nothing, and beside the dot it still makes a point.
    let steps = r.history_len();
    r.click(dot);
    assert_eq!(r.history_len(), steps);
    let beside = r.on_line(lane, 6 * BEAT);
    r.click(beside);
    assert_eq!(r.ticks(PAN), [0, 6 * BEAT, 8 * BEAT]);
    r.press("cmd-z", false);

    // A double-click on the line only makes a point, also if the dot of a part is there then.
    r.timeline.update(r.cx, |t, _| t.grid.snap = Snap::Bar);
    let at = r.on_line(lane, 41 * BEAT / 20);
    r.double_click(at);
    assert_eq!(r.ticks(PAN), [0, BAR, 2 * BAR]);
    assert!((r.dots(lane)[0] - at).magnitude() < 6.);
    assert!(r.bends(PAN)[0] > 0.);
    assert_eq!(r.selected_ticks(PAN), [BAR]);
}

#[gpui::test]
fn a_line_stays_in_the_hand_while_somebody_else_bends_the_next_one(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let lane = r.pan_lane();
    r.add_points(PAN, &[(0, -1.), (4 * BEAT, 1.), (8 * BEAT, -1.)]);
    let dot = r.dots(lane)[0];
    let up = dot - point(px(0.), px(8.));
    r.drag_moves(dot, up, Modifiers::default());
    let mut next = r.points(PAN)[1];
    next.bend = Bend::new(0.5).unwrap();
    r.document.update(r.cx, |w, cx| {
        w.edit(cx, |e| e.change_points(PAN, &[next], "Bend Automation"))
            .unwrap();
    });
    r.lift(up);
    let bends = r.bends(PAN);
    assert!(bends[0] > 0., "{bends:?}");
    assert_eq!(bends[1..], [0.5, 0.]);
}

/// The line belongs to the track, so a join neither moves it nor takes it out of the hand. Then
/// the new region takes it along like any other.
#[gpui::test]
fn a_bend_in_the_hand_survives_a_join_and_moves_with_the_new_region(cx: &mut TestAppContext) {
    let (mut r, drums) = takes::record_after_drums(cx, 0.75);
    let volume = Automated::Volume(r.clip(drums).0);
    r.move_automation(MoveAutomation::Always);
    r.bend_course(volume, &[(0, -30., 0.5), (3 * BAR, 0., 0.)]);
    r.press("cmd-a", false);
    r.press("cmd-j", false);
    r.press("a", false);
    let lane = r.lanes(0)[0];
    assert_eq!(lane.of, volume);
    let dot = r.dots(lane)[0];
    // Past the middle, where the line would be straight.
    let down = dot + point(px(0.), px(14.));
    r.drag_moves(dot, down, Modifiers::default());
    // The press on the line has let go of the regions.
    assert_eq!(r.selected(), []);
    takes::finish_join(&mut r);
    assert_eq!(r.project(|p| p.clips().count()), 1);
    assert!(r.timeline(|t| t.gesture.is_some()));
    assert_eq!(r.bends(volume), [0.5, 0.]);
    r.lift(down);
    let bent = r.points(volume);
    assert!(bent[0].bend.get() < -0.1, "{bent:?}");

    r.press("a", false);
    let region = r.at(BEAT, 0);
    r.click(region);
    let [joined] = r.selected()[..] else {
        panic!("{:?}", r.selected())
    };
    let heights = |r: &mut Rig, from: Ticks| {
        let ticks = (1..2 * BAR).step_by(77);
        r.project(|p| {
            let curve = p.curve(volume).unwrap();
            ticks
                .map(|t| curve.at((from + t) as f64))
                .collect::<Vec<_>>()
        })
    };
    let before = heights(&mut r, 0);
    r.press("alt-right", false);
    assert!(!r.asks());
    let start = r.clip(joined).1;
    assert!(start > 0);
    for (now, was) in heights(&mut r, start).into_iter().zip(before) {
        close(now, was);
    }
    r.press("cmd-z", false);
    assert_eq!(r.points(volume), bent);
}

#[gpui::test]
fn control_and_shift_bend_a_line_beside_its_dot_as_in_logic(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let lane = r.pan_lane();
    r.add_points(PAN, &[(0, 1.), (8 * BEAT, -1.)]);
    let from = r.on_line(lane, 2 * BEAT);
    let to = from + point(px(0.), px(6.));
    // On the Mac GPUI makes the press and the release ones of the right button without ⌃.
    for button in [MouseButton::Left, MouseButton::Right] {
        let held = match button {
            MouseButton::Left => BENDS,
            _ => Modifiers::shift(),
        };
        r.cx.simulate_mouse_down(from, button, held);
        r.cx.simulate_mouse_move(to, MouseButton::Left, BENDS);
        r.cx.simulate_mouse_up(to, button, held);
        r.frames();
        assert_eq!(r.shell(|s| s.open_popup), None);
        assert!(r.bends(PAN)[0] > 0.);
        assert!((r.on_line(lane, 2 * BEAT) - to).magnitude() < 0.5);
        assert_eq!(r.ticks(PAN), [0, 8 * BEAT]);
        assert!(r.timeline(|t| t.gesture.is_none()));
        r.press("cmd-z", false);
        assert_eq!(r.bends(PAN), [0., 0.]);
    }
    // Pressed later, the keys still mean the finest grid for a new point.
    r.drag_moves(from, to, BENDS);
    r.lift(to);
    assert_eq!(r.ticks(PAN).len(), 3);
    assert_eq!(r.bends(PAN), [0., 0., 0.]);
    r.press("cmd-z", false);
    // Without a drag the right button opens the menu as ever, for the selected points.
    let ends = [0, 8 * BEAT].map(|tick| r.on_line(lane, tick));
    r.click(ends[0]);
    r.cx.simulate_click(ends[1], Modifiers::shift());
    r.cx.simulate_mouse_down(from, MouseButton::Right, Modifiers::shift());
    r.cx.simulate_mouse_up(from, MouseButton::Right, Modifiers::shift());
    r.frames();
    assert!(r.shell(|s| s.open_popup).is_some());
    assert_eq!(r.selected_ticks(PAN), [0, 8 * BEAT]);
    r.press("escape", false);
    // Right at a point they mean the point.
    let near = r.on_line(lane, 8 * BEAT - 2 * T);
    for (at, bends) in [(near, false), (from, true)] {
        let press = MouseDownEvent {
            button: MouseButton::Right,
            position: at,
            modifiers: Modifiers::shift(),
            ..Default::default()
        };
        let is_bend = (r.timeline).update(r.cx, |t, cx| t.bends_with_keys(&press, cx));
        assert_eq!(is_bend, bends);
    }
}

/// The release would bend the line in the other song.
#[gpui::test]
fn a_line_that_is_bent_with_the_right_button_keeps_the_song_open(cx: &mut TestAppContext) {
    let mut r = alternatives::demo_song(cx);
    let lane = r.pan_lane();
    r.add_points(PAN, &[(0, 1.), (8 * BEAT, -1.)]);
    let from = r.on_line(lane, 2 * BEAT);
    let to = from + point(px(0.), px(6.));
    r.cx.simulate_mouse_down(from, MouseButton::Right, Modifiers::shift());
    r.open_alternative(ChangeId::MAIN);
    assert!(r.told().unwrap().contains("Let go"));
    r.cx.simulate_mouse_move(to, MouseButton::Left, BENDS);
    r.open_alternative(ChangeId::MAIN);
    assert_eq!(r.open_name(), "Slow");
    assert!(r.told().unwrap().contains("Let go"));
    // The other button does not count as letting go.
    r.click_and_draw("alternative-tab-0");
    assert_eq!(r.open_name(), "Slow");
    r.told();
    r.cx.simulate_mouse_up(to, MouseButton::Right, Modifiers::shift());
    assert!(r.bends(PAN)[0] > 0.);
    r.open_alternative(ChangeId::MAIN);
    assert_eq!((r.told(), r.open_name()), (None, "Main".into()));
}

#[gpui::test]
fn another_button_does_not_take_a_drag_away(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let lane = r.pan_lane();
    r.add_points(PAN, &[(0, 1.), (8 * BEAT, -1.)]);
    let line = r.on_line(lane, 2 * BEAT);
    let [end, dot] = [8, 4].map(|beat| r.on_line(lane, beat * BEAT));
    let middle = point(px(0.), dot.y - end.y);
    for (from, half, to) in [(end, middle / 2., middle), (dot, middle / 4., middle / 2.)] {
        r.drag_moves(from, from + half, Modifiers::default());
        r.cx.simulate_mouse_down(line, MouseButton::Right, Modifiers::shift());
        r.cx.simulate_mouse_up(line, MouseButton::Right, Modifiers::shift());
        r.cx.simulate_mouse_move(from + to, MouseButton::Left, Modifiers::default());
        r.lift(from + to);
        assert_eq!(r.shell(|s| s.open_popup), None);
        let now = r.on_line(lane, if from == end { 8 * BEAT } else { 4 * BEAT });
        assert!((now - from - to).magnitude() < 0.5, "{from:?}: {now:?}");
        r.press("cmd-z", false);
    }
}

/// On the Mac GPUI makes every release with ⌃ one of the right button without ⌃.
#[gpui::test]
fn a_fine_drag_ends_while_control_is_still_held(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let lane = r.pan_lane();
    r.add_points(PAN, &[(0, 1.), (8 * BEAT, -1.)]);
    let old = r.points(PAN);
    let (button, modifiers) = if cfg!(target_os = "macos") {
        (MouseButton::Right, Modifiers::default())
    } else {
        (MouseButton::Left, Modifiers::control())
    };
    for beat in [8, 4] {
        let from = r.on_line(lane, beat * BEAT);
        let to = from - point(px(0.), px(20.));
        r.drag_moves(from, to, Modifiers::control());
        r.cx.simulate_mouse_up(to, button, modifiers);
        assert!(r.timeline(|t| t.gesture.is_none()), "at beat {beat}");
        assert_ne!(r.points(PAN), old);
        assert_eq!(r.shell(|s| s.open_popup), None);
        r.press("cmd-z", false);
        assert_eq!(r.points(PAN), old);
    }
}

#[cfg(not(target_os = "macos"))]
#[gpui::test]
fn the_right_button_does_not_end_a_fine_bend(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let lane = r.pan_lane();
    r.bend_course(PAN, &[(0, -1., 0.5), (8 * BEAT, 1., 0.)]);
    let old = r.points(PAN);
    let dot = r.dots(lane)[0];
    let halfway = dot - point(px(0.), px(10.));
    let end = dot - point(px(0.), px(20.));
    let fine = Modifiers::control();
    r.drag_moves(dot, halfway, fine);
    let halfway_bend = r.shown(lane)[0].bend.get();
    assert!(halfway_bend > old[0].bend.get());
    r.cx.simulate_mouse_down(halfway, MouseButton::Right, fine);
    r.cx.simulate_mouse_up(halfway, MouseButton::Right, fine);
    assert!(r.timeline(|t| t.gesture.is_some()));
    assert_eq!(r.points(PAN), old);
    assert_eq!(r.shell(|s| s.open_popup), None);

    r.cx.simulate_mouse_move(end, MouseButton::Left, fine);
    r.cx.simulate_mouse_up(end, MouseButton::Left, fine);
    assert!(r.timeline(|t| t.gesture.is_none()));
    assert!(r.bends(PAN)[0] > halfway_bend);
    r.press("cmd-z", false);
    assert_eq!(r.points(PAN), old);
}

#[gpui::test]
fn new_points_and_copies_keep_the_shape_of_bent_lines(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let lane = r.pan_lane();
    r.bend_course(
        PAN,
        &[(0, -1., 0.5), (4 * BEAT, 1., -0.5), (8 * BEAT, -1., 0.)],
    );
    let old = r.points(PAN);
    let at = r.on_line(lane, 3 * BEAT);
    let course = |r: &mut Rig| [BEAT, 2 * BEAT, 7 * BEAT / 2].map(|tick| r.pan_at(tick));
    let before = course(&mut r);
    r.cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
    let shown = r.shown(lane);
    r.lift(at);
    assert_eq!(r.ticks(PAN), [0, 3 * BEAT, 4 * BEAT, 8 * BEAT]);
    for (now, then) in course(&mut r).into_iter().zip(before) {
        close(now, then);
    }
    // What the hand saw before the release is what it got.
    for (seen, made) in shown.iter().zip(r.points(PAN)) {
        assert_eq!((seen.tick, seen.value), (made.tick, made.value));
        close(seen.bend.get(), made.bend.get());
    }
    r.press("cmd-z", false);
    assert_eq!(r.points(PAN), old);

    // The first two points go along with the line between them. The one to the third stays.
    let first = r.on_curve(lane, 0, -1.);
    let second = r.on_curve(lane, 4 * BEAT, 1.);
    r.click(first);
    r.cx.simulate_click(second, Modifiers::shift());
    r.press("cmd-c", false);
    let to = r.on_curve(lane, 10 * BEAT, -1.);
    r.modified_drag(first, to, Modifiers::alt());
    assert_eq!(r.ticks(PAN)[3..], [10 * BEAT, 14 * BEAT]);
    assert_eq!(r.bends(PAN), [0.5, -0.5, 0., 0.5, 0.]);
    r.press("cmd-z", false);
    r.cx.simulate_keystrokes(&crate::commands::pressed(". . . . cmd-v"));
    assert_eq!(r.bends(PAN), [0.5, -0.5, 0., 0.5, 0.]);

    // Mute only switches, so the points come without the bend.
    r.choose(
        Popup::Parameters {
            track: FIRST,
            lane: 0,
        },
        "Mute",
    );
    let mute = Automated::Mute(FIRST);
    r.press("cmd-v", false);
    assert_eq!(r.points(mute).len(), 2);
    assert!(r.dots(r.lanes(0)[0]).is_empty());
}

#[gpui::test]
fn only_lines_with_room_that_go_up_or_down_have_a_dot(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let lane = r.pan_lane();
    r.add_points(
        PAN,
        &[
            (0, 0.),
            (4 * BEAT, 0.),
            (4 * BEAT + BEAT / 4, 1.),
            (9 * BEAT, -1.),
        ],
    );
    let dots = r.dots(lane);
    assert_eq!(dots.len(), 1);
    let last = r.on_curve(lane, (4 * BEAT + BEAT / 4 + 9 * BEAT) / 2, 0.);
    assert!((dots[0] - last).magnitude() < 0.5);
    // Short lines can be bent with the keys, and level ones not at all.
    let short = r.on_line(lane, 4 * BEAT + BEAT / 8);
    r.modified_drag(short, short - point(px(0.), px(9.)), BENDS);
    assert_eq!(r.points(PAN).len(), 4);
    assert!(r.bends(PAN)[1] > 0.);
    let level = r.on_line(lane, 2 * BEAT);
    r.modified_drag(level, level - point(px(0.), px(9.)), BENDS);
    assert_eq!(r.points(PAN).len(), 5);
}

/// The first of its two points can be the last one that a region plays, and the second that
/// of the next region.
#[gpui::test]
fn a_jump_has_nothing_to_bend(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let lane = r.pan_lane();
    r.add_points(PAN, &[(4 * BEAT, -1.), (4 * BEAT + 1, 1.)]);
    let half_a_tick = 0.5 / r.timeline(|t| t.viewport.ticks_per_px());
    let middle = r.on_curve(lane, 4 * BEAT, 0.) + point(px(half_a_tick as f32), px(0.));
    let press = MouseDownEvent {
        button: MouseButton::Right,
        position: middle,
        modifiers: Modifiers::shift(),
        ..Default::default()
    };
    assert!(!(r.timeline).update(r.cx, |t, cx| t.bends_with_keys(&press, cx)));
}

#[gpui::test]
fn in_regions_a_dot_is_between_two_points_of_one_region(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let mut lane = r.pan_lane();
    let (second, organ) = r.document.update(r.cx, |w, cx| {
        w.edit(cx, |e| {
            let old: Vec<_> = e.project().clips_on(FIRST).map(|clip| clip.id).collect();
            e.delete_clips(&old)?;
            e.add_midi_clip(FIRST, 0, 2 * BAR, "First")?;
            let second = e.add_midi_clip(FIRST, 2 * BAR, 2 * BAR, "Second")?;
            let organ = moss_project_model::Device::Plugin(support::instrument());
            Ok((second, e.add_slot(FIRST, organ, None, None)?))
        })
        .unwrap()
    });
    lane.of = Automated::Parameter(organ, 1);
    let ends = [
        (0, 0.),
        (BAR, 1.),
        (2 * BAR, 0.2),
        (2 * BAR + 7 * BEAT, 0.9),
    ];
    r.add_points(lane.of, &ends);
    let middles = [BAR / 2, 2 * BAR + 7 * BEAT / 2].map(|tick| r.at(tick, 0).x);
    let dots = r.dots(lane);
    assert_eq!(dots.len(), 2);
    for (dot, x) in dots.iter().zip(middles) {
        assert!((dot.x - x).abs() < px(0.5));
    }
    // Now the second one takes over between the points of the first, and the last of them
    // is between its own. Nobody hears a line from there.
    r.document.update(r.cx, |w, cx| {
        let target = ClipTarget {
            clip: second,
            track: FIRST,
            start: 3 * BEAT,
        };
        w.edit(cx, |e| e.move_clips(&[target])).unwrap();
    });
    assert_eq!(r.dots(lane), []);
}

#[test]
fn a_bent_line_is_drawn_round_and_a_straight_one_with_its_ends() {
    let line = |bend| {
        [(0, -60., bend), (1000, 0., 0.)].map(|(tick, value, bend)| CurvePoint {
            id: moss_project_model::PointId::from_raw(1),
            tick,
            value,
            bend: Bend::new(bend).unwrap(),
        })
    };
    let straight = course(&line(0.), VOLUME, 0., 1000., 2.);
    assert!(straight.len() <= 4);
    for bend in [-1., 0.6, 1.] {
        let points = line(bend);
        let drawn = course(&points, VOLUME, 100.5, 900.5, 2.);
        assert_eq!((drawn[0].0, drawn.last().unwrap().0), (100.5, 900.5));
        assert!(
            drawn
                .windows(2)
                .all(|w| w[0].0 < w[1].0 && w[1].0 - w[0].0 <= 2.)
        );
        let (low, high) = (VOLUME.height(-60.), VOLUME.height(0.));
        for (tick, height) in drawn {
            let way = Bend::new(bend).unwrap().way(tick / 1000.);
            close(height, low + (high - low) * way);
        }
    }
}
