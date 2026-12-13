//! Adapter between the tracks area and the existing Piano Roll. The roll
//! speaks in source ticks, including when editing one half of a split.

use gpui::{Context, Entity, Focusable, Window, prelude::*};
use moss_model::{ClipId, EditError, Editor, NewNote, NoteId, SourceId, TrackKind};

use crate::piano_roll::{PianoRoll, RollContent, RollEvent, RollNote};
use crate::shell::Shell;
use crate::timeline::OpenPianoRoll;
use crate::timeline_paint::colors;
use crate::workspace::Workspace;

pub struct RegionEditor {
    pub view: Entity<PianoRoll>,
    id: ClipId,
}

impl Shell {
    pub fn toggle_roll(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.roll.is_some() {
            self.roll_event(&RollEvent::Close, window, cx);
            return;
        }
        let id = self
            .document
            .read(cx)
            .selected_regions()
            .find(|c| c.kind == TrackKind::Instrument)
            .map(|c| c.id);
        if let Some(id) = id {
            self.open_roll(id, window, cx);
        }
    }

    pub fn open_roll(&mut self, id: ClipId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(data) = content(self.document.read(cx), id) else {
            return;
        };
        let view = cx.new(PianoRoll::new);
        view.update(cx, |roll, cx| roll.set_content(Some(data), cx));
        view.focus_handle(cx).focus(window, cx);
        cx.subscribe_in(&view, window, |this, _, event: &RollEvent, window, cx| {
            this.roll_event(event, window, cx);
        })
        .detach();
        self.roll = Some(RegionEditor { view, id });
        cx.notify();
    }

    pub fn bind_roll(&self, window: &mut Window, cx: &mut Context<Self>) {
        cx.subscribe_in(
            &self.timeline,
            window,
            |this, _, event: &OpenPianoRoll, window, cx| {
                this.open_roll(event.0, window, cx);
            },
        )
        .detach();
    }

    pub fn refresh_roll(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = &self.roll else { return };
        let data = content(self.document.read(cx), editor.id);
        editor
            .view
            .update(cx, |roll, cx| roll.set_content(data, cx));
    }

    fn roll_event(&mut self, event: &RollEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = &self.roll else { return };
        let id = editor.id;
        match event {
            RollEvent::Close => {
                self.roll = None;
                self.timeline.read(cx).focus.clone().focus(window, cx);
                cx.notify();
            }
            RollEvent::GoTo(tick) => self.timeline.update(cx, |t, cx| t.go_to(*tick, cx)),
            // Live audition will be routed with MIDI input in the next shell.
            RollEvent::PreviewOn { .. } | RollEvent::PreviewOff { .. } => {}
            _ => {
                let created = self.document.update(cx, |w, cx| {
                    w.edit(cx, |e| {
                        let source = e
                            .project()
                            .clip(id)
                            .ok_or(EditError::NoSuchClip(id))?
                            .source;
                        apply(e, source, event)
                    })
                });
                if let Some(notes) = created
                    && !notes.is_empty()
                {
                    let view = editor.view.clone();
                    cx.defer(move |cx| {
                        let ids: Vec<_> = notes.iter().map(|n| n.raw()).collect();
                        view.update(cx, |roll, cx| roll.select(ids, cx));
                    });
                }
            }
        }
    }
}

fn content(w: &Workspace, id: ClipId) -> Option<RollContent> {
    let p = w.project();
    let c = p.clip(id)?;
    if c.kind != TrackKind::Instrument {
        return None;
    }
    let t = p.track(c.track)?;
    let index = p
        .tracks_in_order()
        .iter()
        .position(|track| track.id == t.id)?;
    let notes = p
        .notes(c.source)
        .iter()
        .map(|n| RollNote {
            id: n.id.raw(),
            start: n.start,
            length: n.length,
            key: n.key,
            velocity: n.velocity,
        })
        .collect();
    Some(RollContent {
        id: c.id.raw(),
        name: if c.name.is_empty() {
            t.name.clone()
        } else {
            c.name.clone()
        },
        color: colors(index, c.colour.or(t.colour), c.muted).wave,
        region: (c.start, c.end()),
        offset: c.to_timeline(0),
        notes,
        bars: p.bars().clone(),
        locked_by: w.notes_locked_by(c.source).map(|owner| {
            p.person(owner)
                .map_or_else(|| "another person".into(), |person| person.name.clone())
        }),
    })
}

fn apply(e: &mut Editor, source: SourceId, event: &RollEvent) -> Result<Vec<NoteId>, EditError> {
    let ids_for = |ids: &[u128]| {
        ids.iter()
            .copied()
            .map(NoteId::from_raw)
            .collect::<Vec<_>>()
    };
    match event {
        RollEvent::Add {
            start,
            length,
            key,
            velocity,
        } => {
            return e.add_notes(
                source,
                &[NewNote {
                    start: *start,
                    length: *length,
                    key: *key,
                    velocity: *velocity,
                }],
            );
        }
        RollEvent::Move { ids, ticks, keys } => {
            e.move_notes(source, &ids_for(ids), *ticks, i32::from(*keys))?
        }
        RollEvent::Transpose { ids, semitones } => {
            e.move_notes(source, &ids_for(ids), 0, i32::from(*semitones))?
        }
        RollEvent::Delete { ids } => e.delete_notes(source, &ids_for(ids))?,
        RollEvent::Quantize { ids, grid } => e.quantize_notes(source, &ids_for(ids), *grid, 1.)?,
        RollEvent::Resize {
            ids,
            ticks,
            left: false,
        } => e.resize_notes(source, &ids_for(ids), *ticks)?,
        RollEvent::Copy { ids, ticks, keys } => {
            let original = e.project().notes(source);
            let copies: Vec<_> = original
                .iter()
                .filter(|n| ids.binary_search(&n.id.raw()).is_ok())
                .map(|n| NewNote {
                    start: n.start + ticks,
                    length: n.length,
                    key: n.key.saturating_add_signed(*keys),
                    velocity: n.velocity,
                })
                .collect();
            return e.add_notes(source, &copies);
        }
        RollEvent::Resize {
            ids,
            ticks,
            left: true,
        } => {
            let original = e.project().notes(source);
            let notes: Vec<_> = original
                .iter()
                .filter(|n| ids.binary_search(&n.id.raw()).is_ok())
                .map(|n| moss_model::Note {
                    start: n.start + ticks,
                    length: n.length - ticks,
                    ..*n
                })
                .collect();
            e.change_notes(source, &notes, "Resize Notes")?;
        }
        RollEvent::SetVelocity { values } => {
            let original = e.project().notes(source);
            let notes: Vec<_> = original
                .iter()
                .filter_map(|n| {
                    let index = values.binary_search_by_key(&n.id.raw(), |v| v.0).ok()?;
                    Some(moss_model::Note {
                        velocity: values[index].1,
                        ..*n
                    })
                })
                .collect();
            e.change_notes(source, &notes, "Change Velocity")?;
        }
        _ => {}
    }
    Ok(Vec::new())
}
