//! Takes: recording over what is there, and choosing between what was recorded.

use std::collections::{BTreeMap, BTreeSet};

use super::multitrack_takes::Partner;
use super::{Made, check_kind, title};
use crate::project::takes::{SEAM_MS, cover, folder_of};
use crate::project::value::{Birth, RecordingBirth};
use crate::{
    Bpm, ChangeKind, Choice, Clip, ClipId, CompId, CompPart, EditError, Editor, Field, FileHash,
    Loop, MAX_TIME, ObjectId, Placement, Recording, Section, SourceId, TICKS_PER_SHOWN_TICK,
    TakeFolder, TakeFolderId, TakeId, Ticks, TrackId, TrackKind, Value,
};

/// What was recorded from start to stop, in the `files` folder already.
#[derive(Clone, Debug, PartialEq)]
pub struct NewTakes {
    pub file: FileHash,
    /// Its length, counted at [`crate::SAMPLE_RATE`].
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

/// What recorded audio does where it meets regions that are there already, as in Logic's
/// setting Overlapping Track Recordings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OverlappingAudio {
    /// It becomes a take of every region that it overlaps.
    #[default]
    TakeFolder,
    /// It becomes a region of its own, on top of the others.
    NewRegion,
}

impl OverlappingAudio {
    pub const ALL: [Self; 2] = [Self::TakeFolder, Self::NewRegion];

    /// In menus.
    pub fn label(self) -> &'static str {
        match self {
            Self::TakeFolder => "Take Folder",
            Self::NewRegion => "New Region",
        }
    }

    /// In files and for agents.
    pub fn name(self) -> &'static str {
        match self {
            Self::TakeFolder => "take_folder",
            Self::NewRegion => "new_region",
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|it| it.name() == name)
    }
}

/// A part of a comp that somebody has chosen, in time of the folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stroke {
    pub start: Ticks,
    pub end: Ticks,
    /// `None`: silence.
    pub take: Option<TakeId>,
}

/// What has to be drawn over some parts of a comp to make these others of them.
fn strokes_between(before: &[CompPart], after: &[CompPart]) -> Vec<Stroke> {
    let take_at = |parts: &[CompPart], tick| {
        let part = parts.iter().find(|p| p.start <= tick && tick < p.end);
        part.map(|p| p.take)
    };
    let parts = before.iter().chain(after);
    let mut edges: Vec<_> = parts.flat_map(|p| [p.start, p.end]).collect();
    edges.sort_unstable();
    edges.dedup();
    let mut strokes: Vec<Stroke> = Vec::new();
    for pair in edges.windows(2) {
        let (start, end, take) = (pair[0], pair[1], take_at(after, pair[0]));
        // Edges that went from one microphone to another and back are rounded.
        if take == take_at(before, start) || end - start < TICKS_PER_SHOWN_TICK {
            continue;
        }
        match strokes.last_mut() {
            Some(last) if last.end == start && last.take == take => last.end = end,
            _ => strokes.push(Stroke { start, end, take }),
        }
    }
    strokes
}

/// Notes are not cut where one take ends and another one goes on.
fn check_comps(clip: &Clip) -> Result<(), EditError> {
    match clip.kind {
        TrackKind::Instrument => Err(EditError::WrongKind(
            "takes of notes cannot be put together; choose a whole take",
        )),
        _ => Ok(()),
    }
}

/// A region that gets the takes between two times of the timeline.
struct Place {
    clip: Clip,
    from: Ticks,
    until: Ticks,
}

impl Place {
    fn is_reached_by(&self, (start, end): (Ticks, Ticks)) -> bool {
        start < self.until && self.from < end
    }
}

/// What becomes of the passes of a recording.
struct Places {
    /// The regions that get them as takes. If there are none, the passes lie apart.
    hosts: Vec<Place>,
    /// Regions of something else that have to be muted for that.
    in_the_way: Vec<ClipId>,
    /// They lie apart in front of all others that begin before this, and those stay as they are.
    in_front_until: Option<Ticks>,
}

/// Whether nothing was played twice.
fn lie_apart(mut passes: Vec<(Ticks, Ticks)>) -> bool {
    passes.sort_unstable();
    passes.windows(2).all(|pair| pair[0].1 <= pair[1].0)
}

/// A take of a recording that a region has got already.
struct MadeTake {
    folder: TakeFolderId,
    pass: usize,
    stroke: Stroke,
    tempo: crate::TempoMap,
    /// The frame of the file, before rounding.
    beat_zero: f64,
}

impl Clip {
    /// A fresh take must run forwards at recorded speed. Like a loop, a region with a
    /// different clock cannot host that take.
    fn can_hold_takes(&self) -> bool {
        self.looped == Loop::Off && !self.reverse && self.stretch == 1.
    }

    /// A take folder has one set of playback settings for all recordings.
    /// Compare before moving parallel recordings onto their common track.
    pub fn check_take_settings(&self, base: &Clip) -> Result<(), EditError> {
        if self.kind != TrackKind::Audio {
            return Err(EditError::WrongKind("choose audio recordings to pack"));
        }
        if self.chosen.is_some() {
            return Err(EditError::Impossible(
                "a take folder cannot lie in another one; unpack it first",
            ));
        }
        if self.reverse {
            return Err(EditError::Impossible(
                "turn off Reverse before packing takes",
            ));
        }
        if self.looped != Loop::Off {
            return Err(EditError::Impossible("turn off Loop before packing takes"));
        }
        for (differs, advice) in [
            (
                self.stretch != base.stretch,
                "match Stretch (stretch_percent)",
            ),
            (self.gain_db != base.gain_db, "match Gain (gain_db)"),
            (
                self.follow_tempo != base.follow_tempo,
                "match Follow Tempo (follow_tempo)",
            ),
            (
                self.transpose != base.transpose,
                "match Transpose (transpose)",
            ),
            (
                self.fine_tune != base.fine_tune,
                "match Fine Tune (fine_tune)",
            ),
        ] {
            if differs {
                return Err(EditError::Impossible(advice));
            }
        }
        Ok(())
    }
}

impl Editor {
    /// Adds what was recorded to a track of audio. Every region that it overlaps becomes a
    /// take folder with the new takes, and plays the last one of them; so does a
    /// recording that went round in a cycle. Where nothing was recorded, nothing
    /// changes. Returns the regions that play it.
    pub fn record_takes(
        &mut self,
        track: TrackId,
        new: &NewTakes,
        name: &str,
    ) -> Result<Vec<ClipId>, EditError> {
        self.record_takes_over(
            track,
            new,
            name,
            &new.bpm.into(),
            OverlappingAudio::TakeFolder,
        )
    }

    /// The same with the clock that ran during the recording, even if somebody has since
    /// edited it, and with what was chosen when it began.
    pub fn record_takes_over(
        &mut self,
        track: TrackId,
        new: &NewTakes,
        name: &str,
        tempo: &crate::TempoMap,
        overlapping: OverlappingAudio,
    ) -> Result<Vec<ClipId>, EditError> {
        self.place_recording(track, new, name, tempo, overlapping, MAX_TIME, None)
    }

    /// `sung_until` is where the passes ended by the clock that ran. If the song has become
    /// faster since, they reach over what nobody sang over. That stays as it is and on top, as
    /// if the tempo had changed a moment later.
    ///
    /// Of a punch, `complete_until` is how far the passes go that were not stopped, or the left
    /// edge if there is none. What they overlap was intended, however short it is, and nothing
    /// behind the recording changes.
    #[expect(clippy::too_many_arguments, reason = "only the recording knows them")]
    pub fn place_recording(
        &mut self,
        track: TrackId,
        new: &NewTakes,
        name: &str,
        tempo: &crate::TempoMap,
        overlapping: OverlappingAudio,
        sung_until: Ticks,
        complete_until: Option<Ticks>,
    ) -> Result<Vec<ClipId>, EditError> {
        self.edit(ChangeKind::Edit, "Record", |editor| {
            check_kind(editor.find_track(track)?, TrackKind::Audio)?;
            if new.takes.is_empty() {
                return Err(EditError::OutOfRange("the recording is empty"));
            }
            if new.frames == 0
                || new.takes.iter().any(|t| {
                    !(0..MAX_TIME).contains(&t.start)
                        || t.end <= t.start
                        || !t.frame.is_finite()
                        || t.frame >= new.frames as f64
                })
            {
                return Err(EditError::OutOfRange(
                    "check the length and start of the recording",
                ));
            }
            let passes: Vec<_> = (new.takes.iter())
                .map(|take| (take.start, take.end))
                .collect();
            let places = editor.places(track, &passes, overlapping, sung_until, complete_until);
            if let Some(until) = places.in_front_until {
                let others = editor.project.clips_on(track).filter(|clip| !clip.muted);
                let starts = others.map(|clip| clip.start);
                let starts: BTreeSet<_> = starts.filter(|start| *start < until).collect();
                let mut clips = Vec::new();
                for clip in editor.add_apart(track, new, name, tempo)? {
                    clips.extend(editor.bring_to_front(clip, &starts, until)?);
                }
                return Ok(clips);
            }
            for clip in places.in_the_way {
                editor.mute_clips(&[clip], true)?;
            }
            if places.hosts.is_empty() {
                return editor.add_apart(track, new, name, tempo);
            }
            editor.add_takes(&places.hosts, new)
        })
    }

    /// The numbers that these passes will have as takes if the recording stops now, each from its
    /// start to its end. `None` for one that gets a region without takes. The others are those of
    /// [`Self::place_recording`].
    pub fn take_numbers(
        &self,
        track: TrackId,
        passes: &[(Ticks, Ticks)],
        overlapping: OverlappingAudio,
        complete_until: Option<Ticks>,
    ) -> Vec<Option<usize>> {
        // The clock still runs, so all of it was sung.
        let hosts = self
            .places(track, passes, overlapping, MAX_TIME, complete_until)
            .hosts;
        if hosts.is_empty() {
            let is_folder = !lie_apart(passes.to_vec());
            let numbers = 1..=passes.len();
            return numbers.map(|it| is_folder.then_some(it)).collect();
        }
        let mut numbers = vec![None; passes.len()];
        // As in `add_takes`: the two halves of a split folder share a take, copies do not.
        let mut made = BTreeMap::new();
        for place in &hosts {
            let clip = &place.clip;
            let folder = clip.chosen.map(|it| it.folder).ok_or(clip.id);
            let (last, made) = made.entry(folder).or_insert_with(|| {
                let of_each_pass: Vec<Vec<(usize, f64)>> = vec![Vec::new(); passes.len()];
                (self.project.takes_ever(clip), of_each_pass)
            });
            for (pass, &range) in passes.iter().enumerate() {
                if !place.is_reached_by(range) {
                    continue;
                }
                let at = clip.source_at(clip.start, range.0 as f64);
                let made = &mut made[pass];
                let is_same = |it: &&(usize, f64)| (it.1 - at).abs() < TICKS_PER_SHOWN_TICK as f64;
                let number = match made.iter().find(is_same) {
                    Some((number, _)) => *number,
                    None => {
                        *last += 1;
                        made.push((*last, at));
                        *last
                    }
                };
                numbers[pass] = numbers[pass].max(Some(number));
            }
        }
        numbers
    }

    /// Adds regions that have nothing to do with the others: a take folder for passes that
    /// lie over each other, or else a region for each.
    fn add_apart(
        &mut self,
        track: TrackId,
        new: &NewTakes,
        name: &str,
        tempo: &crate::TempoMap,
    ) -> Result<Vec<ClipId>, EditError> {
        let mut takes = new.takes.clone();
        takes.sort_by_key(|take| take.start);
        if lie_apart(takes.iter().map(|take| (take.start, take.end)).collect()) {
            let takes = takes.iter();
            return takes
                .map(|t| self.add_take(track, new, t, name, tempo))
                .collect();
        }
        let (first, others) = new.takes.split_first().expect("there are several");
        let clip = self.add_take(track, new, first, name, tempo)?;
        self.settle();
        let place = Place {
            clip: self.find_clip(clip)?,
            from: takes[0].start,
            until: takes
                .iter()
                .map(|take| take.end)
                .max()
                .unwrap_or(0)
                .min(MAX_TIME),
        };
        let others = NewTakes {
            takes: others.to_vec(),
            ..new.clone()
        };
        self.add_takes(&[place], &others)?;
        Ok(vec![clip])
    }

    /// Of regions that overlap, the one that begins last is heard, in every version of Moss.
    /// So this one begins again wherever one of the others does, up to where singing stopped.
    fn bring_to_front(
        &mut self,
        clip: ClipId,
        starts: &BTreeSet<Ticks>,
        until: Ticks,
    ) -> Result<Vec<ClipId>, EditError> {
        let mut parts = vec![clip];
        let mut rest = self.find_clip(clip)?;
        let start = rest.start;
        // Rounding the stop to a source tick must not change which starts were sung over.
        let end = rest.end().min(until);
        let starts = starts.range(start + 1..);
        let mut tail = None;
        let mut trim_tail = None;
        if rest.end() > end
            && starts
                .clone()
                .next()
                .is_some_and(|&at| end - at >= TICKS_PER_SHOWN_TICK)
            && rest.can_split_at(until)
        {
            let cut = rest.to_source(until);
            let at = rest.edge_at(cut);
            let covered = self.project.clips_on(rest.track).any(|other| {
                !other.muted
                    && other.start < until
                    && other.start <= at
                    && other.repeats_until > at
                    && other.height() > rest.height()
            });
            if covered {
                // A new region here would stop a loop that plays until the next region.
                if rest.end() - at < TICKS_PER_SHOWN_TICK
                    || self.project.clips_on(rest.track).any(|other| {
                        other.looped == Loop::UntilNext
                            && other.start < at
                            && other.repeats_until > at.max(other.end())
                    })
                {
                    trim_tail = Some(cut);
                } else {
                    // Split while the recording still lies underneath, so its tail stays there.
                    tail = Some(self.split_in_source(vec![(rest, cut)])?[0]);
                    rest = self.find_clip(clip)?;
                }
            }
        }
        for &at in starts {
            if end - at < TICKS_PER_SHOWN_TICK || !rest.can_split_at(at) {
                continue;
            }
            let mut cut = rest.to_source(at);
            // Rounding must not put it before the other one, and so under it.
            while rest.edge_at(cut) < at {
                cut += 1;
            }
            // Nobody would see a part that is so short. It begins a little later instead.
            if at - rest.start < TICKS_PER_SHOWN_TICK {
                self.cut_left(&rest, cut);
            } else {
                parts.push(self.split_in_source(vec![(rest, cut)])?[0]);
            }
            self.settle();
            rest = self.find_clip(parts[parts.len() - 1])?;
            let placement = Placement {
                layer: self.layer_at(rest.track, rest.start, &[rest.id]),
                ..rest.placement()
            };
            self.put(rest.id, Field::LAYER_OFFSET, Value::Unset);
            self.put(rest.id, Field::PLACEMENT, placement);
            self.settle();
            rest = self.find_clip(rest.id)?;
        }
        if let Some(cut) = trim_tail
            && rest.start > start
            && cut > rest.source_start
        {
            self.put(rest.id, Field::RIGHT, cut);
            self.settle();
            self.put_fallback(rest.id)?;
        }
        parts.extend(tail);
        Ok(parts)
    }

    /// A region for a single take.
    fn add_take(
        &mut self,
        track: TrackId,
        new: &NewTakes,
        take: &NewTake,
        name: &str,
        tempo: &crate::TempoMap,
    ) -> Result<ClipId, EditError> {
        let at = match self.project.tempo() == tempo {
            true => self.project.bars().at(take.start).start,
            // Somebody has changed the tempo. It still begins where it was sung.
            false => take.start,
        };
        // Keep the clock for the whole file (the edges can be pulled out),
        // but do not copy the rest of the song into every take.
        let end_frame = tempo.frames_at(take.start as f64) + new.frames as f64 - take.frame;
        let end = tempo.tick_at(end_frame).ceil() as Ticks;
        let tempo = tempo.from(at, end.min(MAX_TIME));
        let beat_zero = take.frame - tempo.frames_at((take.start - at) as f64);
        let source = self.put_recording(RecordingBirth {
            file: new.file,
            frames: new.frames,
            beat_zero: beat_zero.round() as i64,
            bpm: tempo.first().get(),
            author: self.me,
        });
        // Set both edges before showing the file. Near the end of the project
        // the whole file would slide left to fit, losing the start of the pass.
        let first = take.start - at;
        let length = (take.end.min(MAX_TIME) - take.start) as f64;
        self.put_tempo(source, &tempo);
        let last = match (tempo.constant(), self.project.tempo().constant()) {
            (Some(old), Some(now)) => first + (length * old.get() / now.get()).round() as Ticks,
            _ => {
                let song = self.project.tempo();
                let frames = song.frames_at(take.end.min(MAX_TIME) as f64)
                    - song.frames_at(take.start as f64);
                tempo
                    .tick_at(tempo.frames_at(first as f64) + frames)
                    .round() as Ticks
            }
        };
        let placement = Placement {
            track,
            sound_from: track,
            source_tick: first,
            at: take.start,
            layer: self.layer_at(track, take.start, &[]),
        };
        let clip = ClipId(self.new_id());
        self.put(clip, Field::BIRTH, Birth::Clip);
        self.put(clip, Field::SOURCE, Value::Object(source.0));
        self.put(clip, Field::PLACEMENT, placement);
        self.put(clip, Field::NAME, name);
        self.put(clip, Field::LEFT, first);
        self.put(clip, Field::RIGHT, last);
        self.settle();
        Ok(clip)
    }

    /// Whether a region that begins in this range and goes on behind it cannot hold a take.
    /// It would have to be muted as a whole, and nothing outside of a punch may change.
    fn punch_has_no_host(
        &self,
        track: TrackId,
        (start, end): (Ticks, Ticks),
        complete_until: Option<Ticks>,
    ) -> bool {
        self.project.clips_on(track).any(|clip| {
            !clip.muted
                && !clip.can_hold_takes()
                && start < clip.start
                && end - clip.start >= TICKS_PER_SHOWN_TICK
                && clip.repeats_until - end > TICKS_PER_SHOWN_TICK
                && !self.has_just_begun(clip, (start, end), complete_until)
        })
    }

    /// Somebody who stops shortly after the next region has begun does not
    /// want to lose its beginning. A take would also bring the fades and the
    /// sound of that region to all that was recorded before it.
    fn has_just_begun(
        &self,
        clip: &Clip,
        (start, end): (Ticks, Ticks),
        complete_until: Option<Ticks>,
    ) -> bool {
        let bar = self.project.bars().at(clip.start).signature.bar_length();
        // Rounding can put its beginning a little behind that of the recording.
        let least = match clip.can_hold_takes() {
            true => TICKS_PER_SHOWN_TICK,
            false => 1,
        };
        let is_intended =
            complete_until.is_some_and(|until| until - clip.start >= TICKS_PER_SHOWN_TICK);
        !is_intended
            && clip.start - start >= least
            && clip.repeats_until - end > TICKS_PER_SHOWN_TICK
            && end - clip.start < bar
    }

    /// Which regions get the passes of a recording: all that it overlaps, but for one that has
    /// just begun when it stops, at `sung_until` or before. Together they cover all of it.
    /// Changes nothing, because the window also asks while the recording goes on.
    fn places(
        &self,
        track: TrackId,
        passes: &[(Ticks, Ticks)],
        overlapping: OverlappingAudio,
        sung_until: Ticks,
        complete_until: Option<Ticks>,
    ) -> Places {
        let mut in_the_way = Vec::new();
        let start = passes.iter().map(|pass| pass.0).min().unwrap_or(0);
        let end = passes.iter().map(|pass| pass.1).max().unwrap_or(0);
        let end = end.min(MAX_TIME);
        let reach = end.min(sung_until);
        if overlapping == OverlappingAudio::NewRegion
            || complete_until.is_some()
                && self.punch_has_no_host(track, (start, reach), complete_until)
        {
            return Places {
                hosts: Vec::new(),
                in_the_way,
                in_front_until: Some(reach),
            };
        }
        let is_under = |clip: &&Clip| {
            let until = clip.repeats_until.max(clip.end()).min(end);
            // Less can be left by rounding, and nobody would see it.
            !clip.muted && until - clip.start.max(start) >= TICKS_PER_SHOWN_TICK
        };
        let mut under: Vec<_> = (self.project.clips_on(track))
            .filter(is_under)
            .cloned()
            .collect();
        under.sort_by_key(Clip::height);
        let mut places: Vec<Place> = Vec::new();
        let mut hidden = Vec::new();
        for clip in under {
            if self.has_just_begun(&clip, (start, reach), complete_until) {
                continue;
            }
            let separate = !clip.can_hold_takes();
            if separate && clip.start > start {
                // It can lie between a pass that began late and one that stopped early.
                let mut passes = passes.iter();
                if passes.any(|&(from, to)| from < clip.repeats_until && clip.start < to) {
                    in_the_way.push(clip.id);
                }
                continue;
            }
            if separate {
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
            // Moving just the top region left would bring its neighbours
            // to the front. Extend the stack together, bottom first, so
            // their tails keep the same order against regions further on.
            let original = first.from;
            first.from = start;
            let mut stack = Vec::new();
            for mut place in hidden.into_iter().filter(|p| p.from == original) {
                place.from = start;
                place.until = first.until;
                stack.push(place);
            }
            places.splice(0..0, stack);
        }
        Places {
            hosts: places,
            in_the_way,
            in_front_until: None,
        }
    }

    /// Adds takes to regions, which grow if necessary, and lets them play the last
    /// one of them wherever there is one. Returns those that have got one.
    fn add_takes(&mut self, places: &[Place], new: &NewTakes) -> Result<Vec<ClipId>, EditError> {
        let (mut made, mut below) = (Vec::new(), 0);
        let mut clips = Vec::new();
        for place in places {
            // Between the passes of a recording that began late in the cycle, there can be
            // regions that none of them has reached.
            let mut passes = new.takes.iter().map(|take| (take.start, take.end));
            if passes.any(|pass| place.is_reached_by(pass)) {
                self.add_takes_to(place, new, below, &mut made)?;
                clips.push(place.clip.id);
            }
            below = self.find_clip(place.clip.id)?.start;
        }
        Ok(clips)
    }

    /// `below` is where the region before it begins, which it may lie on. `made` has the
    /// takes of this recording until now.
    fn add_takes_to(
        &mut self,
        place: &Place,
        new: &NewTakes,
        below: Ticks,
        made: &mut Vec<MadeTake>,
    ) -> Result<(), EditError> {
        self.make_take_folder(&place.clip)?;
        self.settle();
        let clip = self.find_clip(place.clip.id)?;
        let (folder, choice) = self.find_takes(&clip)?;
        let mut parts = folder.parts(choice);

        // What is not stretched keeps to the seconds of the region, whatever the
        // tempo was.
        let zero = clip.start - clip.source_start;
        // In frames. A split rounds the start of the right half to a tick of the song.
        let song = self.project.tempo();
        let tick = song.frames_between(clip.start, clip.start + 1);
        let mut recorded = Vec::new();
        for (pass, take) in new.takes.iter().enumerate() {
            let start = clip.source_at(clip.start, take.start as f64);
            let length = match clip.time.ratio() {
                Some(ratio) => (take.end.min(MAX_TIME) - take.start) as f64 / ratio,
                None => clip.source_at(clip.start, take.end.min(MAX_TIME) as f64) - start,
            };
            let tempo = if clip.follow_tempo {
                let song = self.project.tempo();
                let end = song
                    .tick_at(song.frames_at(take.start as f64) + new.frames as f64 - take.frame)
                    .ceil() as Ticks;
                song.recording(zero, take.start, end.min(MAX_TIME))
            } else {
                folder.tempo.clone()
            };
            let beat_zero = take.frame - tempo.frames_at(start);
            let birth = RecordingBirth {
                file: new.file,
                frames: new.frames,
                beat_zero: beat_zero.round() as i64,
                bpm: tempo.first().get(),
                author: self.me,
            };
            let (start, end) = (start.round() as Ticks, (start + length).round() as Ticks);
            if start < clip.to_source(place.until) && clip.to_source(place.from) < end {
                let near = |a: Ticks, b: Ticks| (a - b).abs() < TICKS_PER_SHOWN_TICK;
                // The other half of a region that was split may have it already. If one
                // of them was moved since, however little, it needs the file from another
                // frame on, or would repeat or skip some of it.
                let same = made.iter().find(|other| {
                    (other.folder, other.pass) == (folder.id, pass)
                        && near(other.stroke.start, start)
                        && near(other.stroke.end, end)
                        && (other.beat_zero - beat_zero).abs() < tick
                        && other.tempo == tempo
                });
                if let Some(other) = same {
                    recorded.push(other.stroke);
                    continue;
                }
                let source = self.put_recording(birth);
                self.put_tempo(source, &tempo);
                let id = self.put_take(folder.id, source, (start, end));
                let stroke = Stroke {
                    start,
                    end,
                    take: Some(id),
                };
                recorded.push(stroke);
                made.push(MadeTake {
                    folder: folder.id,
                    pass,
                    stroke,
                    tempo,
                    beat_zero,
                });
            }
        }

        // What was cut off must not come out where the region grows.
        let (mut first, mut last) = (clip.source_start, clip.source_end);
        if place.from < clip.start {
            cover(&mut parts, -MAX_TIME, first, None);
            first = clip.to_source(place.from);
            // Rounding must not put it before the one that it lies on, and so under it.
            while clip.to_timeline(first) < below {
                first += 1;
            }
        }
        if place.until > clip.end() {
            cover(&mut parts, last, MAX_TIME, None);
            last = clip.to_source(place.until);
        }
        self.settle();
        // The last frame can fall just short of the rounded punch end. Leave
        // the old take playing wherever the new file has no sound.
        if let Some(folder) = self.project.takes_of(&clip) {
            for stroke in recorded.iter().filter_map(|s| folder.usable(s)) {
                cover(&mut parts, stroke.start, stroke.end, stroke.take);
            }
        }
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
            // Only a new pass can win by the rounding allowance. Otherwise
            // the old audio can swallow a punch one displayed tick long.
            recorded
                .last()
                .is_some_and(|last| last.take == Some(part.take))
                && part.start <= first + TICKS_PER_SHOWN_TICK
                && part.end >= last - TICKS_PER_SHOWN_TICK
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
        let tempo = recording
            .ok_or(EditError::WrongKind("a recording is missing"))?
            .tempo
            .clone();
        let bpm = tempo.first();
        let folder = self.folder_for(clip);
        self.put(folder, Field::BIRTH, Birth::TakeFolder { bpm: bpm.get() });
        self.put_tempo(folder, &tempo);
        let edges = (clip.source_start, clip.source_end);
        let take = TakeId(ObjectId::original_take(folder.0));
        self.put_take_as(take, folder, clip.source, edges);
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
        edges: (Ticks, Ticks),
    ) -> TakeId {
        let take = TakeId(self.new_id());
        self.put_take_as(take, folder, source, edges);
        take
    }

    fn put_take_as(
        &mut self,
        take: TakeId,
        folder: TakeFolderId,
        source: SourceId,
        (start, end): (Ticks, Ticks),
    ) {
        self.put(take, Field::BIRTH, Birth::Take { folder });
        self.put(take, Field::SOURCE, Value::Object(source.0));
        self.put(take, Field::LEFT, start);
        self.put(take, Field::RIGHT, end);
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
    pub(super) fn put_choice(&mut self, clip: ClipId, choice: Choice) -> Result<(), EditError> {
        self.put(clip, Field::TAKE, Value::Object(choice.into()));
        if let Value::Object(notes) = *self.document.value(choice.into(), Field::NOTES) {
            self.put(clip, Field::SOURCE, Value::Object(notes));
        }
        self.settle();
        self.put_fallback(clip)
    }

    pub(crate) fn put_fallback(&mut self, clip: ClipId) -> Result<(), EditError> {
        // A Moss without take folders plays one recording: the one that is heard
        // for the longest time.
        let region = self.find_clip(clip)?;
        if region.chosen.is_none() {
            return Ok(());
        }
        let mut times: BTreeMap<SourceId, Ticks> = BTreeMap::new();
        for section in self.project.sections(&region) {
            *times.entry(section.source).or_default() += section.end - section.start;
        }
        if let Some((source, _)) = times.iter().max_by_key(|(source, time)| (**time, **source)) {
            self.put(clip, Field::SOURCE, Value::Object(source.0));
        }
        Ok(())
    }

    // The halves of a split, and aliases, can hear different parts of a comp.
    fn update_comp_players(
        &mut self,
        folder: TakeFolderId,
        only: Option<CompId>,
    ) -> Result<(), EditError> {
        let players = self.project.clips().filter_map(|clip| {
            let chosen = clip.chosen?;
            let Choice::Comp(id) = chosen.choice else {
                return None;
            };
            (chosen.folder == folder && only.is_none_or(|comp| comp == id)).then_some(clip.id)
        });
        for clip in players.collect::<Vec<_>>() {
            self.put_fallback(clip)?;
        }
        Ok(())
    }

    // ---- choosing --------------------------------------------------------

    /// What a take folder plays from now on, with the other microphones of the same
    /// performance on Quantize Locked tracks. Other copies of the folder stay as they are.
    pub fn choose_take(&mut self, clip: ClipId, choice: Choice) -> Result<(), EditError> {
        let clip = self.find_clip(clip)?;
        let (folder, _) = self.find_takes(&clip)?;
        if !folder.choices().any(|other| other == choice) {
            return Err(EditError::Impossible("this take has been deleted"));
        }
        self.check_player(&clip)?;
        let label = format!("Select {}", folder.name_of(choice));
        self.edit(ChangeKind::Edit, &label, |editor| {
            if clip.pinned.is_some() {
                // It is a version of the take that was chosen before.
                editor.put(clip.id, Field::VERSION, Value::Unset);
            }
            if clip.chosen.is_some_and(|c| c.choice != choice) {
                editor.keep_playing_take(&clip);
            }
            let partners = editor.partners_in_choice(&clip, None, &folder.parts(choice))?;
            editor.choose_along(&partners, &folder, choice)?;
            editor.put_choice(clip.id, choice)?;
            editor.share_markers(&clip, &partners)
        })
    }

    fn choose_along(
        &mut self,
        partners: &[Partner],
        folder: &TakeFolder,
        choice: Choice,
    ) -> Result<(), EditError> {
        for partner in partners.iter().filter(|p| p.clip.chosen.is_some()) {
            let wanted = self.same_choice(partner, folder, choice)?;
            self.put_choice(partner.clip.id, wanted)?;
        }
        Ok(())
    }

    /// The take of another microphone for a choice in this folder, or its comp, which is
    /// made if there is none.
    fn same_choice(
        &mut self,
        partner: &Partner,
        folder: &TakeFolder,
        choice: Choice,
    ) -> Result<Choice, EditError> {
        let (theirs, _) = self.find_takes(&partner.clip)?;
        if let (Choice::Take(_), [part]) = (choice, &partner.after[..]) {
            return Ok(Choice::Take(part.take));
        }
        let index = |id| {
            folder
                .comps
                .iter()
                .position(|comp| Choice::Comp(comp.id) == id)
        };
        let index = index(choice).unwrap_or(0);
        let same = theirs.comps.iter().enumerate();
        let same = same.filter(|(_, comp)| theirs.is_same_comp(&comp.parts, &partner.after));
        // Two comps can be equal until somebody goes on with one of them.
        let nearest = same.min_by_key(|(i, _)| i.abs_diff(index));
        let comp = match nearest {
            Some((_, comp)) => comp.id,
            None => self.put_comp(theirs.id, &partner.after),
        };
        self.settle();
        Ok(Choice::Comp(comp))
    }

    /// Chooses parts of takes, later ones over earlier ones. If the region plays a
    /// whole take, that becomes a new comp first. Returns the comp. Other microphones of
    /// the same performance on Quantize Locked tracks get the same parts.
    pub fn comp(&mut self, clip: ClipId, strokes: &[Stroke]) -> Result<Choice, EditError> {
        self.edit(ChangeKind::Edit, "Comp Takes", |editor| {
            let clip = editor.find_clip(clip)?;
            let (folder, choice) = editor.find_takes(&clip)?;
            check_comps(&clip)?;
            let before = folder.parts(choice);
            let mut parts = before.clone();
            if (strokes.iter().filter_map(|stroke| stroke.take)).any(|id| folder.take(id).is_none())
            {
                return Err(EditError::Impossible("this take has been deleted"));
            }
            let usable: Vec<_> = strokes.iter().filter_map(|it| folder.usable(it)).collect();
            for stroke in &usable {
                cover(&mut parts, stroke.start, stroke.end, stroke.take);
            }
            if parts == before {
                return Ok(choice);
            }
            let partners = editor.partners_in_choice(&clip, Some(&before), &parts)?;
            // The others are only told what is new. If this one says more, a comp that
            // somebody else makes at the same moment covers it differently there.
            let strokes = match partners.is_empty() {
                true => usable,
                false => strokes_between(&before, &parts),
            };
            let comp = editor.put_strokes(&clip, &folder, choice, strokes)?;
            let mut made = BTreeMap::from([(folder.id, comp)]);
            let goes_on = matches!(choice, Choice::Comp(_));
            for partner in partners.iter().filter(|p| p.clip.chosen.is_some()) {
                editor.comp_along(partner, goes_on, &mut made)?;
            }
            editor.share_markers(&clip, &partners)?;
            Ok(Choice::Comp(comp))
        })
    }

    fn put_strokes(
        &mut self,
        clip: &Clip,
        folder: &TakeFolder,
        choice: Choice,
        strokes: Vec<Stroke>,
    ) -> Result<CompId, EditError> {
        let comp = match choice {
            Choice::Take(_) => self.put_comp(folder.id, &folder.parts(choice)),
            Choice::Comp(comp) => comp,
        };
        for stroke in strokes {
            self.put_stroke(comp, stroke);
        }
        self.put(clip.id, Field::TAKE, Value::Object(comp.0));
        self.settle();
        self.update_comp_players(folder.id, Some(comp))?;
        Ok(comp)
    }

    /// Another microphone that was together with the first one goes on with its comp. One
    /// that played something else gets a new one, and what it had stays in the folder.
    fn comp_along(
        &mut self,
        Partner {
            clip,
            before,
            after,
            ..
        }: &Partner,
        goes_on: bool,
        made: &mut BTreeMap<TakeFolderId, CompId>,
    ) -> Result<(), EditError> {
        let (folder, choice) = self.find_takes(clip)?;
        let now = folder.parts(choice);
        let strokes = strokes_between(&now, after);
        if strokes.is_empty() {
            return Ok(());
        }
        let is_comp = matches!(choice, Choice::Comp(_));
        let is_along = goes_on && is_comp && folder.is_same_comp(&now, before);
        if !is_along || made.contains_key(&folder.id) {
            return self.choose_new_comp(clip, folder.id, after, made);
        }
        let comp = self.put_strokes(clip, &folder, choice, strokes)?;
        made.insert(folder.id, comp);
        Ok(())
    }

    /// The halves of a split region share the comps of their folder, so they get one.
    fn choose_new_comp(
        &mut self,
        clip: &Clip,
        folder: TakeFolderId,
        parts: &[CompPart],
        made: &mut BTreeMap<TakeFolderId, CompId>,
    ) -> Result<(), EditError> {
        let comp = *(made.entry(folder)).or_insert_with(|| self.put_comp(folder, parts));
        self.settle();
        self.put_choice(clip.id, Choice::Comp(comp))
    }

    /// Makes a comp that sounds like what the region plays now, and chooses it. So do the
    /// other microphones of the performance.
    pub fn new_comp(&mut self, clip: ClipId) -> Result<Choice, EditError> {
        self.edit(ChangeKind::Edit, "New Comp", |editor| {
            let clip = editor.find_clip(clip)?;
            let (folder, choice) = editor.find_takes(&clip)?;
            check_comps(&clip)?;
            let parts = folder.parts(choice);
            let partners = editor.partners_in_choice(&clip, Some(&parts), &parts)?;
            let mut made = BTreeMap::new();
            editor.choose_new_comp(&clip, folder.id, &parts, &mut made)?;
            let comp = Choice::Comp(made[&folder.id]);
            for Partner { clip, after, .. } in partners.iter().filter(|p| p.clip.chosen.is_some()) {
                let (theirs, _) = editor.find_takes(clip)?;
                editor.choose_new_comp(clip, theirs.id, after, &mut made)?;
            }
            editor.share_markers(&clip, &partners)?;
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
            if name.is_some() && matches!(choice, Choice::Comp(_)) {
                editor.put(choice, Field::MADE_FOR, Value::Unset);
            }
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
            let folder = folder
                .filter(|f| f.choices().any(|c| c == choice))
                .or_else(|| {
                    editor
                        .project
                        .with_deleted
                        .values()
                        .find(|f| f.choices().any(|c| c == choice))
                });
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
            // A comp that uses the deleted take changes too. Let the other
            // microphones follow its replacement without deleting their takes.
            let affected = |played: Choice| {
                if played == choice {
                    return Some(next);
                }
                let (Choice::Take(take), Choice::Comp(_)) = (choice, played) else {
                    return None;
                };
                folder
                    .parts(played)
                    .iter()
                    .any(|part| part.take == take)
                    .then_some(played)
            };
            let players: Vec<_> = (editor.project.clips())
                .filter_map(|clip| {
                    let chosen = clip.chosen.filter(|c| c.folder == folder.id)?;
                    Some((clip.id, affected(chosen.choice)?))
                })
                .collect();
            editor.put(choice, Field::DELETED, true);
            editor.settle();
            for (id, replacement) in players {
                let clip = editor.find_clip(id)?;
                editor.check_player(&clip)?;
                // An alias plays the notes of the deleted take until this is written.
                if folder.kind == TrackKind::Instrument {
                    editor.put(id, Field::VERSION, Value::Unset);
                    editor.put_choice(id, replacement)?;
                    continue;
                }
                // Others go along where they can. This must not keep a take from being
                // deleted.
                let parts = editor.find_takes(&clip)?.0.parts(replacement);
                let partners = editor.partners_in_choice(&clip, None, &parts);
                editor.choose_along(&partners.unwrap_or_default(), &folder, replacement)?;
                editor.put_choice(id, replacement)?;
            }
            // A comp can still be selected while what it plays has changed.
            if matches!(choice, Choice::Take(_)) {
                editor.update_comp_players(folder.id, None)?;
            }
            Ok(())
        })
    }

    // ---- back to regions -------------------------------------------------

    /// Makes ordinary regions of what take folders play. The other takes are no
    /// longer there; Undo brings them back.
    pub fn flatten_takes(&mut self, clips: &[ClipId]) -> Result<Vec<ClipId>, EditError> {
        let label = title(
            clips.len(),
            "Flatten Take Folder",
            "Flatten {n} Take Folders",
        );
        self.edit(ChangeKind::Edit, &label, |editor| {
            let mut parts = Vec::new();
            let clips = editor.find_clips(clips)?;
            for clip in &clips {
                match clip.chosen {
                    Some(_) => parts.extend(editor.flatten(clip)?),
                    None => parts.push(clip.id),
                }
            }
            editor.drop_copied_comps(&clips);
            Ok(parts)
        })
    }

    fn flatten(&mut self, clip: &Clip) -> Result<Vec<ClipId>, EditError> {
        let sections = self.project.sections(clip);
        let Some((first, others)) = sections.split_first() else {
            return Err(EditError::Impossible("this comp is silent everywhere"));
        };
        if clip.looped != Loop::Off
            && (!others.is_empty()
                || first.start != clip.source_start
                || first.end != clip.source_end)
        {
            return Err(EditError::Impossible(
                "Switch off the loop first. Flattening would change what repeats.",
            ));
        }
        let folder = self.project.takes_of(clip).cloned();
        let mut regions = vec![clip.id];
        for section in others {
            let place = section.start as u64;
            let part = self.bear_once(Made::Flattened, &[clip.id.0], place, Birth::Clip);
            let part = ClipId(part);
            self.copy_values(clip.id.0, part.0, &[Field::BIRTH, Field::DELETED]);
            self.put_section(clip, part, section);
            regions.push(part);
        }
        self.put_section(clip, clip.id, first);
        for (i, (section, &part)) in sections.iter().zip(&regions).enumerate() {
            if let Some(folder) = &folder
                && let Some(take) = section.take.and_then(|id| folder.take(id))
            {
                self.put(part, Field::NAME, take.name.as_str());
            }
            // As the seam of the comp.
            if (sections.get(i + 1)).is_some_and(|next| next.start == section.end) {
                self.put(part, Field::COMP_SEAM, true);
                self.put(part, Field::FADE_OUT, SEAM_MS);
                self.put(part, Field::FADE_TYPE, crate::FadeType::X as i64);
            }
        }
        Ok(regions)
    }

    /// A new region that plays a recording, or a part of it, where `clip` would play it.
    pub(crate) fn show_section(&mut self, clip: &Clip, section: &Section) -> ClipId {
        let region = ClipId(self.new_id());
        self.put(region, Field::BIRTH, Birth::Clip);
        let skipped = [
            Field::BIRTH,
            Field::DELETED,
            Field::LOOP,
            Field::LEFT_FRACTION,
            Field::RIGHT_FRACTION,
            Field::PASS_LENGTH,
        ];
        self.copy_values(clip.id.0, region.0, &skipped);
        self.put_section(clip, region, section);
        // It lies above what covers `clip` there.
        self.put(region, Field::LAYER_OFFSET, Value::Unset);
        let at = clip.edge_at(section.start);
        let placement = Placement {
            source_tick: section.start,
            at,
            layer: self.layer_at(clip.track, at, &[]),
            ..clip.placement()
        };
        self.put(region, Field::PLACEMENT, placement);
        region
    }

    /// Makes an ordinary region of `to`, which looks like `clip`.
    fn put_section(&mut self, clip: &Clip, to: ClipId, section: &Section) {
        self.put(to, Field::TAKE, Value::Unset);
        let source = Value::Object(section.source.0);
        match clip.kind {
            // Both, or a region that somebody records into at the same time could lose the
            // take that it plays: it would get the new notes, but no folder.
            TrackKind::Instrument => self.put_again(to.0, Field::SOURCE, source),
            _ => self.put(to, Field::SOURCE, source),
        }
        self.put(to, Field::LEFT, section.start);
        self.put(to, Field::RIGHT, section.end);
        let at = clip.edge_at(section.start);
        let mut placement = Placement {
            source_tick: section.start,
            at,
            ..clip.placement()
        };
        let mut inner = Vec::new();
        if section.start > clip.source_start {
            let (offset, layer) = self.height_behind(clip, at);
            self.put(to, Field::LAYER_OFFSET, offset);
            placement.layer = layer;
            inner.extend([Field::FADE_IN, Field::FADE_IN_CURVE, Field::FADE_IN_BEFORE]);
        }
        if section.end < clip.source_end {
            inner.extend([Field::FADE_OUT, Field::FADE_OUT_CURVE]);
            inner.extend([
                Field::FADE_OUT_AFTER,
                Field::FADE_TYPE,
                Field::COMP_SEAM,
                Field::CROSS_LENGTH,
            ]);
        }
        self.put(to, Field::PLACEMENT, placement);
        for field in inner {
            self.put(to, field, Value::Unset);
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
            if to_new_tracks && folder.kind != TrackKind::Audio {
                return Err(EditError::Impossible(
                    "takes of notes can only be unpacked on their own track",
                ));
            }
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
                let parents = [clip.id.0, take.id.0];
                let region = editor.bear_once(Made::Unpacked, &parents, 0, Birth::Clip);
                let region = ClipId(region);
                editor.copy_values(clip.id.0, region.0, &[Field::BIRTH, Field::DELETED]);
                let mut shown = clip.clone();
                // It is heard when somebody unmutes it.
                shown.layer = clip.layer.saturating_add(1 + regions.len() as i64);
                if to_new_tracks {
                    let name = format!("{song_track} {}", take.name);
                    let id = editor.add_track(TrackKind::Audio, &name, Some(track.id))?;
                    editor.set_track_flex(id, track.flex)?;
                    track = editor.find_track(id)?.clone();
                    (shown.track, shown.sound_from) = (id, id);
                }
                editor.put_section(&shown, region, &section);
                editor.put(region, Field::NAME, take.name.as_str());
                editor.put(region, Field::MUTED, true);
                editor.put(region, Field::LOOP, Value::Unset);
                // It is one of the take that was heard.
                editor.put(region, Field::VERSION, Value::Unset);
                regions.push(region);
            }
            regions.splice(0..0, editor.flatten(&clip)?);
            editor.drop_copied_comps(&[clip]);
            Ok(regions)
        })
    }

    /// Fails if the folder would change what is heard of the regions that stay
    /// outside of it. It is silent in its gaps, and lies where `base` does.
    fn check_pack(&self, clips: &[Clip], base: &Clip, parts: &[CompPart]) -> Result<(), EditError> {
        let overlap = |a: &Clip, b: &Clip| a.start < b.repeats_until && b.start < a.repeats_until;
        let until = clips.iter().map(Clip::end).max().unwrap_or(base.end());
        let edges = parts.iter().flat_map(|part| {
            let start = base.to_timeline(part.start);
            [start, base.to_timeline(part.end)]
        });
        let edges: Vec<_> = [base.start]
            .into_iter()
            .chain(edges)
            .chain([until])
            .collect();
        // Between a part and the next one, and before and after all of them.
        let is_heard = |clip: &&Clip| !clip.muted && clips.iter().all(|it| it.id != clip.id);
        let others = self.project.clips_on(base.track).filter(is_heard);
        for other in others {
            let (gaps, _) = edges.as_chunks();
            let in_gap = gaps.iter().any(|[start, end]| {
                let (start, end) = (other.start.max(*start), other.repeats_until.min(*end));
                end - start > TICKS_PER_SHOWN_TICK
            });
            let is_above = other.height() > base.height();
            let is_covered = |it: &Clip| !it.muted && it.height() > other.height();
            let covered = is_above && clips.iter().any(|it| is_covered(it) && overlap(it, other));
            if (in_gap && !is_above) || covered {
                return Err(EditError::Impossible(
                    "another region lies between these; select it as well, or mute it",
                ));
            }
        }
        Ok(())
    }

    /// Puts regions in the order that their takes will have: the one in which they
    /// were made. The passes of an old recording were made as they were played.
    pub fn sort_as_takes(&self, clips: &mut [ClipId]) {
        clips.sort_by_key(|id| {
            let record = self.document.record(id.0);
            (record.map(crate::change_table::Record::created), *id)
        });
    }

    /// Makes one take folder of several regions on a track. It plays what was heard
    /// of them.
    pub fn pack_takes(&mut self, clips: &[ClipId]) -> Result<ClipId, EditError> {
        self.edit(ChangeKind::Edit, "Pack Take Folder", |editor| {
            let clips: BTreeSet<_> = clips.iter().copied().collect();
            let mut clips: Vec<_> = clips.into_iter().collect();
            editor.sort_as_takes(&mut clips);
            let mut clips = editor.find_clips(&clips)?;
            let mut recordings = Vec::new();
            for clip in &clips {
                let recording = editor.project.recording(clip.source).cloned();
                recordings.push(
                    recording.ok_or(EditError::WrongKind("choose audio recordings to pack"))?,
                );
            }
            let Some(base) = clips.iter().min_by_key(|clip| clip.height()).cloned() else {
                return Err(EditError::Impossible("select the regions to pack first"));
            };
            if clips.len() < 2 {
                return Err(EditError::Impossible(
                    "select at least two regions to make a take folder of them",
                ));
            }
            for c in &clips {
                c.check_take_settings(&base)?;
                if c.track != base.track {
                    return Err(EditError::Impossible(
                        "only regions on the same track can become a take folder",
                    ));
                }
            }
            let base_tempo = editor.find_recording(base.source)?.tempo;
            let folder = TakeFolderId(editor.new_id());
            let birth = Birth::TakeFolder {
                bpm: base_tempo.first().get(),
            };
            editor.put(folder, Field::BIRTH, birth);
            editor.put_tempo(folder, &base_tempo);

            let mut strokes = BTreeMap::new();
            for (clip, recording) in clips.iter().zip(&recordings) {
                let start = base.source_at(base.start, clip.start as f64);
                let tempo = if base.follow_tempo {
                    recording.tempo.recording(
                        clip.source_start - start.round() as Ticks,
                        clip.source_start,
                        MAX_TIME,
                    )
                } else {
                    base_tempo.clone()
                };
                let beat_zero = recording.frame_of(clip.source_start) - tempo.frames_at(start);
                let source =
                    editor.with_beat_zero(clip.source, &tempo, beat_zero.round() as i64)?;
                let length = match base.time.ratio() {
                    Some(ratio) => clip.length as f64 / ratio,
                    None => base.source_at(base.start, clip.end() as f64) - start,
                };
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
            editor.check_pack(&clips, &base, &parts)?;
            let choice = match parts.as_slice() {
                [part] if (part.start, part.end) == (first, last) => Choice::Take(part.take),
                parts => Choice::Comp(editor.put_comp(folder, parts)),
            };
            editor.put(base.id, Field::TAKE, Value::Object(choice.into()));
            editor.put(base.id, Field::LEFT, first);
            editor.put(base.id, Field::RIGHT, last);
            editor.put(base.id, Field::MUTED, is_silent);
            let end = clips.iter().max_by_key(|clip| clip.end());
            if let Some(end) = end {
                for field in [
                    Field::FADE_TYPE,
                    Field::FADE_OUT_CURVE,
                    Field::FADE_OUT_AFTER,
                    Field::COMP_SEAM,
                    Field::CROSS_LENGTH,
                ] {
                    editor.put(
                        base.id,
                        field,
                        editor.document.value(end.id.0, field).clone(),
                    );
                }
            }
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
        tempo: &crate::TempoMap,
        beat_zero: i64,
    ) -> Result<SourceId, EditError> {
        let recording = self.find_recording(source)?;
        if &recording.tempo == tempo && recording.beat_zero == beat_zero {
            return Ok(source);
        }
        let copy = self.put_recording(RecordingBirth {
            file: recording.file,
            frames: recording.frames,
            beat_zero,
            bpm: tempo.first().get(),
            author: recording.author,
        });
        self.put_tempo(copy, tempo);
        self.copy_pitches(source, copy);
        self.copy_markers(copy, &self.project.flex(source));
        Ok(copy)
    }

    fn find_recording(&self, source: SourceId) -> Result<Recording, EditError> {
        let recording = self.project.recording(source);
        recording.cloned().ok_or(EditError::NoSuchSource(source))
    }

    /// Puts a region with takes on a track, as it was when somebody copied it. It may
    /// be gone, but its takes are not. `parts` is what it played.
    pub fn paste_takes(
        &mut self,
        copied: &Clip,
        parts: &[CompPart],
        track: TrackId,
        start: Ticks,
    ) -> Result<ClipId, EditError> {
        self.edit(ChangeKind::Edit, "Paste Regions", |editor| {
            check_kind(editor.find_track(track)?, TrackKind::Audio)?;
            let chosen = (copied.chosen).ok_or(EditError::WrongKind("only audio has takes"))?;
            let folder = editor.project.take_folder(chosen.folder);
            let gone = EditError::Impossible("the takes of this region are gone");
            let folder = folder.ok_or(gone)?.clone();
            let choice = match chosen.choice {
                Choice::Take(id) if folder.take(id).is_some() => chosen.choice,
                _ => Choice::Comp(editor.put_comp(folder.id, parts)),
            };
            let placement = Placement {
                track,
                sound_from: track,
                source_tick: copied.source_start,
                at: start,
                layer: editor.layer_at(track, start, &[]),
            };
            let clip = editor.new_clip(copied.source, placement, &copied.name);
            editor.put(clip, Field::TAKE, Value::Object(choice.into()));
            if choice != chosen.choice {
                editor.put(choice, Field::MADE_FOR, Value::Object(clip.0));
            }
            editor.put(clip, Field::LEFT, copied.source_start);
            editor.put(clip, Field::RIGHT, copied.source_end);
            editor.put(clip, Field::FOLLOW_TEMPO, copied.follow_tempo);
            editor.put(clip, Field::TRANSPOSE, i64::from(copied.transpose));
            editor.put(clip, Field::FINE_TUNE, i64::from(copied.fine_tune));
            editor.settle();
            editor.put_choice(clip, choice)?;
            Ok(clip)
        })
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
            self.put(own, Field::MADE_FOR, Value::Object(copy.0));
            own
        });
        self.put(copy, Field::TAKE, Value::Object(own.0));
    }

    /// The copies of a take folder share its takes and its comps, and each copy brings a
    /// comp of its own. That one goes when the copy and all others that play it are `gone`.
    /// Otherwise the original would keep a comp that nobody has made.
    pub(super) fn drop_copied_comps(&mut self, gone: &[Clip]) {
        let folders = gone.iter().filter_map(|clip| self.project.takes_of(clip));
        let comps = folders.flat_map(|folder| &folder.comps);
        let mut copied: BTreeMap<_, _> = comps
            .filter_map(|comp| {
                let record = self.document.record(comp.id.0)?;
                Some((comp.id.0, record.object(Field::MADE_FOR)?))
            })
            .collect();
        if copied.is_empty() {
            return;
        }
        // The project does not show what lies on a deleted track, and that can come back.
        for (id, record) in self.document.objects() {
            let goes = record.is_deleted() || gone.iter().any(|clip| clip.id.0 == id);
            if record.birth() == Some(&Birth::Clip)
                && let Some(played) = record.object(Field::TAKE).filter(|_| !goes)
            {
                copied.retain(|comp, copy| *comp != played && *copy != id);
            }
        }
        for comp in copied.into_keys() {
            self.put(CompId(comp), Field::DELETED, true);
        }
    }

    pub(super) fn has_several_tempos(&self, clip: &Clip) -> bool {
        self.project.takes_of(clip).is_some_and(|folder| {
            folder.takes.iter().any(|take| {
                self.project.recording(take.source).is_none_or(|recording| {
                    !recording
                        .tempo
                        .same_between(&folder.tempo, take.start, take.end)
                })
            })
        })
    }
}

#[cfg(test)]
mod tempo_tests {
    use super::*;
    use crate::{Automated, Clock, NewRecording, Person, PersonId, TICKS_PER_QUARTER as Q};

    fn song() -> (Editor, TrackId) {
        let person = Person {
            id: PersonId::from_raw(1),
            name: "Anna".into(),
            colour: None,
        };
        let mut e = Editor::with_session(person, 1, Clock::fixed(1));
        let track = e.add_track(TrackKind::Audio, "", None).unwrap();
        (e, track)
    }

    fn record(e: &mut Editor, track: TrackId, file: u8, start: Ticks, end: Ticks) -> ClipId {
        let tempo = e.project().tempo().clone();
        let new = NewTakes {
            file: FileHash([file; 32]),
            frames: tempo.frames_between(start, end).round() as u64,
            bpm: tempo.bpm_at(start as f64),
            takes: vec![NewTake {
                start,
                end,
                frame: 0.,
            }],
        };
        e.record_takes_over(track, &new, "Voice", &tempo, OverlappingAudio::TakeFolder)
            .unwrap()[0]
    }

    #[test]
    fn following_pickup_reaches_the_downbeat_on_time() {
        let (mut e, track) = song();
        e.set_bpm(Bpm::new(60.).unwrap()).unwrap();
        e.add_points(Automated::Tempo, &[(16 * Q, 120.)]).unwrap();
        let new = NewRecording {
            file: FileHash([1; 32]),
            frames: 120_000,
            beat_zero: 24_000,
            bpm: Some(Bpm::default()),
            follow_tempo: true,
        };
        e.add_recording(track, new, 16 * Q, 15 * Q, "").unwrap();
        let span = &e.project().audio_spans(track)[0];
        assert_eq!((span.start, span.first_frame), (15 * Q, 0));
        let map = &span.flex.as_ref().unwrap().1;
        assert_eq!(map.output_frame(24_000.), 48_000.);
        assert_eq!(map.output_frame(120_000.), 144_000.);
    }

    #[test]
    fn trimming_a_take_keeps_the_pickup_clock() {
        let (mut e, track) = song();
        e.set_bpm(Bpm::new(60.).unwrap()).unwrap();
        e.add_points(Automated::Tempo, &[(14 * Q, 90.), (16 * Q, 120.)])
            .unwrap();
        let clip = record(&mut e, track, 1, 16 * Q, 20 * Q);
        e.set_follow_tempo(&[clip], true).unwrap();
        assert_eq!(record(&mut e, track, 2, 12 * Q, 20 * Q), clip);
        let span = &e.project().audio_spans(track)[0];
        assert!(span.flex.is_none());
        e.trim_left(&[(clip, 16 * Q)]).unwrap();
        let span = &e.project().audio_spans(track)[0];
        assert_eq!((span.file, span.first_frame), (FileHash([2; 32]), 160_000));
        let r = e.project().recording(span.source).unwrap();
        assert_eq!(r.tick_of(0.), (-4 * Q) as f64);
        assert_eq!(r.frame_of(-2 * Q), 96_000.);
    }

    #[test]
    fn later_tempo_changes_do_not_lock_follow_tempo() {
        let (mut e, track) = song();
        e.add_points(Automated::Tempo, &[(196 * Q, 140.)]).unwrap();
        let clip = record(&mut e, track, 1, 0, 16 * Q);
        e.set_follow_tempo(&[clip], true).unwrap();
        record(&mut e, track, 2, 0, 16 * Q);
        e.set_follow_tempo(&[clip], false).unwrap();
        let span = &e.project().audio_spans(track)[0];
        assert_eq!(
            e.project().recording(span.source).unwrap().tempo.constant(),
            Some(Bpm::default())
        );
    }

    #[test]
    fn a_longer_file_can_change_tempo_after_the_take() {
        let (mut e, track) = song();
        let ids = e.add_points(Automated::Tempo, &[(20 * Q, 140.)]).unwrap();
        let clip = record(&mut e, track, 1, 0, 24 * Q);
        e.trim_right(&[(clip, 16 * Q)]).unwrap();
        e.delete_points(Automated::Tempo, &ids).unwrap();
        e.set_follow_tempo(&[clip], true).unwrap();
        record(&mut e, track, 2, 0, 16 * Q);
        e.set_follow_tempo(&[clip], false).unwrap();
    }
}
