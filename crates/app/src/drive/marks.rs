//! With `--language test` or `long`, every text that has been looked up carries marks. Scripts
//! do not see them. With `test`, what the window shows without them has been forgotten, and where
//! nobody may read a translation, such as in the song, they are a mistake.

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::process::ExitCode;
use std::sync::{Arc, Mutex};

use gpui::{
    App, Bounds, DevicePixels, Font, FontId, FontMetrics, FontRun, GlyphId, Hsla, LineLayout,
    MissingGlyphSink, OwnedMenu, OwnedMenuItem, Pixels, PlatformTextSystem, RenderGlyphParams,
    Result, Size, TextRenderingMode,
};
use moss_project_model::{ChangeId, Editor};
use moss_project_session::{Effect, Instrument, MidiEffect};
use moss_ui_kit::words::{self, MARKS};

use crate::{application, widgets};

/// `None` in all other languages. Agents get their answers from threads of their own.
static FOUND: Mutex<Option<Found>> = Mutex::new(None);

struct Found {
    /// Two around each text, or the only one of `long`, which is a letter that a name can have.
    marks: &'static [char],
    /// What the window has shown without marks.
    unmarked: BTreeSet<String>,
    /// Whether some of it has not been compared with the song yet.
    has_new: bool,
    /// What a song had when the window showed it, also after a track was deleted, and other texts
    /// that are nobody's to translate.
    names: BTreeSet<String>,
    mistakes: BTreeSet<String>,
}

pub fn start(language: Option<&str>) {
    let marks = match language {
        Some("test") => &MARKS[..2],
        Some("long") => &MARKS[2..],
        _ => return,
    };
    *FOUND.lock().unwrap() = Some(Found::new(marks));
}

fn with(run: impl FnOnce(&mut Found)) {
    if let Some(found) = FOUND.lock().unwrap().as_mut() {
        run(found);
    }
}

/// As a script knows it.
pub fn clean(text: &str) -> String {
    let mut clean = text.to_owned();
    with(|found| clean = found.clean(text));
    clean
}

/// The window shows it.
pub fn shown(text: &str) {
    with(|found| found.shown(text));
}

/// It must be English. The place begins the sentence about the mistake.
pub fn keep_out(place: &str, text: &str) {
    with(|found| found.keep_out(place, text));
}

#[cfg(test)]
pub fn mistakes() -> Vec<String> {
    let mut mistakes = Vec::new();
    with(|found| mistakes.extend(found.mistakes.iter().cloned()));
    mistakes
}

pub fn clean_controls(controls: &mut [widgets::Control]) {
    with(|found| found.controls(controls));
}

/// Lines that can be the same as words of the window, such as headings of release notes and names
/// that a script types.
pub fn never_translated(markdown: &str) {
    let lines = markdown.lines().map(|line| line.replace("**", ""));
    let lines = lines.map(|line| line.trim_start_matches(['#', '-', ' ']).to_owned());
    with(|found| found.names.extend(lines));
}

fn song(cx: &App) -> Option<String> {
    application::project(cx).map(|it| text_of(it.read(cx).session().editor()))
}

/// The project does not say what the alternatives are called. Moss names only Main.
fn text_of(editor: &Editor) -> String {
    let mut alternatives = editor.alternatives();
    alternatives.retain(|it| it.id != ChangeId::MAIN);
    format!("{:#?}\n{alternatives:#?}", editor.project())
}

/// After each picture and before each step of a script.
pub fn note_names(cx: &App) {
    with(|found| {
        if found.has_new
            && let Some(song) = song(cx)
        {
            found.note_names(&song);
        }
    });
}

/// The song in memory and the menu bar, at the end of a script.
pub fn look_around(cx: &App) {
    let song = song(cx);
    let menus = cx.get_menus().unwrap_or_default();
    with(|found| {
        found.menus(menus);
        if let Some(song) = song {
            found.keep_out("The song", &song);
            found.note_names(&song);
        }
    });
}

/// After Moss has written everything. A story runs in a folder of its own, and a script by hand
/// has at least a profile.
pub fn report(profile: &Path, code: ExitCode) -> ExitCode {
    let mut code = code;
    with(|found| {
        if found.marks.len() == 1 {
            return;
        }
        let here = std::env::current_dir().unwrap_or_default();
        let is_story = |parent: &&Path| parent.canonicalize().is_ok_and(|it| it == here);
        let folder = profile.parent().filter(is_story).unwrap_or(profile);
        found.look_into(folder);
        // The story can start Moss once more.
        let path = folder.join("unmarked.txt");
        let before = fs::read_to_string(&path).unwrap_or_default();
        let before = before.lines().map(str::to_owned);
        found.unmarked.extend(before);
        let list = found.unmarked.iter().map(|text| format!("{text}\n"));
        if let Err(error) = fs::write(&path, list.collect::<String>()) {
            found
                .mistakes
                .insert(format!("Cannot write {}. {error}", path.display()));
        }
        for mistake in &found.mistakes {
            eprintln!("{mistake}");
            code = ExitCode::FAILURE;
        }
        for text in found.unmarked.iter().filter(|text| words::is_known(text)) {
            if is_device(text) {
                eprintln!("The window shows “{text}” in English. That is right for a device only.");
                continue;
            }
            eprintln!("The window shows “{text}” in English, but it has a translation.");
            code = ExitCode::FAILURE;
        }
    });
    code
}

/// The names of Moss's own effects and instruments stay English. Some are also a label with a
/// translation, such as “Gain” for a knob, and nobody sees here which of them the window shows.
fn is_device(text: &str) -> bool {
    let effects = Effect::ALL.iter().map(|it| it.name());
    let instruments = Instrument::known().iter().map(|it| it.name());
    let midi_effects = MidiEffect::ALL.iter().map(|it| it.name());
    (effects.chain(instruments).chain(midi_effects)).any(|name| name == text)
}

impl Found {
    fn new(marks: &'static [char]) -> Self {
        Self {
            marks,
            unmarked: BTreeSet::new(),
            has_new: false,
            names: BTreeSet::new(),
            mistakes: BTreeSet::new(),
        }
    }

    /// Without the marks, also as `{:?}` writes them.
    fn clean(&self, text: &str) -> String {
        let text = self.marks.iter().fold(text.to_owned(), |text, mark| {
            text.replace(&mark.escape_unicode().to_string(), "")
        });
        text.replace(self.marks, "")
    }

    fn shown(&mut self, text: &str) {
        let [_, last] = self.marks else { return };
        // A line can begin inside a text.
        let first = text.chars().find(|c| self.marks.contains(c));
        let begins_inside = usize::from(first == Some(*last));
        for piece in text.split(self.marks).skip(begins_inside).step_by(2) {
            let mut pairs = piece.as_bytes().windows(2);
            let text = piece.trim().replace('\n', " ");
            if pairs.any(|pair| pair.iter().all(u8::is_ascii_alphabetic))
                && !self.names.contains(&text)
            {
                self.has_new |= self.unmarked.insert(text);
            }
        }
    }

    fn note_names(&mut self, song: &str) {
        let is_name = |text: &String| song.contains(&format!("{text:?}"));
        (self.names).extend(self.unmarked.extract_if(.., |text| is_name(text)));
        self.has_new = false;
    }

    fn keep_out(&mut self, place: &str, text: &str) {
        if self.marks.len() == 1 {
            return;
        }
        for line in text.lines() {
            let clean = self.clean(line);
            if clean != line {
                self.mistake(place, clean.trim());
            }
        }
    }

    fn mistake(&mut self, place: &str, text: &str) {
        let text: String = text.chars().take(100).collect();
        self.mistakes
            .insert(format!("{place} has what only the window may show: {text}"));
    }

    fn controls(&mut self, controls: &mut [widgets::Control]) {
        for control in controls {
            match control.id.as_ref() {
                "text-field" => self.keep_out("A text field", &control.text),
                _ => self.shown(&control.text),
            }
            self.keep_out("An id", &control.id);
            control.id = self.clean(&control.id).into();
            control.text = self.clean(&control.text).into();
        }
    }

    fn menus(&mut self, menus: Vec<OwnedMenu>) {
        for menu in menus {
            self.shown(&menu.name);
            for item in menu.items {
                match item {
                    OwnedMenuItem::Submenu(menu) => self.menus(vec![menu]),
                    OwnedMenuItem::Action { name, .. } => self.shown(&name),
                    _ => {}
                }
            }
        }
    }

    fn look_into(&mut self, folder: &Path) {
        for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
            let (path, name) = (entry.path(), entry.file_name());
            self.keep_out("The name of a file", &name.to_string_lossy());
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                self.look_into(&path);
            } else if kind.is_file()
                && let Ok(bytes) = fs::read(&path)
            {
                self.file(&format!("The file {}", path.display()), &bytes);
            }
        }
    }

    fn file(&mut self, place: &str, bytes: &[u8]) {
        let text = String::from_utf8_lossy(bytes);
        if let Cow::Borrowed(text) = text {
            return self.keep_out(place, text);
        }
        // Among the bytes of a sound can be a mark, but not two around a text.
        if let [first, last] = self.marks {
            for part in text.split(*first).skip(1) {
                if let Some((text, _)) = part.split_once(*last)
                    && !text.contains(char::REPLACEMENT_CHARACTER)
                {
                    self.mistake(place, text);
                }
            }
        }
    }
}

/// The system's own, but it notes each text that is drawn.
pub struct Watched(pub Arc<dyn PlatformTextSystem>);

impl PlatformTextSystem for Watched {
    fn layout_line(&self, text: &str, font_size: Pixels, runs: &[FontRun]) -> LineLayout {
        shown(text);
        self.0.layout_line(text, font_size, runs)
    }

    fn add_fonts(&self, fonts: Vec<Cow<'static, [u8]>>) -> Result<()> {
        self.0.add_fonts(fonts)
    }

    fn set_missing_glyph_sink(&self, sink: Option<Arc<dyn MissingGlyphSink>>) {
        self.0.set_missing_glyph_sink(sink);
    }

    fn all_font_names(&self) -> Vec<String> {
        self.0.all_font_names()
    }

    fn font_id(&self, descriptor: &Font) -> Result<FontId> {
        self.0.font_id(descriptor)
    }

    fn prewarm_fonts(&self, font_ids: &[FontId]) {
        self.0.prewarm_fonts(font_ids);
    }

    fn font_metrics(&self, font_id: FontId) -> FontMetrics {
        self.0.font_metrics(font_id)
    }

    fn typographic_bounds(&self, font_id: FontId, glyph_id: GlyphId) -> Result<Bounds<f32>> {
        self.0.typographic_bounds(font_id, glyph_id)
    }

    fn advance(&self, font_id: FontId, glyph_id: GlyphId) -> Result<Size<f32>> {
        self.0.advance(font_id, glyph_id)
    }

    fn glyph_for_char(&self, font_id: FontId, ch: char) -> Option<GlyphId> {
        self.0.glyph_for_char(font_id, ch)
    }

    fn glyph_raster_bounds(&self, params: &RenderGlyphParams) -> Result<Bounds<DevicePixels>> {
        self.0.glyph_raster_bounds(params)
    }

    fn rasterize_glyph(
        &self,
        params: &RenderGlyphParams,
        raster_bounds: Bounds<DevicePixels>,
    ) -> Result<(Size<DevicePixels>, Vec<u8>)> {
        self.0.rasterize_glyph(params, raster_bounds)
    }

    fn recommended_rendering_mode(&self, font_id: FontId, font_size: Pixels) -> TextRenderingMode {
        self.0.recommended_rendering_mode(font_id, font_size)
    }

    fn glyph_dilation_for_color(&self, color: Hsla) -> u8 {
        self.0.glyph_dilation_for_color(color)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use moss_project_model::{Person, PersonId};

    #[test]
    fn a_forgotten_text_is_noted_and_a_translation_in_the_wrong_place_is_a_mistake() {
        let mut found = Found::new(&MARKS[..2]);
        for text in ["\u{2063}Save\u{2064}", "Rename", "øre", "-6.0", "C", "音乐"] {
            found.shown(text);
        }
        found.menus(vec![OwnedMenu {
            name: "\u{2063}File\u{2064}".into(),
            items: vec![OwnedMenuItem::Submenu(OwnedMenu {
                name: "Recent".into(),
                items: Vec::new(),
                disabled: false,
            })],
            disabled: false,
        }]);
        // A sentence with two values, the end of a line, and a text that was cut off.
        found.shown("\u{2063}to \u{2064}play\u{2063} for \u{2064}Anna");
        found.shown("last words\u{2064}   Space\u{2063}and mo…");
        assert_eq!(
            Vec::from_iter(&found.unmarked),
            ["Anna", "Recent", "Rename", "Space", "play", "øre"]
        );

        let name = "\u{2063}New Group\u{2064}";
        let folder = std::env::temp_dir().join(format!("moss-marks-{}", std::process::id()));
        // An earlier process with the same number may have left one behind.
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(folder.join("Song.moss")).unwrap();
        fs::write(folder.join(format!("Song.moss/{name}.txt")), "English").unwrap();
        fs::write(folder.join("settings"), format!("a = 1\nb = {name:?}\n")).unwrap();
        let song = [b"\xff\0\x0f", name.as_bytes(), b"\0"].concat();
        fs::write(folder.join("changes.log"), song).unwrap();
        fs::write(folder.join("sound"), b"\xe2\x81\xa3ab\xff\xe2\x81\xa4").unwrap();
        found.look_into(&folder);
        fs::remove_dir_all(&folder).unwrap();
        found.keep_out("The song", "A plain name");
        let mistake = |file, text| {
            let file = folder.join(file);
            let file = file.display();
            format!("The file {file} has what only the window may show: {text}")
        };
        assert_eq!(
            Vec::from_iter(&found.mistakes),
            [
                &mistake("changes.log", "New Group"),
                &mistake("settings", "b = \"New Group\""),
                "The name of a file has what only the window may show: New Group.txt",
            ]
        );
    }

    #[test]
    fn a_name_stays_a_name_after_its_track_was_deleted() {
        let mut found = Found::new(&MARKS[..2]);
        found.shown("Bass");
        found.shown("Volume");
        found.note_names(r#"name: "Bass", input: "Volume 2""#);
        // Its history still says it.
        found.shown("\u{2063}Delete \u{2064}Bass\u{2063} now\u{2064}");
        found.note_names("");
        assert_eq!(Vec::from_iter(&found.unmarked), ["Volume"]);
    }

    #[test]
    fn the_names_of_closed_alternatives_are_names_too() {
        let folder = std::env::temp_dir().join(format!("moss-names-{}", std::process::id()));
        // An earlier process with the same number may have left one behind.
        let _ = fs::remove_dir_all(&folder);
        let me = Person {
            id: PersonId::generate(),
            name: "Anna".into(),
            colour: None,
        };
        let mut editor = Editor::create(&folder, me).unwrap();
        editor.new_alternative("Chorus").unwrap();
        editor.new_alternative("Verse").unwrap();
        let mut found = Found::new(&MARKS[..2]);
        // Nobody has given the name Main.
        for name in ["Chorus", "Verse", "Main"] {
            found.shown(name);
        }
        found.note_names(&text_of(&editor));
        drop(editor);
        fs::remove_dir_all(&folder).unwrap();
        assert_eq!(Vec::from_iter(&found.unmarked), ["Main"]);
    }

    #[test]
    fn scripts_see_controls_without_marks_but_ids_and_fields_must_not_have_any() {
        let mut found = Found::new(&MARKS[..2]);
        let control = |id: &str, text: &str| widgets::Control {
            id: id.to_owned().into(),
            text: text.to_owned().into(),
            bounds: Bounds::default(),
        };
        let mut controls = [
            control("save", "\u{2063}Save\u{2064}"),
            control("row-\u{2063}Save\u{2064}", "Kit"),
            control("text-field", "\u{2063}Mix\u{2064}"),
        ];
        found.controls(&mut controls);
        let clean = controls.map(|it| format!("{} {}", it.id, it.text));
        assert_eq!(clean, ["save Save", "row-Save Kit", "text-field Mix"]);
        assert_eq!(
            Vec::from_iter(&found.mistakes),
            [
                "A text field has what only the window may show: Mix",
                "An id has what only the window may show: row-Save",
            ]
        );
        let mut long = Found::new(&MARKS[2..]);
        long.keep_out("The song", "Søren");
        assert_eq!(long.clean("Saveøø"), "Save");
        assert!(long.mistakes.is_empty());
    }
}
