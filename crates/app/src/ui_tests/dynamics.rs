//! The windows of the effects that turn a sound down, in the window of a song that plays.

use super::*;
use crate::effect_panel::Face;
use moss_project_model::{NewNote, Slot, SlotId};
use moss_project_session::instrument_presets::Sound;
use moss_project_session::{Effect, Instrument, SlotStatus};

const THRESHOLD: u16 = 0;
const MAKEUP: u16 = 6;
const AUTO_GAIN: u16 = 7;

/// A long chord goes through a Compressor whose window is open.
fn compressed(r: &mut Rig) -> SlotId {
    let slot = r.document.update(r.cx, |w, cx| {
        w.change(cx, |s| {
            let track = s.edit(|e| {
                let track = e.add_track(TrackKind::Instrument, "Organ", None)?;
                let clip = e.add_midi_clip(track, 0, 16 * BAR, "Chord")?;
                let source = e.project().clip(clip).unwrap().source;
                let note = |key| NewNote {
                    start: 0,
                    length: 16 * BAR,
                    key,
                    velocity: 100,
                    hold: Default::default(),
                };
                e.add_notes(source, &[57, 60, 64].map(note))?;
                Ok(track)
            })?;
            s.insert_instrument(track, Instrument::Synth)?;
            let slot = s.insert_effect(track, Effect::Compressor, None)?;
            let knobs = [(THRESHOLD, Some(-40.)), (AUTO_GAIN, Some(1.))];
            s.edit(|e| e.turn_knobs(slot, &knobs))?;
            Ok::<_, moss_project_session::SessionError>(slot)
        })
        .unwrap()
    });
    r.shell.update(r.cx, |s, cx| {
        let document = s.document.clone();
        document.update(cx, |w, cx| s.effects.open(w.session(), slot, cx));
    });
    let started = std::time::Instant::now();
    let is_ready = |w: &Workspace| w.session().slot_state(slot).status == SlotStatus::Ready;
    while !r.cx.read(|cx| is_ready(r.document.read(cx))) {
        assert!(started.elapsed() < support::LIMIT);
        r.tick();
    }
    r.frames();
    slot
}

fn play(r: &mut Rig) {
    (r.document).update(r.cx, |w, _| w.session_mut().play_from(0));
}

/// The song goes on for so many tenths of a second.
fn hear(r: &mut Rig, tenths: usize) {
    for _ in 0..tenths {
        r.advance(100);
    }
    r.frames();
}

fn knobs(r: &mut Rig, slot: SlotId) -> [Option<f64>; 2] {
    let value = |slot: &Slot, id| slot.knobs.get(&id).copied();
    r.project(|p| [MAKEUP, AUTO_GAIN].map(|id| value(p.slot(slot).unwrap(), id)))
}

fn steps(r: &mut Rig) -> usize {
    let history = |w: &Workspace| w.session().editor().history_len();
    r.cx.read(|cx| history(r.document.read(cx)))
}

#[gpui::test]
fn match_loudness_from_the_window_is_one_step(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let slot = compressed(&mut r);
    let (before, history) = (knobs(&mut r, slot), steps(&mut r));
    assert_eq!(before, [None, Some(1.)]);
    play(&mut r);
    hear(&mut r, 2);
    r.click_and_draw("match");
    assert!(r.is_shown("listening"));
    hear(&mut r, 45);
    assert!(r.is_shown("listening"));
    assert_eq!(knobs(&mut r, slot), before, "it still listens");
    hear(&mut r, 6);
    assert!(!r.is_shown("listening"));
    let [makeup, auto_gain] = knobs(&mut r, slot);
    assert!(makeup.unwrap() > 3. && auto_gain == Some(0.), "{makeup:?}");
    assert_eq!(steps(&mut r), history + 1);
    // Not as a turned knob, which Cmd-Z leaves alone.
    r.press("cmd-z", false);
    assert_eq!(knobs(&mut r, slot), before);
}

#[gpui::test]
fn match_loudness_needs_a_song_that_plays(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let slot = compressed(&mut r);
    let (before, history) = (knobs(&mut r, slot), steps(&mut r));
    r.click_and_draw("match");
    // Why stands in the window until somebody has read it.
    hear(&mut r, 3);
    assert!(r.is_shown("listening"));
    r.click_and_draw("listening");
    assert!(!r.is_shown("listening"));
    assert_eq!((knobs(&mut r, slot), steps(&mut r)), (before, history));
}

/// Both tracks sound like what one has heard, and the trial is a step like when Return keeps it.
#[gpui::test]
fn a_duplicate_has_the_preset_that_somebody_tries(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let slot = compressed(&mut r);
    let preset = Face::Fx(Effect::Compressor).presets()[1].clone();
    let track = r.project(|p| p.slot(slot).unwrap().track);
    r.document.update(r.cx, |w, cx| {
        w.select_track(track, cx);
        w.with_session(cx, |s| s.try_preset(slot, Some(&preset)).unwrap());
    });
    let sound = |r: &mut Rig, slot: SlotId| r.project(|p| Sound::of(p, p.slot(slot).unwrap()));
    let (before, history) = (sound(&mut r, slot), steps(&mut r));
    r.press("cmd-d", false);
    r.tick();
    let copy = r.selected_track();
    assert_ne!(copy, track);
    let now = sound(&mut r, slot);
    assert_ne!(now.knobs, before.knobs);
    assert_eq!(now.name, preset.name);
    let of_copy = r.project(|p| {
        let is_compressor = |it: &&Slot| Face::of(&it.device) == Some(Face::Fx(Effect::Compressor));
        p.slots(copy).iter().find(is_compressor).unwrap().id
    });
    assert_eq!(sound(&mut r, of_copy), now);
    assert_eq!(steps(&mut r), history + 2);
}

/// The number would be for other knobs than those that one hears. Who has chosen the preset knows
/// that, and needs no reason.
#[gpui::test]
fn another_preset_ends_match_loudness_without_a_word(cx: &mut TestAppContext) {
    use crate::effect_panel::PanelEvent;
    let mut r = Rig::new(cx);
    let slot = compressed(&mut r);
    let preset = Box::new(Face::Fx(Effect::Compressor).presets()[1].clone());
    let panels = r.shell(|s| s.effects.panels.clone());
    let slot_id = slot.raw();
    let loads = PanelEvent::LoadPreset {
        slot: slot_id,
        preset: preset.clone(),
    };
    let tries = PanelEvent::TryPreset {
        slot: slot_id,
        preset: Some(preset),
    };
    for (event, steps_of_it) in [(loads, 1), (tries, 0)] {
        let (before, history) = (knobs(&mut r, slot), steps(&mut r));
        play(&mut r);
        r.click_and_draw("match");
        hear(&mut r, 20);
        assert!(r.is_shown("listening"));
        panels.update(r.cx, |_, cx| cx.emit(event));
        hear(&mut r, 1);
        assert!(!r.is_shown("listening"));
        let now = knobs(&mut r, slot);
        assert_eq!(now == before, steps_of_it == 0);
        hear(&mut r, 40);
        assert!(!r.is_shown("listening"));
        let history = history + steps_of_it;
        assert_eq!((knobs(&mut r, slot), steps(&mut r)), (now, history));
    }
}

#[gpui::test]
fn a_window_that_closes_ends_match_loudness(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let slot = compressed(&mut r);
    let (before, history) = (knobs(&mut r, slot), steps(&mut r));
    play(&mut r);
    r.click_and_draw("match");
    hear(&mut r, 20);
    r.click_and_draw("effect-close");
    hear(&mut r, 40);
    assert_eq!((knobs(&mut r, slot), steps(&mut r)), (before, history));
    // And it has not gone on when the window is there again.
    r.shell.update(r.cx, |s, cx| {
        let document = s.document.clone();
        document.update(cx, |w, cx| s.effects.open(w.session(), slot, cx));
    });
    hear(&mut r, 1);
    assert!(!r.is_shown("listening"));
}
