//! What an action works with: the project, names, hits in recordings, and the report.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use moss_project_model::{
    Bars, ChordId, Clip, ClipId, EditError, Editor, FileHash, MarkerId, Project, Retiming,
    SongSectionId, Ticks, Track, TrackId, TrackKind,
};
use moss_project_session::{Analysis, FileState, instrument_presets::InstrumentPresets};
use schemars::JsonSchema;
use serde::Deserialize;

use crate::Problem;
use crate::list_numbers::{ListNumbers, Numbering};
use crate::musical_input::Position;
use crate::short_ids::{ShortIds, Thing, names_in};

/// What the person points at in the window, so that they can say “this”.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pointing {
    pub regions: Vec<ClipId>,
    pub tracks: Vec<TrackId>,
    pub sections: Vec<SongSectionId>,
    pub markers: Vec<MarkerId>,
    pub chords: Vec<ChordId>,
    pub notes: Option<(ClipId, Vec<moss_project_model::NoteId>)>,
    pub automation: Option<(
        moss_project_model::Automated,
        Vec<moss_project_model::PointId>,
    )>,
    pub cycle_is_on: bool,
    pub playhead: Ticks,
    pub cycle: Option<(Ticks, Ticks)>,
}

pub(crate) struct ActionContext<'a> {
    pub catalog: &'a crate::actions::effects::Catalog,
    pub presets: &'a InstrumentPresets,
    pub work: &'a mut Option<crate::jobs::Work>,
    pub editor: &'a mut Editor,
    pub names: &'a mut ShortIds,
    pub known: &'a ListNumbers,
    /// What was known when the request had to wait for the first time.
    pub sent_with: Option<&'a ListNumbers>,
    pub numbers: &'a mut Numbering,
    pub pointing: &'a Pointing,
    pub pitches:
        &'a dyn Fn(&Project, moss_project_model::SourceId) -> Option<moss_project_session::Pitches>,
    pub request_pitch: &'a mut Option<FileHash>,
    pub request_overview: &'a mut Option<FileHash>,
    pub frames: &'a dyn Fn(FileHash) -> Option<u64>,
    /// Neither here nor with anybody else. Only for requests that add audio.
    pub lost_files: &'a BTreeSet<FileHash>,
    pub hits: &'a Hits<'a>,
    /// The action that sets each “as” name of the request, counted from 1.
    pub aliases: &'a BTreeMap<String, usize>,
    /// Named by earlier actions of the same request.
    pub new: &'a mut BTreeMap<String, Thing>,
    pub ambiguous: &'a mut Vec<TrackId>,
    pub left_out: Vec<serde_json::Value>,
}

/// A track by its short name such as "t3", by its name in the project, or by the name
/// that an earlier action of this request gave it.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(transparent)]
pub(crate) struct TrackRef(pub String);

/// "all", "selected", a list of short names such as ["r3", "r4"], or every region on a
/// track or in a part of the song.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(untagged, deny_unknown_fields)]
pub(crate) enum Regions {
    Word(String),
    Named(Vec<String>),
    Where {
        track: Option<TrackRef>,
        /// Region ends after this position, including loops. Muted regions count, ringing tails do not.
        from: Option<Position>,
        /// Region starts before this position, even if muted.
        to: Option<Position>,
    },
}

/// Regions, and whether each of them was named. A named one that cannot be changed is an
/// error. One of many is left out, and the report says so.
pub(crate) struct Chosen {
    pub clips: Vec<Clip>,
    pub is_named: bool,
}

impl ActionContext<'_> {
    pub fn project(&self) -> &Project {
        self.editor.project()
    }

    pub fn bars(&self) -> &Bars {
        self.project().bars()
    }

    pub fn name_of(&mut self, thing: Thing) -> String {
        self.names.of(thing)
    }

    /// Gives what an action has made the name that the request wants for it.
    pub fn made(&mut self, thing: Thing, wanted: Option<&str>) -> Result<String, Problem> {
        if let Some(name) = wanted
            && self.names.find(name).is_some()
        {
            return Err(Problem::new(format!(
                "“{name}” is already an id. Choose another “as” name."
            )));
        }
        if let Some(name) = wanted.map(str::trim)
            && self.new.insert(name.to_owned(), thing).is_some()
        {
            return Err(Problem::new(format!(
                "two actions say “as”: “{name}”. Choose another name for one of them"
            )));
        }
        Ok(self.names.of(thing))
    }

    pub fn find(&self, name: &str) -> Result<Option<Thing>, Problem> {
        if let Some(thing) = self.new.get(name.trim()) {
            return thing.current(self.project(), name).map(Some);
        }
        let found = self.names.resolve(self.project(), name)?;
        // It can also be the name of something that is there.
        if found.is_none()
            && let Some(i) = self.aliases.get(name.trim())
            && !names_in(self.project()).any(|other| other.eq_ignore_ascii_case(name.trim()))
        {
            return Err(Problem::new(format!(
                "“{name}” is set by “as” in action {i}. Move that action before its first use."
            )));
        }
        Ok(found)
    }

    pub fn track(&mut self, wanted: &TrackRef) -> Result<Track, Problem> {
        let name = wanted.0.trim();
        if let Some(thing) = self.find(name)? {
            return self.names.as_track(self.editor.project(), thing, name);
        }
        self.names
            .by_track_name(self.editor.project(), name, Some(self.ambiguous))
    }

    pub fn targets(
        &mut self,
        track: Option<TrackRef>,
        tracks: Option<Vec<TrackRef>>,
    ) -> Result<Vec<TrackId>, Problem> {
        match (track, tracks) {
            (Some(t), None) => Ok(vec![self.track(&t)?.id]),
            (None, Some(ts)) => self.tracks(&ts),
            _ => Err(Problem::new("Give track or a list of tracks.")),
        }
    }

    pub fn track_names(&mut self, tracks: &[TrackId]) -> Vec<String> {
        tracks
            .iter()
            .map(|&id| self.name_of(Thing::Track(id)))
            .collect()
    }

    pub fn tracks(&mut self, tracks: &[TrackRef]) -> Result<Vec<TrackId>, Problem> {
        if tracks.is_empty() {
            return Err(Problem::new("choose at least one track"));
        }
        let mut seen = BTreeSet::new();
        tracks
            .iter()
            .map(|t| {
                let id = self.track(t)?.id;
                if !seen.insert(id) {
                    return Err(Problem::new("give each track only once"));
                }
                Ok(id)
            })
            .collect()
    }

    pub fn slot(&self, name: &str) -> Result<&moss_project_model::Slot, Problem> {
        if let Some(Thing::Slot(id)) = self.find(name)?
            && let Some(slot) = self.project().slot(id)
        {
            return Ok(slot);
        }
        Err(Problem::new(
            "choose a plug-in by its slot from read strip, such as s1",
        ))
    }

    pub fn send(&self, name: &str) -> Result<moss_project_model::SendId, Problem> {
        match self.find(name)? {
            Some(Thing::Send(id)) => Ok(id),
            _ => Err(Problem::new("choose a send from read strip, such as b1")),
        }
    }

    pub fn region_names(&mut self, ids: &[ClipId]) -> Vec<String> {
        ids.iter()
            .map(|id| self.name_of(Thing::Region(*id)))
            .collect()
    }

    pub fn region(&self, name: &str) -> Result<Clip, Problem> {
        let found = match self.find(name.trim())? {
            Some(Thing::Region(id)) => self.project().clip(id).cloned(),
            _ => None,
        };
        found.ok_or_else(|| {
            Problem::new(format!(
                "there is no region “{name}”. Look at the project again"
            ))
        })
    }

    pub fn regions(&mut self, wanted: &Regions) -> Result<Chosen, Problem> {
        if matches!(wanted, Regions::Word(word) if word == "selected") {
            for &id in &self.pointing.regions {
                self.project().clip(id).ok_or(EditError::NoSuchClip(id))?;
            }
        }
        let track = wanted
            .track()
            .map(|t| self.track(t).map(|v| v.id))
            .transpose()?;
        let chosen = wanted.choose(self.project(), self.pointing, track, |name| {
            self.region(name)
        })?;
        if chosen.clips.is_empty() {
            return Err(Problem::new(match wanted {
                Regions::Word(word) if word == "selected" => {
                    "nothing is selected. Ask the person to select regions, or name them"
                }
                _ => "there are no such regions. Choose regions from look",
            }));
        }
        Ok(chosen)
    }

    /// The regions that get the same markers as this recording, or which two of its pass
    /// cannot.
    pub fn partners(&mut self, id: ClipId) -> Result<Vec<ClipId>, Problem> {
        let partners = self.editor.quantize_partners(id);
        partners.map_err(|e| self.name_regions(e).into())
    }

    /// The window says the names of tracks, but agents need the regions.
    pub fn name_regions(
        &mut self,
        error: moss_project_model::EditError,
    ) -> moss_project_model::EditError {
        match error {
            moss_project_model::EditError::NotTogether { clips, why, .. } => {
                let names = clips.map(|id| self.name_of(Thing::Region(id)));
                moss_project_model::EditError::NotTogether { clips, names, why }
            }
            other => other,
        }
    }

    /// A region is left out of many for this reason, or the request fails.
    pub fn leave_out(&mut self, chosen: &Chosen, clip: &Clip, why: String) -> Result<(), Problem> {
        self.omit(chosen, clip, &why, None)
    }

    pub fn locked_notes(
        &mut self,
        chosen: &Chosen,
        clip: &Clip,
        owner: moss_project_model::PersonId,
    ) -> Result<(), Problem> {
        let who = self.editor.name_of(owner);
        self.omit(
            chosen,
            clip,
            &format!("{who} plays these notes. Ask {who}, or copy the region to an instrument track of your own with copy_regions and edit the copy. If this {computer} has the instrument, use take_over first.", computer = moss_project_session::computer!()),
            Some(who),
        )
    }

    fn omit(
        &mut self,
        chosen: &Chosen,
        clip: &Clip,
        reason: &str,
        owner: Option<String>,
    ) -> Result<(), Problem> {
        let id = self.names.of(Thing::Region(clip.id));
        if chosen.is_named {
            return Err(Problem {
                owner,
                ..Problem::new(format!("{id}: {reason}"))
            });
        }
        self.left_out
            .push(serde_json::json!({"region":id,"name":clip.name,"reason":reason,"owner":owner}));
        Ok(())
    }

    /// The regions with what begins in them. Those that may not be changed are left out.
    pub fn retimings(&mut self, chosen: &Chosen) -> Result<Vec<Retiming>, Problem> {
        let mut regions = Vec::new();
        let mut checked = BTreeMap::new();
        for clip in &chosen.clips {
            if clip.kind == TrackKind::Instrument
                && let Some(owner) = self.editor.notes_locked_by(clip.source)
            {
                self.locked_notes(chosen, clip, owner)?;
                continue;
            }
            let mut timing = Retiming {
                clip: clip.id,
                transients: Vec::new(),
                mode: None,
            };
            if clip.kind == TrackKind::Audio {
                if !checked.contains_key(&clip.id) {
                    self.check_pass(clip.id, &mut checked)?;
                }
                match checked[&clip.id].as_ref() {
                    Ok(found) => {
                        timing.transients =
                            found.transients.iter().map(|h| h.frame as i64).collect();
                        timing.mode = Some(found.mode);
                    }
                    Err(e) if e.is_early => return Err(e.clone()),
                    Err(e) => {
                        self.leave_out(chosen, clip, e.text.clone())?;
                        continue;
                    }
                }
            }
            regions.push(timing);
        }
        Ok(regions)
    }

    /// A locked microphone can change even when it was not selected.
    /// Check the whole pass before any member receives markers.
    fn check_pass(
        &mut self,
        first: ClipId,
        checked: &mut BTreeMap<ClipId, Result<Arc<Analysis>, Problem>>,
    ) -> Result<(), Problem> {
        let mut pending = vec![first];
        let mut group = BTreeSet::new();
        let mut failure = None;
        while let Some(id) = pending.pop() {
            if !group.insert(id) {
                continue;
            }
            match self.partners(id) {
                Ok(others) => pending.extend(others),
                Err(e) => {
                    checked.extend(group.into_iter().map(|id| (id, Err(e.clone()))));
                    return Ok(());
                }
            }
            let c = self
                .project()
                .clip(id)
                .ok_or(moss_project_model::EditError::NoSuchClip(id))?;
            let result = self.timing_analysis(c);
            if let Err(e) = &result
                && (failure.is_none() || !e.is_early)
            {
                failure = Some((id, e.clone()));
            }
            checked.insert(id, result);
        }
        if let Some((id, error)) = failure
            && group.len() > 1
        {
            let partner = self.name_of(Thing::Region(id));
            for other in group {
                if other != id {
                    checked.insert(
                        other,
                        Err(Problem {
                            text: format!("Quantize Locked includes {partner}. {error}"),
                            ..error.clone()
                        }),
                    );
                }
            }
        }
        Ok(())
    }

    fn timing_analysis(&self, c: &Clip) -> Result<Arc<Analysis>, Problem> {
        self.project().check_timing(c.track)?;
        if matches!(
            c.chosen.map(|choice| choice.choice),
            Some(moss_project_model::Choice::Comp(_))
        ) {
            return Err(Problem::new("Flatten the comp first."));
        }
        let recording = self
            .project()
            .recording(c.source)
            .ok_or_else(|| Problem::new("Choose a region with a recording."))?;
        analysis(self.hits, recording.file)
    }

    pub fn transients(&self, clip: &Clip) -> Result<Vec<(i64, f64)>, Problem> {
        transients(self.project(), self.hits, clip)
    }
}

type Hits<'a> = dyn Fn(FileHash) -> Result<Arc<Analysis>, FileState> + 'a;

pub(crate) fn analysis(hits: &Hits, file: FileHash) -> Result<Arc<Analysis>, Problem> {
    hits(file).map_err(|state| match state {
        FileState::Missing | FileState::Downloading(_) => Problem::new(concat!(
            "The recording has not arrived on this ",
            moss_project_session::computer!(),
            ". Wait for the file or choose another region."
        )),
        FileState::Damaged => Problem::new("The recording is damaged. Replace its audio file."),
        FileState::Unsupported(reason) => Problem::new(reason),
        FileState::Ready | FileState::OnDisk | FileState::Loading(_) => {
            Problem::early("Moss is still looking for hits in the recording.")
        }
    })
}

pub(crate) fn transients(
    project: &Project,
    hits: &Hits,
    clip: &Clip,
) -> Result<Vec<(i64, f64)>, Problem> {
    let recording = project
        .recording(clip.source)
        .ok_or_else(|| Problem::new("Choose a recording."))?;
    let found = analysis(hits, recording.file)?;
    Ok(found
        .transients
        .iter()
        .map(|h| (h.frame as i64, f64::from(h.strength)))
        .collect())
}

/// The first pass, including just the parts of takes chosen for a comp.
pub(crate) fn onsets(
    project: &Project,
    hits: &Hits,
    clip: &Clip,
) -> Result<Vec<moss_project_model::Onset>, Problem> {
    if clip.kind == TrackKind::Instrument {
        return Ok(project.onsets(clip, &[]));
    }
    let mut onsets = Vec::new();
    for part in project.sections(clip) {
        let mut window = clip.clone();
        window.source = part.source;
        window.start = clip.edge_at(if clip.reversed { part.end } else { part.start });
        window.source_start = part.start;
        window.source_end = part.end;
        let found = transients(project, hits, &window)?;
        onsets.extend(project.audible_onsets(&window, &found));
    }
    Ok(onsets)
}

impl ShortIds {
    fn as_track(&self, project: &Project, thing: Thing, name: &str) -> Result<Track, Problem> {
        if let Thing::Track(id) = thing
            && let Some(t) = project.track(id)
        {
            return Ok(t.clone());
        }
        Err(Problem::new(format!(
            "{name} is not a track. Choose a track id from look."
        )))
    }

    pub fn track(&mut self, project: &Project, name: &str) -> Result<Track, Problem> {
        if let Some(thing) = self.resolve(project, name)? {
            return self.as_track(project, thing, name);
        }
        self.by_track_name(project, name.trim(), None)
    }

    fn by_track_name(
        &mut self,
        project: &Project,
        name: &str,
        ambiguous: Option<&mut Vec<TrackId>>,
    ) -> Result<Track, Problem> {
        let named = project.strips_in_order().into_iter();
        let mut found: Vec<Track> = named
            .filter(|track| track.name.eq_ignore_ascii_case(name))
            .cloned()
            .collect();
        match found.len() {
            1 => Ok(found.remove(0)),
            0 => Err(Problem::new(format!(
                "there is no track “{name}”. Look at the project again"
            ))),
            _ => {
                if let Some(ids) = ambiguous {
                    ids.extend(found.iter().map(|t| t.id));
                    return Err(Problem::new(format!("several tracks are called “{name}”")));
                }
                let names: Vec<_> = found.iter().map(|t| self.of(Thing::Track(t.id))).collect();
                Err(Problem::new(format!(
                    "several tracks are called “{name}”: use {}",
                    names.join(" or ")
                )))
            }
        }
    }
}

impl Regions {
    pub fn track(&self) -> Option<&TrackRef> {
        match self {
            Self::Where { track, .. } => track.as_ref(),
            _ => None,
        }
    }

    pub fn choose(
        &self,
        project: &Project,
        pointing: &Pointing,
        track: Option<TrackId>,
        region: impl Fn(&str) -> Result<Clip, Problem>,
    ) -> Result<Chosen, Problem> {
        let mut is_named = false;
        let mut clips: Vec<Clip> = match self {
            Regions::Word(word) if word == "all" => project.clips().cloned().collect(),
            Regions::Word(word) if word == "selected" => {
                is_named = true;
                let ids = &pointing.regions;
                ids.iter()
                    .filter_map(|id| project.clip(*id).cloned())
                    .collect()
            }
            Regions::Word(name) => {
                is_named = true;
                vec![region(name)?]
            }
            Regions::Named(names) => {
                is_named = true;
                names
                    .iter()
                    .map(|name| region(name))
                    .collect::<Result<_, _>>()?
            }
            Regions::Where { from, to, .. } => {
                if track.is_none() && from.is_none() && to.is_none() {
                    return Err(Problem::new("give a track or range, or say all"));
                }
                let edge = |edge: &Option<Position>, other| match edge {
                    Some(edge) => edge.read(project.bars()),
                    None => Ok(other),
                };
                let (from, to) = (edge(from, 0)?, edge(to, Ticks::MAX)?);
                if from >= to {
                    return Err(Problem::new("choose an end after the start"));
                }
                let clips = project.clips();
                let wanted = |clip: &&Clip| {
                    track.is_none_or(|id| id == clip.track)
                        && clip.start < to
                        && clip.repeats_until > from
                };
                clips.filter(wanted).cloned().collect()
            }
        };
        clips.sort_by_key(|clip| (clip.start, clip.track, clip.id));
        let mut seen = BTreeSet::new();
        clips.retain(|clip| seen.insert(clip.id));
        Ok(Chosen { clips, is_named })
    }
}
