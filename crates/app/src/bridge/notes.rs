//! One roll per window. The timeline supplies the selection in selection order.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use gpui::{App, Entity, rgb};
use moss_model::{
    Clip, ClipId, EditError, Editor, NewNote, Note, NoteId, SourceId, TrackId, TrackKind,
};
use moss_session::{Changed, LiveEvent, RecordingPreview, Session, SessionError};

use crate::musical_typing::{MusicalTyping, TypingEvent};
use crate::piano_roll::{PianoRoll, RollContent, RollEvent, RollNote};
use crate::theme;

#[derive(Default)]
pub struct Notes {
    region: Option<(ClipId, SourceId)>,
    source_notes: Option<Arc<Vec<Note>>>,
    track: Option<TrackId>,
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
        typing: Option<&Entity<MusicalTyping>>,
        cx: &mut App,
    ) {
        if self.track != session.selected_track() {
            self.release_all(session, roll, typing, cx);
            self.track = session.selected_track();
        }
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
            let notes = recording_notes(clip, session.recording());
            roll.update(cx, |roll, cx| roll.set_recording(notes, cx));
        }
        if switched || changed.transport {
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
        let old = roll.read(cx).content();
        let Some(clip) = clip else {
            self.source_notes = None;
            if old.is_some() {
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
        let region = (clip.start, clip.end());
        let offset = clip.to_timeline(0);
        // Both as in the tracks area.
        let tracks = project.tracks_in_order();
        let row = tracks.iter().position(|track| track.id == clip.track);
        let row = row.unwrap_or(0);
        let track = tracks.get(row);
        let color = clip
            .colour
            .or_else(|| track?.colour)
            .map_or_else(|| theme::track(row).wave, |c| rgb(c).into());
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
        if same_notes
            && old.is_some_and(|c| {
                c.id == clip.id.raw()
                    && &c.name == name
                    && c.region == region
                    && c.offset == offset
                    && c.locked_by == locked_by
                    && c.color == color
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
        let content = RollContent {
            id: clip.id.raw(),
            name: name.clone(),
            color,
            region,
            offset,
            notes: display,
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
            r.set_playhead(tick, session.transport().playing);
            cx.notify();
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
        match *event {
            RollEvent::GoTo(tick) => {
                session.seek(tick);
                self.frame(session, roll, cx);
            }
            RollEvent::PreviewOn { key, velocity } => self
                .live
                .preview(Some((key, velocity)), |e| session.play_live(e)),
            RollEvent::Close | RollEvent::PreviewOff { .. } => {
                self.live.preview(None, |e| session.play_live(e))
            }
            _ => {
                let Some((id, source)) = self
                    .region
                    .filter(|(id, s)| session.project().clip(*id).is_some_and(|c| c.source == *s))
                else {
                    return Err("Select a MIDI region to edit its notes.".into());
                };
                let selection = session
                    .edit(|editor| edit(editor, source, event))
                    .map_err(|e| SessionError::from(e).to_string())?;
                self.refresh(session, session.project().clip(id), roll, cx);
                roll.update(cx, |r, cx| r.select(selection, cx));
            }
        }
        Ok(())
    }

    pub fn typing_event(&mut self, session: &mut Session, event: &TypingEvent) {
        self.live.typing(*event, |e| session.play_live(e));
    }

    /// Release notes on the old instrument before session routing changes.
    pub fn select_track(
        &mut self,
        session: &mut Session,
        track: Option<TrackId>,
        roll: &Entity<PianoRoll>,
        typing: Option<&Entity<MusicalTyping>>,
        cx: &mut App,
    ) {
        if session.selected_track() != track {
            self.release_all(session, roll, typing, cx);
            session.select_track(track);
            self.track = track;
        }
    }

    /// Use before switching live tracks or closing the window. Queued view
    /// releases are harmless even if GPUI delivers them on the new track.
    pub fn release_all(
        &mut self,
        session: &mut Session,
        roll: &Entity<PianoRoll>,
        typing: Option<&Entity<MusicalTyping>>,
        cx: &mut App,
    ) {
        self.live.release(|e| session.play_live(e));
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

fn edit(editor: &mut Editor, source: SourceId, event: &RollEvent) -> Result<Vec<u128>, EditError> {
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
            return editor
                .group("Copy Notes", |e| e.add_notes(source, &copies))
                .map(raw);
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
        RollEvent::Quantize { ids, grid } => {
            editor.quantize_notes(source, &model_ids(ids), *grid, 1.)?;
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
    use gpui::{AppContext, KeyDownEvent, Keystroke, Modifiers, TestAppContext, point, px, size};
    use moss_model::{Device, Loop, Person, PersonId, TICKS_PER_QUARTER as Q, UndoScope};

    fn keys(rig: &mut Rig) -> ClipId {
        rig.edit(|e| {
            let track = e.add_track(TrackKind::Instrument, "Keys", None)?;
            e.add_midi_clip(track, 4 * Q, 4 * Q, "Verse")
        })
        .unwrap()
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
        cx.update(|_, cx| bridge.changed(&mut rig, &changed, &[id, other], &view, None, cx));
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
        cx.update(|_, cx| bridge.changed(&mut rig, &changed, &[id], &view, None, cx));
        assert_eq!(
            cx.read(|cx| view.read(cx).content().unwrap().notes[0].key),
            note.key
        );
        cx.update(|_, cx| bridge.changed(&mut rig, &Changed::default(), &[], &view, None, cx));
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
        cx.update(|_, cx| bridge.changed(&mut rig, &changed, &[id], &view, None, cx));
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
            cx.update(|_, cx| bridge.changed(&mut rig, &changed, &[clip], &view, None, cx));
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
    fn one_step_per_gesture_and_copy_selects_the_new_notes() {
        let mut rig = Rig::new("Ben");
        let clip = keys(&mut rig);
        let source = rig.project().clip(clip).unwrap().source;
        let mut apply = |event| {
            let before = rig.history().len();
            let ids = rig.edit(|e| edit(e, source, &event)).unwrap();
            assert_eq!(rig.history().len(), before + 1);
            ids
        };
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
        rig.edit(|e| edit(e, source, &RollEvent::Delete { ids }))
            .unwrap();
        assert_eq!(rig.project().notes(source).len(), 1);
        rig.undo(UndoScope::Edits).unwrap();
        assert_eq!(rig.project().notes(source), notes);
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
        };
        assert_eq!(recording_notes(clip, Some(&take))[0].start, 2 * Q);
        take.track = TrackId::from_raw(3);
        assert!(recording_notes(clip, Some(&take)).is_empty());
        assert!(recording_notes(clip, None).is_empty());
    }

    #[gpui::test]
    fn changing_track_clears_both_the_keys_and_the_live_state(cx: &mut TestAppContext) {
        let mut rig = Rig::new("Sal");
        let a = keys(&mut rig);
        let b = keys(&mut rig);
        let first = rig.project().clip(a).unwrap().track;
        let second = rig.project().clip(b).unwrap().track;
        let roll = cx.new(PianoRoll::new);
        let (typing, cx) = cx.add_window_view(MusicalTyping::new);
        let mut events = cx.events(&typing);
        let mut bridge = Notes::default();
        cx.update(|_, cx| bridge.select_track(&mut rig, Some(first), &roll, Some(&typing), cx));
        let press = || KeyDownEvent {
            keystroke: Keystroke::parse("a").unwrap(),
            is_held: false,
            prefer_character_input: false,
        };
        cx.simulate_event(press());
        bridge.typing_event(&mut rig, &events.try_recv().unwrap());
        assert_ne!(bridge.live.held, 0);
        cx.update(|_, cx| bridge.select_track(&mut rig, Some(second), &roll, Some(&typing), cx));
        assert_eq!(rig.selected_track(), Some(second));
        assert_eq!(bridge.live.held, 0);
        assert_eq!(events.try_recv().unwrap(), TypingEvent::NoteOff { key: 60 });
        cx.simulate_event(press());
        bridge.typing_event(&mut rig, &events.try_recv().unwrap());
        assert_ne!(bridge.live.held, 0);
        cx.update(|_, cx| bridge.release_all(&mut rig, &roll, Some(&typing), cx));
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
