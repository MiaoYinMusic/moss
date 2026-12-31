//! Stars and groups in the slot menu.

use moss_project_session::{PluginFavorites, PluginGroup};

use super::*;
use crate::settings::plugins_tab;

const EQ: &str = "moss:1";
const REVERB: &str = "moss:3";

impl Rig<'_> {
    /// The inspector shows the first track and the output, whose slots are found first.
    pub(super) fn open_slot(&mut self, slot: &'static str) {
        if !self.is_shown(slot) {
            self.cx.update(|window, _| window.activate_window());
            let at = self.at(TICKS_PER_QUARTER, 0);
            self.click(at);
            self.tick();
            self.frames();
        }
        self.click_widget(slot);
        self.frames();
    }

    fn top(&mut self, selector: &'static str) -> f32 {
        self.cx.debug_bounds(selector).unwrap().top().into()
    }

    fn favorites(&self) -> Rc<PluginFavorites> {
        self.parts.profile.plugin_favorites().current()
    }

    fn group_names(&self) -> Vec<String> {
        let favorites = self.favorites();
        let names = favorites.groups().iter().map(PluginGroup::name);
        names.map(str::to_owned).collect()
    }

    /// Of the output, by their names.
    fn effects(&mut self) -> Vec<String> {
        self.project(|project| {
            let slots = project.slots(TrackId::OUTPUT).iter();
            slots.map(|slot| slot.device.name().to_owned()).collect()
        })
    }

    pub(super) fn context(&mut self, row: &'static str) {
        let at = self.center(row);
        self.right_click(at);
    }
}

#[cfg(not(target_os = "macos"))]
#[gpui::test]
fn ctrl_click_can_star_and_choose_a_plug_in(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.open_slot("Audio FX");
    let star = r.center("star-EQ");
    r.cx.simulate_click(star, Modifiers::control());
    r.frames();
    assert!(r.favorites().is_starred(EQ));
    let row = r.center("menu-EQ");
    r.cx.simulate_click(row, Modifiers::control());
    r.frames();
    assert_eq!(r.effects().last().map(String::as_str), Some("EQ"));
}

#[gpui::test]
fn a_star_only_changes_the_star_and_opens_the_favorites_next_time(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let effects = r.effects();
    r.open_slot("Audio FX");
    assert!(!r.is_shown("menu-Favorites"));
    r.cx.simulate_keystrokes("down down");
    r.frames();
    let eq = r.top("menu-EQ");
    for starred in [true, false, true] {
        r.click_and_draw("star-EQ");
        assert_eq!(r.favorites().is_starred(EQ), starred);
        assert_eq!(r.effects(), effects);
        // Nothing moves, so a second click takes it back.
        assert!(!r.is_shown("menu-Favorites"));
        assert_eq!(r.top("menu-EQ"), eq);
    }
    // Still the third one.
    r.cx.simulate_keystrokes("enter");
    r.frames();
    assert!(!r.is_shown("menu-Gain"));
    assert_eq!(r.effects(), ["Compressor"]);
    r.tick();

    r.open_slot("Audio FX");
    let (heading, moss) = (r.top("menu-Favorites"), r.top("menu-Moss"));
    assert_eq!(moss - heading, 48.);
    // The first plug-in is now the favorite one.
    r.cx.simulate_keystrokes("enter");
    r.frames();
    assert_eq!(r.effects(), ["Compressor", "EQ"]);
}

#[gpui::test]
fn starred_plug_ins_come_first_in_a_search_and_only_once(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.open_slot("Audio FX");
    r.cx.simulate_input("e");
    r.frames();
    assert!(r.top("menu-EQ") < r.top("menu-Reverb"));
    r.cx.simulate_keystrokes(&crate::commands::pressed("cmd-a"));
    r.cx.simulate_input("rev");
    let tracks = r.project(|p| p.strips_in_order().len());
    r.press("cmd-d", false);
    r.press("cmd-d", true);
    r.frames();
    assert!(r.favorites().is_starred(REVERB));
    // The same key duplicates a track in the song behind the menu.
    assert_eq!(r.project(|p| p.strips_in_order().len()), tracks);
    r.cx.simulate_keystrokes(&crate::commands::pressed("cmd-a"));
    r.cx.simulate_input("e");
    r.frames();
    assert!(!r.is_shown("menu-Favorites"));
    assert!(r.top("menu-Reverb") < r.top("menu-Moss"));
    assert!(r.top("menu-Moss") < r.top("menu-EQ"));
    r.press("cmd-d", false);
    r.frames();
    assert!(!r.favorites().is_starred(REVERB));
}

#[gpui::test]
fn the_rows_stay_under_the_pointer_in_a_long_menu(cx: &mut TestAppContext) {
    let folder = support::TempFolder::new("long-menu");
    let mut library = plugins_tab::preview::fixture(folder.path(), false).unwrap();
    for number in [2_u128, 5, 6, 8, 9, 11, 12] {
        library.used(number.to_be_bytes()).unwrap();
    }
    cx.update(|cx| plugins_tab::share(library, cx));
    let mut r = Rig::new(cx);
    r.open_slot("Audio FX");
    let over = r.center("menu-Reverb");
    r.scroll(over, point(px(0.), px(-72.)), Modifiers::default());
    r.frames();
    let places = |r: &mut Rig| ["menu-Reverb", "menu-Marimba", "menu-Hall"].map(|row| r.top(row));
    let before = places(&mut r);
    r.click_and_draw("star-Reverb");
    r.click_and_draw("star-Marimba");
    assert!(r.favorites().is_starred(REVERB));
    assert_eq!(places(&mut r), before);
    // The new group and the favorites now get their rows above, out of sight.
    r.context("menu-Hall");
    r.click_and_draw("new-plugin-group");
    r.cx.simulate_input("Rooms");
    r.cx.simulate_keystrokes("enter");
    r.frames();
    assert_eq!(r.top("menu-Reverb"), before[0]);
    assert!(!r.is_shown("menu-Rooms"));
    r.scroll(over, point(px(0.), px(500.)), Modifiers::default());
    r.frames();
    let order = ["menu-Favorites", "menu-Marimba", "menu-Rooms", "menu-Moss"];
    let order = order.map(|row| r.top(row));
    assert!(order.is_sorted(), "{order:?}");
}

#[gpui::test]
fn a_group_is_made_opened_renamed_moved_and_deleted_in_the_menu(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.open_slot("Audio FX");
    r.context("menu-EQ");
    r.click_and_draw("new-plugin-group");
    r.cx.simulate_input(" ");
    r.cx.simulate_keystrokes("enter");
    r.frames();
    assert!(r.is_shown("favorites-problem"));
    r.cx.simulate_input("Vocals");
    r.cx.simulate_keystrokes("enter");
    r.frames();
    assert_eq!(r.group_names(), ["Vocals"]);
    assert!(r.favorites().groups()[0].contains(EQ));
    assert!(!r.is_shown("new-plugin-group") && r.is_shown("menu-Vocals"));

    // The search field has the keys again.
    r.cx.simulate_input("rev");
    r.frames();
    assert!(!r.is_shown("menu-EQ"));
    r.context("menu-Reverb");
    r.click_and_draw("new-plugin-group");
    r.cx.simulate_input("Drums");
    r.cx.simulate_keystrokes("enter");
    r.frames();
    r.context("menu-Reverb");
    r.click_and_draw("in-group-0");
    assert!(r.favorites().groups()[0].contains(REVERB));
    r.context("menu-Reverb");
    r.click_and_draw("in-group-1");
    assert_eq!(r.favorites().groups()[1].plugins().len(), 0);

    r.cx.simulate_keystrokes(&crate::commands::pressed("cmd-a backspace"));
    r.frames();
    // An empty group has no line. The other one has only its plug-ins in it.
    assert!(!r.is_shown("menu-Drums"));
    r.click_and_draw("menu-Vocals");
    assert!(r.is_shown("menu-EQ") && r.is_shown("menu-Reverb") && !r.is_shown("menu-Gain"));
    r.cx.simulate_keystrokes("left");
    r.frames();
    r.context("menu-EQ");
    r.click_and_draw("in-group-1");
    r.context("menu-Vocals");
    r.click_and_draw("plugin-group-down");
    assert_eq!(r.group_names(), ["Drums", "Vocals"]);
    r.context("menu-Vocals");
    r.click_and_draw("rename-plugin-group");
    r.cx.simulate_keystrokes(&crate::commands::pressed("cmd-a"));
    r.cx.simulate_input("drums");
    r.cx.simulate_keystrokes("enter");
    r.frames();
    assert!(r.is_shown("favorites-problem"));
    r.cx.simulate_keystrokes(&crate::commands::pressed("cmd-a"));
    r.cx.simulate_input("Voice");
    r.cx.simulate_keystrokes("enter");
    r.frames();
    assert_eq!(r.group_names(), ["Drums", "Voice"]);
    r.context("menu-Voice");
    r.click_and_draw("delete-plugin-group");
    assert_eq!(r.group_names(), ["Drums"]);
    assert!(r.is_shown("menu-EQ") && !r.is_shown("menu-Voice"));
}

#[gpui::test]
fn escape_closes_one_thing_after_the_other(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.open_slot("Audio FX");
    r.context("menu-EQ");
    r.click_and_draw("new-plugin-group");
    r.cx.simulate_input("Vo");
    for (gone, left) in [
        ("text-field", "new-plugin-group"),
        ("new-plugin-group", "menu-EQ"),
        ("menu-EQ", "Audio FX"),
    ] {
        r.cx.simulate_keystrokes("escape");
        r.frames();
        assert!(gone == "text-field" || !r.is_shown(gone), "{gone}");
        assert!(r.is_shown(left), "{left}");
    }
    assert!(r.group_names().is_empty());
    r.press("space", false);
    assert!(r.is_playing());
}

#[gpui::test]
fn a_click_beside_the_small_menu_leaves_the_slot_menu_open(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let effects = r.effects();
    r.open_slot("Audio FX");
    let gain = r.center("menu-Gain");
    r.context("menu-EQ");
    r.cx.simulate_keystrokes("down enter");
    r.frames();
    assert!(r.favorites().is_starred(EQ));
    r.context("menu-Limiter");
    r.click(gain);
    r.frames();
    assert!(!r.is_shown("favorite") && r.is_shown("menu-Gain"));
    assert_eq!(r.effects(), effects);
    // The highlight went to the row that the menu was about.
    r.cx.simulate_keystrokes("enter");
    r.frames();
    assert_eq!(r.effects().last().unwrap(), "Limiter");
}

#[gpui::test]
fn a_group_moves_past_the_next_one_that_the_menu_shows(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.parts
        .profile
        .plugin_favorites()
        .change(|favorites| {
            for (group, plugin) in [
                ("Vocals", EQ),
                ("Keys", "instrument:1"),
                ("Drums", EQ),
                ("Pads", "instrument:1"),
            ] {
                favorites.add_group(group)?;
                favorites.set_in_group(group, plugin, true)?;
            }
            Ok(())
        })
        .unwrap();
    r.cx.update(|_, cx| crate::favorites::refresh(cx));
    r.open_slot("Audio FX");
    assert!(!r.is_shown("menu-Keys"));
    r.context("menu-Drums");
    r.click_and_draw("plugin-group-up");
    assert_eq!(r.group_names(), ["Drums", "Vocals", "Keys", "Pads"]);
    assert!(r.top("menu-Drums") < r.top("menu-Vocals"));
    r.context("menu-Drums");
    r.click_and_draw("plugin-group-down");
    assert_eq!(r.group_names(), ["Vocals", "Drums", "Keys", "Pads"]);
    // Only what this slot does not show is behind it.
    r.context("menu-Drums");
    r.click_and_draw("plugin-group-down");
    assert_eq!(r.group_names(), ["Vocals", "Drums", "Keys", "Pads"]);
    // The small menu is still open. An agent changes only upper and lower case.
    r.parts
        .profile
        .plugin_favorites()
        .change(|favorites| {
            favorites.rename_group("Drums", "DRUMS")?;
            favorites.rename_group("Vocals", "VOCALS")
        })
        .unwrap();
    r.cx.update(|_, cx| crate::favorites::refresh(cx));
    r.frames();
    r.click_and_draw("plugin-group-up");
    assert_eq!(r.group_names(), ["DRUMS", "VOCALS", "Keys", "Pads"]);
}

#[gpui::test]
fn the_key_for_the_star_shows_a_favorite_that_is_scrolled_away(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.parts
        .profile
        .plugin_favorites()
        .change(|favorites| {
            favorites.set_starred(EQ, true);
            for number in 0..10 {
                let group = format!("Group {number}");
                favorites.add_group(&group)?;
                favorites.set_in_group(&group, REVERB, true)?;
            }
            Ok(())
        })
        .unwrap();
    r.cx.update(|_, cx| crate::favorites::refresh(cx));
    r.open_slot("Audio FX");
    let over = r.center("menu-Group 5");
    r.scroll(over, point(px(0.), px(-96.)), Modifiers::default());
    r.frames();
    assert!(!r.is_shown("menu-Group 1"));
    r.press("cmd-d", false);
    r.frames();
    assert!(r.favorites().is_starred(EQ));
    assert!(r.is_shown("menu-Group 1"));
    r.press("cmd-d", false);
    assert!(!r.favorites().is_starred(EQ));
}

#[gpui::test]
fn a_slot_shows_only_what_fits_and_follows_an_agent(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.open_slot("Audio FX");
    r.document.update(r.cx, |document, _| {
        let file = document.session().plugin_favorites();
        file.change(|favorites| {
            favorites.add_group("Vocals")?;
            favorites.set_starred("instrument:1", true);
            // It is not installed.
            favorites.set_starred("au:000102030405060708090a0b0c0d0e0f", true);
            favorites.set_in_group("Vocals", EQ, true)
        })
        .unwrap();
    });
    r.tick();
    r.frames();
    assert!(r.is_shown("menu-Vocals") && !r.is_shown("menu-Favorites"));
    r.cx.simulate_keystrokes("escape");
    r.frames();
    r.open_slot("Instrument");
    assert!(r.is_shown("menu-Favorites") && !r.is_shown("menu-Vocals"));
}

#[gpui::test]
fn a_damaged_list_leaves_the_menu_as_it_was(cx: &mut TestAppContext) {
    let parts = support::Rig::without_project("damaged-favorites");
    let path = parts.profile.folder().join("plug-in-favorites.txt");
    let session = Session::with_editor(demo::editor(40, 7), parts.setup()).unwrap();
    let mut r = Rig::with(session, parts, cx);
    std::fs::write(&path, "?").unwrap();
    let effects = r.effects().len();
    r.open_slot("Audio FX");
    r.click_and_draw("star-EQ");
    assert!(r.is_shown("favorites-problem") && !r.is_shown("menu-Favorites"));
    assert_eq!(std::fs::read(&path).unwrap(), b"?");
    r.click_and_draw("menu-Gain");
    assert_eq!(r.effects().len(), effects + 1);
}
