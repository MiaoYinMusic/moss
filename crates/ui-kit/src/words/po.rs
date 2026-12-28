//! Reads the language files, which are in the format of gettext. `build.rs` does that, so a wrong
//! file ends the build and not the start of Moss.

use std::collections::BTreeSet;

use super::plural;

/// Everybody meets these numbers, and the rules repeat after 100.
const TRIED: std::ops::RangeInclusive<u64> = 0..=1000;

pub struct File {
    /// `X-Name`: what the language calls itself.
    pub name: String,
    /// `X-System`: how the language of a computer begins that gets this one, such as `zh`.
    pub system: Vec<String>,
    /// `X-Fonts`: where macOS looks first for letters that its own font does not have.
    pub fonts: Vec<String>,
    /// The rule of `Plural-Forms`.
    pub plural: String,
    /// `X-Stop`: what ends a sentence, if it is not a full stop.
    pub stop: String,
    pub entries: Vec<Entry>,
}

pub struct Entry {
    /// Empty for most.
    pub context: String,
    pub english: String,
    /// For any other number than one. Empty if the text counts nothing.
    pub many: String,
    pub forms: Vec<String>,
}

/// What stands between two empty lines.
#[derive(Default)]
struct Block<'a> {
    line: usize,
    fields: Vec<(&'a str, String)>,
}

/// The error begins with the number of the line.
pub fn read(file: &str) -> Result<File, String> {
    let mut blocks = blocks(file)?.into_iter();
    let header = blocks.next().ok_or("1: the file is empty")?;
    let at = |line: usize| move |problem: String| format!("{line}: {problem}");
    let (mut read, forms) = read_header(header.fields).map_err(at(header.line))?;
    for block in blocks {
        let entry = read_entry(block.fields, forms).map_err(at(block.line))?;
        if let Some(last) = read.entries.last() {
            check_order(last, &entry).map_err(at(block.line))?;
        }
        read.entries.push(entry);
    }
    Ok(read)
}

fn blocks(file: &str) -> Result<Vec<Block<'_>>, String> {
    let mut blocks = vec![Block::default()];
    for (line, text) in (1..).zip(file.lines()) {
        let text = text.trim();
        let block = blocks.last_mut().expect("there is always one");
        if text.is_empty() {
            if !block.fields.is_empty() {
                blocks.push(Block::default());
            }
            continue;
        }
        if text.starts_with("#,") && text.contains("fuzzy") {
            return Err(format!(
                "{line}: a fuzzy translation is a guess. Check it and take the mark away"
            ));
        }
        if text.starts_with('#') {
            continue;
        }
        let (field, quoted) = text.split_at(text.find('"').unwrap_or(text.len()));
        let value = unquoted(quoted)
            .ok_or_else(|| format!("{line}: this is not a field with a text in quotes"))?;
        match (field.trim(), block.fields.last_mut()) {
            ("", Some((_, last))) => last.push_str(&value),
            ("", None) => return Err(format!("{line}: this text belongs to no field")),
            (field, last) => {
                if last.is_none() {
                    block.line = line;
                }
                block.fields.push((field, value));
            }
        }
    }
    blocks.retain(|block| !block.fields.is_empty());
    Ok(blocks)
}

fn unquoted(quoted: &str) -> Option<String> {
    let mut rest = quoted.strip_prefix('"')?.strip_suffix('"')?.chars();
    let mut text = String::new();
    while let Some(c) = rest.next() {
        text.push(match c {
            '"' => return None,
            '\\' => match rest.next()? {
                'n' => '\n',
                't' => '\t',
                c @ ('"' | '\\') => c,
                _ => return None,
            },
            c => c,
        });
    }
    Some(text)
}

/// Also returns how many forms a text that counts has.
fn read_header(fields: Vec<(&str, String)>) -> Result<(File, u64), String> {
    let [("msgid", english), ("msgstr", header)] = &fields[..] else {
        return Err("the file begins with a header, which has an empty msgid".into());
    };
    if !english.is_empty() {
        return Err("the header with its empty msgid is missing".into());
    }
    let find = |name: &str| {
        let mut lines = header.lines().filter_map(|line| line.split_once(':'));
        lines.find_map(|(it, value)| (it == name).then_some(value.trim()))
    };
    let rule = find("Plural-Forms").ok_or("the header has no Plural-Forms")?;
    let (forms, plural) = (rule.trim_end_matches(';').split_once(';'))
        .and_then(|(forms, plural)| {
            let forms = forms.trim().strip_prefix("nplurals=")?.trim().parse();
            Some((forms.ok()?, plural.trim().strip_prefix("plural=")?))
        })
        .ok_or("Plural-Forms is not “nplurals=…; plural=…;”")?;
    for n in TRIED {
        let form = plural::form(plural, n).map_err(|why| format!("the plural rule: {why}"))?;
        if form >= forms {
            return Err(format!(
                "the plural rule gives {n} the form {form}, but there are {forms}, from 0"
            ));
        }
    }
    let name = find("X-Name").filter(|name| !name.is_empty());
    let system = find("X-System").unwrap_or_default().split(' ');
    let system: Vec<_> = system.map(str::to_owned).collect();
    let is_tag = |it: &String| {
        let mut parts = it.split('-');
        parts.all(|it| !it.is_empty() && it.chars().all(|c| c.is_ascii_alphanumeric()))
    };
    if !system.iter().all(is_tag) {
        return Err("X-System does not name languages as computers do, such as “zh yue”".into());
    }
    let fonts = find("X-Fonts").map(|fonts| fonts.split(',').map(|it| it.trim().to_owned()));
    let fonts: Vec<_> = fonts.into_iter().flatten().collect();
    if fonts.contains(&String::new()) {
        return Err("X-Fonts is not a list of fonts with commas".into());
    }
    let file = File {
        name: name.ok_or("the header has no X-Name")?.into(),
        system,
        fonts,
        plural: plural.into(),
        stop: find("X-Stop").unwrap_or(".").into(),
        entries: Vec::new(),
    };
    Ok((file, forms))
}

fn read_entry(fields: Vec<(&str, String)>, forms: u64) -> Result<Entry, String> {
    let mut fields = fields.into_iter().peekable();
    let mut take = |name: &str| Some(fields.next_if(|field| field.0 == name)?.1);
    let context = take("msgctxt").unwrap_or_default();
    let english = take("msgid").unwrap_or_default();
    if english.is_empty() {
        return Err("msgid is missing or empty".into());
    }
    let many = take("msgid_plural").unwrap_or_default();
    let names = match many.is_empty() {
        true => vec!["msgstr".to_owned()],
        false => (0..forms).map(|form| format!("msgstr[{form}]")).collect(),
    };
    let forms = names.iter().map(|name| {
        let form = take(name).filter(|form| !form.is_empty());
        form.ok_or_else(|| format!("{name} of {english:?} is missing or empty"))
    });
    let forms = forms.collect::<Result<Vec<_>, _>>()?;
    if let Some((field, _)) = fields.next() {
        return Err(format!("{field} does not belong to {english:?} here"));
    }
    let entry = Entry {
        context,
        english,
        many,
        forms,
    };
    check_values(&entry)?;
    Ok(entry)
}

/// A translation has the values of the English text. One of several forms may leave out the
/// number, such as the one for a single file.
fn check_values(entry: &Entry) -> Result<(), String> {
    let mut wanted = values(&entry.english)?;
    wanted.extend(values(&entry.many)?);
    if let Some(value) = wanted.iter().find(|value| value.contains(':')) {
        return Err(format!(
            "{{{value}}}: only a translation has a value with a colon"
        ));
    }
    for form in &entry.forms {
        // `{what:dative}` is the value `what`.
        let values = values(form)?.into_iter();
        let there: BTreeSet<_> = values
            .map(|it| it.split_once(':').map_or(it, |(name, _)| name))
            .collect();
        if let Some(value) = there.difference(&wanted).next() {
            return Err(format!("{:?} has no value {{{value}}}", entry.english));
        }
        let mut missing = wanted.difference(&there);
        if let Some(value) = missing.find(|value| entry.forms.len() == 1 || **value != "n") {
            return Err(format!("{form:?} has lost the value {{{value}}}"));
        }
    }
    Ok(())
}

/// What stands in braces.
fn values(text: &str) -> Result<BTreeSet<&str>, String> {
    let is_name = |name: &str| {
        let mut parts = name.split(':');
        parts.all(|it| !it.is_empty() && it.chars().all(|c| c.is_alphanumeric() || c == '_'))
    };
    let mut pieces = text.split('{');
    let before = pieces.next().unwrap_or_default();
    let mut values = BTreeSet::new();
    let mut rests = vec![before];
    for piece in pieces {
        match piece.split_once('}') {
            Some((name, rest)) if is_name(name) => {
                values.insert(name);
                rests.push(rest);
            }
            _ => return Err(format!("{text:?} has a brace without a name and its end")),
        }
    }
    match rests.iter().any(|rest| rest.contains('}')) {
        true => Err(format!("{text:?} has a brace without its beginning")),
        false => Ok(values),
    }
}

/// As `msgcat --sort-output` does it, so that everybody adds a text at the same place.
fn check_order(last: &Entry, entry: &Entry) -> Result<(), String> {
    let key = |it: &Entry| (it.english.clone(), it.context.clone());
    match key(last).cmp(&key(entry)) {
        std::cmp::Ordering::Less => Ok(()),
        std::cmp::Ordering::Equal => Err(format!("{:?} is there twice", entry.english)),
        std::cmp::Ordering::Greater => Err(format!(
            "{:?} must stand before {:?}, as the texts are sorted",
            entry.english, last.english
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What every file has.
    const NAMED: &str = "X-Name: Deutsch\\nX-System: de gsw-CH\\n";
    const HEADER: &str = "msgid \"\"\nmsgstr \"X-Name: Deutsch\\nX-System: de gsw-CH\\n\"\n\
        \"X-Stop: 。\\nX-Fonts: A B, C\\n\"\n\
        \"Plural-Forms: nplurals=2; plural=n>1;\\n\"\n\n";

    fn problem(entries: &str) -> String {
        match read(&format!("{HEADER}{entries}")) {
            Ok(_) => panic!("this was read: {entries}"),
            Err(problem) => problem,
        }
    }

    #[test]
    fn a_file_is_read_with_all_that_it_says() {
        let file = read(&format!(
            "{HEADER}# A note.\n#: src/a.rs:3\nmsgctxt \"key\"\nmsgid \"\"\n\"One \\\"two\\\"\\n\"\n\
             \"three\"\nmsgstr \"1 \\\\ 2\"\n\n\n\
             msgid \"{{n}} file\"\nmsgid_plural \"{{n}} files of {{name}}\"\n\
             msgstr[0] \"un {{name}}\"\nmsgstr[1] \"{{name:genitive}} {{n}}\"\n"
        ));
        let file = file.unwrap();
        assert_eq!((&*file.plural, &*file.stop), ("n>1", "。"));
        assert_eq!(file.name, "Deutsch");
        assert_eq!(
            (file.system, file.fonts),
            (
                vec!["de".into(), "gsw-CH".into()],
                vec!["A B".into(), "C".into()]
            )
        );
        let [first, second] = &file.entries[..] else {
            panic!("two texts")
        };
        assert_eq!(
            (&*first.context, &*first.english, &*first.many),
            ("key", "One \"two\"\nthree", "")
        );
        assert_eq!(first.forms, ["1 \\ 2"]);
        assert_eq!(second.many, "{n} files of {name}");
        assert_eq!(second.forms, ["un {name}", "{name:genitive} {n}"]);
    }

    #[test]
    fn a_wrong_entry_is_named_with_its_line() {
        for (entries, expected) in [
            (
                "msgid \"A\n",
                "6: this is not a field with a text in quotes",
            ),
            ("msgid \"A\\q\"\n", "6: this is not a field with"),
            ("msgid \"A\\\"\n", "6: this is not a field with"),
            ("Save = Speichern\n", "6: this is not a field with"),
            ("\"A\"\n", "6: this text belongs to no field"),
            ("msgstr \"a\"\n", "6: msgid is missing or empty"),
            ("msgid \"A\"\n", "6: msgstr of \"A\" is missing or empty"),
            (
                "msgid \"A\"\nmsgstr \"\"\n",
                "6: msgstr of \"A\" is missing",
            ),
            (
                "msgid \"A\"\nmsgstr \"a\"\nmsgid \"B\"\nmsgstr \"b\"\n",
                "6: msgid does not belong to \"A\" here",
            ),
            (
                "msgid \"{n} A\"\nmsgid_plural \"{n} As\"\nmsgstr[0] \"{n} a\"\n",
                "6: msgstr[1] of \"{n} A\" is missing",
            ),
            (
                "#, fuzzy\nmsgid \"A\"\nmsgstr \"a\"\n",
                "6: a fuzzy translation is a guess",
            ),
        ] {
            let problem = problem(entries);
            assert!(problem.starts_with(expected), "{entries}\n{problem}");
        }
    }

    #[test]
    fn the_texts_are_sorted_and_there_once() {
        let entries = |texts: &[(&str, &str)]| -> String {
            let entry = |(context, text): &(&str, &str)| match *context {
                "" => format!("msgid {text:?}\nmsgstr \"x\"\n\n"),
                context => format!("msgctxt {context:?}\nmsgid {text:?}\nmsgstr \"x\"\n\n"),
            };
            texts.iter().map(entry).collect()
        };
        let sorted = entries(&[("", "A"), ("", "Key"), ("song", "Key"), ("", "a")]);
        assert_eq!(
            read(&(HEADER.to_owned() + &sorted)).unwrap().entries.len(),
            4
        );
        assert_eq!(
            problem(&entries(&[("", "B"), ("", "A")])),
            "9: \"A\" must stand before \"B\", as the texts are sorted"
        );
        let twice = entries(&[("x", "A"), ("x", "A")]);
        assert_eq!(problem(&twice), "10: \"A\" is there twice");
    }

    #[test]
    fn a_translation_has_the_values_of_the_english_text() {
        let entry = |english: &str, translation: &str| {
            format!("msgid {english:?}\nmsgstr {translation:?}\n")
        };
        for (english, translation, expected) in [
            ("{name} is on", "an", "6: \"an\" has lost the value {name}"),
            (
                "{name} is on",
                "{nmae} an",
                "6: \"{name} is on\" has no value {nmae}",
            ),
            ("Moss", "{name}", "6: \"Moss\" has no value {name}"),
            ("{} dB", "{} dB", "6: \"{} dB\" has a brace without a name"),
            ("A {b", "a", "6: \"A {b\" has a brace without a name"),
            ("A b}", "a", "6: \"A b}\" has a brace without its beginning"),
            ("{db:1}", "{db}", "6: {db:1}: only a translation"),
        ] {
            let problem = problem(&entry(english, translation));
            assert!(problem.starts_with(expected), "{problem}");
        }
    }

    /// Otherwise “one file” would stand for three.
    #[test]
    fn the_only_form_of_a_text_that_counts_says_the_number() {
        let file = |form: &str, many: &str| {
            let rule = "Plural-Forms: nplurals=1; plural=0;\\n";
            let entry = format!("msgid \"A file\"\nmsgid_plural {many:?}\nmsgstr[0] {form:?}\n");
            read(&format!("msgid \"\"\nmsgstr \"{NAMED}{rule}\"\n\n{entry}")).err()
        };
        assert_eq!(file("{n} 个文件", "{n} files"), None);
        assert_eq!(file("文件", "Files"), None);
        assert_eq!(
            file("一个文件", "{n} files").as_deref(),
            Some("4: \"一个文件\" has lost the value {n}")
        );
    }

    #[test]
    fn a_wrong_header_is_not_taken() {
        let header = |rule: &str| format!("msgid \"\"\nmsgstr \"{rule}\\n\"\n");
        for (file, expected) in [
            ("", "1: the file is empty"),
            (
                "msgid \"A\"\nmsgstr \"a\"\n",
                "1: the header with its empty",
            ),
            (&header("X-Stop: ."), "1: the header has no Plural-Forms"),
            (&header("Plural-Forms: French"), "1: Plural-Forms is not"),
            (
                &header("Plural-Forms: nplurals=2; plural=one;"),
                "1: the plural rule: a number or n is missing before \"one\"",
            ),
            (
                &header("Plural-Forms: nplurals=2; plural=n>1 ? 2 : 0;"),
                "1: the plural rule gives 2 the form 2, but there are 2, from 0",
            ),
            (
                &header("Plural-Forms: nplurals=1; plural=0;\\nX-System: de"),
                "1: the header has no X-Name",
            ),
            (
                &header("Plural-Forms: nplurals=1; plural=0;\\nX-Name: Deutsch"),
                "1: X-System does not name",
            ),
            (
                &header("Plural-Forms: nplurals=1; plural=0;\\nX-Name: A\\nX-System: de, at"),
                "1: X-System does not name",
            ),
            (
                &header(&format!(
                    "{NAMED}Plural-Forms: nplurals=1; plural=0;\\nX-Fonts: A,"
                )),
                "1: X-Fonts is not a list",
            ),
        ] {
            let problem = read(file).err().expect(expected);
            assert!(problem.starts_with(expected), "{problem}");
        }
    }
}
