//! A pad gets another sound, the pad of a kit or what is on another pad.

use super::sounds::{GROUPS, KITS, SOUNDS, kits, of_pad};
use super::tests::*;
use super::*;
use crate::effect_panel::family::tests::{key, page_key};
use crate::effect_panel::tests::{center, click, line_in_focus, name_in_focus, tab_until};
use gpui::{Modifiers, MouseButton, TestAppContext, VisualTestContext};
use moss_project_model::UndoScope;
use moss_project_session::drums::NAMES;
use parts::over::Card;

const SNARE: usize = 1;

fn leaked(name: String) -> &'static str {
    String::leak(name)
}

impl Stand {
    /// The window hears of more than numbers: another preset, or a device that is gone.
    fn tick(&mut self, cx: &mut VisualTestContext) {
        let changed = self.desk.rig.tick();
        cx.update(|_, cx| self.desk.effects.changed(&self.desk.rig, &changed, cx));
        paint(cx);
    }

    fn panel(&self, cx: &VisualTestContext) -> Entity<Panel> {
        cx.read(|cx| {
            self.panels
                .read(cx)
                .get(self.slot.raw())
                .unwrap()
                .panel
                .clone()
        })
    }

    fn choose(&mut self, pad: usize, cx: &mut VisualTestContext) {
        self.panel(cx)
            .update(cx, |panel, cx| choose(panel, pad, cx));
        self.settle(cx);
    }

    fn has_card(&self, card: &'static Card, cx: &VisualTestContext) -> bool {
        cx.read(|cx| self.panel_ref(cx).has_card(card))
    }

    fn panel_ref<'a>(&self, cx: &'a App) -> &'a Panel {
        let panels = self.panels.read(cx);
        panels.get(self.slot.raw()).unwrap().panel.read(cx)
    }

    /// Opens the card with the field of the chosen pad.
    fn open_sounds(&mut self, cx: &mut VisualTestContext) {
        let id = cx.read(|cx| knob(self.panel_ref(cx).open, Of::Sound));
        click(cx, leaked(format!("knob-{id}")));
        self.settle(cx);
        self.settle(cx);
        assert!(self.has_card(&SOUNDS, cx));
    }

    /// The line that is lit in the open card.
    fn line(&self, cx: &VisualTestContext) -> usize {
        let line = |cx: &App| {
            let panel = self.panel_ref(cx);
            let card = panel.layers.open_card().expect("a card is open");
            (card.chosen)(panel, cx).expect("a line is lit")
        };
        cx.read(line)
    }

    fn press(&mut self, name: &'static str, cx: &mut VisualTestContext) -> Vec<PanelEvent> {
        let event = key(name);
        assert!(page_key(cx, &self.panels, &event), "{name}");
        self.settle(cx)
    }

    fn escape(&mut self, cx: &mut VisualTestContext) {
        assert!(self.panels.update(cx, |panels, cx| panels.escape(cx)));
        self.settle(cx);
    }

    /// What the song has on a pad.
    fn pad(&self, pad: usize) -> Vec<f64> {
        knobs_of_pad(pad).map(|id| self.knob(id)).into()
    }
}

fn values_of(kit: usize, pad: usize) -> Vec<f64> {
    let numbers = of_pad(&kits()[kit], pad).into_iter();
    numbers.map(|(_, value)| value).collect()
}

fn are_near(a: &[f64], b: &[f64]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-3)
}

#[test]
fn every_sound_is_in_one_group() {
    let groups = GROUPS.into_iter().flatten();
    let mut all: Vec<_> = groups.flat_map(|(_, sounds)| *sounds).copied().collect();
    all.sort_unstable();
    assert_eq!(all, (0..NAMES.len()).collect::<Vec<_>>());
}

#[gpui::test]
fn trying_ten_sounds_is_one_step_to_undo(cx: &mut TestAppContext) {
    for layout in SIZES {
        let (mut stand, cx) = Stand::new(cx, layout);
        stand.choose(SNARE, cx);
        let (steps, before) = (stand.steps(), stand.pad(SNARE));
        stand.open_sounds(cx);
        assert_eq!(NAMES[stand.line(cx)], "Studio Snare");
        let id = knobs_of_pad(SNARE)[Of::Sound as usize];
        let hit = PanelEvent::Play(stand.slot.raw(), PADS[SNARE].0, Some(USUAL_VELOCITY));
        for n in 1..=10 {
            let told = stand.press(if n < 5 { "down" } else { "up" }, cx);
            assert!(told.contains(&hit), "one hears what one tries: {told:?}");
            assert_eq!(stand.steps(), steps);
        }
        assert_eq!(stand.knob(id), 3., "four down and six up");
        assert_eq!(NAMES[stand.line(cx)], "Hard Kick");
        stand.press("enter", cx);
        assert!(!stand.has_card(&SOUNDS, cx));
        assert_eq!((stand.knob(id), stand.steps()), (3., steps + 1));
        stand.desk.rig.undo(UndoScope::Everything).unwrap();
        assert_eq!(stand.pad(SNARE), before);
    }
}

#[gpui::test]
fn escape_brings_the_sound_back(cx: &mut TestAppContext) {
    let (mut stand, cx) = Stand::new(cx, LARGE);
    let (steps, before) = (stand.steps(), stand.pad(0));
    stand.open_sounds(cx);
    stand.press("down", cx);
    assert_ne!(stand.pad(0), before);
    stand.escape(cx);
    assert!(!stand.has_card(&SOUNDS, cx));
    assert_eq!((stand.pad(0), stand.steps()), (before.clone(), steps));
    // The same with a whole pad.
    stand.open_sounds(cx);
    click(cx, "Sounds-1");
    stand.settle(cx);
    stand.settle(cx);
    assert!(stand.has_card(&KITS, cx));
    for _ in 0..3 {
        stand.press("down", cx);
    }
    assert!(are_near(&stand.pad(0), &values_of(3, 0)));
    stand.escape(cx);
    assert_eq!((stand.pad(0), stand.steps()), (before, steps));
}

/// The preset of the song can be gone, and then nothing says what the pad had.
#[gpui::test]
fn reset_without_a_preset_leaves_what_one_tries(cx: &mut TestAppContext) {
    let (mut stand, cx) = Stand::new(cx, LARGE);
    let slot = stand.slot;
    // No other preset has these knobs, either.
    let turned = (knobs_of_pad(3)[Of::Tune as usize], Some(5.));
    let gone = |e: &mut moss_project_model::Editor| {
        e.set_preset_name(slot, "Gone")?;
        e.turn_knobs(slot, &[turned])
    };
    stand.desk.rig.edit(gone).unwrap();
    stand.tick(cx);
    assert!(cx.read(|cx| {
        let all = sounds::commands(stand.panel_ref(cx), 0, cx);
        all.iter().all(|command| command.name != "Reset Pad")
    }));
    let (steps, before) = (stand.steps(), stand.pad(0));
    stand.open_sounds(cx);
    stand.press("down", cx);
    click(cx, "reset-pad");
    stand.settle(cx);
    stand.escape(cx);
    assert_eq!((stand.pad(0), stand.steps()), (before, steps));
    assert_eq!(stand.desk.rig.held_knobs().count(), 0);
}

/// Every way out of the card ends what one tries, and says whether the song gets it.
#[gpui::test]
fn whatever_closes_the_card_ends_what_one_tries(cx: &mut TestAppContext) {
    type Way = fn(&mut Stand, &mut VisualTestContext);
    let ways: [(&str, bool, Way); 7] = [
        ("the cross", true, |_, cx| click(cx, "card-close")),
        ("another pad", true, |_, cx| click(cx, "pad-38")),
        ("the page Mix", true, |_, cx| click(cx, "View-1")),
        ("the presets", true, |_, cx| click(cx, "preset-name")),
        ("the window closes", true, |stand, cx| {
            let slot = stand.slot.raw();
            let close = |panels: &mut Panels, cx: &mut Context<Panels>| panels.close(slot, cx);
            stand.panels.update(cx, close);
        }),
        ("another song", false, |stand, cx| {
            stand
                .panels
                .update(cx, |panels, cx| panels.song_changed(cx));
        }),
        ("the Drums go", false, |stand, cx| {
            stand.desk.rig.remove_plugin(stand.slot).unwrap();
            stand.tick(cx);
        }),
    ];
    for (name, is_kept, way) in ways {
        let (mut stand, cx) = Stand::new(cx, LARGE);
        let (steps, before, other) = (stand.steps(), stand.pad(0), stand.pad(SNARE));
        stand.open_sounds(cx);
        stand.press("down", cx);
        let tried = stand.pad(0);
        assert_ne!(tried, before);
        way(&mut stand, cx);
        let steps = steps + usize::from(name == "the Drums go");
        stand.settle(cx);
        stand.settle(cx);
        assert_eq!(stand.desk.rig.held_knobs().count(), 0, "{name}");
        assert_eq!(stand.steps(), steps + usize::from(is_kept), "{name}");
        assert!(cx.debug_bounds("card-over-the-stage").is_none(), "{name}");
        if name != "the Drums go" {
            assert_eq!(stand.pad(SNARE), other, "{name}");
        }
        if is_kept {
            assert_eq!(stand.pad(0), tried, "{name}");
        } else if name == "another song" {
            assert_eq!(stand.pad(0), before, "{name}");
        }
    }
}

#[gpui::test]
fn a_pad_of_a_kit_takes_all_twenty(cx: &mut TestAppContext) {
    let (mut stand, cx) = Stand::new(cx, LOW);
    stand.choose(SNARE, cx);
    let all = |stand: &Stand| {
        let ids = FACE.parameters().iter().map(|knob| knob.id);
        ids.map(|id| (id, stand.knob(id)))
            .collect::<BTreeMap<_, _>>()
    };
    let (before, steps) = (all(&stand), stand.steps());
    stand.open_sounds(cx);
    click(cx, "Sounds-1");
    stand.settle(cx);
    stand.settle(cx);
    assert_eq!(stand.line(cx), 0, "that is the kit it is from");
    click(cx, "card-item-2");
    stand.settle(cx);
    click(cx, "card-close");
    stand.settle(cx);
    assert!(are_near(&stand.pad(SNARE), &values_of(2, SNARE)));
    assert_eq!(stand.steps(), steps + 1);
    let mut others = all(&stand);
    let mut old = before;
    for id in knobs_of_pad(SNARE) {
        others.remove(&id);
        old.remove(&id);
    }
    assert_eq!(others, old, "nothing else");
}

#[gpui::test]
fn a_pasted_pad_keeps_its_key(cx: &mut TestAppContext) {
    let (mut stand, cx) = Stand::new(cx, LARGE);
    let rim = 2;
    let run = |stand: &mut Stand, name: &str, pad: usize, cx: &mut VisualTestContext| {
        let panel = stand.panel(cx);
        panel.update(cx, |panel, cx| {
            let commands = sounds::commands(panel, pad, cx);
            let command = commands.iter().find(|it| it.name == name);
            (command.expect(name).run.clone())(panel, cx);
        });
        stand.settle(cx);
    };
    let steps = stand.steps();
    let names = |stand: &Stand, cx: &VisualTestContext| {
        cx.read(|cx| {
            let all = sounds::commands(stand.panel_ref(cx), rim, cx);
            all.into_iter()
                .map(|it| it.name.to_string())
                .collect::<Vec<_>>()
        })
    };
    let all = ["Copy Pad", "Reset Pad", "Choose Sound…"];
    assert_eq!(names(&stand, cx), all, "nothing was copied");
    run(&mut stand, "Copy Pad", 0, cx);
    assert_eq!(names(&stand, cx)[1], "Paste Pad");
    // It has what the other pad has then.
    let decay = knobs_of_pad(0)[Of::Decay as usize];
    stand
        .desk
        .rig
        .edit(|e| e.turn_knobs(stand.slot, &[(decay, Some(60.))]))
        .unwrap();
    stand.settle(cx);
    let before = stand.pad(rim);
    run(&mut stand, "Paste Pad", rim, cx);
    assert_eq!(stand.pad(rim), stand.pad(0));
    assert_eq!(stand.steps(), steps + 2, "the turn of Decay and the paste");
    let pad = center(cx, leaked(name_of_pad(rim)));
    cx.simulate_click(pad, Modifiers::none());
    let told = stand.settle(cx);
    let is_struck = |event: &PanelEvent| matches!(event, PanelEvent::Play(_, 37, Some(_)));
    assert!(told.iter().any(is_struck), "{told:?}");
    // What the loaded kit has there.
    run(&mut stand, "Reset Pad", rim, cx);
    assert!(are_near(&stand.pad(rim), &before));
    run(&mut stand, "Choose Sound…", 5, cx);
    stand.settle(cx);
    assert!(stand.has_card(&SOUNDS, cx));
    assert_eq!(cx.read(|cx| chosen(stand.panel_ref(cx).open)), 5);
}

#[gpui::test]
fn one_copies_a_pad_with_the_keys_alone(cx: &mut TestAppContext) {
    let (mut stand, cx) = Stand::new(cx, LARGE);
    tab_until(
        cx,
        |cx| drop(stand.press("tab", cx)),
        |cx| name_in_focus(cx) == "Kit",
    );
    let keys = ["cmd-c", "ctrl-c"][usize::from(!cfg!(target_os = "macos"))];
    cx.simulate_keystrokes(keys);
    cx.simulate_keystrokes("right right");
    stand.settle(cx);
    let steps = stand.steps();
    // With Shift it is another command.
    cx.simulate_keystrokes(&keys.replace("-c", "-shift-v"));
    stand.settle(cx);
    assert_eq!(stand.steps(), steps);
    cx.simulate_keystrokes(&keys.replace("-c", "-v"));
    stand.settle(cx);
    assert_eq!(stand.pad(2), stand.pad(0));
    assert_eq!(stand.steps(), steps + 1);
    // On itself it is no step.
    cx.simulate_keystrokes(keys);
    cx.simulate_keystrokes(&keys.replace("-c", "-v"));
    stand.settle(cx);
    assert_eq!(stand.steps(), steps + 1);
}

#[gpui::test]
fn a_drag_with_option_copies_a_pad(cx: &mut TestAppContext) {
    for layout in SIZES {
        let (mut stand, cx) = Stand::new(cx, layout);
        let alt = Modifiers::alt();
        let [from, to] = [0, 6].map(|pad| center(cx, leaked(name_of_pad(pad))));
        let (steps, before) = (stand.steps(), stand.pad(6));
        for is_kept in [false, true] {
            cx.simulate_mouse_down(from, MouseButton::Left, alt);
            let told = stand.settle(cx);
            assert!(told.is_empty(), "it only chooses: {told:?}");
            pull_to(cx, to);
            assert_eq!(
                cx.read(|cx| stand.panel_ref(cx).own::<Beat>(cx).target),
                Some(6)
            );
            if !is_kept {
                stand.escape(cx);
            }
            let_go(cx, to);
            stand.settle(cx);
            assert_eq!(
                cx.read(|cx| stand.panel_ref(cx).own::<Beat>(cx).target),
                None
            );
            let expected = if is_kept {
                stand.pad(0)
            } else {
                before.clone()
            };
            assert_eq!(stand.pad(6), expected);
            assert_eq!(stand.steps(), steps + usize::from(is_kept));
        }
        assert_eq!(cx.read(|cx| chosen(stand.panel_ref(cx).open)), 6);
    }
}

#[gpui::test]
fn a_friend_loads_a_kit_while_the_menu_is_open(cx: &mut TestAppContext) {
    let (mut stand, cx) = Stand::new(cx, LARGE);
    stand.choose(SNARE, cx);
    stand.open_sounds(cx);
    stand.press("down", cx);
    let sound = knobs_of_pad(SNARE)[Of::Sound as usize];
    let tried = stand.knob(sound);
    let shapes = |stand: &Stand, cx: &VisualTestContext| {
        cx.read(|cx| {
            let own = stand.panel_ref(cx).own::<Beat>(cx);
            own.listed(false)
                .expect("the shapes of the sounds")
                .to_vec()
        })
    };
    let before = shapes(&stand, cx);
    let theirs: Vec<_> = kits()[4]
        .iter()
        .map(|(id, value)| (*id, Some(*value)))
        .collect();
    stand
        .desk
        .rig
        .edit(|e| e.turn_knobs(stand.slot, &theirs))
        .unwrap();
    stand.settle(cx);
    stand.settle(cx);
    assert!(stand.has_card(&SOUNDS, cx));
    assert_eq!(stand.knob(sound), tried, "his own hand is still on it");
    assert!(
        shapes(&stand, cx) != before,
        "the pad has other numbers now"
    );
    let steps = stand.steps();
    stand.press("enter", cx);
    assert_eq!((stand.knob(sound), stand.steps()), (tried, steps + 1));
    let mut expected = values_of(4, SNARE);
    expected[Of::Sound as usize] = tried;
    assert!(are_near(&stand.pad(SNARE), &expected));
    assert!(are_near(&stand.pad(3), &values_of(4, 3)));
}

#[gpui::test]
fn the_keys_go_back_to_the_button(cx: &mut TestAppContext) {
    for layout in SIZES {
        let (mut stand, cx) = Stand::new(cx, layout);
        tab_until(
            cx,
            |cx| drop(stand.press("tab", cx)),
            |cx| name_in_focus(cx) == "Sound",
        );
        stand.press("enter", cx);
        stand.settle(cx);
        assert!(stand.has_card(&SOUNDS, cx));
        assert_eq!(line_in_focus(cx), "Studio Kick");
        let kick: &str = leaked(format!("card-item-{}", stand.line(cx)));
        // Every line can be reached and is seen then.
        let lines = cx.debug_bounds("card-lines").unwrap();
        let card = cx.debug_bounds("card-over-the-stage").unwrap();
        assert!(card.contains(&lines.origin) && card.contains(&lines.bottom_right()));
        assert!(!page_key(cx, &stand.panels, &key("space")));
        for (keys, name) in [
            ("right right", "Closed Hat"),
            ("down down down down down", "Crash"),
        ] {
            keys.split(' ').for_each(|key| drop(stand.press(key, cx)));
            assert_eq!(line_in_focus(cx), name);
            let sound = stand.line(cx);
            let line = cx
                .debug_bounds(leaked(format!("card-item-{sound}")))
                .unwrap();
            assert!(
                line.top() >= lines.top() && line.bottom() <= lines.bottom(),
                "{name}"
            );
            // The title above the first line is whole or gone.
            let above = cx.debug_bounds(kick).unwrap().top() - lines.top();
            assert!(above <= px(2.) || above == px(22.), "{name}: {above}");
        }
        // Tab goes through the card and back.
        let mut passed = Vec::new();
        for _ in 0..4 {
            stand.press("tab", cx);
            passed.push(name_in_focus(cx));
        }
        assert_eq!(
            passed,
            ["Reset Pad", "Close", "Sounds", "Kick"],
            "{passed:?}"
        );
        let mut passed = Vec::new();
        for _ in 0..4 {
            stand.press("shift-tab", cx);
            passed.push(name_in_focus(cx));
        }
        assert_eq!(
            passed,
            ["Sounds", "Close", "Reset Pad", "Kick"],
            "{passed:?}"
        );
        stand.press("enter", cx);
        assert!(!stand.has_card(&SOUNDS, cx));
        assert_eq!(name_in_focus(cx), "Sound");
    }
}

#[gpui::test]
fn the_chosen_sound_is_not_green_while_the_drums_are_off(cx: &mut TestAppContext) {
    let (mut stand, cx) = Stand::new(cx, LARGE);
    stand.open_sounds(cx);
    let green = |cx: &mut VisualTestContext| {
        paint(cx);
        let lit = gpui::Background::from(gpui::Hsla::from(gpui::rgb(0x3c5130)));
        let quads = cx.update(|w, _| w.painted_quads());
        quads.iter().filter(|quad| quad.background == lit).count()
    };
    assert!(green(cx) > 1);
    stand.panel(cx).update(cx, |panel, cx| {
        panel.data.bypassed = true;
        cx.notify();
    });
    assert_eq!(green(cx), 0);
}

#[gpui::test]
fn a_press_leaves_the_keys_with_the_tracks(cx: &mut TestAppContext) {
    let (mut stand, cx) = Stand::new(cx, LARGE);
    let tracks = cx.update(|w, cx| {
        let tracks = cx.focus_handle();
        tracks.focus(w, cx);
        tracks
    });
    click(cx, "part-0");
    stand.settle(cx);
    let press = |cx: &mut VisualTestContext, at| {
        cx.simulate_click(at, Modifiers::none());
        paint(cx);
        assert!(cx.update(|w, _| tracks.is_focused(w)));
    };
    let cross = cx.debug_bounds("part-close").unwrap();
    press(cx, cross.origin - point(px(3.), px(0.)));
    let pad = cx.debug_bounds("pad-36").unwrap();
    press(cx, pad.origin - point(px(3.), px(0.)));
    stand.open_sounds(cx);
    cx.update(|w, cx| tracks.focus(w, cx));
    let card = cx.debug_bounds("card-over-the-stage").unwrap();
    press(cx, card.origin + point(px(4.), px(4.)));
    assert!(stand.has_card(&SOUNDS, cx));
    // Who tries sounds goes on when he starts the song in the bars above.
    press(cx, point(px(2.), px(2.)));
    assert!(stand.has_card(&SOUNDS, cx));
    press(cx, point(px(2.), px(BARS_HEIGHT + 2.)));
    assert!(!stand.has_card(&SOUNDS, cx));
}

#[gpui::test]
fn a_pad_menu_opens_without_striking_the_pad(cx: &mut TestAppContext) {
    let (mut stand, cx) = Stand::new(cx, LARGE);
    let at = center(cx, "pad-38");
    let has_menu = |stand: &Stand, cx: &VisualTestContext| {
        cx.read(|cx| stand.panel_ref(cx).parameters.read(cx).has_menu())
    };
    let control = cfg!(target_os = "macos").then_some((MouseButton::Left, Modifiers::control()));
    for (button, held) in control
        .into_iter()
        .chain([(MouseButton::Right, Modifiers::none())])
    {
        cx.simulate_mouse_down(at, button, held);
        cx.simulate_mouse_up(at, button, held);
        assert!(stand.settle(cx).is_empty());
        assert!(has_menu(&stand, cx));
        stand.escape(cx);
    }

    // The last command is Choose Sound…, and it is for the pad under the pointer.
    let choose_sound = |stand: &mut Stand, cx: &mut VisualTestContext| {
        for name in ["down", "down", "down", "enter"] {
            let handled = |w: &mut Window, cx: &mut App| {
                let menu = |panels: &mut Panels, cx: &mut Context<Panels>| {
                    panels.menu_key(&key(name), w, cx)
                };
                stand.panels.update(cx, menu)
            };
            assert!(cx.update(handled), "{name}");
            stand.settle(cx);
        }
        stand.settle(cx);
        assert!(stand.has_card(&SOUNDS, cx));
        cx.read(|cx| chosen(stand.panel_ref(cx).open))
    };
    assert_eq!(cx.read(|cx| chosen(stand.panel_ref(cx).open)), 0);
    cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
    cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::none());
    stand.settle(cx);
    assert_eq!(choose_sound(&mut stand, cx), SNARE);
    stand.escape(cx);

    tab_until(
        cx,
        |cx| drop(stand.press("tab", cx)),
        |cx| name_in_focus(cx) == "Kit",
    );
    cx.simulate_keystrokes("right");
    #[cfg(target_os = "macos")]
    cx.simulate_keystrokes("ctrl-enter");
    #[cfg(not(target_os = "macos"))]
    cx.dispatch_action(crate::commands::OpenContextMenu);
    assert!(stand.settle(cx).is_empty());
    assert!(has_menu(&stand, cx));
    assert_eq!(name_in_focus(cx), "Kit");

    // With the keys it is for the pad that is chosen.
    let pad = cx.read(|cx| chosen(stand.panel_ref(cx).open));
    assert_eq!(choose_sound(&mut stand, cx), pad);
}
