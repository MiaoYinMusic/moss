//! The buttons follow the last readable value of the text field.

use gpui::{Context, Div, Window, div, prelude::*, px};
use moss_project_model::{
    Chord, ChordKind, ChordSpan, EditError, Editor, Extension, KeySignature, MAX_TIME, NoteName,
    Project, Ticks,
};
use moss_ui_kit::words::{self, Text};

use super::Subject;
use crate::project_window::ProjectWindow;
use crate::timeline::Timeline;
use crate::timeline::global_tracks::Selected;
use crate::timeline::grid::Snap;
use crate::{widgets, widgets::theme};

#[derive(Clone, Copy)]
pub(super) enum Music {
    None,
    Time {
        start: Ticks,
        existing: bool,
    },
    Key {
        start: Ticks,
        existing: bool,
        key: KeySignature,
        transpose: bool,
    },
    Chord {
        span: ChordSpan,
        chord: Chord,
        /// Only confirmation writes the proposed length.
        after: Option<Ticks>,
    },
}

impl Music {
    pub fn key(start: Ticks, project: &Project) -> Self {
        Self::Key {
            start,
            existing: project.keys().starting_at(start).is_some(),
            key: project.keys().at(start),
            transpose: true,
        }
    }

    pub fn chord(span: ChordSpan, propose: bool, t: &Timeline, project: &Project) -> Self {
        let after = propose.then(|| {
            let bar = project.bars().at(span.end());
            let length = match t.grid.snap {
                Snap::Smart | Snap::Bar => bar.end - bar.start,
                _ => t.grid.step(bar.signature, t.viewport.ticks_per_px()),
            };
            length.min(MAX_TIME - span.end())
        });
        Self::Chord {
            span,
            chord: span.chord,
            after,
        }
    }

    pub fn chord_start(self) -> Option<Ticks> {
        match self {
            Self::Chord { span, after, .. } => Some(if after.is_some() {
                span.end()
            } else {
                span.start
            }),
            _ => None,
        }
    }

    pub fn width(self) -> f32 {
        match self {
            Self::Chord { .. } => 656.0,
            Self::Key { .. } => 576.0,
            _ => 340.0,
        }
    }

    fn refresh(&mut self, project: &Project) -> bool {
        match self {
            Self::None => true,
            Self::Time { start, existing } => {
                !*existing || project.bars().signature_at(*start).is_some()
            }
            Self::Key {
                start, existing, ..
            } => !*existing || project.keys().starting_at(*start).is_some(),
            Self::Chord { span, .. } => {
                let here = project.chord_at(span.start).filter(|c| c.id == span.id);
                let Some(current) =
                    here.or_else(|| project.chords().iter().find(|c| c.id == span.id))
                else {
                    return false;
                };
                *span = *current;
                true
            }
        }
    }
}

// A neighbour may have arrived while the proposal was open.
fn put_after(editor: &mut Editor, at: Ticks, length: Ticks, chord: Chord) -> Result<(), EditError> {
    let list = editor.project().chords();
    let next = list.get(list.partition_point(|c| c.start < at));
    if let Some(c) = next
        && c.start == at
    {
        return editor.set_chord(c.id, chord);
    }
    let room = next.map_or(MAX_TIME, |c| c.start) - at;
    editor
        .add_chord(at, Some(length.min(room)), chord)
        .map(drop)
}

fn has_chords(project: &Project, start: Ticks) -> bool {
    let chords = project.chords();
    let next = project.keys().next_after(start).unwrap_or(MAX_TIME);
    chords
        .get(chords.partition_point(|c| c.start < start))
        .is_some_and(|c| c.start < next)
}

impl ProjectWindow {
    /// The field stays open when somebody deletes what it is about. Otherwise the
    /// next letters would be key commands.
    pub fn check_entry(&mut self, cx: &mut Context<Self>) {
        let Some(entry) = &mut self.entry else { return };
        let w = self.document.read(cx);
        if w.is_closed() {
            return;
        }
        entry.gone = (!entry.music.refresh(w.project())).then_some(match entry.subject {
            Subject::After { .. } => n!("The chord before this one was deleted."),
            Subject::Chord { .. } => n!("This chord was deleted."),
            Subject::Key { .. } => n!("This key signature is no longer here."),
            _ => n!("This time signature is no longer here."),
        });
    }

    pub(super) fn update_music(&mut self, cx: &mut Context<Self>) {
        let Some(entry) = &mut self.entry else { return };
        let field = &entry.field;
        let text = field.read(cx).text();
        let valid = match &mut entry.music {
            Music::Chord { chord, .. } => Chord::parse(text).map(|c| *chord = c),
            Music::Key { key, .. } => KeySignature::parse(text).map(|k| *key = k),
            _ => return,
        };
        if valid.is_none() {
            field.update(cx, |f, cx| {
                f.is_wrong = true;
                cx.notify();
            });
        }
        cx.notify();
    }

    pub(super) fn confirm_key(&mut self, text: &str, cx: &mut Context<Self>) -> bool {
        let Some(Music::Key {
            start, transpose, ..
        }) = self.entry.as_ref().map(|e| e.music)
        else {
            return false;
        };
        let Some(key) = KeySignature::parse(text) else {
            return false;
        };
        let project = self.document.read(cx).project();
        if project.keys().chosen_at(start) == Some(key) {
            return true;
        }
        self.document
            .update(cx, |w, cx| {
                w.edit(cx, |e| e.set_key(start, Some(key), transpose))
            })
            .is_some()
    }

    fn extend_chord(&mut self, span: ChordSpan, length: Ticks, cx: &mut Context<Self>) -> bool {
        if self.document.read(cx).project().chords().last() != Some(&span) {
            return true;
        }
        self.document
            .update(cx, |w, cx| {
                w.edit(cx, |e| {
                    e.resize_chord(span.id, span.start, (span.end() + length).min(MAX_TIME))
                })
            })
            .is_some()
    }

    pub(super) fn confirm_chord(
        &mut self,
        forward: Option<bool>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.check_entry(cx);
        let Some(entry) = self.entry.as_ref().filter(|e| e.gone.is_none()) else {
            return;
        };
        let Music::Chord { span, after, .. } = entry.music else {
            return;
        };
        let Some(chord) = Chord::parse(entry.field.read(cx).text()) else {
            return;
        };
        // Compare with what we opened, even if the chord has since moved or changed.
        let changed = chord.symbol() != entry.proposed;
        let at = if changed && after.is_some() {
            span.end()
        } else {
            span.start
        };
        if changed {
            let saved = self.document.update(cx, |w, cx| {
                w.edit(cx, |e| match after {
                    Some(length) => put_after(e, at, length, chord),
                    None => e.set_chord(span.id, chord),
                })
            });
            if saved.is_none() {
                return;
            }
        } else if let Some(length) = after
            && forward != Some(false)
            && chord == span.chord
            && !self.extend_chord(span, length, cx)
        {
            return;
        }
        self.close_entry(window, cx);
        let back_to_previous = after.is_some() && !changed;
        self.next_chord(at, forward, back_to_previous, window, cx);
    }

    fn next_chord(
        &mut self,
        at: Ticks,
        forward: Option<bool>,
        back_to_previous: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let list = self.document.read(cx).project().chords();
        let index = list.partition_point(|c| c.start < at);
        let Some(current) = list.get(index) else {
            return;
        };
        let (id, propose) = match forward {
            Some(true) => match list.get(index + 1) {
                Some(next) => (next.id, false),
                None if current.end() < MAX_TIME => (current.id, true),
                None => return,
            },
            Some(false) if !back_to_previous => (list[index.saturating_sub(1)].id, false),
            _ => (current.id, false),
        };
        self.timeline.update(cx, |t, cx| {
            t.select_global(Selected::Chords([id].into()), cx)
        });
        if forward.is_some() {
            let subject = if propose {
                Subject::After { id }
            } else {
                Subject::Chord { id }
            };
            self.open_entry(subject, true, window, cx);
        }
    }

    fn put_symbol(&mut self, text: String, cx: &mut Context<Self>) {
        if let Some(entry) = &self.entry {
            entry.field.update(cx, |f, cx| f.set_value(text, true, cx));
        }
    }

    pub(super) fn music_buttons(&self, music: Music, cx: &mut Context<Self>) -> Option<Div> {
        let project = self.document.read(cx).project();
        match music {
            Music::Key {
                start,
                key,
                transpose,
                ..
            } => {
                let keys = KeySignature::all().filter(|k| k.is_minor() == key.is_minor());
                let tonics = keys.map(|k| (Label::Name(note(k.tonic())), k == key, k.to_string()));
                let modes = [(n!("Major"), false), (n!("Minor"), true)].map(|(name, minor)| {
                    let tonic = key.tonic();
                    let other = KeySignature::all()
                        .filter(|k| {
                            k.is_minor() == minor && k.tonic().pitch_class() == tonic.pitch_class()
                        })
                        .min_by_key(|k| (k.tonic() != tonic, k.fifths().abs()))
                        .unwrap_or(key);
                    (
                        Label::Text(name),
                        key.is_minor() == minor,
                        other.to_string(),
                    )
                });
                let transpose_chords = has_chords(project, start);
                let mode = row(n!("Mode"), "music", modes, cx).when(transpose_chords, |line| {
                    line.child(
                        widgets::checkbox("transpose-chords", transpose)
                            .ml_3()
                            .child(t!("Transpose Chords"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(entry) = &mut this.entry
                                    && let Music::Key { transpose, .. } = &mut entry.music
                                {
                                    *transpose = !*transpose;
                                    cx.notify();
                                }
                            })),
                    )
                });
                Some(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(row(n!("Key"), "music", tonics, cx))
                        .child(mode),
                )
            }
            Music::Chord { chord, .. } => {
                let key = project.keys().at(music.chord_start()?);
                Some(chord_buttons(key, chord, cx))
            }
            _ => None,
        }
    }
}

fn note(n: NoteName) -> String {
    n.to_string().replace('#', "♯").replace('b', "♭")
}

fn chord_buttons(key: KeySignature, chord: Chord, cx: &mut Context<ProjectWindow>) -> Div {
    use ChordKind::*;
    let notes = (0..12).map(|pitch| key.spell(pitch));
    let other = [1, 3, 6, 8, 10].map(|pitch| {
        let fifths = if key.spell(pitch).accidental > 0 {
            -5
        } else {
            5
        };
        KeySignature::new(fifths, false).unwrap().spell(pitch)
    });
    let spelled = |note: NoteName, selected: NoteName| {
        if note.pitch_class() == selected.pitch_class() {
            selected
        } else {
            note
        }
    };
    let roots = notes
        .clone()
        .map(|n| {
            if [1, 3, 6, 8, 10].contains(&n.pitch_class()) {
                n
            } else {
                spelled(n, chord.root)
            }
        })
        .chain(other)
        .map(|root| {
            (
                Label::Name(note(root)),
                root == chord.root,
                Chord { root, ..chord }.symbol(),
            )
        });
    let kinds = [
        ("maj", Major),
        ("m", Minor),
        ("aug", Augmented),
        ("dim", Diminished),
        ("sus4", Sus4),
        ("sus2", Sus2),
        ("5", Power),
    ]
    .map(|(name, kind)| {
        (
            Label::Name(name.to_owned()),
            kind == chord.kind,
            Chord { kind, ..chord }.symbol(),
        )
    });
    let extensions = Extension::ALL.map(|ext| {
        let old = chord.extensions;
        let on = old.has(ext);
        let extensions = if on { old.without(ext) } else { old.with(ext) };
        (
            Label::Name(ext.name().replace('#', "♯").replace('b', "♭")),
            on,
            Chord {
                extensions,
                ..chord
            }
            .symbol(),
        )
    });
    let bass_notes = notes.map(|n| Some(chord.bass.map_or(n, |b| spelled(n, b))));
    let bass = std::iter::once(None).chain(bass_notes).map(|bass| {
        (
            bass.map_or(Label::Text(n!("None")), |bass| Label::Name(note(bass))),
            bass == chord.bass,
            Chord { bass, ..chord }.symbol(),
        )
    });
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(row(n!("Root"), "", roots, cx))
        .child(row(n!("Type"), "", kinds, cx))
        .child(row(n!("Extensions"), "", extensions, cx))
        .child(row(n!("Bass"), "", bass, cx))
}

/// What a button says.
enum Label {
    /// The same in every language, such as the name of a note.
    Name(String),
    Text(Text),
}

/// `context` belongs to the name, as in `t!`.
fn row(
    name: Text,
    context: &str,
    values: impl IntoIterator<Item = (Label, bool, String)>,
    cx: &mut Context<ProjectWindow>,
) -> Div {
    let buttons = values.into_iter().map(|(label, on, value)| {
        let (english, shown) = match label {
            Label::Name(name) => (name.clone(), name),
            Label::Text(text) => (text.0.to_owned(), text.look_up().to_owned()),
        };
        let width = if english.chars().count() > 2 {
            45.0
        } else {
            28.0
        };
        widgets::toggle(format!("{}-{english}", name.0), shown, on)
            .px(px(1.0))
            .w(px(width))
            .text_size(px(12.0))
            .on_click(cx.listener(move |this, _, _, cx| this.put_symbol(value.clone(), cx)))
    });
    div()
        .flex()
        .items_center()
        .gap(px(3.0))
        .child(
            div()
                .w(px(74.0))
                .flex_none()
                .text_xs()
                .text_color(theme::text_dim())
                .child(words::text(context, name.0)),
        )
        .children(buttons)
}
