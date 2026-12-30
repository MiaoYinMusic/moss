//! The dot in the display that lights up when a MIDI keyboard sends something.

use moss_midi_input::Message;

use super::*;
use crate::widgets::theme;

const NOTE: Message = Message::NoteOn {
    key: 60,
    velocity: 90,
};

fn send(parts: &support::Rig, message: Message) {
    parts.keyboards.inject(moss_project_session::MidiEvent {
        source: 1,
        host_time: 1,
        channel: 0,
        message,
    });
}

impl Rig<'_> {
    /// Lets the window look after itself for so long, every 10 ms.
    fn pass(&mut self, millis: u64) {
        let time = Duration::from_millis(millis);
        self.cx.executor().advance_clock(time);
        self.cx.run_until_parked();
    }

    /// What a screen reader finds at the dot in the last frame, and the number of that frame.
    fn midi_dot(&mut self) -> (serde_json::Value, u64) {
        let tree = (self.cx).update(|window, _| window.debug_a11y_tree_json().unwrap());
        let tree: serde_json::Value = serde_json::from_str(&tree).unwrap();
        let mut nodes = tree["nodes"].as_object().unwrap().values();
        let dot = nodes.find(|node| node["aria"]["label"] == "MIDI Activity");
        let dot = dot.map_or(serde_json::Value::Null, |node| node["aria"].clone());
        (dot, tree["frame"]["frame_number"].as_u64().unwrap())
    }

    /// What the dot says in the last frame, and the number of that frame.
    fn midi_light(&mut self) -> (Option<String>, u64) {
        let (dot, frame) = self.midi_dot();
        (dot["description"].as_str().map(str::to_owned), frame)
    }

    /// Whether the dot is painted in the color of what is on.
    fn midi_dot_is_green(&mut self) -> bool {
        let button = self.cx.debug_bounds(Popup::Display.id()).unwrap();
        self.cx.update(|window, _| {
            let quads = window.painted_quads();
            let mut dot = quads.iter().filter(|quad| {
                let bounds = quad.bounds.map(|v| px(v.0 / window.scale_factor()));
                bounds.size == size(px(5.0), px(5.0)) && button.contains(&bounds.center())
            });
            let color = dot.next().expect("a dot").background.as_solid();
            color == Some(theme::accent())
        })
    }

    /// Whether the button of the display says this to somebody who rests on it.
    fn display_says(&mut self, tip: &'static str) -> bool {
        let button = self.center(Popup::Display.id());
        (self.cx).simulate_mouse_move(button, None, Modifiers::default());
        self.pass(1000);
        self.is_shown(tip)
    }
}

/// A window that stands still, for somebody who uses a screen reader.
fn at_rest<'a>(parts: support::Rig, cx: &'a mut TestAppContext) -> Rig<'a> {
    let session = Session::with_editor(demo::editor(40, 7), parts.setup()).unwrap();
    let mut r = Rig::with(session, parts, cx);
    r.cx.simulate_accessibility_activation();
    let started = std::time::Instant::now();
    // The demo looks for its sounds first.
    for is_idle in [false, true] {
        while r.shell(|shell| shell.jobs.is_idle()) != is_idle {
            assert!(started.elapsed() < support::LIMIT);
            r.tick();
        }
    }
    r
}

#[gpui::test]
fn midi_lights_the_display_for_a_moment(cx: &mut TestAppContext) {
    let parts = support::Rig::without_project("window");
    // The keyboards are older than the window: they have played in another song.
    send(&parts, NOTE);
    let mut r = at_rest(parts, cx);
    let places = |r: &mut Rig| ["lcd", Popup::Display.id()].map(|id| r.cx.debug_bounds(id));
    let before = places(&mut r);
    let (state, frame) = r.midi_light();
    assert_eq!(state.as_deref(), Some("None"));
    assert!(!r.midi_dot_is_green());
    r.pass(200);
    assert_eq!(r.midi_light(), (Some("None".into()), frame));

    // No instrument gets a program change, but it has arrived.
    for (message, frame) in [(NOTE, frame), (Message::ProgramChange(1), frame + 2)] {
        send(&r.parts, message);
        r.pass(20);
        assert_eq!(r.midi_light(), (Some("Receiving".into()), frame + 1));
        assert!(r.midi_dot_is_green());
        assert_eq!(places(&mut r), before);
        r.pass(100);
        assert_eq!(r.midi_light(), (Some("Receiving".into()), frame + 1));
        // It goes out after 150 ms, and then nothing is drawn any more.
        for millis in [60, 1000] {
            r.pass(millis);
            assert_eq!(r.midi_light(), (Some("None".into()), frame + 2));
        }
        assert!(!r.midi_dot_is_green());
    }

    // Musical Typing needs no cable.
    r.press("cmd-k", false);
    r.press("a", false);
    r.pass(20);
    assert_eq!(r.midi_light().0.as_deref(), Some("None"));
    assert!(r.display_says("What the display shows.\nThe dot lights up when MIDI arrives."));
}

/// It reads a new name or a new value aloud, and would talk into what somebody plays.
#[gpui::test]
fn a_screen_reader_hears_of_the_light_only_if_it_asks(cx: &mut TestAppContext) {
    let mut r = at_rest(support::Rig::without_project("window"), cx);
    let [dark, lit] = [None, Some(NOTE)].map(|message| {
        message.inspect(|message| send(&r.parts, *message));
        r.pass(20);
        let (mut dot, _) = r.midi_dot();
        let state = dot.as_object_mut().unwrap().remove("description");
        (dot, state)
    });
    assert_eq!(lit.0, dark.0);
    assert_eq!(
        (dark.1, lit.1),
        (Some("None".into()), Some("Receiving".into()))
    );
}

#[gpui::test]
fn many_notes_are_one_long_light(cx: &mut TestAppContext) {
    let mut r = at_rest(support::Rig::without_project("window"), cx);
    let (_, frame) = r.midi_light();
    let knob = Message::Control {
        controller: 1,
        value: 64,
    };
    // Sixteenths at 120 bpm, and then a knob that is turned.
    for (message, times, apart) in [(NOTE, 8, 125), (knob, 200, 5)] {
        for _ in 0..times {
            send(&r.parts, message);
            r.pass(apart);
            assert_eq!(r.midi_light(), (Some("Receiving".into()), frame + 1));
        }
    }
    r.pass(1000);
    assert_eq!(r.midi_light(), (Some("None".into()), frame + 2));
}

/// Where Moss cannot hear any, a dot would say that nothing arrives.
#[cfg(not(target_os = "macos"))]
#[gpui::test]
fn without_midi_inputs_the_display_has_no_dot(cx: &mut TestAppContext) {
    let mut parts = support::Rig::without_project("window");
    parts.keyboards = Rc::new(moss_project_session::Keyboards::open());
    let mut r = at_rest(parts, cx);
    let button = r.cx.debug_bounds(Popup::Display.id()).unwrap();
    assert_eq!(button.size.width, px(20.0));
    assert_eq!(r.midi_light().0, None);
    assert!(r.display_says("What the display shows"));
}
