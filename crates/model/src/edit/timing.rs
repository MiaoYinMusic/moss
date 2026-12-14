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
struct Handled {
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

    /// What begins in a region, on the timeline, in the first pass of a loop:
    /// notes, or the flex markers and `transients` of a recording. These are frames
    /// of the file with how clear they are.
    pub fn onsets(&self, clip: &Clip, transients: &[(i64, f64)]) -> Vec<Onset> {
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
        let map = self.flex(clip.source);
        let found = |frame: i64| transients.iter().find(|t| t.0 == frame).map(|t| t.1);
        let markers = map.points().iter().map(|point| point.frame);
        let mut hits: Vec<(i64, f64)> = markers.map(|f| (f, found(f).unwrap_or(1.0))).collect();
        hits.extend(transients.iter().filter(|hit| !map.holds(hit.0)));
        hits.retain(|hit| (first.frame..last.frame).contains(&hit.0));
        hits.sort_unstable_by_key(|hit| hit.0);
        let onsets = hits.into_iter().map(|(frame, strength)| Onset {
            at: clip.tick_of_frame(recording, map.heard_at(frame as f64)),
            strength,
        });
        onsets.collect()
    }
}

impl Clip {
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
        self.edit(ChangeKind::Edit, label, |editor| {
            let mut all = Retimed::default();
            let mut done = Handled::default();
            for region in regions {
                let clip = editor.find_clip(region.clip)?;
                if clip.kind == TrackKind::Instrument {
                    editor.retime_notes(&clip, moves, label, to, &mut done, &mut all)?;
                } else {
                    editor.retime_hits(region, &clip, to, &mut done, &mut all)?;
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
            Ok(all)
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
        // The other half of a region that has been split shows the same notes.
        let windows: Vec<Clip> = (self.project.clips())
            .filter(|other| {
                other.source == source
                    && other.track == clip.track
                    && other.start - other.source_start == clip.start - clip.source_start
            })
            .cloned()
            .collect();
        let is_shown = |tick: Ticks| windows.iter().any(|window| window.shows(tick));
        let place = |tick: Ticks, strength: f64| {
            to(Onset {
                at: clip.to_timeline(tick) as f64,
                strength,
            })
        };
        let in_source = |at: f64| clip.to_source(at.round() as Ticks);

        let mut moved: Vec<Note> = Vec::new();
        for note in self.project.notes(source).iter() {
            if !clip.shows(note.start) || !done.notes.insert(note.id) {
                continue;
            }
            let strength = f64::from(note.velocity) / 127.0;
            let new = place(note.start, strength);
            let mut start = in_source(new.at);
            if !is_shown(start) {
                start = note.start;
                all.stayed += 1;
            }
            let length = match moves {
                Moves::Beginnings => note.length,
                Moves::Time => (in_source(place(note.end(), strength).at) - start).max(1),
            };
            let start = start.clamp(0, MAX_TIME - length);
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
        // Also if nothing moves: whoever may not change these notes should know.
        self.change_notes(source, &moved, label)?;

        if moves == Moves::Time {
            let controls: Vec<Control> = (self.project.controls(source).iter())
                .filter(|control| clip.shows(control.tick) && done.controls.insert(control.id))
                .map(|control| Control {
                    tick: in_source(place(control.tick, 0.0).at).max(0),
                    ..*control
                })
                .collect();
            if !controls.is_empty() {
                self.change_controls(source, &controls, label)?;
            }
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
