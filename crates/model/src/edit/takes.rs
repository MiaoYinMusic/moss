//! Takes: recording over what is there, and choosing between what was recorded.

use std::collections::{BTreeMap, BTreeSet};

use super::{check_kind, title};
use crate::takes::{cover, folder_of};
use crate::value::{Birth, RecordingBirth};
use crate::{
    Bpm, ChangeKind, Choice, Clip, ClipId, CompId, CompPart, EditError, Editor, Field, FileHash,
    Loop, MAX_TIME, NewRecording, Placement, Recording, SAMPLE_RATE, Section, SourceId,
    TICKS_PER_SHOWN_TICK, TICKS_PER_WHOLE, TakeFolder, TakeFolderId, TakeId, Ticks, TrackId,
    TrackKind, Value,
};

/// What was recorded from start to stop, in the `files` folder already.
#[derive(Clone, Debug, PartialEq)]
pub struct NewTakes {
    pub file: FileHash,
    /// Its length, counted at [`SAMPLE_RATE`].
    pub frames: u64,
    /// The tempo at which it was recorded.
    pub bpm: Bpm,
    /// In the order in which they were played: one for each pass of the cycle.
    pub takes: Vec<NewTake>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NewTake {
    /// On the timeline.
    pub start: Ticks,
    pub end: Ticks,
    /// What is heard at `start`. Below zero if the file begins a little later.
    pub frame: f64,
}

/// A part of a comp that somebody has chosen, in time of the folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stroke {
    pub start: Ticks,
    pub end: Ticks,
    /// `None`: silence.
    pub take: Option<TakeId>,
}

/// A region that gets the takes between two times of the timeline.
struct Place {
    clip: Clip,
    from: Ticks,
    until: Ticks,
}

impl Editor {
    /// Adds what was recorded to a track of audio. What lies under it becomes a
    /// take folder with the new takes, and plays the last one of them; so does a
    /// recording that went round in a cycle. Where nothing was recorded, nothing
    /// changes. Returns the regions that play it.
    pub fn record_takes(
        &mut self,
        track: TrackId,
        new: &NewTakes,
        name: &str,
    ) -> Result<Vec<ClipId>, EditError> {
        self.edit(ChangeKind::Edit, "Record", |editor| {
            check_kind(editor.find_track(track)?, TrackKind::Audio)?;
            let (Some(start), Some(end)) = (
                new.takes.iter().map(|take| take.start).min(),
                new.takes.iter().map(|take| take.end).max(),
            ) else {
                return Err(EditError::OutOfRange("the recording is empty"));
            };
            let places = editor.places(track, start, end)?;
            if !places.is_empty() {
                let clips = places.iter().map(|place| place.clip.id).collect();
                for place in &places {
                    editor.add_takes(place, new)?;
                }
                return Ok(clips);
            }
            let mut takes = new.takes.clone();
            takes.sort_by_key(|take| take.start);
            if takes.windows(2).all(|pair| pair[0].end <= pair[1].start) {
                // Nothing was played twice.
                let takes = takes.iter();
                return takes
                    .map(|t| editor.add_take(track, new, t, name))
                    .collect();
            }
            let (first, others) = new.takes.split_first().expect("there are several");
            let clip = editor.add_take(track, new, first, name)?;
            editor.settle();
            let place = Place {
                clip: editor.find_clip(clip)?,
                from: start,
                until: end,
            };
            let others = NewTakes {
                takes: others.to_vec(),
                ..new.clone()
            };
            editor.add_takes(&place, &others)?;
            Ok(vec![clip])
        })
    }

    /// A region for a single take.
    fn add_take(
        &mut self,
        track: TrackId,
        new: &NewTakes,
        take: &NewTake,
        name: &str,
    ) -> Result<ClipId, EditError> {
        let at = match self.project.bpm() == new.bpm {
            true => self.project.bars().at(take.start).start,
            // Somebody has changed the tempo. It still begins where it was sung.
            false => take.start,
        };
        let per_tick = new.bpm.samples_per_tick(SAMPLE_RATE);
        let beat_zero = take.frame - (take.start - at) as f64 * per_tick;
        let recording = NewRecording {
            file: new.file,
            frames: new.frames,
            beat_zero: beat_zero.round() as i64,
            bpm: Some(new.bpm),
            follow_tempo: false,
        };
        let clip = self.add_recording(track, recording, at, take.start, name)?;
        self.trim_right(&[(clip, take.end)])?;
        Ok(clip)
    }

    /// Which regions get a recording that goes from `start` to `end`. Together they
    /// cover all of it. A region of something else that is in its way is muted.
    fn places(
        &mut self,
        track: TrackId,
        start: Ticks,
        end: Ticks,
    ) -> Result<Vec<Place>, EditError> {
        let is_under = |clip: &&Clip| {
            !clip.muted && clip.start < end && start < clip.repeats_until.max(clip.end())
        };
        let mut under: Vec<_> = (self.project.clips_on(track))
            .filter(is_under)
            .cloned()
            .collect();
        under.sort_by_key(Clip::height);
        let mut places: Vec<Place> = Vec::new();
        let mut hidden = Vec::new();
        for clip in under {
            let goes_on = clip.repeats_until - end > TICKS_PER_SHOWN_TICK;
            // Somebody who stops shortly after the next region has begun does not
            // want to lose its beginning.
            if clip.start > start && goes_on && end - clip.start < TICKS_PER_WHOLE {
                continue;
            }
            // There is no half of a loop that would go on as before.
            if clip.looped != Loop::Off && clip.start > start {
                self.mute_clips(&[clip.id], true)?;
                continue;
            }
            // Whoever begins before the last region is quite over does not mean that
            // one.
            let is_rest = clip.start < start && clip.end() - start < TICKS_PER_WHOLE;
            if clip.looped != Loop::Off || (is_rest && clip.end() < end) {
                // What lies under it would not be heard.
                places.clear();
                continue;
            }
            // It lies on top of the last one from here on.
            let from = clip.start.max(start);
            hidden.extend(places.extract_if(.., |place| place.from >= from));
            if let Some(last) = places.last_mut() {
                last.until = from;
            }
            places.push(Place {
                clip,
                from,
                until: end,
            });
        }
        if let Some(first) = places.first_mut()
            && first.from > start
        {
            // What began together with it would lie on top if it began earlier.
            for place in hidden.iter().filter(|place| place.from == first.from) {
                if place.clip.end() - end > TICKS_PER_SHOWN_TICK {
                    self.split_clips(&[place.clip.id], end)?;
                }
                self.mute_clips(&[place.clip.id], true)?;
            }
            first.from = start;
        }
        Ok(places)
    }

    /// Adds takes to a region, which grows if necessary, and lets it play the last
    /// one of them wherever there is one.
    fn add_takes(&mut self, place: &Place, new: &NewTakes) -> Result<(), EditError> {
        self.make_take_folder(&place.clip)?;
        self.settle();
        let clip = self.find_clip(place.clip.id)?;
        let (folder, choice) = self.find_takes(&clip)?;
        let mut parts = folder.parts(choice);

        // What is not stretched keeps to the seconds of the region, whatever the
        // tempo was.
        let bpm = match clip.follow_tempo {
            true => new.bpm,
            false => folder.bpm,
        };
        let per_tick = bpm.samples_per_tick(SAMPLE_RATE);
        let mut recorded = Vec::new();
        for take in &new.takes {
            let start = clip.source_start as f64 + (take.start - clip.start) as f64 / clip.ratio;
            let length = (take.end - take.start) as f64 * bpm.get() / self.project.bpm().get();
            let birth = RecordingBirth {
                file: new.file,
                frames: new.frames,
                beat_zero: (take.frame - start * per_tick).round() as i64,
                bpm: bpm.get(),
                author: self.me,
            };
            let (start, end) = (start.round() as Ticks, (start + length).round() as Ticks);
            if start < clip.to_source(place.until) && clip.to_source(place.from) < end {
                let source = self.put_recording(birth);
                let id = self.put_take(folder.id, source, (start, end));
                recorded.push(Stroke {
                    start,
                    end,
                    take: Some(id),
                });
            }
        }

        // What was cut off must not come out where the region grows.
        let (mut first, mut last) = (clip.source_start, clip.source_end);
        if place.from < clip.start {
            cover(&mut parts, -MAX_TIME, first, None);
            first = clip.to_source(place.from);
        }
        if place.until > clip.end() {
            cover(&mut parts, last, MAX_TIME, None);
            last = clip.to_source(place.until);
        }
        for stroke in &recorded {
            cover(&mut parts, stroke.start, stroke.end, stroke.take);
        }
        self.settle();
        if first != clip.source_start {
            self.cut_left(&clip, first);
            self.settle();
            let clip = self.find_clip(clip.id)?;
            let placement = Placement {
                layer: self.layer_at(clip.track, clip.start, &[clip.id]),
                ..clip.placement()
            };
            self.put(clip.id, Field::PLACEMENT, placement);
        }
        if last != clip.source_end {
            self.put(clip.id, Field::RIGHT, last);
        }
        let whole = |part: &&CompPart| {
            part.start <= first + TICKS_PER_SHOWN_TICK && part.end >= last - TICKS_PER_SHOWN_TICK
        };
        let choice = match parts.iter().find(whole) {
            Some(part) => Choice::Take(part.take),
            None => Choice::Comp(self.put_comp(folder.id, &parts)),
        };
        self.settle();
        self.put_choice(clip.id, choice)
    }

    /// Makes a take folder of a region that is none yet. Its first take is what it
    /// shows, so that this can always be chosen again, however the region grows.
    fn make_take_folder(&mut self, clip: &Clip) -> Result<(), EditError> {
        if clip.chosen.is_some() {
            return Ok(());
        }
        let recording = self.project.recording(clip.source);
        let bpm = recording
            .ok_or(EditError::WrongKind("only audio has takes"))?
            .bpm;
        let folder = TakeFolderId(self.new_id());
        self.put(folder, Field::BIRTH, Birth::TakeFolder { bpm: bpm.get() });
        let edges = (clip.source_start, clip.source_end);
        let take = self.put_take(folder, clip.source, edges);
        self.put(clip.id, Field::TAKE, Value::Object(take.0));
        // Not set, they would go along when the folder gets longer takes.
        self.put(clip.id, Field::LEFT, clip.source_start);
        self.put(clip.id, Field::RIGHT, clip.source_end);
        Ok(())
    }

    fn put_recording(&mut self, birth: RecordingBirth) -> SourceId {
        let source = SourceId(self.new_id());
        self.put(source, Field::BIRTH, Birth::Recording(Box::new(birth)));
        source
    }

    fn put_take(
        &mut self,
        folder: TakeFolderId,
        source: SourceId,
        (start, end): (Ticks, Ticks),
    ) -> TakeId {
        let take = TakeId(self.new_id());
        self.put(take, Field::BIRTH, Birth::Take { folder });
        self.put(take, Field::SOURCE, Value::Object(source.0));
        self.put(take, Field::LEFT, start);
        self.put(take, Field::RIGHT, end);
        take
    }

    fn put_comp(&mut self, folder: TakeFolderId, parts: &[CompPart]) -> CompId {
        let comp = CompId(self.new_id());
        self.put(comp, Field::BIRTH, Birth::Comp { folder });
        for part in parts {
            let stroke = Stroke {
                start: part.start,
                end: part.end,
                take: Some(part.take),
            };
            self.put_stroke(comp, stroke);
        }
        comp
    }

    fn put_stroke(&mut self, comp: CompId, stroke: Stroke) {
        let Stroke { start, end, take } = stroke;
        let id = self.new_id();
        let birth = Birth::CompPart {
            comp,
            start,
            end,
            take,
        };
        self.put(id, Field::BIRTH, birth);
    }

    /// Lets a region play this. The project must show it already.
    fn put_choice(&mut self, clip: ClipId, choice: Choice) -> Result<(), EditError> {
        self.put(clip, Field::TAKE, Value::Object(choice.into()));
        self.settle();
        // A Moss without take folders plays one recording: the one that is heard
        // for the longest time.
        let mut times: BTreeMap<SourceId, Ticks> = BTreeMap::new();
        for section in self.project.sections(&self.find_clip(clip)?) {
            *times.entry(section.source).or_default() += section.end - section.start;
        }
        if let Some((source, _)) = times.iter().max_by_key(|(source, time)| (**time, **source)) {
            self.put(clip, Field::SOURCE, Value::Object(source.0));
        }
        Ok(())
    }

    // ---- choosing --------------------------------------------------------

    /// What a take folder plays from now on. Others leave it as it is.
    pub fn choose_take(&mut self, clip: ClipId, choice: Choice) -> Result<(), EditError> {
        let clip = self.find_clip(clip)?;
        let (folder, _) = self.find_takes(&clip)?;
        if !folder.choices().any(|other| other == choice) {
            return Err(EditError::Impossible("this take has been deleted"));
        }
        let label = format!("Select {}", folder.name_of(choice));
        self.edit(ChangeKind::Edit, &label, |editor| {
            editor.put_choice(clip.id, choice)
        })
    }

    /// Chooses parts of takes, later ones over earlier ones. If the region plays a
    /// whole take, that becomes a new comp first. Returns the comp.
    pub fn comp(&mut self, clip: ClipId, strokes: &[Stroke]) -> Result<Choice, EditError> {
        self.edit(ChangeKind::Edit, "Comp Takes", |editor| {
            let clip = editor.find_clip(clip)?;
            let (folder, choice) = editor.find_takes(&clip)?;
            let before = folder.parts(choice);
            let mut parts = before.clone();
            let mut usable = Vec::new();
            for stroke in strokes {
                let (first, last) = match stroke.take {
                    None => (folder.start, folder.end),
                    Some(id) => {
                        let take = folder.take(id);
                        let gone = EditError::Impossible("this take has been deleted");
                        take.map(|take| (take.start, take.end)).ok_or(gone)?
                    }
                };
                let (start, end) = (stroke.start.max(first), stroke.end.min(last));
                if start < end {
                    cover(&mut parts, start, end, stroke.take);
                    usable.push(Stroke {
                        start,
                        end,
                        take: stroke.take,
                    });
                }
            }
            if parts == before {
                return Ok(choice);
            }
            let comp = match choice {
                Choice::Take(_) => editor.put_comp(folder.id, &before),
                Choice::Comp(comp) => comp,
            };
            for stroke in usable {
                editor.put_stroke(comp, stroke);
            }
            editor.settle();
            editor.put_choice(clip.id, Choice::Comp(comp))?;
            Ok(Choice::Comp(comp))
        })
    }

    /// Makes a comp that sounds like what the region plays now, and chooses it.
    pub fn new_comp(&mut self, clip: ClipId) -> Result<Choice, EditError> {
        self.edit(ChangeKind::Edit, "New Comp", |editor| {
            let clip = editor.find_clip(clip)?;
            let (folder, choice) = editor.find_takes(&clip)?;
            let comp = Choice::Comp(editor.put_comp(folder.id, &folder.parts(choice)));
            editor.settle();
            editor.put_choice(clip.id, comp)?;
            Ok(comp)
        })
    }

    /// An empty name gives it back its number or letter.
    pub fn rename_take(&mut self, choice: Choice, name: &str) -> Result<(), EditError> {
        let label = match choice {
            Choice::Take(_) => "Rename Take",
            Choice::Comp(_) => "Rename Comp",
        };
        self.edit(ChangeKind::Edit, label, |editor| {
            let name = Some(name.trim()).filter(|name| !name.is_empty());
            editor.put(choice, Field::NAME, name);
            Ok(())
        })
    }

    /// Who alone may delete this take: whoever has recorded it, if that is not me.
    pub fn take_locked_by(&self, take: &crate::Take) -> Option<crate::PersonId> {
        Some(take.author).filter(|author| *author != self.me)
    }

    /// Deletes a take or a comp. Regions that play it go on with the newest take
    /// that is left, and so do comps where they used it. The sound stays in the
    /// files of the project.
    pub fn delete_take(&mut self, choice: Choice) -> Result<(), EditError> {
        let label = match choice {
            Choice::Take(_) => "Delete Take",
            Choice::Comp(_) => "Delete Comp",
        };
        self.edit(ChangeKind::Edit, label, |editor| {
            let gone = EditError::Impossible("this take has been deleted");
            let folder = folder_of(choice.into(), &editor.document);
            let folder = folder.and_then(|id| editor.project.take_folder(id));
            let folder = folder.ok_or(gone)?.clone();
            let mut left = folder.takes.iter().rev();
            let next = left.find(|take| Choice::Take(take.id) != choice);
            let Some(next) = next.map(|take| Choice::Take(take.id)) else {
                return Err(EditError::Impossible(
                    "this is the only take; delete the region instead",
                ));
            };
            if let Choice::Take(id) = choice
                && let Some(take) = folder.take(id)
                && let Some(owner) = editor.take_locked_by(take)
            {
                return Err(EditError::Locked {
                    owner,
                    owner_name: editor.person_name(owner),
                    what: format!("“{}”", take.name),
                    advice: "only they can delete it; choose another take instead",
                });
            }
            let players: Vec<_> = (editor.project.clips())
                .filter(|clip| clip.chosen.is_some_and(|chosen| chosen.choice == choice))
                .map(|clip| clip.id)
                .collect();
            editor.put(choice, Field::DELETED, true);
            editor.settle();
            for clip in players {
                editor.put_choice(clip, next)?;
            }
            Ok(())
        })
    }

    // ---- back to regions -------------------------------------------------

    /// Makes ordinary regions of what take folders play. The other takes are no
    /// longer there; Undo brings them back.
    pub fn flatten_takes(&mut self, clips: &[ClipId]) -> Result<Vec<ClipId>, EditError> {
        let label = title("Flatten", clips.len(), "Take Folder");
        self.edit(ChangeKind::Edit, &label, |editor| {
            let mut parts = Vec::new();
            for clip in editor.find_clips(clips)? {
                match clip.chosen {
                    Some(_) => parts.extend(editor.flatten(&clip)?),
                    None => parts.push(clip.id),
                }
            }
            Ok(parts)
        })
    }

    fn flatten(&mut self, clip: &Clip) -> Result<Vec<ClipId>, EditError> {
        let sections = self.project.sections(clip);
        let Some((first, others)) = sections.split_first() else {
            return Err(EditError::Impossible("this comp is silent everywhere"));
        };
        if clip.looped != Loop::Off && !others.is_empty() {
            return Err(EditError::Impossible(
                "switch off the loop of this region first; its parts cannot repeat together",
            ));
        }
        let mut regions = vec![clip.id];
        for section in others {
            let part = ClipId(self.new_id());
            self.put(part, Field::BIRTH, Birth::Clip);
            self.copy_values(clip.id.0, part.0, &[Field::BIRTH]);
            self.put_section(clip, part, section);
            regions.push(part);
        }
        self.put_section(clip, clip.id, first);
        Ok(regions)
    }

    /// Makes an ordinary region of `to`, which looks like `clip`.
    fn put_section(&mut self, clip: &Clip, to: ClipId, section: &Section) {
        self.put(to, Field::TAKE, Value::Unset);
        self.put(to, Field::SOURCE, Value::Object(section.source.0));
        self.put(to, Field::LEFT, section.start);
        self.put(to, Field::RIGHT, section.end);
        let placement = Placement {
            source_tick: section.start,
            at: clip.edge_at(section.start),
            ..clip.placement()
        };
        self.put(to, Field::PLACEMENT, placement);
        if section.start > clip.source_start {
            self.put(to, Field::FADE_IN, Value::Unset);
        }
        if section.end < clip.source_end {
            self.put(to, Field::FADE_OUT, Value::Unset);
        }
    }

    /// Makes a region of every take. What was chosen goes on playing, and the others
    /// are muted: on the same track, or each on a new one.
    pub fn unpack_takes(
        &mut self,
        clip: ClipId,
        to_new_tracks: bool,
    ) -> Result<Vec<ClipId>, EditError> {
        let label = match to_new_tracks {
            true => "Unpack Take Folder to New Tracks",
            false => "Unpack Take Folder",
        };
        self.edit(ChangeKind::Edit, label, |editor| {
            let clip = editor.find_clip(clip)?;
            let (folder, choice) = editor.find_takes(&clip)?;
            let mut regions = Vec::new();
            let mut track = editor.find_track(clip.track)?.clone();
            let song_track = track.name.clone();
            for take in folder.takes.iter().rev() {
                let section = Section {
                    start: take.start.max(clip.source_start),
                    end: take.end.min(clip.source_end),
                    source: take.source,
                    take: Some(take.id),
                };
                if choice == Choice::Take(take.id) || section.start >= section.end {
                    continue;
                }
                let region = ClipId(editor.new_id());
                editor.put(region, Field::BIRTH, Birth::Clip);
                editor.copy_values(clip.id.0, region.0, &[Field::BIRTH]);
                let mut shown = clip.clone();
                if to_new_tracks {
                    let name = format!("{song_track} {}", take.name);
                    let id = editor.add_track(TrackKind::Audio, &name, Some(track.id))?;
                    track = editor.find_track(id)?.clone();
                    (shown.track, shown.sound_from) = (id, id);
                }
                editor.put_section(&shown, region, &section);
                editor.put(region, Field::NAME, take.name.as_str());
                editor.put(region, Field::MUTED, true);
                editor.put(region, Field::LOOP, Value::Unset);
                regions.push(region);
            }
            regions.splice(0..0, editor.flatten(&clip)?);
            Ok(regions)
        })
    }

    /// Makes one take folder of several regions on a track. It plays what was heard
    /// of them.
    pub fn pack_takes(&mut self, clips: &[ClipId]) -> Result<ClipId, EditError> {
        self.edit(ChangeKind::Edit, "Pack Take Folder", |editor| {
            let clips: BTreeSet<_> = clips.iter().copied().collect();
            let clips: Vec<_> = clips.into_iter().collect();
            let mut clips = editor.find_clips(&clips)?;
            let mut recordings = Vec::new();
            for clip in &clips {
                let recording = editor.project.recording(clip.source).copied();
                recordings.push(recording.ok_or(EditError::WrongKind("only audio has takes"))?);
            }
            let Some(base) = clips.iter().min_by_key(|clip| clip.height()).cloned() else {
                return Err(EditError::Impossible("select the regions to pack first"));
            };
            if clips.len() < 2 {
                return Err(EditError::Impossible(
                    "select at least two regions to make a take folder of them",
                ));
            }
            if clips.iter().any(|clip| clip.chosen.is_some()) {
                return Err(EditError::Impossible(
                    "a take folder cannot lie in another one; unpack it first",
                ));
            }
            if clips.iter().any(|clip| clip.track != base.track) {
                return Err(EditError::Impossible(
                    "only regions on the same track can become a take folder",
                ));
            }
            let settings = |clip: &Clip| (clip.gain_db, clip.follow_tempo, clip.looped);
            let common = (base.gain_db, base.follow_tempo, Loop::Off);
            if clips.iter().any(|clip| settings(clip) != common) {
                return Err(EditError::Impossible(
                    "the regions must have the same gain and the same setting of Follow Tempo, \
                     and no loop",
                ));
            }
            let base_bpm = editor.find_recording(base.source)?.bpm;
            let folder = TakeFolderId(editor.new_id());
            let birth = Birth::TakeFolder {
                bpm: base_bpm.get(),
            };
            editor.put(folder, Field::BIRTH, birth);

            // The passes of an old recording were made in the order in which they
            // were played.
            let mut order: Vec<_> = (0..clips.len()).collect();
            order.sort_by_key(|i| {
                let record = editor.document.record(clips[*i].id.0);
                (record.map(crate::table::Record::created), clips[*i].id)
            });
            let mut strokes = BTreeMap::new();
            for i in order {
                let (clip, recording) = (&clips[i], &recordings[i]);
                let start =
                    base.source_start as f64 + (clip.start - base.start) as f64 / base.ratio;
                let bpm = match base.follow_tempo {
                    true => recording.bpm,
                    false => base_bpm,
                };
                let beat_zero = recording.frame_of(clip.source_start)
                    - start * bpm.samples_per_tick(SAMPLE_RATE);
                let source = editor.with_beat_zero(clip.source, bpm, beat_zero.round() as i64)?;
                let length = clip.length as f64 / base.ratio;
                let edges = (start.round() as Ticks, (start + length).round() as Ticks);
                let take = editor.put_take(folder, source, edges);
                editor.put(take, Field::NAME, clip.name.as_str());
                let part = CompPart {
                    start: edges.0,
                    end: edges.1,
                    take,
                };
                strokes.insert(clip.id, part);
            }

            let (first, last) = strokes.values().fold((MAX_TIME, -MAX_TIME), |edges, part| {
                (edges.0.min(part.start), edges.1.max(part.end))
            });
            clips.sort_by_key(Clip::height);
            let is_silent = clips.iter().all(|clip| clip.muted);
            let mut parts = Vec::new();
            for clip in clips.iter().filter(|clip| is_silent || !clip.muted) {
                let part = strokes[&clip.id];
                cover(&mut parts, part.start, part.end, Some(part.take));
            }
            let choice = match parts.as_slice() {
                [part] if (part.start, part.end) == (first, last) => Choice::Take(part.take),
                parts => Choice::Comp(editor.put_comp(folder, parts)),
            };
            editor.put(base.id, Field::TAKE, Value::Object(choice.into()));
            editor.put(base.id, Field::LEFT, first);
            editor.put(base.id, Field::RIGHT, last);
            editor.put(base.id, Field::MUTED, is_silent);
            let end = clips.iter().max_by_key(|clip| clip.end());
            let fade_out = end.map_or(0.0, |clip| clip.fade_out_ms);
            editor.put(
                base.id,
                Field::FADE_OUT,
                Some(fade_out).filter(|ms| *ms > 0.0),
            );
            for clip in clips.iter().filter(|clip| clip.id != base.id) {
                editor.put(clip.id, Field::DELETED, true);
            }
            editor.settle();
            editor.put_choice(base.id, choice)?;
            Ok(base.id)
        })
    }

    // ---- what they share -------------------------------------------------

    /// The same recording with its beat zero somewhere else. The file is the same.
    fn with_beat_zero(
        &mut self,
        source: SourceId,
        bpm: Bpm,
        beat_zero: i64,
    ) -> Result<SourceId, EditError> {
        let recording = self.find_recording(source)?;
        if (recording.bpm, recording.beat_zero) == (bpm, beat_zero) {
            return Ok(source);
        }
        let copy = self.put_recording(RecordingBirth {
            file: recording.file,
            frames: recording.frames,
            beat_zero,
            bpm: bpm.get(),
            author: recording.author,
        });
        for point in self.project.flex(source).points() {
            self.put_marker(copy, point);
        }
        Ok(copy)
    }

    fn find_recording(&self, source: SourceId) -> Result<Recording, EditError> {
        let recording = self.project.recording(source);
        recording.copied().ok_or(EditError::NoSuchSource(source))
    }

    /// The takes of a region, and which of them it plays.
    pub(super) fn find_takes(&self, clip: &Clip) -> Result<(TakeFolder, Choice), EditError> {
        let folder = self.project.takes_of(clip).cloned();
        let found = folder.zip(clip.chosen.map(|chosen| chosen.choice));
        found.ok_or(EditError::Impossible("this region is no take folder"))
    }

    /// Gives `copy`, which looks like `clip`, a comp of its own. The two halves of a
    /// region that was split go on sharing theirs.
    pub(super) fn own_comp(
        &mut self,
        clip: &Clip,
        copy: ClipId,
        copies: &mut BTreeMap<CompId, CompId>,
    ) {
        let Ok((folder, Choice::Comp(id))) = self.find_takes(clip) else {
            return;
        };
        let own = *copies.entry(id).or_insert_with(|| {
            let own = self.put_comp(folder.id, &folder.parts(Choice::Comp(id)));
            self.copy_values(id.0, own.0, &[Field::BIRTH]);
            own
        });
        self.put(copy, Field::TAKE, Value::Object(own.0));
    }

    pub(super) fn has_several_tempos(&self, clip: &Clip) -> bool {
        self.project.takes_of(clip).is_some_and(|folder| {
            let mut takes = folder.takes.iter();
            let bpm = |source| self.project.recording(source).map(|it| it.bpm);
            takes.any(|take| bpm(take.source) != Some(folder.bpm))
        })
    }
}
