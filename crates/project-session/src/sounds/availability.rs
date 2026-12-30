//! Files that a region needs and that are not here: before a render, and for whoever
//! asks why something is silent.

use std::collections::BTreeMap;
use std::ops::Range;

use moss_project_model::{
    Automated, Clip, Editor, FileHash, Project, TakeId, Ticks, TrackKind, ZoneId,
};

use super::{FileState, Sounds};
use crate::playback_plan::{Material, RegionSound, awaited, region_sound};
use crate::sharing::Sharing;
use crate::{Instrument, Session, SessionError};

/// Nobody knows whether those who are online have the file.
const IF_NOTHING_COMES: &str = "If it stays at 0%, ask somebody who has the file to come online.";

#[derive(Debug)]
pub struct UnavailableAudio {
    pub file: FileHash,
    pub name: String,
    /// “recording”, “sample”, or “plug-in sound” for what the owner of a plug-in has
    /// rendered.
    pub kind: &'static str,
    pub state: FileState,
}

impl FileState {
    pub fn percent(self) -> Option<u8> {
        match self {
            FileState::Downloading(f) | FileState::Loading(f) => Some((100. * f).round() as u8),
            _ => None,
        }
    }

    pub fn state_name(self) -> &'static str {
        match self {
            FileState::Downloading(_) => "downloading",
            FileState::OnDisk | FileState::Loading(_) => "loading",
            FileState::Damaged => "damaged",
            FileState::Unsupported(_) => "unsupported",
            FileState::Missing => "missing",
            FileState::Ready => "ready",
        }
    }
}

impl UnavailableAudio {
    /// With the name that the musician knows. `zone` is that of a sample.
    pub fn new(
        editor: &Editor,
        clip: &Clip,
        file: FileHash,
        zone: Option<ZoneId>,
        state: FileState,
    ) -> Self {
        let p = editor.project();
        let take = p.takes_of(clip).and_then(|folder| {
            let mut takes = folder.takes.iter();
            takes.find(|t| p.recording(t.source).is_some_and(|r| r.file == file))
        });
        let name = zone
            .and_then(|id| editor.zone_name(id))
            .or_else(|| editor.recording_file_name(take.map_or(clip.source, |t| t.source)))
            .or_else(|| take.map(|t| t.name.as_str()))
            .or_else(|| (!clip.name.trim().is_empty()).then_some(clip.name.as_str()))
            .or_else(|| p.track(clip.track).map(|t| t.name.as_str()))
            .unwrap_or("Untitled");
        let kind = match (zone, clip.kind) {
            (Some(_), _) => "sample",
            (None, TrackKind::Instrument) => "plug-in sound",
            (None, _) => "recording",
        };
        Self {
            file,
            name: name.to_owned(),
            kind,
            state,
        }
    }

    pub fn percent(&self) -> Option<u8> {
        self.state.percent()
    }

    pub fn state_name(&self) -> &'static str {
        self.state.state_name()
    }

    pub fn message_with_total(&self, count: usize) -> String {
        let mut text = self.message();
        if count > 1 {
            text.push_str(&format!(" {count} files are affected, see read check."));
        }
        text
    }

    /// What is wrong, and what to do about it.
    pub fn message(&self) -> String {
        let (first, rest) = self.kind.split_at(1);
        let what = format!("{}{rest} “{}”", first.to_uppercase(), self.name);
        let percent = self.percent().unwrap_or_default();
        match self.state {
            FileState::Downloading(done) => {
                let text = format!("{what} is downloading ({percent}%). Wait and try again.");
                match done {
                    0. => format!("{text} {IF_NOTHING_COMES}"),
                    _ => text,
                }
            }
            FileState::OnDisk | FileState::Loading(_) => {
                format!("{what} is loading ({percent}%). Wait and try again.")
            }
            FileState::Damaged => format!("{what} is damaged. Restore it from a good copy."),
            FileState::Unsupported(reason) => format!("“{}” is silent. {reason}", self.name),
            FileState::Missing => format!(
                "{what} is missing here, and nobody online can send it now. Ask somebody who has the file to come online together with this {computer}, or put the file back.",
                computer = crate::computer!()
            ),
            FileState::Ready => {
                format!("{what} could not be played. Check the region and try again.")
            }
        }
    }
}

impl Session {
    /// What is silent in a part of the song because its file is not here.
    pub fn unavailable_audio(&self, clip: &Clip, range: Range<Ticks>) -> Vec<UnavailableAudio> {
        if self.planner.behind(clip).is_some_and(|b| b.is_printed) {
            return Vec::new();
        }
        unavailable(self.project(), &self.sounds, clip, range)
            .into_iter()
            .map(|(file, zone)| {
                (self.sounds).describe(&self.sharing, self.editor(), clip, file, zone)
            })
            .collect()
    }
}

impl Sounds {
    pub fn check_take(
        &self,
        project: &Project,
        clip: &Clip,
        take: TakeId,
    ) -> Result<(), SessionError> {
        let Some(take) = project.takes_of(clip).and_then(|f| f.take(take)) else {
            return Err(SessionError::say("This take is gone. Choose another take."));
        };
        let name = &take.name;
        match region_sound(project, self, clip, None) {
            RegionSound::NoSound => {
                return Err(SessionError::say(concat!(
                    "Nothing on this ",
                    crate::computer!(),
                    " can play this take."
                )));
            }
            RegionSound::UpToDate if clip.kind == TrackKind::Audio => return Ok(()),
            _ => {}
        }
        for file in unavailable(project, self, clip, clip.start..clip.repeats_until).keys() {
            match self.file_state(*file) {
                FileState::Ready | FileState::OnDisk | FileState::Loading(_) => continue,
                FileState::Missing | FileState::Downloading(_) => {
                    return Err(SessionError::say(format!(
                        "“{name}” is not on this {computer} yet. Try again when its file has arrived.",
                        computer = crate::computer!()
                    )));
                }
                FileState::Damaged => {
                    return Err(SessionError::say(format!(
                        "The file for “{name}” is damaged. Restore it from a good copy."
                    )));
                }
                FileState::Unsupported(reason) => {
                    return Err(SessionError::say(format!("“{name}” is silent. {reason}")));
                }
            }
        }
        Ok(())
    }

    pub(super) fn with_progress(&self, sharing: &Sharing, file: FileHash) -> FileState {
        match self.file_state(file) {
            FileState::Missing => {
                let is_missed = self.files.missing().any(|missing| missing == file);
                sharing.progress(file, is_missed).unwrap_or_default()
            }
            other => other,
        }
    }

    pub(super) fn describe(
        &self,
        sharing: &Sharing,
        editor: &Editor,
        clip: &Clip,
        file: FileHash,
        zone: Option<ZoneId>,
    ) -> UnavailableAudio {
        UnavailableAudio::new(editor, clip, file, zone, self.with_progress(sharing, file))
    }
}

/// For a region without a print, which already has its samples in it. Of a Sampler
/// that plays here, only the zones that its notes strike count, after MIDI effects.
pub(super) fn unavailable(
    p: &Project,
    sounds: &impl Material,
    clip: &Clip,
    range: Range<Ticks>,
) -> BTreeMap<FileHash, Option<ZoneId>> {
    let mut files = BTreeMap::new();
    if clip.start >= range.end || clip.repeats_until <= range.start {
        return files;
    }
    // One that is only on the disk is not missing: what plays it reads it first.
    let absent = |file| {
        !matches!(
            sounds.file_state(file),
            FileState::Ready | FileState::OnDisk
        )
    };
    if clip.kind == TrackKind::Audio {
        if clip.chosen.is_none() {
            let recording = p.recording(clip.source).map(|r| r.file);
            files.extend(recording.filter(|&f| absent(f)).map(|f| (f, None)));
        } else {
            let spans = p.region_spans(clip).into_iter();
            let spans = spans.filter(|s| s.start < range.end && s.end > range.start);
            files.extend(spans.filter(|s| absent(s.file)).map(|s| (s.file, None)));
        }
        return files;
    }
    let awaited = awaited(p, sounds, clip, &range).into_iter();
    let awaited = awaited.flat_map(|version| version.files());
    files.extend(awaited.filter(|&f| absent(f)).map(|f| (f, None)));
    let Some(slot) = p.instrument(clip.track) else {
        return files;
    };
    if slot.bypassed
        || clip.pinned.is_some()
        || clip.sound_from != clip.track
        || crate::effects::instrument_of(&slot.device) != Some(Instrument::Sampler)
    {
        return files;
    }
    let zones: Vec<_> = p
        .sounds(slot.id)
        .filter(|sound| sound.zone.valid())
        .collect();
    let mut missing = zones
        .iter()
        .filter(|sound| absent(sound.zone.file))
        .peekable();
    if missing.peek().is_some() {
        const LAYER_FADE: u16 = 2048;
        let width = if p
            .heard_curve(Automated::Knob(slot.id, LAYER_FADE))
            .is_some()
        {
            40.
        } else {
            slot.knobs
                .get(&LAYER_FADE)
                .copied()
                .unwrap_or_else(|| Instrument::Sampler.parameter(LAYER_FADE).unwrap().default)
        };
        let mut borders = [[0u128; 2]; 128];
        for sound in &zones {
            let z = &sound.zone;
            for key in z.keys.0..=z.keys.1 {
                let [begins, ends] = &mut borders[usize::from(key)];
                *begins |= 1 << z.velocities.0;
                *ends |= 1 << z.velocities.1;
            }
        }
        let mut played = p.performance_of([clip]);
        p.process_midi(clip.track, &mut played, [clip]);
        for sound in missing {
            let z = &sound.zone;
            let (low, high) = z.velocities;
            if played.notes.iter().any(|n| {
                if n.start >= range.end
                    || n.end <= range.start
                    || !(z.keys.0..=z.keys.1).contains(&n.key)
                {
                    return false;
                }
                let [begins, ends] = borders[usize::from(n.key)];
                let below = (ends >> (low - 1)) & 1 != 0;
                let above = begins
                    .checked_shr(u32::from(high) + 1)
                    .is_some_and(|it| it & 1 != 0);
                crate::sampler::layer_gain(n.velocity.max(1), z.velocities, [below, above], width)
                    > 0.
            }) {
                files.insert(z.file, Some(sound.id));
            }
        }
    }
    files
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_is_on_its_way_is_worth_waiting_for() {
        let says = |state| {
            let audio = UnavailableAudio {
                name: "Voice".into(),
                file: FileHash([0; 32]),
                kind: "plug-in sound",
                state,
            };
            (audio.percent(), audio.message())
        };
        let (percent, text) = says(FileState::Downloading(0.375));
        assert_eq!(percent, Some(38));
        assert!(text.contains("Plug-in sound “Voice” is downloading (38%). Wait"));
        assert!(!text.contains("ask somebody"));
        // Perhaps nobody who is online has it.
        let (percent, text) = says(FileState::Downloading(0.));
        assert_eq!(percent, Some(0));
        assert!(text.contains("Wait") && text.contains("ask somebody"));
        let (percent, text) = says(FileState::Missing);
        assert_eq!(percent, None);
        assert!(text.contains("“Voice” is missing") && !text.contains("Wait"));
    }
}
