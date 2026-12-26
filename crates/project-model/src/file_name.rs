//! People give names to songs, templates and exports, and these become names of files. Windows
//! forbids more of them than macOS and Linux. The title inside a shared song stays as it is.

const ON_WINDOWS: bool = cfg!(windows);

/// Why nothing on this computer can have this name, as a sentence that says what to do.
pub fn problem(name: &str) -> Option<&'static str> {
    problem_on(ON_WINDOWS, name)
}

/// The same name with a character of your choice for each one that is not allowed. Can be empty.
pub fn cleaned(name: &str, instead: char) -> String {
    cleaned_on(ON_WINDOWS, name, instead)
}

/// The Finder shows a colon as a slash.
fn is_allowed(windows: bool, c: char) -> bool {
    let forbidden: &[char] = match windows {
        true => &['/', ':', '\\', '*', '?', '"', '<', '>', '|'],
        false => &['/', ':'],
    };
    !c.is_control() && !forbidden.contains(&c)
}

/// "CON" is the console on Windows, also in every folder and with any ending.
fn is_device(windows: bool, name: &str) -> bool {
    let name = name.split('.').next().unwrap_or_default().trim_end();
    let name = name.to_ascii_uppercase();
    let numbered = |kind| {
        let number = name.strip_prefix(kind).unwrap_or_default();
        number.chars().count() == 1 && number.contains(|c| "123456789¹²³".contains(c))
    };
    windows
        && (["CON", "PRN", "AUX", "NUL"].contains(&name.as_str())
            || ["COM", "LPT"].into_iter().any(numbered))
}

fn problem_on(windows: bool, name: &str) -> Option<&'static str> {
    if name.contains(|c| !is_allowed(windows, c)) {
        return Some(match windows {
            true => "Enter a name without a slash, a colon or one of these: \\ * ? \" < > |",
            false => "Enter a name without a slash or colon.",
        });
    }
    is_device(windows, name).then_some("Windows keeps this name for itself. Enter another one.")
}

fn cleaned_on(windows: bool, name: &str, instead: char) -> String {
    let clean = name.replace(|c| !is_allowed(windows, c), &instead.to_string());
    // Whoever asks also takes away the dots and spaces at the edges.
    match is_device(windows, clean.trim_start_matches([' ', '.'])) {
        true => format!("_{}", clean.trim_start()),
        false => clean,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_forbids_more_than_the_others() {
        for (name, on_windows, elsewhere) in [
            ("Night Drive", true, true),
            ("Ünïcödé 夜 🎹", true, true),
            ("What.If", true, true),
            ("a/b", false, false),
            ("a:b", false, false),
            ("a\nb", false, false),
            ("What?", false, true),
            ("\"Quoted\"", false, true),
            ("1 < 2 | 3 > 2 * 1", false, true),
            ("back\\slash", false, true),
            ("CON", false, true),
            ("nul.moss", false, true),
            ("Com1", false, true),
            ("lpt³", false, true),
            ("COM0", true, true),
            ("Com12", true, true),
            ("Concert", true, true),
            ("My CON", true, true),
        ] {
            assert_eq!(problem_on(true, name).is_none(), on_windows, "{name}");
            assert_eq!(problem_on(false, name).is_none(), elsewhere, "{name}");
        }
    }

    #[test]
    fn a_cleaned_name_is_allowed() {
        for name in [
            "What?", "a/b:c", " CON", ".CON", ". nul.", "aux.wav", "Com1", "a\tb", "Rock", "",
        ] {
            for windows in [true, false] {
                let clean = cleaned_on(windows, name, '-');
                for clean in [&clean[..], clean.trim_matches([' ', '.'])] {
                    assert_eq!(problem_on(windows, clean), None, "{name} -> {clean}");
                }
            }
        }
        assert_eq!(cleaned_on(true, "What? 1/2", '-'), "What- 1-2");
        assert_eq!(cleaned_on(false, "What? 1/2", '-'), "What? 1-2");
        assert_eq!(cleaned_on(true, "Con", ' '), "_Con");
    }
}
