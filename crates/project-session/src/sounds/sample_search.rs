//! Finds a loop in a sample, and the keys of several by their pitch. A thread listens to them,
//! and then the zones change in one step.

use std::ops::Range;
use std::sync::Arc;

use moss_project_model::{SlotId, Zone, ZoneId};
use moss_time_stretch::steady_pitch;

use super::background_task::Task;
use super::dropped_sample::tune;
use crate::sampler::room_for_fade;
use crate::{AgentEdit, SAMPLE_RATE, Session, SessionError};

/// Whoever wants to know asks [`SampleSearch::poll`] until there is an answer.
pub struct SampleSearch {
    task: Task<Found>,
    by: Option<AgentEdit>,
}

/// Each with the zone as it was then.
enum Found {
    Loop(ZoneId, Zone, Loop),
    Pitches(Vec<(ZoneId, Zone, Option<f64>)>),
}

impl Session {
    /// Gives a sample the longest loop that is hard to hear, in its steady part.
    pub fn find_loop(
        &self,
        id: ZoneId,
        by: Option<AgentEdit>,
    ) -> Result<SampleSearch, SessionError> {
        let zone = self.project().sound(id).ok_or_else(gone)?.zone;
        let samples = self.loaded(&zone)?;
        let task = Task::start(move |_| {
            let part = zone.start as usize..zone.end as usize;
            let found = find_loop(&samples, part).ok_or_else(|| {
                SessionError::say(
                    "This sample has no steady part for a loop. Set one by hand, or play it as One Shot.",
                )
            })?;
            Ok(Found::Loop(id, zone, found))
        });
        Ok(SampleSearch { task, by })
    }

    /// Puts each sample that has a pitch on the key of that pitch. It plays as far as the
    /// middle between two of them. The others keep their keys.
    pub fn map_by_pitch(
        &self,
        slot: SlotId,
        by: Option<AgentEdit>,
    ) -> Result<SampleSearch, SessionError> {
        let zones = self.project().zones(slot);
        let samples = zones.map(|(id, zone)| Ok((id, *zone, self.loaded(zone)?)));
        let samples = samples.collect::<Result<Vec<_>, SessionError>>()?;
        let task = Task::start(move |signals| {
            let count = samples.len() as f32;
            let of = |(i, (id, zone, samples)): (usize, (ZoneId, Zone, Arc<[f32]>))| {
                let part = &samples[2 * zone.start as usize..2 * zone.end as usize];
                let pitch = steady_pitch(part, |p| signals.report((i as f32 + p) / count));
                (id, zone, pitch)
            };
            Ok(Found::Pitches(
                samples.into_iter().enumerate().map(of).collect(),
            ))
        });
        Ok(SampleSearch { task, by })
    }

    fn loaded(&self, zone: &Zone) -> Result<Arc<[f32]>, SessionError> {
        let samples = self.frames(zone.file);
        let samples = samples.filter(|samples| samples.len() as u64 >= 2 * zone.end);
        samples.ok_or_else(|| SessionError::say("Wait until the samples have loaded."))
    }
}

fn gone() -> SessionError {
    SessionError::say("Choose a sample that is still in the project.")
}

impl SampleSearch {
    pub fn progress(&self) -> f32 {
        self.task.progress()
    }

    /// Changes the zones when it is done. Do not ask again afterwards.
    pub fn poll(&self, session: &mut Session) -> Option<Result<(), SessionError>> {
        let found = self.task.poll()?;
        Some(found.and_then(|found| self.put(session, found)))
    }

    fn put(&self, session: &mut Session, found: Found) -> Result<(), SessionError> {
        let project = session.project();
        // What somebody has changed meanwhile, this did not hear.
        let is_as_heard = |id, heard: &Zone| {
            let now = project.zone(id).map(|(_, zone)| *zone);
            now.is_some_and(|now| {
                (now.file, now.start, now.end) == (heard.file, heard.start, heard.end)
            })
        };
        let (label, zones, looped) = match found {
            Found::Loop(id, heard, found) => {
                if !is_as_heard(id, &heard) {
                    return Err(gone());
                }
                let zone = Zone {
                    sustain: Some((found.start, found.end)),
                    crossfade: found.fade,
                    ..*project.zone(id).ok_or_else(gone)?.1
                };
                ("Find Loop", vec![(id, zone)], Some(id))
            }
            Found::Pitches(all) => {
                let mut zones: Vec<_> = (all.into_iter())
                    .filter(|(id, heard, _)| is_as_heard(*id, heard))
                    .filter_map(|(id, _, cents)| {
                        let mut zone = *project.zone(id)?.1;
                        tune(&mut zone, cents?);
                        Some((id, zone))
                    })
                    .collect();
                if zones.is_empty() {
                    return Err(SessionError::say(
                        "None of these samples stays on one pitch. Map them by hand.",
                    ));
                }
                let roots: Vec<_> = zones.iter().map(|(_, zone)| zone.root).collect();
                for (_, zone) in &mut zones {
                    zone.keys = keys_of(zone.root, &roots);
                }
                ("Map by Pitch", zones, None)
            }
        };
        let editor = &mut session.core.editor;
        crate::session::job_edit(editor, self.by.as_ref(), label, |e| {
            for (id, zone) in zones {
                e.change_zone(id, zone)?;
            }
            match looped {
                // Its fade was heard around a loop of its whole length.
                Some(id) if e.project().sound(id).is_some_and(|it| it.release.is_none()) => {
                    e.set_loop_release(id, true)
                }
                _ => Ok(()),
            }
        })?;
        Ok(())
    }
}

/// From the middle between a root and the one below it to the middle above it.
fn keys_of(root: u8, roots: &[u8]) -> (u8, u8) {
    let middle = |a: u8, b: u8| ((u16::from(a) + u16::from(b)) / 2) as u8;
    let below = roots.iter().copied().filter(|other| *other < root).max();
    let above = roots.iter().copied().filter(|other| *other > root).min();
    (
        below.map_or(0, |below| middle(below, root) + 1),
        above.map_or(127, |above| middle(root, above)),
    )
}

/// In frames of the file.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Loop {
    start: u64,
    end: u64,
    fade: u64,
}

/// The loudness of 20 ms is one step of a curve.
const STEP: usize = 960;

/// In interleaved stereo, within these frames.
fn find_loop(samples: &[f32], part: Range<usize>) -> Option<Loop> {
    /// How many pairs of a start and an end it tries, and with how many it goes on.
    const ENDS: usize = 4;
    const LENGTHS: usize = 50;
    const BEST: usize = 10;
    let steady = steady_part(samples, part)?;
    let first = &samples[2 * steady.start..2 * steady.end.min(steady.start + 2 * 48000)];
    let cents = steady_pitch(first, |_| true);
    let period = cents.map(|cents| SAMPLE_RATE / (440. * ((cents - 6900.) / 1200.).exp2()));
    // A chord has no period, but it is alike more often than not.
    let (reach, shortest) = period.map_or((240., 24000.), |period| (period * 0.5, 3000.));
    let half = (2. * reach).max(240.) as usize;
    let (low, high) = (steady.start + half, steady.end.checked_sub(half)?);
    let most = high
        .checked_sub(low)
        .filter(|most| *most as f64 >= shortest)?;
    let score = |start: usize, end: usize, stride: usize| {
        let (alike, louder) = compare(samples, start, end, half, stride);
        let shorter = 1. - (end - start) as f64 / most as f64;
        (alike - 0.05 * louder - 0.1 * shorter, alike)
    };
    let mut found = Vec::new();
    for i in 0..ENDS {
        let end = high - (i as f64 * reach / 2.) as usize;
        for j in 0..LENGTHS {
            let most = (end.saturating_sub(low)) as f64;
            let length = most - (most - shortest) * j as f64 / (LENGTHS - 1) as f64;
            let length = period.map_or(length, |it| (length / it).floor() * it);
            if length >= shortest {
                let start = end - length.round() as usize;
                found.push((score(start, end, 4).0, start, end));
            }
        }
    }
    found.sort_by(|a, b| b.0.total_cmp(&a.0));
    found.dedup();
    found.truncate(BEST);
    let near = |start: usize, reach: usize, step: usize| {
        let starts = (start.saturating_sub(reach)..=start + reach).step_by(step);
        starts.filter(move |start| *start >= low)
    };
    let refined = found.into_iter().filter_map(|(_, start, end)| {
        let best = |starts: &mut dyn Iterator<Item = usize>, stride| {
            let starts = starts.filter(|start| (start + 2000) < end);
            let scored = starts.map(|start| (score(start, end, stride), start));
            scored.max_by(|a, b| a.0.0.total_cmp(&b.0.0))
        };
        let (_, start) = best(&mut near(start, reach as usize, 4), 4)?;
        let ((score, alike), start) = best(&mut near(start, 4, 1), 1)?;
        Some((score, alike, start as u64, end as u64))
    });
    let (_, alike, start, end) = refined.max_by(|a, b| a.0.total_cmp(&b.0))?;
    let length = end - start;
    let fade = if alike < 0.95 {
        length / 2
    } else {
        (length / 4).min(2400)
    };
    let fade = fade.min(room_for_fade(samples.len() as u64 / 2, (start, end)));
    Some(Loop { start, end, fade })
}

/// After the loudest moment, the longest part that falls less than 12 dB and in a straight way.
/// None for a hit.
fn steady_part(samples: &[f32], part: Range<usize>) -> Option<Range<usize>> {
    /// 10 s are enough for a loop.
    const MOST: usize = 500;
    let steps = samples[2 * part.start..2 * part.end].chunks_exact(2 * STEP);
    let levels: Vec<f64> = steps
        .map(|step| {
            let power = step.iter().map(|x| f64::from(*x).powi(2)).sum::<f64>();
            10. * (power / step.len() as f64 + 1e-12).log10()
        })
        .collect();
    let loudest = (0..levels.len()).max_by(|a, b| levels[*a].total_cmp(&levels[*b]))?;
    if levels[loudest] < -90. {
        return None;
    }
    let mut best = 0..0;
    // The attack may take a while longer.
    for first in loudest..(loudest + 10).min(levels.len()) {
        let [mut n, mut x, mut y, mut xx, mut xy] = [0f64; 5];
        for (i, level) in levels[first..].iter().take(MOST).enumerate() {
            let at = i as f64;
            n += 1.;
            x += at;
            y += level;
            xx += at * at;
            xy += at * level;
            if i < 1 {
                continue;
            }
            let slope = (n * xy - x * y) / (n * xx - x * x);
            let base = (y - slope * x) / n;
            let is_near = |(i, level): (usize, &f64)| (level - base - slope * i as f64).abs() <= 3.;
            let is_steady = (slope * at).abs() < 12.
                && levels[first..=first + i].iter().enumerate().all(is_near);
            if is_steady && i + 1 > best.len() {
                best = first..first + i + 1;
            }
        }
    }
    // 150 ms.
    (best.len() * STEP >= 7200)
        .then(|| part.start + best.start * STEP..part.start + best.end * STEP)
}

/// How alike the sound is around two places, up to 1, and how many decibels lie between them.
fn compare(samples: &[f32], a: usize, b: usize, half: usize, stride: usize) -> (f64, f64) {
    let [mut both, mut one, mut other] = [0f64; 3];
    for i in (0..2 * half).step_by(stride) {
        for c in 0..2 {
            let [x, y] = [a, b].map(|at| f64::from(samples[2 * (at + i - half) + c]));
            both += x * y;
            one += x * x;
            other += y * y;
        }
    }
    if one * other <= 0. {
        return (0., 96.);
    }
    let louder = 10. * (one / other).log10().abs();
    (both / (one * other).sqrt(), louder)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::TAU;

    fn sound(seconds: f64, f: impl Fn(f64) -> f64) -> Vec<f32> {
        let frames = (seconds * SAMPLE_RATE) as usize;
        (0..frames)
            .flat_map(|i| [f(i as f64 / SAMPLE_RATE) as f32; 2])
            .collect()
    }

    /// Notes of a bowed string, which come in 0.2 s and end with the bow.
    fn bowed(hz: f64, seconds: f64) -> Vec<f32> {
        sound(seconds, |t| {
            let edge = (t / 0.2).min(1.) * ((seconds - t) / 0.3).min(1.);
            let part = |n: f64| (TAU * hz * n * t).sin() / n;
            0.3 * edge * (1..=6).map(|n| part(f64::from(n))).sum::<f64>()
        })
    }

    #[test]
    fn a_steady_tone_has_a_loop_that_is_hard_to_hear() {
        for hz in [41.2, 110., 233.1, 523.3, 1318.5] {
            let samples = bowed(hz, 3.);
            let found = find_loop(&samples, 0..144000).unwrap();
            let periods = (found.end - found.start) as f64 * hz / SAMPLE_RATE;
            println!("{hz} Hz: {found:?}, {periods:.3} periods");
            assert!((periods - periods.round()).abs() < 0.03, "{hz}: {periods}");
            let around = [found.start, found.end].map(|at| at as usize);
            let (alike, louder) = compare(&samples, around[0], around[1], 480, 1);
            assert!(alike > 0.98 && louder < 0.5, "{hz}: {alike}, {louder}");
            assert!(found.end - found.start > 48000);
            assert!((1..=2400).contains(&found.fade));
        }
    }

    #[test]
    fn a_chord_and_wind_have_a_loop_with_a_long_fade() {
        let chord = sound(4., |t| {
            let notes = [196., 246.94, 293.66, 369.99];
            0.15 * notes.iter().map(|hz| (TAU * hz * t).sin()).sum::<f64>()
        });
        let mut x = 1u32;
        let wind = sound(4., |_| 0.);
        let wind: Vec<_> = (wind.iter())
            .map(|_| {
                x = x.wrapping_mul(1664525).wrapping_add(1013904223);
                x as i32 as f32 / 4294967296.
            })
            .collect();
        for (name, samples) in [("chord", chord), ("wind", wind)] {
            let found = find_loop(&samples, 0..192000).unwrap();
            println!("{name}: {found:?}");
            assert!(found.end - found.start >= 24000, "{name}");
            assert!(found.fade >= 1000, "{name}");
        }
    }

    #[test]
    fn a_hit_has_no_loop() {
        let hit = sound(1., |t| (TAU * 200. * t).sin() * (-t * 30.).exp());
        assert_eq!(find_loop(&hit, 0..48000), None);
        assert_eq!(find_loop(&sound(1., |_| 0.), 0..48000), None);
        assert_eq!(find_loop(&bowed(220., 3.), 0..4000), None);
    }

    #[test]
    fn keys_meet_in_the_middle_between_two_roots() {
        let roots = [48, 60, 61, 72];
        let keys = roots.map(|root| keys_of(root, &roots));
        assert_eq!(keys, [(0, 54), (55, 60), (61, 66), (67, 127)]);
        // Two layers of one root have the same keys.
        assert_eq!(keys_of(60, &[60, 60]), (0, 127));
    }
}
