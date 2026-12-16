//! Resolve positions, tracks and hits against the same project as the render.
use super::{Act, BounceRange, Position, Problem, Stage, Thing, TrackRef, Work, range};
use crate::words::{Length, position};
use moss_model::{AudioSpan, Bars, FileHash, Project, TempoMap, TrackId, TrackKind};
use moss_session::{Analysis, FileState, SAMPLE_RATE};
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
/// An audio region alone excludes gain, fades and spectrum. A MIDI region measures its track over its length.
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
    pub remarks: Vec<String>,
}
pub(super) struct Window {
    pub frames: Range<usize>,
    pub from: String,
    pub to: String,
    pub hit: Option<(f64, f64)>,
}

impl Act for Measure {
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
        let table = self.tracks.is_some() || self.each.is_some();
        let mut remarks = Vec::new();
        let clip = self.region.as_deref().map(|r| s.region(r)).transpose()?;
        let (tracks, from, to) = if let Some(c) = &clip {
            let region = s.name_of(Thing::Region(c.id));
            if self.track.is_some()
                || self.tracks.is_some()
                || (self.each.is_none() && (self.from.is_some() || self.to.is_some()))
            {
                return Err(Problem::new(format!(
                    "Give {region} alone, or use a track range."
                )));
            }
            if c.kind == TrackKind::Audio && !table {
                *s.work = Some(Work::Levels(c.id));
                return Ok(json!({"queued":true}));
            }
            let name = s.name_of(Thing::Track(c.track));
            remarks.push(format!("Measured track {name} over the range of {region}, including other regions heard there."));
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
        let p = s.project();
        for (&id, name) in tracks.iter().zip(&names) {
            if id == TrackId::OUTPUT || p.stack_kind(id) == Some(moss_model::StackKind::Folder) {
                continue;
            }
            let muted = p.track(id).is_some_and(|t| t.muted)
                && p.heard_curve(moss_model::Automated::Mute(id)).is_none();
            let disconnected = !p.reaches(id, TrackId::OUTPUT);
            if muted || disconnected {
                let reason = if muted {
                    "muted"
                } else {
                    "disconnected from Stereo Out"
                };
                remarks.push(format!(
                    "Measured {name} alone. It is {reason} and is absent from the mix."
                ));
            }
        }
        let start = lead_in(p, &tracks, from);
        let tempo = p.tempo();
        let zero = tempo.frames_at(start as f64);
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
                    let b = (a + length.read(a, s.bars())?).min(to);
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
            range: BounceRange::Ticks(start, to),
            windows,
            table,
            remarks,
        };
        plan.resolve_hits(s.hits)?;
        *s.work = Some(Work::Measure(Box::new(plan)));
        Ok(json!({"queued":true}))
    }
}

fn lead_in(p: &Project, tracks: &[TrackId], from: i64) -> i64 {
    let earlier = |seconds: f64| from as f64 + p.tempo().ticks_for_seconds(from, -seconds);
    let mut start = (earlier(2.).floor() as i64).max(0);
    if start == 0 {
        return 0;
    }
    let limit = (earlier(60.).ceil() as i64).max(0);
    let sources = p.upstream(tracks.iter().flat_map(|&id| p.controlled_strips(id)));
    for id in sources {
        if !p
            .clips_on(id)
            .any(|c| c.kind == TrackKind::Instrument && c.start < from && c.repeats_until > from)
        {
            continue;
        }
        for instrument in std::iter::once(id).chain(p.borrowed_instruments(id)) {
            for note in p.performance_from(id, instrument).notes {
                if note.start < start && note.end > from {
                    start = note.start.max(limit);
                    if start == limit {
                        return start;
                    }
                }
            }
        }
    }
    start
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
        analysis: impl Fn(FileHash) -> Result<Arc<Analysis>, FileState>,
    ) -> Result<bool, Problem> {
        let Some(request) = &self.hits else {
            return Ok(true);
        };
        let mut hits = vec![];
        for span in &request.spans {
            let found = match analysis(span.file) {
                Ok(found) => found,
                Err(FileState::Ready | FileState::Loading(_)) => return Ok(false),
                Err(_) => {
                    return Err(Problem::new(format!(
                        "Check the recording on {} and wait for the file to arrive before measuring hits.",
                        self.names[0]
                    )));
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
        let first = found.partition_point(|hit| {
            let frame = hit.frame;
            if span.reversed {
                when(frame) >= high
            } else {
                when(frame) < low
            }
        });
        for hit in &found[first..] {
            let at = when(hit.frame);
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
