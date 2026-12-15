//! One roll per window. The timeline supplies the selection in selection order.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use gpui::{App, Entity, rgb};
use moss_model::{
    Clip, ClipId, Control, EditError, Editor, MAX_TIME, NewNote, Note, NoteId, Project, SourceId,
    Ticks, TrackId, TrackKind,
};
use moss_session::{Changed, LiveEvent, RecordingPreview, Session, SessionError};

use super::controllers;
use crate::musical_typing::{MusicalTyping, TypingEvent};
use crate::piano_roll::{NoteSpan, PianoRoll, RollContent, RollEvent, RollNote};
use crate::theme;

#[derive(Default)]
pub struct Notes {
    region: Option<(ClipId, SourceId)>,
    source_notes: Option<Arc<Vec<Note>>>,
    source_controls: Option<Arc<Vec<Control>>>,
    live: Live,
}

impl Notes {
    /// Also call on selection changes, even when the project hasn't changed.
    pub fn changed(
        &mut self,
        session: &mut Session,
        changed: &Changed,
        selected: &[ClipId],
        roll: &Entity<PianoRoll>,
        cx: &mut App,
    ) {
        let clip = selected
            .iter()
            .filter_map(|&id| session.project().clip(id))
            .find(|clip| clip.kind == TrackKind::Instrument);
        let region = clip.map(|c| (c.id, c.source));
        let switched = region != self.region
            || roll.read(cx).content().map(|c| c.id) != clip.map(|c| c.id.raw());
        if switched || !changed.project.is_empty() {
            self.refresh(session, clip, roll, cx);
        }
        if (switched || changed.recording || !changed.project.is_empty())
            && let Some(clip) = clip
        {
            let take = session
                .recording()
                .iter()
                .find(|take| take.track == clip.track);
            let notes = recording_notes(clip, take);
            roll.update(cx, |roll, cx| roll.set_recording(notes, cx));
        }
        if switched || changed.transport || changed.recording {
            roll.update(cx, |r, cx| {
                r.set_recording_active(session.transport().recording, cx)
            });
        }
        // A seek from the tracks area while stopped moves the engine clock
        // without changing the transport flags. Menus still need that position.
        if switched || changed.transport || !session.transport().playing {
            self.frame(session, roll, cx);
        }
    }

    fn refresh(
        &mut self,
        session: &Session,
        clip: Option<&Clip>,
        roll: &Entity<PianoRoll>,
        cx: &mut App,
    ) {
        self.region = clip.map(|c| (c.id, c.source));
        let Some(clip) = clip else {
            self.source_notes = None;
            self.source_controls = None;
            if roll.read(cx).content().is_some() {
                roll.update(cx, |r, cx| r.set_content(None, cx));
            }
            return;
        };
        let project = session.project();
        let notes = project.notes(clip.source);
        let same_notes = self
            .source_notes
            .as_ref()
            .is_some_and(|n| Arc::ptr_eq(n, &notes) || (n.is_empty() && notes.is_empty()));
        let controls = project.controls(clip.source);
        let same_controls = self
            .source_controls
            .as_ref()
            .is_some_and(|c| Arc::ptr_eq(c, &controls) || (c.is_empty() && controls.is_empty()));
        let before = project.controllers_before(clip);
        let region = (clip.start, clip.end());
        let offset = clip.to_timeline(0);
        // Both as in the tracks area.
        let track = project.track(clip.track);
        let color = clip.colour.or_else(|| track?.colour).map_or_else(
            || theme::track(track.map_or(0, |t| t.created)).wave,
            |c| rgb(c).into(),
        );
        let name = match (&clip.name, track) {
            (name, Some(track)) if name.is_empty() => &track.name,
            (name, _) => name,
        };
        let locked_by = session.editor().notes_locked_by(clip.source).map(|id| {
            project
                .person(id)
                .map(|p| p.name.as_str())
                .filter(|name| !name.is_empty())
                .unwrap_or("another musician")
                .to_owned()
        });
        let limit = right_limit(project, clip);
        roll.update(cx, |r, cx| {
            r.set_right_limit(limit, clip.looped != moss_model::Loop::Off, cx)
        });
        let old = roll.read(cx).content();
        if same_notes
            && same_controls
            && old.is_some_and(|c| {
                c.id == clip.id.raw()
                    && &c.name == name
                    && c.region == region
                    && c.offset == offset
                    && c.locked_by == locked_by
                    && c.color == color
                    && c.before == before
                    && &c.bars == project.bars()
            })
        {
            return;
        }
        let display = if let Some(c) = old.filter(|_| same_notes) {
            c.notes.clone()
        } else {
            notes
                .iter()
                .map(|n| RollNote {
                    id: n.id.raw(),
                    start: n.start,
                    length: n.length,
                    key: n.key,
                    velocity: n.velocity,
                })
                .collect()
        };
        self.source_notes = Some(notes);
        self.source_controls = Some(controls.clone());
        let content = RollContent {
            id: clip.id.raw(),
            name: name.clone(),
            color,
            region,
            offset,
            notes: display,
            controls,
            before,
            bars: project.bars().clone(),
            locked_by,
        };
        roll.update(cx, |r, cx| r.set_content(Some(content), cx));
    }

    pub fn frame(&self, session: &Session, roll: &Entity<PianoRoll>, cx: &mut App) {
        let Some(clip) = self.region.and_then(|(id, _)| session.project().clip(id)) else {
            return;
        };
        let tick = in_first_pass(clip, session.playhead());
        roll.update(cx, |r, cx| {
            if r.set_playhead(tick, session.transport().playing) {
                cx.notify();
            }
        });
    }

    /// The window hides the roll on Close.
    pub fn roll_event(
        &mut self,
        session: &mut Session,
        event: &RollEvent,
        roll: &Entity<PianoRoll>,
        cx: &mut App,
    ) -> Result<(), String> {
        if session.transport().recording
            && !matches!(
                event,
                RollEvent::Close | RollEvent::PreviewOn { .. } | RollEvent::PreviewOff { .. }
            )
        {
            return Err("Stop recording before editing notes or moving the playhead.".into());
        }
        match *event {
            RollEvent::GoTo(tick) => {
                session.seek(tick);
                self.frame(session, roll, cx);
            }
            RollEvent::PreviewOn {
                keyboard,
                key,
                velocity,
            } => {
                // The keys at the left play and record like a keyboard if tracks are
                // armed. Otherwise, and for a note, it is the sound of the region.
                let clip = self.region.and_then(|(id, _)| session.project().clip(id));
                let track = clip.map(|clip| clip.sound_from);
                let is_armed = |track: &TrackId| session.track_state(*track).armed;
                let play = keyboard && session.live_tracks().iter().any(is_armed);
                let region = !play && session.audition(track);
                if play || region || keyboard {
                    self.live
                        .preview(Some((key, velocity)), |e| session.play_live(e));
                }
                if region {
                    session.audition(None);
                }
            }
            RollEvent::Close | RollEvent::PreviewOff { .. } => {
                self.live.preview(None, |e| session.play_live(e));
                session.audition(None);
            }
            _ => {
                let clip = self
                    .region
                    .and_then(|(id, source)| {
                        session.project().clip(id).filter(|c| c.source == source)
                    })
                    .ok_or("Select a MIDI region to edit its notes.")?
                    .clone();
                if let RollEvent::Controls {
                    verb,
                    kind,
                    ref edit,
                } = *event
                {
                    let selection = session
                        .edit(|editor| controllers::edit(editor, &clip, verb, kind, edit))
                        .map_err(|e| SessionError::from(e).to_string())?;
                    self.refresh(session, session.project().clip(clip.id), roll, cx);
                    roll.update(cx, |r, cx| r.select_controls(&selection, cx));
                    return Ok(());
                }
                let head = in_first_pass(&clip, session.playhead()).round() as Ticks;
                let selection = session
                    .edit(|editor| edit(editor, &clip, head, event))
                    .map_err(|e| SessionError::from(e).to_string())?;
                if matches!(event, RollEvent::Cut { .. }) {
                    roll.update(cx, PianoRoll::copy_selection);
                }
                self.refresh(session, session.project().clip(clip.id), roll, cx);
                roll.update(cx, |r, cx| {
                    r.select(selection, cx);
                    if matches!(
                        event,
                        RollEvent::Paste { .. }
                            | RollEvent::Repeat { .. }
                            | RollEvent::MoveToPlayhead { .. }
                    ) {
                        r.reveal_selection();
                    }
                });
            }
        }
        Ok(())
    }

    pub fn typing_event(&mut self, session: &mut Session, event: &TypingEvent) {
        self.live.typing(*event, |e| session.play_live(e));
    }

    /// Selecting a different strip must not release keys on an armed instrument.
    /// Release the keys before closing the window.
    pub fn release_all(
        &mut self,
        session: &mut Session,
        roll: &Entity<PianoRoll>,
        typing: Option<&Entity<MusicalTyping>>,
        cx: &mut App,
    ) {
        self.live.release(|e| session.play_live(e));
        session.audition(None);
        roll.update(cx, |r, cx| r.cancel(cx));
        if let Some(panel) = typing {
            panel.update(cx, |p, cx| p.release_all(cx));
        }
    }
}

fn in_first_pass(clip: &Clip, tick: f64) -> f64 {
    if (clip.end() as f64..clip.repeats_until as f64).contains(&tick) {
        clip.start as f64 + (tick - clip.start as f64) % clip.length as f64
    } else {
        tick
    }
}

fn recording_notes(clip: &Clip, take: Option<&RecordingPreview>) -> Vec<RollNote> {
    let Some(take) = take
        .filter(|t| t.track == clip.track && t.start < clip.repeats_until && t.end >= clip.start)
    else {
        return Vec::new();
    };
    take.notes
        .iter()
        .filter_map(|n| {
            let at = in_first_pass(clip, n.start as f64) as i64;
            let start = clip.to_source(at);
            (start >= 0).then(|| RollNote {
                id: 0,
                start,
                length: (clip.to_source(at.saturating_add(n.length)) - start).max(1),
                key: n.key,
                velocity: n.velocity,
            })
        })
        .collect()
}

fn selected(editor: &Editor, source: SourceId, ids: &[u128]) -> Vec<Note> {
    let ids: BTreeSet<_> = ids.iter().copied().collect();
    editor
        .project()
        .notes(source)
        .iter()
        .filter(|n| ids.contains(&n.id.raw()))
        .copied()
        .collect()
}

fn right_limit(project: &Project, clip: &Clip) -> Ticks {
    project
        .clips_on(clip.track)
        .filter(|c| c.id != clip.id && c.repeats_until > clip.end())
        .map(|c| c.start)
        .min()
        .unwrap_or(MAX_TIME)
}

fn placement_end(
    project: &Project,
    clip: &Clip,
    start: Ticks,
    span: &NoteSpan,
) -> Result<Ticks, EditError> {
    crate::piano_roll::placement_end(
        (clip.start, clip.end()),
        clip.to_timeline(0),
        project.bars(),
        right_limit(project, clip),
        start,
        span,
        clip.looped != moss_model::Loop::Off,
    )
    .map_err(EditError::Impossible)
}

fn place(
    editor: &mut Editor,
    clip: &Clip,
    start: Ticks,
    span: &NoteSpan,
    apply: impl FnOnce(&mut Editor, Ticks) -> Result<Vec<NoteId>, EditError>,
) -> Result<Vec<u128>, EditError> {
    let project = editor.project();
    let end = placement_end(project, clip, start, span)?;
    let at = clip.to_source(start);
    // Other open aliases may grow with the source, including on tracks
    // outside the view. Reject the whole edit if one runs into a neighbour.
    let mut aliases = Vec::new();
    if project
        .source(clip.source)
        .is_some_and(|s| at + span.length() > s.end)
    {
        for c in project
            .clips()
            .filter(|c| c.id != clip.id && c.source == clip.source && c.is_open_ended)
        {
            aliases.push((c.id, c.start, c.end()));
        }
    }
    let ids = apply(editor, at)?;
    let project = editor.project();
    for (id, old_start, old_end) in aliases {
        let Some(alias) = project.clip(id) else {
            continue;
        };
        if alias.start != old_start
            || (alias.end() > old_end
                && project
                    .clips_on(alias.track)
                    .any(|c| c.id != id && c.start < alias.end() && c.repeats_until > old_end))
        {
            return Err(EditError::Impossible(
                "Move the notes earlier or make room after the linked MIDI region.",
            ));
        }
    }
    // Open sources grow in their original meter. A trimmed or moved
    // region may need a different right edge in the project's meter.
    if editor
        .project()
        .clip(clip.id)
        .is_some_and(|c| c.end() != end)
    {
        editor.trim_right(&[(clip.id, end)])?;
    }
    Ok(ids.into_iter().map(NoteId::raw).collect())
}

fn split(
    editor: &mut Editor,
    source: SourceId,
    ids: &[u128],
    at: Ticks,
) -> Result<Vec<u128>, EditError> {
    let mut left = selected(editor, source, ids);
    left.retain(|n| n.start < at && at < n.end());
    if left.is_empty() {
        return Ok(ids.to_vec());
    }
    let right: Vec<_> = left
        .iter_mut()
        .map(|n| {
            let length = n.end() - at;
            n.length = at - n.start;
            NewNote {
                start: at,
                length,
                key: n.key,
                velocity: n.velocity,
            }
        })
        .collect();
    editor.change_notes(source, &left, "Split Notes")?;
    let mut selection = ids.to_vec();
    selection.extend(
        editor
            .add_notes(source, &right)?
            .into_iter()
            .map(NoteId::raw),
    );
    Ok(selection)
}

fn join(editor: &mut Editor, source: SourceId, ids: &[u128]) -> Result<Vec<u128>, EditError> {
    let mut first = BTreeMap::<u8, Note>::new();
    let mut remove = Vec::new();
    for n in selected(editor, source, ids) {
        let head = first.entry(n.key).or_insert(n);
        if head.id != n.id {
            head.length = head.length.max(n.end() - head.start);
            remove.push(n.id);
        }
    }
    if remove.is_empty() {
        return Ok(ids.to_vec());
    }
    let kept: Vec<_> = first.into_values().collect();
    editor.change_notes(source, &kept, "Join Notes")?;
    editor.delete_notes(source, &remove)?;
    Ok(kept.iter().map(|n| n.id.raw()).collect())
}

fn lengths(
    editor: &mut Editor,
    source: SourceId,
    ids: &[u128],
    legato: bool,
) -> Result<(), EditError> {
    let mut notes = selected(editor, source, ids);
    // Work backwards by chord so simultaneous starts never get zero length.
    let mut next = None;
    let mut pitches = [None; 128];
    for chord in notes.chunk_by_mut(|a, b| a.start == b.start).rev() {
        for n in chord.iter_mut() {
            let stop = if legato {
                next
            } else {
                pitches[usize::from(n.key)]
            };
            if let Some(stop) = stop
                && (legato || n.end() > stop)
            {
                n.length = stop - n.start;
            }
        }
        for n in chord {
            next = Some(n.start);
            pitches[usize::from(n.key)] = next;
        }
    }
    let label = if legato {
        "Force Legato"
    } else {
        "Remove Overlaps"
    };
    editor.change_notes(source, &notes, label)
}

fn edit(
    editor: &mut Editor,
    clip: &Clip,
    head: Ticks,
    event: &RollEvent,
) -> Result<Vec<u128>, EditError> {
    let label = match event {
        RollEvent::Add { .. } => "Add Note",
        RollEvent::Move { .. } => "Move Notes",
        RollEvent::Copy { .. } => "Copy Notes",
        RollEvent::Cut { .. } => "Cut Notes",
        RollEvent::Paste { .. } => "Paste Notes",
        RollEvent::Repeat { .. } => "Repeat Notes",
        RollEvent::MoveToPlayhead { .. } => "Move Notes to Playhead",
        RollEvent::Split { .. } => "Split Notes",
        RollEvent::Join { .. } => "Join Notes",
        RollEvent::ForceLegato { .. } => "Force Legato",
        RollEvent::RemoveOverlaps { .. } => "Remove Overlaps",
        RollEvent::Resize { .. } => "Resize Notes",
        RollEvent::Delete { .. } => "Delete Notes",
        RollEvent::SetVelocity { .. } => "Change Velocity",
        RollEvent::Quantize { .. } => "Quantize Notes",
        RollEvent::Transpose { .. } => "Transpose Notes",
        _ => return Err(EditError::Impossible("Select notes to edit.")),
    };
    editor.group(label, |e| {
        let ids = apply_event(e, clip, head, event)?;
        // Drawing and dragging use source positions directly. A start
        // dropped beyond the pass asks for more room, just like a paste.
        let placed = match event {
            RollEvent::Add { .. } | RollEvent::Copy { .. } => true,
            RollEvent::Move { ticks, .. }
            | RollEvent::Resize {
                left: true, ticks, ..
            } => *ticks != 0,
            _ => false,
        };
        if placed && clip.looped != moss_model::Loop::Off {
            let moved = selected(e, clip.source, &ids);
            let beyond = moved.iter().filter(|n| n.start >= clip.source_end);
            let span = NoteSpan::new(beyond.map(|n| (n.start - clip.source_end, n.length)));
            if span.length() > 0 {
                let end = placement_end(e.project(), clip, clip.end(), &span)?;
                e.trim_right(&[(clip.id, end)])?;
            }
        }
        Ok(ids)
    })
}

fn apply_event(
    editor: &mut Editor,
    clip: &Clip,
    head: Ticks,
    event: &RollEvent,
) -> Result<Vec<u128>, EditError> {
    let source = clip.source;
    let model_ids = |raw: &[u128]| {
        raw.iter()
            .copied()
            .map(NoteId::from_raw)
            .collect::<Vec<_>>()
    };
    let raw = |ids: Vec<NoteId>| ids.into_iter().map(NoteId::raw).collect();
    let keep = match event {
        &RollEvent::Add {
            start,
            length,
            key,
            velocity,
        } => {
            let note = NewNote {
                start,
                length,
                key,
                velocity,
            };
            return editor.add_notes(source, &[note]).map(raw);
        }
        RollEvent::Copy { ids, ticks, keys } => {
            let copies: Vec<_> = selected(editor, source, ids)
                .iter()
                .map(|n| NewNote {
                    start: n.start.saturating_add(*ticks),
                    length: n.length,
                    key: n.key.saturating_add_signed(*keys),
                    velocity: n.velocity,
                })
                .collect();
            return editor.add_notes(source, &copies).map(raw);
        }
        RollEvent::Cut { ids } => {
            editor.delete_notes(source, &model_ids(ids))?;
            return Ok(Vec::new());
        }
        RollEvent::Paste { notes } => {
            if notes.is_empty() {
                return Ok(Vec::new());
            }
            let span = NoteSpan::new(notes.iter().map(|n| (n.start, n.length)));
            return place(editor, clip, head, &span, |e, at| {
                let notes: Vec<_> = notes
                    .iter()
                    .map(|n| NewNote {
                        start: at + n.start,
                        ..*n
                    })
                    .collect();
                e.add_notes(source, &notes)
            });
        }
        RollEvent::Repeat { ids, .. } | RollEvent::MoveToPlayhead { ids } => {
            let chosen = selected(editor, source, ids);
            let Some(first) = chosen.first() else {
                return Ok(Vec::new());
            };
            let span = NoteSpan::new(chosen.iter().map(|n| (n.start - first.start, n.length)));
            if let RollEvent::Repeat { grid, .. } = event {
                let by = crate::piano_roll::repeat_distance(span.length(), *grid);
                let start = clip.to_timeline(first.start + by);
                return place(editor, clip, start, &span, |e, _| {
                    let notes: Vec<_> = chosen
                        .iter()
                        .map(|n| NewNote {
                            start: n.start + by,
                            length: n.length,
                            key: n.key,
                            velocity: n.velocity,
                        })
                        .collect();
                    e.add_notes(source, &notes)
                });
            }
            return place(editor, clip, head, &span, |e, at| {
                let ids = model_ids(ids);
                e.move_notes(source, &ids, at - first.start, 0)?;
                Ok(ids)
            });
        }
        RollEvent::Split { ids } => return split(editor, source, ids, clip.to_source(head)),
        RollEvent::Join { ids } => return join(editor, source, ids),
        RollEvent::ForceLegato { ids } | RollEvent::RemoveOverlaps { ids } => {
            lengths(
                editor,
                source,
                ids,
                matches!(event, RollEvent::ForceLegato { .. }),
            )?;
            ids
        }
        RollEvent::SetVelocity { values } => {
            let values: BTreeMap<_, _> = values.iter().copied().collect();
            let notes: Vec<_> = editor
                .project()
                .notes(source)
                .iter()
                .filter_map(|n| {
                    Some(Note {
                        velocity: *values.get(&n.id.raw())?,
                        ..*n
                    })
                })
                .collect();
            editor.change_notes(source, &notes, "Change Velocity")?;
            return Ok(values.into_keys().collect());
        }
        RollEvent::Move { ids, ticks, keys } => {
            editor.move_notes(source, &model_ids(ids), *ticks, (*keys).into())?;
            ids
        }
        RollEvent::Transpose { ids, semitones } => {
            editor.move_notes(source, &model_ids(ids), 0, (*semitones).into())?;
            ids
        }
        RollEvent::Resize { ids, left, ticks } => {
            let mut notes = selected(editor, source, ids);
            for note in &mut notes {
                if *left {
                    note.start = note.start.saturating_add(*ticks);
                    note.length = note.length.saturating_sub(*ticks);
                } else {
                    note.length = note.length.saturating_add(*ticks);
                }
            }
            editor.change_notes(source, &notes, "Resize Notes")?;
            ids
        }
        RollEvent::Quantize { ids, grid, options } => {
            editor.quantize_notes_in(clip.id, &model_ids(ids), *grid, *options)?;
            ids
        }
        RollEvent::Delete { ids } => {
            editor.delete_notes(source, &model_ids(ids))?;
            return Ok(Vec::new());
        }
        _ => return Err(EditError::Impossible("select notes to edit")),
    };
    Ok(keep.clone())
}

// The roll and Musical Typing may hold the same pitch at once.
#[derive(Default)]
struct Live {
    held: u128,
    preview: Option<u8>,
    sustain: bool,
    bend: f32,
}

impl Live {
    fn preview(&mut self, next: Option<(u8, u8)>, mut send: impl FnMut(LiveEvent)) {
        if let Some(key) = self.preview.take()
            && self.held & (1 << key) == 0
        {
            send(LiveEvent::NoteOff { key });
        }
        if let Some((key, velocity)) = next {
            self.preview = Some(key);
            if self.held & (1 << key) == 0 {
                send(LiveEvent::NoteOn { key, velocity });
            }
        }
    }

    fn typing(&mut self, event: TypingEvent, mut send: impl FnMut(LiveEvent)) {
        match event {
            TypingEvent::NoteOn { key, velocity } if self.held & (1 << key) == 0 => {
                self.held |= 1 << key;
                if self.preview != Some(key) {
                    send(LiveEvent::NoteOn { key, velocity });
                }
            }
            TypingEvent::NoteOff { key } if self.held & (1 << key) != 0 => {
                self.held &= !(1 << key);
                if self.preview != Some(key) {
                    send(LiveEvent::NoteOff { key });
                }
            }
            TypingEvent::Sustain(on) if self.sustain != on => {
                self.sustain = on;
                send(LiveEvent::Sustain(on));
            }
            TypingEvent::Bend(amount) if self.bend != amount => {
                self.bend = amount;
                send(LiveEvent::Bend(amount));
            }
            _ => {}
        }
    }

    fn release(&mut self, mut send: impl FnMut(LiveEvent)) {
        self.preview(None, &mut send);
        while self.held != 0 {
            self.typing(
                TypingEvent::NoteOff {
                    key: self.held.trailing_zeros() as u8,
                },
                &mut send,
            );
        }
        self.typing(TypingEvent::Sustain(false), &mut send);
        self.typing(TypingEvent::Bend(0.), send);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridge::support::{Rig, instrument};
    use gpui::{
        AppContext, Focusable, KeyDownEvent, Keystroke, Modifiers, TestAppContext, point, px, size,
    };
    use moss_model::{Device, Loop, Person, PersonId, TICKS_PER_QUARTER as Q, UndoScope};

    fn keys(rig: &mut Rig) -> ClipId {
        rig.edit(|e| {
            let track = e.add_track(TrackKind::Instrument, "Keys", None)?;
            e.add_midi_clip(track, 4 * Q, 4 * Q, "Verse")
        })
        .unwrap()
    }

    #[test]
    fn selected_and_open_alias_use_the_same_grid() {
        let mut rig = Rig::new("Lee");
        let original = keys(&mut rig);
        let clip = rig.project().clip(original).unwrap().clone();
        let (alias, id) = rig
            .edit(|e| {
                let alias = e.copy_clips(
                    &[moss_model::ClipTarget {
                        clip: original,
                        track: clip.track,
                        start: 8 * Q + Q / 4,
                    }],
                    true,
                )?[0];
                let id = e.add_notes(clip.source, &[note(Q, Q, 61, 87)])?[0];
                Ok((alias, id))
            })
            .unwrap();
        crate::bridge::mixing::quantize(&mut rig, &[alias], Q).unwrap();
        assert_eq!(rig.project().notes(clip.source)[0].start, 3 * Q / 4);
        rig.undo(UndoScope::Everything).unwrap();
        assert_eq!(rig.project().notes(clip.source)[0].start, Q);
        let open = rig.project().clip(alias).unwrap().clone();
        let event = RollEvent::Quantize {
            ids: vec![id.raw()],
            grid: Q,
            options: Default::default(),
        };
        rig.edit(|e| apply_event(e, &open, 0, &event)).unwrap();
        assert_eq!(rig.project().notes(clip.source)[0].start, 3 * Q / 4);
    }

    #[gpui::test]
    fn trimmed_loop_click_and_key_edit_the_same_source(cx: &mut TestAppContext) {
        let mut rig = Rig::new("Lee");
        let id = keys(&mut rig);
        let other = keys(&mut rig);
        rig.edit(|e| {
            e.trim_left(&[(id, 5 * Q)])?;
            e.loop_clips(&[id], Loop::Until(14 * Q))
        })
        .unwrap();
        let mut bridge = Notes::default();
        let (view, cx) = cx.add_window_view(|_, cx| PianoRoll::new(cx));
        let mut events = cx.events(&view);
        let changed = rig.tick();
        cx.update(|_, cx| bridge.changed(&mut rig, &changed, &[id, other], &view, cx));
        cx.simulate_resize(size(px(840.), px(340.)));
        let content = cx.read(|cx| view.read(cx).content().unwrap().clone());
        assert_eq!(content.id, id.raw());
        assert_eq!(content.offset, 4 * Q);
        assert_eq!(content.region, (5 * Q, 8 * Q));
        let clip = rig.project().clip(id).unwrap();
        assert_eq!(in_first_pass(clip, 12. * Q as f64), 6. * Q as f64);
        assert_eq!(in_first_pass(clip, 14. * Q as f64), 14. * Q as f64);
        let source = clip.source;
        let before = rig.history().len();
        cx.simulate_click(
            point(px(398.), px(160.)),
            Modifiers {
                platform: true,
                ..Default::default()
            },
        );
        for _ in 0..3 {
            let event = events.try_recv().unwrap();
            cx.update(|_, cx| bridge.roll_event(&mut rig, &event, &view, cx))
                .unwrap();
        }
        let note = rig.project().notes(source)[0];
        assert!((Q..4 * Q).contains(&note.start));
        assert_eq!(
            cx.read(|cx| view.read(cx).selection().to_vec()),
            [note.id.raw()]
        );
        cx.simulate_keystrokes("alt-up");
        let event = events.try_recv().unwrap();
        cx.update(|_, cx| bridge.roll_event(&mut rig, &event, &view, cx))
            .unwrap();
        assert_eq!(rig.project().notes(source)[0].key, note.key + 1);
        assert_eq!(rig.history().len(), before + 2);
        rig.undo(UndoScope::Edits).unwrap();
        let changed = rig.tick();
        cx.update(|_, cx| bridge.changed(&mut rig, &changed, &[id], &view, cx));
        assert_eq!(
            cx.read(|cx| view.read(cx).content().unwrap().notes[0].key),
            note.key
        );
        cx.update(|_, cx| bridge.changed(&mut rig, &Changed::default(), &[], &view, cx));
        assert!(cx.read(|cx| view.read(cx).content().is_none()));
    }

    #[gpui::test]
    fn a_plain_region_has_the_name_and_colour_of_its_track(cx: &mut TestAppContext) {
        let mut rig = Rig::new("Lee");
        let id = rig
            .edit(|e| {
                e.add_track(TrackKind::Audio, "Voice", None)?;
                let track = e.add_track(TrackKind::Instrument, "Keys", None)?;
                e.add_midi_clip(track, 0, 4 * Q, "")
            })
            .unwrap();
        rig.edit(|e| e.rename_clips(&[id], "")).unwrap();
        let mut bridge = Notes::default();
        let (view, cx) = cx.add_window_view(|_, cx| PianoRoll::new(cx));
        let changed = rig.tick();
        cx.update(|_, cx| bridge.changed(&mut rig, &changed, &[id], &view, cx));
        let content = cx.read(|cx| view.read(cx).content().unwrap().clone());
        assert_eq!(content.name, "Keys");
        assert_eq!(content.color, theme::track(1).wave);
    }

    #[gpui::test]
    fn remote_notes_and_lock_arrive_together(cx: &mut TestAppContext) {
        let mut rig = Rig::new("Ben");
        let mut remote = Editor::in_memory(Person {
            id: PersonId::generate(),
            name: "Anna".into(),
            colour: None,
        });
        let track = remote
            .add_track(TrackKind::Instrument, "Bass", None)
            .unwrap();
        let clip = remote.add_midi_clip(track, 0, 4 * Q, "Bass").unwrap();
        let source = remote.project().clip(clip).unwrap().source;
        let id = remote
            .add_notes(
                source,
                &[NewNote {
                    start: Q,
                    length: Q,
                    key: 36,
                    velocity: 89,
                }],
            )
            .unwrap()[0];
        remote
            .add_slot(track, Device::Vst3(instrument()), None, None)
            .unwrap();
        let mut bridge = Notes::default();
        let (view, cx) = cx.add_window_view(|_, cx| PianoRoll::new(cx));
        for pitch in [36, 37] {
            if pitch == 37 {
                remote.move_notes(source, &[id], 0, 1).unwrap();
            }
            let first = rig.editor().seen() + 1;
            rig.edit(|e| e.receive((first..).zip(remote.take_outgoing())))
                .unwrap();
            let changed = rig.tick();
            cx.update(|_, cx| bridge.changed(&mut rig, &changed, &[clip], &view, cx));
            let content = cx.read(|cx| view.read(cx).content().unwrap().clone());
            assert_eq!(content.locked_by.as_deref(), Some("Anna"));
            assert_eq!(content.notes[0].id, id.raw());
            assert_eq!(content.notes[0].key, pitch);
        }
        let before = rig.history().len();
        let error = cx
            .update(|_, cx| {
                bridge.roll_event(
                    &mut rig,
                    &RollEvent::Delete {
                        ids: vec![id.raw()],
                    },
                    &view,
                    cx,
                )
            })
            .unwrap_err();
        assert!(error.contains("Anna") && error.contains("instrument"));
        assert_eq!(rig.history().len(), before);
    }

    #[test]
    fn loop_pass_survives_drag_and_paste_until_a_start_crosses_it() {
        let mut rig = Rig::new("Lee");
        let id = keys(&mut rig);
        rig.edit(|e| e.loop_clips(&[id], Loop::Until(20 * Q)))
            .unwrap();
        let ids = apply(
            &mut rig,
            id,
            0,
            RollEvent::Add {
                start: 3 * Q,
                length: Q,
                key: 60,
                velocity: 90,
            },
        );
        apply(
            &mut rig,
            id,
            0,
            RollEvent::Move {
                ids,
                ticks: 6,
                keys: 0,
            },
        );
        assert_eq!(rig.project().clip(id).unwrap().length, 4 * Q);
        let paste = |notes: Vec<_>| RollEvent::Paste {
            notes: notes.into(),
        };
        apply(&mut rig, id, 7 * Q, paste(vec![note(0, 6 * Q, 61, 90)]));
        assert_eq!(rig.project().clip(id).unwrap().length, 4 * Q);
        apply(
            &mut rig,
            id,
            7 * Q,
            paste(vec![note(0, 6 * Q, 62, 90), note(Q, Q, 63, 90)]),
        );
        assert_eq!(rig.project().clip(id).unwrap().length, 8 * Q);
    }

    #[test]
    fn loop_pass_grows_when_dragged_start_reaches_the_edge() {
        let mut rig = Rig::new("Lee");
        let id = keys(&mut rig);
        rig.edit(|e| e.loop_clips(&[id], Loop::Until(20 * Q)))
            .unwrap();
        let ids = apply(
            &mut rig,
            id,
            0,
            RollEvent::Add {
                start: 3 * Q,
                length: 2 * Q,
                key: 60,
                velocity: 90,
            },
        );
        for event in [
            RollEvent::Move {
                ids: ids.clone(),
                ticks: Q,
                keys: 0,
            },
            RollEvent::Resize {
                ids,
                ticks: Q,
                left: true,
            },
        ] {
            apply(&mut rig, id, 0, event);
            assert_eq!(rig.project().clip(id).unwrap().length, 8 * Q);
            rig.undo(UndoScope::Edits).unwrap();
            assert_eq!(rig.project().clip(id).unwrap().length, 4 * Q);
        }
    }

    #[gpui::test]
    fn loop_pass_menu_allows_a_tail_but_a_new_start_needs_room(cx: &mut TestAppContext) {
        let mut rig = Rig::new("Lee");
        let id = keys(&mut rig);
        let clip = rig.project().clip(id).unwrap().clone();
        rig.edit(|e| {
            e.loop_clips(&[id], Loop::UntilNext)?;
            e.add_midi_clip(clip.track, 8 * Q, Q, "")?;
            e.add_notes(clip.source, &[note(0, 2 * Q, 60, 90)])
        })
        .unwrap();
        let mut bridge = Notes::default();
        let (view, cx) = cx.add_window_view(|_, cx| PianoRoll::new(cx));
        let changed = rig.tick();
        cx.update(|window, cx| {
            bridge.changed(&mut rig, &changed, &[id], &view, cx);
            view.focus_handle(cx).focus(window, cx);
        });
        cx.simulate_keystrokes("cmd-a cmd-c");
        for (head, allowed) in [(7 * Q, true), (8 * Q, false)] {
            rig.seek(head);
            cx.update(|_, cx| bridge.changed(&mut rig, &Changed::default(), &[id], &view, cx));
            cx.run_until_parked();
            assert_eq!(
                cx.update(|w, cx| w.is_action_available(&crate::commands::Paste, cx)),
                allowed
            );
        }
    }

    #[test]
    fn one_step_per_gesture_and_copy_selects_the_new_notes() {
        let mut rig = Rig::new("Ben");
        let clip = keys(&mut rig);
        let source = rig.project().clip(clip).unwrap().source;
        let mut apply = |event| apply(&mut rig, clip, 0, event);
        let original = apply(RollEvent::Add {
            start: 0,
            length: Q,
            key: 60,
            velocity: 75,
        });
        let ids = apply(RollEvent::Copy {
            ids: original.clone(),
            ticks: Q,
            keys: 3,
        });
        assert_ne!(original, ids);
        apply(RollEvent::Move {
            ids: ids.clone(),
            ticks: 100,
            keys: 2,
        });
        apply(RollEvent::Resize {
            ids: ids.clone(),
            left: true,
            ticks: 100,
        });
        apply(RollEvent::Resize {
            ids: ids.clone(),
            left: false,
            ticks: 40,
        });
        apply(RollEvent::Quantize {
            options: Default::default(),
            ids: ids.clone(),
            grid: Q,
        });
        apply(RollEvent::SetVelocity {
            values: vec![(original[0], 80), (ids[0], 90)],
        });
        let notes = rig.project().notes(source);
        assert_eq!(notes[0].velocity, 80);
        let n = notes[1];
        assert_eq!((n.start, n.length, n.key, n.velocity), (Q, Q - 60, 65, 90));
        self::apply(&mut rig, clip, 0, RollEvent::Delete { ids });
        assert_eq!(rig.project().notes(source).len(), 1);
        rig.undo(UndoScope::Edits).unwrap();
        assert_eq!(rig.project().notes(source), notes);
    }

    fn note(start: Ticks, length: Ticks, key: u8, velocity: u8) -> NewNote {
        NewNote {
            start,
            length,
            key,
            velocity,
        }
    }

    fn apply(rig: &mut Rig, id: ClipId, at: Ticks, event: RollEvent) -> Vec<u128> {
        let clip = rig.project().clip(id).unwrap().clone();
        let before = rig.history().len();
        let kept = rig.edit(|e| edit(e, &clip, at, &event)).unwrap();
        assert_eq!(rig.history().len(), before + 1, "{event:?}");
        kept
    }

    #[gpui::test]
    fn cut_and_paste_into_a_looped_alias_during_playback_but_not_recording(
        cx: &mut TestAppContext,
    ) {
        let mut rig = Rig::new("Jo");
        let original = keys(&mut rig);
        let source = rig.project().clip(original).unwrap().source;
        let (track, _) = rig.add_instrument("Strings");
        let alias = rig
            .edit(|e| {
                let alias = e.copy_clips(
                    &[moss_model::ClipTarget {
                        clip: original,
                        track,
                        start: 0,
                    }],
                    true,
                )?[0];
                e.loop_clips(&[alias], Loop::Until(12 * Q))?;
                e.add_notes(source, &[note(Q, Q, 61, 87)])?;
                Ok(alias)
            })
            .unwrap();
        rig.select_track(Some(track));
        let mut bridge = Notes::default();
        let (view, cx) = cx.add_window_view(|_, cx| PianoRoll::new(cx));
        let changed = rig.tick();
        cx.update(|window, cx| {
            bridge.changed(&mut rig, &changed, &[original], &view, cx);
            view.focus_handle(cx).focus(window, cx);
        });
        let mut events = cx.events(&view);
        cx.simulate_keystrokes("cmd-a cmd-x");
        let cut = events.try_recv().unwrap();
        cx.update(|_, cx| bridge.roll_event(&mut rig, &cut, &view, cx))
            .unwrap();
        assert!(rig.project().notes(source).is_empty());
        assert_eq!(rig.editor().undo_label(UndoScope::Edits), Some("Cut Notes"));
        rig.seek(5 * Q);
        cx.update(|_, cx| bridge.changed(&mut rig, &Changed::default(), &[original], &view, cx));
        cx.run_until_parked();
        assert!(cx.update(|w, cx| w.is_action_available(&crate::commands::Paste, cx)));
        rig.play_from(6 * Q);
        let changed = rig.tick();
        cx.update(|_, cx| bridge.changed(&mut rig, &changed, &[alias], &view, cx));
        cx.simulate_keystrokes("cmd-v");
        let paste = events.try_recv().unwrap();
        let head = rig.playhead();
        cx.update(|_, cx| bridge.roll_event(&mut rig, &paste, &view, cx))
            .unwrap();
        assert!(rig.transport().playing);
        assert_eq!(rig.playhead(), head);
        let n = rig.project().notes(source)[0];
        assert_eq!((n.start, n.length, n.key, n.velocity), (2 * Q, Q, 61, 87));
        assert_eq!(
            cx.read(|cx| view.read(cx).selection().to_vec()),
            [n.id.raw()]
        );
        rig.record().unwrap();
        let before = rig.history().len();
        for event in [paste, cut, RollEvent::GoTo(0)] {
            let error = cx
                .update(|_, cx| bridge.roll_event(&mut rig, &event, &view, cx))
                .unwrap_err();
            assert!(error.contains("Stop recording"));
            assert!(rig.transport().recording);
            assert_eq!(rig.history().len(), before);
        }
        rig.cancel_recording();
    }

    #[test]
    fn paste_grows_a_trimmed_window_in_project_bars_or_changes_nothing() {
        let mut rig = Rig::new("Jo");
        let id = keys(&mut rig);
        let track = rig.project().clip(id).unwrap().track;
        rig.edit(|e| {
            e.trim_left(&[(id, 5 * Q)])?;
            e.trim_right(&[(id, 7 * Q)])?;
            e.set_signature(8 * Q, moss_model::TimeSignature::new(3, 4))?;
            e.add_midi_clip(track, 12 * Q, Q, "")
        })
        .unwrap();
        let clip = rig.project().clip(id).unwrap().clone();
        let notes = Arc::from([note(0, Q, 60, 80), note(Q, Q, 64, 57)]);
        let paste = RollEvent::Paste { notes };
        let before = rig.history().len();
        for at in [4 * Q, 9 * Q + 1, MAX_TIME - 1] {
            assert!(rig.edit(|e| edit(e, &clip, at, &paste)).is_err());
            assert!(rig.project().notes(clip.source).is_empty());
            assert_eq!(rig.history().len(), before);
            assert_eq!(rig.project().clip(id), Some(&clip));
        }
        let kept = apply(&mut rig, id, 9 * Q, paste);
        assert_eq!(rig.project().clip(id).unwrap().end(), 11 * Q);
        let added = rig.project().notes(clip.source);
        assert_eq!((added[0].start, added[1].start), (5 * Q, 6 * Q));
        assert_eq!(kept, [added[0].id.raw(), added[1].id.raw()]);
        assert_eq!(rig.undo(UndoScope::Edits).unwrap(), "Paste Notes");
        assert!(rig.project().notes(clip.source).is_empty());
        assert_eq!(rig.project().clip(id), Some(&clip));
    }

    #[test]
    fn a_paste_that_would_extend_an_alias_over_its_neighbour_rolls_back() {
        let mut rig = Rig::new("Jo");
        let id = keys(&mut rig);
        let clip = rig.project().clip(id).unwrap().clone();
        let alias = rig
            .edit(|e| {
                let track = e.add_track(TrackKind::Instrument, "Strings", None)?;
                e.add_midi_clip(track, 4 * Q, Q, "Next")?;
                Ok(e.copy_clips(
                    &[moss_model::ClipTarget {
                        clip: id,
                        track,
                        start: 0,
                    }],
                    true,
                )?[0])
            })
            .unwrap();
        let before = rig.history().len();
        let event = RollEvent::Paste {
            notes: Arc::from([note(0, Q, 60, 90)]),
        };
        assert!(rig.edit(|e| edit(e, &clip, 8 * Q, &event)).is_err());
        assert_eq!(rig.history().len(), before);
        assert!(rig.project().notes(clip.source).is_empty());
        assert_eq!(rig.project().clip(alias).unwrap().end(), 4 * Q);
    }

    #[test]
    fn repeat_rounds_the_span_and_move_preserves_the_gaps_and_ids() {
        let mut rig = Rig::new("Jo");
        let id = keys(&mut rig);
        let source = rig.project().clip(id).unwrap().source;
        let ids = apply(
            &mut rig,
            id,
            4 * Q + 17,
            RollEvent::Paste {
                notes: Arc::from([note(0, Q + 1, 61, 95), note(Q / 2, Q / 4, 60, 70)]),
            },
        );
        let copies = apply(
            &mut rig,
            id,
            0,
            RollEvent::Repeat {
                ids: ids.clone(),
                grid: Q / 2,
            },
        );
        let repeated = rig.project().notes(source);
        assert_eq!(repeated[2].start, 17 + 3 * Q / 2);
        assert_eq!(repeated[3].start, 17 + 2 * Q);
        assert_eq!(repeated[2].velocity, 95);
        assert_eq!(copies, [repeated[2].id.raw(), repeated[3].id.raw()]);
        let moved = apply(
            &mut rig,
            id,
            8 * Q,
            RollEvent::MoveToPlayhead {
                ids: copies.clone(),
            },
        );
        assert_eq!(moved, copies);
        let notes = rig.project().notes(source);
        assert_eq!((notes[2].start, notes[3].start), (4 * Q, 4 * Q + Q / 2));
        assert_eq!(
            rig.undo(UndoScope::Edits).unwrap(),
            "Move Notes to Playhead"
        );
        assert_eq!(rig.project().notes(source), repeated);
        assert_eq!(rig.undo(UndoScope::Edits).unwrap(), "Repeat Notes");
        let originals = rig.project().notes(source);
        apply(
            &mut rig,
            id,
            0,
            RollEvent::Copy {
                ids,
                ticks: Q,
                keys: 1,
            },
        );
        assert_eq!(rig.project().notes(source).len(), 4);
        assert_eq!(rig.undo(UndoScope::Edits).unwrap(), "Copy Notes");
        assert_eq!(rig.project().notes(source), originals);
    }

    #[test]
    fn split_crossing_notes_only_and_join_each_pitch_to_its_furthest_end() {
        let mut rig = Rig::new("Jo");
        let id = keys(&mut rig);
        let source = rig.project().clip(id).unwrap().source;
        let ids = apply(
            &mut rig,
            id,
            4 * Q,
            RollEvent::Paste {
                notes: Arc::from([
                    note(0, 3 * Q, 60, 90),
                    note(0, Q, 64, 40),
                    note(Q + 1, Q, 60, 80),
                    note(0, 2 * Q, 67, 60),
                ]),
            },
        );
        let original = rig.project().notes(source);
        let split = apply(&mut rig, id, 5 * Q, RollEvent::Split { ids });
        let pieces = rig.project().notes(source);
        assert_eq!(split.len(), 6);
        assert_eq!(pieces.iter().filter(|n| n.start == Q).count(), 2);
        assert_eq!(pieces.iter().filter(|n| n.length == Q).count(), 5);
        let joined = apply(&mut rig, id, 0, RollEvent::Join { ids: split });
        assert_eq!(joined.len(), 3);
        assert_eq!(rig.project().notes(source).as_slice(), &original[..3]);
        assert_eq!(rig.undo(UndoScope::Edits).unwrap(), "Join Notes");
        assert_eq!(rig.project().notes(source), pieces);
        assert_eq!(rig.undo(UndoScope::Edits).unwrap(), "Split Notes");
        assert_eq!(rig.project().notes(source), original);
    }

    #[test]
    fn legato_uses_the_next_chord_and_overlaps_only_shorten_the_same_pitch() {
        let mut rig = Rig::new("Jo");
        let id = keys(&mut rig);
        let source = rig.project().clip(id).unwrap().source;
        let ids = apply(
            &mut rig,
            id,
            4 * Q,
            RollEvent::Paste {
                notes: Arc::from([
                    note(0, 3 * Q, 60, 80),
                    note(0, Q / 2, 64, 75),
                    note(Q, Q / 2, 67, 90),
                    note(2 * Q, Q / 4, 60, 70),
                ]),
            },
        );
        let lengths = |rig: &Rig| {
            rig.project()
                .notes(source)
                .iter()
                .map(|n| n.length)
                .collect::<Vec<_>>()
        };
        apply(
            &mut rig,
            id,
            0,
            RollEvent::RemoveOverlaps { ids: ids.clone() },
        );
        assert_eq!(lengths(&rig), [2 * Q, Q / 2, Q / 2, Q / 4]);
        apply(&mut rig, id, 0, RollEvent::ForceLegato { ids });
        assert_eq!(lengths(&rig), [Q, Q, Q, Q / 4]);
        assert_eq!(rig.undo(UndoScope::Edits).unwrap(), "Force Legato");
        assert_eq!(rig.undo(UndoScope::Edits).unwrap(), "Remove Overlaps");
        assert_eq!(lengths(&rig), [3 * Q, Q / 2, Q / 2, Q / 4]);
    }

    #[test]
    fn growing_take_uses_the_trimmed_source_and_only_its_track() {
        let mut rig = Rig::new("Jo");
        let id = keys(&mut rig);
        rig.edit(|e| e.trim_left(&[(id, 5 * Q)])).unwrap();
        let clip = rig.project().clip(id).unwrap();
        let mut take = RecordingPreview {
            track: clip.track,
            start: 5 * Q,
            end: 7 * Q,
            notes: vec![NewNote {
                start: 6 * Q,
                length: Q,
                key: 62,
                velocity: 84,
            }],
            peaks: None,
            first_frame: 0,
            frames: 0,
            pass: 0,
            previous: None,
        };
        assert_eq!(recording_notes(clip, Some(&take))[0].start, 2 * Q);
        take.track = TrackId::from_raw(3);
        assert!(recording_notes(clip, Some(&take)).is_empty());
        assert!(recording_notes(clip, None).is_empty());
    }

    #[gpui::test]
    fn the_piano_roll_keyboard_and_typing_record_on_all_layers(cx: &mut TestAppContext) {
        let mut rig = Rig::new("Lee");
        let tracks = ["Keys", "Pad"].map(|name| rig.add_instrument(name).0);
        for track in tracks {
            rig.arm_track(track, true);
        }
        rig.record().unwrap();
        rig.play_for(std::time::Duration::from_millis(2100));
        let roll = cx.new(PianoRoll::new);
        let mut bridge = Notes::default();
        let press = RollEvent::PreviewOn {
            keyboard: true,
            key: 60,
            velocity: 80,
        };
        cx.update(|cx| bridge.roll_event(&mut rig, &press, &roll, cx).unwrap());
        bridge.typing_event(
            &mut rig,
            &TypingEvent::NoteOn {
                key: 65,
                velocity: 90,
            },
        );
        rig.play_for(std::time::Duration::from_millis(100));
        let release = RollEvent::PreviewOff { key: 60 };
        cx.update(|cx| bridge.roll_event(&mut rig, &release, &roll, cx).unwrap());
        bridge.typing_event(&mut rig, &TypingEvent::NoteOff { key: 65 });
        rig.stop();
        for track in tracks {
            let notes = rig.project().performance(track).notes;
            assert_eq!(notes.iter().map(|n| n.key).collect::<Vec<_>>(), [60, 65]);
        }
    }

    #[gpui::test]
    fn the_keys_of_the_roll_sound_like_the_region_until_a_track_is_armed(cx: &mut TestAppContext) {
        let mut rig = Rig::new("Lee");
        let (keys, _) = rig.add_instrument("Keys");
        let (bass, _) = rig.add_instrument("Bass");
        let verse = rig
            .edit(|e| {
                e.mute_tracks(&[bass], true)?;
                e.add_midi_clip(keys, 4 * Q, 4 * Q, "Verse")
            })
            .unwrap();
        rig.select_track(Some(bass));
        rig.play_for(std::time::Duration::from_millis(200));
        let roll = cx.new(PianoRoll::new);
        let mut bridge = Notes::default();
        let changed = Changed::default();
        cx.update(|cx| bridge.changed(&mut rig, &changed, &[verse], &roll, cx));
        let mut heard = |rig: &mut Rig| {
            let press = RollEvent::PreviewOn {
                keyboard: true,
                key: 60,
                velocity: 100,
            };
            cx.update(|cx| bridge.roll_event(rig, &press, &roll, cx).unwrap());
            let sound = rig.play_for(std::time::Duration::from_millis(300));
            let release = RollEvent::PreviewOff { key: 60 };
            cx.update(|cx| bridge.roll_event(rig, &release, &roll, cx).unwrap());
            rig.play_for(std::time::Duration::from_secs(1));
            sound.iter().fold(0_f32, |peak, s| peak.max(s.abs())) > 0.01
        };
        assert!(heard(&mut rig), "the region is on Keys");
        rig.arm_track(bass, true);
        assert!(!heard(&mut rig), "Bass is played, which is muted");
    }

    #[gpui::test]
    fn changing_track_keeps_the_keys_until_release(cx: &mut TestAppContext) {
        let mut rig = Rig::new("Sal");
        let a = keys(&mut rig);
        let b = keys(&mut rig);
        let first = rig.project().clip(a).unwrap().track;
        let second = rig.project().clip(b).unwrap().track;
        let roll = cx.new(PianoRoll::new);
        let (typing, cx) = cx.add_window_view(MusicalTyping::new);
        let mut events = cx.events(&typing);
        let mut bridge = Notes::default();
        rig.select_track(Some(first));
        let press = || KeyDownEvent {
            keystroke: Keystroke::parse("a").unwrap(),
            is_held: false,
            prefer_character_input: false,
        };
        cx.simulate_event(press());
        bridge.typing_event(&mut rig, &events.try_recv().unwrap());
        assert_ne!(bridge.live.held, 0);
        rig.select_track(Some(second));
        assert_eq!(rig.selected_track(), Some(second));
        assert_ne!(bridge.live.held, 0);
        assert!(events.try_recv().is_err());
        cx.update(|_, cx| bridge.release_all(&mut rig, &roll, Some(&typing), cx));
        assert_eq!(bridge.live.held, 0);
    }

    #[test]
    fn selecting_the_microphone_does_not_release_a_held_note() {
        let mut rig = Rig::new("Sal");
        let (instrument, _) = rig.add_instrument("Keys");
        let voice = rig
            .edit(|e| e.add_track(TrackKind::Audio, "Voice", None))
            .unwrap();
        rig.arm_track(instrument, true);
        let mut bridge = Notes::default();
        rig.select_track(Some(instrument));
        bridge.typing_event(
            &mut rig,
            &TypingEvent::NoteOn {
                key: 60,
                velocity: 80,
            },
        );
        rig.select_track(Some(voice));
        assert_ne!(bridge.live.held, 0);
        assert_eq!(rig.live_track(), Some(instrument));
        bridge.typing_event(&mut rig, &TypingEvent::NoteOff { key: 60 });
        assert_eq!(bridge.live.held, 0);
    }

    #[gpui::test]
    fn overlapping_preview_and_typing_release_once_on_switch(cx: &mut TestAppContext) {
        let (typing, cx) = cx.add_window_view(MusicalTyping::new);
        let mut events = cx.events(&typing);
        let mut live = Live::default();
        let mut sent = Vec::new();
        for key in ["x", "v", "a", "tab", "2"] {
            cx.simulate_event(KeyDownEvent {
                keystroke: Keystroke::parse(key).unwrap(),
                is_held: false,
                prefer_character_input: false,
            });
        }
        while let Ok(event) = events.try_recv() {
            live.typing(event, |e| sent.push(e));
        }
        live.preview(Some((72, 88)), |e| sent.push(e));
        live.release(|e| sent.push(e));
        typing.update(cx, |t, cx| t.release_all(cx));
        while let Ok(event) = events.try_recv() {
            live.typing(event, |e| sent.push(e));
        }
        assert_eq!(
            sent,
            [
                LiveEvent::NoteOn {
                    key: 72,
                    velocity: 105
                },
                LiveEvent::Sustain(true),
                LiveEvent::Bend(1.),
                LiveEvent::NoteOff { key: 72 },
                LiveEvent::Sustain(false),
                LiveEvent::Bend(0.)
            ]
        );
    }
}
