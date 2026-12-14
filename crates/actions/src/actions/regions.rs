//! Edits in the tracks area.
use super::{Act, Action, action};
use crate::{
    Problem,
    names::Thing,
    stage::{Regions, Stage, TrackRef},
    words::{Length, Position, check, colour, position},
};
use moss_model::{
    Choice, Clip, ClipId, ClipTarget, EditError, Editor, Loop, MAX_CLIP_GAIN_DB, MAX_FADE_MS,
    Stroke, Ticks, TrackKind,
};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};

const GROUP: &str = "Regions";
pub(super) const ACTIONS: &[Action] = &[
    action::<Move>("move_regions", GROUP, r#"{"regions":"r1","by":"1 beat"}"#),
    action::<Copy>(
        "copy_regions",
        GROUP,
        r#"{"regions":"r1","to":"5","times":2}"#,
    ),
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

/// Keep all settings of one region together even when only that region fails.
fn each(
    s: &mut Stage,
    wanted: &Regions,
    mut edit: impl FnMut(&mut Stage, &Clip) -> Result<Vec<ClipId>, Problem>,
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

/// Move regions together by a signed length or to a song position, optionally to a new track.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Move {
    regions: Regions,
    by: Option<Length>,
    to: Option<Position>,
    track: Option<TrackRef>,
}
impl Move {
    fn targets(self, s: &mut Stage) -> Result<Vec<ClipTarget>, Problem> {
        let chosen = s.regions(&self.regions)?;
        let t = self.track.map(|t| s.track(&t)).transpose()?;
        let first = chosen.clips[0].start;
        let by = match (self.by, self.to) {
            (Some(l), None) => {
                if let Some(rest) = l.0.strip_prefix('-') {
                    -Length(rest.into()).read(first, s.bars())?
                } else {
                    l.read(first, s.bars())?
                }
            }
            (None, Some(p)) => p.read(s.bars())? - first,
            (None, None) if t.is_some() => 0,
            _ => {
                return Err(Problem::new(
                    "choose by, to or a destination track. Do not combine by and to",
                ));
            }
        };
        let mut targets = vec![];
        for c in &chosen.clips {
            let start = c.start + by;
            if t.as_ref().is_some_and(|t| t.kind != c.kind)
                || start < 0
                || start + c.length > moss_model::MAX_TIME
            {
                s.leave_out(
                    &chosen,
                    c,
                    "choose a track of the same kind and a position inside the song".into(),
                )?;
            } else {
                targets.push(ClipTarget {
                    clip: c.id,
                    track: t.as_ref().map_or(c.track, |t| t.id),
                    start,
                });
            }
        }
        Ok(targets)
    }
}
impl Act for Move {
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
        let targets = self.targets(s)?;
        s.editor.move_clips(&targets)?;
        let ids: Vec<_> = targets.iter().map(|t| t.clip).collect();
        Ok(json!({"regions":s.region_names(&ids)}))
    }
}

/// Copy regions one or more times starting at a song position. Aliases share notes.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Copy {
    regions: Regions,
    to: Position,
    track: Option<TrackRef>,
    times: Option<u16>,
    /// Distance between copies. Defaults to the span of the selection.
    every: Option<Length>,
    #[serde(default)]
    alias: bool,
    /// Short name for the first copy.
    r#as: Option<String>,
}
impl Act for Copy {
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
        let at = self.to.read(s.bars())?;
        let mut targets = Move {
            regions: self.regions,
            to: Some(self.to),
            by: None,
            track: self.track,
        }
        .targets(s)?;
        let span = targets
            .iter()
            .filter_map(|t| {
                Some(
                    t.start + s.project().clip(t.clip)?.repeats_until
                        - s.project().clip(t.clip)?.start
                        - at,
                )
            })
            .max()
            .unwrap_or(0);
        let step = self.every.map_or(Ok(span), |l| l.read(at, s.bars()))?;
        let n = self.times.unwrap_or(1);
        if !(1..=500).contains(&n) {
            return Err(Problem::new("choose 1 to 500 copies at a time"));
        }
        let mut copies = vec![];
        for _ in 0..n {
            copies.extend(s.editor.copy_clips(&targets, self.alias)?);
            for t in &mut targets {
                t.start += step;
            }
        }
        if let Some(first) = copies.first() {
            s.made(Thing::Region(*first), self.r#as.as_deref())?;
        }
        Ok(json!({"regions":s.region_names(&copies)}))
    }
}

/// Delete regions and their loops without deleting the tracks.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Delete {
    regions: Regions,
}
impl Act for Delete {
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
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

/// Split regions at song positions inside them. Both halves share the original source.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Split {
    regions: Regions,
    at: Vec<Position>,
}
impl Act for Split {
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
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
        each(s, &self.regions, |s, c| {
            let mut ids = one(c);
            s.editor.group("Split Region", |e| {
                for &at in cuts.iter().rev().filter(|&&at| c.can_split_at(at)) {
                    ids.extend(e.split_clips(&[c.id], at)?);
                }
                Ok(())
            })?;
            if ids.len() == 1 {
                return Err(Problem::new("choose a split position inside the region"));
            }
            ids[1..].reverse();
            Ok(ids)
        })
    }
}

/// Join MIDI regions on one track, or reunite audio regions split earlier.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Join {
    regions: Regions,
    r#as: Option<String>,
}
impl Act for Join {
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
        let chosen = s.regions(&self.regions)?;
        let mut groups = std::collections::BTreeMap::new();
        for c in &chosen.clips {
            groups.entry(c.track).or_insert_with(Vec::new).push(c);
        }
        if groups.len() > 1 && (chosen.is_named || self.r#as.is_some()) {
            return Err(Problem::new(
                "choose regions on one track to make one joined region",
            ));
        }
        let mut joined = Vec::new();
        for group in groups.values() {
            let ids: Vec<_> = group.iter().map(|c| c.id).collect();
            match s.editor.join_clips(&ids) {
                Ok(id) => joined.push(s.made(Thing::Region(id), self.r#as.as_deref())?),
                Err(error) => {
                    for c in group {
                        s.leave_out(&chosen, c, error.to_string())?;
                    }
                }
            }
        }
        Ok(json!({"region":joined.first().filter(|_| joined.len()==1),"regions":joined}))
    }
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
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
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
/// A live instrument cannot follow region gain.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Set {
    regions: Regions,
    name: Option<String>,
    /// #RRGGBB or auto.
    colour: Option<String>,
    mute: Option<bool>,
    /// A song position, "next" or "off".
    loop_until: Option<String>,
    gain_db: Option<f64>,
    fade_in_ms: Option<f64>,
    fade_out_ms: Option<f64>,
    /// -99 to 99. Zero is straight.
    fade_in_curve: Option<i8>,
    /// -99 to 99. Zero is straight.
    fade_out_curve: Option<i8>,
    /// Crossfade into the next touching region using fade_out_ms.
    fade_type: Option<Fade>,
    reverse: Option<bool>,
    /// Audio duration, 25 to 400 percent of original.
    stretch_percent: Option<f64>,
    follow_tempo: Option<bool>,
    /// Audio transposition in semitones, -24 to 24.
    transpose: Option<i32>,
    /// Additional tuning in cents, -100 to 100.
    fine_tune: Option<i32>,
}
impl Act for Set {
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
        let colour = self.colour.as_deref().map(colour).transpose()?;
        let looped = match self.loop_until.as_deref() {
            None => None,
            Some("off") => Some(Loop::Off),
            Some("next") => Some(Loop::UntilNext),
            Some(p) => Some(Loop::Until(Position(p.into()).read(s.bars())?)),
        };
        if let Some(db) = self.gain_db {
            check(db, -MAX_CLIP_GAIN_DB, MAX_CLIP_GAIN_DB, "gain_db")?;
        }
        for v in [self.fade_in_ms, self.fade_out_ms].into_iter().flatten() {
            check(v, 0., MAX_FADE_MS, "fade in ms")?;
        }
        for v in [self.fade_in_curve, self.fade_out_curve]
            .into_iter()
            .flatten()
        {
            check(v.into(), -99., 99., "fade curve")?;
        }
        if let Some(v) = self.stretch_percent {
            check(v, 25., 400., "stretch_percent")?;
        }
        if let Some(v) = self.transpose {
            check(v.into(), -24., 24., "transpose")?;
        }
        if let Some(v) = self.fine_tune {
            check(v.into(), -100., 100., "fine_tune")?;
        }
        let audio = self.transpose.is_some()
            || self.fine_tune.is_some()
            || self.follow_tempo.is_some()
            || self.fade_type.is_some()
            || self.reverse.is_some()
            || self.stretch_percent.is_some()
            || self.fade_in_curve.is_some()
            || self.fade_out_curve.is_some();
        each(s, &self.regions, |s, c| {
            if audio && c.kind != TrackKind::Audio {
                return Err(wrong_kind());
            }
            if matches!(looped,Some(Loop::Until(t)) if t<=c.end()) {
                return Err(Problem::new("choose a loop end after the region"));
            }
            let ids = &[c.id];
            s.editor.group("Change Region", |e| {
                if let Some(n) = &self.name {
                    e.rename_clips(ids, n)?;
                }
                if let Some(v) = colour {
                    e.set_clip_colour(ids, v)?;
                }
                if let Some(v) = self.mute {
                    e.mute_clips(ids, v)?;
                }
                if let Some(v) = looped {
                    e.loop_clips(ids, v)?;
                }
                if let Some(v) = self.gain_db {
                    e.set_clip_gain(ids, v)?;
                }
                if self.fade_in_ms.is_some() || self.fade_out_ms.is_some() {
                    e.set_clip_fades(
                        ids,
                        self.fade_in_ms.unwrap_or(c.fade_in_ms),
                        self.fade_out_ms.unwrap_or(c.fade_out_ms),
                    )?;
                }
                for (incoming, curve) in [(true, self.fade_in_curve), (false, self.fade_out_curve)]
                {
                    if let Some(v) = curve {
                        e.set_fade_curve(ids, incoming, v)?;
                    }
                }
                if let Some(v) = self.fade_type {
                    use moss_model::FadeType;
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
            })?;
            Ok(one(c))
        })
    }
}

/// Give MIDI aliases independent notes so edits no longer follow the original.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Independent {
    regions: Regions,
}
impl Act for Independent {
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
        each(s, &self.regions, |s, c| {
            if c.kind != TrackKind::Instrument {
                return Err(Problem::new("choose a MIDI alias"));
            }
            s.editor.make_independent(&[c.id])?;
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
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
        let tracks = s.tracks(&self.tracks)?;
        let (a, b, at) = (
            self.from.read(s.bars())?,
            self.to.read(s.bars())?,
            self.at.read(s.bars())?,
        );
        if b <= a {
            return Err(Problem::new("choose an end after the start"));
        }
        let clips: Vec<_> = s
            .project()
            .clips()
            .filter(|c| tracks.contains(&c.track) && c.start < b && c.repeats_until > a)
            .cloned()
            .collect();
        let mut copies = vec![];
        for c in clips {
            // Only a partial first pass needs its own copy. Full passes can loop.
            let first = a.max(c.start);
            let pass = first - (first - c.start) % c.length;
            let end = c.repeats_until.min(b);
            let mut copy = |pass, from, until| -> Result<(), Problem> {
                let id = copy_pass(s.editor, &c, pass, from, until, at - a)?;
                copies.push(id);
                Ok(())
            };
            if first > pass {
                copy(pass, first, end.min(pass + c.length))?;
                if end > pass + c.length {
                    copy(pass + c.length, pass + c.length, end)?;
                }
            } else {
                copy(pass, first, end)?;
            }
        }
        if copies.is_empty() {
            return Err(Problem::new("choose tracks with regions in the range"));
        }
        Ok(json!({"regions":s.region_names(&copies)}))
    }
}

fn copy_pass(
    e: &mut Editor,
    c: &Clip,
    pass: Ticks,
    from: Ticks,
    until: Ticks,
    by: Ticks,
) -> Result<ClipId, EditError> {
    let original = ClipTarget {
        clip: c.id,
        track: c.track,
        start: c.start,
    };
    let id = e.copy_clips(&[original], false)?[0];
    e.loop_clips(&[id], Loop::Off)?;
    if from > pass {
        e.trim_left(&[(id, c.start + from - pass)])?;
    }
    if until < pass + c.length {
        e.trim_right(&[(id, c.start + until - pass)])?;
    }
    e.move_clips(&[ClipTarget {
        clip: id,
        track: c.track,
        start: from + by,
    }])?;
    if until > pass + c.length {
        e.loop_clips(&[id], Loop::Until(until + by))?;
    }
    Ok(id)
}

/// Choose a whole take or comp by number from read takes. Both count from 1.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Choose {
    region: String,
    take: Option<usize>,
    comp: Option<usize>,
}
impl Act for Choose {
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
        let c = s.region(&self.region)?;
        let f = s.project().takes_of(&c).ok_or_else(folder)?;
        let choice = match (self.take, self.comp) {
            (Some(n), None) => f.takes.get(n.wrapping_sub(1)).map(|t| Choice::Take(t.id)),
            (None, Some(n)) => f.comps.get(n.wrapping_sub(1)).map(|t| Choice::Comp(t.id)),
            _ => None,
        }
        .ok_or_else(folder)?;
        s.editor.choose_take(c.id, choice)?;
        Ok(json!({"take":self.take,"comp":self.comp}))
    }
}
fn folder() -> Problem {
    Problem::new("read a take folder and choose a take or comp number from 1")
}

/// Comp a performance from parts of takes. Later choices cover earlier ones.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Comp {
    region: String,
    /// [from, to, take number] in song time. Null selects silence.
    parts: Vec<(Position, Position, Option<usize>)>,
}
impl Act for Comp {
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
        let c = s.region(&self.region)?;
        let f = s.project().takes_of(&c).ok_or_else(folder)?;
        let mut parts = vec![];
        for (a, b, n) in self.parts {
            let (start, end) = (
                c.to_source(a.read(s.bars())?),
                c.to_source(b.read(s.bars())?),
            );
            if start >= end || start < c.source_start || end > c.source_end {
                return Err(Problem::new("choose a range inside the take folder"));
            }
            let take = if let Some(n) = n {
                let take = f.takes.get(n.wrapping_sub(1)).ok_or_else(folder)?;
                if end <= take.start || start >= take.end {
                    return Err(Problem::new("choose a take that covers this part"));
                }
                Some(take.id)
            } else {
                None
            };
            parts.push(Stroke { start, end, take });
        }
        if parts.is_empty() {
            return Err(Problem::new("give at least one part"));
        }
        let choice = s.editor.comp(c.id, &parts)?;
        let f = s.project().takes_of(&c).ok_or_else(folder)?;
        Ok(json!({"plays":f.name_of(choice),"parts":f.parts(choice).len()}))
    }
}

/// Flatten take folders into ordinary audio regions playing the current choice.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Flatten {
    regions: Regions,
}
impl Act for Flatten {
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
        each(s, &self.regions, |s, c| {
            if c.chosen.is_none() {
                return Err(folder());
            }
            Ok(s.editor.flatten_takes(&[c.id])?)
        })
    }
}

/// Slice recordings at detected hits, keeping the parts on their track.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Slice {
    regions: Regions,
    /// Minimum hit strength from 0 to 1.
    strength: Option<f64>,
}
impl Act for Slice {
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
        let min = check(self.strength.unwrap_or(0.), 0., 1., "strength")?;
        each(s, &self.regions, |s, c| {
            if c.kind != TrackKind::Audio {
                return Err(wrong_kind());
            }
            let hits: Vec<_> = s
                .transients(c)?
                .into_iter()
                .filter(|h| h.1 >= min)
                .map(|h| h.0)
                .collect();
            Ok(s.editor.slice_clip(c.id, &hits)?)
        })
    }
}

/// Reset Flex markers to restore the recorded timing.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Reset {
    regions: Regions,
}
impl Act for Reset {
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
        each(s, &self.regions, |s, c| {
            s.editor.reset_flex(&[c.id])?;
            Ok(one(c))
        })
    }
}
