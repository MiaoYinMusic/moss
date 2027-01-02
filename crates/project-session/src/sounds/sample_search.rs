//! Finds a loop in a sample, and the keys of several by their pitch. A thread listens to them,
//! and then the zones change in one step.

use std::{collections::HashSet, rc::Rc, sync::Arc};

use moss_project_model::{SlotId, Sound, Zone, ZoneId};
use moss_time_stretch::steady_pitch;

use super::background_task::Task;
use super::dropped_sample::tune;
use crate::sampler::{Loop, find_loop, steady_part};
use crate::{AgentEdit, FileState, SAMPLE_RATE, Session, SessionError};

/// Whoever wants to know asks [`SampleSearch::poll`] until there is an answer.
pub struct SampleSearch {
    task: Task<Found>,
    by: Option<AgentEdit>,
    left_out: Vec<(ZoneId, FileState)>,
    _is_under_way: Rc<()>,
}

/// Each with the zone as it was then.
enum Found {
    Loop(Sound, Loop),
    Pitches(Vec<(Sound, Option<f64>)>),
}

impl Session {
    /// Gives a sample the longest loop that is hard to hear, in its steady part.
    pub fn find_loop(
        &self,
        id: ZoneId,
        by: Option<AgentEdit>,
    ) -> Result<SampleSearch, SessionError> {
        let heard = self.project().sound(id).ok_or_else(gone)?;
        let zone = heard.zone;
        let samples = self.loaded(&zone)?;
        let task = Task::start(move |_| {
            let part = zone.start as usize..zone.end as usize;
            let found = steady_part(&samples, part).and_then(|steady| {
                // Two seconds say what its pitch is.
                let first = 2 * steady.start..2 * steady.end.min(steady.start + 96000);
                let cents = steady_pitch(&samples[first], |_| true);
                let hertz = cents.map(|cents| 440. * ((cents - 6900.) / 1200.).exp2());
                find_loop(&samples, steady, hertz.map(|hertz| SAMPLE_RATE / hertz))
            });
            let found = found.ok_or_else(|| {
                SessionError::say(
                    "This sample has no steady part for a loop. Set one by hand, or play it as One Shot.",
                )
            })?;
            Ok(Found::Loop(heard, found))
        });
        Ok(SampleSearch {
            task,
            by,
            left_out: Vec::new(),
            _is_under_way: self.sounds.pending_file_jobs.clone(),
        })
    }

    /// Puts each sample that has a pitch on the key of that pitch. It plays as far as the
    /// middle between two of them. Samples without a pitch keep their keys, and so do those that
    /// cannot be read or take turns with such a file, which would get out of tune.
    /// Recordings that take turns with one of them get into tune with it.
    pub fn map_by_pitch(
        &self,
        slot: SlotId,
        by: Option<AgentEdit>,
    ) -> Result<SampleSearch, SessionError> {
        let name = |id| self.editor().zone_name(id).unwrap_or("Sample");
        let first = |sound: &Sound| sound.turn_of.unwrap_or(sound.id);
        let mut all = Vec::new();
        let mut unheard = Vec::new();
        for sound in self.project().sounds_in_order(slot) {
            let frames = self.zone_frames(&sound.zone);
            let state = self.file_state(sound.zone.file);
            if frames.is_none() {
                if matches!(
                    state,
                    FileState::OnDisk | FileState::Loading(_) | FileState::Downloading(_)
                ) {
                    let name = name(sound.id);
                    return Err(SessionError::say(format!(
                        "Wait until “{name}” has loaded."
                    )));
                }
                unheard.push(sound);
            }
            all.push((sound, frames, state));
        }
        let silent: HashSet<_> = unheard.iter().map(first).collect();
        let mut samples = Vec::new();
        let mut left_out = Vec::new();
        for (sound, frames, state) in all {
            match frames.filter(|_| !silent.contains(&first(&sound))) {
                Some(frames) => samples.push((sound, frames)),
                None => left_out.push((sound.id, state)),
            }
        }
        if samples.is_empty()
            && let Some(sound) = unheard.first()
        {
            let name = name(sound.id);
            return Err(SessionError::say(format!(
                "No sample could be read. Check “{name}” and try again."
            )));
        }
        let task = Task::start(move |signals| {
            let count = samples.len() as f32;
            let of = |(i, (heard, samples)): (usize, (Sound, Arc<[f32]>))| {
                let zone = heard.zone;
                let part = &samples[2 * zone.start as usize..2 * zone.end as usize];
                let pitch = steady_pitch(part, |p| signals.report((i as f32 + p) / count));
                (heard, pitch)
            };
            Ok(Found::Pitches(
                samples.into_iter().enumerate().map(of).collect(),
            ))
        });
        Ok(SampleSearch {
            task,
            by,
            left_out,
            _is_under_way: self.sounds.pending_file_jobs.clone(),
        })
    }

    fn loaded(&self, zone: &Zone) -> Result<Arc<[f32]>, SessionError> {
        self.zone_frames(zone)
            .ok_or_else(|| SessionError::say("Wait until the samples have loaded."))
    }

    fn zone_frames(&self, zone: &Zone) -> Option<Arc<[f32]>> {
        self.frames(zone.file)
            .filter(|samples| zone.end <= samples.len() as u64 / 2)
    }
}

fn gone() -> SessionError {
    SessionError::say("Choose a sample that is still in the project.")
}

impl SampleSearch {
    pub fn progress(&self) -> f32 {
        self.task.progress()
    }

    /// What [`Session::map_by_pitch`] does not listen to, because its file, or one that takes turns
    /// with it, cannot be read. Each with the state of its own file as it was then.
    pub fn left_out(&self) -> &[(ZoneId, FileState)] {
        &self.left_out
    }

    /// Says whether it changed any zones when it is done. Do not ask again afterwards.
    pub fn poll(&self, session: &mut Session) -> Option<Result<bool, SessionError>> {
        let found = self.task.poll()?;
        Some(found.and_then(|found| self.put(session, found)))
    }

    fn put(&self, session: &mut Session, found: Found) -> Result<bool, SessionError> {
        let project = session.project();
        let is_as_heard = |now: Zone, heard: Zone| {
            (now.file, now.start, now.end) == (heard.file, heard.start, heard.end)
        };
        let (label, mut zones, looped) = match found {
            Found::Loop(heard, found) => {
                let now = project.sound(heard.id).ok_or_else(gone)?;
                if !is_as_heard(now.zone, heard.zone)
                    || (now.zone.sustain, now.zone.crossfade, now.bounce)
                        != (heard.zone.sustain, heard.zone.crossfade, heard.bounce)
                {
                    return Err(SessionError::say(
                        "Somebody has changed this sample meanwhile. Try again.",
                    ));
                }
                let zone = Zone {
                    sustain: Some((found.start, found.end)),
                    crossfade: found.fade,
                    ..*project.zone(heard.id).ok_or_else(gone)?.1
                };
                ("Find Loop", vec![(heard.id, zone)], Some(now))
            }
            Found::Pitches(all) => {
                let heard = all
                    .into_iter()
                    .filter_map(|(sound, cents)| Some((sound, cents?)));
                let (firsts, turns): (Vec<_>, Vec<_>) =
                    heard.partition(|(sound, _)| sound.turn_of.is_none());
                let mut zones: Vec<_> = firsts
                    .into_iter()
                    .map(|(heard, cents)| {
                        let mut zone = heard.zone;
                        tune(&mut zone, cents);
                        (heard, zone)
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
                let in_tune = |(turn, cents): &(Sound, f64)| {
                    let first = zones
                        .iter()
                        .find(|(heard, _)| Some(heard.id) == turn.turn_of)?;
                    let zone = Zone {
                        cents: f64::from(first.1.root) * 100. - cents,
                        ..turn.zone
                    };
                    // Further away it is another sound.
                    zone.valid().then_some((*turn, zone))
                };
                let turns: Vec<_> = turns.iter().filter_map(in_tune).collect();
                zones.extend(turns);
                let changed = || {
                    SessionError::say("Somebody has changed these samples meanwhile. Try again.")
                };
                let tuning = |z: Zone| (z.root, z.keys, z.cents);
                let checked = |(heard, mapped): (Sound, Zone)| {
                    let now = project.sound(heard.id).ok_or_else(changed)?;
                    if !is_as_heard(now.zone, heard.zone)
                        || now.turn_of != heard.turn_of
                        || tuning(now.zone) != tuning(heard.zone)
                    {
                        return Err(changed());
                    }
                    let (_, stored) = project.zone(heard.id).ok_or_else(changed)?;
                    let mut zone = *stored;
                    if heard.turn_of.is_none() {
                        (zone.root, zone.keys) = (mapped.root, mapped.keys);
                    }
                    zone.cents = mapped.cents;
                    Ok((heard.id, zone))
                };
                let zones = zones
                    .into_iter()
                    .map(checked)
                    .collect::<Result<Vec<_>, _>>()?;
                ("Map by Pitch", zones, None)
            }
        };
        zones.retain(|(id, zone)| project.zone(*id).is_some_and(|(_, before)| before != zone));
        let looped = looped.filter(|sound| sound.bounce || sound.release.is_none());
        if zones.is_empty() && looped.is_none() {
            return Ok(false);
        }
        let editor = &mut session.core.editor;
        crate::session::job_edit(editor, self.by.as_ref(), label, |e| {
            for (id, zone) in zones {
                e.change_zone(id, zone)?;
            }
            if let Some(sound) = looped {
                if sound.bounce {
                    e.set_loop_bounce(sound.id, false)?;
                }
                // Its fade was heard around a loop of its whole length.
                if sound.release.is_none() {
                    e.set_loop_release(sound.id, true)?;
                }
            }
            Ok(())
        })?;
        Ok(true)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_meet_in_the_middle_between_two_roots() {
        let roots = [48, 60, 61, 72];
        let keys = roots.map(|root| keys_of(root, &roots));
        assert_eq!(keys, [(0, 54), (55, 60), (61, 66), (67, 127)]);
        // Two layers of one root have the same keys.
        assert_eq!(keys_of(60, &[60, 60]), (0, 127));
    }
}
