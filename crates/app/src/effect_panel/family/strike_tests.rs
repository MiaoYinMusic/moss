//! What a window shows of the notes of its MIDI effect, from a session that plays, and the steps
//! that a hand draws there.

use super::ask_tests::Desk;
use super::*;
use crate::presenters::effects::Effects;
use gesture::{Hand, Phase};
use gpui::{Modifiers, TestAppContext, VisualTestContext};
use live::{Picture, Wants};
use midi::bench::{Bench, held};
use moss_project_model::{
    DrawnSteps, MidiLightKind, SlotId, StepLane, TICKS_PER_WHOLE, Ticks, UndoScope,
};
use moss_project_session::{FactoryDevice, LiveEvent};
use parts::strikes::{State, Strikes};
use std::collections::BTreeSet;

type Notes = BTreeSet<(Ticks, u8, u8)>;

/// Two ways to know what an effect plays.
struct Follower {
    news: usize,
    strikes: Strikes,
    /// What the strikes say.
    made: Notes,
    /// What the player says, which is ahead of what is heard.
    came: Notes,
    cursor: Option<u64>,
}

impl Alive for Follower {
    fn hear(&mut self, news: &News, _: Open) -> Wants {
        self.news += 1;
        let is_new = self.strikes.hear(news);
        let out = self.strikes.last.iter().flat_map(|strike| &strike.out);
        self.made
            .extend(out.map(|note| (note.start, note.key, note.velocity)));
        if let Some((lights, place)) = news.ask.lights().zip(news.ask.place()) {
            let cursor = self.cursor.get_or_insert_with(|| lights.now());
            lights.read(cursor, |light| match light.kind {
                MidiLightKind::Note { key, velocity }
                    if velocity != 0 && light.passed == place + 1 =>
                {
                    self.came.insert((light.tick, key, velocity));
                }
                _ => {}
            });
        }
        Wants::pictures(is_new)
    }

    fn pictures(&self, _: &Shown, _: Layout) -> Vec<Picture> {
        Vec::new()
    }
}

static FOLLOWER: Family = Family {
    sizes: |_| &[Layout::NARROW],
    live: || {
        Box::new(Follower {
            news: 0,
            strikes: Strikes::new(8 * TICKS_PER_WHOLE),
            made: Notes::new(),
            came: Notes::new(),
            cursor: None,
        })
    },
    ..stand::EMPTY
};

/// What both have of the notes before this time, or before the last one of the player.
fn compared(
    desk: &Desk,
    slot: SlotId,
    until: Option<Ticks>,
    cx: &TestAppContext,
) -> (Notes, Notes) {
    let [made, came] = [
        desk.own(slot, cx, |own: &Follower| own.made.clone()),
        desk.own(slot, cx, |own: &Follower| own.came.clone()),
    ];
    let end = until.unwrap_or_else(|| came.last().map_or(0, |last| last.0));
    let before = |notes: Notes| notes.into_iter().filter(|note| note.0 < end).collect();
    (before(made), before(came))
}

#[gpui::test]
fn each_strike_is_what_the_player_plays(cx: &mut TestAppContext) {
    for effect in [
        MidiEffect::Chord,
        MidiEffect::Velocity,
        MidiEffect::NoteRepeater,
        MidiEffect::Randomizer,
    ] {
        let (mut desk, _) = Desk::with(Instrument::Synth, cx);
        // It is the second one, and what goes in is no longer what the song has.
        let before = MidiEffect::Transposer;
        let before = (desk.rig).insert_midi_effect(desk.track, before, None);
        desk.rig
            .turn_knobs(before.unwrap(), &[(3020, Some(1.))])
            .unwrap();
        let slot = (desk.rig).insert_midi_effect(desk.track, effect, None);
        let slot = slot.unwrap();
        desk.rig.arm_track(desk.track, true);
        desk.run();
        let mut count = 0;
        for (n, preset) in FactoryDevice::Midi(effect).presets().iter().enumerate() {
            desk.rig.load_preset(slot, n).unwrap();
            desk.open(slot, &FOLLOWER, cx);
            desk.frame(20, cx);

            desk.rig.play_from(0);
            for _ in 0..70 {
                desk.frame(30, cx);
            }
            let heard = desk.rig.playhead() as Ticks;
            assert!(heard > TICKS_PER_WHOLE, "a whole bar");
            let (made, came) = compared(&desk, slot, Some(heard), cx);
            assert_eq!(made, came, "{} in the song", preset.name);
            count += came.len();
            desk.rig.stop();
            desk.frame(300, cx);
            cx.update(|cx| desk.effects.close(slot, cx));
            forget(&desk, cx);

            desk.open(slot, &FOLLOWER, cx);
            desk.frame(20, cx);
            for keys in [[60, 64, 67], [59, 62, 67]] {
                for key in keys {
                    desk.rig.play_live(LiveEvent::NoteOn { key, velocity: 90 });
                    desk.frame(30, cx);
                }
                for _ in 0..10 {
                    desk.frame(30, cx);
                }
                for key in keys {
                    desk.rig.play_live(LiveEvent::NoteOff { key });
                }
                desk.frame(90, cx);
            }
            let (made, came) = compared(&desk, slot, None, cx);
            assert_eq!(made, came, "{} from the keyboard", preset.name);
            count += came.len();
            desk.frame(9000, cx);
            cx.update(|cx| desk.effects.close(slot, cx));
            forget(&desk, cx);
        }
        assert!(count > 100, "{effect:?} has played {count} notes");
    }
}

/// So that the next window is a new one.
fn forget(desk: &Desk, cx: &mut TestAppContext) {
    cx.update(|cx| {
        (desk.effects.panels).update(cx, |panels, _| panels.left.clear());
    });
}

#[gpui::test]
fn a_window_has_its_first_news_when_it_opens(cx: &mut TestAppContext) {
    let (mut desk, _) = Desk::with(Instrument::Synth, cx);
    let slot = (desk.rig).insert_midi_effect(desk.track, MidiEffect::Velocity, None);
    let slot = slot.unwrap();
    desk.open(slot, &FOLLOWER, cx);
    assert_eq!(desk.own(slot, cx, |own: &Follower| own.news), 0);
    cx.update(|cx| desk.effects.open(&desk.rig, slot, cx));
    assert_eq!(desk.own(slot, cx, |own: &Follower| own.news), 1);
}

#[gpui::test]
fn a_window_begins_with_what_comes_and_says_so(cx: &mut TestAppContext) {
    let (mut desk, _) = Desk::with(Instrument::Synth, cx);
    let slot = (desk.rig).insert_midi_effect(desk.track, MidiEffect::Velocity, None);
    let slot = slot.unwrap();
    desk.play();
    desk.rig.play_for(std::time::Duration::from_millis(1000));
    desk.rig.stop();
    desk.rig.play_for(std::time::Duration::from_millis(100));
    desk.open(slot, &FOLLOWER, cx);
    desk.frame(30, cx);
    let state =
        |desk: &Desk, cx: &TestAppContext| desk.own(slot, cx, |own: &Follower| own.strikes.state());
    assert_eq!(state(&desk, cx), State::Example);
    desk.rig.play_from(0);
    desk.frame(200, cx);
    assert_eq!(state(&desk, cx), State::Playing);
    desk.rig.stop();
    desk.frame(200, cx);
    assert_eq!(state(&desk, cx), State::LastPlayed);
}

#[gpui::test]
fn a_held_key_is_struck_once_while_a_knob_turns(cx: &mut TestAppContext) {
    for plays in [false, true] {
        let (mut desk, _) = Desk::with(Instrument::Synth, cx);
        let slot = (desk.rig).insert_midi_effect(desk.track, MidiEffect::Velocity, None);
        let slot = slot.unwrap();
        desk.rig.arm_track(desk.track, true);
        desk.run();
        desk.open(slot, &FOLLOWER, cx);
        if plays {
            // Behind the notes of the song.
            desk.rig.play_from(64 * TICKS_PER_WHOLE);
        }
        desk.frame(100, cx);
        desk.rig.play_live(LiveEvent::NoteOn {
            key: 60,
            velocity: 90,
        });
        desk.frame(100, cx);
        let heard = |desk: &Desk, cx: &TestAppContext| {
            desk.own(slot, cx, |own: &Follower| {
                (own.strikes.held.clone(), own.strikes.last.len())
            })
        };
        let before = heard(&desk, cx);
        assert_eq!((before.0.len(), before.1), (1, 1));
        for value in [20., 40.] {
            desk.rig.turn_knobs(slot, &[(3030, Some(value))]).unwrap();
            desk.frame(200, cx);
            assert_eq!(heard(&desk, cx), before, "playing {plays}");
        }
        cx.update(|cx| desk.effects.close(slot, cx));
        forget(&desk, cx);
    }
}

#[gpui::test]
fn midi_windows_show_their_examples_again_in_another_song(cx: &mut TestAppContext) {
    for (effect, family) in [
        (MidiEffect::Arpeggiator, &arpeggiator::ARPEGGIATOR),
        (MidiEffect::Chord, &chord::CHORD),
        (MidiEffect::Transposer, &transposer::TRANSPOSER),
        (MidiEffect::Velocity, &velocity::VELOCITY),
        (MidiEffect::NoteRepeater, &note_repeater::REPEATER),
        (MidiEffect::Randomizer, &randomizer::RANDOMIZER),
    ] {
        let (panels, cx) = stand::open_window(cx, Face::Midi(effect), family);
        let mut player = Bench::new(effect, &[]);
        let tell = |cx: &mut VisualTestContext, player: &Bench| {
            panels.update(cx, |panels, cx| {
                panels.set_values(7, &player.values, cx);
                panels.hear(7, &player.news(), cx);
            });
            cx.update(|w, cx| {
                w.refresh();
                w.draw(cx).clear(cx);
            });
        };
        let pictures = |cx: &VisualTestContext| {
            cx.read(|cx| {
                let panel = panels.read(cx).get(7).unwrap().panel.read(cx);
                let (_, live) = panel.family.as_ref().unwrap();
                let layout = (family.sizes)(Open::default())[0];
                live.read(cx)
                    .pictures_for_test(layout)
                    .into_iter()
                    .map(|picture| {
                        let bounds = live::bounds(picture.at);
                        let shapes = drawing::made_for(1., || (picture.draw)(bounds));
                        let paths: Vec<_> = shapes
                            .into_iter()
                            .map(|shape| (drawing::places(&shape), shape.1))
                            .collect();
                        (picture.at, paths)
                    })
                    .collect::<Vec<_>>()
            })
        };
        tell(cx, &player);
        let example = pictures(cx);
        // This high note also moves Chord's keyboard up by more than an octave.
        player.notes.push(held(96, 0., 0.5));
        for beat in [0.25, 8.] {
            player.play_to(beat);
            tell(cx, &player);
        }
        assert!(pictures(cx) != example, "{effect:?} after the note ends");

        panels.update(cx, |panels, cx| panels.song_changed(cx));
        tell(cx, &Bench::new(effect, &[]));
        assert!(pictures(cx) == example, "{effect:?} in the new song");
    }
}

struct Quiet;

impl Alive for Quiet {
    fn pictures(&self, _: &Shown, _: Layout) -> Vec<Picture> {
        Vec::new()
    }
}

/// Four steps of the lane Velocity, each 20 wide. The height is the percent.
const LANE: Frame = (16., 60., 80., 100.);

static LANES: Family = Family {
    sizes: |_| &[Layout::EFFECT],
    title: |_, _, _| Vec::new(),
    stage: |_, _, cx| {
        let lane = parts::placed(LANE).debug_selector(|| "steps".into());
        div().child(lane.on_mouse_down(MouseButton::Left, cx.listener(draw_steps)))
    },
    cards: |_, _, _| div(),
    notes: |_| BTreeMap::new(),
    live: || Box::new(Quiet),
    ..stand::EMPTY
};

fn draw_steps(panel: &mut Panel, press: &MouseDownEvent, _: &mut Window, cx: &mut Context<Panel>) {
    let mut values = BTreeMap::new();
    let follow = move |panel: &mut Panel, hand: Hand, phase, cx: &mut Context<Panel>| {
        if phase == Phase::IsGivenUp {
            cx.emit(PanelEvent::Undraw);
            return;
        }
        let [x, y] = [f32::from(hand.now.x), f32::from(hand.now.y)];
        values.insert(((x - LANE.0) / 20.) as usize, (LANE.1 + LANE.3 - y) as i32);
        cx.emit(PanelEvent::Draw {
            steps: DrawnSteps {
                slot: SlotId::from_raw(panel.data.slot),
                lane: StepLane::Velocity,
                values: values.clone(),
            },
            finished: phase == Phase::Ends,
        });
    };
    panel.take_hold(press, |_, _| Some(()), follow, cx);
}

struct Root(Entity<Panels>);

impl Render for Root {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.0.clone()
    }
}

/// What the lane of the arpeggiator has just now, for the window and for the player.
fn steps(desk: &Desk, slot: SlotId) -> Vec<(u16, f64)> {
    let first = StepLane::Velocity.id(0);
    let fields = desk.rig.midi_fields(slot).into_iter();
    fields
        .filter(|(id, _)| (first..first + 32).contains(id))
        .map(|(id, value)| (id - first, value))
        .collect()
}

#[gpui::test]
fn a_stroke_that_is_given_up_leaves_no_step(cx: &mut TestAppContext) {
    let (mut desk, _) = Desk::with(Instrument::Synth, cx);
    let slot = (desk.rig).insert_midi_effect(desk.track, MidiEffect::Arpeggiator, None);
    let slot = slot.unwrap();
    desk.open(slot, &LANES, cx);
    let panels = desk.effects.panels.clone();
    let (_, cx) = cx.add_window_view(|_, _| Root(panels.clone()));
    cx.simulate_resize(size(px(1000.), px(700.)));
    cx.run_until_parked();
    let mut events = cx.events(&panels);
    let mut settle = |desk: &mut Desk, cx: &mut VisualTestContext| {
        cx.run_until_parked();
        while let Ok(event) = events.try_recv() {
            Effects::event(&mut desk.rig, &event).unwrap();
        }
    };
    let left = MouseButton::Left;
    let at = |cx: &mut VisualTestContext, step: f32, percent: f32| {
        let lane = cx.debug_bounds("steps").unwrap();
        lane.origin + point(px(20. * step + 10.), lane.size.height - px(percent))
    };
    let history = desk.rig.editor().history_len();
    for ends in [false, true] {
        let from = at(cx, 0., 40.);
        cx.simulate_mouse_down(from, left, Modifiers::none());
        settle(&mut desk, cx);
        let to = at(cx, 1., 80.);
        cx.simulate_mouse_move(to, left, Modifiers::none());
        settle(&mut desk, cx);
        assert_eq!(steps(&desk, slot), [(0, 40.), (1, 80.)], "one hears them");
        assert_eq!(desk.rig.editor().history_len(), history);
        if !ends {
            assert!(panels.update(cx, |panels, cx| panels.escape(cx)));
            settle(&mut desk, cx);
            assert!(steps(&desk, slot).is_empty());
        }
        cx.simulate_mouse_up(to, left, Modifiers::none());
        settle(&mut desk, cx);
    }
    assert_eq!(steps(&desk, slot), [(0, 40.), (1, 80.)]);
    assert_eq!(desk.rig.editor().history_len(), history + 1, "one step");
    desk.rig.undo(UndoScope::Everything).unwrap();
    assert!(steps(&desk, slot).is_empty());
}

#[gpui::test]
fn a_drawn_step_keeps_a_preset_that_is_tried(cx: &mut TestAppContext) {
    let (mut desk, _) = Desk::with(Instrument::Synth, cx);
    let effect = MidiEffect::Arpeggiator;
    let slot = (desk.rig).insert_midi_effect(desk.track, effect, None);
    let slot = slot.unwrap();
    let preset = &FactoryDevice::Midi(effect).presets()[1];
    desk.rig.try_preset(slot, Some(preset)).unwrap();
    Effects::event(&mut desk.rig, &PanelEvent::Undraw).unwrap();
    assert_eq!(desk.rig.slot_tried(), Some(slot));
    let draw = PanelEvent::Draw {
        steps: DrawnSteps {
            slot,
            lane: StepLane::Velocity,
            values: [(0, 40)].into(),
        },
        finished: true,
    };
    Effects::event(&mut desk.rig, &draw).unwrap();
    assert_eq!(desk.rig.slot_tried(), None);
    let project = desk.rig.project().slot(slot).unwrap();
    assert_eq!(project.preset, preset.name);
    assert_eq!(steps(&desk, slot)[0], (0, 40.));
}
