//! What the Audio Editor draws of a region, in numbers.

use moss_project_model::{Clip, Ticks};
use moss_project_session::{Channel, Session};
use serde_json::{Value, json};

use super::MOST;
use crate::Problem;
use crate::actions::pitch::waiting;
use crate::musical_input::position;

/// The peaks know no shorter part of a file, so a row can tell of what is that close to it.
const FINEST: f64 = 256.0;

/// The lowest and the highest sample of up to [`MOST`] parts of the same length, before gain
/// and fades. A loop repeats its first pass, so only that is told.
pub(super) fn read(
    s: &Session,
    clip: &Clip,
    region: &str,
    (from, to): (Option<Ticks>, Option<Ticks>),
) -> Result<Value, Problem> {
    let p = s.project();
    let at = |tick| position(tick, p.bars());
    let (first, last) = (clip.start, clip.end());
    let from = from.unwrap_or(first).max(first);
    let to = to.unwrap_or(last).min(last);
    if from >= to {
        let (first, last) = (at(first), at(last));
        return Err(Problem::new(format!(
            "Choose from and to inside {region}, which plays from {first} to {last}."
        )));
    }
    let has_flex = p.track(clip.track).is_some_and(|t| t.flex.is_some());
    // A comp has a section for each part of a take, others have one.
    let mut sections = Vec::new();
    let mut is_stereo = false;
    for section in p.sections(clip) {
        let [a, b] = [section.start, section.end].map(|tick| clip.to_timeline(tick));
        let range = a.min(b).max(from)..a.max(b).min(to);
        let recording = p.recording(section.source);
        if range.is_empty() {
            // Keep the region's stereo columns when its peaks are already cached.
            if !is_stereo {
                is_stereo = recording
                    .and_then(|recording| s.peaks(recording.file))
                    .is_some_and(|peaks| peaks.is_stereo());
            }
            continue;
        }
        let recording = recording.ok_or_else(|| {
            Problem::new(format!("{region} is MIDI. Use kind region for its notes."))
        })?;
        let peaks = s.peaks(recording.file).ok_or_else(|| {
            let problem = waiting(s.file_state(recording.file));
            match problem.is_early {
                true => Problem::early("Moss is still reading the recording."),
                false => problem,
            }
        })?;
        is_stereo |= peaks.is_stereo();
        let map = match has_flex {
            true => p.flex(section.source),
            false => Default::default(),
        };
        // Peaks can count frames of another sample rate.
        let rate = peaks.frames() as f64 / recording.frames.max(1) as f64;
        let frame = move |tick: Ticks| {
            let heard_at = clip.frame_of_tick(recording, tick as f64);
            (map.frame_at(heard_at) * rate).max(0.0)
        };
        sections.push((range, peaks, frame));
    }
    let channels = &[Channel::Left, Channel::Right][..if is_stereo { 2 } else { 1 }];

    let frames = p.tempo().frames_at(to as f64) - p.tempo().frames_at(from as f64);
    let count = (frames / FINEST).clamp(1.0, MOST as f64) as Ticks;
    let count = count.min(to - from);
    let edge = |row| from + (to - from) * row / count;
    let rows = (0..count).map(|row| {
        let mut cells = vec![json!(at(edge(row)))];
        for &channel in channels {
            let (mut low, mut high) = (f32::INFINITY, f32::NEG_INFINITY);
            for (range, peaks, frame) in &sections {
                let (a, b) = (edge(row).max(range.start), edge(row + 1).min(range.end));
                if a < b {
                    // Reverse runs from the later frame to the earlier one.
                    let (a, b) = (frame(a), frame(b));
                    let frames = a.min(b) as usize..a.max(b).ceil() as usize;
                    let found = peaks.range_of(channel, 0, frames);
                    (low, high) = (low.min(found.0), high.max(found.1));
                }
            }
            // A take folder can have nothing to play there.
            let told = |value: f32| if value.is_finite() { value } else { 0.0 };
            let rounded = |value: f32| (f64::from(told(value)) * 1e3).round() / 1e3;
            cells.extend([low, high].map(|value| json!(rounded(value))));
        }
        Value::Array(cells)
    });
    let columns: &[&str] = match is_stereo {
        true => &["at", "left_low", "left_high", "right_low", "right_high"],
        false => &["at", "low", "high"],
    };
    Ok(json!({
        "region": region,
        "stereo": is_stereo,
        "columns": columns,
        "rows": rows.collect::<Vec<_>>(),
    }))
}
