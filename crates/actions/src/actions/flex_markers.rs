//! The lower half of the audio editor pins the two neighbouring hits.
use super::{Act, Action, action, timing::FlexChanges};
use crate::{
    Problem,
    action_context::{ActionContext, Regions},
    list_numbers::List,
    musical_input::{Length, Position, position},
    short_ids::Thing,
};
use moss_project_model::{Clip, FlexMode, Project, flex_room};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};

pub(super) const ACTIONS: &[Action] = &[action::<Marker>(
    "flex_marker",
    "Timing",
    r#"{"region":"r3","hit":2,"to":"1.1.3"}"#,
)];

/// As for quantizing: a marker and the attacks that it holds are one hit, also if
/// another microphone of a Quantize Locked group has heard it a little earlier.
pub(crate) fn hits(p: &Project, c: &Clip, frames: impl Iterator<Item = i64>) -> Vec<i64> {
    let edges = p.flex_edges(c);
    edges.map_or(vec![], |edges| p.flex(c.source).hit_frames(edges, frames))
}

/// The edges retain their source cuts, even when the clock rounds the last
/// frame onto an earlier song tick. Inside, keep the fraction until the frame.
pub(super) fn frame_at(c: &Clip, r: &moss_project_model::Recording, tick: i64) -> i64 {
    if tick == c.start || tick == c.end() {
        r.frame_of(c.to_source(tick))
            .round()
            .clamp(0., r.frames as f64) as i64
    } else {
        c.frame_of_tick(r, tick as f64).round() as i64
    }
}

/// Move one hit of a recording, such as a late snare, while the hits next to it stay.
/// This places or moves its Flex marker, also on its Quantize Locked microphones.
/// Choose hit or source frame from read flex, in the first pass of a loop.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Marker {
    region: String,
    #[schemars(range(min = 1))]
    hit: Option<usize>,
    frame: Option<i64>,
    /// Song position. Omit to and by to pin the hit where it is.
    to: Option<Position>,
    /// Move it by a signed length instead, such as "-30 ms" or "1/64".
    by: Option<Length>,
    /// Delete its marker.
    #[serde(default)]
    delete: bool,
}

impl Act for Marker {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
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
        s: &mut ActionContext,
        c: &Clip,
        id: &str,
        timing: moss_project_model::Retiming,
    ) -> Result<Value, Problem> {
        let transients = timing.transients;
        let is_alone = s.partners(c.id)?.is_empty();
        let before = FlexChanges::new(s, [c.id]);
        let place = match self.hit {
            Some(n) => s.numbered(c, List::Hit, [n])?.pop(),
            None => None,
        };
        let p = s.project();
        let recording = p
            .recording(c.source)
            .ok_or_else(|| Problem::new("Choose a recording."))?;
        let edges = p
            .flex_edges(c)
            .ok_or_else(|| Problem::new("Choose a recording."))?;
        let map = p.flex(c.source);
        let frames = hits(p, c, transients.iter().copied());
        let frame = match (place, self.frame) {
            (Some(i), None) => frames.get(i).copied(),
            (None, Some(f)) => Some(f),
            _ => None,
        }
        .filter(|&f| edges.0.frame < f && f < edges.1.frame)
        .ok_or_else(|| {
            Problem::new("Read flex and choose one hit or frame strictly inside this region.")
        })?;
        let tick = |heard| c.tick_of_frame(recording, heard).round() as i64;
        let at = |heard| position(tick(heard), p.bars());
        let now = tick(map.heard_at(frame as f64));
        let from = position(now, p.bars());
        let to = match (&self.to, &self.by) {
            (Some(to), None) => Some(to.read(p.bars())?),
            (None, Some(by)) => Some(now + by.read_signed(now, p)?),
            (None, None) => None,
            _ => return Err(Problem::new("Choose to or by.")),
        };
        let mut held = vec![];
        if self.delete {
            if to.is_some() || !map.points().iter().any(|m| m.frame == frame) {
                return Err(Problem::new(
                    "Delete only markers that read flex lists in items, without to or by.",
                ));
            }
            s.editor.delete_flex_markers(c.id, &[frame])?;
        } else {
            let (mut points, [before, after]) =
                map.hold_marker(edges, frame, frames.iter().copied());
            if let Some(target) = to.filter(|&t| t != now) {
                let heard = frame_at(c, recording, target);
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
                held.push(m.frame);
            }
            // Prefer slicing for a new locked pass unless a microphone uses Pitch.
            let mode = match is_alone {
                true => timing.mode,
                false => Some(FlexMode::Slicing),
            };
            if let Some(mode) = mode {
                s.editor.enable_timing(c.track, mode)?;
            }
            s.editor.flex(c.id, &points, "Set Flex Marker")?;
        }
        let p = s.project();
        let updated = p
            .clip(c.id)
            .ok_or(moss_project_model::EditError::NoSuchClip(c.id))?;
        let heard = p.flex(updated.source).heard_at(frame as f64);
        let at = p
            .recording(updated.source)
            .map(|r| position(updated.tick_of_frame(r, heard).round() as i64, p.bars()));
        // Markers also decide what is one hit, so count again.
        let frames = hits(p, updated, transients.into_iter());
        let place = |frame| frames.binary_search(&frame).ok();
        let moved = place(frame);
        let held: Vec<_> = held.into_iter().filter_map(place).collect();
        let hit = s.tell(c.id, List::Hit, moved.as_slice())?.pop();
        let held = s.tell(c.id, List::Hit, &held)?;
        let mut answer = json!({"region":id,"hit":hit,"frame":frame,"from":from,"at":at,"held":held,"deleted":self.delete});
        before.report(s, &mut answer);
        Ok(answer)
    }
}
