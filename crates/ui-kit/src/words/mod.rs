//! The words of the interface. English stands in the code and is the key. Every other language
//! is a file in `languages`, in the format of gettext, which `build.rs` checks and takes in.
//!
//! [`t!`](crate::t) looks a text up where the window needs it, and [`say`] finished English where
//! it arrives. Names in the song, files, the log and agents keep the English.

mod plural;
#[cfg(test)]
mod po;

use std::borrow::Borrow;
use std::collections::{HashMap, HashSet};
use std::fmt::{self, Display};
use std::ops::Range;
use std::sync::OnceLock;

const LANGUAGES: &[Language] = include!(concat!(env!("OUT_DIR"), "/languages.rs"));

/// English is no file, as it stands in the code.
const ENGLISH: (&str, &str) = ("en", "English");

/// Unset is English.
static CHOSEN: OnceLock<Table> = OnceLock::new();

/// The languages of the computer. Unset is English, too, so no test depends on where it runs.
static COMPUTER: OnceLock<Vec<String>> = OnceLock::new();

/// Macs with these languages have fonts for them with many Chinese letters, but not with all.
const WITH_CHINESE_LETTERS: [&str; 2] = ["ja", "ko"];

/// A pattern with fewer letters of its own, such as “{what}. {why}”, would match everything,
/// unless a context says where it is looked for.
const LETTERS: usize = 6;

/// Enough if a text of Moss itself stands behind a name, as in “For {agent}: {why}”.
const LETTERS_BEFORE_TEXT: usize = 3;

/// No text has more sentences, not even with a value that has some. Unknown messages can have
/// dozens, and each piece of them is compared with every pattern. Only a list of names with
/// stops, such as “01. Kit.wav”, has more, and that is a whole message.
const SENTENCES: usize = 10;

/// The label of a change in the history, also as a value: “Undo {label}”.
const LABEL: &str = "label";

/// A value with one of these names is a text of Moss itself and no name that somebody gave. So
/// it is looked up like any other text, and in the context of its name only if it needs another
/// translation there or has too few letters.
const TEXTS: [&str; 4] = ["error", LABEL, "reason", "why"];

/// A value with one of these names comes from Moss as well and always has an entry in the context
/// of its name. Where something else stands, it is another message: “It {how}.” is not “It
/// changes when you quit.”
const CLOSED: [&str; 12] = [
    "advice",
    "apart",
    "because",
    THIS_COMPUTER,
    "event",
    "gap",
    "how",
    "items",
    "kind",
    "lost",
    "moved",
    "place",
];

/// What this computer is called: “Mac”, or “computer” elsewhere.
const THIS_COMPUTER: &str = "computer";

/// Among how many texts of a message stay English: so many that it is another message.
const ANOTHER: usize = 1 << 20;

/// What `build.rs` writes for a file.
#[derive(Clone, Copy)]
struct Language {
    /// The name of the file.
    code: &'static str,
    /// In itself, and never translated.
    name: &'static str,
    /// The computers that get it speak a language that begins like this.
    system: &'static [&'static str],
    /// Where macOS looks first for letters that its own font does not have.
    fonts: &'static [&'static str],
    /// Chooses among the forms, see [`plural`].
    plural: &'static str,
    /// Ends a sentence.
    stop: &'static str,
    entries: &'static [Entry],
}

#[derive(Clone, Copy)]
struct Entry {
    /// Empty for most.
    context: &'static str,
    english: &'static str,
    /// For any other number than one. Empty if the text counts nothing.
    many: &'static str,
    forms: &'static [&'static str],
}

struct Table {
    language: Language,
    /// By context and English text. A window asks for hundreds of them in every frame.
    texts: HashMap<(&'static str, &'static str), &'static Entry>,
    /// The texts of each context that have values. A context without any is here, too.
    patterns: HashMap<&'static str, Vec<Pattern>>,
}

/// Finds a text again after its values were filled in.
#[derive(Clone)]
struct Pattern {
    entry: &'static Entry,
    /// How many it is about, if it does not say the number itself.
    n: u64,
    /// What stands around the values, so there is one more than names.
    parts: Vec<&'static str>,
    names: Vec<&'static str>,
}

/// The code and the name of each language.
pub fn languages() -> impl Iterator<Item = (&'static str, &'static str)> {
    let files = LANGUAGES.iter().map(|it| (it.code, it.name));
    std::iter::once(ENGLISH).chain(files)
}

/// The languages of the computer, as it names them, such as `zh-Hant-TW` or `en_GB.UTF-8`. Its
/// user likes the first one best. Only before [`start`].
pub fn follow(computer: Vec<String>) {
    let _ = COMPUTER.set(computer);
}

/// The code of the language that fits the computer.
pub fn system() -> &'static str {
    let best = COMPUTER.get().and_then(|computer| computer.first());
    best.map_or(ENGLISH.0, |best| fitting(best, LANGUAGES))
}

/// The code of the language to start with. Without a choice, and if only another Moss knows it,
/// that is the one of the computer.
pub fn chosen(choice: Option<&str>) -> &'static str {
    let mut codes = languages().map(|(code, _)| code);
    let known = choice.and_then(|choice| codes.find(|code| *code == choice));
    known.unwrap_or_else(system)
}

/// The language whose beginning fits best, so that a file for `zh-Hant` can come beside one for
/// `zh`.
fn fitting(computer: &str, languages: &[Language]) -> &'static str {
    let longest = languages.iter().filter_map(|it| {
        let beginnings = it.system.iter().filter(|it| is_one_of(computer, it));
        Some((beginnings.map(|it| it.len()).max()?, it.code))
    });
    (longest.max_by_key(|(letters, _)| *letters)).map_or(ENGLISH.0, |(_, code)| code)
}

/// Whether what the computer calls a language begins like this.
fn is_one_of(computer: &str, beginning: &str) -> bool {
    let tag = computer.split(['.', '@']).next().unwrap_or_default();
    let tag = tag.replace('_', "-").to_lowercase();
    let rest = tag.strip_prefix(&beginning.to_lowercase());
    rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('-'))
}

/// The code of the language that the window has now.
pub fn running() -> &'static str {
    CHOSEN.get().map_or(ENGLISH.0, |table| table.language.code)
}

/// Where macOS looks first for the letters that its own font does not have. Mostly it knows best and
/// needs no name: for small Chinese texts it has a font without one. And there is none in English,
/// so a Chinese name looks there as macOS wants it.
pub fn fonts() -> &'static [&'static str] {
    let language = CHOSEN.get().map(|table| table.language);
    let computer = COMPUTER.get().map_or(&[][..], Vec::as_slice);
    language.map_or(&[], |it| if mixes(computer, &it) { it.fonts } else { &[] })
}

/// Whether a Mac takes some letters of this language from the font of another one. That stands
/// before it in the list then, or this language is not there.
fn mixes(computer: &[String], language: &Language) -> bool {
    let is_any = |computer: &str, all: &[&str]| all.iter().any(|it| is_one_of(computer, it));
    let first = (computer.iter()).find_map(|it| match is_any(it, &WITH_CHINESE_LETTERS) {
        true => Some(true),
        false => is_any(it, language.system).then_some(false),
    });
    first.unwrap_or_default()
}

/// Before anything is shown, and only once. Returns false if there is no such language.
pub fn start(code: &str) -> bool {
    let language = match code {
        code if code == ENGLISH.0 => return true,
        #[cfg(any(test, feature = "drive"))]
        "test" => LANGUAGES.first().map(|it| it.instead(marked)),
        #[cfg(any(test, feature = "drive"))]
        "long" => LANGUAGES.first().map(|it| it.instead(longer)),
        code => LANGUAGES.iter().find(|it| it.code == code).copied(),
    };
    language.is_some_and(|it| CHOSEN.set(Table::new(it)).is_ok())
}

pub fn is_english() -> bool {
    CHOSEN.get().is_none()
}

/// A text that `n!` has marked. As it cannot be drawn, nobody forgets to look it up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Text(
    /// In English.
    pub &'static str,
);

impl Text {
    pub fn look_up(self) -> &'static str {
        text("", self.0)
    }
}

/// What `t!` asks without values, also for a label from below the window.
pub fn text(context: &str, english: &'static str) -> &'static str {
    found(context, english).unwrap_or(english)
}

/// The same for a text of Moss that stands in no code of the window, such as the name of a
/// preset. `None` in English, and for one without a translation.
pub fn found(context: &str, english: &str) -> Option<&'static str> {
    let entry = CHOSEN.get()?.find(context, english)?;
    Some(entry.forms[0])
}

/// What `t!` asks with values. `None` in English, and for a text without a translation.
pub fn filled(english: &str, values: &[(&str, &dyn Display)]) -> Option<String> {
    let table = CHOSEN.get()?;
    let entry = table.find("", english)?;
    let values: Vec<_> = (values.iter())
        .map(|(name, value)| (*name, value.to_string()))
        .collect();
    Some(table.fill("", entry, &values, false).1)
}

/// Whether a file has it, also with its values filled in. A driven Moss asks that about English
/// that it shows. An entry with a context does not count, as the text can be right in another
/// place, such as the name of an automation mode.
#[cfg(feature = "drive")]
pub fn is_known(english: &str) -> bool {
    CHOSEN.get().is_some_and(|table| table.has(english))
}

/// For a text that comes as finished English, from below the window or from another computer.
/// What is not known stays as it is. That takes a while, so ask when the text arrives and not
/// when it is drawn.
pub fn say(english: &str) -> String {
    match CHOSEN.get() {
        None => english.to_owned(),
        Some(table) => table.say("", english),
    }
}

/// The same for a message that can name changes. Nobody translates `labels`, which agents wrote.
/// They stand at the end of quotation marks, as in “Undo Quieter drums”.
pub fn say_except(english: &str, labels: &[String]) -> String {
    match CHOSEN.get() {
        None => english.to_owned(),
        Some(table) => table.say_except(english, labels),
    }
}

/// The same for what a change is called in the history. Only the window translates it, as
/// everybody in a shared project gets it in English, and merging compares it. Nobody translates
/// `given`, the end of it that an agent wrote.
pub fn label(english: &str, given: &str) -> String {
    match CHOSEN.get() {
        None => english.to_owned(),
        Some(table) => table.label(english, given),
    }
}

/// “Kit, Bass and Voice”.
pub fn listed(names: &[impl Borrow<str>]) -> String {
    match names {
        [] => String::new(),
        [name] => name.borrow().to_owned(),
        [names @ .., last] => {
            let (names, last): (_, &str) = (names.join(crate::t!(", " as list)), last.borrow());
            crate::t!("{names} and {last}", names, last)
        }
    }
}

impl Table {
    fn new(language: Language) -> Self {
        let texts = language.entries.iter();
        let texts = texts.map(|entry| ((entry.context, entry.english), entry));
        let mut texts: HashMap<_, _> = texts.collect();
        let mut patterns: HashMap<_, Vec<Pattern>> = HashMap::new();
        for entry in language.entries {
            let patterns = patterns.entry(entry.context).or_default();
            for (english, n) in [(entry.english, 1), (entry.many, 2)] {
                patterns.extend(Pattern::new(entry, english, n));
            }
        }
        let general = patterns.get("").cloned().unwrap_or_default();
        for name in TEXTS {
            for entry in language.entries.iter().filter(|it| it.context.is_empty()) {
                texts.entry((name, entry.english)).or_insert(entry);
            }
            // A label begins with a verb and is no message, so neither “{name} of {n} files” nor
            // “Undo {label}: {why}” finds “Undo …”.
            let is_label = |it: &Pattern| {
                !it.parts[0].is_empty() && !it.parts.iter().any(|part| part.contains(':'))
            };
            let fits = |it: &&Pattern| name != LABEL || is_label(it);
            let general = general.iter().filter(fits).cloned();
            patterns.entry(name).or_default().extend(general);
        }
        let contexts: HashSet<_> = language.entries.iter().map(|it| it.context).collect();
        for patterns in patterns.values_mut() {
            // The one that says most is asked first, and of two with the same words the one that
            // takes fewer values, such as “Add {controller}” before “Add {name}”.
            patterns.sort_by_key(|it| {
                let is_choosy = |name: &&&str| **name == "n" || contexts.contains(**name);
                let choosy = it.names.iter().filter(is_choosy).count();
                std::cmp::Reverse((it.letters(), it.parts.concat().len(), choosy))
            });
        }
        Self {
            language,
            texts,
            patterns,
        }
    }

    fn find(&self, context: &str, english: &str) -> Option<&'static Entry> {
        self.texts.get(&(context, english)).copied()
    }

    #[cfg(any(test, feature = "drive"))]
    fn has(&self, english: &str) -> bool {
        self.find("", english).is_some() || self.say("", english) != english
    }

    /// Also returns how many texts among the values stay English, at least in part, or
    /// [`ANOTHER`].
    fn fill(
        &self,
        context: &str,
        entry: &Entry,
        values: &[(&str, String)],
        is_capital: bool,
    ) -> (usize, String) {
        let form = match entry.forms {
            [form] => form,
            forms => {
                let n = values.iter().find(|(name, _)| *name == "n");
                let n = n.and_then(|(_, n)| n.parse().ok()).unwrap_or(1);
                let form = plural::form(self.language.plural, n).unwrap_or(0);
                forms.get(form as usize).unwrap_or(&forms[0])
            }
        };
        let capital = is_capital.then(|| with_first(form, |c| c.to_uppercase().collect()));
        // `build.rs` has seen that the braces come in pairs.
        let mut pieces = capital.as_deref().unwrap_or(form).split(['{', '}']);
        let mut text = pieces.next().unwrap_or_default().to_owned();
        let mut unknown = 0;
        while let (Some(name), Some(part)) = (pieces.next(), pieces.next()) {
            let (wrong, value) = self.value(context, name, values);
            unknown += wrong;
            let value = self.language.quoted(name, value, &text);
            add(&mut text, &value);
            add(&mut text, part);
        }
        (unknown, text)
    }

    /// A value stays as it is, for example a track with the name “Record”, unless its name is
    /// a context, too. A translation can write `{what:dative}` for another context. Also returns
    /// what [`fill`](Self::fill) counts.
    fn value(&self, context: &str, field: &str, values: &[(&str, String)]) -> (usize, String) {
        let (name, case) = field.split_once(':').unwrap_or((field, field));
        let value = values.iter().find(|(it, _)| *it == name);
        let value = value.map_or("", |(_, value)| value);
        if name == LABEL {
            let known = self.known(LABEL, value);
            // An agent has called it that.
            return known.unwrap_or_else(|| (stops(value), value.to_owned()));
        }
        if TEXTS.contains(&name) {
            let (wrong, said) = self.said(name, value);
            return (wrong.min(1), said);
        }
        let in_case = (case != name).then(|| self.known(case, value)).flatten();
        match in_case.or_else(|| self.known(name, value)) {
            Some((_, said)) => (0, said),
            None => {
                // The words of a label are so few that all its values have to fit.
                let is_closed = context == LABEL && self.patterns.contains_key(name);
                let is_another = is_closed || CLOSED.contains(&name);
                (if is_another { ANOTHER } else { 0 }, value.to_owned())
            }
        }
    }

    /// Also returns how many stops there are in its names, and how many texts in its values stay
    /// English. `SessionError` gives a text a capital letter and a full stop, and a text loses its
    /// full stop for a place in another one.
    fn known(&self, context: &str, english: &str) -> Option<(usize, String)> {
        let patterns = self.patterns.get(context)?;
        let find = |english: &str, is_capital, is_exact| {
            let bare = english.strip_suffix('.');
            let other = bare.map_or_else(|| format!("{english}."), str::to_owned);
            let mut best: Option<(usize, &str, String)> = None;
            if is_exact {
                best = [english, &other].iter().find_map(|end| {
                    let values = [("n", "1".to_owned())];
                    let entry = self.find(context, end)?;
                    let (_, said) = self.fill(context, entry, &values, is_capital);
                    Some((0, *end, said))
                });
            } else {
                for pattern in patterns {
                    // A message ends with the stop, and not its last name. A label has none.
                    let ends = match pattern.ends_with_name() && context != LABEL {
                        true if bare.is_some() => [&other, english],
                        _ => [english, &other],
                    };
                    let found = ends
                        .iter()
                        .find_map(|end| Some((*end, pattern.values(end)?)));
                    let Some((end, values)) = found else {
                        continue;
                    };
                    let stops = stops_in_names(&values);
                    let least = best.as_ref().map_or(ANOTHER, |(least, ..)| *least);
                    if stops >= least {
                        continue;
                    }
                    let (unknown, said) = self.fill(context, pattern.entry, &values, is_capital);
                    if stops + unknown < least {
                        best = Some((stops + unknown, end, said));
                    }
                    if stops + unknown == 0 {
                        break;
                    }
                }
            }
            let (stops, end, said) = best?;
            if end == english {
                return Some((stops, said));
            }
            let stop = self.language.stop;
            let said = match bare {
                Some(_) => said + stop,
                None => said.strip_suffix(stop).unwrap_or(&said).to_owned(),
            };
            Some((stops, said))
        };
        // The next name of a list is no beginning, and asking twice for each takes for ever.
        let is_message = context.is_empty() || TEXTS.contains(&context);
        let is_start = is_message || english.starts_with(char::is_uppercase);
        let small = is_start.then(|| with_first(english, |c| c.to_lowercase().collect()));
        // Exact ones first, as a pattern with a value at one end takes in what stands there.
        let found = [true, false].into_iter().find_map(|is_exact| {
            let found = find(english, false, is_exact);
            if let Some((0, _)) = found {
                return found;
            }
            let small = small.as_ref().and_then(|it| find(it, true, is_exact));
            let found = found.into_iter().chain(small);
            found.min_by_key(|(stops, _)| *stops)
        });
        found.or_else(|| self.failed(english))
    }

    /// What did not work and why, as `SessionError::Io` puts them together: “The file could not
    /// be saved: No space left on device.” Only the first one has an entry of its own.
    fn failed(&self, english: &str) -> Option<(usize, String)> {
        let (what, why) = english.split_once(": ")?;
        let what = match self.find("", what) {
            Some(entry) => what.contains(' ').then(|| entry.forms[0].to_owned())?,
            None => self.about_the_computer(what)?,
        };
        let colon = if self.language.stop == "。" {
            "："
        } else {
            ": "
        };
        let (wrong, why) = self.said("error", why);
        let said = format!("{what}{colon}{why}");
        Some((wrong.min(1), said))
    }

    /// Of a text that has values otherwise, nobody knows where its name ends and the reason begins.
    fn about_the_computer(&self, english: &str) -> Option<String> {
        self.patterns[""].iter().find_map(|it| {
            let values = (it.names == [THIS_COMPUTER]).then(|| it.values(english))??;
            let (unknown, said) = self.fill("", it.entry, &values, false);
            (unknown == 0).then_some(said)
        })
    }

    fn label(&self, english: &str, given: &str) -> String {
        const GIVEN: &str = "\u{fffc}";
        match english.strip_suffix(given) {
            Some("") => english.to_owned(),
            Some(before) if !given.is_empty() => {
                let said = self.say(LABEL, &format!("{before}{GIVEN}"));
                said.replace(GIVEN, given)
            }
            _ => self.say(LABEL, english),
        }
    }

    fn say_except(&self, english: &str, labels: &[String]) -> String {
        let labels = labels.iter().zip('\u{f0000}'..='\u{ffffd}');
        let mut text = english.to_owned();
        for (label, sign) in labels.clone() {
            let end = format!("{label}”");
            let places: Vec<_> = text.match_indices(&end).map(|(at, _)| at).collect();
            for at in places.into_iter().rev() {
                if self.is_before_label(&text[..at]) {
                    text.replace_range(at..at + label.len(), sign.encode_utf8(&mut [0; 4]));
                }
            }
        }
        let said = self.say("", &text);
        labels.fold(said, |said, (label, sign)| said.replace(sign, label))
    }

    /// Whether a quotation begins there, or Moss names what was done to a change, as in “Undo ”.
    /// “Rename Track” does not end in a label “Track”.
    fn is_before_label(&self, text: &str) -> bool {
        let around = self.patterns[LABEL].iter();
        let mut around = around.filter(|it| it.names == [LABEL] && it.parts[1].is_empty());
        text.ends_with('“')
            || around.any(|it| {
                let text = text.strip_suffix(it.parts[0]);
                text.is_some_and(|text| self.is_before_label(text))
            })
    }

    fn say(&self, context: &str, english: &str) -> String {
        self.said(context, english).1
    }

    /// Several messages can come joined. As few sentences as possible stay English or go into a
    /// name, and the others become as many pieces as possible, so that no value takes the next
    /// message in. Also returns how much is wrong, which is nothing if all of it is known.
    fn said(&self, context: &str, english: &str) -> (usize, String) {
        if context == LABEL {
            // It is always a single one, and its names can have stops.
            let said = self.known(context, english);
            return said.unwrap_or_else(|| (1, english.to_owned()));
        }
        let sentences = sentences(english);
        // From each sentence on: what is wrong and minus the pieces, the first piece in the other
        // language, and the sentence after it. A name with a stop, such as “Dr. Bass”, is still
        // better than a sentence in English.
        let mut best = vec![((0, 0), None, 0); sentences.len() + 1];
        for at in (0..sentences.len()).rev() {
            let ((wrong, pieces), ..) = best[at + 1];
            best[at] = ((wrong + 2, pieces), None, at + 1);
            let near = at + 1..=sentences.len().min(at + SENTENCES);
            let all = (sentences.len() > at + SENTENCES).then_some(sentences.len());
            for next in near.chain(all) {
                let ((wrong, pieces), ..) = best[next];
                let piece = &english[sentences[at].start..sentences[next - 1].end];
                // One word can be the end of a name, such as “Vol. Record”.
                let is_message = sentences.len() == 1 || piece.contains(' ');
                if is_message
                    && (wrong, pieces - 1) < best[at].0
                    && let Some((stops, said)) = self.known(context, piece)
                    && (wrong + stops, pieces - 1) < best[at].0
                {
                    best[at] = ((wrong + stops, pieces - 1), Some(said), next);
                }
            }
        }
        let (mut said, mut at) = (String::new(), 0);
        while let Some(sentence) = sentences.get(at) {
            let (_, piece, next) = &best[at];
            said += piece.as_deref().unwrap_or(&english[sentence.clone()]);
            let after = sentences.get(*next).map_or(english.len(), |it| it.start);
            let space = &english[sentences[next - 1].end..after];
            // “。” is as wide as a full stop with its space.
            let is_wide = self.language.stop != "."
                && piece.is_some()
                && !said.ends_with(|c: char| c.is_ascii());
            if space != " " || !is_wide {
                said += space;
            }
            at = *next;
        }
        (best[0].0.0, said)
    }
}

impl Language {
    /// A text in quotation marks gets the other ones for its own: 撤销“删除‘Kit’”.
    fn quoted(&self, name: &str, value: String, before: &str) -> String {
        let is_quoted = before.rfind('“') > before.rfind('”');
        match self.stop == "。" && TEXTS.contains(&name) && is_quoted {
            true => value.replace('“', "‘").replace('”', "’"),
            false => value,
        }
    }
}

/// A translation writes a space between Chinese and a value, for a name such as “Ann”. Between
/// two Chinese words it goes away, and between one and a quotation mark. Behind an English
/// sentence, such as an error of the system, there is always one.
fn add(text: &mut String, more: &str) {
    let is_chinese = |c: char| matches!(c, '\u{3400}'..='\u{9fff}');
    let is_quote = |c: char| matches!(c, '“' | '”');
    let is_start = |c: char| c.is_alphabetic() && !c.is_lowercase();
    if text.ends_with('.') && more.starts_with(is_start) {
        text.push(' ');
    }
    let (before, after) = (text.trim_end_matches(' '), more.trim_start_matches(' '));
    let [is_end, is_beginning] = [before.ends_with(is_chinese), after.starts_with(is_chinese)];
    if is_end && (is_beginning || after.starts_with(is_quote))
        || is_beginning && before.ends_with(is_quote)
    {
        text.truncate(before.len());
        text.push_str(after);
    } else {
        text.push_str(more);
    }
}

/// Without the spaces between them.
fn sentences(text: &str) -> Vec<Range<usize>> {
    let mut sentences = Vec::new();
    let mut start = 0;
    for (at, stop) in text.match_indices(['.', '!', '?', '…']) {
        let end = at + stop.len();
        let next = text[end..].trim_start();
        if next.len() < text.len() - end {
            sentences.push(start..end);
            start = text.len() - next.len();
        }
    }
    sentences.push(start..text.len());
    sentences
}

/// As few as possible, as a name with one has probably taken in another message. A quotation that
/// ends in it and has not begun there is one, too.
fn stops_in_names(values: &[(&str, String)]) -> usize {
    let names = values.iter().filter(|(name, _)| !TEXTS.contains(name));
    names.map(|(_, value)| stops(value)).sum()
}

fn stops(name: &str) -> usize {
    let goes_on = (name.split_once('”')).is_some_and(|(it, _)| !it.contains('“'));
    let sentences = sentences(name).len() - 1;
    sentences + name.matches(": ").count() + usize::from(goes_on)
}

/// Changes the first letter, which can stand behind a quotation mark, but not in a value.
fn with_first(text: &str, change: impl Fn(char) -> String) -> String {
    let first = text.char_indices().find(|(_, c)| c.is_alphabetic());
    let Some((at, letter)) = first.filter(|(at, _)| !text[..*at].contains('{')) else {
        return text.to_owned();
    };
    let (before, rest) = text.split_at(at);
    format!("{before}{}{}", change(letter), &rest[letter.len_utf8()..])
}

impl Pattern {
    /// `None` for no text, for one that is found without it, and for one that would be found
    /// everywhere.
    fn new(entry: &'static Entry, english: &'static str, n: u64) -> Option<Self> {
        if english.is_empty() {
            return None;
        }
        let mut pieces = english.split(['{', '}']);
        let mut pattern = Self {
            entry,
            n,
            parts: vec![pieces.next()?],
            names: Vec::new(),
        };
        while let (Some(name), Some(part)) = (pieces.next(), pieces.next()) {
            pattern.names.push(name);
            pattern.parts.push(part);
        }
        let is_exact = pattern.names.is_empty() && english == entry.english;
        let has_text = pattern.names.len() > 1 && pattern.names.iter().any(|it| TEXTS.contains(it));
        let wanted = if has_text {
            LETTERS_BEFORE_TEXT
        } else {
            LETTERS
        };
        let is_rare = !entry.context.is_empty() || pattern.letters() >= wanted;
        (!is_exact && is_rare).then_some(pattern)
    }

    fn ends_with_name(&self) -> bool {
        let last = self.names.last().filter(|name| !TEXTS.contains(name));
        last.is_some() && self.parts.last().is_some_and(|part| part.is_empty())
    }

    fn letters(&self) -> usize {
        let letters = self.parts.iter().flat_map(|part| part.chars());
        letters.filter(|c| c.is_alphabetic()).count()
    }

    /// `None` if it is another text.
    fn values(&self, english: &str) -> Option<Vec<(&'static str, String)>> {
        let mut rest = english.strip_prefix(self.parts[0])?;
        let mut values = Vec::new();
        for (index, (&name, &part)) in self.names.iter().zip(&self.parts[1..]).enumerate() {
            let is_last = index + 1 == self.names.len();
            let (value, after) = match is_last {
                true => (rest.strip_suffix(part)?, ""),
                false => rest.split_once(part)?,
            };
            if name == "n" && value.parse::<u64>().is_err() {
                return None;
            }
            values.push((name, value.to_owned()));
            rest = after;
        }
        values.push(("n", self.n.to_string()));
        rest.is_empty().then_some(values)
    }
}

/// What `--language test` and `--language long` add to a text. The driver takes it off again.
#[cfg(any(test, feature = "drive"))]
pub const MARKS: [char; 3] = ['\u{2063}', '\u{2064}', 'ø'];

#[cfg(any(test, feature = "drive"))]
impl Language {
    /// Every text is the English one, changed.
    fn instead(self, change: fn(&str) -> String) -> Self {
        let entries = self.entries.iter().map(|entry| {
            let texts = [entry.english, entry.many].into_iter();
            let forms = texts.filter(|text| !text.is_empty());
            let forms: Vec<&str> = forms.map(|text| &*change(text).leak()).collect();
            Entry {
                forms: forms.leak(),
                ..*entry
            }
        });
        let entries: Vec<_> = entries.collect();
        Self {
            code: ENGLISH.0,
            plural: "n != 1",
            stop: ".",
            entries: entries.leak(),
            ..self
        }
    }
}

/// Its own words between two marks without a width, so that a text that nobody has looked up is
/// seen, also as a value. The last full stop is behind them, as a text can lose it.
#[cfg(any(test, feature = "drive"))]
fn marked(text: &str) -> String {
    let [first, last, _] = MARKS;
    let (text, stop) = match text.strip_suffix('.') {
        Some(text) => (text, "."),
        None => (text, ""),
    };
    let text = text.replace('{', &format!("{last}{{"));
    let text = text.replace('}', &format!("}}{first}"));
    format!("{first}{text}{last}{stop}")
}

/// Two letters more for every five, at the ends of the words, so that lines break as before.
#[cfg(any(test, feature = "drive"))]
fn longer(text: &str) -> String {
    let mut long = String::new();
    let (mut letters, mut added, mut is_value) = (0_usize, 0, false);
    let mut rest = text.chars().peekable();
    while let Some(c) = rest.next() {
        long.push(c);
        is_value = (is_value || c == '{') && c != '}';
        if is_value || !c.is_alphanumeric() {
            continue;
        }
        letters += 1;
        if !rest.peek().is_some_and(|c| c.is_alphanumeric()) {
            let wanted = (letters * 2).div_ceil(5);
            long.extend(std::iter::repeat_n(MARKS[2], wanted - added));
            added = wanted;
        }
    }
    long
}

/// The number in a text that counts. One of the two forms may do without it, which `format!`
/// does not allow, so `t!` writes it once more with no digits: `{n:.0}`.
pub struct Count<T>(pub T);

impl<T: Display> Display for Count<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match f.precision() {
            Some(0) => Ok(()),
            _ => self.0.fmt(f),
        }
    }
}

/// A text of the interface, in the language of the window.
///
/// - `t!("Save")` and `t!("Key" as sampler)` give a `&'static str`. The second word is a
///   context, for English that means several things.
/// - `t!("Delete {name}", name)` gives a `String`. A number with a format is written first:
///   `t!("{db} dB", db = format_args!("{db:+.1}"))`.
/// - `t!(count, "{n} file" | "{n} files")` chooses by the number, which is `n` in the text.
///
/// Every value must be handed over. `format!` would take this one from the scope, and a
/// translation could not:
///
/// ```compile_fail,E0425
/// let total = 3;
/// moss_ui_kit::t!("{n} of {total}", n = 1);
/// ```
#[macro_export]
macro_rules! t {
    (@value $name:ident) => { $name };
    (@value $name:ident = $value:expr) => { $value };
    // With `concat!`, `format!` takes no value from the scope that a translation would miss.
    (@fill $key:literal, $english:expr, $($name:ident = $value:expr),+) => {
        $crate::words::filled(
            $key,
            &[$((stringify!($name), $value as &dyn ::std::fmt::Display)),+],
        )
        .unwrap_or_else(|| format!(concat!($english), $($name = $value),+))
    };
    ($text:literal) => {
        $crate::words::text("", $text)
    };
    ($text:literal as $context:ident) => {
        $crate::words::text(stringify!($context), $text)
    };
    ($text:literal, $($name:ident $(= $value:expr)?),+ $(,)?) => {
        match ($(&$crate::t!(@value $name $(= $value)?),)+) {
            ($($name,)+) => $crate::t!(@fill $text, $text, $($name = $name),+),
        }
    };
    ($n:expr, $one:literal | $many:literal $(, $name:ident $(= $value:expr)?)* $(,)?) => {
        match (&$crate::words::Count($n), $(&$crate::t!(@value $name $(= $value)?),)*) {
            (n, $($name,)*) => match n.0 == 1 {
                true => $crate::t!(@fill $one, concat!($one, "{n:.0}"), n = n $(, $name = $name)*),
                false => $crate::t!(@fill $one, concat!($many, "{n:.0}"), n = n $(, $name = $name)*),
            },
        }
    };
}

/// Marks a text that is looked up later: in a table, or because its English is needed first.
///
/// - `n!("Save")` gives a [`Text`](crate::words::Text).
/// - `n!("Check {file}", file = name)` gives the English as a `String`, such as for an error that
///   the log gets, too. The window passes it to [`say`](crate::words::say).
/// - `n!("{name} is gone" as why, name = name)` is for a value `{why}` in another text.
/// - `n!(concat!("Only on this ", computer!()))` has the entry “Only on this {computer}”. Its English
///   goes to [`say`](crate::words::say), as `look_up` finds no text with a value.
#[macro_export]
macro_rules! n {
    ($text:literal $(as $context:ident)?) => {
        $crate::words::Text($text)
    };
    ($text:literal $(as $context:ident)?, $($name:ident = $value:expr),+ $(,)?) => {
        format!(concat!($text), $($name = $value),+)
    };
    (concat!($($part:tt)+)) => {
        $crate::words::Text(concat!($($part)+))
    };
}

#[cfg(test)]
mod whole;

#[cfg(test)]
mod tests {
    use std::io::{self, ErrorKind};

    use super::*;

    /// As `build.rs` takes it in.
    pub(super) fn table(entries: &str) -> Table {
        Table::new(language(&format!(
            "msgid \"\"\nmsgstr \"X-Name: 中文\\nX-System: zh\\n\"\n\"X-Stop: 。\\n\"\n\
             \"Plural-Forms: nplurals=1; plural=0;\\n\"\n\n{entries}"
        )))
    }

    fn language(file: &str) -> Language {
        let file = po::read(file).unwrap();
        let entries = file.entries.into_iter().map(|entry| Entry {
            context: entry.context.leak(),
            english: entry.english.leak(),
            many: entry.many.leak(),
            forms: (entry.forms.into_iter())
                .map(|form| &*form.leak())
                .collect::<Vec<_>>()
                .leak(),
        });
        Language {
            code: "xx",
            name: file.name.leak(),
            system: &[],
            fonts: &[],
            plural: file.plural.leak(),
            stop: file.stop.leak(),
            entries: entries.collect::<Vec<_>>().leak(),
        }
    }

    const CHINESE: &str = r#"msgid "A file is on its way."
msgid_plural "{n} files are on their way."
msgstr[0] "还有 {n} 个文件正在传输。"

msgid "Save"
msgstr "保存"

msgctxt "who"
msgid "Somebody"
msgstr "某人"

msgid "Try again."
msgstr "请再试一次。"

msgid "the file {name} is gone"
msgstr "文件“{name}”不见了"

msgctxt "who"
msgid "{agent}, for {person}"
msgstr "{person}的 {agent}"

msgid "{what}. {why}"
msgstr "{what}：{why}"

msgid "{who} deleted “{name}”."
msgstr "{who}删除了“{name}”。"

msgid "“{name}” is not installed on this Mac."
msgstr "这台 Mac 上没有安装“{name}”。"
"#;

    #[test]
    fn finished_english_is_found_again() {
        let table = table(CHINESE);
        for (english, expected) in [
            ("Save", "保存"),
            ("A file is on its way.", "还有 1 个文件正在传输。"),
            ("3 files are on their way.", "还有 3 个文件正在传输。"),
            // It counts nothing.
            (
                "Some files are on their way.",
                "Some files are on their way.",
            ),
            (
                "“Kit” is not installed on this Mac. Try again. No idea. Try again.",
                "这台 Mac 上没有安装“Kit”。请再试一次。No idea. 请再试一次。",
            ),
            // The sentence of the value ends in the middle.
            (
                "“Dr. Save” is not installed on this Mac.",
                "这台 Mac 上没有安装“Dr. Save”。",
            ),
            ("No idea.\n\nTry again.\n", "No idea.\n\n请再试一次。\n"),
            ("", ""),
        ] {
            assert_eq!(table.say("", english), expected);
        }
    }

    #[test]
    fn a_capital_letter_and_a_full_stop_that_were_added_do_not_matter() {
        let german = "msgid \"\"\nmsgstr \"X-Name: Deutsch\\nX-System: de\\n\"\n\
            \"Plural-Forms: nplurals=2; plural=n != 1;\\n\"\n\n\
            msgid \"the file {name} is gone\"\nmsgstr \"es gibt die Datei {name} nicht mehr\"\n";
        let german = Table::new(language(german));
        let error = "The file a.wav is gone.";
        assert_eq!(german.say("", error), "Es gibt die Datei a.wav nicht mehr.");
        assert_eq!(table(CHINESE).say("", error), "文件“a.wav”不见了。");
    }

    /// As the errors of the plug-in host come, whose last full stop is cut off for the place
    /// behind a colon.
    #[test]
    fn a_full_stop_too_much_or_too_few_does_not_matter() {
        let mut entries = [
            ("", "it did not start: {why}.", "未能启动：{why}。"),
            ("", "the plugin has no {what}", "插件没有 {what}"),
            ("", "the plugin has no editor", "插件没有自己的窗口"),
            ("what", "CLAP factory", "CLAP 工厂"),
            ("", "the plugin is broken: {reason}", "插件已损坏：{reason}"),
            (
                "why",
                "the plugin is broken: {reason}",
                "插件已损坏：{reason}",
            ),
            ("reason", "it failed", "它失败了"),
            ("reason", "Check the codes.", "请检查代码。"),
            ("", "Parameter {n}", "参数 {n}"),
            (
                "",
                "Parameter {id} is gone. Refresh.",
                "参数 {id} 不见了。请刷新。",
            ),
        ];
        entries.sort_by_key(|(context, english, _)| (*english, *context));
        let entries = entries.map(|(context, english, chinese)| {
            format!("msgctxt \"{context}\"\nmsgid \"{english}\"\nmsgstr \"{chinese}\"\n\n")
        });
        let table = table(&entries.concat());
        for (english, expected) in [
            ("The plugin has no editor.", "插件没有自己的窗口。"),
            ("The plugin has no CLAP factory.", "插件没有 CLAP 工厂。"),
            ("The plugin is broken: it failed.", "插件已损坏：它失败了。"),
            (
                "The plugin is broken: Check the codes.",
                "插件已损坏：请检查代码。",
            ),
            (
                "It did not start: the plugin is broken: Check the codes.",
                "未能启动：插件已损坏：请检查代码。",
            ),
            ("Parameter 7 is gone. Refresh", "参数 7 不见了。请刷新"),
            ("Parameter 7", "参数 7"),
            ("Parameter lists are long.", "Parameter lists are long."),
        ] {
            assert_eq!(table.say("", english), expected);
        }
    }

    #[test]
    fn what_failed_is_found_without_the_error_of_the_system_behind_it() {
        let mut entries = [
            ("", "The file could not be saved", "文件无法保存"),
            (
                "",
                "“{name}” was not frozen. {error}",
                "“{name}”没有冻结。{error}",
            ),
            ("", "Check the disk.", "请检查磁盘。"),
            ("", "Undo {label}: {why}", "撤销“{label}”：{why}"),
            ("", "For {agent}: {why}", "给 {agent} 的消息：{why}"),
            ("", "Move Region", "移动片段"),
            ("", "{who} has deleted it", "{who} 把它删除了"),
        ];
        entries.sort_by_key(|(_, english, _)| *english);
        let entries = entries
            .map(|(_, english, chinese)| format!("msgid \"{english}\"\nmsgstr \"{chinese}\"\n\n"));
        let table = table(&entries.concat());
        for (english, expected) in [
            (
                "The file could not be saved: No space left. Check the disk.",
                "文件无法保存：No space left. 请检查磁盘。",
            ),
            (
                "“Kit” was not frozen. The file could not be saved: No space (os error 28). Check \
                 the disk.",
                "“Kit”没有冻结。文件无法保存：No space (os error 28). 请检查磁盘。",
            ),
            ("Something else: No space.", "Something else: No space."),
            // Few letters, but one of the values is a text of Moss.
            (
                "Undo Move Region: Ann has deleted it",
                "撤销“移动片段”：Ann 把它删除了",
            ),
            (
                "For Codex: Check the disk.",
                "给 Codex 的消息：请检查磁盘。",
            ),
        ] {
            assert_eq!(table.say("", english), expected);
        }
    }

    /// The text is the same on every system, and only its value is another word.
    #[test]
    fn the_name_of_this_computer_is_found_in_every_text() {
        let mut entries = [
            ("computer", "Mac", "Mac"),
            ("computer", "computer", "电脑"),
            (
                "",
                "It is not on this {computer}.",
                "它不在这台 {computer} 上。",
            ),
            ("", "Only on this {computer}", "仅在这台 {computer} 上"),
            (
                "",
                "Choose This {computer} only.",
                "请选取“仅这台 {computer}”。",
            ),
            (
                "",
                "“{name}” stays on this {computer}",
                "“{name}”留在这台 {computer} 上",
            ),
        ];
        entries.sort_by_key(|(context, english, _)| (*english, *context));
        let entries = entries.map(|(context, english, chinese)| {
            format!("msgctxt \"{context}\"\nmsgid \"{english}\"\nmsgstr \"{chinese}\"\n\n")
        });
        let table = table(&entries.concat());
        for (english, expected) in [
            ("It is not on this Mac.", "它不在这台 Mac 上。"),
            ("It is not on this computer.", "它不在这台电脑上。"),
            ("Choose This Computer only.", "请选取“仅这台电脑”。"),
            ("Only on this Mac: No space.", "仅在这台 Mac 上：No space."),
            (
                "Only on this computer: No space.",
                "仅在这台电脑上：No space.",
            ),
            // Nobody knows where the name ends.
            (
                "“Kit” stays on this Mac: No space.",
                "“Kit” stays on this Mac: No space.",
            ),
            ("It is not on this Moon.", "It is not on this Moon."),
        ] {
            assert_eq!(table.say("", english), expected);
        }
    }

    #[test]
    fn joined_messages_are_found_one_by_one() {
        let table = table(
            "msgid \"The file is damaged. Replace it.\"\nmsgstr \"文件已损坏。请替换。\"\n\n\
             msgid \"“{name}” has no regions. Muted ones do not count.\"\n\
             msgstr \"“{name}”没有片段。静音的不算。\"\n\n\
             msgid \"“{name}” was not imported. {error}\"\nmsgstr \"未导入“{name}”。{error}\"\n",
        );
        let kit = "“Kit” has no regions. Muted ones do not count.";
        let bass = "“Dr. Bass” has no regions. Muted ones do not count.";
        let said = "“Kit”没有片段。静音的不算。“Dr. Bass”没有片段。静音的不算。";
        assert_eq!(table.say("", &format!("{kit} {bass}")), said);
        // The value at the end takes what is not known, but not the next message.
        let import =
            "“a. b” was not imported. No space. Free some. The file is damaged. Replace it.";
        assert_eq!(
            table.say("", &format!("{import} {kit}")),
            "未导入“a. b”。No space. Free some. 文件已损坏。请替换。“Kit”没有片段。静音的不算。"
        );
        let unknown = "Still looking… Try again later.";
        assert_eq!(table.say("", unknown), unknown);
    }

    #[test]
    fn an_exact_text_goes_before_a_pattern_also_with_a_capital_letter() {
        let table = table(
            "msgid \"the scan result is damaged\"\nmsgstr \"扫描结果已损坏\"\n\n\
             msgid \"{name} is damaged\"\nmsgstr \"{name}已损坏\"\n",
        );
        assert_eq!(
            table.say("", "The scan result is damaged."),
            "扫描结果已损坏。"
        );
        assert_eq!(table.say("", "“Kit” is damaged."), "“Kit”已损坏。");
    }

    #[test]
    fn a_name_is_never_changed() {
        let table = table(
            "msgid \"Record\"\nmsgstr \"录音\"\n\n\
             msgid \"lower the volume of ‘{name}’ first\"\nmsgstr \"‘{name}’的音量要先降低\"\n\n\
             msgctxt \"what\"\nmsgid \"this track\"\nmsgstr \"这个轨道\"\n\n\
             msgid \"{what} belongs to {owner}\"\nmsgstr \"{what}属于 {owner}\"\n",
        );
        for (english, expected) in [
            ("Record", "录音"),
            ("Could not open Vol. Record", "Could not open Vol. Record"),
            ("The folder is St. Record.", "The folder is St. Record."),
            (
                "Lower the volume of ‘kick’ first.",
                "‘kick’的音量要先降低。",
            ),
            ("this track belongs to anna", "这个轨道属于 anna"),
            ("This track belongs to anna", "这个轨道属于 anna"),
        ] {
            assert_eq!(table.say("", english), expected);
        }
    }

    #[test]
    fn a_value_is_looked_up_only_if_its_name_is_a_context() {
        let table = table(CHINESE);
        for (english, expected) in [
            ("Somebody deleted “Save”.", "某人删除了“Save”。"),
            ("Anna deleted “Somebody”.", "Anna删除了“Somebody”。"),
            ("Codex, for Ben deleted “Kit”.", "Ben的 Codex删除了“Kit”。"),
        ] {
            assert_eq!(table.say("", english), expected);
        }
        let german = "msgid \"\"\nmsgstr \"X-Name: Deutsch\\nX-System: de\\n\"\n\
            \"Plural-Forms: nplurals=2; plural=n != 1;\\n\"\n\n\
            msgid \"Nothing goes with {what}.\"\nmsgstr \"Mit {what:dative} geht nichts.\"\n\n\
            msgctxt \"what\"\nmsgid \"the bus\"\nmsgstr \"der Bus\"\n\n\
            msgctxt \"dative\"\nmsgid \"the track\"\nmsgstr \"der Spur\"\n\n\
            msgctxt \"what\"\nmsgid \"the track\"\nmsgstr \"die Spur\"\n";
        let german = Table::new(language(german));
        let say = |what| german.say("", &format!("Nothing goes with {what}."));
        assert_eq!(say("the track"), "Mit der Spur geht nichts.");
        assert_eq!(say("the bus"), "Mit der Bus geht nichts.");
        assert_eq!(say("Kit"), "Mit Kit geht nichts.");
    }

    #[test]
    fn a_space_beside_a_value_goes_away_between_chinese_words() {
        let table = table(
            "msgid \"{who} asks {other} for {n} files.\"\n\
             msgstr \"{who} 向 {other} 要 {n} 个文件。\"\n",
        );
        for (english, expected) in [
            ("Ann asks Ben for 2 files.", "Ann 向 Ben 要 2 个文件。"),
            ("小明 asks 小红 for 2 files.", "小明向小红要 2 个文件。"),
            (
                "Ann、小明 asks 2 for 2 files.",
                "Ann、小明向 2 要 2 个文件。",
            ),
        ] {
            assert_eq!(table.say("", english), expected);
        }
    }

    #[test]
    fn the_rule_of_the_file_chooses_the_form() {
        let polish = "msgid \"\"\nmsgstr \"X-Name: Polski\\nX-System: pl\\n\"\n\
            \"Plural-Forms: nplurals=3; plural=n==1 ? 0 : \"\n\
            \"n%10>=2 && n%10<=4 && (n%100<10 || n%100>=20) ? 1 : 2;\\n\"\n\n\
            msgid \"{n} file of {name}\"\nmsgid_plural \"{n} files of {name}\"\n\
            msgstr[0] \"plik {name}\"\nmsgstr[1] \"{n} pliki {name}\"\n\
            msgstr[2] \"{n} plików {name}\"\n";
        let table = Table::new(language(polish));
        let entry = table.find("", "{n} file of {name}").unwrap();
        for (n, expected) in [(1, "plik Kit"), (2, "2 pliki Kit"), (5, "5 plików Kit")] {
            let values = [("name", "Kit".to_owned()), ("n", n.to_string())];
            assert_eq!(table.fill("", entry, &values, false).1, expected);
            let files = if n == 1 { "file" } else { "files" };
            assert_eq!(table.say("", &format!("{n} {files} of Kit")), expected);
        }
    }

    #[test]
    fn the_marks_and_the_longer_texts_become_english_again() {
        let english = [
            "Save",
            "The file a.wav is gone.",
            "3 files are on their way.",
            "“Kit” is not installed on this Mac. Try again. No idea.",
            "Somebody deleted “Save”.",
        ];
        let language = table(CHINESE).language;
        let [test, long] = [marked, longer].map(|it| Table::new(language.instead(it)));
        for english in english {
            for table in [&test, &long] {
                let said = table.say("", english);
                assert_ne!(said, english);
                assert_eq!(said.replace(MARKS, ""), english);
            }
        }
        assert_eq!(test.say("", "Save"), "\u{2063}Save\u{2064}");
        // A value is outside, so that English in it is seen.
        assert_eq!(
            test.say("", "the file a.wav is gone"),
            "\u{2063}the file \u{2064}a.wav\u{2063} is gone\u{2064}"
        );
        assert_eq!(test.say("", "Unknown"), "Unknown");
        // What a driven Moss names if it is shown without marks.
        for forgotten in ["Save", "the file a.wav is gone", "The file a.wav is gone."] {
            assert!(test.has(forgotten), "{forgotten}");
        }
        assert!(!test.has("Unknown"));
        assert_eq!(longer("Save As… {name}, “OK”"), "Saveøø Asø… {name}, “OKø”");
        let sentence = "Projects that began with it stay as they are.";
        let letters = |text: &str| text.chars().filter(|c| c.is_alphabetic()).count();
        assert_eq!(
            letters(&longer(sentence)),
            (letters(sentence) * 7).div_ceil(5)
        );
    }

    #[test]
    fn english_needs_no_table() {
        let (name, db, files) = ("Kit", 1.5, 2_usize);
        assert_eq!(t!("Save"), "Save");
        assert_eq!(t!("Key" as sampler), "Key");
        assert_eq!((n!("Save").0, n!("Save").look_up()), ("Save", "Save"));
        assert_eq!(n!("{name} is on", name = "Kit"), "Kit is on");
        assert_eq!(n!(concat!("On this ", "Mac")).0, "On this Mac");
        assert_eq!(n!("{name} is on" as why, name = "Kit"), "Kit is on");
        assert_eq!(t!("{name} was removed", name), "Kit was removed");
        assert_eq!(
            t!("{b} {name}, {b} dB", name, b = format_args!("{db:+.1}")),
            "+1.5 Kit, +1.5 dB"
        );
        assert_eq!(t!(1, "{n} file" | "{n} files"), "1 file");
        assert_eq!(
            t!(files, "A file of {name}" | "{n} files of {name}", name),
            "2 files of Kit"
        );
        assert_eq!(
            t!(files - 1, "A file of {name}" | "{n} files of {name}", name),
            "A file of Kit"
        );
        assert_eq!(say("Try again."), "Try again.");
        assert_eq!(listed(&[] as &[&str]), "");
        assert_eq!(listed(&["Kit"]), "Kit");
        assert_eq!(listed(&["Kit", "Bass"]), "Kit and Bass");
        let names = ["Kit", "Bass", "Voice"].map(String::from);
        assert_eq!(listed(&names), "Kit, Bass and Voice");
    }

    /// The reason is a value, so an entry without the context does not find it.
    #[test]
    fn the_reason_for_a_lost_connection_is_in_chinese_too() {
        let chinese = LANGUAGES.iter().find(|it| it.code == "zh-Hans").unwrap();
        let table = Table::new(*chinese);
        let full = "The sharing server is full. Ask its owner to make room.";
        let not_sent = "A file could not be sent to the others. “1.caf” — ";
        let server = "The sharing server disconnected. You can go on working. Moss will try \
            again automatically. ";
        let mac = "The copy of Moss that shares this project does not answer. You can go on \
            working. Moss tries again by itself, and then everybody gets what is new. ";
        for english in [
            format!("{not_sent}{full}"),
            format!(
                "{not_sent}This project has reached its space on the sharing server. Ask the \
                 server's owner."
            ),
            format!("{server}It stopped answering."),
            format!("{server}unexpected end of file"),
            format!("{server}Connection refused (os error 61)"),
            format!(
                "{server}Moss could not verify the certificate of 1.2. The local network may be \
                 interfering. Check the network or ask the owner to check the server certificate."
            ),
            format!("{server}This project has too many open connections on the sharing server."),
            format!("{mac}(It stopped answering.)"),
            format!("{mac}(Connection closed. Check the invite and reconnect.)"),
            format!("{mac}(uncategorized error)"),
            "The project is still shared on this Mac. It stopped answering.".to_owned(),
        ] {
            let said = table
                .say("", &english)
                .replace("Moss", "")
                .replace("Mac", "")
                .replace("1.caf", "");
            let is_english = said.contains(|c: char| c.is_ascii_alphabetic());
            assert!(!is_english, "{said}");
        }
    }

    /// macOS and Linux have different words and numbers. Each is asked for its own. Windows
    /// answers in the language of its user, so what it says in English stands here.
    #[test]
    fn what_the_system_says_about_files_and_connections_is_in_chinese_too() {
        let chinese = LANGUAGES.iter().find(|it| it.code == "zh-Hans").unwrap();
        let table = Table::new(*chinese);
        let wanted = [
            ErrorKind::StorageFull,
            ErrorKind::QuotaExceeded,
            ErrorKind::PermissionDenied,
            ErrorKind::NotFound,
            ErrorKind::ReadOnlyFilesystem,
            ErrorKind::FileTooLarge,
            ErrorKind::InvalidFilename,
            ErrorKind::ConnectionRefused,
            ErrorKind::ConnectionReset,
            ErrorKind::ConnectionAborted,
            ErrorKind::BrokenPipe,
            ErrorKind::TimedOut,
            ErrorKind::NetworkDown,
            ErrorKind::NetworkUnreachable,
            ErrorKind::HostUnreachable,
        ];
        let windows = [
            "The system cannot find the file specified. (os error 2)",
            "The system cannot find the path specified. (os error 3)",
            "Access is denied. (os error 5)",
            "The media is write protected. (os error 19)",
            "The process cannot access the file because it is being used by another process. (os \
             error 32)",
            "There is not enough space on the disk. (os error 112)",
            "The filename, directory name, or volume label syntax is incorrect. (os error 123)",
            "The filename or extension is too long. (os error 206)",
            "The file size exceeds the limit allowed and cannot be saved. (os error 223)",
            "A socket operation encountered a dead network. (os error 10050)",
            "A socket operation was attempted to an unreachable network. (os error 10051)",
            "An established connection was aborted by the software in your host machine. (os error \
             10053)",
            "An existing connection was forcibly closed by the remote host. (os error 10054)",
            "A connection attempt failed because the connected party did not properly respond after \
             a period of time, or established connection failed because connected host has failed \
             to respond. (os error 10060)",
            "No connection could be made because the target machine actively refused it. (os error \
             10061)",
            "A socket operation was attempted to an unreachable host. (os error 10065)",
        ];
        let mut errors: Vec<_> = windows.map(String::from).into();
        if cfg!(unix) {
            let all = (1..140).map(io::Error::from_raw_os_error);
            let numbered: Vec<_> = all.filter(|it| wanted.contains(&it.kind())).collect();
            for kind in wanted {
                assert!(numbered.iter().any(|it| it.kind() == kind), "{kind:?}");
            }
            errors.extend(numbered.iter().map(io::Error::to_string));
        }
        let unknown = io::Error::from_raw_os_error(9999).kind();
        let plain = [
            ErrorKind::UnexpectedEof,
            ErrorKind::TimedOut,
            ErrorKind::InvalidData,
            unknown,
        ];
        errors.extend(plain.map(|it| io::Error::from(it).to_string()));
        for error in errors {
            let said = table.say("", &format!("The file could not be saved: {error}."));
            let is_english = said.contains(|c: char| c.is_ascii_alphabetic());
            assert!(!is_english, "{said}");
        }
    }

    #[test]
    fn why_a_server_cannot_be_added_is_in_chinese_too() {
        let chinese = LANGUAGES.iter().find(|it| it.code == "zh-Hans").unwrap();
        let table = Table::new(*chinese);
        let network = "The local network may be interfering. Check the network or ask the owner \
            to check the server certificate.";
        for english in [
            &format!("Moss could not verify the certificate of 1.2. {network}"),
            &format!("The certificate of 1.2 is not valid for that name. {network}"),
            "This server needs its server key to share a new project. Enter it in Settings → \
             Sharing.",
            "Enter a server key with exactly 64 hexadecimal characters.",
        ] {
            let said = table.say("", english).replace("Moss", "");
            let is_english = said.contains(|c: char| c.is_ascii_alphabetic());
            assert!(!is_english, "{said}");
        }
    }

    #[test]
    fn why_a_move_waits_names_main_in_chinese_and_keeps_given_names() {
        let chinese = LANGUAGES.iter().find(|it| it.code == "zh-Hans").unwrap();
        let table = Table::new(*chinese);
        for (english, expected) in [
            (
                "Ben is recording, and has made an edit in Main that does not fit together \
                 with another one. Wait until they stop, and try again.",
                "Ben 正在录音，对方在主版本中的一项编辑和另一项编辑有冲突。请等对方录完再试。",
            ),
            (
                "Ben is recording, and has made an edit in “Main” that does not fit together \
                 with another one. Wait until they stop, and try again.",
                "Ben 正在录音，对方在“Main”中的一项编辑和另一项编辑有冲突。请等对方录完再试。",
            ),
        ] {
            assert_eq!(table.say("", english), expected);
        }
    }

    /// Only the end of these is the end of a text of Moss.
    #[test]
    fn unknown_messages_stay_english_as_a_whole() {
        let chinese = LANGUAGES.iter().find(|it| it.code == "zh-Hans").unwrap();
        let table = Table::new(*chinese);
        for english in [
            "The list of something new is damaged. Move it aside.",
            "Nothing new is a Moss project, and this is not a Moss project.",
        ] {
            assert_eq!(table.say("", english), english);
        }
    }

    /// Only `Flex` needs a space there, and no quotation mark does.
    #[test]
    fn what_has_changed_stands_well_in_a_sentence() {
        let chinese = LANGUAGES.iter().find(|it| it.code == "zh-Hans").unwrap();
        let table = Table::new(*chinese);
        for (english, expected) in [
            (
                "Ann has changed the flex markers since",
                "Ann 后来更改了 Flex 标记",
            ),
            (
                "You have deleted the track of the pitch note",
                "你后来删除了 Flex Pitch 音符所在的轨道",
            ),
            (
                "You have changed the marker “Verse” since",
                "你后来更改了标记“Verse”",
            ),
            (
                "Ann uses an output of “Synth” on “Bass”",
                "Ann 使用了“Bass”上的“Synth”的输出",
            ),
            (
                "Ann uses an output of the plug-in “Synth”",
                "Ann 使用了插件“Synth”的输出",
            ),
        ] {
            assert_eq!(table.say("", english), expected);
        }
    }

    #[test]
    fn a_name_that_somebody_gave_stays_even_if_it_is_a_word_of_the_window() {
        let chinese = LANGUAGES.iter().find(|it| it.code == "zh-Hans").unwrap();
        let table = Table::new(*chinese);
        let said = table.say("", "Making “Song” from the template “Empty”…");
        assert_eq!(said, "正在用模板“Empty”创建“Song”…");
        let said = table.say("", "This project connects to Key. Connect?");
        assert_eq!(said, "这个项目通过 Key 共享。要连接吗？");
    }

    #[test]
    fn the_history_is_in_chinese_but_not_what_an_agent_wrote() {
        let chinese = LANGUAGES.iter().find(|it| it.code == "zh-Hans").unwrap();
        let table = Table::new(*chinese);
        for (english, given, expected) in [
            ("Move Region", "", "移动片段"),
            ("Undo Delete 2 Regions", "", "撤销“删除 2 个片段”"),
            ("Undo Part of 3 steps", "", "撤销“3 个步骤”的一部分"),
            ("Keep Undo Add Korg", "", "保留“撤销‘添加 Korg’”"),
            ("Redo Select Vol. 2.", "", "重做“选择 Vol. 2.”"),
            // A plug-in, and what the wheel does.
            ("Add Pitch Shifter", "", "添加 Pitch Shifter"),
            ("Add Pitch Bend", "", "添加弯音事件"),
            ("Draw Controller 74", "", "绘制控制器 74 事件"),
            // Older songs have them.
            ("Load Instrument Preset", "", "载入乐器预置"),
            ("Load MIDI FX Preset", "", "载入 MIDI 效果预置"),
            // An agent wrote it, and somebody undid that.
            ("Move Region", "Move Region", "Move Region"),
            ("Undo Quieter “Kit”", "Quieter “Kit”", "撤销“Quieter “Kit””"),
            ("Undo 3 steps", "Quieter “Kit”", "撤销“3 个步骤”"),
        ] {
            assert_eq!(table.label(english, given), expected);
        }
    }

    #[test]
    fn why_a_plug_in_or_an_update_failed_is_in_chinese_too() {
        let chinese = LANGUAGES.iter().find(|it| it.code == "zh-Hans").unwrap();
        let table = Table::new(*chinese);
        for english in [
            "“1” on “2” does not run. It did not start: 1 changed since you allowed it. Answer in \
             the Moss window. After a decline, let it ask again in Settings → Agents.",
            "“1” on “2” does not run. It did not start: A new build of 1 arrived.",
            "It did not start: 1 was removed.",
            "It did not start: Moss could not check 1. The check stopped. See Settings → Plug-ins.",
            "It did not start: Moss could not check 1. No such file or directory (os error 2). See \
             Settings → Plug-ins.",
            "Moss 0.3.0 is out. Quit Moss, move it to the Applications folder in the Finder and \
             open it there. Where it is now, it cannot be updated.",
            "Moss 0.3.0 could not be installed. The new version could not be copied",
            "Moss could not get the new version. It took too long",
            "“1” on “2” does not run. It stopped answering.",
        ] {
            let said = table.say("", english).replace("Moss", "");
            let is_english = said.contains(|c: char| c.is_ascii_alphabetic());
            assert!(!is_english, "{said}");
        }
    }

    #[test]
    fn what_others_have_done_to_an_edit_is_in_chinese_too() {
        let chinese = LANGUAGES.iter().find(|it| it.code == "zh-Hans").unwrap();
        let table = Table::new(*chinese);
        let crossed = "Ann did “Change Output” at the same moment as your “Move Region”.";
        for (english, expected) in [
            (
                "“Undo Move Region” is not possible: Ann Lee has changed the region “Kit” since.",
                "无法执行“撤销‘移动片段’”：Ann Lee 后来更改了片段“Kit”。",
            ),
            (
                "“Undo New Buses” is not possible: You have put the region “Kit” on that track.",
                "无法执行“撤销‘新建总线’”：你后来在那个轨道上放了片段“Kit”。",
            ),
            (
                "“Undo Mute Track” is not possible: Codex, for Ann moved the track “Kit” into the \
                 track “Drums”.",
                "无法执行“撤销‘静音轨道’”：Ann 的 Codex 后来将轨道“Kit”移到了轨道“Drums”中。",
            ),
            (
                "Undo Delete Region: You have also deleted it",
                "撤销“删除片段”：你也删除了它",
            ),
            (
                "Undo Delete Region: Restored at its old position because Ann removed its section.",
                "撤销“删除片段”：Ann 移除了它所在的段落，因此恢复到了原来的位置。",
            ),
            (
                "Undo Delete Region: Restored at its old position because somebody removed its section.",
                "撤销“删除片段”：某人移除了它所在的段落，因此恢复到了原来的位置。",
            ),
            (
                "Codex, for you, did “Change Tempo” on another computer at the same moment as your \
                 “Move Region”. All of yours was taken back because both wrote the tempo around \
                 bar 5. Check the mix before trying again.",
                "你的 Codex 在另一台电脑上的“更改速度”与你的“移动片段”同时发生。因为两者都在第 5 小节附近写入了速度，你的整个编辑已收回。再试之前请检查混音。",
            ),
            (
                "“Alchemy”, which plays these notes, belongs to Ann; copy the region to an \
                 instrument track of your own, or choose Take Over if you have the plug-in.",
                "演奏这些音符的“Alchemy”属于 Ann。请将片段拷贝到你自己的乐器轨道；如果你有这个插件，也可以选取“接手”。",
            ),
            (
                &format!(
                    "{crossed} All of yours was taken back because both wrote the volume of the \
                     track “Kit” around bar 5. Check the mix before trying again."
                ),
                "Ann 的“更改输出”与你的“移动片段”同时发生。因为两者都在第 5 小节附近写入了轨道“Kit”的音量，你的整个编辑已收回。再试之前请检查混音。",
            ),
            (
                "You did “Delete 2 Tracks” on another computer at the same moment as your “Move \
                 Region” and 2 other edits. Yours is not in the song now: the track “Kit” was \
                 deleted. It comes back if you undo that. Otherwise look at the song and repeat it.",
                "你在另一台电脑上的“删除 2 个轨道”与你的“移动片段”和另外 2 个编辑同时发生。你的编辑现在不在歌曲里：轨道“Kit”已删除。如果你撤销那项更改，它就会回来。否则请查看歌曲，再做一遍。",
            ),
            (
                &format!(
                    "For Codex: {crossed} Yours was not changed, but the song around it was: the \
                     region “Kit” is at bar 5, which was in “Verse” and is outside of the \
                     arrangement now. So it is for one other thing. Move it if it belongs \
                     somewhere else."
                ),
                "给 Codex 的消息：Ann 的“更改输出”与你的“移动片段”同时发生。你的编辑没有改变，但它周围的歌曲变了：片段“Kit”在第 5 小节，这里以前在“Verse”里，现在在编配之外。另外 1 处也是这样。如果它应该在别的位置，请移动它。",
            ),
            (
                &format!(
                    "{crossed} Yours was replaced: the region “Kit” is on “Low” at 17.3 now, and \
                     you had put it on “High” at 9. So it is for 2 other values. Do it again if \
                     you want it back."
                ),
                "Ann 的“更改输出”与你的“移动片段”同时发生。你的编辑被替换了：片段“Kit”现在在“Low”上的 17.3，你原来放在“High”上的 9。另外 2 个值也是这样。如果想恢复，请再做一次。",
            ),
            (
                &format!(
                    "{crossed} Yours was replaced: the track “Kit” is at −5.0 dB now, and yours \
                     was +2.0 dB. Do it again if you want it back."
                ),
                "Ann 的“更改输出”与你的“移动片段”同时发生。你的编辑被替换了：轨道“Kit”现在是 −5.0 dB，你原来设的是 +2.0 dB。如果想恢复，请再做一次。",
            ),
        ] {
            assert_eq!(table.say("", english), expected);
        }
    }

    /// “{kind} “{name}”” fits them as well, and nobody has translated a kind “The chord”.
    #[test]
    fn a_thing_with_a_name_is_in_chinese_at_the_beginning_too() {
        let chinese = LANGUAGES.iter().find(|it| it.code == "zh-Hans").unwrap();
        let table = Table::new(*chinese);
        for (thing, expected) in [
            ("The chord “Am”", "和弦“Am”"),
            ("The plug-in “Kit”", "插件“Kit”"),
            ("The send to “Kit”", "到“Kit”的发送"),
            ("The track “Kit”", "轨道“Kit”"),
        ] {
            let english = format!("{thing} is damaged. Restore it from a good copy.");
            let expected = format!("{expected}已损坏。请从完好的副本恢复。");
            assert_eq!(table.say("", &english), expected);
        }
    }

    #[test]
    fn what_an_agent_called_its_change_leaves_the_sentence_in_chinese() {
        let chinese = LANGUAGES.iter().find(|it| it.code == "zh-Hans").unwrap();
        let table = Table::new(*chinese);
        for (english, expected) in [
            (
                "“Undo 让鼓更轻” is not possible: Ben has changed the track “Low” since.",
                "无法执行“撤销‘让鼓更轻’”：Ben 后来更改了轨道“Low”。",
            ),
            (
                "“Undo Drums: less” is not possible: Codex, for Ben has also deleted it.",
                "无法执行“撤销‘Drums: less’”：Ben 的 Codex 也删除了它。",
            ),
            (
                "“Clean up the mix” is too large to be shared, so the others do not get it. Undo \
                 it, and do it again in several smaller steps.",
                "“Clean up the mix”太大，无法共享，所以其他人收不到。请撤销它，再分成几个小步骤重做。",
            ),
            (
                "“Copy 2 Regions” is too large to be shared, so the others do not get it. Undo \
                 it, and do it again in several smaller steps.",
                "“拷贝 2 个片段”太大，无法共享，所以其他人收不到。请撤销它，再分成几个小步骤重做。",
            ),
        ] {
            assert_eq!(table.say("", english), expected);
        }
    }

    #[test]
    fn a_message_keeps_what_an_agent_called_its_change() {
        let chinese = LANGUAGES.iter().find(|it| it.code == "zh-Hans").unwrap();
        let table = Table::new(*chinese);
        let labels = ["Add synth bass", "synth bass", "Track", "Mix"].map(String::from);
        for (english, expected) in [
            (
                "“Undo Add synth bass” is not possible: Ben has changed the track “Low” since.",
                "无法执行“撤销‘Add synth bass’”：Ben 后来更改了轨道“Low”。",
            ),
            (
                "Codex, for Ann did “Add synth bass” at the same moment as your “Move Region”.",
                "Ann 的 Codex 的“Add synth bass”与你的“移动片段”同时发生。",
            ),
            // This is a word of the window, too.
            (
                "“Undo Mix” is not possible: Ben has changed the track “Mix” since.",
                "无法执行“撤销‘Mix’”：Ben 后来更改了轨道“Mix”。",
            ),
            (
                "Ann did “Take Back Undo Mix” at the same moment as your “Move Region”.",
                "Ann 的“收回‘撤销‘Mix’’”与你的“移动片段”同时发生。",
            ),
            // Only the end of this label is what the agent wrote.
            (
                "“Undo Rename Track” is not possible: Ben has changed the track “Low” since.",
                "无法执行“撤销‘给轨道重新命名’”：Ben 后来更改了轨道“Low”。",
            ),
        ] {
            assert_eq!(table.say_except(english, &labels), expected);
        }
    }

    /// Each name in a list was looked up twice, and in that one the rest of the list again.
    #[test]
    fn a_long_list_is_in_chinese_at_once() {
        let chinese = LANGUAGES.iter().find(|it| it.code == "zh-Hans").unwrap();
        let table = Table::new(*chinese);
        let (english, said): (Vec<_>, Vec<_>) = (1..=40)
            .map(|n| {
                (
                    format!("the file “{n:02}. Kit.wav”"),
                    format!("文件“{n:02}. Kit.wav”"),
                )
            })
            .unzip();
        let begin = std::time::Instant::now();
        assert_eq!(
            table.say(
                "",
                &format!(
                    "This could not be saved, because the disk refuses it: {}.",
                    english.join(", ")
                )
            ),
            format!("磁盘拒绝写入，以下内容无法保存：{}。", said.join("、"))
        );
        let names: Vec<_> = (1..=40).map(|n| format!("“{n:02}. Kit”")).collect();
        assert_eq!(
            table.say(
                "",
                &format!(
                    "{} and “Bass” are frozen. Unfreeze them first.",
                    names.join(", ")
                )
            ),
            format!("{}和“Bass”已冻结。请先解冻。", names.join("、"))
        );
        assert!(begin.elapsed().as_secs() < 5, "{:?}", begin.elapsed());
    }

    #[test]
    fn what_a_bounce_or_a_recording_reports_is_in_chinese_too() {
        let chinese = LANGUAGES.iter().find(|it| it.code == "zh-Hans").unwrap();
        let table = Table::new(*chinese);
        for (english, expected) in [
            (
                "Exported “Kit.wav”. There is no sound in “Bass.wav”. “Kit” clipped. Try Overload \
                 Protection Only. “Bass” exported alone. Absent from the mix (Drums: muted by \
                 automation).",
                "已导出“Kit.wav”。“Bass.wav”中没有声音。“Kit”削波了。请试试“仅过载保护”。“Bass”已\
                 单独导出，但混音中听不到它（Drums：已被自动化静音）。",
            ),
            (
                "“Bass” exported alone. Absent from the mix (Drums: muted).",
                "“Bass”已单独导出，但混音中听不到它（Drums：已静音）。",
            ),
            (
                "Bounced to “Song”. Not in it, because the sound is missing here: “Alchemy”, \
                 “Keys” and 2 more.",
                "已并轨到“Song”。以下内容不在其中，因为这里缺少它们的声音：“Alchemy”、“Keys”和另外 2 个。",
            ),
            (
                "Bounced to “Song”. Not in it: “Bass”, “Kit”. Audio files can't be read on \
                 Linux yet.",
                "已并轨到“Song”。以下内容不在其中：“Bass”、“Kit”。在 Linux 上还不能读取音频文件。",
            ),
            (
                "“Kit” was not bounced. Nothing was changed. “Dr. Bass” crashed (signal 11). Try \
                 again. If that does not help, bypass the plug-in.",
                "“Kit”未并轨。没有更改任何内容。“Dr. Bass”崩溃了（signal 11）。请再试一次。如果还不\
                 行，请将这个插件旁通。",
            ),
            (
                "“Kit” was not frozen. The file could not be saved: No space left on device (os \
                 error 28). Check the free space on the disk, then freeze the track again.",
                "“Kit”未冻结。文件无法保存：磁盘空间不足（错误 28）。请检查磁盘的可用空间，然后重新\
                 冻结轨道。",
            ),
            (
                "“Kit” was not frozen. Moss is still looking for “Organ”. Try again in a moment.",
                "“Kit”未冻结。Moss 仍在查找“Organ”。请稍后再试。",
            ),
            (
                "This could not be saved, because the disk refuses it: the file “Kit.wav”. Moss did \
                 not get the last settings of “Organ” on “Keys”. Moss did not get the last \
                 settings of “Bass” on “Low”. Open “Song” again and check the sound.",
                "磁盘拒绝写入，以下内容无法保存：文件“Kit.wav”。Moss 没有拿到“Keys”上“Organ”的最后设置。\
                 Moss 没有拿到“Low”上“Bass”的最后设置。请重新打开“Song”，检查一下声音。",
            ),
            (
                "The change could not be saved and was not made: No space left on device (os error \
                 28). Check that the disk is connected and has free space. This could not be \
                 saved, because the disk refuses it: the file “Kit.wav”.",
                "更改无法保存，因此没有执行：磁盘空间不足（错误 28）。请检查磁盘是否已连接、是否有可用空间。\
                 磁盘拒绝写入，以下内容无法保存：文件“Kit.wav”。",
            ),
            (
                "The change could not be saved and was not made: No space left on device (os \
                 error 28). Check that the disk is connected and has free space. The side chain \
                 or output change will take effect after Moss saves the plug-in settings.",
                "更改无法保存，因此没有执行：磁盘空间不足（错误 28）。请检查磁盘是否已连接、是否有可用空间。\
                 侧链或输出的更改要等 Moss 保存插件设置后才会生效。",
            ),
            (
                "The project could not be saved: No space left on device (os error 28). This could \
                 not be saved, because the disk refuses it: the recording on “Bass”.",
                "项目无法保存：磁盘空间不足（错误 28）。磁盘拒绝写入，以下内容无法保存：“Bass”上的录音。",
            ),
            (
                "“Kit” gave no usable sound for 40 ms when “Keys” was rendered, so others can \
                 hear a gap there. Choose Track > Render Track for Others to try again.",
                "渲染“Keys”时，“Kit”有 40 毫秒没有给出可用的声音，所以其他人可能会听到一处空白。要\
                 再试一次，请选取“轨道 > 为其他人渲染轨道”。",
            ),
            (
                "“Kit.wav” was not imported. Unsupported or damaged audio. Re-export it as WAV or \
                 CAF. AudioToolbox reported error 1954115647.",
                "“Kit.wav”未导入。音频的格式不受支持，或者音频已损坏。请重新导出为 WAV 或 CAF。\
                 AudioToolbox 报告了错误 1954115647。",
            ),
            (
                "A file could not be sent to the others. “Kit.wav” — Check /Song.moss/files/1.caf \
                 and try again. Permission denied (os error 13)",
                "有一个文件无法发送给其他人。“Kit.wav”：请检查 /Song.moss/files/1.caf，然后再试\
                 一次。没有权限（错误 13）",
            ),
            (
                "MIDI import of “Song.mid” left out tempo events (3), key signatures (1), tracks \
                 without notes (2).",
                "导入 MIDI 文件“Song.mid”时略过了 3 个速度事件、1 个调号、2 个没有音符的轨道。",
            ),
            (
                "This could not be saved, because the disk refuses it: the file “Kit.wav”, the \
                 recording on “Bass”.",
                "磁盘拒绝写入，以下内容无法保存：文件“Kit.wav”、“Bass”上的录音。",
            ),
            (
                "Recording “Kit” is downloading (0%). Wait and try again. If it stays at 0%, ask \
                 somebody who has the file to come online.",
                "录音“Kit”正在下载（0%）。请稍等一会儿再试。如果一直是 0%，请让有这个文件的人上线。",
            ),
            (
                "“Kit”, “Bass” and “Keys” are frozen. Unfreeze them first.",
                "“Kit”、“Bass”和“Keys”已冻结。请先解冻。",
            ),
        ] {
            assert_eq!(table.say("", english), expected);
        }
    }

    #[test]
    fn only_the_languages_that_are_there_can_start() {
        assert!(start("en"));
        assert!(!start("xx"));
        assert!(LANGUAGES.iter().any(|it| it.code == "zh-Hans"));
    }

    #[test]
    fn only_a_chinese_computer_gets_chinese() {
        for computer in [
            "zh",
            "zh-Hans-CN",
            "zh-Hant-TW",
            "zh-HK",
            "zh_CN.UTF-8",
            "zh_TW.UTF-8@radical",
            "ZH-hans",
            "yue-Hant",
            "yue",
        ] {
            assert_eq!(fitting(computer, LANGUAGES), "zh-Hans", "{computer}");
        }
        for computer in [
            "en-CN", "en", "ja", "ja-JP", "zha", "zhx-CN", "de_CH", "C", "",
        ] {
            assert_eq!(fitting(computer, LANGUAGES), "en", "{computer}");
        }
    }

    #[test]
    fn the_longest_beginning_wins() {
        let file = |code, system| Language {
            code,
            system,
            ..LANGUAGES[0]
        };
        let languages = [
            file("zh-Hant", &["zh-Hant", "zh-TW", "yue"]),
            file("zh-Hans", &["zh"]),
        ];
        for (computer, code) in [
            ("zh-Hant-TW", "zh-Hant"),
            ("zh_TW.UTF-8", "zh-Hant"),
            ("yue-Hans", "zh-Hant"),
            ("zh-Hans-TW", "zh-Hans"),
            ("zh-HK", "zh-Hans"),
        ] {
            assert_eq!(fitting(computer, &languages), code, "{computer}");
        }
    }

    /// Asked of CoreText on macOS 27: which fonts it takes for Chinese with these languages.
    #[test]
    fn a_font_has_a_name_only_where_macos_mixes_them() {
        for (computer, is_mixed) in [
            (&["en"][..], false),
            (&["en-US", "zh-Hans-US"], false),
            (&["de", "vi"], false),
            (&["zh-Hans-CN", "ja"], false),
            (&["en", "yue-Hant-HK", "ja-JP"], false),
            (&["en", "zh-Hans", "ko"], false),
            (&["ja-JP"], true),
            (&["en", "ja"], true),
            (&["en", "ja", "zh-Hans"], true),
            (&["ko-KR", "zh-Hant"], true),
        ] {
            let list: Vec<_> = computer.iter().map(|it| (*it).to_owned()).collect();
            assert_eq!(mixes(&list, &LANGUAGES[0]), is_mixed, "{computer:?}");
        }
    }

    /// Here, the computer counts as English.
    #[test]
    fn a_choice_that_nobody_knows_is_none() {
        for (choice, code) in [
            (None, "en"),
            (Some("en"), "en"),
            (Some("zh-Hans"), "zh-Hans"),
            (Some("zh-hans"), "en"),
            (Some("tlh"), "en"),
            (Some(""), "en"),
        ] {
            assert_eq!(chosen(choice), code, "{choice:?}");
        }
    }

    #[test]
    fn every_language_has_a_name_for_the_setting() {
        let languages: Vec<_> = languages().collect();
        assert_eq!(languages, [("en", "English"), ("zh-Hans", "简体中文")]);
        assert_eq!(LANGUAGES[0].fonts, ["PingFang SC"]);
    }
}
