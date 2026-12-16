//! Changing when things begin, in the same way for notes and for recordings.

use std::collections::{BTreeMap, BTreeSet};

use crate::{
    ChangeKind, Clip, ClipId, Control, EditError, Editor, MAX_TIME, Note, NoteId, Onset, Project,
    Ticks, TrackKind,
};

/// Less than this is not heard, and not counted: about a tenth of a millisecond.
const UNHEARD: f64 = 4.0;

/// A region whose beginnings move.
#[derive(Clone, Debug, PartialEq)]
pub struct Retiming {
    pub clip: ClipId,
    /// The hits of a recording, in frames of its file.
    /// Regions of notes need none.
    pub transients: Vec<i64>,
    /// Suggested by the recording analysis. None for MIDI.
    pub mode: Option<crate::FlexMode>,
}

/// What moves along with the beginning of a note. Recordings are always stretched
/// between their hits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Moves {
    /// Nothing. It keeps its length, and pedals and wheels stay where they are.
    Beginnings,
    /// Everything: ends of notes, pedals and wheels.
    Time,
}

/// How many beginnings have gone somewhere else.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Retimed {
    pub notes: usize,
    pub hits: usize,
    /// Those that would have left their region, or could not pass others.
    pub stayed: usize,
    /// What other microphones of a Quantize Locked group have recorded. Their
    /// regions always move in the same way as the first one of them.
    pub together: Vec<ClipId>,
}

#[derive(Default)]
struct Handled<'a> {
    selected: Option<&'a BTreeSet<(ClipId, NoteId)>>,
    controllers_moved: usize,
    hits: BTreeSet<(crate::SourceId, i64)>,
    changed: BTreeSet<crate::SourceId>,
    together: BTreeSet<ClipId>,
}

impl Project {
    /// Enabling Flex changes the direction of every reversed region on the track.
    pub fn check_timing(&self, track: crate::TrackId) -> Result<(), EditError> {
        if self.clips_on(track).any(|c| c.reversed) {
            return Err(EditError::Impossible(
                "Turn off Reverse on this track before enabling Flex.",
            ));
        }
        Ok(())
    }

    /// Inspect the first pass including the stored Flex marker at the cut.
    /// For listening and timing references use `audible_onsets`.
    pub fn onsets(&self, clip: &Clip, transients: &[(i64, f64)]) -> Vec<Onset> {
        self.first_pass(clip, transients, true)
    }

    /// Notes or hits in playback order, without markers that only hold a cut.
    pub fn audible_onsets(&self, clip: &Clip, transients: &[(i64, f64)]) -> Vec<Onset> {
        self.first_pass(clip, transients, false)
    }

    fn first_pass(&self, clip: &Clip, transients: &[(i64, f64)], stored: bool) -> Vec<Onset> {
        if clip.kind == TrackKind::Instrument {
            let notes = self.notes(clip.source);
            let shown = notes.iter().filter(|note| clip.shows(note.start));
            let onsets = shown.map(|note| Onset {
                at: clip.to_timeline(note.start) as f64,
                strength: f64::from(note.velocity) / 127.0,
            });
            return onsets.collect();
        }
        let (Some(recording), Some((first, last))) =
            (self.recording(clip.source), self.flex_edges(clip))
        else {
            return Vec::new();
        };
        let (map, edges) = if stored || self.track(clip.track).is_some_and(|t| t.flex.is_some()) {
            (self.flex(clip.source), (first, last))
        } else {
            let plain = |p: crate::FlexPoint| crate::FlexPoint::new(p.heard_at, p.heard_at);
            (crate::FlexMap::default(), (plain(first), plain(last)))
        };
        let mut frames = if stored {
            map.hit_frames(edges, transients.iter().map(|t| t.0))
        } else {
            // Listen at the actual frame, including a microphone's delay
            // relative to a nearby marker shared by the whole kit.
            transients
                .iter()
                .map(|t| t.0)
                .filter(|frame| (edges.0.frame..edges.1.frame).contains(frame))
                .collect()
        };
        if stored {
            // Marker inspection also works without an analysis. Listening
            // uses only the detected attacks, even after extending a trim.
            frames.extend(
                map.points()
                    .iter()
                    .map(|p| p.frame)
                    .filter(|frame| (first.frame..last.frame).contains(frame)),
            );
        }
        frames.sort_unstable();
        frames.dedup();
        if clip.reversed {
            frames.reverse();
        }
        let strengths: std::collections::BTreeMap<_, _> = transients.iter().copied().collect();
        frames
            .into_iter()
            .map(|frame| Onset {
                at: clip.tick_of_frame(recording, map.heard_at(frame as f64)),
                strength: strengths.get(&frame).copied().unwrap_or(1.),
            })
            .collect()
    }
}

impl Clip {
    /// A non-following recording repeats at the same bar spacing, but each
    /// pass plays its frames against the tempo at that point in the song.
    pub fn onset_in_pass(&self, pass: Ticks, at: f64) -> f64 {
        if pass == self.start || !self.variable_time() {
            return at + (pass - self.start) as f64;
        }
        self.when(pass, self.source_at(self.start, at))
    }

    /// The first placement of any shared MIDI event has the earliest source zero.
    pub fn midi_origin(&self) -> Ticks {
        self.start - self.source_start
    }

    /// Split halves share one placement. Every audible placement must
    /// still show the event, including aliases outside the selection.
    pub(super) fn stays_visible(&self, windows: &[&Clip], old: Ticks, new: Ticks) -> bool {
        if old == new {
            return true;
        }
        if !(0..=MAX_TIME).contains(&new) {
            return false;
        }
        windows
            .iter()
            .filter(|c| c.shows(old) && (!c.muted || c.id == self.id))
            .all(|c| {
                let tail = (c.repeats_until - c.start) % c.length;
                if tail > 0 && old < c.source_start + tail && new >= c.source_start + tail {
                    return false;
                }
                c.shows(new)
                    || windows.iter().any(|other| {
                        other.track == c.track
                            && other.muted == c.muted
                            && other.shows(new)
                            && other.to_timeline(new) == c.to_timeline(new)
                    })
            })
    }

    fn shows(&self, source_tick: Ticks) -> bool {
        (self.source_start..self.source_end).contains(&source_tick)
    }
}

impl Editor {
    /// Moves what begins in these regions to where `to` says, as one gesture. It gets
    /// and returns times of the timeline. Notes also take the strength that comes
    /// back; hits of recordings keep theirs. Recordings get flex markers, so their
    /// pitch stays and everything can be changed later.
    ///
    /// Shared notes move once, using their earliest selected placement. Fails if
    /// one of them belongs to somebody else or is a comp.
    pub fn retime(
        &mut self,
        regions: &[Retiming],
        moves: Moves,
        label: &str,
        to: &dyn Fn(Onset) -> Onset,
    ) -> Result<Retimed, EditError> {
        self.retime_with(regions, moves, label, None, &|_, onset| to(onset))
            .map(|(done, _)| done)
    }

    /// Choose notes in the region where they were selected. A note selection
    /// leaves controllers alone. Also return the number of moved controllers.
    pub fn retime_with(
        &mut self,
        regions: &[Retiming],
        moves: Moves,
        label: &str,
        selected: Option<&BTreeSet<(ClipId, NoteId)>>,
        to: &dyn Fn(&Clip, Onset) -> Onset,
    ) -> Result<(Retimed, usize), EditError> {
        self.edit(ChangeKind::Edit, label, |editor| {
            let mut all = Retimed::default();
            let mut done = Handled {
                selected,
                ..Default::default()
            };
            let mut midi = BTreeMap::new();
            for region in regions {
                let clip = editor.find_clip(region.clip)?;
                if clip.kind == TrackKind::Instrument {
                    midi.entry(clip.source).or_insert_with(Vec::new).push(clip);
                } else {
                    editor.retime_hits(
                        region,
                        &clip,
                        &|onset| to(&clip, onset),
                        &mut done,
                        &mut all,
                    )?;
                }
            }
            for clips in midi.values_mut() {
                clips.sort_by_key(Clip::midi_origin);
                editor.retime_notes(clips, moves, label, to, &mut done, &mut all)?;
            }
            // Copies of a take can share a map but play on different tracks.
            for region in regions {
                let clip = editor.find_clip(region.clip)?;
                if done.changed.contains(&clip.source) {
                    let mode = region.mode.ok_or(EditError::Impossible(
                        "Analyse this recording before moving its hits",
                    ))?;
                    editor.enable_timing(clip.track, mode)?;
                }
            }
            Ok((all, done.controllers_moved))
        })
    }

    fn retime_notes(
        &mut self,
        clips: &[Clip],
        moves: Moves,
        label: &str,
        to: &dyn Fn(&Clip, Onset) -> Onset,
        done: &mut Handled,
        all: &mut Retimed,
    ) -> Result<(), EditError> {
        let source = clips[0].source;
        let windows: Vec<_> = self
            .project
            .clips()
            .filter(|c| c.source == source)
            .collect();
        let place = |c: &Clip, tick: Ticks, strength: f64| {
            let new = to(
                c,
                Onset {
                    at: c.to_timeline(tick) as f64,
                    strength,
                },
            );
            (c.to_source(new.at.round() as Ticks), new.strength)
        };
        // Plan the whole source before writing it. A later alias may show an
        // earlier chord, or a pedal lift that constrains the preceding press.
        let mut starts = BTreeMap::new();
        let mut notes = Vec::new();
        for &note in self.project.notes(source).iter() {
            let Some(c) = clips.iter().find(|c| {
                c.shows(note.start)
                    && done
                        .selected
                        .is_none_or(|ids| ids.contains(&(c.id, note.id)))
            }) else {
                continue;
            };
            let strength = f64::from(note.velocity) / 127.;
            let (start, velocity) = place(c, note.start, strength);
            let length = match moves {
                Moves::Beginnings => note.length,
                Moves::Time => (place(c, note.end(), strength).0 - start).max(1),
            };
            let mut new = Note {
                start,
                length,
                velocity: (velocity * 127.).round().clamp(1., 127.) as u8,
                ..note
            };
            if !c.stays_visible(&windows, note.start, start) || start > MAX_TIME - length {
                all.stayed += 1;
                new.start = note.start;
                new.length = note.length;
            }
            if moves == Moves::Time {
                starts.insert(note.start, new.start);
            }
            notes.push((note, new));
        }
        let mut controls = Vec::new();
        if moves == Moves::Time && done.selected.is_none() {
            for &control in self.project.controls(source).iter() {
                let Some(c) = clips.iter().find(|c| c.shows(control.tick)) else {
                    continue;
                };
                let tick = place(c, control.tick, 0.).0;
                let tick = if c.stays_visible(&windows, control.tick, tick) {
                    tick
                } else {
                    all.stayed += 1;
                    control.tick
                };
                starts.insert(control.tick, tick);
                controls.push(control);
            }
        }
        // Keep distinct attacks in order even when a cut stops the bend.
        let mut limit = MAX_TIME + 1;
        for (&old, new) in starts.iter_mut().rev() {
            *new = (*new).min(limit - 1);
            limit = old.max(*new);
        }
        let mut limit = -1;
        for new in starts.values_mut() {
            *new = (*new).max(limit + 1);
            limit = *new;
        }
        let moved: Vec<_> = notes
            .into_iter()
            .filter_map(|(old, mut new)| {
                if let Some(&start) = starts.get(&old.start) {
                    new.start = start;
                }
                (new != old).then_some(new)
            })
            .collect();
        let controls: Vec<_> = controls
            .into_iter()
            .filter_map(|c| {
                let tick = starts[&c.tick];
                (tick != c.tick).then_some(Control { tick, ..c })
            })
            .collect();
        all.notes += moved.len();
        self.change_notes(source, &moved, label)?;
        if !controls.is_empty() {
            done.controllers_moved += controls.len();
            self.change_controls(source, &controls, label)?;
        }
        Ok(())
    }

    fn retime_hits(
        &mut self,
        region: &Retiming,
        clip: &Clip,
        to: &dyn Fn(Onset) -> Onset,
        done: &mut Handled,
        all: &mut Retimed,
    ) -> Result<(), EditError> {
        if done.together.contains(&region.clip) {
            return Ok(());
        }
        let mut others = self.active_partners(region.clip)?;
        others.retain(|id| !done.together.contains(id));
        let flexing = self.audible_flexing(region.clip)?;
        let place = |frame, at: f64| {
            if done.hits.contains(&(clip.source, frame)) {
                at
            } else {
                to(Onset { at, strength: 1.0 }).at
            }
        };
        let frames = flexing.frames(&region.transients);
        let audible = |frame, at| {
            let target = place(frame, at);
            if (target - at).abs() > UNHEARD {
                target
            } else {
                at
            }
        };
        let before = all.hits;
        let hits = flexing.targets(&frames, &audible);
        self.move_hits(&flexing, &region.transients, &hits, &others, all)?;
        let moved = all.hits != before;
        if moved {
            self.settle();
        }
        // Ordinary copies get their own source. Copies of a take can still
        // share it, and a split may expose frames we have not seen yet.
        let source = self.find_clip(region.clip)?.source;
        if moved {
            done.changed.insert(source);
        }
        done.hits
            .extend(frames.iter().map(|&frame| (source, frame)));
        // In silence there is nothing that the others could follow.
        if !frames.is_empty() {
            for other in &others {
                let source = self.find_clip(*other)?.source;
                done.hits
                    .extend(frames.iter().map(|&frame| (source, frame)));
            }
            done.together.insert(region.clip);
            done.together.extend(others);
        }
        Ok(())
    }
}
