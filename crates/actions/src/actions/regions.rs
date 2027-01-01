//! Edits in the tracks area.
use std::collections::{BTreeMap, BTreeSet};

use super::{Act, Action, action};
use crate::{
    Problem,
    action_context::{ActionContext, Chosen, Regions, TrackRef},
    jobs::Work,
    list_numbers::List,
    musical_input::{Length, Position, check, colour, position},
    short_ids::Thing,
};
use moss_project_model::{
    Automated, Choice, Clip, ClipId, ClipTarget, DragMode, EditError, Editor, Loop,
    MAX_CLIP_GAIN_DB, MAX_FADE_MS, Project, Standing, Stroke, Ticks, TrackKind,
};
use moss_project_session::Session;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};

const GROUP: &str = "Regions";
const COPIES: (u16, u16) = (1, 500);
const CURVE: (f64, f64) = (-99., 99.);
const STRETCH: (f64, f64) = (25., 400.);
const TRANSPOSE: (f64, f64) = (-24., 24.);
const TUNE: (f64, f64) = (-100., 100.);
pub(super) const ACTIONS: &[Action] = &[
    action::<AddAudio>(
        "add_audio",
        GROUP,
        r#"{"recording":"0123456789ab","at":"5"}"#,
    ),
    action::<Move>("move_regions", GROUP, r#"{"regions":"r1","by":"1 beat"}"#),
    action::<Copy>(
        "copy_regions",
        GROUP,
        r#"{"regions":"r1","to":"5","times":2}"#,
    ),
    action::<Stretch>("stretch_midi", GROUP, r#"{"regions":"r1","ratio":1.5}"#),
    action::<Delete>("delete_regions", GROUP, r#"{"regions":"r1"}"#),
    action::<Split>(
        "split_regions",
        GROUP,
        r#"{"regions":"r1","at":["1.2","1.3"]}"#,
    ),
    action::<Join>("join_regions", GROUP, r#"{"regions":["r1","r2"]}"#),
    action::<Trim>(
        "trim_region",
        GROUP,
        r#"{"region":"r1","from":"1.2","to":"1.4"}"#,
    ),
    action::<Set>(
        "set_region",
        GROUP,
        r#"{"regions":"r3","gain_db":-4,"fade_out_ms":20}"#,
    ),
    action::<Independent>("make_independent", GROUP, r#"{"regions":"r1"}"#),
    action::<Part>(
        "duplicate_part",
        GROUP,
        r#"{"tracks":["t1"],"from":"1.2","to":"2","at":"4"}"#,
    ),
    action::<Choose>("choose_take", GROUP, r#"{"region":"r4","take":1}"#),
    action::<Comp>(
        "comp",
        GROUP,
        r#"{"region":"r4","parts":[["1","1.2",1],["1.2","1.3",2]]}"#,
    ),
    action::<Flatten>("flatten_takes", GROUP, r#"{"regions":"r4"}"#),
    action::<Slice>("slice_at_hits", GROUP, r#"{"regions":"r3"}"#),
    action::<Reset>("reset_flex", GROUP, r#"{"regions":"r3"}"#),
];

/// Add a project audio file from read audio, up to its end. A recording begins behind its
/// count-in; trim_region can uncover it. This also fetches an unused recording from others.
/// Send edits that need its sound in a later request.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct AddAudio {
    /// Recording ID from read audio, details or zones.
    recording: String,
    at: Position,
    /// Use this audio track if there is room, else a new one below it. Omit for a new track.
    track: Option<TrackRef>,
}

impl Act for AddAudio {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let start = self.at.read(s.bars())?;
        let track = self.track.as_ref().map(|t| s.track(t)).transpose()?;
        let file = s
            .editor
            .audio_files()
            .into_iter()
            .find(|row| super::sampler::recording_id(row.file) == self.recording)
            .ok_or_else(|| Problem::new("Choose a recording from read audio."))?
            .file;
        use moss_project_session::FileState;
        let state = (s.hits)(file).err();
        match state {
            Some(FileState::Damaged) => {
                return Err(Problem::new("Replace the damaged audio file."));
            }
            Some(FileState::Unsupported(reason)) => return Err(Problem::new(reason)),
            _ => {}
        }
        if s.lost_files.contains(&file) {
            return Err(Problem::new("Nobody here has this file. Import it again."));
        }
        let frames = (s.frames)(file).or_else(|| s.project().recording_frames(file));
        let Some(frames) = frames else {
            *s.request_overview = Some(file);
            return Err(match state {
                Some(FileState::Missing | FileState::Downloading(_)) => Problem::new(
                    "The file is not here yet. Check read audio and try again when it arrives.",
                ),
                _ => Problem::early("Moss is reading the length of the audio file."),
            });
        };
        let place = s
            .editor
            .free_place(file, frames, track.map(|t| t.id), start);
        let id = s.editor.add_audio_file(file, frames, place)?;
        let clip = s.project().clip(id).ok_or(EditError::NoSuchClip(id))?;
        let (track, end) = (clip.track, clip.end());
        Ok(json!({
            "region":s.name_of(Thing::Region(id)), "track":s.name_of(Thing::Track(track)),
            "new_track":place.track.is_none(),
            "start":position(start, s.bars()), "end":position(end, s.bars())
        }))
    }
}

/// Keep all settings of one region together even when only that region fails.
pub(super) fn each(
    s: &mut ActionContext,
    wanted: &Regions,
    mut edit: impl FnMut(&mut ActionContext, &Clip) -> Result<Vec<ClipId>, Problem>,
) -> Result<Value, Problem> {
    let chosen = s.regions(wanted)?;
    let mut done = Vec::new();
    for c in &chosen.clips {
        match edit(s, c) {
            Ok(ids) => done.extend(ids),
            Err(e) if e.is_early => return Err(e),
            Err(e) => s.leave_out(&chosen, c, e.text)?,
        }
    }
    Ok(json!({"regions":s.region_names(&done)}))
}
fn wrong_kind() -> Problem {
    Problem::new("choose a recording for this audio edit")
}
fn one(c: &Clip) -> Vec<ClipId> {
    vec![c.id]
}

#[derive(Clone, Copy, Default, Deserialize, JsonSchema, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Overlap {
    #[default]
    Layer,
    Trim,
    Crossfade,
}
impl Overlap {
    fn mode(self) -> DragMode {
        match self {
            Self::Layer => DragMode::Overlap,
            Self::Trim => DragMode::NoOverlap,
            Self::Crossfade => DragMode::XFade,
        }
    }
}

/// Move regions together by a signed length or to a song position, optionally to a new track.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Move {
    regions: Regions,
    by: Option<Length>,
    to: Option<Position>,
    /// Destination for the top row. Gaps between tracks are kept.
    track: Option<TrackRef>,
    /// Layer by default. Trim cuts away covered regions. Crossfade also fades adjoining recordings.
    #[serde(default)]
    overlap: Overlap,
    /// Take the track automation under the regions along (volume, pan, mute, sends, knobs, plug-in
    /// parameters). It replaces what is at the new place. Instrument parameter curves always go along.
    #[serde(default)]
    automation: bool,
}
impl Move {
    fn targets(
        self,
        s: &mut ActionContext,
        copying: bool,
    ) -> Result<(Ticks, Vec<ClipTarget>), Problem> {
        let chosen = s.regions(&self.regions)?;
        let t = self.track.map(|t| s.track(&t)).transpose()?;
        let first = chosen.clips[0].start;
        let by = match (self.by, self.to) {
            (Some(l), None) => l.read_signed(first, s.project())?,
            (None, Some(p)) => p.read(s.bars())? - first,
            (None, None) if copying || t.is_some() => 0,
            _ => {
                return Err(Problem::new(
                    "choose by, to or a destination track. Do not combine by and to",
                ));
            }
        };
        // Copies can go back to the tracks of a stack, as when pasting.
        if let Some(t) = &t
            && !copying
            && !matches!(t.kind, TrackKind::Audio | TrackKind::Instrument)
        {
            let id = s.name_of(Thing::Track(t.id));
            return Err(Problem::new(format!(
                "{id} holds no regions. Choose an audio or instrument track, such as one inside it."
            )));
        }
        let destinations = if let Some(target) = t {
            let tracks = s.project().tracks_in_order();
            let rows = chosen
                .clips
                .iter()
                .map(|c| {
                    let row = tracks
                        .iter()
                        .position(|t| t.id == c.track)
                        .ok_or(EditError::NoSuchTrack(c.track))?;
                    Ok((c.track, row))
                })
                .collect::<Result<Vec<_>, EditError>>()?;
            moss_project_session::Session::paste_tracks(s.project(), target.id, &rows).map_err(
                |_| {
                    Problem::new(format!(
                        "{}: choose a track in the tracks area.",
                        s.name_of(Thing::Track(target.id))
                    ))
                },
            )?
        } else {
            chosen.clips.iter().map(|c| Some(c.track)).collect()
        };
        let mut targets = vec![];
        for (c, destination) in chosen.clips.iter().zip(destinations) {
            let start = c.start + by;
            let Some(track) =
                destination.filter(|&id| s.project().track(id).is_some_and(|t| t.kind == c.kind))
            else {
                s.leave_out(
                    &chosen,
                    c,
                    "Choose a track of the same kind, with enough of them below it for the other rows.".into(),
                )?;
                continue;
            };
            if start < 0 || start + c.length > moss_project_model::MAX_TIME {
                s.leave_out(&chosen, c, "Choose a position inside the song.".into())?;
                continue;
            }
            targets.push(ClipTarget {
                clip: c.id,
                track,
                start,
            });
        }
        Ok((first + by, targets))
    }
}
impl Act for Move {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let mode = self.overlap.mode();
        let automation = self.automation;
        let (_, targets) = self.targets(s, false)?;
        drop_regions(s, &targets, mode, |e, standing| {
            if targets.is_empty() {
                return Ok(Vec::new());
            }
            if automation {
                return e
                    .drag_regions_with_automation(&targets, false, false, mode, standing)
                    .map(|(_, skipped)| skipped);
            }
            e.drag_regions(&targets, false, false, mode)?;
            Ok(Vec::new())
        })
    }
}

/// Copy regions together. Give to for an exact position. Otherwise append at free multiples of every.
/// Aliases share notes. Each round lists its copies from the earliest source position, with at in the same order.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Copy {
    regions: Regions,
    to: Option<Position>,
    /// Destination for the top row. Gaps between tracks are kept.
    track: Option<TrackRef>,
    /// Layer by default. Trim cuts away covered regions. Crossfade also fades adjoining recordings.
    #[serde(default)]
    overlap: Overlap,
    /// Take the track automation under the regions along (volume, pan, mute, sends, knobs, plug-in
    /// parameters). It replaces what is at the new place. Instrument parameter curves always go along.
    #[serde(default)]
    automation: bool,
    /// Number of copies per region. Defaults to one.
    #[schemars(range(min = COPIES.0, max = COPIES.1))]
    times: Option<u16>,
    /// Defaults to the selection span, counting one pass for loops to next.
    every: Option<Length>,
    #[serde(default)]
    alias: bool,
    /// Short name for the first returned copy (earliest source position).
    r#as: Option<String>,
}
impl Act for Copy {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let automatic = self.to.is_none();
        let (at, originals) = Move {
            regions: self.regions,
            to: self.to,
            by: None,
            track: self.track,
            overlap: self.overlap,
            automation: self.automation,
        }
        .targets(s, true)?;
        let n = self.times.unwrap_or(1);
        if !(COPIES.0..=COPIES.1).contains(&n) {
            return Err(Problem::new("choose 1 to 500 copies at a time"));
        }
        // Each copy needs at least 64 bytes in a shared change.
        if originals.len().saturating_mul(usize::from(n)) > moss_project_session::MAX_CHANGE / 64 {
            return Err(Problem::new("Choose fewer regions or copies."));
        }
        let span = originals
            .iter()
            .filter_map(|t| {
                let c = s.project().clip(t.clip)?;
                Some(t.start - at + copy_end(c) - c.start)
            })
            .max()
            .unwrap_or(0);
        let bars = s.bars().clone();
        let tempo = s.project().tempo().clone();
        let every = self.every.map(|l| l.steps(at, &bars, &tempo)).transpose()?;
        let distance = |i: i64| match &every {
            Some(steps) => steps(i),
            None => span.saturating_mul(i),
        };
        let saved = self.automation.then(|| {
            let ids: Vec<_> = originals.iter().map(|t| t.clip).collect();
            s.project().region_automation(&ids)
        });
        let mut copies = Vec::new();
        let mut rounds = Vec::new();
        let mut multiple = 0;
        let mut minimum = span;
        for _ in 0..n {
            if originals.is_empty() {
                break;
            }
            let mut targets = originals.clone();
            loop {
                if automatic {
                    multiple = first_multiple(minimum, distance);
                }
                let by = distance(multiple);
                if by > moss_project_model::MAX_TIME - at {
                    return Err(no_room());
                }
                for (t, original) in targets.iter_mut().zip(&originals) {
                    t.start = original.start + by;
                }
                if !automatic {
                    break;
                }
                let skip = occupied(s.project(), &targets)?;
                if skip == 0 {
                    break;
                }
                minimum = by + skip;
            }
            let ids = s.editor.copy_clips(&targets, self.alias).map_err(|e| {
                let originals: Vec<_> = targets.iter().map(|t| t.clip).collect();
                Problem::new(format!(
                    "{}: {e}. Choose an earlier position or fewer copies.",
                    s.region_names(&originals).join(", ")
                ))
            })?;
            for (target, &clip) in targets.iter_mut().zip(&ids) {
                target.clip = clip;
            }
            copies.extend(targets);
            rounds.push(ids);
            multiple += 1;
            minimum = distance(multiple);
        }
        if let Some(first) = copies.first() {
            s.made(Thing::Region(first.clip), self.r#as.as_deref())?;
        }
        // Make all repeats before cutting anything. A copy can cover its own
        // original, and later repeats still need the whole performance.
        let mode = self.overlap.mode();
        drop_regions(s, &copies, mode, |e, standing| {
            let skipped = if let Some(saved) = saved {
                let pairs: Vec<_> = originals
                    .iter()
                    .cycle()
                    .zip(&copies)
                    .map(|(from, to)| (from.clip, to.clip))
                    .collect();
                e.carry_automation(&saved, &pairs, false, standing)?
            } else {
                Vec::new()
            };
            e.drop_rounds(&rounds, mode)?;
            Ok(skipped)
        })
    }
}

/// Puts regions down and says what gave way, also of these themselves. `targets` are
/// the places that were asked for. A crossfade meets in the middle of an overlap.
fn drop_regions(
    s: &mut ActionContext,
    targets: &[ClipTarget],
    mode: DragMode,
    put: impl FnOnce(&mut Editor, &Standing) -> Result<Vec<Automated>, EditError>,
) -> Result<Value, Problem> {
    let mut result = json!({});
    let old = (mode != DragMode::Overlap).then(|| s.project().clone());
    let ids: Vec<_> = targets.iter().map(|t| t.clip).collect();
    let dropped: BTreeSet<_> = ids.iter().collect();
    let tracks: BTreeSet<_> = targets.iter().map(|t| t.track).collect();
    let is_under = |c: &Clip| tracks.contains(&c.track) && !dropped.contains(&c.id);
    // Asked before the cut, because who owns a deleted region is not known.
    let locked: BTreeMap<_, _> = old
        .iter()
        .flat_map(|old| old.clips())
        .filter(|c| c.kind == TrackKind::Instrument && is_under(c))
        .filter_map(|c| Some((c.id, s.editor.notes_locked_by(c.source)?)))
        .collect();
    let values = &s.catalog.values;
    let standing = |project: &Project, of| match of {
        Automated::Parameter(slot, id) => values.get(&(slot, id)).copied(),
        _ => moss_project_session::standing_at(project, of),
    };
    let skipped = put(s.editor, &standing).map_err(|e| {
        Problem::new(format!(
            "{}: {e}. Choose a free position or overlap layer.",
            s.region_names(&ids).join(", ")
        ))
    })?;
    for of in skipped {
        leave_out_automation(s, of);
    }
    if let Some(old) = old {
        let mut trimmed = vec![];
        let mut deleted = vec![];
        for c in old
            .clips()
            .filter(|c| is_under(c) || dropped.contains(&c.id))
        {
            let new = s.project().clip(c.id).cloned();
            let is_whole = new.clone().is_some_and(|mut new| {
                if dropped.contains(&c.id) {
                    // It has moved, and may fade.
                    let shown = |c: &Clip| (c.source_start, c.source_end);
                    return shown(&new) == shown(c);
                }
                // A loop to the next region follows its neighbours without a cut.
                new.repeats_until = c.repeats_until;
                new == *c
            });
            if is_whole {
                continue;
            }
            if let Some(&owner) = locked.get(&c.id) {
                let id = s.name_of(Thing::Region(c.id));
                return Err(Problem {
                    owner: Some(s.editor.name_of(owner)),
                    ..Problem::new(format!(
                        "{id}: ask its owner to trim this region or use overlap layer."
                    ))
                });
            }
            if new.is_some() {
                trimmed.push(c.id);
            } else {
                deleted.push(c.id);
            }
        }
        let split: Vec<_> = s
            .project()
            .clips()
            .filter(|c| old.clip(c.id).is_none())
            .map(|c| c.id)
            .collect();
        result["trimmed"] = json!(s.region_names(&trimmed));
        result["deleted"] = json!(s.region_names(&deleted));
        result["split_off"] = json!(s.region_names(&split));
    }
    // A later copy can have covered all of an earlier one.
    let left: Vec<_> = (targets.iter())
        .filter(|t| s.project().clip(t.clip).is_some())
        .collect();
    let tracks: Vec<_> = left.iter().map(|t| t.track).collect();
    let ids: Vec<_> = left.iter().map(|t| t.clip).collect();
    result["tracks"] = json!(s.track_names(&tracks));
    result["regions"] = json!(s.region_names(&ids));
    let others = played_by_others(s, &ids);
    if !others.is_empty() {
        let people: BTreeSet<_> = others.iter().filter_map(|v| v["owner"].as_str()).collect();
        let names = people.into_iter().collect::<Vec<_>>().join(", ");
        result["played_by"] = json!(others);
        result["sound"] = json!(format!(
            "Sound comes from {names}. To edit the notes or play them yourself, copy the regions to an instrument track of your own."
        ));
    }
    let at = left.iter().map(|t| position(t.start, s.bars()));
    result["at"] = json!(at.collect::<Vec<_>>());
    Ok(result)
}

/// The regions have moved, but this curve has nowhere to go.
fn leave_out_automation(s: &mut ActionContext, of: Automated) {
    let (control, thing) = match of {
        Automated::Volume(id) => ("volume".into(), Thing::Track(id)),
        Automated::Pan(id) => ("pan".into(), Thing::Track(id)),
        Automated::Mute(id) => ("mute".into(), Thing::Track(id)),
        Automated::Level(id) => ("level".into(), Thing::Send(id)),
        Automated::Knob(id, knob) => {
            let slot = s.project().slot(id);
            let knob = slot.and_then(|slot| moss_project_session::built_in_parameter(slot, knob));
            (
                knob.map_or("a knob".into(), super::effects::title),
                Thing::Slot(id),
            )
        }
        Automated::Parameter(id, key) => {
            let list = s.catalog.parameters.get(&id);
            let info = list.and_then(|list| list.iter().find(|p| p.id == key));
            let name = info.map_or(format!("parameter {key}"), super::effects::param_name);
            (name, Thing::Slot(id))
        }
        Automated::Tempo => return,
    };
    let reason = "The new track has no such control, its value there is not known, or it belongs to somebody else.";
    let curve = format!("{control} of {}", s.name_of(thing));
    s.left_out
        .push(json!({"automation": curve, "reason": reason}));
}

/// Who plays these regions, where that is an instrument of somebody else.
fn played_by_others(s: &ActionContext, ids: &[ClipId]) -> Vec<Value> {
    let clips = ids.iter().filter_map(|id| s.project().clip(*id));
    let slots: BTreeSet<_> = clips
        .filter(|clip| clip.kind == TrackKind::Instrument)
        .filter_map(|clip| Some(s.project().instrument(clip.sound_from)?.id))
        .collect();
    { slots.into_iter() }
        .filter_map(|id| {
            let owner = s.editor.name_of(s.editor.slot_locked_by(id)?);
            let name = s.project().slot(id)?.device.name();
            Some(json!({"instrument":name,"owner":owner}))
        })
        .collect()
}

fn copy_end(c: &Clip) -> Ticks {
    match c.looped {
        Loop::UntilNext => c.end(),
        _ => c.repeats_until,
    }
}

fn no_room() -> Problem {
    Problem::new(
        "no room for the copies before the project time limit. Choose fewer copies or an earlier position",
    )
}

// Jump over long obstacles even when the step is one tick. Bar distances
// increase across changes of meter, but need not increase uniformly.
fn first_multiple(minimum: Ticks, distance: impl Fn(i64) -> Ticks) -> i64 {
    let (mut lo, mut hi) = (1, 1);
    while distance(hi) < minimum {
        hi *= 2;
    }
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        if distance(mid) < minimum {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    lo
}

/// How far the whole group has to move to clear the current overlaps.
fn occupied(project: &Project, targets: &[ClipTarget]) -> Result<Ticks, Problem> {
    let mut skip = 0;
    let mut lanes = BTreeMap::new();
    for t in targets {
        let c = project.clip(t.clip).ok_or(EditError::NoSuchClip(t.clip))?;
        let pass = c.length_at(t.start, 1.);
        let length = match c.looped {
            Loop::Until(until) => (until - c.start).max(pass),
            _ => pass,
        };
        let end = t.start + length;
        if end > moss_project_model::MAX_TIME {
            return Err(no_room());
        }
        let lane = lanes.entry(t.track).or_insert_with(|| {
            // A loop to the next region takes up only one pass here.
            let mut through = 0;
            project
                .placed_on(t.track)
                .iter()
                .map(|placed| {
                    let clip = project.clip(placed.id).unwrap();
                    through = through.max(copy_end(clip));
                    (placed.start, through)
                })
                .collect::<Vec<_>>()
        });
        let before = lane.partition_point(|&(start, _)| start < end);
        if let Some(&(_, through)) = lane[..before].last() {
            skip = skip.max(through - t.start);
        }
    }
    Ok(skip)
}

/// Stretch MIDI regions, including controllers, to a length or by a ratio. Stretched aliases become independent.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Stretch {
    regions: Regions,
    length: Option<Length>,
    /// New duration divided by old duration.
    ratio: Option<f64>,
    /// Drag the left edge, keeping the end fixed.
    #[serde(default)]
    left: bool,
}
impl Act for Stretch {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        if self.length.is_some() == self.ratio.is_some() {
            return Err(Problem::new("Give length or ratio."));
        }
        let chosen = s.regions(&self.regions)?;
        let mut done = vec![];
        let mut changes = vec![];
        for c in &chosen.clips {
            if c.kind != TrackKind::Instrument {
                s.leave_out(
                    &chosen,
                    c,
                    "Choose MIDI or use set_region stretch_percent for audio.".into(),
                )?;
                continue;
            }
            if let Some(owner) = s.editor.notes_locked_by(c.source) {
                s.locked_notes(&chosen, c, owner)?;
                continue;
            }
            let ratio = if let Some(l) = &self.length {
                l.read(c.start, s.project())? as f64 / c.length as f64
            } else {
                self.ratio.unwrap_or_default()
            };
            if !(1.0..=moss_project_model::MAX_TIME as f64)
                .contains(&(ratio * c.length as f64).round())
            {
                s.leave_out(
                    &chosen,
                    c,
                    "Choose a positive duration within the song.".into(),
                )?;
                continue;
            }
            if let Err(e) = s.editor.stretch_from_edge(&[c.id], ratio, self.left) {
                s.leave_out(&chosen, c, format!("{e}. Try a shorter duration."))?;
                continue;
            }
            s.keep_numbers(c);
            let new = s.project().clip(c.id).ok_or(EditError::NoSuchClip(c.id))?;
            changes.push(json!({"from":position(new.start,s.bars()),"to":position(new.end(),s.bars()),"length":crate::musical_input::length(new.length,new.start,s.bars()),"detached":new.source!=c.source}));
            done.push(c.id);
        }
        Ok(json!({"regions":s.region_names(&done),"changes":changes}))
    }
}

/// Delete regions and their loops without deleting the tracks.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Delete {
    regions: Regions,
}
impl Act for Delete {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let ids: Vec<_> = s
            .regions(&self.regions)?
            .clips
            .iter()
            .map(|c| c.id)
            .collect();
        s.editor.delete_clips(&ids)?;
        Ok(json!({"deleted":s.region_names(&ids)}))
    }
}

fn cut(
    s: &mut ActionContext,
    regions: &Regions,
    mut split: impl FnMut(&mut ActionContext, &Clip) -> Result<Vec<ClipId>, Problem>,
) -> Result<Value, Problem> {
    let mut repeats = serde_json::Map::new();
    let mut result = each(s, regions, |s, c| {
        let parts = split(s, c)?;
        if c.repeats_until > c.end()
            && let Some(&last) = parts.last()
        {
            repeats.insert(
                s.name_of(Thing::Region(c.id)),
                json!(s.name_of(Thing::Region(last))),
            );
        }
        Ok(parts)
    })?;
    if !repeats.is_empty() {
        result["repeats"] = Value::Object(repeats);
        result["remarks"] = json!([
            "Only the last part of each loop repeats. To cut every pass, turn looping off and use copy_regions first."
        ]);
    }
    Ok(result)
}

/// Split inside a region. Both halves share the source. Only the right half loops.
/// To cut every pass, turn off looping and make copies first.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Split {
    regions: Regions,
    #[schemars(length(min = 1))]
    at: Vec<Position>,
}
impl Act for Split {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let mut cuts = self
            .at
            .iter()
            .map(|p| p.read(s.bars()))
            .collect::<Result<Vec<_>, _>>()?;
        cuts.sort_unstable();
        cuts.dedup();
        if cuts.is_empty() {
            return Err(Problem::new("give at least one position inside a region"));
        }
        cut(s, &self.regions, |s, c| {
            let mut ids = one(c);
            s.editor.group("Split Region", |e| {
                for &at in cuts.iter().rev().filter(|&&at| c.can_split_at(at)) {
                    ids.extend(e.split_clips(&[c.id], at)?);
                }
                Ok(())
            })?;
            if ids.len() == 1 {
                return Err(Problem::new(format!(
                    "choose a split position strictly inside the region ({} to {})",
                    position(c.start, s.bars()),
                    position(c.end(), s.bars())
                )));
            }
            ids[1..].reverse();
            Ok(ids)
        })
    }
}

/// Join at least two regions, or one looped region, per track in one step. MIDI and
/// unchanged consecutive parts of one recording join at once. For other audio, send
/// this action alone without "as" and read regions from the job. The new recording
/// sounds the same. It includes all loops, gains, fades, crossfades, Flex and pitch
/// edits. Undo to change them individually.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Join {
    regions: Regions,
    /// Name a single region that joins at once for later actions in this request.
    r#as: Option<String>,
}
impl Act for Join {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let chosen = s.regions(&self.regions)?;
        let mut groups = BTreeMap::new();
        for c in &chosen.clips {
            groups.entry(c.track).or_insert_with(Vec::new).push(c);
        }
        // Among others, a recording that repeats would need a job, and MIDI then does not join.
        if !chosen.is_named && groups.len() > 1 {
            let is_loop = |group: &[&Clip]| matches!(group, [one] if one.repeats());
            for (_, group) in groups.extract_if(.., |_, group| is_loop(group)) {
                let why = "name this region to join its repetitions";
                s.leave_out(&chosen, group[0], why.into())?;
            }
        }
        let mut usable = Vec::new();
        let mut will_record = false;
        for group in groups.values() {
            let ids: Vec<_> = group.iter().map(|c| c.id).collect();
            let at_once = s.editor.joins_at_once(&ids).and_then(|at_once| {
                if !chosen.is_named {
                    s.editor.check_not_frozen([group[0].track])?;
                    if !at_once {
                        Session::check_join_recording(s.editor, &ids)?;
                    }
                }
                Ok(at_once)
            });
            match at_once {
                Ok(at_once) => {
                    will_record |= !at_once;
                    usable.push((group, ids));
                }
                Err(error) => leave_out_track(s, &chosen, group, error)?,
            }
        }
        if will_record {
            if self.r#as.is_some() {
                return Err(Problem::new(
                    "Joining makes a new recording. Leave out “as” and read regions from the job.",
                ));
            }
            let mut ids = Vec::new();
            for (group, group_ids) in usable {
                if !chosen.is_named
                    && group[0].kind == TrackKind::Instrument
                    && let Err(error) = s.editor.preview(|e| e.join_clips(&group_ids).map(drop))
                {
                    leave_out_track(s, &chosen, group, error)?;
                } else {
                    ids.extend(group_ids);
                }
            }
            *s.work = Some(Work::Join {
                ids,
                flatten: false,
            });
            return Ok(json!({"queued":true}));
        }
        if usable.len() > 1 && self.r#as.is_some() {
            return Err(Problem::new(
                "Choose regions on one track or leave out “as”.",
            ));
        }
        let mut joined = Vec::new();
        for (group, ids) in usable {
            match s.editor.join_clips(&ids) {
                Ok(id) => joined.push(s.made(Thing::Region(id), self.r#as.as_deref())?),
                Err(error) => leave_out_track(s, &chosen, group, error)?,
            }
        }
        Ok(json!({"region":joined.first().filter(|_| joined.len()==1),"regions":joined}))
    }
}

/// These regions of one track do not join.
fn leave_out_track(
    s: &mut ActionContext,
    chosen: &Chosen,
    group: &[&Clip],
    error: EditError,
) -> Result<(), Problem> {
    let ids: Vec<_> = group.iter().map(|c| c.id).collect();
    let muted: Vec<_> = group.iter().filter(|c| c.muted).map(|c| c.id).collect();
    let why = if !muted.is_empty() && muted.len() < ids.len() {
        format!(
            "unmute {} or leave them out before joining",
            s.region_names(&muted).join(", ")
        )
    } else if chosen.is_named {
        return Err(Problem::new(format!(
            "{}: {error}",
            s.region_names(&ids).join(", ")
        )));
    } else {
        error.to_string()
    };
    for c in group {
        s.leave_out(chosen, c, why.clone())?;
    }
    Ok(())
}

/// Trim one or both region edges to song positions without moving the contents.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Trim {
    region: String,
    from: Option<Position>,
    to: Option<Position>,
}
impl Act for Trim {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let c = s.region(&self.region)?;
        let a = self.from.map_or(Ok(c.start), |p| p.read(s.bars()))?;
        let b = self.to.map_or(Ok(c.end()), |p| p.read(s.bars()))?;
        if a >= b {
            return Err(Problem::new("choose a right edge after the left edge"));
        }
        if b > c.end() {
            s.editor.trim_right(&[(c.id, b)])?;
        }
        if a != c.start {
            s.editor.trim_left(&[(c.id, a)])?;
        }
        if b < c.end() {
            s.editor.trim_right(&[(c.id, b)])?;
        }
        let after = s.region(&self.region)?;
        Ok(json!({"from":position(after.start,s.bars()),"to":position(after.end(),s.bars())}))
    }
}

#[derive(Deserialize, JsonSchema, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum Fade {
    Out,
    Crossfade,
    EqualPower,
    SCurve,
}

/// Rename, colour, mute, loop or change region gain, fades, crossfade, reverse, stretch and Follow Tempo.
/// Fades require audio. A live instrument cannot follow region gain.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Set {
    regions: Regions,
    name: Option<String>,
    /// #RRGGBB or auto.
    colour: Option<String>,
    mute: Option<bool>,
    /// A position is capped at the next region when this action runs.
    /// "next" follows later changes on this track. "off" stops looping.
    /// Change stretch_percent and follow_tempo in a separate action first.
    loop_until: Option<String>,
    #[schemars(range(min = -MAX_CLIP_GAIN_DB, max = MAX_CLIP_GAIN_DB))]
    gain_db: Option<f64>,
    #[schemars(range(min = 0., max = MAX_FADE_MS))]
    fade_in_ms: Option<f64>,
    #[schemars(range(min = 0., max = MAX_FADE_MS))]
    fade_out_ms: Option<f64>,
    /// -99 to 99. Zero is straight.
    #[schemars(range(min = CURVE.0, max = CURVE.1))]
    fade_in_curve: Option<i8>,
    /// -99 to 99. Zero is straight.
    #[schemars(range(min = CURVE.0, max = CURVE.1))]
    fade_out_curve: Option<i8>,
    /// Crossfade into the next touching region using fade_out_ms.
    fade_type: Option<Fade>,
    /// Requires a track without Flex Time. Enabling Slicing or Polyphonic
    /// plays reversed regions forward. Use bounce_in_place to keep the edits.
    reverse: Option<bool>,
    /// Audio duration, 25 to 400 percent of original.
    #[schemars(range(min = STRETCH.0, max = STRETCH.1))]
    stretch_percent: Option<f64>,
    follow_tempo: Option<bool>,
    /// Audio transposition in semitones, -24 to 24.
    #[schemars(range(min = TRANSPOSE.0, max = TRANSPOSE.1))]
    transpose: Option<i32>,
    /// Additional tuning in cents, -100 to 100.
    #[schemars(range(min = TUNE.0, max = TUNE.1))]
    fine_tune: Option<i32>,
}
impl Act for Set {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let colour = self.colour.as_deref().map(colour).transpose()?;
        let looped = match self.loop_until.as_deref() {
            None => None,
            Some("off") => Some(Loop::Off),
            Some("next") => Some(Loop::UntilNext),
            Some(p) => Some(Loop::Until(Position(p.into()).read(s.bars())?)),
        };
        if matches!(looped, Some(Loop::Until(_) | Loop::UntilNext))
            && (self.stretch_percent.is_some() || self.follow_tempo.is_some())
        {
            return Err(Problem::new(
                "set stretch_percent or follow_tempo first, then give loop_until in a second set_region",
            ));
        }
        if let Some(db) = self.gain_db {
            check(db, -MAX_CLIP_GAIN_DB, MAX_CLIP_GAIN_DB, "gain_db")?;
        }
        for (field, value) in [
            ("fade_in_ms", self.fade_in_ms),
            ("fade_out_ms", self.fade_out_ms),
        ] {
            if let Some(v) = value {
                check(v, 0., MAX_FADE_MS, field)?;
            }
        }
        for (field, value) in [
            ("fade_in_curve", self.fade_in_curve),
            ("fade_out_curve", self.fade_out_curve),
        ] {
            if let Some(v) = value {
                check(v.into(), CURVE.0, CURVE.1, field)?;
            }
        }
        if let Some(v) = self.stretch_percent {
            check(v, STRETCH.0, STRETCH.1, "stretch_percent")?;
        }
        if let Some(v) = self.transpose {
            check(v.into(), TRANSPOSE.0, TRANSPOSE.1, "transpose")?;
        }
        if let Some(v) = self.fine_tune {
            check(v.into(), TUNE.0, TUNE.1, "fine_tune")?;
        }
        let audio = self.transpose.is_some()
            || self.fine_tune.is_some()
            || self.follow_tempo.is_some()
            || self.fade_in_ms.is_some()
            || self.fade_out_ms.is_some()
            || self.fade_type.is_some()
            || self.reverse.is_some()
            || self.stretch_percent.is_some()
            || self.fade_in_curve.is_some()
            || self.fade_out_curve.is_some();
        let simple = !audio && colour.is_none();
        let mut settings = Vec::new();
        let mut limited = serde_json::Map::new();
        let mut live = Vec::new();
        let mut answer = each(s, &self.regions, |s, c| {
            if audio && c.kind != TrackKind::Audio {
                return Err(wrong_kind());
            }
            let mut setting = looped;
            if let Some(Loop::Until(wanted)) = looped {
                if wanted <= c.end() {
                    return Err(Problem::new("choose a loop end after the region"));
                }
                // Same limit as the upper-right handle in the tracks area.
                let next = s.project().next_start(c);
                let end = next.map_or(wanted, |next| wanted.min(next));
                if end <= c.end() {
                    return Err(Problem::new(
                        "no room to loop. Move the next region or shorten this one",
                    ));
                }
                setting = Some(Loop::Until(end));
            }
            if self.reverse == Some(true)
                && !moss_project_model::FlexMode::allows_reverse(
                    s.project().track(c.track).and_then(|track| track.flex),
                )
            {
                let track = s.name_of(Thing::Track(c.track));
                return Err(Problem::new(format!(
                    "Move this region to a track without Flex, turn off Flex on {track}, or use bounce_in_place and reverse the bounce."
                )));
            }
            let write = |e: &mut Editor| {
                let ids = &[c.id];
                if let Some(n) = &self.name {
                    e.rename_clips(ids, n)?;
                }
                if let Some(v) = colour {
                    e.set_clip_colour(ids, v)?;
                }
                if let Some(v) = self.mute {
                    e.mute_clips(ids, v)?;
                }
                if let Some(v) = setting {
                    e.loop_clips(ids, v)?;
                }
                if let Some(v) = self.gain_db {
                    e.set_clip_gain(ids, v)?;
                }
                for (incoming, ms) in [(true, self.fade_in_ms), (false, self.fade_out_ms)] {
                    if let Some(ms) = ms {
                        e.set_fade_length(ids, incoming, ms)?;
                    }
                }
                for (incoming, curve) in [(true, self.fade_in_curve), (false, self.fade_out_curve)]
                {
                    if let Some(v) = curve {
                        e.set_fade_curve(ids, incoming, v)?;
                    }
                }
                if let Some(v) = self.fade_type {
                    use moss_project_model::FadeType;
                    e.set_fade_type(
                        ids,
                        match v {
                            Fade::Out => FadeType::Out,
                            Fade::Crossfade => FadeType::X,
                            Fade::EqualPower => FadeType::EqP,
                            Fade::SCurve => FadeType::XS,
                        },
                    )?;
                }
                if let Some(v) = self.reverse {
                    e.set_region_reverse(ids, v)?;
                }
                if let Some(v) = self.stretch_percent {
                    e.set_region_stretch(ids, v)?;
                }
                if let Some(v) = self.transpose {
                    e.set_region_transpose(ids, v)?;
                }
                if let Some(v) = self.fine_tune {
                    e.set_region_fine_tune(ids, v)?;
                }
                if let Some(v) = self.follow_tempo {
                    e.set_follow_tempo(ids, v)?;
                }
                Ok(())
            };
            if simple {
                settings.push((c.id, setting));
            } else {
                s.editor.group("Change Region", write)?;
            }
            if self.gain_db.is_some()
                && c.kind == TrackKind::Instrument
                && c.pinned.is_none()
                && c.sound_from == c.track
                && let Some(i) = s.project().instrument(c.track)
                && !i.bypassed
                && (i.device.has_knobs() || s.catalog.live_instruments.contains(&i.id))
            {
                live.push(c.id);
            }
            if setting != looped
                && let Some(Loop::Until(end)) = setting
            {
                limited.insert(
                    s.name_of(Thing::Region(c.id)),
                    json!(position(end, s.bars())),
                );
            }
            Ok(one(c))
        })?;
        if !settings.is_empty() {
            s.editor.set_clip_settings(
                "Change Region",
                settings,
                self.name.as_deref(),
                self.mute,
                self.gain_db,
            )?;
        }
        if !limited.is_empty() {
            answer["loop_until"] = Value::Object(limited);
        }
        if !live.is_empty() {
            answer["gain_not_heard"] = json!({
                "regions":s.region_names(&live),
                "why":"The gain is stored but the live instrument ignores it. Use set_strip volume_db or change_notes velocity."
            });
        }
        Ok(answer)
    }
}

/// Give MIDI aliases independent notes so edits no longer follow the original.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Independent {
    regions: Regions,
}
impl Act for Independent {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        each(s, &self.regions, |s, c| {
            if c.kind != TrackKind::Instrument {
                return Err(Problem::new("choose a MIDI alias"));
            }
            s.editor.make_independent(&[c.id])?;
            s.keep_numbers(c);
            Ok(one(c))
        })
    }
}

/// Duplicate the music between two positions on chosen tracks. Trim copies at the borders.
/// Track automation and global lanes stay in place.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Part {
    tracks: Vec<TrackRef>,
    from: Position,
    to: Position,
    at: Position,
}
impl Act for Part {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let tracks = s.tracks(&self.tracks)?;
        let (a, b, at) = (
            self.from.read(s.bars())?,
            self.to.read(s.bars())?,
            self.at.read(s.bars())?,
        );
        if b <= a {
            return Err(Problem::new("choose an end after the start"));
        }
        let copies = s.editor.duplicate_part(&tracks, a, b, at)?;
        if copies.is_empty() {
            return Err(Problem::new("choose tracks with regions in the range"));
        }
        Ok(json!({"regions":s.region_names(&copies)}))
    }
}

/// Choose a whole take or comp by number from read takes. Both count from 1.
/// Quantize Locked microphones that recorded it together go along.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Choose {
    region: String,
    #[schemars(range(min = 1))]
    take: Option<usize>,
    #[schemars(range(min = 1))]
    comp: Option<usize>,
}
impl Act for Choose {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let c = s.region(&self.region)?;
        let choice = super::takes::choice(s, &c, self.take, self.comp)?;
        let before = Played::new(s);
        let chosen = s.editor.choose_take(c.id, choice);
        chosen.map_err(|e| s.name_regions(e))?;
        Ok(json!({"take":self.take,"comp":self.comp,"moved_with":before.moved_with(s, &c)}))
    }
}

/// What every take folder plays, to tell which ones go along with an edit.
pub(super) struct Played(BTreeMap<ClipId, Vec<moss_project_model::Section>>);

impl Played {
    pub(super) fn new(s: &ActionContext) -> Self {
        let p = s.project();
        let folders = p.clips().filter(|c| c.chosen.is_some());
        Self(folders.map(|c| (c.id, p.sections(c))).collect())
    }

    /// Include the other halves of a split on the named track too.
    pub(super) fn moved_with(self, s: &mut ActionContext, edited: &Clip) -> Vec<String> {
        let Self(now) = Self::new(s);
        let is_other = |id: &ClipId| *id != edited.id;
        let moved = now
            .into_iter()
            .filter(|(id, now)| self.0.get(id) != Some(now));
        let moved: Vec<_> = moved.map(|(id, _)| id).filter(is_other).collect();
        s.region_names(&moved)
    }
}

fn folder() -> Problem {
    Problem::new("Choose a take folder or use pack_takes first.")
}

/// Comp a performance from parts of audio takes. Later choices cover earlier ones.
/// Quantize Locked microphones that recorded it together get the same parts.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Comp {
    region: String,
    /// [from, to, take number] in song time. Null selects silence.
    #[serde(default)]
    #[schemars(with = "Vec<(Position, Position, Option<std::num::NonZeroUsize>)>")]
    parts: Vec<(Position, Position, Option<usize>)>,
    /// Start a new comp from what plays now. Omit parts to keep that copy.
    #[serde(default)]
    new: bool,
}
impl Act for Comp {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let c = s.region(&self.region)?;
        let id = s.name_of(Thing::Region(c.id));
        let invalid = || {
            Problem::new(format!(
                "{id}: read takes for the take numbers, or pack_takes first."
            ))
        };
        if c.chosen.is_none() {
            return Err(invalid());
        }
        if c.kind != TrackKind::Audio {
            return Err(Problem::new(format!(
                "{id}: MIDI takes cannot be put together. Use choose_take."
            )));
        }
        let numbers = self.parts.iter().filter_map(|part| part.2);
        let mut places = s.numbered(&c, List::Take, numbers)?.into_iter();
        let f = s.project().takes_of(&c).ok_or_else(invalid)?;
        // Adjacent strokes must use the same original cut. A compressed
        // recording may have several source ticks at that song position.
        let mut cuts = BTreeMap::new();
        for edge in f
            .takes
            .iter()
            .flat_map(|t| [t.start, t.end])
            .chain(
                s.project()
                    .sections(&c)
                    .iter()
                    .flat_map(|part| [part.start, part.end]),
            )
            .chain([c.source_start, c.source_end])
        {
            cuts.insert(c.to_timeline(edge), edge);
        }
        let mut parts = vec![];
        for (i, (a, b, n)) in self.parts.into_iter().enumerate() {
            let (from, to) = (a.read(s.bars())?, b.read(s.bars())?);
            let part = format!("part {} from {} to {}", i + 1, a.0, b.0);
            if from >= to {
                return Err(Problem::new(format!(
                    "{id}: {part} must end after it begins."
                )));
            }
            if from < c.start || to > c.end() {
                let shown = [c.start, c.end()].map(|at| position(at, s.bars()));
                return Err(Problem::new(format!(
                    "{id}: {part} is outside the region, which shows {}. Shorten the part, or pull the edge out with trim_region.",
                    shown.join(" to ")
                )));
            }
            let take = if let Some(n) = n {
                let take = places.next().and_then(|i| f.takes.get(i));
                let take = take.ok_or_else(invalid)?;
                if from < c.to_timeline(take.start) || to > c.to_timeline(take.end) {
                    let from = position(c.to_timeline(take.start.max(c.source_start)), s.bars());
                    let to = position(c.to_timeline(take.end.min(c.source_end)), s.bars());
                    let id = s.name_of(Thing::Region(c.id));
                    return Err(Problem::new(format!(
                        "{id}: {part} is too long, as take {n} covers {from} to {to}. Shorten the part or choose another take."
                    )));
                }
                Some(take)
            } else {
                None
            };
            let (first, last) = take.map_or((c.source_start, c.source_end), |t| {
                (t.start.max(c.source_start), t.end.min(c.source_end))
            });
            let [start, end] = [from, to].map(|t| {
                cuts.get(&t)
                    .copied()
                    .filter(|v| (first..=last).contains(v))
                    .unwrap_or_else(|| c.source_between(t, first, last))
            });
            if start >= end {
                return Err(Problem::new(format!(
                    "{id}: {part} is too short. Choose a longer part."
                )));
            }
            parts.push(Stroke {
                start,
                end,
                take: take.map(|t| t.id),
            });
        }
        let before = Played::new(s);
        if self.new {
            let made = s.editor.new_comp(c.id);
            made.map_err(|e| s.name_regions(e))?;
        } else if parts.is_empty() {
            return Err(Problem::new(format!(
                "{id}: give at least one part or new:true."
            )));
        }
        let comped = s.editor.comp(c.id, &parts);
        let choice = comped.map_err(|e| s.name_regions(e))?;
        let moved = before.moved_with(s, &c);
        let current = s.project().clip(c.id).ok_or_else(invalid)?;
        let f = s.project().takes_of(current).ok_or_else(invalid)?;
        let comp = f.comps.iter().position(|v| Choice::Comp(v.id) == choice);
        let mut answer = json!({"region":id,"plays":f.name_of(choice),"parts":f.parts(choice).len(),"moved_with":moved});
        answer["comp"] = json!(s.tell(c.id, List::Comp, comp.as_slice())?.pop());
        Ok(answer)
    }
}

/// Flatten the current choice into one region per part. With merge:true, send this
/// action alone. If the reply has a job, read the regions from its result.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Flatten {
    regions: Regions,
    /// Make one region per folder with its name. A whole take needs no new file.
    /// Undo to edit the takes again.
    #[serde(default)]
    merge: bool,
}
impl Act for Flatten {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        if self.merge {
            let chosen = s.regions(&self.regions)?;
            let mut ids = Vec::new();
            for c in &chosen.clips {
                if c.chosen.is_none() {
                    s.leave_out(&chosen, c, folder().text)?;
                    continue;
                }
                if !chosen.is_named {
                    let merge = s.editor.check_not_frozen([c.track]).and_then(|()| {
                        match s.editor.preview(|e| e.merge_takes(c.id).map(drop)) {
                            Ok(_) => Ok(()),
                            Err(EditError::NeedsRecording) => {
                                Session::check_join_recording(s.editor, &[c.id])
                            }
                            Err(error) => Err(error),
                        }
                    });
                    if let Err(error) = merge {
                        s.leave_out(&chosen, c, error.to_string())?;
                        continue;
                    }
                }
                ids.push(c.id);
            }
            if ids.is_empty() {
                return Ok(json!({"regions":[]}));
            }
            *s.work = Some(Work::Join { ids, flatten: true });
            return Ok(json!({"queued":true}));
        }
        each(s, &self.regions, |s, c| {
            if c.chosen.is_none() {
                return Err(folder());
            }
            Ok(s.editor.flatten_takes(&[c.id])?)
        })
    }
}

/// Slice recordings at detected hits. Only the last slice loops. To slice every pass, turn off looping and make copies first.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Slice {
    regions: Regions,
    /// Minimum hit strength from 0 to 1.
    #[schemars(range(min = 0., max = 1.))]
    strength: Option<f64>,
}
impl Act for Slice {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let min = check(self.strength.unwrap_or(0.), 0., 1., "strength")?;
        cut(s, &self.regions, |s, c| {
            if c.kind != TrackKind::Audio {
                return Err(wrong_kind());
            }
            let hits: Vec<_> = s
                .transients(c)?
                .into_iter()
                .filter(|h| h.1 >= min)
                .map(|h| h.0)
                .collect();
            let parts = s.editor.slice_clip(c.id, &hits);
            if matches!(parts, Err(EditError::Impossible(why)) if why == moss_project_model::NO_CUT)
            {
                let id = s.name_of(Thing::Region(c.id));
                let weaker = if min > 0. {
                    "Try a lower strength or read"
                } else {
                    "Read"
                };
                return Err(Problem::new(format!(
                    "there are no further hits to cut at. {weaker} {id} again."
                )));
            }
            Ok(parts?)
        })
    }
}

/// Reset Flex markers on these regions and their Quantize Locked microphones.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Reset {
    regions: Regions,
}
impl Act for Reset {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let chosen = s.regions(&self.regions)?;
        let before = super::timing::FlexChanges::new(
            s,
            chosen
                .clips
                .iter()
                .filter(|c| c.kind == TrackKind::Audio)
                .map(|c| c.id),
        );
        let mut answer = each(s, &self.regions, |s, c| {
            if c.kind != TrackKind::Audio {
                return Err(wrong_kind());
            }
            s.partners(c.id)?;
            s.editor.reset_flex(&[c.id])?;
            Ok(one(c))
        })?;
        before.report(s, &mut answer);
        Ok(answer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use moss_project_model::{
        CLIP_VISITS, Clock, Person, PersonId, TICKS_PER_QUARTER as BEAT, demo::SplitMix64,
    };

    #[test]
    fn free_room_is_the_same_as_by_going_through_all_regions() {
        let person = Person {
            id: PersonId::from_raw(1),
            name: "Anna".into(),
            colour: None,
        };
        let mut editor = Editor::with_session(person, 100 << 40, Clock::fixed(1_000_000));
        let tracks = ["Keys", "Bass", "Organ"]
            .map(|name| editor.add_track(TrackKind::Instrument, name, None).unwrap());
        let mut rng = SplitMix64(19);
        let first = tracks.map(|track| {
            let first = editor.add_midi_clip(track, 0, BEAT, "").unwrap();
            editor.loop_clips(&[first], Loop::UntilNext).unwrap();
            editor.add_midi_clip(track, 8 * BEAT, 2 * BEAT, "").unwrap();
            for n in 0..32 {
                let start = (16 + rng.below(48) as Ticks) * BEAT;
                let length = (1 + rng.below(12) as Ticks) * BEAT;
                let clip = editor.add_midi_clip(track, start, length, "").unwrap();
                let looped = match n % 3 {
                    0 => Loop::Until(start + length + 8 * BEAT),
                    1 => Loop::UntilNext,
                    _ => Loop::Off,
                };
                editor.loop_clips(&[clip], looped).unwrap();
            }
            first
        });
        let project = editor.project();
        let check = |targets: &[ClipTarget]| {
            let mut skip = 0;
            for t in targets {
                let c = project.clip(t.clip).unwrap();
                let pass = c.length_at(t.start, 1.);
                let length = match c.looped {
                    Loop::Until(until) => (until - c.start).max(pass),
                    _ => pass,
                };
                let end = t.start + length;
                for other in project.clips().filter(|c| c.track == t.track) {
                    if other.start < end {
                        skip = skip.max(copy_end(other) - t.start);
                    }
                }
            }
            CLIP_VISITS.set(0);
            assert_eq!(occupied(project, targets).unwrap(), skip, "{targets:?}");
            assert_eq!(CLIP_VISITS.get(), 0, "no way through all regions");
        };
        // The next region starts at the far edge, and the loop counts as one pass.
        check(&[ClipTarget {
            clip: first[0],
            track: tracks[1],
            start: 7 * BEAT,
        }]);
        let clips: Vec<_> = project.clips().map(|c| c.id).collect();
        for _ in 0..32 {
            let targets: [_; 12] = std::array::from_fn(|_| ClipTarget {
                clip: clips[rng.below(clips.len() as u64) as usize],
                track: tracks[rng.below(3) as usize],
                start: rng.below(80) as Ticks * BEAT,
            });
            for target in &targets {
                check(std::slice::from_ref(target));
            }
            check(&targets);
        }
    }
}
