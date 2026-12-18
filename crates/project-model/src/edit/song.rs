//! Edit the name, starting tempo, time signatures and keys of the song, and publish finished renders.

use crate::project::value::{Birth, VersionBirth};
use crate::{
    Bpm, ChangeKind, EditError, Editor, Field, FileHash, KeySignature, MAX_TIME, NewPrint,
    ObjectId, PrintId, RenderFingerprint, SlotId, SourceId, Ticks, TimeSignature, Value, VersionId,
};

/// A finished render. [`RenderJob`](crate::RenderJob) has most of it.
#[derive(Clone, Debug, PartialEq)]
pub struct NewVersion {
    pub source: SourceId,
    /// Only a part of it, see [`RenderJob::cut`](crate::RenderJob::cut).
    pub is_cut: bool,
    /// The plug-ins that made it, in order.
    pub slots: Vec<SlotId>,
    /// Of the moment when the render began, not of when it ended.
    pub recipe: RenderFingerprint,
    pub file: FileHash,
    /// What the samples must be multiplied by, 1 if the file was not turned
    /// down.
    pub gain: f64,
    pub bpm: Bpm,
    /// The frame that lies on beat zero of the source.
    pub beat_zero: i64,
    pub frames: u64,
    /// Of the source.
    pub length: Ticks,
}

impl Editor {
    pub fn rename_project(&mut self, name: &str) -> Result<(), EditError> {
        self.edit(ChangeKind::Edit, "Rename Project", |editor| {
            editor.put(ObjectId::PROJECT, Field::NAME, name);
            Ok(())
        })
    }

    pub fn set_bpm(&mut self, bpm: Bpm) -> Result<(), EditError> {
        self.edit(ChangeKind::Edit, "Change Tempo", |editor| {
            if editor.project.bpm() != bpm {
                editor.put(ObjectId::PROJECT, Field::BPM, bpm.get());
            }
            Ok(())
        })
    }

    /// Makes a time signature start at `start`, replacing the one that starts
    /// there, or removes it. The one at zero can be replaced but not removed.
    pub fn set_signature(
        &mut self,
        start: Ticks,
        signature: Option<TimeSignature>,
    ) -> Result<(), EditError> {
        let label = match signature {
            Some(_) => "Change Time Signature",
            None => "Delete Time Signature",
        };
        self.edit(ChangeKind::Edit, label, |editor| {
            editor.put_signature(start, signature)
        })
    }

    /// Moves the time signature that starts at `from`, as one gesture.
    pub fn move_signature(&mut self, from: Ticks, to: Ticks) -> Result<(), EditError> {
        self.edit(ChangeKind::Edit, "Move Time Signature", |editor| {
            let Some(signature) = editor.project.bars().signature_at(from) else {
                return Err(EditError::Impossible(
                    "this time signature has been deleted",
                ));
            };
            editor.put_signature(from, None)?;
            editor.settle();
            editor.put_signature(to, Some(signature))
        })
    }

    pub(super) fn put_signature(
        &mut self,
        start: Ticks,
        signature: Option<TimeSignature>,
    ) -> Result<(), EditError> {
        if start == 0 && signature.is_none() {
            return Err(EditError::Impossible(
                "a project always starts with a time signature; change it instead",
            ));
        }
        if !(0..=MAX_TIME).contains(&start) {
            return Err(EditError::OutOfRange(
                "a time signature cannot start outside of the project",
            ));
        }
        if self.project.bars().signature_at(start) != signature {
            let value = signature.map_or(Value::Unset, |s| Value::Signature(s.beats(), s.unit()));
            self.put(ObjectId::signature_at(start), Field::SIGNATURE, value);
        }
        Ok(())
    }

    /// Change the key up to the next signature, optionally moving the chords with it.
    pub fn set_key(
        &mut self,
        start: Ticks,
        key: Option<KeySignature>,
        transposes_chords: bool,
    ) -> Result<(), EditError> {
        let label = if key.is_some() {
            "Change Key Signature"
        } else {
            "Delete Key Signature"
        };
        self.edit(ChangeKind::Edit, label, |e| {
            e.put_key(start, key.map(Some))?;
            let keys = e.project.keys();
            let after = key.unwrap_or_else(|| keys.at(start - 1));
            let distance = keys.at(start).distance_to(after);
            if transposes_chords && distance != 0 {
                let end = keys.next_after(start).unwrap_or(MAX_TIME);
                let chords = e.project.chords();
                let first = chords.partition_point(|c| c.start < start);
                let last = chords.partition_point(|c| c.start < end);
                for i in first..last {
                    let c = e.project.chords()[i];
                    e.change_chord(c, c.chord.transposed(distance, after));
                }
            }
            Ok(())
        })
    }

    pub fn move_key(&mut self, from: Ticks, to: Ticks) -> Result<(), EditError> {
        self.edit(ChangeKind::Edit, "Move Key Signature", |e| {
            let key = e
                .project
                .keys()
                .change_at(from)
                .ok_or(EditError::Impossible(
                    "This key signature is gone. Select another key signature.",
                ))?;
            if from == to && from != 0 {
                return Ok(());
            }
            e.put_key(from, None)?;
            e.put_key(to, Some(key))
        })
    }

    /// From here on nobody has chosen a key, as in a new song.
    pub fn open_key(&mut self, start: Ticks) -> Result<(), EditError> {
        self.edit(ChangeKind::Edit, "Change Key Signature", |e| {
            e.put_key(start, Some(None))
        })
    }

    /// `Some(None)` says that nobody has chosen a key for what starts there.
    pub(super) fn put_key(
        &mut self,
        start: Ticks,
        key: Option<Option<KeySignature>>,
    ) -> Result<(), EditError> {
        if start == 0 && key.is_none() {
            return Err(EditError::Impossible(
                "Change the first key signature instead of deleting it.",
            ));
        }
        if !(0..=MAX_TIME).contains(&start) {
            return Err(EditError::OutOfRange(
                "Place the key signature inside the song.",
            ));
        }
        if self.project.keys().change_at(start) != key {
            let value = match key {
                Some(Some(key)) => Value::Key(key),
                Some(None) if start > 0 => Value::Flag(false),
                _ => Value::Unset,
            };
            self.put(ObjectId::signature_at(start), Field::KEY_SIGNATURE, value);
        }
        Ok(())
    }

    /// Tells everybody that this computer has rendered a source. Not an edit of
    /// a person, so undo leaves it alone.
    pub fn publish_version(&mut self, version: NewVersion) -> Result<VersionId, EditError> {
        let tempo = version.bpm.into();
        self.publish_version_with_tempo(version, &tempo)
    }

    pub fn publish_version_with_tempo(
        &mut self,
        version: NewVersion,
        tempo: &crate::TempoMap,
    ) -> Result<VersionId, EditError> {
        self.publish_outputs(version, tempo, &[])
    }

    pub fn publish_outputs(
        &mut self,
        version: NewVersion,
        tempo: &crate::TempoMap,
        outputs: &[(u8, FileHash)],
    ) -> Result<VersionId, EditError> {
        let name = self.source_name(version.source);
        let label = format!("Render {name}");
        self.edit(ChangeKind::Automatic, &label, |editor| {
            editor.find_source(version.source)?;
            let id = VersionId(editor.new_id());
            // A part is no version that somebody could choose, or that could stand in
            // for the whole source, so it is found by its recipe only.
            let source = match version.is_cut {
                true => SourceId(id.0),
                false => version.source,
            };
            let birth = Birth::Version(Box::new(VersionBirth {
                source,
                slots: version.slots,
                recipe: version.recipe.full,
                music: version.recipe.without_tempo,
                file: version.file,
                gain: version.gain,
                bpm: tempo.bpm_at(0.).get(),
                beat_zero: version.beat_zero,
                frames: version.frames,
                length: version.length,
            }));
            editor.put(id, Field::BIRTH, birth);
            editor.put_tempo(id, tempo);
            for &(pair, file) in outputs {
                if !(1..16).contains(&pair) {
                    return Err(EditError::Impossible(
                        "choose an additional output between 2 and 16",
                    ));
                }
                editor.put(id, Field::output_file(pair), file);
            }
            Ok(id)
        })
    }

    /// Adds what effects have made of a part of a track. Everything that needs it
    /// plays it from now on.
    pub fn publish_print(&mut self, print: &NewPrint) -> Result<PrintId, EditError> {
        let passage = &print.job.passage;
        let clip = passage.clips.first();
        let clip = clip.and_then(|clip| self.project.clip(*clip));
        let name = clip.map_or("", |clip| &*clip.name);
        let name = match name.is_empty() {
            true => "Region".to_owned(),
            false => format!("“{name}”"),
        };
        self.edit(ChangeKind::Automatic, &format!("Render {name}"), |editor| {
            let birth = print.birth(&editor.project);
            let birth = birth.ok_or(EditError::Impossible("what it was made from is gone"))?;
            let id = PrintId(editor.new_id());
            editor.put(id, Field::BIRTH, Birth::Print(Box::new(birth)));
            editor.put_tempo(id, &print.job.tempo);
            Ok(id)
        })
    }

    /// The name of a clip that shows it.
    fn source_name(&self, source: SourceId) -> String {
        let mut clips = self.project.clips().filter(|clip| clip.source == source);
        match clips.find(|clip| !clip.name.is_empty()) {
            Some(clip) => format!("“{}”", clip.name),
            None => "Region".to_owned(),
        }
    }

    pub fn rename_version(&mut self, version: VersionId, name: &str) -> Result<(), EditError> {
        self.edit(ChangeKind::Edit, "Rename Version", |editor| {
            if editor.project.version(version).is_none() {
                return Err(EditError::Impossible("there is no such version"));
            }
            editor.put(version, Field::NAME, name);
            Ok(())
        })
    }
}
