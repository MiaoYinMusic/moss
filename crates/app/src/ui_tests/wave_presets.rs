//! The presets of the Wave Synth: the name on the Stage, and the page behind it.

use super::automation::has_wave_synth;
#[cfg(target_os = "linux")]
use super::question::release;
use super::wave_synth::{is_in_view, opened, said};
use super::*;
use crate::commands::{Bounce, ExportTrack, SaveAsTemplate, Undo};
use moss_project_model::{Automated, SlotId, UndoScope};
use moss_project_session::instrument_presets::{InstrumentPreset, InstrumentPresets, Sound};
use moss_project_session::{Changed, FactoryDevice, Instrument, wave_synth};

const WAVE: FactoryDevice = FactoryDevice::Instrument(Instrument::WaveSynth);

fn files(r: &Rig) -> InstrumentPresets {
    InstrumentPresets::of(r.parts.profile.folder())
}

fn sound(r: &mut Rig, slot: SlotId) -> Sound {
    r.project(|p| Sound::of(p, p.slot(slot).unwrap()))
}

fn heard(r: &Rig, slot: SlotId) -> Sound {
    r.cx.read(|cx| {
        let session = r.document.read(cx).session();
        Sound::of(session.project(), session.slot_heard(slot).unwrap())
    })
}

fn steps_of(r: &mut Rig) -> usize {
    let document = r.document.clone();
    (r.cx).read(|cx| document.read(cx).session().editor().history().len())
}

/// The line of a preset in the list.
fn line(r: &Rig, name: &str) -> &'static str {
    let all = files(r).all(WAVE);
    let place = all.iter().position(|it| it.name == name);
    format!("preset-{}", place.unwrap()).leak()
}

fn press(r: &mut Rig, key: &'static str) {
    r.press(key, false);
    r.tick();
    r.frames();
}

fn click(r: &mut Rig, id: &'static str) {
    r.click_and_draw(id);
    r.tick();
    r.frames();
}

fn turn(r: &mut Rig, slot: SlotId, knob: u16, value: f64) {
    r.document.update(r.cx, |w, cx| {
        let turn = |e: &mut moss_project_model::Editor| e.turn_knobs(slot, &[(knob, Some(value))]);
        w.edit(cx, turn).unwrap();
    });
    r.tick();
    r.frames();
}

/// What the song says about a knob.
fn knob(r: &mut Rig, slot: SlotId, id: u16) -> Option<f64> {
    r.project(|p| p.slot(slot).unwrap().knobs.get(&id).copied())
}

/// Types a name into the form and presses Return.
fn save_as(r: &mut Rig, name: &str) {
    click(r, "preset-save-as");
    r.press("cmd-a", false);
    r.enter_text(name);
    r.tick();
    r.frames();
}

#[cfg(not(target_os = "macos"))]
#[gpui::test]
fn ctrl_click_loads_a_wave_synth_preset(cx: &mut TestAppContext) {
    if !has_wave_synth(
        "wave_presets::ctrl_click_loads_a_wave_synth_preset",
        &["en"],
    ) {
        return;
    }
    let (mut r, slot) = opened(cx);
    click(&mut r, "preset-name");
    let kite = r.center(line(&r, "Paper Kite"));
    r.cx.simulate_click(kite, Modifiers::control());
    r.tick();
    r.frames();
    assert_eq!(heard(&r, slot).name, "Paper Kite");
    r.right_click(kite);
    assert!(r.is_shown("item-0"));
}

#[gpui::test]
fn escape_restores_the_wave_sound_without_a_history_step(cx: &mut TestAppContext) {
    if !has_wave_synth(
        "wave_presets::escape_restores_the_wave_sound_without_a_history_step",
        &["en", "zh-Hans"],
    ) {
        return;
    }
    let (mut r, slot) = opened(cx);
    turn(&mut r, slot, 4202, 700.);
    let before = sound(&mut r, slot);
    let steps = steps_of(&mut r);
    click(&mut r, "preset-name");
    let [kite, floor] = ["Paper Kite", "Rubber Floor"].map(|name| line(&r, name));
    assert!(r.is_shown(kite) && r.is_shown(floor));

    // The keys are for the search at once. It finds each word, also in the category.
    r.cx.simulate_input("KITE lead");
    r.frames();
    assert!(r.is_shown(kite) && !r.is_shown(floor));

    // A star changes no song.
    click(&mut r, "star-Paper Kite");
    assert!(files(&r).named(WAVE, "Paper Kite").unwrap().is_starred);
    assert_eq!(sound(&mut r, slot), before);

    // The space bar plays the song with the local trial.
    click(&mut r, kite);
    assert_eq!(heard(&r, slot).name, "Paper Kite");
    assert_ne!(heard(&r, slot).knobs, before.knobs);
    assert_eq!(sound(&mut r, slot), before);
    assert!(r.is_shown(kite));
    assert!(!r.is_playing());
    press(&mut r, "space");
    assert!(r.is_playing());
    press(&mut r, "space");
    click(&mut r, "play");
    assert!(r.is_playing());
    click(&mut r, "stop");
    assert!(!r.is_playing());
    assert_eq!(steps_of(&mut r), steps);
    assert_eq!(heard(&r, slot).name, "Paper Kite");

    click(&mut r, "shelf-favorites");
    press(&mut r, "cmd-f");
    press(&mut r, "cmd-a");
    press(&mut r, "backspace");
    assert!(r.is_shown(kite) && !r.is_shown(floor));

    // Back to the sound before, with the same history.
    press(&mut r, "escape");
    assert_eq!(heard(&r, slot), before);
    assert_eq!(sound(&mut r, slot), before);
    assert!(!r.is_shown(kite) && r.is_shown("preset-name"));
    assert_eq!(steps_of(&mut r), steps);

    // Without another sound there is nothing to bring back.
    click(&mut r, "preset-name");
    press(&mut r, "escape");
    assert_eq!(steps_of(&mut r), steps);
}

/// `turn` is what somebody else does: it does not come from the window.
#[gpui::test]
fn escape_takes_back_nothing_of_others(cx: &mut TestAppContext) {
    if !has_wave_synth("wave_presets::escape_takes_back_nothing_of_others", &["en"]) {
        return;
    }
    let (mut r, slot) = opened(cx);
    // Anna only looks.
    click(&mut r, "preset-name");
    turn(&mut r, slot, 4202, 700.);
    let steps = steps_of(&mut r);
    press(&mut r, "escape");
    assert!(r.is_shown("preset-name"));
    assert_eq!(knob(&mut r, slot, 4202), Some(700.));

    // Ben goes on with the song while Anna tries a preset.
    click(&mut r, "preset-name");
    let kite = line(&r, "Paper Kite");
    click(&mut r, kite);
    turn(&mut r, slot, 4202, 900.);
    let of_both = sound(&mut r, slot);
    press(&mut r, "escape");
    assert_eq!(sound(&mut r, slot), of_both);
    assert_eq!(steps_of(&mut r), steps + 1);

    // Back from the next one she comes to what he has made of it.
    click(&mut r, "preset-name");
    let floor = line(&r, "Rubber Floor");
    click(&mut r, floor);
    press(&mut r, "escape");
    assert_eq!(sound(&mut r, slot), of_both);
}

#[gpui::test]
fn undo_first_gives_up_the_trial_and_then_undoes_the_song_edit(cx: &mut TestAppContext) {
    if !has_wave_synth(
        "wave_presets::undo_first_gives_up_the_trial_and_then_undoes_the_song_edit",
        &["en"],
    ) {
        return;
    }
    let (mut r, slot) = opened(cx);
    let first = sound(&mut r, slot);
    r.edit(|e| {
        wave_synth::assign(e, slot, (3, 0), 40., None, None).unwrap();
    });
    r.tick();
    let edited = sound(&mut r, slot);
    let steps = steps_of(&mut r);
    click(&mut r, "preset-name");
    let kite = line(&r, "Paper Kite");
    click(&mut r, kite);
    press(&mut r, "cmd-z");
    assert_eq!(heard(&r, slot), edited);
    assert_eq!(sound(&mut r, slot), edited);
    assert_eq!(steps_of(&mut r), steps);
    press(&mut r, "escape");
    press(&mut r, "cmd-z");
    assert_eq!(sound(&mut r, slot), first);
    press(&mut r, "escape");
    assert_eq!(sound(&mut r, slot), first);
}

/// Who tries a sound also turns its macros.
#[gpui::test]
fn the_first_macro_move_keeps_the_trial_and_release_adds_the_turn(cx: &mut TestAppContext) {
    if !has_wave_synth(
        "wave_presets::the_first_macro_move_keeps_the_trial_and_release_adds_the_turn",
        &["en"],
    ) {
        return;
    }
    let (mut r, slot) = opened(cx);
    turn(&mut r, slot, 4202, 700.);
    let before = sound(&mut r, slot);
    click(&mut r, "preset-name");
    let kite = line(&r, "Paper Kite");
    click(&mut r, kite);
    let tried = heard(&r, slot);
    let steps = steps_of(&mut r);
    assert_eq!(sound(&mut r, slot), before);
    let macro_1 = r.center("knob-4010");
    let end = macro_1 - point(px(0.), px(40.));
    r.drag_moves(macro_1, end, Modifiers::none());
    r.tick();
    r.frames();
    assert_eq!(sound(&mut r, slot), tried);
    assert_eq!(steps_of(&mut r), steps + 1);
    r.cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::none());
    r.tick();
    r.frames();
    assert_eq!(steps_of(&mut r), steps + 2);
    assert_ne!(knob(&mut r, slot, 4010), tried.knobs.get(&4010).copied());
    press(&mut r, "escape");
    let everything = |r: &mut Rig| {
        (r.document)
            .update(r.cx, |w, _| w.session_mut().undo(UndoScope::Everything))
            .unwrap();
        sound(r, slot)
    };
    assert_eq!(everything(&mut r), tried);
    assert_eq!(everything(&mut r), before);
}

/// What the hand writes goes into a curve, so the sound in the song is still that of the preset.
#[gpui::test]
fn writing_macro_automation_keeps_the_trial(cx: &mut TestAppContext) {
    if !has_wave_synth(
        "wave_presets::writing_macro_automation_keeps_the_trial",
        &["en"],
    ) {
        return;
    }
    let (mut r, slot) = opened(cx);
    turn(&mut r, slot, 4202, 700.);
    let track = r.project(|p| p.slot(slot).unwrap().track);
    r.document.update(r.cx, |w, cx| {
        let touch = moss_project_session::AutomationMode::Touch;
        w.with_session(cx, |s| s.set_automation_mode(&[track], touch));
    });
    press(&mut r, "space");
    assert!(r.is_playing());
    click(&mut r, "preset-name");
    let kite = line(&r, "Paper Kite");
    click(&mut r, kite);
    let loaded = heard(&r, slot);
    let macro_1 = r.center("knob-4010");
    r.drag(macro_1, macro_1 - point(px(0.), px(40.)));
    r.tick();
    r.frames();
    let curve = moss_project_model::Automated::Knob(slot, 4010);
    assert!(r.project(|p| p.curve(curve).is_some()));
    assert_eq!(sound(&mut r, slot), loaded);
    press(&mut r, "escape");
    assert_eq!(sound(&mut r, slot), loaded);
}

/// Without the page there is no search, and nothing that Escape could go back to.
#[gpui::test]
fn closing_the_window_keeps_the_trial_and_leaves_the_browser_closed(cx: &mut TestAppContext) {
    if !has_wave_synth(
        "wave_presets::closing_the_window_keeps_the_trial_and_leaves_the_browser_closed",
        &["en"],
    ) {
        return;
    }
    let (mut r, slot) = opened(cx);
    let strip: &str = format!("slot-{}", slot.raw()).leak();
    click(&mut r, "preset-name");
    let kite = line(&r, "Paper Kite");
    let steps = steps_of(&mut r);
    click(&mut r, kite);
    click(&mut r, "shelf-favorites");
    assert_eq!(steps_of(&mut r), steps);
    click(&mut r, "effect-close");
    assert_eq!(steps_of(&mut r), steps + 1);
    assert_eq!(sound(&mut r, slot).name, "Paper Kite");
    click(&mut r, strip);
    assert!(r.is_shown("preset-name") && !r.is_shown("shelf-all"));
    // The favorites are still open there, and nothing has a star.
    click(&mut r, "preset-name");
    assert!(r.is_shown("search-presets"));
    let kite = line(&r, "Paper Kite");
    assert!(!r.is_shown(kite));
}

#[gpui::test]
fn the_menu_stays_with_its_preset(cx: &mut TestAppContext) {
    if !has_wave_synth("wave_presets::the_menu_stays_with_its_preset", &["en"]) {
        return;
    }
    let (mut r, slot) = opened(cx);
    // As an agent does it, or another window.
    let save = |r: &mut Rig, name: &str| {
        let files = files(r);
        r.edit(|e| {
            files.save(e, slot, name, "Other", None, false).unwrap();
        });
        r.tick();
        r.tick();
        r.frames();
    };
    let own = |r: &Rig| -> Vec<_> {
        let all = files(r).all(WAVE).into_iter().filter(|it| it.is_own());
        all.map(|it| (it.name, it.is_starred)).collect()
    };
    let open = |r: &mut Rig, name: &str| {
        let line = line(r, name);
        let at = r.center(line);
        r.right_click(at);
        assert!(r.is_shown("item-0"));
    };
    let pair = |name: &str, is_starred| (name.to_owned(), is_starred);
    save(&mut r, "Middle");
    click(&mut r, "preset-name");
    click(&mut r, "shelf-own");
    open(&mut r, "Middle");
    save(&mut r, "Early");
    assert!(r.is_shown("item-0"));
    click(&mut r, "item-0");
    assert_eq!(own(&r), [pair("Early", false), pair("Middle", true)]);

    // A line stands for what it said, also if somebody has done it meanwhile.
    open(&mut r, "Middle");
    files(&r).star(WAVE, "Middle", false).unwrap();
    r.tick();
    r.frames();
    click(&mut r, "item-0");
    assert_eq!(own(&r), [pair("Early", false), pair("Middle", false)]);
    open(&mut r, "Middle");
    let delete = |file: &std::path::Path| std::fs::remove_file(file).map_err(|e| e.to_string());
    files(&r).delete(WAVE, "Middle", delete).unwrap();
    r.tick();
    r.frames();
    click(&mut r, "item-0");
    assert_eq!(own(&r), [pair("Early", false)]);
}

/// As in the menu of a template. On Linux, the Trash takes nothing from another disk.
#[gpui::test]
fn what_cannot_go_to_the_trash_is_not_offered(cx: &mut TestAppContext) {
    if !has_wave_synth(
        "wave_presets::what_cannot_go_to_the_trash_is_not_offered",
        &["en"],
    ) {
        return;
    }
    let (mut r, slot) = opened(cx);
    let all = files(&r);
    r.edit(|e| {
        all.save(e, slot, "Mine", "Other", None, false).unwrap();
    });
    r.tick();
    r.frames();
    click(&mut r, "preset-name");
    click(&mut r, "shelf-own");
    let mine = line(&r, "Mine");
    let at = r.center(mine);
    r.right_click(at);
    // A star, Save As, Rename and Show are always there.
    assert!(r.is_shown("item-3"));
    let file = all.named(WAVE, "Mine").unwrap();
    let can_trash = crate::macos::can_trash(file.file().unwrap());
    assert_eq!(r.is_shown("item-4"), can_trash);
}

#[gpui::test]
fn cmd_f_opens_the_presets_from_each_page(cx: &mut TestAppContext) {
    if !has_wave_synth(
        "wave_presets::cmd_f_opens_the_presets_from_each_page",
        &["en"],
    ) {
        return;
    }
    let (mut r, slot) = opened(cx);
    for page in ["wave-Sound", "wave-Filter", "wave-Effects", "wave-Matrix"] {
        click(&mut r, "wave-Sound");
        click(&mut r, page);
        press(&mut r, "cmd-f");
        assert!(r.is_shown("search-presets"), "{page}");
        r.cx.simulate_input("kite");
        r.frames();
        press(&mut r, "enter");
        assert_eq!(heard(&r, slot).name, "Paper Kite", "{page}");
        press(&mut r, "escape");
        assert_eq!(sound(&mut r, slot).name, "", "{page}");
    }
    // After a press somewhere else it is for the sounds of the project again.
    r.cx.simulate_click(point(px(300.), px(880.)), Modifiers::none());
    press(&mut r, "cmd-f");
    assert!(!r.is_shown("search-presets"));
}

#[gpui::test]
fn the_smallest_window_shows_the_preset_that_the_arrows_load(cx: &mut TestAppContext) {
    if !has_wave_synth(
        "wave_presets::the_smallest_window_shows_the_preset_that_the_arrows_load",
        &["en"],
    ) {
        return;
    }
    let (mut r, slot) = opened(cx);
    let files = files(&r);
    r.edit(|e| {
        for n in 10..50 {
            let name = format!("Mine {n}");
            files.save(e, slot, &name, "Other", None, false).unwrap();
        }
    });
    r.cx.simulate_resize(MIN_WINDOW);
    r.tick();
    click(&mut r, "preset-name");
    for key in ["down"; 60].into_iter().chain(["up"; 60]) {
        press(&mut r, key);
        let name = heard(&r, slot).name;
        let loaded = line(&r, &name);
        assert!(is_in_view(&mut r, slot, loaded), "{key} to {name}");
    }
}

#[gpui::test]
fn save_as_asks_before_replacing(cx: &mut TestAppContext) {
    if !has_wave_synth("wave_presets::save_as_asks_before_replacing", &["en"]) {
        return;
    }
    let (mut r, slot) = opened(cx);
    click(&mut r, "preset-name");
    save_as(&mut r, "Growl");
    assert_eq!(sound(&mut r, slot).name, "Growl");
    let written = |r: &Rig| files(r).named(WAVE, "Growl").unwrap();
    let first = written(&r);
    assert_eq!(first.category(), "Other");
    assert!(!said(&mut r).contains("(Edited)"));

    // Another sound with this name, and another category from the menu.
    turn(&mut r, slot, 4202, 700.);
    assert!(said(&mut r).contains("(Edited)"));
    click(&mut r, "preset-save-as");
    click(&mut r, "preset-category");
    click(&mut r, "item-0");
    for (answer, is_replaced) in [("Cancel", false), ("Replace", true)] {
        r.press("cmd-a", false);
        r.enter_text("Growl");
        assert_eq!(written(&r), first);
        r.cx.simulate_prompt_answer(answer);
        // It is written, and the window reads it.
        r.tick();
        r.tick();
        r.frames();
        assert_eq!(written(&r) != first, is_replaced, "{answer}");
        assert_eq!(!r.is_shown("preset-ok"), is_replaced, "{answer}");
    }
    assert_eq!(written(&r).category(), "Bass");
    assert!(!said(&mut r).contains("(Edited)"));

    // Save asks nothing: that one is meant.
    turn(&mut r, slot, 4202, 900.);
    click(&mut r, "preset-save");
    assert_eq!(written(&r).sound().unwrap().values[&4202], 900.);
    assert_eq!(
        files(&r).all(WAVE).iter().filter(|it| it.is_own()).count(),
        1
    );

    // But not that somebody changes one of Moss.
    let kite = line(&r, "Paper Kite");
    click(&mut r, kite);
    turn(&mut r, slot, 4202, 700.);
    click(&mut r, "preset-save");
    assert!(r.is_shown("preset-ok"));
    r.press("enter", false);
    r.tick();
    r.cx.simulate_prompt_answer("Cancel");
    assert!(!files(&r).named(WAVE, "Paper Kite").unwrap().is_own());
    // What no file can be called is said beside the field.
    r.press("cmd-a", false);
    r.enter_text("a/b");
    r.frames();
    assert!(r.is_shown("preset-problem") && r.is_shown("preset-ok"));
}

#[gpui::test]
fn a_preset_of_a_newer_moss_is_grey_and_says_why(cx: &mut TestAppContext) {
    if !has_wave_synth(
        "wave_presets::a_preset_of_a_newer_moss_is_grey_and_says_why",
        &["en"],
    ) {
        return;
    }
    let (mut r, slot) = opened(cx);
    let folder = files(&r).files(WAVE);
    std::fs::create_dir_all(&folder).unwrap();
    let text = "moss preset 2\ndevice Wave Synth\nend\n";
    std::fs::write(folder.join("Future.mosspreset"), text).unwrap();
    let before = sound(&mut r, slot);
    click(&mut r, "preset-name");
    let future = line(&r, "Future");
    let why = "“Future” comes from a newer version of Moss. Update Moss and try again.";
    assert!(said(&mut r).contains(why));
    assert!(!r.is_shown("preset-problem"));
    click(&mut r, future);
    assert!(r.is_shown("preset-problem"));
    assert_eq!(sound(&mut r, slot), before);
    // The arrows leave it out.
    click(&mut r, "shelf-own");
    press(&mut r, "down");
    assert_eq!(sound(&mut r, slot), before);
}

#[gpui::test]
fn the_arrows_go_through_what_the_list_shows(cx: &mut TestAppContext) {
    if !has_wave_synth(
        "wave_presets::the_arrows_go_through_what_the_list_shows",
        &["en"],
    ) {
        return;
    }
    let (mut r, slot) = opened(cx);
    let name = |r: &mut Rig| sound(r, slot).name;
    let all: Vec<_> = files(&r).all(WAVE).into_iter().map(|it| it.name).collect();
    click(&mut r, "preset-next");
    click(&mut r, "preset-next");
    assert_eq!(name(&mut r), all[1]);
    click(&mut r, "preset-previous");
    click(&mut r, "preset-previous");
    assert_eq!(name(&mut r), all[all.len() - 1]);

    // An agent gives stars, and the window goes on with these.
    files(&r).star(WAVE, &all[2], true).unwrap();
    files(&r).star(WAVE, &all[5], true).unwrap();
    r.tick();
    click(&mut r, "preset-name");
    click(&mut r, "shelf-favorites");
    // The first Return tries a preset and the second keeps it.
    press(&mut r, "enter");
    assert_eq!(heard(&r, slot).name, all[2]);
    press(&mut r, "enter");
    assert_eq!(name(&mut r), all[2]);
    assert!(r.is_shown("preset-next"));
    for wanted in [5, 2, 5] {
        click(&mut r, "preset-next");
        assert_eq!(name(&mut r), all[wanted]);
    }
}

#[gpui::test]
fn everything_about_a_preset_works_with_keys(cx: &mut TestAppContext) {
    if !has_wave_synth(
        "wave_presets::everything_about_a_preset_works_with_keys",
        &["en"],
    ) {
        return;
    }
    let (mut r, slot) = opened(cx);
    let name = |r: &mut Rig| sound(r, slot).name;
    click(&mut r, "preset-name");
    r.cx.simulate_input("rubber");
    r.frames();
    press(&mut r, "enter");
    assert_eq!(heard(&r, slot).name, "Rubber Floor");
    let all: Vec<_> = files(&r).all(WAVE).into_iter().map(|it| it.name).collect();
    // The search has only this one.
    press(&mut r, "down");
    assert_eq!(heard(&r, slot).name, "Rubber Floor");
    // The lines of its menu: a star, and Save As.
    for key in ["ctrl-enter", "enter"] {
        press(&mut r, key);
    }
    assert!(files(&r).named(WAVE, "Rubber Floor").unwrap().is_starred);
    let (tried, before) = (heard(&r, slot), sound(&mut r, slot));
    assert_ne!(tried.knobs, before.knobs);
    for key in ["ctrl-enter", "down", "enter", "cmd-a"] {
        press(&mut r, key);
    }
    // The form alone leaves the song as it is.
    assert!(r.is_shown("preset-ok"));
    assert_eq!(sound(&mut r, slot), before);
    r.cx.simulate_input("Mine");
    // The arrows choose the category.
    for key in ["down", "down", "up", "enter"] {
        press(&mut r, key);
    }
    let mine = files(&r).named(WAVE, "Mine").unwrap();
    assert_eq!((mine.is_own(), mine.category()), (true, "Lead"));
    // The song and the file have what sounded.
    let now = sound(&mut r, slot);
    assert_eq!((&now.name[..], &now.knobs), ("Mine", &tried.knobs));
    assert!(!mine.differs_from(&now));
    // To the own ones, over the favorites.
    press(&mut r, "cmd-f");
    press(&mut r, "cmd-a");
    press(&mut r, "backspace");
    let mine = line(&r, "Mine");
    let floor = line(&r, "Rubber Floor");
    click(&mut r, mine);
    press(&mut r, "right");
    assert!(r.is_shown(floor) && !r.is_shown(mine));
    press(&mut r, "right");
    assert!(!r.is_shown(floor) && r.is_shown(mine));
    // It gets another name, and goes on being tried.
    for key in ["ctrl-enter", "down", "down", "enter", "cmd-a"] {
        press(&mut r, key);
    }
    r.cx.simulate_input("Yours");
    press(&mut r, "enter");
    assert_eq!(heard(&r, slot).name, "Yours");
    assert_eq!(name(&mut r), "Mine");
    assert!(files(&r).named(WAVE, "Mine").is_err());
    // Return keeps the sound and closes the page.
    press(&mut r, "enter");
    assert!(r.is_shown("preset-name"));
    assert_eq!(name(&mut r), "Yours");
    assert!(all.iter().all(|it| files(&r).named(WAVE, it).is_ok()));
}

#[cfg(not(target_os = "macos"))]
#[gpui::test]
fn the_preset_menu_key_uses_the_marked_preset_and_leaves_search_alone(cx: &mut TestAppContext) {
    let test = "wave_presets::the_preset_menu_key_uses_the_marked_preset_and_leaves_search_alone";
    if !has_wave_synth(test, &["en"]) {
        return;
    }
    let (mut r, _) = opened(cx);
    click(&mut r, "preset-name");
    press(&mut r, "shift-f10");
    assert!(!r.is_shown("item-0"));
    let floor = line(&r, "Rubber Floor");
    click(&mut r, floor);
    press(&mut r, "menu");
    assert!(r.is_shown("item-0"));
    press(&mut r, "enter");
    assert!(files(&r).named(WAVE, "Rubber Floor").unwrap().is_starred);
    assert!(!r.is_shown("item-0"));
    assert!(r.is_shown(floor));
}

/// The window of a Wave Synth is higher than the smallest window of Moss, so it scrolls there.
#[cfg(not(target_os = "macos"))]
#[gpui::test]
fn the_menu_of_a_preset_out_of_sight_is_in_sight_in_a_small_window(cx: &mut TestAppContext) {
    let test = "wave_presets::the_menu_of_a_preset_out_of_sight_is_in_sight_in_a_small_window";
    if !has_wave_synth(test, &["en"]) {
        return;
    }
    let (mut r, slot) = opened(cx);
    r.document.update(r.cx, |w, cx| {
        for n in (0..40).rev() {
            let name = format!("Own {n:02}");
            w.change(cx, |s| {
                s.save_instrument_preset(slot, &name, "Bass", None, true)
            })
            .unwrap();
        }
    });
    r.cx.simulate_resize(MIN_WINDOW);
    r.tick();
    click(&mut r, "preset-name");
    let first = line(&r, "Own 00");
    click(&mut r, first);
    let panel: &str = format!("effect-{}", slot.raw()).leak();
    let above_the_list = r.cx.debug_bounds(panel).unwrap().origin + point(px(300.), px(60.));
    let turn = |r: &mut Rig, position, by| {
        r.cx.simulate_event(gpui::ScrollEvent {
            position,
            delta: gpui::ScrollDelta::Pixels(point(px(0.), px(by))),
            ..Default::default()
        });
        r.frames();
    };
    let on_the_list = r.center(first);
    turn(&mut r, on_the_list, -400.);
    turn(&mut r, above_the_list, -400.);
    assert!(!is_in_view(&mut r, slot, first));
    press(&mut r, "menu");
    assert!(is_in_view(&mut r, slot, "item-0"));
}

/// It has chosen in the menu, and then the page gets it. X11 does not say that it is held.
#[cfg(target_os = "linux")]
#[gpui::test]
fn a_held_enter_does_not_close_the_page(cx: &mut TestAppContext) {
    if !has_wave_synth(
        "wave_presets::a_held_enter_does_not_close_the_page",
        &["en"],
    ) {
        return;
    }
    let (mut r, _) = opened(cx);
    super::held_keys::as_on_x11(&mut r);
    click(&mut r, "preset-name");
    let floor = line(&r, "Rubber Floor");
    click(&mut r, floor);
    press(&mut r, "shift-f10");
    release(&mut r, "enter");
    super::held_keys::hold(&mut r, "enter");
    r.frames();
    assert!(files(&r).named(WAVE, "Rubber Floor").unwrap().is_starred);
    assert!(r.is_shown(floor) && !r.is_shown("preset-name"));
    release(&mut r, "enter");
    press(&mut r, "enter");
    assert!(r.is_shown("preset-name"));
}

/// The first time, a table takes longer than a picture of the window.
#[gpui::test]
fn the_old_sound_stays_until_the_tables_of_the_next_are_there(cx: &mut TestAppContext) {
    // Each table is built once in a process, and other tests need some of them.
    let test = "wave_presets::the_old_sound_stays_until_the_tables_of_the_next_are_there";
    if !has_wave_synth(test, &["en"]) {
        return;
    }
    let (mut r, slot) = opened(cx);
    let is_there = |preset: &InstrumentPreset| {
        let mut knobs = preset.sound().unwrap().values.iter();
        knobs.all(|(id, value)| wave_synth::is_prepared(*id, *value))
    };
    let next = files(&r).all(WAVE).into_iter().find(|it| !is_there(it));
    let next = next.unwrap();
    click(&mut r, "preset-name");
    r.cx.simulate_input(&next.name);
    let before = sound(&mut r, slot);
    let enter = gpui::Keystroke::parse("enter").unwrap();
    r.cx.update(|w, cx| w.dispatch_keystroke(enter, cx));
    assert!(sound(&mut r, slot) == before && !is_there(&next));
    r.cx.run_until_parked();
    assert_eq!(heard(&r, slot).name, next.name);
    assert!(is_there(&next));

    // Who is faster than that goes on from the one that is still to come.
    r.press("cmd-f", false);
    r.press("cmd-a", false);
    r.press("backspace", false);
    let all = files(&r).all(WAVE);
    let place = all.iter().position(|it| it.name == next.name).unwrap();
    let down = gpui::Keystroke::parse("down").unwrap();
    for _ in 0..3 {
        r.cx.update(|w, cx| w.dispatch_keystroke(down.clone(), cx));
    }
    r.cx.run_until_parked();
    assert_eq!(heard(&r, slot).name, all[(place + 3) % all.len()].name);
}

#[gpui::test]
fn an_own_preset_that_cannot_be_written_says_why_in_the_browser(cx: &mut TestAppContext) {
    if !has_wave_synth(
        "wave_presets::an_own_preset_that_cannot_be_written_says_why_in_the_browser",
        &["en"],
    ) {
        return;
    }
    let (mut r, slot) = opened(cx);
    click(&mut r, "preset-name");
    save_as(&mut r, "Copper");
    turn(&mut r, slot, 4202, 700.);
    let folder = files(&r).files(WAVE);
    let path = folder.join("Copper.mosspreset");
    let saved = std::fs::read(&path).unwrap();
    let obstruction = folder.join("Copper.new");
    std::fs::create_dir(&obstruction).unwrap();
    let reason = std::fs::File::create(obstruction).unwrap_err();
    let problem = moss_ui_kit::words::say(&format!("The preset could not be saved: {reason}"));
    click(&mut r, "preset-save");
    assert_eq!(std::fs::read(path).unwrap(), saved);
    assert!(r.is_shown("preset-problem"));
    assert!(!r.is_shown("preset-ok"));
    assert!(said(&mut r).contains(problem.as_str()));
    assert!(r.cx.read(|cx| r.document.read(cx).notices.banner().is_none()));
}

#[gpui::test]
fn a_star_that_cannot_be_written_says_why_also_without_the_browser(cx: &mut TestAppContext) {
    let test = "wave_presets::a_star_that_cannot_be_written_says_why_also_without_the_browser";
    if !has_wave_synth(test, &["en"]) {
        return;
    }
    let (mut r, _) = opened(cx);
    click(&mut r, "preset-name");
    save_as(&mut r, "Copper");
    press(&mut r, "escape");
    assert!(!r.is_shown("search-presets"));
    // No file can be made where a folder is.
    let folder = r.parts.profile.folder().join("Presets");
    let obstruction = folder.join("favorites.new");
    std::fs::create_dir(&obstruction).unwrap();
    let reason = std::fs::File::create(obstruction).unwrap_err();
    let problem = format!("Moss couldn’t save the favorites: {reason}");
    let banner = |r: &Rig| {
        r.cx.read(|cx| {
            let banner = r.document.read(cx).notices.banner();
            banner.map(|it| it.text.to_string())
        })
    };
    click(&mut r, "star-Copper");
    let told = banner(&r).unwrap();
    assert!(told.starts_with(&problem), "{told}");
    assert!(!files(&r).named(WAVE, "Copper").unwrap().is_starred);

    // The browser has a place for it.
    r.document.update(r.cx, |w, _| w.notices.dismiss());
    click(&mut r, "preset-name");
    assert!(!r.is_shown("preset-problem"));
    click(&mut r, "star-Copper");
    assert!(r.is_shown("preset-problem"));
    assert!(said(&mut r).contains(problem.as_str()));
    assert_eq!(banner(&r), None);
}

#[gpui::test]
fn bounce_export_and_template_dialogs_keep_the_trial(cx: &mut TestAppContext) {
    if !has_wave_synth(
        "wave_presets::bounce_export_and_template_dialogs_keep_the_trial",
        &["en"],
    ) {
        return;
    }
    let (mut r, slot) = opened(cx);
    for name in ["Paper Kite", "Rubber Floor", "Thin Wire"] {
        let steps = steps_of(&mut r);
        click(&mut r, "preset-name");
        let row = line(&r, name);
        click(&mut r, row);
        let tried = heard(&r, slot);
        assert_eq!(tried.name, name);
        assert_eq!(steps_of(&mut r), steps);
        match name {
            "Paper Kite" => r.cx.dispatch_action(Bounce),
            "Rubber Floor" => r.cx.dispatch_action(ExportTrack),
            _ => r.cx.dispatch_action(SaveAsTemplate),
        }
        r.frames();
        assert!(r.shell(|shell| shell.bounce_dialog.is_some()));
        assert_eq!(sound(&mut r, slot), tried);
        assert_eq!(steps_of(&mut r), steps + 1);
        press(&mut r, "escape");
        assert!(r.shell(|shell| shell.bounce_dialog.is_none()));
        if r.is_shown("search-presets") {
            press(&mut r, "escape");
        }
    }
}

/// Chooses a preset whose tables are not there yet, and does something before they are.
fn chosen_and(r: &mut Rig, then: impl FnOnce(&mut gpui::Window, &mut gpui::App)) -> String {
    let all = files(r).all(WAVE);
    let is_there = |preset: &InstrumentPreset| {
        let mut values = preset.sound().unwrap().values.iter();
        values.all(|(&id, &value)| wave_synth::is_prepared(id, value))
    };
    let next = all.iter().find(|preset| !is_there(preset)).unwrap();
    r.cx.simulate_input(&next.name);
    r.frames();
    // None of these lets the tables be made.
    r.cx.update(|w, cx| {
        w.dispatch_keystroke(gpui::Keystroke::parse("enter").unwrap(), cx);
    });
    // The keys go back to the song after the first picture.
    for _ in 0..2 {
        r.cx.update(|w, cx| w.draw(cx).clear(cx));
    }
    r.cx.update(then);
    assert!(!is_there(next));
    r.tick();
    r.frames();
    next.name.clone()
}

#[gpui::test]
fn a_preset_that_is_not_heard_yet_is_given_up_with_escape_undo_or_another_song(
    cx: &mut TestAppContext,
) {
    let test = concat!(
        "wave_presets::",
        "a_preset_that_is_not_heard_yet_is_given_up_with_escape_undo_or_another_song",
    );
    if !has_wave_synth(test, &["en"]) {
        return;
    }
    let (mut r, slot) = opened(cx);
    let before = sound(&mut r, slot);
    let ways = [
        "escape",
        "undo",
        "undo after an edit",
        "undo with a trial",
        "another song",
    ];
    for way in ways {
        if way == "undo after an edit" {
            r.edit(|e| {
                e.add_track(TrackKind::Audio, "Vocals", None).unwrap();
            });
            r.tick();
        }
        let steps = steps_of(&mut r);
        click(&mut r, "preset-name");
        if way == "undo with a trial" {
            let kite = line(&r, "Paper Kite");
            click(&mut r, kite);
            assert_eq!(heard(&r, slot).name, "Paper Kite");
            press(&mut r, "cmd-f");
        }
        let panels = (r.cx).read(|cx| r.shell.read(cx).effects.panels.clone());
        chosen_and(&mut r, |w, cx| match way {
            "escape" => {
                w.dispatch_keystroke(gpui::Keystroke::parse("escape").unwrap(), cx);
            }
            "another song" => panels.update(cx, |panels, cx| panels.song_changed(cx)),
            _ => w.dispatch_action(Box::new(Undo), cx),
        });
        assert_eq!(r.is_shown("search-presets"), way != "escape", "{way}");
        assert_eq!(heard(&r, slot), before, "{way}");
        assert_eq!(sound(&mut r, slot), before, "{way}");
        assert_eq!(steps_of(&mut r), steps, "{way}");
        if way != "escape" {
            press(&mut r, "escape");
        }
    }
}

#[gpui::test]
fn return_keeps_a_preset_whose_tables_come_later(cx: &mut TestAppContext) {
    let test = "wave_presets::return_keeps_a_preset_whose_tables_come_later";
    if !has_wave_synth(test, &["en"]) {
        return;
    }
    let (mut r, slot) = opened(cx);
    let steps = steps_of(&mut r);
    click(&mut r, "preset-name");
    let name = chosen_and(&mut r, |w, cx| {
        w.dispatch_keystroke(gpui::Keystroke::parse("enter").unwrap(), cx);
    });
    assert!(!r.is_shown("search-presets"));
    assert_eq!(sound(&mut r, slot).name, name);
    assert_eq!(steps_of(&mut r), steps + 1);
}

#[gpui::test]
fn what_return_has_kept_stays_kept_when_the_browser_opens_again(cx: &mut TestAppContext) {
    let test = "wave_presets::what_return_has_kept_stays_kept_when_the_browser_opens_again";
    if !has_wave_synth(test, &["en"]) {
        return;
    }
    let (mut r, slot) = opened(cx);
    let steps = steps_of(&mut r);
    click(&mut r, "preset-name");
    let panels = (r.cx).read(|cx| r.shell.read(cx).effects.panels.clone());
    let name = chosen_and(&mut r, |w, cx| {
        w.dispatch_keystroke(gpui::Keystroke::parse("enter").unwrap(), cx);
        panels.update(cx, |panels, cx| panels.search(w, cx));
    });
    assert!(r.is_shown("search-presets"));
    assert_eq!(sound(&mut r, slot).name, name);
    press(&mut r, "escape");
    assert_eq!(sound(&mut r, slot).name, name);
    assert_eq!(steps_of(&mut r), steps + 1);
}

#[gpui::test]
fn save_is_ready_before_the_next_tick(cx: &mut TestAppContext) {
    if !has_wave_synth("wave_presets::save_is_ready_before_the_next_tick", &["en"]) {
        return;
    }
    let (mut r, _) = opened(cx);
    click(&mut r, "preset-name");
    let kite = line(&r, "Paper Kite");
    // Without a tick, which would bring the news in any case.
    for id in [kite, "preset-save"] {
        let at = r.cx.debug_bounds(id).unwrap().center();
        r.cx.simulate_click(at, gpui::Modifiers::none());
        r.cx.update(|w, cx| w.draw(cx).clear(cx));
    }
    assert!(r.is_shown("preset-ok"));
}

#[gpui::test]
fn save_right_after_save_as_never_writes_into_the_preset_before(cx: &mut TestAppContext) {
    if !has_wave_synth(
        "wave_presets::save_right_after_save_as_never_writes_into_the_preset_before",
        &["en"],
    ) {
        return;
    }
    let (mut r, slot) = opened(cx);
    click(&mut r, "preset-name");
    save_as(&mut r, "Copper");
    let copper = files(&r).named(WAVE, "Copper").unwrap();
    turn(&mut r, slot, 4202, 700.);
    // Without a tick, which would bring the news in any case.
    r.click_and_draw("preset-save-as");
    r.press("cmd-a", false);
    r.enter_text("Birch");
    r.frames();
    r.click_and_draw("preset-save");
    r.tick();
    assert_eq!(files(&r).named(WAVE, "Copper").unwrap(), copper);
    let birch = files(&r).named(WAVE, "Birch").unwrap();
    assert_eq!(birch.sound().unwrap().values[&4202], 700.);
}

#[gpui::test]
fn save_right_after_rename_does_not_bring_the_old_file_back(cx: &mut TestAppContext) {
    if !has_wave_synth(
        "wave_presets::save_right_after_rename_does_not_bring_the_old_file_back",
        &["en"],
    ) {
        return;
    }
    let (mut r, slot) = opened(cx);
    click(&mut r, "preset-name");
    save_as(&mut r, "Copper");
    turn(&mut r, slot, 4202, 700.);
    // The fourth line of the menu asks for another name.
    for key in ["ctrl-enter", "down", "down", "down", "enter", "cmd-a"] {
        press(&mut r, key);
    }
    r.cx.simulate_input("Birch");
    // Neither a tick nor the files that are read again bring the news.
    r.cx.update(|w, cx| {
        w.dispatch_keystroke(gpui::Keystroke::parse("enter").unwrap(), cx);
    });
    r.cx.update(|w, cx| w.draw(cx).clear(cx));
    let at = r.cx.debug_bounds("preset-save").unwrap().center();
    let down = gpui::MouseDownEvent {
        position: at,
        button: gpui::MouseButton::Left,
        modifiers: gpui::Modifiers::none(),
        click_count: 1,
        first_mouse: false,
    };
    r.cx.update(|w, cx| {
        w.dispatch_event(gpui::PlatformInput::MouseDown(down), cx);
    });
    r.tick();
    r.frames();
    assert!(files(&r).named(WAVE, "Birch").is_ok());
    assert!(files(&r).named(WAVE, "Copper").is_err());
}

#[gpui::test]
fn escape_gives_up_no_preset_that_return_has_kept_after_a_trial(cx: &mut TestAppContext) {
    let test = "wave_presets::escape_gives_up_no_preset_that_return_has_kept_after_a_trial";
    if !has_wave_synth(test, &["en"]) {
        return;
    }
    let (mut r, slot) = opened(cx);
    let steps = steps_of(&mut r);
    click(&mut r, "preset-name");
    let kite = line(&r, "Paper Kite");
    click(&mut r, kite);
    press(&mut r, "cmd-f");
    let panels = (r.cx).read(|cx| r.shell.read(cx).effects.panels.clone());
    let name = chosen_and(&mut r, |w, cx| {
        w.dispatch_keystroke(gpui::Keystroke::parse("enter").unwrap(), cx);
        panels.update(cx, |panels, cx| panels.search(w, cx));
        w.dispatch_keystroke(gpui::Keystroke::parse("escape").unwrap(), cx);
    });
    assert!(!r.is_shown("search-presets"));
    assert_eq!(sound(&mut r, slot).name, name);
    assert_eq!(steps_of(&mut r), steps + 1);
}

/// Then Save never writes it over the preset before.
#[gpui::test]
fn the_window_knows_a_trial_that_changes_only_the_slot(cx: &mut TestAppContext) {
    if !has_wave_synth(
        "wave_presets::the_window_knows_a_trial_that_changes_only_the_slot",
        &["en"],
    ) {
        return;
    }
    let (mut r, slot) = opened(cx);
    let kite = files(&r).named(WAVE, "Paper Kite").unwrap();
    assert!(!said(&mut r).contains("Paper Kite"));
    r.shell.update(r.cx, |shell, cx| {
        shell.document.update(cx, |w, _| {
            w.session_mut().try_preset(slot, Some(&kite)).unwrap();
        });
        let changed = Changed {
            slots: [slot].into(),
            ..Changed::default()
        };
        let document = shell.document.clone();
        document.update(cx, |w, cx| shell.effects.changed(w.session(), &changed, cx));
    });
    r.frames();
    assert!(said(&mut r).contains("Paper Kite"));
}

#[gpui::test]
fn save_never_writes_a_trial_over_the_preset_before_it(cx: &mut TestAppContext) {
    if !has_wave_synth(
        "wave_presets::save_never_writes_a_trial_over_the_preset_before_it",
        &["en"],
    ) {
        return;
    }
    let (mut r, slot) = opened(cx);
    turn(&mut r, slot, 4202, 700.);
    click(&mut r, "preset-name");
    click(&mut r, "preset-save-as");
    r.cx.simulate_input("Copper");
    press(&mut r, "enter");
    let copper = files(&r).named(WAVE, "Copper").unwrap();
    assert_eq!(sound(&mut r, slot).name, "Copper");
    let kite = line(&r, "Paper Kite");
    click(&mut r, kite);
    click(&mut r, "preset-save");
    assert!(r.is_shown("preset-ok"));
    assert_eq!(files(&r).named(WAVE, "Copper").unwrap(), copper);
}

#[gpui::test]
fn escape_gives_up_a_trial_after_a_click_on_play(cx: &mut TestAppContext) {
    if !has_wave_synth(
        "wave_presets::escape_gives_up_a_trial_after_a_click_on_play",
        &["en"],
    ) {
        return;
    }
    let (mut r, slot) = opened(cx);
    let before = sound(&mut r, slot);
    let steps = steps_of(&mut r);
    click(&mut r, "preset-name");
    let kite = line(&r, "Paper Kite");
    click(&mut r, kite);
    click(&mut r, "play");
    assert!(r.is_playing());
    assert_eq!(heard(&r, slot).name, "Paper Kite");
    press(&mut r, "escape");
    assert_eq!(heard(&r, slot), before);
    assert_eq!(steps_of(&mut r), steps);
    assert!(!r.is_shown("search-presets"));
}

#[gpui::test]
fn undo_gives_up_a_trial_when_the_song_has_no_undo_step(cx: &mut TestAppContext) {
    if !has_wave_synth(
        "wave_presets::undo_gives_up_a_trial_when_the_song_has_no_undo_step",
        &["en"],
    ) {
        return;
    }
    let (mut r, slot) = opened(cx);
    r.edit(|e| {
        while e.undo_label(UndoScope::Edits).is_some() {
            e.skip_undo(UndoScope::Edits).unwrap();
        }
    });
    r.tick();
    let before = sound(&mut r, slot);
    let steps = steps_of(&mut r);
    click(&mut r, "preset-name");
    let kite = line(&r, "Paper Kite");
    click(&mut r, kite);
    assert_ne!(heard(&r, slot), before);
    r.cx.dispatch_action(Undo);
    r.tick();
    assert_eq!(heard(&r, slot), before);
    assert_eq!(steps_of(&mut r), steps);
}

#[gpui::test]
fn a_panels_automation_menu_outside_its_frame_leaves_the_trial_in_place(cx: &mut TestAppContext) {
    if !has_wave_synth(
        "wave_presets::a_panels_automation_menu_outside_its_frame_leaves_the_trial_in_place",
        &["en"],
    ) {
        return;
    }
    let (mut r, slot) = opened(cx);
    click(&mut r, "preset-name");
    let kite = line(&r, "Paper Kite");
    let before = sound(&mut r, slot);
    let steps = steps_of(&mut r);
    click(&mut r, kite);
    let panel =
        r.cx.debug_bounds(format!("effect-{}", slot.raw()).leak())
            .unwrap();
    let at = point(panel.right() + px(12.), panel.center().y);
    r.shell.update(r.cx, |shell, cx| {
        shell.open_popup = Some(Popup::Knob(Automated::Knob(slot, 4010)));
        shell.popup_at = at;
        cx.notify();
    });
    r.frames();
    let row = r.center("Show Automation");
    assert!(!panel.contains(&row));
    r.click(row);
    r.tick();
    r.frames();
    assert!(r.shell(|shell| shell.open_popup.is_none()));
    assert_eq!(steps_of(&mut r), steps);
    assert_eq!(sound(&mut r, slot), before);
    assert_eq!(heard(&r, slot).name, "Paper Kite");
}
