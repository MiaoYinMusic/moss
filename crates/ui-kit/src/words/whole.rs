//! Fills in every message of a language and asks for it by its English, as the window does with
//! what comes from below. One that finds another message, or keeps English in a value, is half
//! translated.

use super::tests::table;
use super::*;

/// Nobody translates them. Each is another one, so that two in each other's place are seen.
const NAMES: [&str; 8] = ["Xa1", "Xb2", "Xc3", "Xd4", "Xe5", "Xf6", "Xg7", "Xh8"];

/// A text with its values, in English and in the other language.
#[derive(Clone, Debug)]
struct Filled {
    english: String,
    said: String,
}

impl Filled {
    fn name(name: &str) -> Self {
        Self {
            english: name.to_owned(),
            said: name.to_owned(),
        }
    }

    /// What `SessionError` and a place in the middle of another text make of it.
    fn with_stop(&self, stop: &str) -> Self {
        Self {
            english: with_first(&self.english, |c| c.to_uppercase().collect()) + ".",
            said: with_first(&self.said, |c| c.to_uppercase().collect()) + stop,
        }
    }

    fn without_stop(&self, stop: &str) -> Option<Self> {
        Some(Self {
            english: self.english.strip_suffix('.')?.to_owned(),
            said: self.said.strip_suffix(stop)?.to_owned(),
        })
    }

    /// For a place with another sentence behind it.
    fn as_sentence(&self, stop: &str) -> Self {
        match self.english.ends_with(['.', '!', '?', '…', ')']) {
            true => self.clone(),
            false => Self {
                english: self.english.clone() + ".",
                said: self.said.clone() + stop,
            },
        }
    }

    /// Two messages in a row.
    fn and(&self, next: &Self, stop: &str) -> Self {
        let is_wide = stop != "." && !self.said.ends_with(|c: char| c.is_ascii());
        let space = if is_wide { "" } else { " " };
        Self {
            english: format!("{} {}", self.english, next.english),
            said: format!("{}{space}{}", self.said, next.said),
        }
    }

    fn is_sentence(&self) -> bool {
        self.english.ends_with(['.', '!', '?']) && self.english.contains(' ')
    }
}

/// The names of the values and what stands behind each.
fn fields(text: &str) -> impl Iterator<Item = (&str, &str)> {
    let mut pieces = text.split(['{', '}']).skip(1);
    std::iter::from_fn(move || pieces.next().zip(pieces.next()))
}

fn has_text(entry: &Entry) -> bool {
    fields(entry.english).any(|(name, _)| TEXTS.contains(&name))
}

/// The entry for one, for two and for many, put together without the table. `value` gets the name
/// of a value and what stands behind it.
fn fill(
    language: &Language,
    entry: &'static Entry,
    mut value: impl FnMut(&str, &str) -> Filled,
) -> Vec<Filled> {
    let texts = [(entry.english, 1), (entry.many, 2), (entry.many, 5)].into_iter();
    let texts = texts.filter(|(text, _)| !text.is_empty());
    let mut fill = |(text, n): (&'static str, u64)| {
        let mut english = text[..text.find('{').unwrap_or(text.len())].to_owned();
        let mut values = HashMap::from([("n", Filled::name(&n.to_string()))]);
        for (name, after) in fields(text) {
            // The same one can stand there twice.
            let value = values.entry(name).or_insert_with(|| value(name, after));
            if TEXTS.contains(&name) && after.starts_with('.') {
                *value = value.without_stop(language.stop).unwrap_or(value.clone());
            }
            let next = after.strip_prefix(' ').and_then(|it| it.chars().next());
            if TEXTS.contains(&name) && next.is_some_and(char::is_uppercase) {
                *value = value.as_sentence(language.stop);
            }
            english = english + &value.english + after;
        }
        let form = plural::form(language.plural, n).unwrap() as usize;
        let form = entry.forms[form.min(entry.forms.len() - 1)];
        let mut said = form[..form.find('{').unwrap_or(form.len())].to_owned();
        for (field, after) in fields(form) {
            let (name, case) = field.split_once(':').unwrap_or((field, field));
            let value = &values[name];
            let in_case = (language.entries.iter())
                .find(|it| case != name && (it.context, it.english) == (case, &value.english));
            let value = in_case.map_or(value.said.as_str(), |it| it.forms[0]);
            let value = language.quoted(name, value.to_owned(), &said);
            add(&mut said, &value);
            add(&mut said, after);
        }
        Filled { english, said }
    };
    texts.map(&mut fill).collect()
}

fn mistakes(table: &Table) -> Vec<String> {
    let language = &table.language;
    let mut found = Vec::new();
    for entry in (language.entries.iter()).filter(|it| TEXTS.contains(&it.context)) {
        // It can also come alone, or behind another one.
        let is_whole = entry.english.ends_with('.');
        let twin = table.find("", entry.english);
        if is_whole || twin.is_some_and(|it| it.forms == entry.forms) {
            let Entry {
                context, english, ..
            } = entry;
            found.push(format!("{english:?} needs no context {context:?}"));
        }
    }
    let mut expect = |context: &str, it: &Filled| {
        let said = table.say(context, &it.english);
        if said != it.said {
            found.push(format!(
                "{:?} gives {said:?}, not {:?}",
                it.english, it.said
            ));
        }
    };

    // What can stand for a value whose name is a context, such as `{who}`.
    let mut words: HashMap<&str, Vec<Filled>> = HashMap::new();
    for entry in language.entries.iter().filter(|it| !has_text(it)) {
        let mut names = NAMES.iter();
        let filled = fill(language, entry, |name, _| {
            let words = language.entries.iter().filter(|it| it.context == name);
            // Nothing but an entry can stand for some, even if it has names itself.
            let most = usize::from(CLOSED.contains(&name));
            let mut simple = (0..=most)
                .flat_map(|n| (words.clone()).filter(move |it| fields(it.english).count() == n));
            match simple.next() {
                Some(word) => fill(language, word, |_, _| Filled::name("Xz0")).swap_remove(0),
                None => Filled::name(names.next().unwrap()),
            }
        });
        words.entry(entry.context).or_default().extend(filled);
    }
    words.remove("");

    let mut value = {
        let words = words.clone();
        let mut asked = 0;
        move |name: &str, after: &str| {
            asked += 1;
            // Nobody can tell where a value ends if it holds the words behind it. Moss does not say
            // “moved what was played into it into Xa1”: only a track goes into a stack.
            let has_words = after.contains(char::is_alphabetic);
            let is_clear = |it: &&Filled| !(has_words && it.english.contains(after));
            let words = words.get(name).into_iter().flatten().filter(is_clear);
            match words.clone().count() {
                0 => Filled::name(NAMES[asked % NAMES.len()]),
                count => words.clone().nth(asked % count).unwrap().clone(),
            }
        }
    };
    // `say` looks for no text with fewer letters.
    let is_message = |entry: &&'static Entry| {
        let is_exact = fields(entry.english).next().is_none();
        let is_text = entry.context.is_empty() || TEXTS.contains(&entry.context);
        is_text && (is_exact || Pattern::new(entry, entry.english, 1).is_some())
    };
    let entries = language.entries.iter().filter(is_message);
    let entries = entries.filter(|it| it.context.is_empty() && !has_text(it));
    let messages = entries.flat_map(|it| {
        let begins_with_value = [it.english, it.many].iter().any(|it| it.starts_with('{'));
        let filled = fill(language, it, &mut value).into_iter();
        filled.map(move |it| (it, begins_with_value))
    });
    let messages: Vec<_> = messages.collect();
    for (message, _) in &messages {
        expect("", message);
        if !message.english.ends_with(['.', '!', '?', '…']) {
            expect("", &message.with_stop(language.stop));
        }
    }
    let sentences: Vec<_> = messages
        .iter()
        .map(|(it, _)| it)
        .filter(|it| it.is_sentence())
        .collect();
    for two in sentences.windows(2) {
        expect("", &two[0].and(two[1], language.stop));
    }

    // Each of them once as a value, and each text with such a value at least once.
    for text in TEXTS {
        let own = words.get(text).cloned().unwrap_or_default();
        for word in &own {
            expect(text, word);
        }
        let around = language.entries.iter().filter(is_message);
        let around = around.filter(|it| fields(it.english).any(|(name, _)| name == text));
        let around: Vec<_> = around.collect();
        if around.is_empty() {
            continue;
        }
        // A label is never a whole message, and begins with a verb.
        let others = (messages.iter())
            .filter(|(it, begins_with_value)| {
                let is_whole = it.english.contains(['.', '!', '?', ':']);
                text != LABEL || !is_whole && !begins_with_value
            })
            .map(|(it, _)| it)
            .filter(|it| own.iter().all(|own| own.english != it.english));
        for (at, message) in own.iter().chain(others).enumerate() {
            let entry = around[at % around.len()];
            let filled = fill(language, entry, |name, after| match name {
                name if name == text => message.clone(),
                name => value(name, after),
            });
            // Two words can make another text, such as “Undo History”.
            for filled in filled {
                if table.find(entry.context, &filled.english).is_none() {
                    expect(entry.context, &filled);
                }
            }
        }
    }
    found
}

#[test]
fn every_message_is_found_again_with_its_values() {
    for language in LANGUAGES {
        let found = mistakes(&Table::new(*language));
        assert!(found.is_empty(), "{}:\n{}", language.code, found.join("\n"));
    }
}

#[test]
fn crossed_edit_counts_are_translated_with_the_notice() {
    let language = LANGUAGES.iter().find(|it| it.code == "zh-Hans").unwrap();
    let table = Table::new(*language);
    for (english, chinese) in [
        (
            "In the alternative “Slow”: They do not fit together, so yours was taken back. \
             Look at the song as it is now, and repeat what is still missing. Repeated 2 times.",
            "在备选“Slow”中：两者无法合在一起，所以你的编辑已收回。\
             请看看现在的歌曲，把还缺少的部分重做一遍。共发生 2 次。",
        ),
        (
            "This has happened to 14 of your edits in all. Look at Undo History.",
            "你的编辑共有 14 项遇到了这种情况。请查看“撤销历史记录”。",
        ),
    ] {
        assert_eq!(table.say("", english), chinese);
    }
}

#[test]
fn a_message_that_is_half_translated_is_seen() {
    const RIGHT: &str = r#"msgid "A file is on its way."
msgid_plural "{n} files are on their way."
msgstr[0] "还有 {n} 个文件正在传输。"

msgctxt "why"
msgid "Timed out"
msgstr "超时"

msgctxt "label"
msgid "Undo {label}"
msgstr "撤销“{label}”"

msgctxt "to"
msgid "somebody else"
msgstr "别人"

msgctxt "who"
msgid "somebody else"
msgstr "其他人"

msgid "the file {name} is gone"
msgstr "文件“{name}”不见了"

msgid "{who} did not send {name} to {other}: {why}"
msgstr "{who} 没有把 {name} 传给 {other}：{why}"

msgid "{who} waits: {why}"
msgstr "正在等待{who:to}：{why}"
"#;
    let found = |more: &str| {
        let mut entries: Vec<_> = RIGHT.trim_end().split("\n\n").chain([more]).collect();
        entries.sort_by_key(|it| (it.lines().find(|line| line.starts_with("msgid")), *it));
        mistakes(&table(&entries.join("\n\n"))).join("\n")
    };
    assert_eq!(found(""), "");
    let twin = found("msgid \"the file {path} is gone\"\nmsgstr \"{path} 没有了\"");
    // Alone, as a whole sentence, and as a label and a reason.
    assert_eq!(twin.lines().count(), 4, "{twin}");
    let alone = found("msgctxt \"why\"\nmsgid \"It stopped.\"\nmsgstr \"它停了。\"");
    assert_eq!(alone, r#""It stopped." needs no context "why""#);
}
