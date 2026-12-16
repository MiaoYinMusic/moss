//! Files needed by a particular part of a region, before a render or while listening.
use std::collections::BTreeMap;
use std::ops::Range;

use moss_model::{Clip, Editor, FileHash, Project, Ticks, TrackKind, ZoneId};

use super::{FileState, Sounds};
use crate::plan::{Material, RegionSound};
use crate::sharing::Sharing;
use crate::{Instrument, Session};

#[derive(Debug)]
pub struct UnavailableAudio {
    pub file: FileHash,
    pub name: String,
    pub sample: bool,
    pub state: FileState,
}

impl UnavailableAudio {
    pub fn percent(&self) -> Option<u8> {
        match self.state {
            FileState::Downloading(f) | FileState::Loading(f) => Some((100. * f).round() as u8),
            _ => None,
        }
    }

    pub fn message(&self) -> String {
        let kind = if self.sample { "Sample" } else { "Recording" };
        let what = format!("{kind} “{}”", self.name);
        match self.state {
            FileState::Downloading(_) | FileState::Loading(_) => {
                let verb = if matches!(self.state, FileState::Downloading(_)) {
                    "downloading"
                } else {
                    "loading"
                };
                format!(
                    "{what} is {verb} ({}%). Wait for it and try again.",
                    self.percent().unwrap_or_default()
                )
            }
            FileState::Damaged => format!("{what} is damaged. Restore it from a good copy."),
            FileState::Missing => format!(
                "{what} is missing. Nobody online can send it now. Ask someone with the file to reconnect."
            ),
            FileState::Ready => {
                format!("{what} could not be played. Check the region and try again.")
            }
        }
    }
}

impl Session {
    /// Unavailable recordings and triggered samples in song time.
    pub fn unavailable_audio(&self, clip: &Clip, range: Range<Ticks>) -> Vec<UnavailableAudio> {
        if self.planner.behind(clip).is_some_and(|b| b.is_printed) {
            return Vec::new();
        }
        let p = self.project();
        let loading = clip.kind == TrackKind::Instrument
            && self.region_sound(clip.id) == Some(RegionSound::Loading);
        unavailable(p, &self.sounds, clip, range, loading)
            .into_iter()
            .map(|(file, zone)| {
                self.sounds
                    .describe(&self.sharing, self.editor(), clip, file, zone)
            })
            .collect()
    }
}

impl Sounds {
    pub(super) fn with_progress(&self, sharing: &Sharing, file: FileHash) -> FileState {
        match self.file_state(file) {
            FileState::Missing => sharing.progress(file).unwrap_or_default(),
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
        let p = editor.project();
        let take = p.takes_of(clip).and_then(|folder| {
            folder
                .takes
                .iter()
                .find(|t| p.recording(t.source).is_some_and(|r| r.file == file))
        });
        let source = take.map_or(clip.source, |t| t.source);
        let name = zone
            .and_then(|id| editor.zone_name(id))
            .or_else(|| editor.recording_file_name(source))
            .or_else(|| take.map(|t| t.name.as_str()))
            .or_else(|| (!clip.name.trim().is_empty()).then_some(clip.name.as_str()))
            .or_else(|| editor.project().track(clip.track).map(|t| t.name.as_str()))
            .unwrap_or("Untitled");
        let state = self.with_progress(sharing, file);
        UnavailableAudio {
            file,
            name: name.to_owned(),
            sample: zone.is_some(),
            state,
        }
    }
}

/// A print already includes its samples. For a live Sampler count only layers
/// triggered by the performance after MIDI effects.
pub(super) fn unavailable(
    p: &Project,
    sounds: &impl Material,
    clip: &Clip,
    range: Range<Ticks>,
    loading: bool,
) -> BTreeMap<FileHash, Option<ZoneId>> {
    let mut files = BTreeMap::new();
    if clip.start >= range.end || clip.repeats_until <= range.start {
        return files;
    }
    let absent = |file| match sounds.file_state(file) {
        FileState::Ready => false,
        // A local file evicted from memory can be loaded by the bounce.
        FileState::Missing => !sounds.is_here(file),
        _ => true,
    };
    if clip.kind == TrackKind::Audio {
        if clip.chosen.is_none() {
            if let Some(r) = p.recording(clip.source).filter(|r| absent(r.file)) {
                files.insert(r.file, None);
            }
        } else {
            for span in p.region_spans(clip) {
                if span.start < range.end && span.end > range.start && absent(span.file) {
                    files.insert(span.file, None);
                }
            }
        }
        return files;
    }
    if loading {
        let mut passes = p.render_passes(clip).into_iter().peekable();
        while let Some(pass) = passes.next() {
            if pass >= range.end || passes.peek().is_some_and(|&next| next <= range.start) {
                continue;
            }
            if let Some((version, _)) = p.version_at(clip, pass) {
                files.extend(version.files().filter(|&f| absent(f)).map(|f| (f, None)));
            }
        }
    }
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
    let mut missing = p.zones(slot.id).filter(|(_, z)| absent(z.file)).peekable();
    if missing.peek().is_some() {
        let mut played = p.performance_of([clip]);
        p.process_midi(clip.track, &mut played, [clip]);
        for (id, z) in missing {
            if played.notes.iter().any(|n| {
                n.start < range.end
                    && n.end > range.start
                    && (z.keys.0..=z.keys.1).contains(&n.key)
                    && (z.velocities.0..=z.velocities.1).contains(&n.velocity)
            }) {
                files.insert(z.file, Some(id));
            }
        }
    }
    files
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_is_a_percentage_only_while_waiting() {
        let mut audio = UnavailableAudio {
            name: "Voice".into(),
            file: FileHash([0; 32]),
            sample: false,
            state: FileState::Downloading(0.375),
        };
        assert_eq!(audio.percent(), Some(38));
        assert!(
            audio
                .message()
                .contains("“Voice” is downloading (38%). Wait")
        );
        audio.state = FileState::Missing;
        assert_eq!(audio.percent(), None);
        assert!(audio.message().contains("“Voice” is missing"));
        assert!(!audio.message().contains("Wait"));
    }
}
