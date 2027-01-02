//! Musical names and file seconds for Sampler's shared zones.
use super::{Act, Action, action};
use crate::{
    Problem,
    action_context::ActionContext,
    jobs::{Search, Work, check_path},
    musical_input::{Pitch, check, pitch, seconds},
    short_ids::Thing,
};
use moss_project_model::{
    Device, FileHash, SliceEdit, SliceMapping, SlotId, Zone, ZoneId, free_slice_keys,
};
use moss_project_session::{Instrument, SAMPLE_RATE, Session, sampler::room_for_fade};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::PathBuf;

const GROUP: &str = "Sampler";
pub(super) const ACTIONS: &[Action] = &[
    action::<Add>("add_zone", GROUP, r#"{"slot":"s5","region":"r3"}"#),
    action::<Turn>("add_round_robin", GROUP, r#"{"zone":"z1","region":"r4"}"#),
    action::<Slice>(
        "slice_zone",
        GROUP,
        r#"{"zone":"z1","by":"equal","count":8,"first":"C1","mapping":"chromatic"}"#,
    ),
    action::<Set>(
        "set_zone",
        GROUP,
        r#"{"zone":"z1","root":"C2","keys":["C1","B2"],"velocities":[1,100],"gain_db":-3}"#,
    ),
    action::<Remove>("remove_zone", GROUP, r#"{"zone":"z1"}"#),
    action::<Map>("map_zones", GROUP, r#"{"slot":"s5","first":"C1"}"#),
    action::<ByPitch>("map_by_pitch", GROUP, r#"{"slot":"s5"}"#),
    action::<FindLoop>("find_loop", GROUP, r#"{"zone":"z1"}"#),
];

/// Add a whole source recording to a Sampler slot, or import a sample file. Give only one source.
/// An imported file gets the root and cents of its pitch, and loses the silence in front of a single hit.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Add {
    slot: String,
    /// Audio region ID. Uses its full original file without effects or trims.
    region: Option<String>,
    /// Recording ID from read zones or read details. Uses the whole project recording.
    recording: Option<String>,
    /// Absolute audio file path given by the person. Send alone and poll job for the zone.
    path: Option<PathBuf>,
    /// For a project recording only. Use this name in set_zone in the same request.
    r#as: Option<String>,
}
impl Act for Add {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let slot = sampler(s, &self.slot)?;
        let target = s.name_of(Thing::Slot(slot));
        if self.path.is_some() && self.r#as.is_some() {
            return Err(Problem::new(format!(
                "{target}: leave out as for a path. Poll job for the zone."
            )));
        }
        let from = Source {
            region: self.region,
            recording: self.recording,
            path: self.path,
        };
        let Some((zone, name)) = from.read(s, &target, slot, None)? else {
            return Ok(json!({"queued":true}));
        };
        let id = s.editor.add_named_zone(slot, zone, &name)?;
        Ok(json!({"zone":s.made(Thing::Zone(id),self.r#as.as_deref())?}))
    }
}

fn sampler(s: &ActionContext, slot: &str) -> Result<SlotId, Problem> {
    let slot = s.slot(slot)?;
    match slot.device {
        Device::Instrument { number, .. } if number == Instrument::Sampler.number() => Ok(slot.id),
        _ => Err(Problem::new("Choose a Sampler slot from read strip.")),
    }
}

/// Where a sample comes from. Exactly one of them.
struct Source {
    region: Option<String>,
    recording: Option<String>,
    path: Option<PathBuf>,
}

impl Source {
    /// The whole file with its name, or nothing if it has to be imported first.
    fn read(
        self,
        s: &mut ActionContext,
        target: &str,
        slot: SlotId,
        turn_of: Option<ZoneId>,
    ) -> Result<Option<(Zone, String)>, Problem> {
        match (self.region, self.recording, self.path) {
            (Some(region), None, None) => {
                let c = s.region(&region)?;
                let id = s.name_of(Thing::Region(c.id));
                let r = s.project().recording(c.source).ok_or_else(|| {
                    Problem::new(format!("{id}: choose an audio recording for {target}."))
                })?;
                let name = s.editor.recording_file_name(c.source).unwrap_or(&c.name);
                Ok(Some((Zone::new(r.file, r.frames), name.to_owned())))
            }
            (None, Some(hash), None) => recording(s, target, &hash).map(Some),
            (None, None, Some(path)) => {
                check_path(&path)?;
                *s.work = Some(Work::Sample(path, slot, turn_of));
                Ok(None)
            }
            _ => Err(Problem::new(format!(
                "{target}: give one of region, recording and path."
            ))),
        }
    }
}

/// Add another recording of what a zone plays. Repeated notes take turns between them in random order, at most 16.
/// Its cents, gain and pan start as those of the zone. Its root, keys, velocities and choke group always follow the zone.
/// Give one source as for add_zone. Change or remove it with set_zone and remove_zone. Slices cannot be cut further while they have one.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Turn {
    zone: String,
    /// Audio region ID. Uses its full original file without effects or trims.
    region: Option<String>,
    /// Recording ID from read zones or read details. Uses the whole project recording.
    recording: Option<String>,
    /// Absolute audio file path given by the person. Send alone and poll job for the zone.
    path: Option<PathBuf>,
}
impl Act for Turn {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let id = zone(s, &self.zone)?;
        let first = s.project().sound(id).ok_or_else(gone)?;
        let (slot, _) = s.project().zone(id).ok_or_else(gone)?;
        let target = s.name_of(Thing::Zone(id));
        let from = Source {
            region: self.region,
            recording: self.recording,
            path: self.path,
        };
        let Some((zone, name)) = from.read(s, &target, slot, Some(id))? else {
            return Ok(json!({"queued":true}));
        };
        let turn = first.zone.taking_turns(zone);
        let turn = s.editor.add_round_robin(id, turn, &name)?;
        Ok(json!({"zone":s.name_of(Thing::Zone(turn))}))
    }
}

fn gone() -> Problem {
    Problem::new("Read zones again.")
}

/// A recording that takes turns has no root, keys or slices of its own.
fn check_is_first(s: &mut ActionContext, id: ZoneId) -> Result<(), Problem> {
    let Some(first) = s.project().sound(id).ok_or_else(gone)?.turn_of else {
        return Ok(());
    };
    let [name, first] = [id, first].map(|id| s.name_of(Thing::Zone(id)));
    Err(Problem::new(format!(
        "{name} takes turns with {first} and follows its root, keys, velocities, choke group and slices. Change {first}."
    )))
}

/// The beginning of the hash. The whole would be most of what an agent reads of
/// a region, and 48 bits tell the recordings of a project apart.
pub(crate) fn recording_id(file: FileHash) -> String {
    let mut id = file.to_string();
    id.truncate(12);
    id
}

fn recording(s: &ActionContext, target: &str, wanted: &str) -> Result<(Zone, String), Problem> {
    let unknown = || {
        Problem::new(format!(
            "{target}: choose a project recording from read zones or give an audio region."
        ))
    };
    let p = s.project();
    for c in p.clips() {
        if let Some(r) = p.recording(c.source)
            && recording_id(r.file) == wanted
        {
            let name = s.editor.recording_file_name(c.source).unwrap_or(&c.name);
            return Ok((Zone::new(r.file, r.frames), name.to_owned()));
        }
    }
    // A sample imported directly may never have had a region.
    let moss_project_model::Sound { id, zone, .. } = p
        .strips_in_order()
        .into_iter()
        .filter_map(|t| p.instrument(t.id))
        .flat_map(|slot| p.sounds(slot.id))
        .find(|sound| recording_id(sound.zone.file) == wanted)
        .ok_or_else(unknown)?;
    let frames = (s.frames)(zone.file).ok_or_else(|| {
        Problem::new(format!(
            "{target}: wait for the sample to load or choose another recording from read zones."
        ))
    })?;
    Ok((
        Zone::new(zone.file, frames),
        s.editor.zone_name(id).unwrap_or_default().to_owned(),
    ))
}

fn zone(s: &ActionContext, name: &str) -> Result<ZoneId, Problem> {
    match s.find(name)? {
        Some(Thing::Zone(id)) => Ok(id),
        _ => Err(Problem::new("Read zones and choose a sample such as z1.")),
    }
}

/// Change a Sampler zone. For one slice edit give only key (swaps), insert_frame (inside this zone),
/// border_frame (move the left edge, stops 1 ms before the next one) or join_left (remove the left edge).
/// File times are seconds, end excluded. In audible Slice mode a shared edge trims its neighbour too.
/// A round robin follows the root, keys, velocities and choke group of its zone. Tune it with cents.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Set {
    zone: String,
    key: Option<Pitch>,
    insert_frame: Option<u64>,
    border_frame: Option<u64>,
    join_left: Option<bool>,
    root: Option<Pitch>,
    /// Inclusive low and high keys.
    keys: Option<[Pitch; 2]>,
    /// Inclusive low and high velocities, 1 to 127.
    #[schemars(inner(range(min = 1, max = 127)))]
    velocities: Option<[u8; 2]>,
    #[schemars(range(min = 0))]
    start_seconds: Option<f64>,
    #[schemars(range(min = 0))]
    end_seconds: Option<f64>,
    /// Sustain loop [start,end] in file seconds. Null removes the loop and crossfade.
    #[serde(default, deserialize_with = "super::nullable")]
    #[schemars(inner(range(min = 0)))]
    loop_seconds: Option<Option<[f64; 2]>>,
    /// At most half the loop, and at most what the file has outside of the loop.
    #[schemars(range(min = 0))]
    crossfade_seconds: Option<f64>,
    /// Whether the loop goes on after the key is up. Off plays on to the end of the zone.
    loop_in_release: Option<bool>,
    /// Whether the loop runs back and forth. It needs no crossfade.
    back_and_forth: Option<bool>,
    /// -96 to 24 dB.
    #[schemars(range(min = -96, max = 24))]
    gain_db: Option<f64>,
    /// -100 to 100.
    #[schemars(range(min = -100, max = 100))]
    pan: Option<f64>,
    /// Fine tuning from -1200 to 1200 cents.
    #[schemars(range(min = -1200, max = 1200))]
    cents: Option<f64>,
    reverse: Option<bool>,
    /// Choke group. Zero is independent.
    choke: Option<u8>,
}
impl Act for Set {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let id = zone(s, &self.zone)?;
        let (slot, &original) = s.project().zone(id).ok_or_else(gone)?;
        let sound = s.project().sound(id).ok_or_else(gone)?;
        let edits = [
            self.key
                .as_ref()
                .map(|k| k.read().map(SliceEdit::Key))
                .transpose()?,
            self.insert_frame
                .map(|at| SliceEdit::Insert(at, SliceMapping::default())),
            self.border_frame.map(SliceEdit::Move),
            self.join_left.filter(|v| *v).map(|_| SliceEdit::Join),
        ];
        let mut edits = edits.into_iter().flatten().peekable();
        if edits.peek().is_some()
            || self.root.is_some()
            || self.keys.is_some()
            || self.velocities.is_some()
            || self.choke.is_some()
        {
            check_is_first(s, id)?;
        }
        if let Some(edit) = edits.next() {
            if edits.next().is_some()
                || self.root.is_some()
                || self.keys.is_some()
                || self.velocities.is_some()
                || self.start_seconds.is_some()
                || self.end_seconds.is_some()
                || self.loop_seconds.is_some()
                || self.crossfade_seconds.is_some()
                || self.loop_in_release.is_some()
                || self.back_and_forth.is_some()
                || self.gain_db.is_some()
                || self.pan.is_some()
                || self.cents.is_some()
                || self.reverse.is_some()
                || self.choke.is_some()
            {
                return Err(Problem::new("Send one slice change per set_zone action."));
            }
            return slices(s, id, edit);
        }
        let mut z = original;
        let name = s.name_of(Thing::Zone(id));
        if let Some(k) = self.root {
            z.root = k.read()?;
        }
        if let Some([a, b]) = self.keys {
            z.keys = (a.read()?, b.read()?);
        }
        if let Some([a, b]) = self.velocities {
            z.velocities = (a, b);
        }
        let length = (s.frames)(original.file).or_else(|| {
            s.project()
                .clips()
                .filter_map(|c| s.project().recording(c.source))
                .find(|r| r.file == original.file)
                .map(|r| r.frames)
        });
        let limit = length.unwrap_or(original.end) as f64 / SAMPLE_RATE;
        let frames = |t: f64, field: &str| {
            if length.is_none() && !(0.0..=limit).contains(&t) {
                return Err(Problem::new(format!(
                    "{name}: wait for the sample to load before setting {field} outside the known range."
                )));
            }
            check(t, 0., limit, &format!("{name} {field}"))?;
            Ok((t * SAMPLE_RATE).round() as u64)
        };
        if let Some(t) = self.start_seconds {
            z.start = frames(t, "start_seconds")?;
        }
        if let Some(t) = self.end_seconds {
            z.end = frames(t, "end_seconds")?;
        }
        if z.start >= z.end {
            return Err(Problem::new(format!(
                "{name}: set start_seconds before end_seconds."
            )));
        }
        if let Some(value) = self.loop_seconds {
            z.sustain = match value {
                Some([a, b]) => Some((frames(a, "loop_seconds")?, frames(b, "loop_seconds")?)),
                None => {
                    z.crossfade = 0;
                    None
                }
            };
        }
        if let Some(t) = self.crossfade_seconds {
            z.crossfade = frames(t, "crossfade_seconds")?;
            if z.crossfade > 0 && self.back_and_forth.unwrap_or(sound.bounce) {
                return Err(Problem::new(format!(
                    "{name}: a loop with back_and_forth turns and needs no fade. Leave out crossfade_seconds, or set back_and_forth to false."
                )));
            }
        }
        if let Some(v) = self.gain_db {
            z.gain_db = check(v, -96., 24., "gain_db")?;
        }
        if let Some(v) = self.pan {
            z.pan = check(v, -100., 100., "pan")? / 100.;
        }
        if let Some(v) = self.cents {
            z.cents = check(v, -1200., 1200., "cents")?;
        }
        if let Some(v) = self.reverse {
            z.reverse = v;
        }
        if let Some(v) = self.choke {
            z.choke = v;
        }
        if let Some((a, b)) = z.sustain
            && (a < z.start || a >= b || b > z.end)
        {
            return Err(Problem::new(format!(
                "{name}: give increasing loop_seconds inside start_seconds and end_seconds, or clear the loop with null."
            )));
        }
        if z.crossfade > z.sustain.map_or(0, |(a, b)| (b - a) / 2) {
            return Err(Problem::new(format!(
                "{name}: set crossfade_seconds to at most half the loop, or zero without a loop."
            )));
        }
        let is_switched = [self.loop_in_release, self.back_and_forth].contains(&Some(true));
        if is_switched && z.sustain.is_none() {
            return Err(Problem::new(format!(
                "{name}: give loop_seconds first, or let find_loop look for one."
            )));
        }
        let is_new = sound.release.is_some() || self.loop_in_release.is_some();
        // A fade that is there already may have too little room. Then something else can change.
        let is_asked = self.loop_seconds.is_some()
            || self.crossfade_seconds.is_some()
            || self.loop_in_release.is_some();
        if is_new
            && is_asked
            && let (Some(frames), Some(bounds)) = (length, z.sustain)
            && z.crossfade > room_for_fade(frames, bounds)
        {
            return Err(Problem::new(format!(
                "{name}: the file has only {} seconds outside this loop for its crossfade_seconds. Give less, or start the loop later.",
                seconds(room_for_fade(frames, bounds), frames)
            )));
        }
        let slicing = super::effects::heard(s, slot, 2040) == Some(2.);
        Session::change_zone_in(s.editor, id, z, slicing)?;
        if let Some(on) = self.loop_in_release {
            s.editor.set_loop_release(id, on)?;
        }
        if let Some(on) = self.back_and_forth {
            s.editor.set_loop_bounce(id, on)?;
        }
        let root = s.project().sound(id).ok_or_else(gone)?.zone.root;
        Ok(
            json!({"zone":s.name_of(Thing::Zone(id)),"root":pitch(root),"start_seconds":seconds(z.start,z.end),"end_seconds":seconds(z.end,z.end)}),
        )
    }
}

/// Remove one sample from a Sampler without deleting the recording. Recordings that take turns with it go too.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Remove {
    zone: String,
}
impl Act for Remove {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let id = zone(s, &self.zone)?;
        let turns: Vec<_> = (s.editor.project().turns_of(id))
            .map(|turn| s.names.of(Thing::Zone(turn.id)))
            .collect();
        s.editor.remove_zone(id)?;
        let mut reply = json!({"removed":s.name_of(Thing::Zone(id))});
        if !turns.is_empty() {
            reply["round_robins"] = json!(turns);
        }
        Ok(reply)
    }
}

/// Map samples to consecutive keys in the order of their root keys, beginning at first. Round robins go with their zone.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Map {
    slot: String,
    first: Pitch,
}
impl Act for Map {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let slot = s.slot(&self.slot)?.id;
        Session::map_zones_in(s.editor, slot, self.first.read()?)?;
        let keys = s
            .editor
            .project()
            .zones(slot)
            .map(|(id, z)| json!([s.names.of(Thing::Zone(id)), pitch(z.root)]))
            .collect::<Vec<_>>();
        Ok(json!({"zones":keys}))
    }
}

/// Listen to the readable samples of a Sampler. Each with a steady pitch gets its root and cents, and plays as far as the middle to the next root.
/// The others keep their keys, and left_out in the job names those whose files cannot be read. A round robin gets the cents that bring its pitch on the root of its zone. Send alone and poll job.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct ByPitch {
    slot: String,
}
impl Act for ByPitch {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let slot = sampler(s, &self.slot)?;
        *s.work = Some(Work::Search(Search::Pitches(slot)));
        Ok(json!({"queued":true}))
    }
}

/// Look for a loop with its crossfade in the steady part of a sample, and set it. It is heard in Classic mode.
/// A loop it sets turns off Back and Forth. Send alone and poll job.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct FindLoop {
    zone: String,
}
impl Act for FindLoop {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let id = zone(s, &self.zone)?;
        *s.work = Some(Work::Search(Search::Loop(id)));
        Ok(json!({"queued":true}))
    }
}

/// Cut this zone and touching zones of the same file. Returns slice IDs, keys and absolute start and end frames.
/// Changed ranges lose their loops. Unchanged ranges keep their IDs.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Slice {
    zone: String,
    /// transients (sensitivity 0 to 100), equal (count), beats (division and optional tempo), or frames.
    by: String,
    sensitivity: Option<u8>,
    count: Option<usize>,
    /// 1/1, 1/2, 1/4, 1/8, 1/16 or 1/8T.
    division: Option<String>,
    /// BPM. Defaults to the recording tempo or project tempo at the playhead.
    tempo: Option<f64>,
    /// Absolute frame positions inside the set, at 48000 Hz.
    frames: Option<Vec<u64>>,
    /// First key. Omit to find a free run from C1. If none fits, set first to share keys or remap or remove the other samples.
    first: Option<Pitch>,
    /// chromatic (default), white or black. Starts at or above first.
    mapping: Option<String>,
}

impl Act for Slice {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        use moss_project_session::{SliceBy, slice_tempo};
        let id = zone(s, &self.zone)?;
        check_is_first(s, id)?;
        let set = s.editor.slice_set(id)?;
        let z = set[0].1;
        let first = self.first.map(|k| k.read()).transpose()?;
        let mapping = match self.mapping.as_deref().unwrap_or("chromatic") {
            "chromatic" => SliceMapping::Chromatic,
            "white" => SliceMapping::White,
            "black" => SliceMapping::Black,
            _ => return Err(Problem::new("Choose chromatic, white or black mapping.")),
        };
        let hits;
        let by = match (
            self.by.as_str(),
            self.count,
            self.sensitivity,
            self.division.as_deref(),
            self.tempo,
            self.frames.as_deref(),
        ) {
            ("equal", Some(n), None, None, None, None) => SliceBy::Equal(n),
            ("transients", None, sensitivity, None, None, None) => {
                hits = crate::action_context::analysis(s.hits, z.file)?;
                SliceBy::Transients(&hits, sensitivity.unwrap_or(70))
            }
            ("beats", None, None, Some(division), tempo, None) => SliceBy::Beats(
                division,
                tempo.unwrap_or_else(|| {
                    slice_tempo(s.project(), z.file, s.pointing.playhead as f64).0
                }),
            ),
            ("frames", None, None, None, None, Some(frames)) => SliceBy::Frames(frames),
            _ => {
                return Err(Problem::new(
                    "Give only equal with count, transients with sensitivity, beats with division and optional tempo, or frames with a list of frames.",
                ));
            }
        };
        let (frames, limited) = by.borders(
            z.start,
            set.last().unwrap().1.end,
            mapping.keys(first.unwrap_or(36)).len(),
        )?;
        let (slot, _) = s.project().zone(id).unwrap();
        let others = s.project().zones(slot);
        let others = others.filter(|(id, _)| set.iter().all(|s| s.0 != *id));
        let others: Vec<_> = others.map(|(_, z)| *z).collect();
        let first = first.or_else(|| free_slice_keys(&others, frames.len() + 1, 36, mapping))
            .ok_or_else(|| Problem::new("No free run of keys fits these slices. Set `first` to share keys on purpose, or remap or remove the other samples."))?;
        let mut reply = slices(s, id, SliceEdit::Cut(frames, first, mapping))?;
        if limited {
            reply["kept_strongest_hits"] = json!(true);
        }
        Ok(reply)
    }
}

fn slices(s: &mut ActionContext, id: ZoneId, edit: SliceEdit) -> Result<Value, Problem> {
    let set = s.editor.edit_slices(id, edit)?;
    let (slot, _) = s.project().zone(set[0].0).unwrap();
    let shares = s.project().zones(slot).any(|(id, other)| {
        set.iter().all(|s| s.0 != id)
            && (set.iter()).any(|(_, z)| z.keys.0 <= other.keys.1 && other.keys.0 <= z.keys.1)
    });
    let slices: Vec<_> = set
        .into_iter()
        .map(|(id, z)| {
            json!({
                "id": s.name_of(Thing::Zone(id)),
                "key": pitch(z.root),
                "start": z.start,
                "end": z.end,
            })
        })
        .collect();
    let mut reply = json!({"slices": slices});
    if shares {
        reply["shares_keys_with_other_samples"] = json!(true);
    }
    Ok(reply)
}
