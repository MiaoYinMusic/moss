//! Changing when things begin, in the same way for notes and for recordings.

use std::collections::BTreeSet;

use crate::{
    ChangeKind, Clip, ClipId, Control, ControlId, EditError, Editor, MAX_TIME, Note, NoteId, Onset,
    Project, Ticks, TrackKind,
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
    notes: BTreeSet<NoteId>,
    controls: BTreeSet<ControlId>,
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
        let mut frames = map.hit_frames(edges, transients.iter().map(|t| t.0));
        if stored
            && first.frame < last.frame
            && map.points().binary_search(&first).is_ok()
            && frames.first() != Some(&first.frame)
        {
            frames.insert(0, first.frame);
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
    /// What several regions share moves once, as the first of them wants it. Fails if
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
            for region in regions {
                let clip = editor.find_clip(region.clip)?;
                let place = |onset| to(&clip, onset);
                if clip.kind == TrackKind::Instrument {
                    editor.retime_notes(&clip, moves, label, &place, &mut done, &mut all)?;
                } else {
                    editor.retime_hits(region, &clip, &place, &mut done, &mut all)?;
                }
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
        clip: &Clip,
        moves: Moves,
        label: &str,
        to: &dyn Fn(Onset) -> Onset,
        done: &mut Handled,
        all: &mut Retimed,
    ) -> Result<(), EditError> {
        let source = clip.source;
        let windows: Vec<_> = self
            .project
            .clips()
            .filter(|c| c.source == source)
            .collect();
        let place = |tick: Ticks, strength: f64| {
            to(Onset {
                at: clip.to_timeline(tick) as f64,
                strength,
            })
        };
        let in_source = |at: f64| clip.to_source(at.round() as Ticks);

        let mut moved: Vec<Note> = Vec::new();
        for note in self.project.notes(source).iter() {
            if !clip.shows(note.start)
                || done
                    .selected
                    .is_some_and(|ids| !ids.contains(&(clip.id, note.id)))
                || !done.notes.insert(note.id)
            {
                continue;
            }
            let strength = f64::from(note.velocity) / 127.0;
            let new = place(note.start, strength);
            let start = in_source(new.at);
            let length = match moves {
                Moves::Beginnings => note.length,
                Moves::Time => (in_source(place(note.end(), strength).at) - start).max(1),
            };
            if !clip.stays_visible(&windows, note.start, start) || start > MAX_TIME - length {
                all.stayed += 1;
                continue;
            }
            let velocity = match new.strength == strength {
                true => note.velocity,
                false => (new.strength * 127.0).round().clamp(1.0, 127.0) as u8,
            };
            let new = Note {
                start,
                length,
                velocity,
                ..*note
            };
            if new != *note {
                all.notes += 1;
                moved.push(new);
            }
        }
        let controls: Vec<Control> = if moves == Moves::Time && done.selected.is_none() {
            (self.project.controls(source).iter())
                .filter(|control| clip.shows(control.tick) && done.controls.insert(control.id))
                .filter_map(|control| {
                    let tick = in_source(place(control.tick, 0.).at);
                    if tick == control.tick {
                        return None;
                    }
                    if !clip.stays_visible(&windows, control.tick, tick) {
                        all.stayed += 1;
                        return None;
                    }
                    Some(Control { tick, ..*control })
                })
                .collect()
        } else {
            Vec::new()
        };
        // Also if nothing moves: whoever may not change these notes should know.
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
        let mut others = match &self.gesture {
            Some(scope) if !scope.active => Vec::new(),
            _ => self.quantize_partners(region.clip)?,
        };
        others.retain(|id| !done.together.contains(id));
        let flexing = self.flexing(region.clip)?;
        let place = |frame, at: f64| {
            if done.hits.contains(&(clip.source, frame)) {
                at
            } else {
                to(Onset { at, strength: 1.0 }).at
            }
        };
        let hits = self.hits_moved(&flexing, &region.transients, &place);
        let goes_far = |hit: &&(crate::FlexPoint, f64)| hit.1 > UNHEARD;
        let wanted = hits.iter().filter(goes_far).count();
        let mut moved = 0;
        if wanted > 0 {
            let points = flexing.quantized(&hits);
            let is_there = |hit: &&(crate::FlexPoint, f64)| points.binary_search(&hit.0).is_ok();
            moved = hits.iter().filter(goes_far).filter(is_there).count();
            all.hits += moved;
            all.stayed += wanted - moved;
            if others.is_empty() {
                self.put_flex(&flexing, &points)?;
            } else {
                let regions: Vec<_> = (std::iter::once(region.clip))
                    .chain(others.iter().copied())
                    .collect();
                self.put_flex_together(&regions, &points)?;
                all.together.extend(&others);
            }
            self.settle();
        }
        // Ordinary copies get their own source. Copies of a take can still
        // share it, and a split may expose frames we have not seen yet.
        let source = self.find_clip(region.clip)?.source;
        if moved > 0 {
            done.changed.insert(source);
        }
        done.hits
            .extend(hits.iter().map(|(p, _)| (source, p.frame)));
        // In silence there is nothing that the others could follow.
        if !hits.is_empty() {
            for other in &others {
                let source = self.find_clip(*other)?.source;
                done.hits
                    .extend(hits.iter().map(|(p, _)| (source, p.frame)));
            }
            done.together.insert(region.clip);
            done.together.extend(others);
        }
        Ok(())
    }
}
