//! When things begin: the same for notes and for hits in recordings.

use moss_project_model::{Anchors, Groove, Moves, Onset, SwingGrid, Ticks};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};

use super::events::{Choose, Linked, no_match};
use super::{Act, Action, action};
use crate::Problem;
use crate::action_context::{ActionContext, Chosen, Regions};
use crate::musical_input::Length;
use crate::short_ids::Thing;
use moss_project_model::{ClipId, FlexMap, FlexMode, TrackId};
use std::collections::{BTreeMap, BTreeSet};

const GROUP: &str = "Timing";
const PERCENT: (f64, f64) = (0., 100.);
const SWING: (f64, f64) = (25., 75.);
const Q_SWING: (f64, f64) = (1., 99.);
const Q_RANGE: i64 = 960;
const MAX_MS: f64 = 50.;
const MAX_VELOCITY: f64 = 60.;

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
    /// Match MIDI notes or recording hits (read flex). Controllers stay in place.
    choose: Option<Choose>,
    /// The smallest step, such as "1/16".
    grid: Length,
    /// Where the second of every two steps lies, in percent from 1 to 99. 50 is straight
    /// and the default, 67 is a triplet feel.
    #[schemars(range(min = Q_SWING.0, max = Q_SWING.1))]
    swing: Option<f64>,
    /// How far everything moves towards the grid, in percent. The default is 100.
    #[schemars(range(min = PERCENT.0, max = PERCENT.1))]
    strength: Option<f64>,
    /// Q-Range in displayed ticks (-960 to 960). Positive includes nearby notes, negative excludes them. Zero includes all.
    #[schemars(range(min = -Q_RANGE, max = Q_RANGE))]
    range: Option<i64>,
    /// Move only attacks at least this many milliseconds off the swung grid, before strength.
    #[schemars(range(min = 0.))]
    min_ms: Option<f64>,
}

/// Make straight music swing without putting it on a grid: time itself is bent, so that
/// what was a little early or late stays so. Notes, their ends, pedals, pitch bends and
/// hits in recordings all move. Use the same regions and amounts again with "now" to
/// change the swing later or to take it back.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Swing {
    regions: Regions,
    /// Match MIDI notes or recording hits (read flex). Controllers stay in place.
    choose: Option<Choose>,
    /// The notes that swing in pairs: "1/8" for jazz and blues, "1/16" for funk and house.
    grid: Length,
    /// Where the second of every two steps will lie, in percent from 25 to 75. 50 is
    /// straight, 55 to 62 is light, 67 is a triplet feel.
    #[schemars(range(min = SWING.0, max = SWING.1))]
    amount: f64,
    /// Current swing, 25 to 75 percent. Defaults to 50 (straight).
    #[schemars(range(min = SWING.0, max = SWING.1))]
    now: Option<f64>,
}

/// Bring what is played in some regions to the beginnings in others, for example the bass
/// to the kick drum. Only what is near enough to a counterpart goes there; what lies
/// between two of those moves in proportion. Beyond the matches, interpolate
/// to the fixed edges of each region. Use make_independent for aliases of the reference.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Align {
    /// What moves.
    regions: Regions,
    choose: Option<Choose>,
    /// What it is brought to. These regions stay still even when included in regions.
    to: Regions,
    /// The furthest way that a beginning may go, such as "50 ms". The default is "1/32".
    within: Option<Length>,
    /// In percent. The default is 100.
    #[schemars(range(min = PERCENT.0, max = PERCENT.1))]
    strength: Option<f64>,
}

/// Give some regions the groove of others: how early or late, and for notes how loud, it
/// is at every step of the bar.
/// As in quantize, each beginning goes to the nearest step first, so choose a grid as fine as the notes.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct ApplyGroove {
    /// Where the groove is read.
    from: Regions,
    regions: Regions,
    choose: Option<Choose>,
    /// The step, such as "1/16".
    grid: Length,
    /// How many bars the groove has until it repeats, 1 to 16. The default is 1.
    #[schemars(range(min = 1, max = moss_project_model::Groove::MAX_BARS))]
    bars: Option<i64>,
    /// How much of its timing, in percent. The default is 100.
    #[schemars(range(min = PERCENT.0, max = PERCENT.1))]
    timing: Option<f64>,
    /// How much of its loudness notes take, in percent. The default is 0.
    #[schemars(range(min = PERCENT.0, max = PERCENT.1))]
    velocity: Option<f64>,
}

/// Move beginnings and change velocities a little at random. The same request with the
/// same seed gives the same result. Give a positive timing_ms or velocity.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Humanize {
    regions: Regions,
    /// Match MIDI notes or recording hits (read flex). Controllers stay in place.
    choose: Option<Choose>,
    /// The furthest way that a beginning goes in either direction, up to 50 milliseconds.
    #[schemars(range(min = 0., max = MAX_MS))]
    timing_ms: Option<f64>,
    /// The largest change of velocity in either direction, up to 60.
    #[schemars(range(min = 0., max = MAX_VELOCITY))]
    velocity: Option<f64>,
    seed: Option<u64>,
}

impl Act for Quantize {
    fn act(self, stage: &mut ActionContext) -> Result<Value, Problem> {
        let step = step(stage, &self.grid)?;
        let range = self.range.unwrap_or(0);
        if !(-Q_RANGE..=Q_RANGE).contains(&range) {
            return Err(Problem::new("Choose Q-Range between -960 and 960 ticks."));
        }
        let options = moss_project_model::QuantizeOptions {
            swing: within("swing", self.swing, 50., Q_SWING.0, Q_SWING.1)? / 100.,
            strength: percent("strength", self.strength, 100.)?,
            range: range * moss_project_model::TICKS_PER_SHOWN_TICK,
        };
        let grid = meter_grid(&self.grid, options.grid(step)?)?;
        let bars = stage.bars().clone();
        let chosen = stage.regions(&self.regions)?;
        let regions = stage.retimings(&chosen)?;
        if self.choose.is_some() || self.min_ms.is_some() {
            let min = self.min_ms.unwrap_or_default();
            if min < 0. {
                return Err(Problem::new("Choose a non-negative min_ms."));
            }
            let tempo = stage.project().tempo().clone();
            return move_regions(
                stage,
                &regions,
                Some(self.choose.unwrap_or_default()),
                Moves::Beginnings,
                "Quantize",
                &|_, onset| {
                    let line = grid.nearest(&bars, onset.at);
                    if (tempo.frames_at(onset.at) - tempo.frames_at(line)).abs()
                        < min * moss_project_model::SAMPLE_RATE / 1000.
                    {
                        onset
                    } else {
                        Onset {
                            at: options.place(grid, &bars, onset.at),
                            ..onset
                        }
                    }
                },
            );
        }
        let (audio, midi): (Vec<_>, Vec<_>) = regions.into_iter().partition(|r| r.mode.is_some());
        let mut report = move_regions(
            stage,
            &midi,
            self.choose,
            Moves::Beginnings,
            "Quantize",
            &|_, onset| Onset {
                at: options.place(grid, &bars, onset.at),
                ..onset
            },
        )?;
        let flex = FlexChanges::new(stage, audio.iter().map(|r| r.clip));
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
                    match editor.quantize_recording_on(
                        region.clip,
                        &region.transients,
                        grid,
                        mode,
                        options,
                    ) {
                        Ok(done) => {
                            hits += done.hits;
                            stayed += done.stayed;
                            count += 1;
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
        flex.report(stage, &mut report);
        Ok(report)
    }
}

impl Act for Swing {
    fn act(self, stage: &mut ActionContext) -> Result<Value, Problem> {
        let now = swing_grid(stage, &self.grid, "now", self.now)?;
        let grid = swing_grid(stage, &self.grid, "amount", Some(self.amount))?;
        let bars = stage.bars().clone();
        retime(
            stage,
            &self.regions,
            self.choose,
            Moves::Time,
            "Swing",
            &|_, onset| Onset {
                at: grid.bend_from(&now, &bars, onset.at),
                ..onset
            },
        )
    }
}

impl Act for Align {
    fn act(self, stage: &mut ActionContext) -> Result<Value, Problem> {
        let within = self.within.unwrap_or_else(|| Length("1/32".into()));
        within.read(0, stage.project())?;
        let strength = percent("strength", self.strength, 100.0)?;
        let references = stage.regions(&self.to)?;
        let reference: Vec<f64> = reference_onsets(stage, &references)?
            .iter()
            .map(|o| o.at)
            .collect();
        // Only regions that can actually move should influence the anchors.
        let mut chosen = stage.regions(&self.regions)?;
        // A reference in "all" is already aligned. A distinct alias would
        // write into the reference, even if only the alias was selected.
        let fixed: BTreeSet<_> = references.clips.iter().map(|c| c.id).collect();
        chosen.clips.retain(|c| !fixed.contains(&c.id));
        let mut regions = stage.retimings(&chosen)?;
        let eligible = regions.len();
        for c in &chosen.clips {
            if !regions.iter().any(|r| r.clip == c.id) {
                continue;
            }
            let partners = stage.partners(c.id)?;
            if let Some(reference) = references.clips.iter().find(|other| {
                let p = stage.project();
                let reactivates = other.kind == moss_project_model::TrackKind::Audio
                    && p.track(other.track).is_some_and(|t| t.flex.is_none())
                    && p.flex(other.source)
                        .points()
                        .iter()
                        .any(|point| point.frame != point.heard_at)
                    && (c.track == other.track
                        || partners
                            .iter()
                            .any(|&id| p.clip(id).is_some_and(|mic| mic.track == other.track)));
                reactivates
                    || partners.contains(&other.id)
                    || ((c.kind == moss_project_model::TrackKind::Instrument || c.chosen.is_some())
                        && other.source == c.source)
            }) {
                let name = stage.name_of(Thing::Region(reference.id));
                let advice = if c.kind == moss_project_model::TrackKind::Instrument {
                    "Use make_independent on the target first."
                } else {
                    "Choose a different, independent reference."
                };
                stage.leave_out(
                    &chosen,
                    c,
                    format!("Align would move the reference {name}. {advice}"),
                )?;
                regions.retain(|r| r.clip != c.id);
            }
        }
        if eligible > 0 && regions.is_empty() {
            return Err(no_match(stage, &[], None));
        }
        let mut played = Vec::new();
        for region in &regions {
            let Some(clip) = stage.project().clip(region.clip).cloned() else {
                continue;
            };
            if let Some(q) = &self.choose {
                // An excluded hit must not take the match from the selected one.
                if region.mode.is_some() {
                    played.extend(
                        pick_hits(stage, q, &clip, region, regions.len())?
                            .into_iter()
                            .map(|(_, at)| at),
                    );
                } else {
                    played.extend(
                        q.pick(stage, &clip, regions.len())?
                            .iter()
                            .map(|n| clip.to_timeline(n.start) as f64),
                    );
                }
            } else {
                let hits: Vec<_> = region.transients.iter().map(|&frame| (frame, 1.)).collect();
                let onsets = stage.project().audible_onsets(&clip, &hits);
                played.extend(onsets.iter().map(|o| o.at));
            }
        }
        played.sort_unstable_by(f64::total_cmp);
        let project = stage.project();
        let anchors = Anchors::toward(&played, &reference, |at| {
            within.read(at.round() as Ticks, project).unwrap_or(0) as f64
        });
        let tempo = project.tempo();
        let ways = anchors
            .pairs()
            .iter()
            .map(|(from, to)| milliseconds(tempo, *from, *to).abs());
        let way = ways.sum::<f64>() / anchors.pairs().len().max(1) as f64;
        let mut report = move_regions(
            stage,
            &regions,
            self.choose,
            Moves::Beginnings,
            "Align",
            &|clip, onset| Onset {
                at: onset.at
                    + (anchors.place_in(onset.at, clip.start as f64, clip.end() as f64) - onset.at)
                        * strength,
                ..onset
            },
        )?;
        report["with_counterpart"] = json!(anchors.pairs().len());
        report["of"] = json!(played.len());
        report["average_distance_before_ms"] = json!((way * 10.).round() / 10.);
        Ok(report)
    }
}

impl Act for ApplyGroove {
    fn act(self, stage: &mut ActionContext) -> Result<Value, Problem> {
        let step = step(stage, &self.grid)?;
        let (timing, loudness) = (
            percent("timing", self.timing, 100.0)?,
            percent("velocity", self.velocity, 0.0)?,
        );
        let references = stage.regions(&self.from)?;
        let played = reference_onsets(stage, &references)?;
        let bars = stage.bars().clone();
        let grid = meter_grid(
            &self.grid,
            SwingGrid::new(step, SwingGrid::STRAIGHT)
                .ok_or_else(|| Problem::new("choose a grid"))?,
        )?;
        let groove = Groove::on_grid(&played, &bars, grid, self.bars.unwrap_or(1));
        let groove = groove.ok_or_else(|| {
            Problem::new("a groove has 1 to 16 bars, and something must be played there")
        })?;
        let mut report = retime(
            stage,
            &self.regions,
            self.choose,
            Moves::Beginnings,
            "Apply Groove",
            &|_, onset| {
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
        let mut offsets = vec![Vec::new(); groove.steps().len()];
        for onset in &played {
            let line = grid.nearest(&bars, onset.at);
            if let Some(list) = offsets.get_mut(groove.index(&bars, line)) {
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
    fn act(self, stage: &mut ActionContext) -> Result<Value, Problem> {
        let timing = within("timing_ms", self.timing_ms, 0.0, 0.0, MAX_MS)?;
        let velocity = within("velocity", self.velocity, 0.0, 0.0, MAX_VELOCITY)?;
        if timing == 0. && velocity == 0. {
            return Err(Problem::new(
                "Give a positive timing_ms (up to 50) or velocity (up to 60).",
            ));
        }
        let tempo = stage.project().tempo().clone();
        let frames = timing * moss_project_model::SAMPLE_RATE / 1000.;
        let seed = self.seed.unwrap_or(0);
        retime(
            stage,
            &self.regions,
            self.choose,
            Moves::Inside,
            "Humanize",
            &|_, onset| {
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
    stage: &mut ActionContext,
    regions: &Regions,
    choose: Option<Choose>,
    moves: Moves,
    label: &str,
    to: &dyn Fn(&moss_project_model::Clip, Onset) -> Onset,
) -> Result<Value, Problem> {
    let chosen = stage.regions(regions)?;
    let regions = stage.retimings(&chosen)?;
    move_regions(stage, &regions, choose, moves, label, to)
}

fn pick_hits(
    stage: &mut ActionContext,
    q: &Choose,
    c: &moss_project_model::Clip,
    r: &moss_project_model::Retiming,
    count: usize,
) -> Result<Vec<(i64, f64)>, Problem> {
    let matches = q.matching(stage, c, count, crate::list_numbers::List::Hit)?;
    let p = stage.project();
    let rec = p
        .recording(c.source)
        .ok_or_else(|| Problem::new("Choose a recording."))?;
    let frames = super::flex_markers::hits(p, c, r.transients.iter().copied());
    let map = p.flex(c.source);
    Ok(frames
        .into_iter()
        .enumerate()
        .filter_map(|(i, frame)| {
            let heard = map.heard_at(frame as f64);
            let shown = c.tick_of_frame(rec, heard.round()).round() as Ticks;
            if !matches(i, shown) {
                return None;
            }
            if markers_rest(p, c) {
                // The attack is heard where it was recorded.
                let near = |t: &&i64| t.abs_diff(frame) <= moss_project_model::SAME_HIT as u64;
                let attacks = r.transients.iter().filter(near);
                let frame = *attacks.min_by_key(|t| t.abs_diff(frame))?;
                return Some((frame, c.tick_of_frame(rec, frame as f64)));
            }
            Some((frame, c.tick_of_frame(rec, heard)))
        })
        .collect())
}

/// With Flex off, a recording keeps its markers and plays as if it had none.
fn markers_rest(p: &moss_project_model::Project, c: &moss_project_model::Clip) -> bool {
    p.track(c.track).is_some_and(|t| t.flex.is_none())
}

/// What only the other microphones of a pass hear must also stay, unless it is chosen
/// there. What is near a hit of this one is the same hit and moves along.
fn add_partners(
    stage: &mut ActionContext,
    r: &mut moss_project_model::Retiming,
    chosen: &mut BTreeSet<(ClipId, i64)>,
) -> Result<(), Problem> {
    let Some(c) = stage.project().clip(r.clip).cloned() else {
        return Ok(());
    };
    let p = stage.project();
    let own = match markers_rest(p, &c) {
        true => r.transients.clone(),
        false => super::flex_markers::hits(p, &c, r.transients.iter().copied()),
    };
    let mut all: BTreeSet<_> = own.into_iter().collect();
    for id in stage.partners(c.id)? {
        let Some(mic) = stage.project().clip(id) else {
            continue;
        };
        for (frame, _) in stage.transients(mic)? {
            let near = frame - moss_project_model::SAME_HIT..=frame + moss_project_model::SAME_HIT;
            if all.range(near).next().is_some() {
                continue;
            }
            all.insert(frame);
            r.transients.push(frame);
            if chosen.contains(&(id, frame)) {
                chosen.insert((c.id, frame));
            }
        }
    }
    r.transients.sort_unstable();
    Ok(())
}

fn move_regions(
    stage: &mut ActionContext,
    regions: &[moss_project_model::Retiming],
    choose: Option<Choose>,
    moves: Moves,
    label: &str,
    to: &dyn Fn(&moss_project_model::Clip, Onset) -> Onset,
) -> Result<Value, Problem> {
    let mut without_match = Vec::new();
    let mut selected = choose.as_ref().map(|_| BTreeSet::new());
    let mut selected_hits = BTreeSet::new();
    let mut seen = BTreeSet::new();
    let mut shared = Vec::new();
    for r in regions {
        let Some(c) = &stage.project().clip(r.clip).cloned() else {
            continue;
        };
        if let (Some(q), Some(selected)) = (&choose, &mut selected) {
            let count = if r.mode.is_some() {
                let hits = pick_hits(stage, q, c, r, regions.len())?;
                selected_hits.extend(hits.iter().map(|&(frame, _)| (c.id, frame)));
                hits.len()
            } else {
                let picked = q.pick(stage, c, regions.len())?;
                let count = picked.len();
                selected.extend(picked.into_iter().map(|n| (c.id, n.id)));
                count
            };
            if count == 0 {
                without_match.push(c.id);
                continue;
            }
        }
        let can_share = c.kind == moss_project_model::TrackKind::Instrument || c.chosen.is_some();
        if (can_share && !seen.insert(c.source)) || c.repeats_until > c.end() {
            shared.push(stage.name_of(crate::short_ids::Thing::Region(r.clip)));
        }
    }
    if selected_hits.is_empty() && selected.as_ref().is_some_and(BTreeSet::is_empty) {
        return Err(no_match(stage, &without_match, choose.as_ref()));
    }
    let before = Linked::new(
        stage,
        regions
            .iter()
            .map(|r| r.clip)
            .filter(|id| !without_match.contains(id)),
    );
    let flex = FlexChanges::new(
        stage,
        regions.iter().filter(|r| r.mode.is_some()).map(|r| r.clip),
    );
    let mut regions = regions.to_vec();
    if choose.is_some() {
        for r in regions.iter_mut().filter(|r| r.mode.is_some()) {
            add_partners(stage, r, &mut selected_hits)?;
        }
    }
    let (done, controllers) = stage.editor.retime_with(
        &regions,
        moves,
        label,
        selected.as_ref(),
        choose.as_ref().map(|_| &selected_hits),
        to,
    )?;
    let mut answer = json!({
        "controllers_moved":controllers,
        "shared_or_looped":shared,
        "regions": regions.len(),
        "notes_moved": done.notes,
        "hits_moved": done.hits,
        "could_not_move": done.stayed,
    });
    if !without_match.is_empty() {
        answer["without_match"] = json!(stage.region_names(&without_match));
    }
    before.report(stage, &mut answer);
    flex.report(stage, &mut answer);
    Ok(answer)
}

/// The switches belong to tracks and regions, while a Flex map belongs
/// to a source. A recording may acquire its own source during the edit.
pub(super) struct FlexChanges {
    modes: BTreeMap<TrackId, Option<FlexMode>>,
    fixed: BTreeSet<ClipId>,
    partners: BTreeMap<ClipId, Vec<FlexMap>>,
    looped: BTreeSet<ClipId>,
}

impl FlexChanges {
    fn maps(p: &moss_project_model::Project, c: &moss_project_model::Clip) -> Vec<FlexMap> {
        match p.takes_of(c) {
            Some(f) => f.takes.iter().map(|t| p.flex(t.source)).collect(),
            None => vec![p.flex(c.source)],
        }
    }

    pub(super) fn pitch(s: &mut ActionContext, c: &moss_project_model::Clip) -> Self {
        let mut before = Self::new(s, [c.id]);
        if c.chosen.is_some() {
            // A partner playing a comp can receive markers in an unchosen take.
            let p = s.project();
            for track in p.linked_tracks(c.track, moss_project_model::Field::GROUP_QUANTIZE_LOCKED)
            {
                for other in p.clips_on(track).filter(|v| v.id != c.id) {
                    before.partners.insert(other.id, Self::maps(p, other));
                }
            }
        }
        before
    }

    pub(super) fn new(s: &mut ActionContext, ids: impl IntoIterator<Item = ClipId>) -> Self {
        let selected: BTreeSet<_> = ids.into_iter().collect();
        let mut targets = selected.clone();
        for &id in &selected {
            // A pass that cannot move together is refused where it is edited.
            targets.extend(s.partners(id).unwrap_or_default());
        }
        let p = s.project();
        let mut modes = BTreeMap::new();
        let mut fixed = BTreeSet::new();
        let mut partners = BTreeMap::new();
        let mut looped = BTreeSet::new();
        for id in targets {
            let Some(c) = p.clip(id) else { continue };
            // Locked tracks have one mode, also those that have no region here.
            for id in p.linked_tracks(c.track, moss_project_model::Field::GROUP_QUANTIZE_LOCKED) {
                if let Some(track) = p.track(id) {
                    modes.insert(id, track.flex);
                }
            }
            if !c.follow_tempo {
                fixed.insert(id);
            }
            if !selected.contains(&id) {
                partners.insert(id, Self::maps(p, c));
            }
            if c.repeats_until > c.end() {
                looped.insert(id);
            }
        }
        Self {
            modes,
            fixed,
            partners,
            looped,
        }
    }

    pub(super) fn report(self, s: &mut ActionContext, answer: &mut Value) {
        let p = s.project();
        let (mut enabled, mut sliced) = (Vec::new(), Vec::new());
        for (id, old) in self.modes {
            match (old, p.track(id).and_then(|t| t.flex)) {
                (None, Some(_)) => enabled.push(id),
                (Some(old), Some(FlexMode::Slicing)) if old != FlexMode::Slicing => sliced.push(id),
                _ => {}
            }
        }
        let follow: Vec<_> = self
            .fixed
            .into_iter()
            .filter(|&id| p.clip(id).is_some_and(|c| c.follow_tempo))
            .collect();
        let moved: Vec<_> = self
            .partners
            .into_iter()
            .filter_map(|(id, old)| {
                let c = p.clip(id)?;
                (Self::maps(p, c) != old).then_some(id)
            })
            .collect();
        answer["moved_with"] = json!(s.region_names(&moved));
        if !enabled.is_empty() {
            answer["flex_enabled"] = json!(s.track_names(&enabled));
        }
        if !sliced.is_empty() {
            answer["switched_to_slicing"] = json!(s.track_names(&sliced));
        }
        if !follow.is_empty() {
            answer["follow_tempo_enabled"] = json!(s.region_names(&follow));
        }
        if let Some(shared) = answer
            .get_mut("shared_or_looped")
            .and_then(Value::as_array_mut)
        {
            for id in self.looped {
                let name = json!(s.name_of(Thing::Region(id)));
                if !shared.contains(&name) {
                    shared.push(name);
                }
            }
        }
    }
}

fn reference_onsets(stage: &mut ActionContext, chosen: &Chosen) -> Result<Vec<Onset>, Problem> {
    let mut all = Vec::new();
    for clip in &chosen.clips {
        let first = match crate::action_context::onsets(stage.project(), stage.hits, clip) {
            Ok(first) => first,
            Err(e) if e.is_early => return Err(e),
            Err(e) => {
                stage.leave_out(chosen, clip, e.text)?;
                continue;
            }
        };
        // Playback strikes a note again that a trim has cut, and does so in every
        // pass. Over a split it rings on.
        let cut: Vec<_> = (stage.project().notes_held_into(clip).iter())
            .map(|n| f64::from(n.velocity) / 127.)
            .collect();
        let rings_on = stage.project().clips_on(clip.track).any(|left| {
            (left.source, left.sound_from, left.muted) == (clip.source, clip.sound_from, clip.muted)
                && left.midi_origin() == clip.midi_origin()
                && left.start < clip.start
                && clip.start <= left.end()
        });
        for (start, end) in clip.passes() {
            all.extend(first.iter().filter_map(|o| {
                let at = clip.onset_in_pass(start, o.at);
                (at < end as f64).then_some(Onset { at, ..*o })
            }));
            if start != clip.start || !rings_on {
                let at = start as f64;
                all.extend(cut.iter().map(|&strength| Onset { at, strength }));
            }
        }
    }
    all.sort_unstable_by(|a, b| a.at.total_cmp(&b.at));
    Ok(all)
}

fn step(stage: &ActionContext, length: &Length) -> Result<Ticks, Problem> {
    if length.is_time() {
        return Err(Problem::new(format!(
            "“{}” is no grid. Write a note value such as “1/16”",
            length.0
        )));
    }
    length.read(0, stage.project())
}

fn swing_grid(
    stage: &ActionContext,
    step: &Length,
    field: &str,
    swing: Option<f64>,
) -> Result<SwingGrid, Problem> {
    let swing = within(field, swing, 50.0, SWING.0, SWING.1)? / 100.0;
    let grid = SwingGrid::new(self::step(stage, step)?, swing)
        .ok_or_else(|| Problem::new("there is no such grid"))?;
    meter_grid(step, grid)
}

fn meter_grid(length: &Length, grid: SwingGrid) -> Result<SwingGrid, Problem> {
    let Some(count) = length.0.trim().trim_end_matches('s').strip_suffix("beat") else {
        return Ok(grid);
    };
    count
        .trim()
        .parse()
        .ok()
        .and_then(|n| grid.in_beats(n))
        .ok_or_else(|| Problem::new("Give a positive number of beats."))
}

fn percent(name: &str, value: Option<f64>, default: f64) -> Result<f64, Problem> {
    Ok(within(name, value, default, PERCENT.0, PERCENT.1)? / 100.0)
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

fn milliseconds(tempo: &moss_project_model::TempoMap, from: f64, to: f64) -> f64 {
    tempo.frames_between(from.round() as Ticks, to.round() as Ticks) * 1000.
        / moss_project_model::SAMPLE_RATE
}
fn median_ms(values: &mut [f64]) -> f64 {
    if values.is_empty() {
        return 0.;
    }
    values.sort_unstable_by(f64::total_cmp);
    let mid = (values[(values.len() - 1) / 2] + values[values.len() / 2]) / 2.;
    (mid * 10.).round() / 10.
}
