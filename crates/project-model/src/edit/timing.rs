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
    /// The hits of a recording, in frames of its file. Its flex markers always move.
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
    /// Beginnings, but only inside of their regions. A note that would now pass the
    /// end of one is shortened, and one that already did keeps its length.
    Inside,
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
}

#[derive(Default)]
struct Handled<'a> {
    selected: Option<&'a BTreeSet<(ClipId, NoteId)>>,
    controllers_moved: usize,
    passes: crate::project::mixing::Passes,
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
            let shown = notes
                .iter()
                .filter(|note| clip.shows(note.start) && note.velocity > 0);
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
        let mut frames;
        if stored {
            frames = map.hit_frames(edges, transients.iter().map(|t| t.0));
            if first.frame < last.frame
                && !map.is_release(first.frame)
                && map.points().binary_search(&first).is_ok()
                && frames.first() != Some(&first.frame)
            {
                frames.insert(0, first.frame);
            }
        } else {
            // A marker can outlive the cut that it held, so only what was detected
            // is an attack. Listen at its own frame: another microphone of a kit
            // can be a little earlier or later than the marker that all share.
            frames = transients.iter().map(|t| t.0).collect();
            frames.retain(|frame| (edges.0.frame..edges.1.frame).contains(frame));
        }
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
                c.shows(new)
                    || windows.iter().any(|other| {
                        other.track == c.track
                            && other.muted == c.muted
                            && other.shows(new)
                            && other.to_timeline(new) == c.to_timeline(new)
                    })
            })
    }

    /// Whether a note is the rest of one from the region before. It has no attack to move.
    pub(super) fn continues(&self, note: &Note) -> bool {
        note.hold.from.is_some() && note.start == self.source_start
    }

    /// A held note still reaches the edge after its attack has moved, because the rest behind
    /// the edge stays there. Otherwise that would be struck.
    pub(super) fn keep_hold(&self, old: &Note, mut new: Note) -> Note {
        if old.hold.to.is_some() && old.end() >= self.source_end {
            new.length = new.length.max(self.source_end - new.start);
        }
        new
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
        self.retime_with(regions, moves, label, None, None, &|_, onset| to(onset))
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
        hits: Option<&BTreeSet<(ClipId, i64)>>,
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
                    let audible = |frame, at: f64| {
                        if hits.is_some_and(|set| !set.contains(&(clip.id, frame))) {
                            return None;
                        }
                        let target = to(&clip, Onset { at, strength: 1.0 }).at;
                        if hits.is_some() && target == at {
                            return None;
                        }
                        Some(if (target - at).abs() > UNHEARD {
                            target
                        } else {
                            at
                        })
                    };
                    let hits = &region.transients;
                    editor.move_pass(clip.id, hits, &audible, &mut done.passes, &mut all)?;
                }
            }
            for clips in midi.values_mut() {
                clips.sort_by_key(Clip::midi_origin);
                editor.retime_notes(clips, moves, label, to, &mut done, &mut all)?;
            }
            // Copies of a take can share a map but play on different tracks.
            for region in regions {
                let clip = editor.find_clip(region.clip)?;
                if done.passes.changed.contains(&clip.source) {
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
            if c.continues(&note) {
                if moves == Moves::Time {
                    let end = place(c, note.end(), strength)
                        .0
                        .clamp(note.start + 1, MAX_TIME);
                    let new = Note {
                        length: end - note.start,
                        ..note
                    };
                    notes.push((c, note, new));
                }
                continue;
            }
            let (mut start, velocity) = place(c, note.start, strength);
            let length = match moves {
                Moves::Beginnings => note.length,
                Moves::Inside => {
                    let mut end = MAX_TIME;
                    for window in &windows {
                        if window.shows(note.start) {
                            start = start.clamp(window.source_start, window.source_end - 1);
                        }
                        // Also where only its tail lies, behind a split.
                        if window.shows(note.end() - 1) {
                            end = end.min(window.source_end);
                        }
                    }
                    note.length.min((end - start).max(1))
                }
                Moves::Time => (place(c, note.end(), strength).0 - start).max(1),
            };
            let mut new = Note {
                start,
                length,
                velocity: if note.velocity == 0 {
                    0
                } else {
                    (velocity * 127.).round().clamp(1., 127.) as u8
                },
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
            notes.push((c, note, new));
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
            .filter_map(|(c, old, mut new)| {
                if !c.continues(&old)
                    && let Some(&start) = starts.get(&old.start)
                {
                    new.start = start;
                }
                let new = c.keep_hold(&old, new);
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
}
