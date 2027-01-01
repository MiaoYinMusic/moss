//! Resolve positions, tracks and hits against the same project as the render.
use super::{Act, ActionContext, BounceRange, Position, Problem, Thing, TrackRef, Work, range};
use crate::musical_input::{Length, position};
use moss_project_model::{AudioSpan, Bars, FileHash, TempoMap, TrackId, TrackKind};
use moss_project_session::{Analysis, FileState, SAMPLE_RATE, Transient, UnavailableAudio};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};
use std::ops::Range;
use std::sync::Arc;

const LIMIT: usize = 500;
fn too_many() -> Problem {
    Problem::new(
        "At most 500 rows. Split tracks into smaller lists or divide the range with from and to.",
    )
}

/// Measure LUFS, peak, true peak, RMS and spectrum for a mix or track after pan, including region gain and fades.
/// An audio region measures the recording alone before gain, fades and strip, without bands.
/// A MIDI region or each measures its track. Use each "hit" at recording attacks.
/// Use from and to to narrow a region.
/// Send alone. With tracks or each, returns columns and rows (up to 500 total) without true peak.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct Measure {
    region: Option<String>,
    track: Option<TrackRef>,
    /// One row per track per interval, in the order given. Stereo Out measures the mix.
    tracks: Option<Vec<TrackRef>>,
    /// A length such as "1 bar" or "1 beat", "section", or "hit" for one audio region or track.
    each: Option<String>,
    from: Option<Position>,
    to: Option<Position>,
}

pub(crate) struct Plan {
    pub tracks: Vec<TrackId>,
    pub range: BounceRange,
    pub names: Vec<String>,
    pub(super) windows: Vec<Window>,
    hits: Option<Hits>,
    pub table: bool,
    pub remarks: std::collections::BTreeMap<String, Vec<String>>,
}
#[derive(Clone)]
pub(super) struct Window {
    pub frames: Range<usize>,
    pub from: String,
    pub to: String,
    pub hit: Option<(f64, f64)>,
}

impl Act for Measure {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let table = self.tracks.is_some() || self.each.is_some();
        let mut remarks = std::collections::BTreeMap::<String, Vec<String>>::new();
        let clip = self.region.as_deref().map(|r| s.region(r)).transpose()?;
        let (tracks, from, to) = if let Some(c) = &clip {
            let region = s.name_of(Thing::Region(c.id));
            if self.track.is_some() || self.tracks.is_some() {
                return Err(Problem::new(format!(
                    "Give {region} with optional from and to, or choose tracks instead."
                )));
            }
            let from = self
                .from
                .map_or(Ok(c.start), |p| p.read(s.bars()))?
                .max(c.start);
            let to = self
                .to
                .map_or(Ok(c.repeats_until), |p| p.read(s.bars()))?
                .min(c.repeats_until);
            if from >= to {
                return Err(Problem::new(format!("Choose a range inside {region}.")));
            }
            if c.kind == TrackKind::Audio && !table {
                *s.work = Some(Work::Levels(c.id, from..to));
                return Ok(json!({"queued":true}));
            }
            let name = s.name_of(Thing::Track(c.track));
            remarks.insert(
                format!("Measured the track over {region}, including other regions heard there."),
                vec![name],
            );
            (vec![c.track], from, to)
        } else {
            let (a, b) = range(s, self.from, self.to)?;
            let tracks = if self.track.is_none() && self.tracks.is_none() {
                vec![TrackId::OUTPUT]
            } else {
                s.targets(self.track, self.tracks)?
            };
            (tracks, a, b)
        };
        if tracks.len() > LIMIT {
            return Err(too_many());
        }
        let names = s.track_names(&tracks);
        let p = s.editor.project();
        for (&id, name) in tracks.iter().zip(&names) {
            if id == TrackId::OUTPUT
                || p.stack_kind(id) == Some(moss_project_model::StackKind::Folder)
            {
                continue;
            }
            if let Some((blocked, reason)) = p.silent_path(id, (from, to)) {
                let strip = s.names.of(Thing::Track(blocked));
                remarks
                    .entry(format!(
                        "Measured alone. Absent from the mix ({strip}: {reason})."
                    ))
                    .or_default()
                    .push(name.clone());
            }
        }

        let tempo = p.tempo();
        let zero = tempo.frames_at(from as f64);
        let frame = |tick: i64| tempo.frames_at(tick as f64);
        let mut hits = None;
        let mut windows = vec![];
        let mut add = |a: f64, b: f64| {
            if windows.len() >= LIMIT / tracks.len() {
                return Err(too_many());
            }
            let label = |f| position(tempo.tick_at(f).round() as i64, s.bars());
            windows.push(Window {
                frames: (a - zero).round() as usize..(b - zero).round() as usize,
                from: label(a),
                to: label(b),
                hit: None,
            });
            Ok(())
        };
        match self.each.as_deref() {
            None => add(frame(from), frame(to))?,
            Some("section") => {
                for section in p.song_sections() {
                    let a = section.start.max(from);
                    let b = (section.start + section.length).min(to);
                    if a < b {
                        add(frame(a), frame(b))?;
                    }
                }
            }
            Some("hit") => {
                if tracks.len() != 1
                    || p.track(tracks[0])
                        .is_none_or(|t| t.kind != TrackKind::Audio)
                {
                    return Err(Problem::new(format!(
                        "For hits choose one audio region or audio track. For {} use a length or section.",
                        names.join(", ")
                    )));
                }
                let mut spans = clip
                    .as_ref()
                    .map_or_else(|| p.audio_spans(tracks[0]), |c| p.region_spans(c));
                spans.retain(|span| span.end > from && span.start < to);
                hits = Some(Hits {
                    spans,
                    range: from..to,
                    tempo: tempo.clone(),
                    bars: s.bars().clone(),
                    zero,
                });
            }
            Some(text) => {
                let length = Length(text.into());
                let mut a = from;
                while a < to {
                    let b = (a + length.read(a, p)?).min(to);
                    add(frame(a), frame(b))?;
                    a = b;
                }
            }
        }
        if windows.is_empty() && hits.is_none() {
            return Err(Problem::new(format!(
                "No {}s in this range on {}. Choose another range or measure by beat.",
                self.each.as_deref().unwrap_or("interval"),
                names.join(", ")
            )));
        }
        let mut plan = Plan {
            hits,
            tracks,
            names,
            range: BounceRange::Ticks(from, to),
            windows,
            table,
            remarks,
        };
        plan.resolve_hits(s.editor, s.hits)?;
        *s.work = Some(Work::Measure(Box::new(plan)));
        Ok(json!({"queued":true}))
    }
}

// An import can finish before hit detection. Keep the timing of the render
// while the worker finds the attacks. The job can then be polled or cancelled.
struct Hits {
    spans: Vec<AudioSpan>,
    range: Range<i64>,
    tempo: TempoMap,
    bars: Bars,
    zero: f64,
}

impl Plan {
    pub(super) fn resolve_hits(
        &mut self,
        editor: &moss_project_model::Editor,
        analysis: impl Fn(FileHash) -> Result<Arc<Analysis>, FileState>,
    ) -> Result<bool, Problem> {
        let Some(request) = &self.hits else {
            return Ok(true);
        };
        let mut hits = vec![];
        for span in &request.spans {
            let found = match analysis(span.file) {
                Ok(found) => found,
                Err(FileState::Ready | FileState::OnDisk | FileState::Loading(_)) => {
                    return Ok(false);
                }
                Err(state) => {
                    let clip = editor
                        .project()
                        .clip(span.clip)
                        .ok_or_else(|| Problem::new("The region has changed. Measure it again."))?;
                    let audio = UnavailableAudio::new(editor, clip, span.file, None, state);
                    return Err(Problem::new(audio.message()));
                }
            };
            request.collect(span, &found, &mut hits)?;
        }
        if hits.is_empty() {
            return Err(Problem::new(format!(
                "No hits in this range on {}. Choose another range or measure by beat.",
                self.names[0]
            )));
        }
        hits.sort_by(|a, b| a.0.total_cmp(&b.0));
        let end = request.tempo.frames_at(request.range.end as f64);
        let label = |f| position(request.tempo.tick_at(f).round() as i64, &request.bars);
        let frame = |f: f64| (f - request.zero).round() as usize;
        for (i, &(at, strength)) in hits.iter().enumerate() {
            let next = hits
                .get(i + 1)
                .map_or(end, |h| h.0)
                .min(at + SAMPLE_RATE / 4.);
            self.windows.push(Window {
                frames: frame(at)..frame(next),
                from: label(at),
                to: label(next),
                hit: Some((at / SAMPLE_RATE, strength)),
            });
        }
        self.hits = None;
        Ok(true)
    }
}
impl Hits {
    fn collect(
        &self,
        span: &AudioSpan,
        analysis: &Analysis,
        hits: &mut Vec<(f64, f64)>,
    ) -> Result<(), Problem> {
        let found = &analysis.transients;
        let tempo = &self.tempo;
        let range = &self.range;
        let origin = span.start_frame() as f64;
        let origin = span
            .flex
            .as_ref()
            .map_or(origin, |(_, map)| map.output_frame(origin));
        let start = tempo.frames_at(span.start as f64);
        let low = tempo.frames_at(span.start.max(range.start) as f64);
        let high = tempo.frames_at(span.end.min(range.end) as f64);
        let when = |frame: u64| {
            let f = frame as f64;
            let f = span.flex.as_ref().map_or(f, |(_, map)| map.heard_at(f));
            start
                + if span.reversed {
                    origin - f
                } else {
                    f - origin
                } / span.speed
        };
        // As for a region: if an edge cuts through an attack, the loudest moment counts. Backwards,
        // it always does, because there the attack is the end of the sound.
        let played = start..tempo.frames_at(span.end as f64);
        let when = |hit: &Transient| {
            let [at, loudest] = [hit.frame, hit.loudest].map(when);
            if !span.reversed && played.contains(&at) && played.contains(&loudest) {
                at
            } else {
                loudest
            }
        };
        let first = found.partition_point(|hit| {
            if span.reversed {
                when(hit) >= high
            } else {
                when(hit) < low
            }
        });
        for hit in &found[first..] {
            let at = when(hit);
            if !(low..high).contains(&at) {
                break;
            }
            hits.push((at, f64::from(hit.strength)));
            if hits.len() > LIMIT {
                return Err(too_many());
            }
        }
        Ok(())
    }
}
