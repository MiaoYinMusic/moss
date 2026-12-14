//! When things begin: the same for notes and for hits in recordings.

use moss_model::{Anchors, Groove, Moves, Onset, SwingGrid, Ticks};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};

use super::{Act, Action, action};
use crate::Problem;
use crate::stage::{Regions, Stage};
use crate::words::Length;

const GROUP: &str = "Timing";

pub(super) const ACTIONS: &[Action] = &[
    action::<Quantize>(
        "quantize",
        GROUP,
        r#"{"regions": "all", "grid": "1/16", "swing": 58, "strength": 80}"#,
    ),
    action::<Swing>(
        "swing",
        GROUP,
        r#"{"regions": {"from": "1", "to": "17"}, "grid": "1/8", "amount": 62}"#,
    ),
    action::<Align>(
        "align",
        GROUP,
        r#"{"regions": "r1", "to": "r3", "within": "1/16", "strength": 100}"#,
    ),
    action::<ApplyGroove>(
        "apply_groove",
        GROUP,
        r#"{"from": "all", "regions": "all", "grid": "1/16", "bars": 1}"#,
    ),
    action::<Humanize>(
        "humanize",
        GROUP,
        r#"{"regions": "all", "timing_ms": 8, "velocity": 10, "seed": 1}"#,
    ),
];

/// Move the beginnings of notes and the hits in recordings to a grid. The grid can swing.
/// Notes keep their lengths. Recordings get flex markers, so their pitch stays and every
/// marker can be moved later. To keep the feel of what was played and only make it swing,
/// use "swing" instead.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Quantize {
    regions: Regions,
    /// The smallest step, such as "1/16".
    grid: Length,
    /// Where the second of every two steps lies, in percent from 1 to 99. 50 is straight
    /// and the default, 67 is a triplet feel.
    swing: Option<f64>,
    /// How far everything moves towards the grid, in percent. The default is 100.
    strength: Option<f64>,
    /// Q-Range in displayed ticks (-960 to 960). Positive includes nearby notes, negative excludes them. Zero includes all.
    range: Option<i64>,
}

/// Make straight music swing without putting it on a grid: time itself is bent, so that
/// what was a little early or late stays so. Notes, their ends, pedals, pitch bends and
/// hits in recordings all move. Use the same regions and amounts again with "now" to
/// change the swing later or to take it back.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Swing {
    regions: Regions,
    /// The notes that swing in pairs: "1/8" for jazz and blues, "1/16" for funk and house.
    grid: Length,
    /// Where the second of every two steps will lie, in percent from 25 to 75. 50 is
    /// straight, 55 to 62 is light, 67 is a triplet feel.
    amount: f64,
    /// How much it swings already. The default is 50, straight.
    now: Option<f64>,
}

/// Bring what is played in some regions to the beginnings in others, for example the bass
/// to the kick drum. Only what is near enough to a counterpart goes there; what lies
/// between two of those moves in proportion.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Align {
    /// What moves.
    regions: Regions,
    /// What it is brought to. This stays as it is.
    to: Regions,
    /// The furthest way that a beginning may go. The default is "1/32".
    within: Option<Length>,
    /// In percent. The default is 100.
    strength: Option<f64>,
}

/// Give some regions the groove of others: how early or late, and for notes how loud, it
/// is at every step of the bar.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct ApplyGroove {
    /// Where the groove is read.
    from: Regions,
    regions: Regions,
    /// The step, such as "1/16".
    grid: Length,
    /// How many bars the groove has until it repeats, 1 to 16. The default is 1.
    bars: Option<i64>,
    /// How much of its timing, in percent. The default is 100.
    timing: Option<f64>,
    /// How much of its loudness notes take, in percent. The default is 0.
    velocity: Option<f64>,
}

/// Move beginnings and change velocities a little at random. The same request with the
/// same seed gives the same result.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Humanize {
    regions: Regions,
    /// The furthest way that a beginning goes in either direction, up to 50 milliseconds.
    timing_ms: Option<f64>,
    /// The largest change of velocity in either direction, up to 60.
    velocity: Option<f64>,
    seed: Option<u64>,
}

impl Act for Quantize {
    fn act(self, stage: &mut Stage) -> Result<Value, Problem> {
        let step = step(stage, &self.grid)?;
        let range = self.range.unwrap_or(0);
        if !(-960..=960).contains(&range) {
            return Err(Problem::new("Choose Q-Range between -960 and 960 ticks."));
        }
        let options = moss_model::QuantizeOptions {
            swing: within("swing", self.swing, 50., 1., 99.)? / 100.,
            strength: percent("strength", self.strength, 100.)?,
            range: range * moss_model::TICKS_PER_SHOWN_TICK,
        };
        let grid = options.grid(step)?;
        let bars = stage.bars().clone();
        let chosen = stage.regions(&self.regions)?;
        let regions = stage.retimings(&chosen)?;
        let (audio, midi): (Vec<_>, Vec<_>) = regions.into_iter().partition(|r| r.mode.is_some());
        let mut report = move_regions(stage, &midi, Moves::Beginnings, "Quantize", &|onset| {
            Onset {
                at: options.place(grid, &bars, onset.at),
                ..onset
            }
        })?;
        let mut moved = Vec::new();
        let mut hits = 0;
        let mut stayed = 0;
        let mut count = midi.len();
        let mut failed = Vec::new();
        // One gesture for all references, independent of the local group switch.
        stage
            .editor
            .with_groups(true, &Default::default(), |editor| {
                for region in &audio {
                    let Some(mode) = region.mode else { continue };
                    match editor.quantize_recording_with(
                        region.clip,
                        &region.transients,
                        step,
                        mode,
                        options,
                    ) {
                        Ok(done) => {
                            hits += done.hits;
                            stayed += done.stayed;
                            count += 1;
                            moved.extend(done.together);
                        }
                        Err(e) => failed.push((region.clip, e)),
                    }
                }
            });
        for (id, error) in failed {
            let clip = chosen
                .clips
                .iter()
                .find(|c| c.id == id)
                .ok_or_else(|| Problem::new("Choose a current audio region."))?;
            stage.leave_out(&chosen, clip, error.to_string())?;
        }
        report["regions"] = json!(count);
        report["hits_moved"] = json!(hits);
        report["could_not_move"] =
            json!(report["could_not_move"].as_u64().unwrap_or(0) + stayed as u64);
        report["moved_with"] = json!(stage.region_names(&moved));
        Ok(report)
    }
}

impl Act for Swing {
    fn act(self, stage: &mut Stage) -> Result<Value, Problem> {
        let now = swing_grid(stage, &self.grid, self.now)?;
        let grid = swing_grid(stage, &self.grid, Some(self.amount))?;
        let bars = stage.bars().clone();
        retime(stage, &self.regions, Moves::Time, "Swing", &|onset| Onset {
            at: grid.bend_from(&now, &bars, onset.at),
            ..onset
        })
    }
}

impl Act for Align {
    fn act(self, stage: &mut Stage) -> Result<Value, Problem> {
        let within = self
            .within
            .as_ref()
            .map(|within| step(stage, within))
            .transpose()?;
        let within = within.unwrap_or(moss_model::TICKS_PER_WHOLE / 32) as f64;
        let strength = percent("strength", self.strength, 100.0)?;
        let reference: Vec<f64> = reference_onsets(stage, &self.to)?
            .iter()
            .map(|o| o.at)
            .collect();
        // Only regions that can actually move should influence the anchors.
        let chosen = stage.regions(&self.regions)?;
        let regions = stage.retimings(&chosen)?;
        let mut played = Vec::new();
        for region in &regions {
            if let Some(clip) = stage.project().clip(region.clip) {
                let hits: Vec<_> = region.transients.iter().map(|&frame| (frame, 1.)).collect();
                let onsets = stage.project().onsets(clip, &hits);
                played.extend(onsets.iter().map(|o| o.at));
            }
        }
        played.sort_unstable_by(f64::total_cmp);
        let anchors = Anchors::toward(&played, &reference, within);
        let tempo = stage.project().tempo();
        let ways = anchors
            .pairs()
            .iter()
            .map(|(from, to)| milliseconds(tempo, *from, *to).abs());
        let way = ways.sum::<f64>() / anchors.pairs().len().max(1) as f64;
        let mut report = move_regions(stage, &regions, Moves::Beginnings, "Align", &|onset| {
            Onset {
                at: onset.at + (anchors.place(onset.at) - onset.at) * strength,
                ..onset
            }
        })?;
        report["with_counterpart"] = json!(anchors.pairs().len());
        report["of"] = json!(played.len());
        report["average_distance_before_ms"] = json!((way * 10.).round() / 10.);
        Ok(report)
    }
}

impl Act for ApplyGroove {
    fn act(self, stage: &mut Stage) -> Result<Value, Problem> {
        let step = step(stage, &self.grid)?;
        let (timing, loudness) = (
            percent("timing", self.timing, 100.0)?,
            percent("velocity", self.velocity, 0.0)?,
        );
        let played = reference_onsets(stage, &self.from)?;
        let bars = stage.bars().clone();
        let groove = Groove::of(&played, &bars, step, self.bars.unwrap_or(1));
        let groove = groove.ok_or_else(|| {
            Problem::new("a groove has 1 to 16 bars, and something must be played there")
        })?;
        let mut report = retime(
            stage,
            &self.regions,
            Moves::Beginnings,
            "Apply Groove",
            &|onset| {
                let (at, strength) = groove.place(&bars, onset.at);
                let strength = strength.unwrap_or(onset.strength);
                Onset {
                    at: onset.at + (at - onset.at) * timing,
                    strength: onset.strength + (strength - onset.strength) * loudness,
                }
            },
        )?;
        // Measure each offset at the bar where it was played, including ramps.
        let tempo = stage.project().tempo();
        let grid = SwingGrid::new(step, SwingGrid::STRAIGHT)
            .ok_or_else(|| Problem::new("choose a grid"))?;
        let mut offsets = vec![Vec::new(); groove.steps().len()];
        for onset in &played {
            let line = grid.nearest(&bars, onset.at);
            let tick = line.round() as Ticks;
            let bar = bars.at(tick);
            let index = (bar.index % self.bars.unwrap_or(1)) * bar.signature.bar_length() / step
                + (tick - bar.start) / step;
            if let Some(list) = offsets.get_mut(index as usize) {
                list.push(milliseconds(tempo, line, onset.at));
            }
        }
        let steps = groove
            .steps()
            .iter()
            .zip(offsets)
            .map(|(step, mut ways)| match step {
                Some(step) => json!([median_ms(&mut ways), (step.strength * 127.0).round()]),
                None => Value::Null,
            });
        // So that the agent can tell what it has found.
        report["groove_late_ms_and_velocity"] = steps.collect();
        Ok(report)
    }
}

impl Act for Humanize {
    fn act(self, stage: &mut Stage) -> Result<Value, Problem> {
        let timing = within("timing_ms", self.timing_ms, 0.0, 0.0, 50.0)?;
        let velocity = within("velocity", self.velocity, 0.0, 0.0, 60.0)?;
        let tempo = stage.project().tempo().clone();
        let frames = timing * moss_model::SAMPLE_RATE / 1000.;
        let seed = self.seed.unwrap_or(0);
        retime(
            stage,
            &self.regions,
            Moves::Beginnings,
            "Humanize",
            &|onset| {
                // From the place itself, so that the notes of a chord stay together and the
                // order in which regions come does not matter.
                let place = seed ^ onset.at.to_bits().rotate_left(17);
                let by = [random(place), random(place ^ 0x9E37_79B9_7F4A_7C15)];
                Onset {
                    at: tempo
                        .tick_at(tempo.frames_at(onset.at) + by[0] * frames)
                        .max(0.0),
                    strength: (onset.strength + by[1] * velocity / 127.0).clamp(1.0 / 127.0, 1.0),
                }
            },
        )
    }
}

/// From -1 to 1.
fn random(seed: u64) -> f64 {
    let mut x = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    (x ^ (x >> 31)) as f64 / u64::MAX as f64 * 2.0 - 1.0
}

fn retime(
    stage: &mut Stage,
    regions: &Regions,
    moves: Moves,
    label: &str,
    to: &dyn Fn(Onset) -> Onset,
) -> Result<Value, Problem> {
    let chosen = stage.regions(regions)?;
    let regions = stage.retimings(&chosen)?;
    move_regions(stage, &regions, moves, label, to)
}

fn move_regions(
    stage: &mut Stage,
    regions: &[moss_model::Retiming],
    moves: Moves,
    label: &str,
    to: &dyn Fn(Onset) -> Onset,
) -> Result<Value, Problem> {
    let mut seen = std::collections::BTreeSet::new();
    let mut shared = Vec::new();
    for r in regions {
        let Some(c) = stage.project().clip(r.clip) else {
            continue;
        };
        let can_share = c.kind == moss_model::TrackKind::Instrument || c.chosen.is_some();
        if (can_share && !seen.insert(c.source)) || c.repeats_until > c.end() {
            shared.push(stage.name_of(crate::names::Thing::Region(r.clip)));
        }
    }
    let done = stage.editor.retime(regions, moves, label, to)?;
    let moved_with: Vec<_> = (done.together.iter())
        .map(|&clip| stage.name_of(crate::names::Thing::Region(clip)))
        .collect();
    Ok(json!({
        "moved_with": moved_with,
        "shared_or_looped":shared,
        "regions": regions.len(),
        "notes_moved": done.notes,
        "hits_moved": done.hits,
        "could_not_move": done.stayed,
    }))
}

fn reference_onsets(stage: &mut Stage, regions: &Regions) -> Result<Vec<Onset>, Problem> {
    let chosen = stage.regions(regions)?;
    let mut all = Vec::new();
    for clip in &chosen.clips {
        let first = match crate::stage::onsets(stage.project(), stage.hits, clip) {
            Ok(first) => first,
            Err(e) if e.is_early => return Err(e),
            Err(e) => {
                stage.leave_out(&chosen, clip, e.text)?;
                continue;
            }
        };
        for (start, end) in clip.passes() {
            let shift = (start - clip.start) as f64;
            all.extend(first.iter().filter_map(|o| {
                let at = o.at + shift;
                (at < end as f64).then_some(Onset { at, ..*o })
            }));
        }
    }
    all.sort_unstable_by(|a, b| a.at.total_cmp(&b.at));
    Ok(all)
}

fn step(stage: &Stage, length: &Length) -> Result<Ticks, Problem> {
    length.read(0, stage.bars())
}

fn swing_grid(stage: &Stage, step: &Length, swing: Option<f64>) -> Result<SwingGrid, Problem> {
    let swing = within("swing", swing, 50.0, 25.0, 75.0)? / 100.0;
    let step = self::step(stage, step)?;
    SwingGrid::new(step, swing).ok_or_else(|| Problem::new("there is no such grid"))
}

fn percent(name: &str, value: Option<f64>, default: f64) -> Result<f64, Problem> {
    Ok(within(name, value, default, 0.0, 100.0)? / 100.0)
}

/// Agents are told of a value that makes no sense, rather than getting another one.
fn within(
    name: &str,
    value: Option<f64>,
    default: f64,
    low: f64,
    high: f64,
) -> Result<f64, Problem> {
    let value = value.unwrap_or(default);
    if (low..=high).contains(&value) {
        Ok(value)
    } else {
        Err(Problem::new(format!(
            "“{name}” must be from {low} to {high}, not {value}"
        )))
    }
}

fn milliseconds(tempo: &moss_model::TempoMap, from: f64, to: f64) -> f64 {
    tempo.frames_between(from.round() as Ticks, to.round() as Ticks) * 1000.
        / moss_model::SAMPLE_RATE
}
fn median_ms(values: &mut [f64]) -> f64 {
    if values.is_empty() {
        return 0.;
    }
    values.sort_unstable_by(f64::total_cmp);
    let mid = (values[(values.len() - 1) / 2] + values[values.len() / 2]) / 2.;
    (mid * 10.).round() / 10.
}
