//! What a hand and the keys write, in a session that answers.

use super::tests::{DEVICE, having};
use super::*;
use crate::effect_panel::tests::name_in_focus;
use family::tests::Whole;
use gpui::{App, Modifiers, MouseButton, TestAppContext, VisualTestContext};
use midi::bench::held;
use moss_project_model::{Automated, MidiChain, SlotId, UndoScope};
use parts::notes::Look;
use pictures::{marks_above, marks_below};

type Hands<'a> = midi::desk::Hands<'a, Chords>;

/// A Chord in a song, with these numbers.
fn hands<'a>(cx: &'a mut TestAppContext, own: &[(u16, f64)]) -> Hands<'a> {
    Hands::open(cx, (MidiEffect::Chord, &CHORD), |desk, slot| {
        let knobs: Vec<_> = own.iter().map(|(id, value)| (*id, Some(*value))).collect();
        desk.rig.edit(|e| e.turn_knobs(slot, &knobs)).unwrap();
    })
}

/// What the song has of this slot.
fn numbers_in(project: &moss_project_model::Project, slot: SlotId) -> BTreeMap<u16, f64> {
    let slot = project.slot(slot).expect("it is in the song");
    slot.knobs.clone()
}

impl Hands<'_> {
    fn click(&mut self, at: Pos) {
        self.down(at, Modifiers::none());
        self.up(at);
    }

    /// Near the foot of a key, where only this one is.
    fn key(&self, board: Frame, key: u8) -> Pos {
        let keys = self.own(|own| own.keys());
        let place = keys.place(live::bounds(board), key).expect("one sees it");
        let up = if matches!(key % 12, 1 | 3 | 6 | 8 | 10) {
            6.
        } else {
            8.
        };
        let at = point(place.center().x, place.bottom() - px(up));
        self.at(at.x.into(), at.y.into())
    }

    fn click_above(&mut self, key: u8) {
        let at = self.key(ABOVE, key);
        self.click(at);
    }

    fn click_below(&mut self, key: u8) {
        let at = self.key(BELOW, key);
        self.click(at);
    }

    fn fields(&self) -> BTreeMap<u16, f64> {
        numbers_in(self.desk.rig.project(), self.slot)
    }

    fn voices(&self) -> Vec<f64> {
        let fields = self.fields();
        VOICES.iter().map(|id| Numbers(&fields).get(*id)).collect()
    }

    fn of_key(&self, key: u8) -> Vec<u8> {
        Numbers(&self.fields()).of_key(key)
    }

    /// What the six fields say of the key that is open in Per Key.
    fn in_fields(&self) -> Vec<u8> {
        let numbers = |cx: &App| self.panel.read(cx).numbers(cx).values().clone();
        let pitches = self.cx.read(numbers).into_values();
        pitches
            .filter(|pitch| *pitch < NONE)
            .map(|pitch| pitch as u8)
            .collect()
    }

    /// What the engine makes of this key with the numbers in the song.
    fn sounds(&self, key: u8) -> Vec<u8> {
        let chain = MidiChain::alone(MidiEffect::Chord, &self.fields());
        let notes = chain.plays(&[held(key, 0., 4.)], 4 * TICKS_PER_QUARTER);
        let mut keys: Vec<_> = notes.iter().map(|note| note.key).collect();
        keys.sort_unstable();
        keys
    }

    fn lit(&self) -> Vec<u8> {
        self.with_shown(|own, shown| having(&marks_below(own, shown), Look::Sounds))
    }

    fn pressed(&self) -> Vec<u8> {
        self.with_shown(|own, shown| having(&marks_above(own, shown), Look::Pressed))
    }

    fn refused(&self) -> Option<Refused> {
        self.own(|own| own.refused)
    }
}

#[gpui::test]
fn a_click_adds_a_voice_and_a_second_one_takes_it_away(cx: &mut TestAppContext) {
    let mut hands = hands(cx, &[]);
    assert_eq!(hands.lit(), [60, 64, 67]);
    for (key, voices) in [
        (71, [0., 4., 7., 11., OFF, OFF]),
        (64, [0., OFF, 7., 11., OFF, OFF]),
        // The free voice in front, so a curve of another one still turns what it turned.
        (48, [0., -12., 7., 11., OFF, OFF]),
        (71, [0., -12., 7., OFF, OFF, OFF]),
        (48, [0., OFF, 7., OFF, OFF, OFF]),
    ] {
        let at = hands.key(BELOW, key);
        hands.down(at, Modifiers::none());
        // At the press, and the picture shows at once what the engine plays.
        assert_eq!(hands.voices(), voices, "{key}");
        assert_eq!(hands.lit(), hands.sounds(60), "{key}");
        hands.up(at);
        assert_eq!(hands.voices(), voices, "{key}");
    }
}

#[gpui::test]
fn undo_takes_back_one_voice_click_and_keeps_the_track_name(cx: &mut TestAppContext) {
    let mut hands = hands(cx, &[]);
    let track = hands.desk.track;
    hands
        .desk
        .rig
        .edit(|e| e.rename_track(track, "Lead"))
        .unwrap();
    hands.settle();
    for (key, voice, value) in [(71, 3, 11.), (64, 1, OFF)] {
        let before = hands.voices();
        let history = hands.history();
        hands.click_below(key);
        assert_eq!(hands.voices()[voice], value);
        assert_eq!(hands.history(), history + 1);
        hands.undo(UndoScope::Edits);
        assert_eq!(hands.desk.rig.project().track(track).unwrap().name, "Lead");
        assert_eq!(hands.voices(), before);
    }
}

/// The picture is the same whoever has written the numbers.
#[gpui::test]
fn a_field_a_grip_and_an_agent_write_the_same(cx: &mut TestAppContext) {
    let mut hands = hands(cx, &[]);
    hands.click_below(70);
    let clicked = hands.own(|own| own.stroke.clone());
    hands.undo(UndoScope::Everything);
    let slot = hands.slot;
    hands
        .desk
        .rig
        .edit(|e| e.turn_knobs(slot, &[(VOICES[3], Some(10.))]))
        .unwrap();
    hands.settle();
    assert_eq!(hands.own(|own| own.stroke.clone()), clicked);
}

#[gpui::test]
fn a_click_in_an_inversion_takes_the_voice_that_sounds_there(cx: &mut TestAppContext) {
    let own = [(VOICING, CLOSE_AND_BASS)];
    let mut hands = hands(cx, &own);
    assert_eq!(hands.lit(), hands.sounds(60));
    assert_eq!(hands.lit(), [48, 55, 60, 64]);
    // The bass is no voice, and a click there does nothing.
    let before = hands.history();
    hands.click_below(48);
    assert_eq!(hands.voices(), [0., 4., 7., OFF, OFF, OFF]);
    assert_eq!((hands.refused(), hands.history()), (None, before));
    // G2 is Voice 3, which is set to G3.
    hands.click_below(55);
    assert_eq!(hands.voices(), [0., 4., OFF, OFF, OFF, OFF]);
    assert_eq!(hands.lit(), hands.sounds(60));
}

#[gpui::test]
fn a_seventh_voice_and_a_far_one_are_refused_with_words(cx: &mut TestAppContext) {
    let six = [(VOICES[3], 11.), (VOICES[4], 14.)];
    let mut hands = hands(cx, &six);
    hands.click_above(50);
    assert_eq!(hands.own(|own| own.stroke.key), 50);
    hands.click_below(79);
    assert_eq!(hands.refused(), Some(Refused::TooFar));
    assert!(hands.cx.debug_bounds("between-keys").is_some());
    hands.click_below(69);
    assert_eq!(hands.refused(), None);
    assert_eq!(hands.voices()[5], 19.);
    hands.click_below(71);
    assert_eq!(hands.refused(), Some(Refused::SixVoices));
    let before = hands.voices();
    // Until the next touch, here on the keys above.
    hands.click_above(52);
    assert_eq!(hands.refused(), None);
    assert_eq!(hands.voices(), before);
}

#[gpui::test]
fn a_chord_for_a_key_is_one_step(cx: &mut TestAppContext) {
    let mut hands = hands(cx, &[(MODE, 1.)]);
    hands.click_above(62);
    assert_eq!(hands.pressed(), [62]);
    // Without a chord of its own it gets what the voices make of it.
    let before = hands.history();
    let button = hands.cx.debug_bounds("store-chord").expect("the button");
    hands.click(button.center());
    assert_eq!(hands.of_key(62), [62, 66, 69]);
    assert_eq!(hands.in_fields(), [62, 66, 69]);
    assert_eq!(hands.history(), before + 1);
    for (key, pitches) in [
        (72, &[62, 66, 69, 72][..]),
        (66, &[62, 69, 72]),
        // No limit of two octaves here.
        (36, &[62, 69, 72, 36]),
    ] {
        let before = hands.history();
        hands.click_below(key);
        assert_eq!(hands.of_key(62), pitches, "{key}");
        assert_eq!(hands.in_fields(), pitches, "{key}");
        assert_eq!(hands.history(), before + 1);
        let mut sounds = pitches.to_vec();
        sounds.sort_unstable();
        assert_eq!(hands.lit(), sounds);
        assert_eq!(hands.sounds(62), sounds);
    }
    hands.undo(UndoScope::Edits);
    assert_eq!(hands.of_key(62), [62, 69, 72]);
    assert_eq!(hands.in_fields(), [62, 69, 72]);
    assert_eq!(hands.voices(), [0., 4., 7., OFF, OFF, OFF]);
}

/// The song has the chord before the engine says so. A field does not go back for that time.
#[gpui::test]
fn a_field_of_a_key_stays_where_the_hand_has_left_it(cx: &mut TestAppContext) {
    let mut hands = hands(cx, &chords_of(&[(60, &[60, 64, 67])]));
    let field = hands.at(24. + 92.5 * 1.5, 314.);
    hands.down(field, Modifiers::none());
    let to = field - point(px(0.), px(20.));
    hands.move_to(to);
    let held = hands.in_fields();
    assert!(held[1] > 64, "{held:?}");
    assert_eq!(hands.of_key(60), [60, 64, 67]);
    (hands.cx).simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    hands.answer();
    assert_eq!(hands.of_key(60), held);
    assert_eq!(hands.in_fields(), held);
    hands.settle();
    assert_eq!(hands.in_fields(), held);
}

#[gpui::test]
fn a_factory_preset_leaves_the_chords_of_the_keys(cx: &mut TestAppContext) {
    let mut hands = hands(cx, &chords_of(&[(62, &[62, 65, 69])]));
    let presets = Face::Midi(MidiEffect::Chord).presets().iter();
    let harp = presets
        .clone()
        .position(|preset| preset.name == "Slow Harp");
    let slot = hands.slot;
    hands.desk.rig.load_preset(slot, harp.unwrap()).unwrap();
    hands.settle();
    assert_eq!(hands.of_key(62), [62, 65, 69]);
    assert_eq!(hands.voices(), [0., 4., 7., 11., 14., 19.]);
    let hint = |hands: &Hands| hands.with_shown(|_, shown| has_the_voices_of_its_preset(shown));
    assert!(hint(&hands));
    hands.click_below(79);
    assert!(!hint(&hands));
}

/// Each grip stays under the hand, and its number is the same in the song and in the picture.
#[gpui::test]
fn the_two_grips_turn_strum_and_velocity_tilt(cx: &mut TestAppContext) {
    let mut hands = hands(cx, &[(STRUM, 200.), (VOICES[3], 12.)]);
    for (name, id, by) in [("strum", STRUM, (-30., 20.)), ("tilt", TILT, (6., -20.))] {
        let place = |hands: &mut Hands| hands.cx.debug_bounds(name).expect(name).center();
        let from = place(&mut hands);
        let to = from + point(px(by.0), px(by.1));
        let seen = |hands: &Hands| hands.with_shown(|_, shown| Numbers(shown.values).get(id));
        let old = seen(&hands);
        hands.down(from, Modifiers::none());
        hands.move_to(to);
        let new = seen(&hands);
        assert_ne!(new, old, "{name}");
        let now = place(&mut hands);
        let (off, free) = match name {
            "strum" => (now.x - to.x, now.y - from.y),
            _ => (now.y - to.y, now.x - from.x),
        };
        assert!(off.abs() < px(1.), "{name} is {off:?} from the hand");
        assert!(free.abs() < px(0.1), "{name} leaves its line by {free:?}");
        hands.up(to);
        assert_eq!(Numbers(&hands.fields()).get(id), new);
    }
}

/// They stand where a curve plays them, and the knobs are set to something else.
#[gpui::test]
fn a_pull_goes_on_from_what_a_curve_plays(cx: &mut TestAppContext) {
    let all = DEVICE.parameters();
    let (strum, tilt) = ((STRUM, 40., 300.), (TILT, 0., 30.));
    for (name, (id, set, heard), by, aside) in [
        ("strum", strum, (-10., 0.), (0., 9.)),
        ("tilt", tilt, (0., 3.), (9., 0.)),
    ] {
        let mut cx = cx.new_app();
        let of = all.iter().find(|p| p.id == id).unwrap();
        let mut hands = Hands::open(&mut cx, (MidiEffect::Chord, &CHORD), |desk, slot| {
            let curve = Automated::Knob(slot, id);
            let rig = &mut desk.rig;
            rig.edit(|e| e.turn_knobs(slot, &[(id, Some(set))]))
                .unwrap();
            rig.edit(|e| e.add_points(curve, &[(0, of.to_unit(heard))]))
                .unwrap();
        });
        let number = |hands: &Hands| hands.with_shown(|_, shown| Numbers(shown.heard).get(id));
        assert!((number(&hands) - heard).abs() < 1., "{name}");
        let place = |hands: &mut Hands| hands.cx.debug_bounds(name).expect(name).center();
        let from = place(&mut hands);
        hands.down(from, Modifiers::none());
        let before = hands.history();
        hands.move_to(from + point(px(aside.0), px(aside.1)));
        assert_eq!(hands.history(), before, "{name}");
        let to = from + point(px(by.0), px(by.1));
        hands.move_to(to);
        let now = place(&mut hands);
        let off = [now.x - to.x, now.y - to.y];
        assert!(off.iter().all(|off| off.abs() < px(1.)), "{name}: {off:?}");
        let pulled = number(&hands);
        assert!(pulled < heard && pulled > heard * 0.5, "{name}: {pulled}");
        hands.up(to);
    }
}

#[gpui::test]
fn strum_keeps_its_tag_in_a_hand_and_hides_it_during_a_tilt_pull(cx: &mut TestAppContext) {
    let mut hands = hands(cx, &[(STRUM, 480.)]);
    let strum = hands.cx.debug_bounds("strum").unwrap().center();
    let tilt = hands.cx.debug_bounds("tilt").unwrap().center();
    assert!(hands.cx.debug_bounds("tag-Strum").is_some());
    hands.down(strum, Modifiers::none());
    assert!(hands.cx.debug_bounds("tag-Strum").is_some());
    hands.up(strum);

    hands.down(tilt, Modifiers::none());
    let to = tilt - point(px(0.), px(10.));
    hands.move_to(to);
    assert!(hands.cx.debug_bounds("tag-Velocity Tilt").is_some());
    assert!(hands.cx.debug_bounds("tag-Strum").is_none());
    hands.up(to);
    assert!(hands.cx.debug_bounds("tag-Strum").is_some());
}

/// A chord is played on the real keyboard to choose its key, and only in Per Key.
#[gpui::test]
fn a_real_key_opens_its_chord(cx: &mut TestAppContext) {
    let mut hands = hands(cx, &[(MODE, 1.)]);
    let learn = |hands: &mut Hands, key: u8| {
        let panels = hands.desk.effects.panels.clone();
        panels.update(hands.cx, |panels, cx| {
            panels.held_keys([key].into_iter(), cx);
            panels.held_keys([].into_iter(), cx);
        });
        hands.settle();
        hands.own(|own| own.stroke.key)
    };
    assert_eq!(learn(&mut hands, 65), 65);
    assert_eq!(learn(&mut hands, 101), 101);
    let slot = hands.slot;
    hands
        .desk
        .rig
        .edit(|e| e.turn_knobs(slot, &[(MODE, Some(0.))]))
        .unwrap();
    hands.settle();
    assert_eq!(learn(&mut hands, 50), 101);
}

/// What the numbers of a key turn goes to the key at which the hand has begun.
#[gpui::test]
fn a_number_of_a_key_stays_with_its_key(cx: &mut TestAppContext) {
    let own = chords_of(&[(60, &[60, 64]), (62, &[62, 65])]);
    let mut hands = hands(cx, &own);
    hands.click_above(60);
    let field = hands.cx.debug_bounds("knob-2").expect("Voice 2").center();
    hands.down(field, Modifiers::none());
    hands.move_to(field - point(px(0.), px(20.)));
    let panels = hands.desk.effects.panels.clone();
    panels.update(hands.cx, |panels, cx| {
        panels.held_keys([62].into_iter(), cx)
    });
    hands.settle();
    hands.up(field);
    assert_eq!(hands.of_key(62), [62, 65]);
    assert_eq!(hands.of_key(60)[0], 60);
    assert_ne!(hands.of_key(60)[1], 64, "what the hand had turned is kept");
}

/// In the window of a song, where Space and Delete belong to the tracks.
#[gpui::test]
fn one_builds_a_chord_with_the_keys_alone(cx: &mut TestAppContext) {
    let device = Face::Midi(MidiEffect::Chord);
    let (whole, cx) = Whole::open(cx, device, &CHORD, None);
    let frame = |cx: &mut VisualTestContext| {
        cx.run_until_parked();
        cx.update(|w, cx| whole.shell.update(cx, |shell, cx| shell.tick(w, cx)));
        cx.run_until_parked();
    };
    let tab_to = |start: &str, cx: &mut VisualTestContext| {
        for _ in 0..60 {
            cx.simulate_keystrokes("tab");
            frame(cx);
            if name_in_focus(cx).starts_with(start) {
                return;
            }
        }
        panic!("Tab does not reach {start}");
    };
    let fields = |cx: &VisualTestContext, slot: SlotId| {
        cx.read(|cx| numbers_in(whole.document.read(cx).session().project(), slot))
    };
    frame(cx);
    tab_to("Input, C3", cx);
    cx.simulate_keystrokes("right right");
    frame(cx);
    assert_eq!(name_in_focus(cx), "Input, D3");
    tab_to("Output, D3", cx);
    assert_eq!(name_in_focus(cx), "Output, D3, sounds, Voice 1");
    cx.simulate_keystrokes("up enter");
    // The second one brings the answer of the player.
    frame(cx);
    frame(cx);
    let voices = |cx: &VisualTestContext| {
        let fields = fields(cx, whole.slot);
        VOICES.map(|id| Numbers(&fields).get(id))
    };
    assert_eq!(voices(cx), [0., 4., 7., 12., OFF, OFF]);
    assert_eq!(name_in_focus(cx), "Output, D4, sounds, Voice 4");
    whole.document.update(cx, |doc, _| {
        assert_eq!(
            doc.session_mut().undo(UndoScope::Edits).unwrap(),
            "Change Chord"
        );
    });
    frame(cx);
    assert_eq!(voices(cx), [0., 4., 7., OFF, OFF, OFF]);
    cx.simulate_keystrokes("enter");
    frame(cx);
    frame(cx);
    assert_eq!(voices(cx), [0., 4., 7., 12., OFF, OFF]);
    // Delete takes one away and adds none, and the track stays.
    for _ in 0..2 {
        cx.simulate_keystrokes("backspace");
        frame(cx);
        assert_eq!(voices(cx), [0., 4., 7., OFF, OFF, OFF]);
    }
    assert_eq!(name_in_focus(cx), "Output, D4");
    cx.simulate_keystrokes("space");
    frame(cx);
    assert!(cx.read(|cx| whole.document.read(cx).session().transport().playing));
    whole.close(cx);
}

#[gpui::test]
fn a_changed_chord_takes_its_voice_out_of_the_hand(cx: &mut TestAppContext) {
    let mut hands = hands(cx, &chords_of(&[(60, &[60, 64, 67])]));
    let field = hands.cx.debug_bounds("knob-2").unwrap().center();
    let to = field - point(px(0.), px(20.));
    hands.down(field, Modifiers::none());
    hands.move_to(to);
    assert!(hands.in_fields()[1] > 64);
    assert_eq!(hands.of_key(60), [60, 64, 67]);

    hands
        .desk
        .rig
        .set_midi_chord(hands.slot, 60, &[64, 67])
        .unwrap();
    hands.settle();
    let before = hands.history();
    hands.up(to);
    assert_eq!(hands.of_key(60), [64, 67]);
    assert_eq!(hands.history(), before);
}

#[gpui::test]
fn transpose_takes_the_voice_of_a_key_out_of_the_hand(cx: &mut TestAppContext) {
    let mut hands = hands(cx, &chords_of(&[(60, &[60, 64, 67])]));
    let field = hands.cx.debug_bounds("knob-2").unwrap().center();
    let to = field - point(px(0.), px(20.));
    hands.down(field, Modifiers::none());
    hands.move_to(to);
    assert!(hands.in_fields()[1] > 64);

    let slot = hands.slot;
    hands
        .desk
        .rig
        .edit(|e| e.turn_knobs(slot, &[(MODE, Some(0.))]))
        .unwrap();
    hands.settle();
    let before = hands.history();
    hands.up(to);
    assert_eq!(Numbers(&hands.fields()).get(MODE), 0.);
    assert_eq!(hands.of_key(60), [60, 64, 67]);
    assert_eq!(hands.history(), before);
}

#[gpui::test]
fn a_chord_of_another_key_leaves_the_voice_in_the_hand(cx: &mut TestAppContext) {
    let mut hands = hands(cx, &chords_of(&[(60, &[60, 64, 67])]));
    let field = hands.cx.debug_bounds("knob-2").unwrap().center();
    let to = field - point(px(0.), px(20.));
    hands.down(field, Modifiers::none());
    hands.move_to(to);
    let held = hands.in_fields();
    assert!(held[1] > 64);

    hands
        .desk
        .rig
        .set_midi_chord(hands.slot, 62, &[62, 65])
        .unwrap();
    hands.settle();
    let before = hands.history();
    hands.up(to);
    assert_eq!(hands.of_key(60), held);
    assert_eq!(hands.of_key(62), [62, 65]);
    assert_eq!(hands.history(), before + 1);
}
