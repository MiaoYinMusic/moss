//! The lower half of the audio editor pins the two neighbouring hits.
use super::{Act, Action, action, timing::FlexChanges};
use crate::{
    Problem,
    names::Thing,
    stage::{Regions, Stage},
    words::{Length, Position, position},
};
use moss_model::{Clip, FlexMode, Project, flex_room};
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
        let is_alone = s.partners(c.id)?.is_empty();
        let before = FlexChanges::new(s, [c.id]);
        let p = s.project();
        let recording = p
            .recording(c.source)
            .ok_or_else(|| Problem::new("Choose a recording."))?;
        let edges = p
            .flex_edges(c)
            .ok_or_else(|| Problem::new("Choose a recording."))?;
        let map = p.flex(c.source);
        let frames = hits(p, c, timing.transients.into_iter());
        use crate::names::{List, Row};
        let rows: Vec<_> = frames
            .iter()
            .map(|f| Row::Frame(c.source, *f as u64))
            .collect();
        let frame = match (self.hit, self.frame) {
            (Some(n), None) => {
                let index = s
                    .names
                    .resolve_numbers(s.editor, c, List::Hit, [n], &rows)?[0];
                Some(frames[index])
            }
            (None, Some(f)) => Some(f),
            _ => None,
        }
        .filter(|&f| edges.0.frame < f && f < edges.1.frame)
        .ok_or_else(|| {
            Problem::new("Read flex and choose one hit or frame strictly inside this region.")
        })?;
        let hit = frames.iter().position(|&f| f == frame).map(|i| i + 1);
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
            if let Some(target) = to {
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
            // Several microphones only stay in phase if they are sliced.
            let mode = match is_alone {
                true => timing.mode,
                false => Some(FlexMode::Slicing),
            };
            if p.track(c.track).is_some_and(|t| t.flex.is_none()) {
                s.editor.set_track_flex(c.track, mode)?;
            }
            s.editor.flex(c.id, &points, "Set Flex Marker")?;
        }
        let p = s.project();
        let updated = p
            .clip(c.id)
            .ok_or(moss_model::EditError::NoSuchClip(c.id))?;
        let heard = p.flex(updated.source).heard_at(frame as f64);
        let at = p
            .recording(updated.source)
            .map(|r| position(updated.tick_of_frame(r, heard).round() as i64, p.bars()));
        s.names.show(
            s.editor,
            c,
            List::Hit,
            false,
            hit.into_iter()
                .chain(held.iter().copied())
                .map(|n| (n, rows[n - 1])),
        );
        let mut answer = json!({"region":id,"hit":hit,"frame":frame,"from":from,"at":at,"held":held,"deleted":self.delete});
        before.report(s, &mut answer);
        Ok(answer)
    }
}
