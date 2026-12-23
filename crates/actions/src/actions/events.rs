//! Visible note numbers and MIDI controller steps.
use super::{Act, Action, action};
use crate::list_numbers::List;
use crate::short_ids::Thing;
use crate::{
    Problem,
    action_context::{ActionContext, Regions},
    musical_input::{Length, Pitch, Position, check, pitch, position},
};
use moss_project_model::{Clip, ClipId, ControlKind, Note, SourceId, Ticks, TrackKind};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

const GROUP: &str = "Notes";
pub(super) const VELOCITY: (u8, u8) = (1, 127);
const DELTA: (i16, i16) = (-126, 126);
const SCALE: (f64, f64) = (0., 12700.);
const PARTS: (u16, u16) = (2, 500);
/// Notes of an answer that a musician has to judge.
const DOUBTFUL: usize = 50;
pub(super) const ACTIONS: &[Action] = &[
    action::<Split>("split_notes", GROUP, r#"{"regions":"r1","parts":2}"#),
    action::<Join>("join_notes", GROUP, r#"{"regions":"r1"}"#),
    action::<Overlaps>("remove_overlaps", GROUP, r#"{"regions":"r1"}"#),
    action::<Change>(
        "change_notes",
        GROUP,
        r#"{"regions":"r1","choose":{"numbers":[1]},"velocity":88,"length":"1/8"}"#,
    ),
    action::<Delete>(
        "delete_notes",
        GROUP,
        r#"{"regions":"r1","choose":{"from":"1","to":"1.2"}}"#,
    ),
    action::<Transpose>("transpose", GROUP, r#"{"regions":"r1","semitones":12}"#),
    action::<Legato>("legato", GROUP, r#"{"regions":"r1"}"#),
    action::<Speed>(
        "change_speed",
        GROUP,
        r#"{"regions":"r1","speed":"double"}"#,
    ),
    action::<Write>(
        "write_controller",
        GROUP,
        r#"{"region":"r1","controller":"pedal","from":"1","to":"1.3","points":[["1",1]]}"#,
    ),
    action::<Erase>(
        "delete_controller",
        GROUP,
        r#"{"region":"r1","controller":"modulation","from":"1","to":"2"}"#,
    ),
];

/// The events are shared by aliases. Keep their old snapshots until we
/// know whether the edit actually changed a source or extended a region.
pub(super) struct Linked {
    /// Copies of a take folder play the same takes.
    copies: BTreeSet<ClipId>,
    regions: Vec<(ClipId, Ticks, bool)>,
    sources: std::collections::BTreeMap<moss_project_model::SourceId, Events>,
}
struct Events {
    notes: std::sync::Arc<Vec<Note>>,
    controls: std::sync::Arc<Vec<moss_project_model::Control>>,
}
impl Linked {
    pub(super) fn new(s: &ActionContext, ids: impl IntoIterator<Item = ClipId>) -> Self {
        let chosen: BTreeSet<_> = ids.into_iter().collect();
        let p = s.project();
        let mut sources = std::collections::BTreeMap::new();
        for c in chosen
            .iter()
            .filter_map(|&id| p.clip(id))
            .filter(|c| c.kind == TrackKind::Instrument)
        {
            sources.entry(c.source).or_insert_with(|| Events {
                notes: p.notes(c.source),
                controls: p.controls(c.source),
            });
        }
        let regions = p
            .clips()
            .filter(|c| sources.contains_key(&c.source))
            .map(|c| (c.id, c.end(), chosen.contains(&c.id)))
            .collect();
        Self {
            copies: BTreeSet::new(),
            regions,
            sources,
        }
    }

    pub(super) fn report(self, s: &mut ActionContext, answer: &mut Value) {
        let changed: BTreeSet<_> = self
            .sources
            .into_iter()
            .filter_map(|(id, old)| {
                (s.project().notes(id) != old.notes || s.project().controls(id) != old.controls)
                    .then_some(id)
            })
            .collect();
        let mut grew = serde_json::Map::new();
        let mut linked: Vec<_> = self.copies.into_iter().collect();
        for (id, end, chosen) in self.regions {
            let Some(c) = s.project().clip(id) else {
                continue;
            };
            if changed.contains(&c.source) && !chosen {
                linked.push(id);
            }
            if c.end() > end {
                let at = crate::musical_input::position(c.end(), s.bars());
                grew.insert(s.name_of(Thing::Region(id)), json!(at));
            }
        }
        if !grew.is_empty() {
            answer["grew"] = Value::Object(grew);
        }
        if !linked.is_empty() {
            answer["linked_regions"] = json!(s.region_names(&linked));
        }
    }
}

/// One key, or the inclusive low and high ones.
#[derive(Deserialize, JsonSchema)]
#[serde(untagged)]
enum Keys {
    One(Pitch),
    Range([Pitch; 2]),
}

/// Match note starts in song time. All filters apply together.
#[derive(Deserialize, JsonSchema, Default)]
#[serde(deny_unknown_fields)]
pub(super) struct Choose {
    from: Option<Position>,
    /// Exclusive.
    to: Option<Position>,
    /// One pitch, or the inclusive low and high ones.
    pitch: Option<Keys>,
    /// Inclusive, from 1 through 127.
    #[schemars(inner(range(min = VELOCITY.0, max = VELOCITY.1)))]
    velocity: Option<[u8; 2]>,
    /// Visible note or hit numbers from read region or read flex. Name one region.
    #[schemars(length(min = 1), inner(range(min = 1)))]
    numbers: Option<BTreeSet<usize>>,
    /// Leave out these note or hit numbers. Name one region.
    #[schemars(length(min = 1), inner(range(min = 1)))]
    except: Option<BTreeSet<usize>>,
}
impl Choose {
    pub(super) fn matching(
        &self,
        s: &mut ActionContext,
        c: &Clip,
        regions: usize,
        list: List,
    ) -> Result<impl Fn(usize, Ticks) -> bool + use<>, Problem> {
        if list != List::Note && (self.pitch.is_some() || self.velocity.is_some()) {
            return Err(Problem::new(
                "Use choose.pitch and velocity only for MIDI. Choose recording hits by number or time.",
            ));
        }
        let from = self.from.as_ref().map_or(Ok(0), |p| p.read(s.bars()))?;
        let to = self
            .to
            .as_ref()
            .map_or(Ok(Ticks::MAX), |p| p.read(s.bars()))?;
        if from >= to {
            let from = self.from.as_ref().map_or("1", |p| &p.0);
            let to = self.to.as_ref().map_or("end", |p| &p.0);
            return Err(Problem::new(format!(
                "choose.from ({from}) must precede choose.to ({to}). Give an increasing range."
            )));
        }
        let mut places = |ids: &BTreeSet<usize>| {
            if regions != 1 || ids.is_empty() || ids.contains(&0) {
                return Err(Problem::new(
                    "Read one region and choose note numbers or hit numbers from 1 through its last visible entry.",
                ));
            }
            s.numbered(c, list, ids.iter().copied())
                .map(|v| v.into_iter().collect::<BTreeSet<_>>())
        };
        let include = self.numbers.as_ref().map(&mut places).transpose()?;
        let except = self
            .except
            .as_ref()
            .map(places)
            .transpose()?
            .unwrap_or_default();
        Ok(move |i, t| {
            (from..to).contains(&t)
                && include.as_ref().is_none_or(|v| v.contains(&i))
                && !except.contains(&i)
        })
    }

    pub(super) fn pick(
        &self,
        s: &mut ActionContext,
        c: &Clip,
        regions: usize,
    ) -> Result<Vec<Note>, Problem> {
        let matches = self.matching(s, c, regions, List::Note)?;
        let (lo, hi) = match &self.pitch {
            Some(Keys::One(key)) => (key.read()?, key.read()?),
            Some(Keys::Range([a, b])) => (a.read()?, b.read()?),
            None => (0, 127),
        };
        let [min, max] = self.velocity.unwrap_or([1, 127]);
        if lo > hi {
            return Err(Problem::new(format!(
                "choose.pitch [{lo},{hi}] must start with the lower pitch. Try [{hi},{lo}]."
            )));
        }
        if min > max || min < VELOCITY.0 || max > VELOCITY.1 {
            return Err(Problem::new(format!(
                "choose.velocity [{min},{max}] must go from low to high within 1 to 127."
            )));
        }
        let notes = s.project().notes(c.source);
        let shown = notes
            .iter()
            .filter(|n| (c.source_start..c.source_end).contains(&n.start));
        let picked: Vec<_> = shown
            .enumerate()
            .filter(|(i, n)| {
                matches(*i, c.to_timeline(n.start))
                    && (lo..=hi).contains(&n.key)
                    && (self.velocity.is_none() || (min..=max).contains(&n.velocity))
            })
            .map(|(_, n)| *n)
            .collect();
        Ok(picked)
    }
}

pub(super) fn no_match(
    s: &mut ActionContext,
    regions: &[ClipId],
    choose: Option<&Choose>,
) -> Problem {
    if s.left_out.is_empty() {
        let mut filters = Vec::new();
        if let Some(q) = choose {
            if q.velocity.is_some() {
                filters.push("velocity");
            }
            if q.pitch.is_some() {
                filters.push("pitch");
            }
            if q.from.is_some() || q.to.is_some() {
                filters.push("from/to");
            }
            if q.except.is_some() {
                filters.push("except");
            }
            if q.numbers.is_some() {
                filters.push("numbers");
            }
        }
        let mut text = if filters.is_empty() {
            "no notes match. Choose a region with visible notes or add notes first.".into()
        } else {
            let filters = filters.join(", ");
            format!("no notes match. Remove or adjust the {filters} filter in choose.")
        };
        if let Some(held) = regions.iter().find_map(|&id| held_into(s, id)) {
            text = format!("{text} {held}");
        }
        return Problem::new(text);
    }
    let mut reasons: BTreeMap<String, Vec<&str>> = BTreeMap::new();
    for row in &s.left_out {
        let id = row["region"].as_str().unwrap_or_default();
        let reason = row["reason"].as_str().unwrap_or_default();
        let owner = row["owner"]
            .as_str()
            .map_or(String::new(), |who| format!("locked by {who}. "));
        let reason = format!("{owner}{}", reason.trim_end_matches('.'));
        reasons.entry(reason).or_default().push(id);
    }
    let reasons: Vec<_> = reasons
        .iter()
        .map(|(reason, ids)| format!("{}: {reason}.", ids.join(", ")))
        .collect();
    Problem::new(reasons.join(" "))
}

/// What sounds in a region without beginning there belongs to the region that shows its
/// beginning.
fn held_into(s: &mut ActionContext, region: ClipId) -> Option<String> {
    let p = s.project();
    let clip = p.clip(region)?.clone();
    let held = p.notes_held_into(&clip);
    let shows = |c: &&Clip, n: &Note| {
        let window = c.source_start..c.source_end;
        c.source == clip.source
            && c.midi_origin() == clip.midi_origin()
            && window.contains(&n.start)
    };
    let owner = held.iter().find_map(|note| {
        let owner = p.clips_on(clip.track).find(|c| shows(c, note))?;
        Some((*note, owner.id))
    });
    let (note, owner) = match owner {
        Some((note, owner)) => (note, Some(owner)),
        None => (*held.first()?, None),
    };
    let start = clip.to_timeline(note.start);
    let name = s.name_of(Thing::Region(region));
    let begins = match (owner, start < 0) {
        (Some(owner), _) => {
            let owner = s.name_of(Thing::Region(owner));
            format!(
                "at {} in {owner}. Change it there",
                position(start, s.bars())
            )
        }
        (None, false) => format!(
            "at {}, where no region shows it. Pull the left edge out to there with trim_region",
            position(start, s.bars())
        ),
        (None, true) => "before the song. Move the region to the right, then pull its left \
                         edge out with trim_region"
            .into(),
    };
    let key = pitch(note.key);
    Some(format!("{name} also plays {key}, which begins {begins}"))
}

/// Compare only notes that both windows show. An unfiltered legato can
/// end at the next chord in the longer window or at the shorter one's edge.
fn conflict(
    s: &ActionContext,
    clip: &Clip,
    original: &[Note],
    changed: &[Note],
    unfiltered: bool,
    change: &impl Fn(&ActionContext, &Clip, &mut [Note]) -> Result<(), Problem>,
) -> Option<ClipId> {
    for other in s.project().clips().filter(|c| {
        c.source == clip.source
            && (c.source_start, c.source_end) != (clip.source_start, clip.source_end)
    }) {
        let visible = |n: &Note| (other.source_start..other.source_end).contains(&n.start);
        if !original.iter().any(visible) {
            continue;
        }
        let mut there: Vec<_> = if unfiltered && clip.source_end < other.source_end {
            s.project()
                .notes(clip.source)
                .iter()
                .copied()
                .filter(visible)
                .collect()
        } else {
            original.iter().copied().filter(visible).collect()
        };
        let wanted = changed
            .iter()
            .zip(original)
            .filter(|(_, n)| visible(n))
            .map(|(n, _)| n);
        let ids: BTreeSet<_> = original.iter().map(|n| n.id).collect();
        if change(s, other, &mut there).is_err()
            || there.iter().filter(|n| ids.contains(&n.id)).ne(wanted)
        {
            return Some(other.id);
        }
    }
    None
}

#[derive(Clone, Copy, PartialEq)]
enum Edges {
    Independent,
    Speed,
    Legato,
}

enum Edit<'a> {
    Harmony(Harmony),
    Semitones,
    Change(&'a str, Edges),
    Delete,
    /// At song positions or into equal parts.
    Split(Vec<Ticks>, Option<u16>),
    Join,
    Overlaps,
}

/// What is chosen in the regions that share these notes.
#[derive(Default)]
struct Picked {
    /// Of each region, without those that an earlier one has.
    notes: Vec<Vec<Note>>,
    /// Positions in the source from all of its regions.
    cuts: Vec<Ticks>,
}

impl Edit<'_> {
    /// Keep the note numbers stable by applying only after selection is complete.
    /// Returns how many notes were added and removed.
    fn apply(
        &self,
        s: &mut ActionContext,
        source: SourceId,
        picked: &mut Picked,
    ) -> Result<(usize, usize), Problem> {
        let ids = |notes: &[Note]| notes.iter().map(|n| n.id).collect::<Vec<_>>();
        let mut notes = picked.notes.concat();
        match self {
            Edit::Harmony(_) | Edit::Semitones => {
                s.editor.change_notes(source, &notes, "Transpose Notes")?
            }
            Edit::Change(label, _) => s.editor.change_notes(source, &notes, label)?,
            Edit::Overlaps => {
                notes.sort_by_key(|n| n.start);
                Note::connect(&mut notes, false, None);
                s.editor.change_notes(source, &notes, "Remove Overlaps")?;
            }
            Edit::Delete => s.editor.delete_notes(source, &ids(&notes))?,
            Edit::Join => {
                let mut kept = 0;
                for part in &picked.notes {
                    kept += s.editor.join_notes(source, &ids(part))?.len();
                }
                if kept == notes.len() {
                    return Err(Problem::new("Choose at least two notes of the same pitch."));
                }
                return Ok((0, notes.len() - kept));
            }
            Edit::Split(_, parts) => {
                let cuts = &mut picked.cuts;
                cuts.sort_unstable();
                cuts.dedup();
                let pieces = |n: &Note| match parts {
                    Some(k) => usize::from(*k) - 1,
                    None => {
                        cuts.partition_point(|&t| t < n.end())
                            - cuts.partition_point(|&t| t <= n.start)
                    }
                };
                let count: usize = notes.iter().map(pieces).sum();
                // Each new id alone occupies sixteen bytes in the change.
                if count > moss_project_session::MAX_CHANGE / 16 {
                    return Err(Problem::new(
                        "Split fewer notes or use fewer parts so the change can be shared.",
                    ));
                }
                if count == 0 {
                    return Err(Problem::new(
                        "Choose positions inside the region and its selected notes.",
                    ));
                }
                let new = s.editor.split_notes(source, &ids(&notes), cuts, *parts)?;
                return Ok((new.len(), 0));
            }
        }
        Ok((0, 0))
    }
}

/// Regions that share their notes are edited as one, so that each note changes once.
fn edit(
    s: &mut ActionContext,
    regions: &Regions,
    choose: Option<Choose>,
    op: Edit,
    change: impl Fn(&ActionContext, &Clip, &mut [Note]) -> Result<(), Problem>,
) -> Result<Value, Problem> {
    let mut chosen = s.regions(regions)?;
    chosen.clips.sort_by_key(Clip::midi_origin);
    let unfiltered = choose.is_none();
    let q = choose.unwrap_or_default();
    let mut matched = Vec::new();
    let mut seen = BTreeSet::new();
    let mut without_match = Vec::new();
    let mut edits = BTreeMap::<_, Picked>::new();
    let mut shared = 0;
    let mut outside = Vec::new();
    let mut count = 0;
    let mut sung = BTreeSet::new();
    let mut copies = BTreeSet::new();
    for c in &chosen.clips {
        if let Edit::Harmony(h) = op
            && c.kind == TrackKind::Audio
        {
            let id = s.name_of(Thing::Region(c.id));
            let selection = match super::pitch::choose(s, &id, h.take, None) {
                Ok(v) => v,
                Err(e) if e.is_early => return Err(e),
                Err(e) => {
                    s.leave_out(&chosen, c, e.text)?;
                    continue;
                }
            };
            let target = selection.target;
            let matches = q.matching(
                s,
                &selection.clip,
                chosen.clips.len(),
                List::Pitch(target.1),
            )?;
            let p = s.project();
            let clip = &selection.clip;
            let r = super::pitch::recording(p, clip, &id)?;
            let h = Harmony {
                scale: super::pitch::as_sung(h.scale, clip),
                ..h
            };
            let mut shifts = BTreeMap::new();
            let mut found = false;
            for (i, n) in selection.all.into_iter().enumerate() {
                if !matches(i, super::pitch::span(p, clip, r, n).0) {
                    continue;
                }
                found = true;
                if let Some(take) = target.1
                    && !sung.insert((take, n.from))
                {
                    shared += 1;
                    continue;
                }
                let key = (n.cents() + 50).div_euclid(100);
                let (by, off) = h.interval(key);
                if off {
                    let place = (c.id, List::Pitch(target.1), i);
                    outside.push((place, key.clamp(0, 127) as u8));
                }
                shifts.entry(by).or_insert_with(Vec::new).push(n);
            }
            if !found {
                without_match.push(c.id);
            }
            for (by, notes) in shifts {
                s.editor.shift_pitch(target, &notes, by * 100)?;
                count += notes.len();
            }
            if found {
                copies.extend(super::pitch::copies(s, target));
            }
            continue;
        }
        if c.kind != TrackKind::Instrument {
            let why = if matches!(op, Edit::Semitones) {
                "For a recording, use set_region with transpose to shift it by semitones."
            } else {
                "choose a MIDI region for notes"
            };
            s.leave_out(&chosen, c, why.into())?;
            continue;
        }
        if let Some(owner) = s.editor.notes_locked_by(c.source) {
            s.locked_notes(&chosen, c, owner)?;
            continue;
        }
        let mut picked = q.pick(s, c, chosen.clips.len())?;
        if picked.is_empty() {
            without_match.push(c.id);
            continue;
        }
        if !picked.iter().all(|n| seen.contains(&n.id)) {
            let original = picked.clone();
            if let Err(e) = change(s, c, &mut picked) {
                s.leave_out(&chosen, c, e.text)?;
                continue;
            }
            if let Edit::Change(_, edges @ (Edges::Speed | Edges::Legato)) = op
                && let Some(id) = conflict(
                    s,
                    c,
                    &original,
                    &picked,
                    unfiltered && edges == Edges::Legato,
                    &change,
                )
            {
                let other = s.name_of(Thing::Region(id));
                let why = format!(
                    "Shared notes need different edits in {other}. Use make_independent on one region first."
                );
                s.leave_out(&chosen, c, why)?;
                continue;
            }
            if picked
                .iter()
                .any(|n| n.start < 0 || n.length <= 0 || n.end() > moss_project_model::MAX_TIME)
            {
                s.leave_out(
                    &chosen,
                    c,
                    "Choose a start and length within the source, or move the region first.".into(),
                )?;
                continue;
            }
        }
        matched.push(c);
        let part = edits.entry(c.source).or_default();
        // A later alias can supply another cut in the same note.
        if let Edit::Split(at, _) = &op {
            let inside = at.iter().filter(|&&t| c.start < t && t < c.end());
            part.cuts.extend(inside.map(|&t| c.to_source(t)));
        }
        // Already edited notes still mark the next chord for legato.
        let before = picked.len();
        picked.retain(|n| seen.insert(n.id));
        shared += before - picked.len();
        part.notes.push(picked);
    }
    // Match aliases against the same notes, even for deletion or a change
    // to the very value the filter tests.
    let mut linked = Linked::new(s, matched.iter().map(|c| c.id));
    copies.retain(|id| chosen.clips.iter().all(|c| c.id != *id));
    linked.copies = copies;
    let (mut added, mut removed) = (0, 0);
    for (source, mut picked) in edits {
        match op.apply(s, source, &mut picked) {
            Ok((new, gone)) => {
                count += picked.notes.iter().map(Vec::len).sum::<usize>();
                added += new;
                removed += gone;
            }
            Err(e) => {
                for c in matched.extract_if(.., |c| c.source == source) {
                    s.leave_out(&chosen, c, e.text.clone())?;
                }
            }
        }
    }
    if count == 0 {
        return Err(no_match(s, &without_match, Some(&q)));
    }
    let mut answer = json!({"notes":count,"shared_notes_counted_once":shared});
    if let Edit::Harmony(h) = op {
        answer["notes_moved"] = json!(if h.steps == 0 { 0 } else { count });
        h.report(s, &matched, &linked, outside, &mut answer)?;
    }
    if matches!(op, Edit::Split(..) | Edit::Join | Edit::Overlaps) {
        let ids: Vec<_> = matched.iter().map(|c| c.id).collect();
        answer["regions"] = json!(s.region_names(&ids));
        answer["added"] = json!(added);
        answer["removed"] = json!(removed);
    }
    if !without_match.is_empty() {
        answer["without_match"] = json!(s.region_names(&without_match));
    }
    linked.report(s, &mut answer);
    Ok(answer)
}

/// Change pitch, start or length. Choose one velocity edit. add_velocity keeps differences until clipped, scale_velocity uses percent, velocity sets all alike.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Change {
    regions: Regions,
    choose: Option<Choose>,
    pitch: Option<Pitch>,
    start: Option<Position>,
    /// Move the selected notes together by a signed length instead of setting start.
    by: Option<Length>,
    length: Option<Length>,
    #[schemars(range(min = VELOCITY.0, max = VELOCITY.1))]
    velocity: Option<u8>,
    /// Add an integer from -126 to 126, limited per note to 1–127.
    #[schemars(range(min = DELTA.0, max = DELTA.1))]
    add_velocity: Option<i16>,
    #[schemars(range(min = SCALE.0, max = SCALE.1))]
    scale_velocity: Option<f64>,
}
impl Act for Change {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let velocities = [
            self.velocity.is_some(),
            self.scale_velocity.is_some(),
            self.add_velocity.is_some(),
        ]
        .into_iter()
        .filter(|&set| set)
        .count();
        if velocities > 1 {
            return Err(Problem::new(
                "choose only one of velocity, add_velocity or scale_velocity",
            ));
        }
        if self.start.is_some() && self.by.is_some() {
            return Err(Problem::new("Choose start or by."));
        }
        if velocities == 0
            && self.by.is_none()
            && self.pitch.is_none()
            && self.start.is_none()
            && self.length.is_none()
        {
            return Err(Problem::new(
                "give a pitch, start, by, length or velocity to change",
            ));
        }
        let pitch = self.pitch.map(|p| p.read()).transpose()?;
        let start = self.start.map(|p| p.read(s.bars())).transpose()?;
        if let Some(v) = self.velocity {
            check(v.into(), VELOCITY.0.into(), VELOCITY.1.into(), "velocity")?;
        }
        if let Some(v) = self.add_velocity {
            check(v.into(), DELTA.0.into(), DELTA.1.into(), "add_velocity")?;
        }
        if let Some(v) = self.scale_velocity {
            check(v, SCALE.0, SCALE.1, "scale_velocity")?;
        }
        edit(
            s,
            &self.regions,
            self.choose,
            Edit::Change("Change Notes", Edges::Independent),
            |s, c, notes| {
                if let Some(length) = &self.by {
                    let first = c.to_timeline(notes[0].start);
                    let by = length.read_signed(first, s.project())?;
                    if !s.editor.can_move_notes(c, notes, by) {
                        return Err(Problem::new(
                            "Move by less or extend the region. Check linked regions with read region.",
                        ));
                    }
                    for n in notes.iter_mut() {
                        n.start += by;
                    }
                }
                for n in notes {
                    if let Some(k) = pitch {
                        n.key = k;
                    }
                    if let Some(at) = start {
                        if !(c.start..c.end()).contains(&at) {
                            return Err(Problem::new(
                                "choose a start inside the region or extend it with trim_region",
                            ));
                        }
                        n.start = c.to_source(at);
                    }
                    if let Some(l) = &self.length {
                        n.length = l.read(c.to_timeline(n.start), s.project())?;
                    }
                    if let Some(v) = self.velocity {
                        n.velocity = v;
                    }
                    if n.velocity == 0 {
                        continue;
                    }
                    if let Some(v) = self.add_velocity {
                        n.velocity = (i16::from(n.velocity) + v).clamp(1, 127) as u8;
                    }
                    if let Some(v) = self.scale_velocity {
                        n.velocity =
                            (f64::from(n.velocity) * v / 100.).round().clamp(1., 127.) as u8;
                    }
                }
                Ok(())
            },
        )
    }
}

/// Split notes at song positions or divide each into equal parts.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Split {
    regions: Regions,
    choose: Option<Choose>,
    #[schemars(length(min = 1))]
    at: Option<Vec<Position>>,
    /// Equal parts per note.
    #[schemars(range(min = PARTS.0, max = PARTS.1))]
    parts: Option<u16>,
}
impl Act for Split {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let mut at = match (self.at, self.parts) {
            (Some(list), None) if !list.is_empty() => list
                .iter()
                .map(|p| p.read(s.bars()))
                .collect::<Result<Vec<_>, _>>()?,
            (None, Some(n)) if (PARTS.0..=PARTS.1).contains(&n) => vec![],
            _ => {
                return Err(Problem::new(
                    "Give at as a list of positions or parts from 2 to 500.",
                ));
            }
        };
        at.sort_unstable();
        at.dedup();
        edit(
            s,
            &self.regions,
            self.choose,
            Edit::Split(at, self.parts),
            |_, _, _| Ok(()),
        )
    }
}

/// Join notes of the same pitch into one, from the first start to the last end, keeping the first velocity.
/// Use choose for a part. Without it each pitch of a region becomes a single note.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Join {
    regions: Regions,
    choose: Option<Choose>,
}
impl Act for Join {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        edit(s, &self.regions, self.choose, Edit::Join, |_, _, _| Ok(()))
    }
}

/// Remove overlaps by shortening each note to the next start of the same pitch.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Overlaps {
    regions: Regions,
    choose: Option<Choose>,
}
impl Act for Overlaps {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        edit(s, &self.regions, self.choose, Edit::Overlaps, |_, _, _| {
            Ok(())
        })
    }
}

/// Delete matching notes, keeping the regions and controllers.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Delete {
    regions: Regions,
    choose: Option<Choose>,
}
impl Act for Delete {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        edit(
            s,
            &self.regions,
            self.choose,
            Edit::Delete,
            |_, _, _| Ok(()),
        )
    }
}

#[derive(Clone, Copy)]
struct Harmony {
    scale: moss_project_model::PitchScale,
    steps: i16,
    take: Option<usize>,
}

impl Harmony {
    /// Step from the scale tone below, keeping any accidental.
    fn interval(self, key: i32) -> (i32, bool) {
        let in_scale = |k: i32| {
            self.scale.intervals & (1 << (k - i32::from(self.scale.root)).rem_euclid(12)) != 0
        };
        let mut base = key;
        while !in_scale(base) {
            base -= 1;
        }
        let mut to = base;
        let direction = i32::from(self.steps.signum());
        for _ in 0..self.steps.unsigned_abs() {
            to += direction;
            while !in_scale(to) {
                to += direction;
            }
        }
        (to - base, base != key)
    }

    /// What was outside of the scale, and voices that have met on one key.
    fn report(
        self,
        s: &mut ActionContext,
        clips: &[&Clip],
        before: &Linked,
        mut outside: Vec<((ClipId, List, usize), u8)>,
        answer: &mut Value,
    ) -> Result<(), Problem> {
        let mut unisons = Vec::new();
        let mut seen = BTreeSet::new();
        for c in clips {
            let old = before.sources[&c.source].notes.iter();
            let old: BTreeMap<_, _> = old.map(|n| (n.id, n.key)).collect();
            let notes = s.project().notes(c.source);
            let shown = notes
                .iter()
                .filter(|n| (c.source_start..c.source_end).contains(&n.start));
            let mut sounding = BTreeMap::<u8, (usize, &Note)>::new();
            for (i, n) in shown.enumerate() {
                let is_new = seen.insert(n.id);
                if is_new && n.key != old[&n.id] && self.interval(old[&n.id].into()).1 {
                    outside.push(((c.id, List::Note, i), old[&n.id]));
                }
                let other = sounding.get(&n.key).filter(|(_, m)| m.end() > n.start);
                if let Some(&(j, m)) = other {
                    if is_new && old[&m.id] != old[&n.id] {
                        unisons.push((c.id, [j, i], n.key));
                    }
                    if m.end() > n.end() {
                        continue;
                    }
                }
                sounding.insert(n.key, (i, n));
            }
        }
        let more = [outside.len(), unisons.len()].map(|n| n.saturating_sub(DOUBTFUL));
        let mut rows = Vec::new();
        for ((clip, list, place), key) in outside.into_iter().take(DOUBTFUL) {
            let number = s.tell(clip, list, &[place])?.pop();
            let region = s.name_of(Thing::Region(clip));
            rows.push(json!({"region":region,"number":number,"pitch":pitch(key)}));
        }
        answer["outside_scale"] = json!(rows);
        let mut rows = Vec::new();
        for (clip, places, key) in unisons.into_iter().take(DOUBTFUL) {
            let numbers = s.tell(clip, List::Note, &places)?;
            let region = s.name_of(Thing::Region(clip));
            rows.push(json!({"region":region,"numbers":numbers,"pitch":pitch(key)}));
        }
        if !rows.is_empty() {
            answer["unisons"] = json!(rows);
        }
        for (name, more) in ["more_outside_scale", "more_unisons"].into_iter().zip(more) {
            if more > 0 {
                answer[name] = json!(more);
            }
        }
        Ok(())
    }
}

/// Transpose MIDI by semitones, or MIDI and Flex Pitch by steps in a scale.
/// Two steps in C major take E to G. Accidentals and fine tuning follow the note.
/// Drums are left out unless you name their region or track.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Transpose {
    regions: Regions,
    choose: Option<Choose>,
    /// MIDI only. For a recording use set_region with transpose.
    #[schemars(range(min = -127, max = 127))]
    semitones: Option<i16>,
    #[schemars(range(min = -127, max = 127))]
    steps: Option<i16>,
    /// Same scales as correct_pitch, e.g. C major. Defaults to the key of the song there.
    scale: Option<String>,
    #[schemars(range(min = 1))]
    take: Option<usize>,
}
impl Act for Transpose {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let mut key = None;
        let (op, by) = match (self.semitones, self.steps, &self.scale) {
            (Some(n), None, None) if self.take.is_none() => (Edit::Semitones, n),
            (None, Some(steps), scale) if (-127..=127).contains(&steps) => {
                let scale = if let Some(scale) = scale {
                    super::pitch::scale(scale)?
                } else {
                    let clips = s.regions(&self.regions)?.clips;
                    let (scale, name) = super::pitch::key_over(s.project(), &clips)?;
                    key = Some(name);
                    scale
                };
                let take = self.take;
                (Edit::Harmony(Harmony { steps, scale, take }), 0)
            }
            _ => {
                return Err(Problem::new(
                    "Give semitones, or steps from -127 to 127 with a scale such as C major.",
                ));
            }
        };
        let interval = match op {
            Edit::Harmony(h) => Some(h),
            _ => None,
        };
        let chosen = s.regions(&self.regions)?;
        let is_named = chosen.is_named || self.regions.track().is_some();
        let p = s.project();
        let is_drums = |c: &&Clip| {
            c.kind == TrackKind::Instrument && crate::queries::is_drums(p, c.sound_from)
        };
        let drums: BTreeMap<_, _> = (chosen.clips.iter().filter(is_drums))
            .map(|c| (c.id, (c.source, p.notes(c.source))))
            .collect();
        let mut answer = edit(s, &self.regions, self.choose, op, |_, c, notes| {
            if self.take.is_some() {
                return Err(Problem::new("take is for recordings. Omit it for MIDI."));
            }
            if !is_named && drums.contains_key(&c.id) {
                return Err(Problem::new(
                    "Each key here is another drum. Name the region or its track to transpose it.",
                ));
            }
            for n in notes {
                let key = i32::from(n.key);
                let k = key + interval.map_or(i32::from(by), |h| h.interval(key).0);
                if !(0..=127).contains(&k) {
                    return Err(Problem::new(
                        "transpose by less to stay within keys 0 to 127",
                    ));
                }
                n.key = k as u8;
            }
            Ok(())
        })?;
        let p = s.project();
        let changed = drums.iter().filter(|(_, (id, old))| p.notes(*id) != *old);
        let changed: Vec<_> = changed.map(|(&id, _)| id).collect();
        if !changed.is_empty() {
            answer["changed_drums"] = json!(s.region_names(&changed));
        }
        if let Some(key) = key {
            answer["scale"] = json!(key);
            answer["scale_from"] = json!("key of the song");
        }
        Ok(answer)
    }
}

/// Make notes legato. Extend each chord to the next start and the last to the region end.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Legato {
    regions: Regions,
    choose: Option<Choose>,
}
impl Act for Legato {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        edit(
            s,
            &self.regions,
            self.choose,
            Edit::Change("Legato", Edges::Legato),
            |_, c, notes| {
                Note::connect(notes, true, Some(c.source_end));
                Ok(())
            },
        )
    }
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Rate {
    Half,
    Double,
}
/// Double speed or give notes a half time feel from the region start. Extend the region first if needed.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Speed {
    regions: Regions,
    choose: Option<Choose>,
    speed: Rate,
}
impl Act for Speed {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let scale = |x| match self.speed {
            Rate::Double => x / 2,
            Rate::Half => x * 2,
        };
        edit(
            s,
            &self.regions,
            self.choose,
            Edit::Change("Change Speed", Edges::Speed),
            |_, c, notes| {
                for n in notes {
                    n.start = c.source_start + scale(n.start - c.source_start);
                    n.length = scale(n.length).max(1);
                    if n.start >= c.source_end {
                        return Err(Problem::new(
                            "extend the region first so the slower notes fit",
                        ));
                    }
                }
                Ok(())
            },
        )
    }
}

#[derive(Deserialize, JsonSchema)]
#[serde(untagged)]
enum Controller {
    Name(String),
    Number(#[schemars(range(max = 127))] u8),
}
fn lane(
    s: &ActionContext,
    region: &str,
    cc: Controller,
    a: Position,
    b: Position,
) -> Result<(Clip, ControlKind, std::ops::Range<Ticks>), Problem> {
    let c = s.region(region)?;
    let kind = match cc {
        Controller::Number(n @ 0..=127) => ControlKind::Controller(n),
        Controller::Name(n)
            if matches!(
                n.as_str(),
                "pitch bend" | "pitch_bend" | "pitch bend, -1 to 1"
            ) =>
        {
            ControlKind::PitchBend
        }
        Controller::Name(n) if n == "pressure" => ControlKind::Pressure,
        Controller::Name(n)
            if let Some(number @ 0..=127) = n
                .strip_prefix("controller ")
                .and_then(|v| v.parse::<u8>().ok()) =>
        {
            ControlKind::Controller(number)
        }
        Controller::Name(n) if n == "pedal" || n == "sustain pedal" => ControlKind::Controller(64),
        Controller::Name(n) if n == "modulation" => ControlKind::Controller(1),
        _ => {
            return Err(Problem::new(
                "choose pressure, pitch bend, pedal, modulation or a controller from 0 to 127 such as 74",
            ));
        }
    };
    let (a, b) = (a.read(s.bars())?, b.read(s.bars())?);
    if a >= b || a < c.start || b > c.end() {
        return Err(Problem::new(format!(
            "{region}: from {} must precede to {} and both must lie inside the region ({} to {}).",
            crate::musical_input::position(a, s.bars()),
            crate::musical_input::position(b, s.bars()),
            crate::musical_input::position(c.start, s.bars()),
            crate::musical_input::position(c.end(), s.bars())
        )));
    }
    let range = c.to_source(a)..c.to_source(b);
    Ok((c, kind, range))
}
/// Draw pitch bend (-1 to 1), pressure, pedal, modulation or a MIDI CC (0 to 1). Use a number or the label from read region.
/// Steps hold until the next point. Put them before to. If Moss inserts a return at to, restored gives its value.
/// The previous value resumes, or zero for bend, pressure, modulation and pedals with no previous value.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Write {
    region: String,
    controller: Controller,
    from: Position,
    to: Position,
    #[schemars(length(min = 1))]
    points: Vec<(Position, ControllerValue)>,
}
#[derive(Deserialize, JsonSchema)]
struct ControllerValue(#[schemars(range(min = -1., max = 1.))] f64);

impl Act for Write {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let (c, kind, range) = lane(s, &self.region, self.controller, self.from, self.to)?;
        if self.points.is_empty() {
            return Err(Problem::new("give at least one [position, value]"));
        }
        let mut points = Vec::new();
        for (at, ControllerValue(v)) in self.points {
            points.push((c.to_source(at.read(s.bars())?), v, Default::default()));
        }
        let before = Linked::new(s, [c.id]);
        let at_end =
            |event: &moss_project_model::Control| event.kind == kind && event.tick == range.end;
        let had_end = s.project().controls(c.source).iter().any(at_end);
        s.editor
            .draw_controls(c.source, kind, range.clone(), &points)?;
        let kept = s
            .project()
            .controls(c.source)
            .iter()
            .filter(|p| p.kind == kind && range.contains(&p.tick))
            .count();
        let mut answer = json!({"points":kept});
        if !had_end && let Some(event) = s.project().controls(c.source).iter().find(|c| at_end(c)) {
            answer["restored"] = json!(crate::musical_input::amount(event.amount));
        }
        before.report(s, &mut answer);
        Ok(answer)
    }
}

/// Delete pressure, pitch bend, pedal or other controller events in a song range, end excluded. Use a number or the label from read region.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Erase {
    region: String,
    controller: Controller,
    from: Position,
    to: Position,
}
impl Act for Erase {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let (c, kind, range) = lane(s, &self.region, self.controller, self.from, self.to)?;
        let before = Linked::new(s, [c.id]);
        let events = s.project().controls(c.source);
        let lane = events.iter().filter(|p| p.kind == kind);
        let mut ids: Vec<_> = lane
            .clone()
            .filter(|p| range.contains(&p.tick))
            .map(|p| p.id)
            .collect();
        if kind == ControlKind::Controller(64) {
            let down = |amount: f32| amount >= ControlKind::PEDAL_DOWN;
            let prior = lane.clone().rfind(|p| p.tick < range.start);
            let release = lane
                .clone()
                .find(|p| range.contains(&p.tick) && !down(p.amount));
            if prior.is_some_and(|p| down(p.amount))
                && let Some(up) = release
            {
                // An inherited press must still sound up to the requested range.
                let tick = range.start;
                if up.tick == tick {
                    ids.retain(|id| *id != up.id);
                } else {
                    s.editor.add_controls(
                        c.source,
                        &[moss_project_model::NewControl::new(tick, kind, 0.)],
                    )?;
                }
            }
        }
        s.editor.delete_controls(c.source, &ids)?;
        let mut answer = json!({"deleted":ids.len()});
        before.report(s, &mut answer);
        Ok(answer)
    }
}
