//! The presets of the Wave Synth: the name on the Stage, and the page behind it.

use super::automation::has_wave_synth;
#[cfg(target_os = "linux")]
use super::question::release;
use super::wave_synth::{is_in_view, opened, said};
use super::*;
use moss_project_model::SlotId;
use moss_project_session::instrument_presets::{InstrumentPreset, InstrumentPresets, Sound};
use moss_project_session::wave_synth;

fn files(r: &Rig) -> InstrumentPresets {
    InstrumentPresets::of(r.parts.profile.folder())
}

fn sound(r: &mut Rig, slot: SlotId) -> Sound {
    r.project(|p| Sound::of(p.slot(slot).unwrap()))
}

fn steps_of(r: &mut Rig) -> usize {
    let document = r.document.clone();
    (r.cx).read(|cx| document.read(cx).session().editor().history().len())
}

/// The line of a preset in the list.
fn line(r: &Rig, name: &str) -> &'static str {
    let all = files(r).all();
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
    assert_eq!(sound(&mut r, slot).name, "Paper Kite");
    r.right_click(kite);
    assert!(r.is_shown("item-0"));
}

#[gpui::test]
fn search_star_load_and_go_back(cx: &mut TestAppContext) {
    if !has_wave_synth(
        "wave_presets::search_star_load_and_go_back",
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
    assert!(files(&r).named("Paper Kite").unwrap().is_starred);
    assert_eq!(sound(&mut r, slot), before);

    // A click loads it at once, the page stays, and the space bar plays the song.
    click(&mut r, kite);
    assert_eq!(sound(&mut r, slot).name, "Paper Kite");
    assert_ne!(sound(&mut r, slot).knobs, before.knobs);
    assert!(r.is_shown(kite));
    assert!(!r.is_playing());
    press(&mut r, "space");
    assert!(r.is_playing());
    press(&mut r, "space");

    click(&mut r, "shelf-favorites");
    press(&mut r, "cmd-f");
    press(&mut r, "cmd-a");
    press(&mut r, "backspace");
    assert!(r.is_shown(kite) && !r.is_shown(floor));

    // Back to the sound before, in one step.
    press(&mut r, "escape");
    assert_eq!(sound(&mut r, slot), before);
    assert!(!r.is_shown(kite) && r.is_shown("preset-name"));
    assert_eq!(steps_of(&mut r), steps + 2);

    // Without another sound there is nothing to bring back.
    click(&mut r, "preset-name");
    press(&mut r, "escape");
    assert_eq!(steps_of(&mut r), steps + 2);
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

    // Ben goes on with the sound that she has loaded.
    click(&mut r, "preset-name");
    let kite = line(&r, "Paper Kite");
    click(&mut r, kite);
    turn(&mut r, slot, 4202, 900.);
    let of_both = sound(&mut r, slot);
    press(&mut r, "escape");
    assert_eq!(sound(&mut r, slot), of_both);
    assert_eq!(steps_of(&mut r), steps + 2);

    // Back from the next one she comes to what he has made of it.
    click(&mut r, "preset-name");
    let floor = line(&r, "Rubber Floor");
    click(&mut r, floor);
    press(&mut r, "escape");
    assert_eq!(sound(&mut r, slot), of_both);
}

#[gpui::test]
fn what_is_undone_on_the_page_stays_undone(cx: &mut TestAppContext) {
    if !has_wave_synth(
        "wave_presets::what_is_undone_on_the_page_stays_undone",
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
    click(&mut r, "preset-name");
    let kite = line(&r, "Paper Kite");
    click(&mut r, kite);
    press(&mut r, "cmd-z");
    press(&mut r, "cmd-z");
    assert_eq!(sound(&mut r, slot), first);
    press(&mut r, "escape");
    assert_eq!(sound(&mut r, slot), first);
}

/// Who tries a sound also turns its macros.
#[gpui::test]
fn escape_goes_back_after_a_macro_was_tried(cx: &mut TestAppContext) {
    if !has_wave_synth(
        "wave_presets::escape_goes_back_after_a_macro_was_tried",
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
    let macro_1 = r.center("knob-4010");
    r.drag(macro_1, macro_1 - point(px(0.), px(40.)));
    r.tick();
    r.frames();
    assert!(knob(&mut r, slot, 4010).is_some_and(|value| value > 0.));
    press(&mut r, "escape");
    assert_eq!(sound(&mut r, slot), before);
}

/// Without the page there is no search, and nothing that Escape could go back to.
#[gpui::test]
fn the_list_is_closed_with_the_window(cx: &mut TestAppContext) {
    if !has_wave_synth("wave_presets::the_list_is_closed_with_the_window", &["en"]) {
        return;
    }
    let (mut r, slot) = opened(cx);
    let strip: &str = format!("slot-{}", slot.raw()).leak();
    click(&mut r, "preset-name");
    click(&mut r, "shelf-favorites");
    click(&mut r, "effect-close");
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
            files.save(e, slot, name, "Other", false).unwrap();
        });
        r.tick();
        r.tick();
        r.frames();
    };
    let own = |r: &Rig| -> Vec<_> {
        let all = files(r).all().into_iter().filter(|it| it.is_own());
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
    files(&r).star("Middle", false).unwrap();
    r.tick();
    r.frames();
    click(&mut r, "item-0");
    assert_eq!(own(&r), [pair("Early", false), pair("Middle", false)]);
    open(&mut r, "Middle");
    let delete = |file: &std::path::Path| std::fs::remove_file(file).map_err(|e| e.to_string());
    files(&r).delete("Middle", delete).unwrap();
    r.tick();
    r.frames();
    click(&mut r, "item-0");
    assert_eq!(own(&r), [pair("Early", false)]);
}

/// As in the menu of a template. On Linux, the Trash takes nothing from another disk.
#[gpui::test]
fn what_cannot_go_to_the_trash_is_not_offered(cx: &mut TestAppContext) {
    let test = "wave_presets::what_cannot_go_to_the_trash_is_not_offered";
    if !has_wave_synth(test, &["en"]) {
        return;
    }
    let (mut r, slot) = opened(cx);
    let all = files(&r);
    r.edit(|e| {
        all.save(e, slot, "Mine", "Other", false).unwrap();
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
    let file = all.named("Mine").unwrap();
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
        assert_eq!(sound(&mut r, slot).name, "Paper Kite", "{page}");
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
            files.save(e, slot, &name, "Other", false).unwrap();
        }
    });
    r.cx.simulate_resize(MIN_WINDOW);
    r.tick();
    click(&mut r, "preset-name");
    for key in ["down"; 60].into_iter().chain(["up"; 60]) {
        press(&mut r, key);
        let name = sound(&mut r, slot).name;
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
    let written = |r: &Rig| files(r).named("Growl").unwrap();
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
    assert_eq!(files(&r).all().iter().filter(|it| it.is_own()).count(), 1);

    // But not that somebody changes one of Moss.
    let kite = line(&r, "Paper Kite");
    click(&mut r, kite);
    turn(&mut r, slot, 4202, 700.);
    click(&mut r, "preset-save");
    assert!(r.is_shown("preset-ok"));
    r.press("enter", false);
    r.tick();
    r.cx.simulate_prompt_answer("Cancel");
    assert!(!files(&r).named("Paper Kite").unwrap().is_own());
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
    let folder = files(&r).files();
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
    let all: Vec<_> = files(&r).all().into_iter().map(|it| it.name).collect();
    click(&mut r, "preset-next");
    click(&mut r, "preset-next");
    assert_eq!(name(&mut r), all[1]);
    click(&mut r, "preset-previous");
    click(&mut r, "preset-previous");
    assert_eq!(name(&mut r), all[all.len() - 1]);

    // An agent gives stars, and the window goes on with these.
    files(&r).star(&all[2], true).unwrap();
    files(&r).star(&all[5], true).unwrap();
    r.tick();
    click(&mut r, "preset-name");
    click(&mut r, "shelf-favorites");
    // Return loads the first of them, and once more it closes the page.
    press(&mut r, "enter");
    assert_eq!(name(&mut r), all[2]);
    press(&mut r, "enter");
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
    assert_eq!(name(&mut r), "Rubber Floor");
    let all: Vec<_> = files(&r).all().into_iter().map(|it| it.name).collect();
    // The search has only this one.
    press(&mut r, "down");
    assert_eq!(name(&mut r), "Rubber Floor");
    // The lines of its menu: a star, and Save As.
    for key in ["ctrl-enter", "enter"] {
        press(&mut r, key);
    }
    assert!(files(&r).named("Rubber Floor").unwrap().is_starred);
    for key in ["ctrl-enter", "down", "enter", "cmd-a"] {
        press(&mut r, key);
    }
    r.cx.simulate_input("Mine");
    // The arrows choose the category.
    for key in ["down", "down", "up", "enter"] {
        press(&mut r, key);
    }
    let mine = files(&r).named("Mine").unwrap();
    assert_eq!((mine.is_own(), mine.category()), (true, "Lead"));
    assert_eq!(name(&mut r), "Mine");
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
    // It gets another name, also in this song.
    for key in ["ctrl-enter", "down", "down", "enter", "cmd-a"] {
        press(&mut r, key);
    }
    r.cx.simulate_input("Yours");
    press(&mut r, "enter");
    assert_eq!(name(&mut r), "Yours");
    assert!(files(&r).named("Mine").is_err());
    // Return keeps the sound and closes the page.
    press(&mut r, "enter");
    assert!(r.is_shown("preset-name"));
    assert_eq!(name(&mut r), "Yours");
    assert!(all.iter().all(|it| files(&r).named(it).is_ok()));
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
    assert!(files(&r).named("Rubber Floor").unwrap().is_starred);
    assert!(!r.is_shown("item-0"));
    assert!(r.is_shown(floor));
}

/// It has chosen in the menu, and then the page gets it. X11 does not say that it is held.
#[cfg(target_os = "linux")]
#[gpui::test]
fn a_held_enter_does_not_close_the_page(cx: &mut TestAppContext) {
    let test = "wave_presets::a_held_enter_does_not_close_the_page";
    if !has_wave_synth(test, &["en"]) {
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
    assert!(files(&r).named("Rubber Floor").unwrap().is_starred);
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
    let next = files(&r).all().into_iter().find(|it| !is_there(it));
    let next = next.unwrap();
    click(&mut r, "preset-name");
    r.cx.simulate_input(&next.name);
    let before = sound(&mut r, slot);
    let enter = gpui::Keystroke::parse("enter").unwrap();
    r.cx.update(|w, cx| w.dispatch_keystroke(enter, cx));
    assert!(sound(&mut r, slot) == before && !is_there(&next));
    r.cx.run_until_parked();
    assert_eq!(sound(&mut r, slot).name, next.name);
    assert!(is_there(&next));

    // Who is faster than that goes on from the one that is still to come.
    r.press("cmd-f", false);
    r.press("cmd-a", false);
    r.press("backspace", false);
    let all = files(&r).all();
    let place = all.iter().position(|it| it.name == next.name).unwrap();
    let down = gpui::Keystroke::parse("down").unwrap();
    for _ in 0..3 {
        r.cx.update(|w, cx| w.dispatch_keystroke(down.clone(), cx));
    }
    r.cx.run_until_parked();
    assert_eq!(sound(&mut r, slot).name, all[(place + 3) % all.len()].name);
}
