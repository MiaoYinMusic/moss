//! How the files of an export are called.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::str::FromStr;

use moss_project_model::file_name;

use super::{BounceRange, BounceSource, FileFormat, Piece, file_key};
use crate::{Session, SessionError};

/// Own text, `{name}` and `{number}`, such as “{number} {name} Night Drive”.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NameTemplate(Vec<Part>);

#[derive(Clone, Debug, PartialEq, Eq)]
enum Part {
    Text(String),
    /// Of the track or the region.
    Name,
    /// The one that stands beside the track. Buses that are not shown there come behind.
    Number,
}

impl Default for NameTemplate {
    fn default() -> Self {
        Self(vec![Part::Name])
    }
}

impl FromStr for NameTemplate {
    type Err = SessionError;

    fn from_str(text: &str) -> Result<Self, SessionError> {
        let mut rest = text.trim();
        let mut parts = Vec::new();
        while !rest.is_empty() {
            let (part, length) = if rest.starts_with("{name}") {
                (Part::Name, "{name}".len())
            } else if rest.starts_with("{number}") {
                (Part::Number, "{number}".len())
            } else {
                let length = rest.find(['{', '}']).unwrap_or(rest.len());
                (Part::Text(rest[..length].to_owned()), length)
            };
            if length == 0 {
                break;
            }
            parts.push(part);
            rest = &rest[length..];
        }
        if parts.is_empty() || !rest.is_empty() {
            // Without the braces, which mean a value where this is translated.
            return Err(SessionError::say(
                "Use only Track Number, Name and your own text.",
            ));
        }
        Ok(Self(parts))
    }
}

impl NameTemplate {
    fn fill(&self, name: &str, number: &str) -> String {
        let parts = self.0.iter().map(|part| match part {
            Part::Text(text) => text,
            Part::Name => name,
            Part::Number => number,
        });
        parts.collect()
    }
}

impl Session {
    /// What [`Session::export_named`] would call its files now. Without a folder nobody knows
    /// yet which names are taken.
    pub fn export_names(
        &self,
        source: &BounceSource,
        range: BounceRange,
        folder: Option<&Path>,
        template: &NameTemplate,
        format: FileFormat,
    ) -> Result<Vec<String>, SessionError> {
        folder.map_or(Ok(()), check_folder)?;
        let (mut pieces, _) = self.export_pieces(source, range)?;
        self.name_files(&mut pieces, folder, template, format);
        let names = pieces.iter().map(|piece| piece.output_name().to_owned());
        Ok(names.collect())
    }

    /// Gives each piece a path that no file has, and no job that waits.
    pub(super) fn name_files(
        &self,
        pieces: &mut [Piece],
        folder: Option<&Path>,
        template: &NameTemplate,
        format: FileFormat,
    ) {
        let strips = self.project().track_order();
        // As many digits as the highest number has, so that the files sort like the tracks.
        let digits = strips.len().to_string().len().max(2);
        let base_of = |piece: &Piece| {
            let place = strips.iter().position(|strip| piece.tracks[0] == strip.id);
            let place = place.map_or(0, |place| place + 1);
            safe_name(&template.fill(&piece.name, &format!("{place:0digits$}")))
        };
        let bases: Vec<_> = pieces.iter().map(base_of).collect();
        let mut used = match folder {
            Some(_) => self.sounds.reserved(),
            None => BTreeSet::new(),
        };
        let parent = folder.unwrap_or(Path::new(""));
        let names = free_names(&bases, format.extension(), |name| {
            let path = parent.join(name);
            used.insert(file_key(&path)) && (folder.is_none() || path.symlink_metadata().is_err())
        });
        for (piece, name) in pieces.iter_mut().zip(names) {
            piece.path = Some(parent.join(name));
        }
    }
}

/// Gives a number to what is called like one before. `take` says whether a name was free, and
/// from then on it is not.
fn free_names(
    bases: &[String],
    extension: &str,
    mut take: impl FnMut(&str) -> bool,
) -> Vec<String> {
    // The next number of each. All the lower ones are taken, and there can be thousands.
    let mut next = BTreeMap::new();
    let name_of = |base| {
        let next = next.entry(base).or_insert(1);
        loop {
            let name = match *next {
                1 => format!("{base}.{extension}"),
                number => format!("{base} {number}.{extension}"),
            };
            *next += 1;
            if take(&name) {
                return name;
            }
        }
    };
    bases.iter().map(name_of).collect()
}

pub(super) fn check_folder(folder: &Path) -> Result<(), SessionError> {
    match folder.is_dir() {
        true => Ok(()),
        false => Err(SessionError::say(
            "Choose an existing folder for the audio files.",
        )),
    }
}

fn safe_name(name: &str) -> String {
    let name = file_name::cleaned(name, '-').replace('\\', "-");
    let name = name.trim().trim_matches('.').trim();
    // Leave space for a sequence number and extension, also for UTF-8 names.
    let end = name.floor_char_boundary(name.len().min(230));
    if end == 0 {
        "Untitled".into()
    } else {
        name[..end].to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn many_equal_names_are_found_without_trying_all_again() {
        let mut tries = 0;
        let mut used = BTreeSet::from(["Voice 3.wav".to_owned()]);
        let bases = [vec!["Voice".to_owned(); 500], vec!["Voice 2".to_owned(); 2]].concat();
        let names = free_names(&bases, "wav", |name| {
            tries += 1;
            used.insert(name.to_owned())
        });
        assert_eq!(names[..3], ["Voice.wav", "Voice 2.wav", "Voice 4.wav"]);
        assert_eq!(
            names[499..],
            ["Voice 501.wav", "Voice 2 2.wav", "Voice 2 3.wav"]
        );
        // One for each name, and one more for each that was taken.
        assert_eq!(tries, 502 + 2);
    }

    #[test]
    fn a_template_has_only_the_parts_that_moss_knows() {
        let fill = |template: &str| -> Result<String, String> {
            let template: NameTemplate =
                template.parse().map_err(|e: SessionError| e.to_string())?;
            Ok(template.fill("Voice {name}", "07"))
        };
        for (template, expected) in [
            ("{name}", "Voice {name}"),
            (
                " {number} {name} Night Drive ",
                "07 Voice {name} Night Drive",
            ),
            ("{name}{name}-{number}", "Voice {name}Voice {name}-07"),
            ("夜 {number}", "夜 07"),
            ("Mix", "Mix"),
        ] {
            assert_eq!(fill(template).unwrap(), expected, "{template}");
        }
        for template in [
            "",
            "  ",
            "{",
            "}",
            "{Name}",
            "{name",
            "{{name}}",
            "{date} {name}",
            "{}",
        ] {
            let refused = fill(template).unwrap_err();
            assert!(refused.contains("your own text"), "{template}: {refused}");
        }
        assert_eq!(
            "{name}".parse::<NameTemplate>().unwrap(),
            Default::default()
        );
    }
}
