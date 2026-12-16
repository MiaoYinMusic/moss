//! The lower half of the audio editor pins the two neighbouring hits.
use super::{Act, Action, action};
use crate::{
    Problem,
    names::Thing,
    stage::{Regions, Stage},
    words::{Position, position},
};
use moss_model::{Clip, Project, flex_room};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};

pub(super) const ACTIONS: &[Action] = &[action::<Marker>(
    "flex_marker",
    "Timing",
    r#"{"region":"r3","hit":2,"to":"1.1.3"}"#,
)];

pub(crate) fn hits(p: &Project, c: &Clip, frames: impl Iterator<Item = i64>) -> Vec<i64> {
    let Some((a, b)) = p.flex_edges(c) else {
        return vec![];
    };
    frames
        .filter(|&f| (a.frame..b.frame).contains(&f))
        .collect()
}

/// Place or move a Flex marker while holding neighbouring hits still, or delete one.
/// Choose hit or source frame from read flex. Only the first pass is editable.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Marker {
    region: String,
    hit: Option<usize>,
    frame: Option<i64>,
    /// Song position. Omit to pin the current position.
    to: Option<Position>,
    #[serde(default)]
    delete: bool,
}

impl Act for Marker {
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
        let c = s.region(&self.region)?;
        let id = s.name_of(Thing::Region(c.id));
        let chosen = s.regions(&Regions::Word(id.clone()))?;
        let timing = s.retimings(&chosen)?.into_iter().next().ok_or_else(|| {
            Problem::new(format!("{id}: choose a recording with timing analysis."))
        })?;
        self.apply(s, &c, &id, timing).map_err(|e| Problem {
            text: format!("{id}: {}", e.text),
            ..e
        })
    }
}
impl Marker {
    fn apply(
        self,
        s: &mut Stage,
        c: &Clip,
        id: &str,
        timing: moss_model::Retiming,
    ) -> Result<Value, Problem> {
        let others = s.editor.quantize_partners(c.id)?;
        let p = s.project();
        let recording = p
            .recording(c.source)
            .ok_or_else(|| Problem::new("Choose a recording."))?;
        let edges = p
            .flex_edges(c)
            .ok_or_else(|| Problem::new("Choose a recording."))?;
        let map = p.flex(c.source);
        let frames = hits(p, c, timing.transients.into_iter());
        let frame = match (self.hit, self.frame) {
            (Some(n), None) => frames.get(n.wrapping_sub(1)).copied(),
            (None, Some(f)) => Some(f),
            _ => None,
        }
        .filter(|&f| edges.0.frame < f && f < edges.1.frame)
        .ok_or_else(|| {
            Problem::new("Read flex and choose one hit or frame strictly inside this region.")
        })?;
        let hit = frames.iter().position(|&f| f == frame).map(|i| i + 1);
        let at = |heard| position(c.tick_of_frame(recording, heard).round() as i64, p.bars());
        let from = at(map.heard_at(frame as f64));
        let mut held = vec![];
        if self.delete {
            if self.to.is_some() || !map.points().iter().any(|m| m.frame == frame) {
                return Err(Problem::new(
                    "Read flex and delete an existing marker by frame without giving to.",
                ));
            }
            s.editor.delete_flex_markers(c.id, &[frame])?;
        } else {
            let (mut points, [before, after]) =
                map.hold_marker(edges, frame, frames.iter().copied());
            if let Some(to) = self.to {
                let target = to.read(p.bars())?;
                let heard = c.frame_of_tick(recording, target as f64).round() as i64;
                if !flex_room(frame, before, after)
                    .is_some_and(|(lo, hi)| (lo..=hi).contains(&heard))
                {
                    return Err(Problem::new(format!(
                        "Choose a point further inside {} to {} so neighbouring hits stay in place.",
                        at(before.heard_at as f64),
                        at(after.heard_at as f64)
                    )));
                }
                for m in &mut points {
                    if m.frame == frame {
                        m.heard_at = heard;
                    }
                }
            }
            for m in [before, after] {
                if let Ok(i) = frames.binary_search(&m.frame) {
                    held.push(i + 1);
                }
            }
            if let Some(mode) = timing.mode
                && p.track(c.track).is_some_and(|t| t.flex.is_none())
            {
                s.editor.set_track_flex(c.track, Some(mode))?;
            }
            s.editor
                .flex(c.id, &points, "Set Flex Marker")
                .map_err(|e| Problem::new(format!("{e}. Move closer to the original hit.")))?;
        }
        let p = s.project();
        let updated = p
            .clip(c.id)
            .ok_or(moss_model::EditError::NoSuchClip(c.id))?;
        let heard = p.flex(updated.source).heard_at(frame as f64);
        let at = p
            .recording(updated.source)
            .map(|r| position(updated.tick_of_frame(r, heard).round() as i64, p.bars()));
        Ok(
            json!({"region":id,"hit":hit,"frame":frame,"from":from,"at":at,"held":held,"deleted":self.delete,"moved_with":s.region_names(&others)}),
        )
    }
}
