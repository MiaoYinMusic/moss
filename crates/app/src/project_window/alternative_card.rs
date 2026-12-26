//! The card at a tab: what an alternative is, before somebody opens it. It comes when the
//! pointer rests, and goes with the first press or when the pointer goes on.

use std::rc::Rc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui::{
    Anchor, App, Bounds, Context, FontWeight, Hitbox, HitboxBehavior, IntoElement, MouseDownEvent,
    MouseExitEvent, MouseMoveEvent, SharedString, Task, Window, anchored, canvas, deferred, div,
    point, prelude::*, px, relative,
};
use moss_project_model::{Alternative, ChangeId, Editor};

use super::ProjectWindow;
use super::alternative_pictures::{Known, rows_of};
use super::alternatives::small;
use super::history_panel::file_time;
use crate::musical_time::short_number;
use crate::song_picture::{Picture, Scale, counted};
use crate::timeline::grid::bars_apart;
use crate::widgets::Floating;
use crate::{widgets, widgets::theme};

/// How long the pointer rests on a tab.
pub(crate) const REST: Duration = Duration::from_millis(500);
const WIDTH: f32 = 364.0;
const PICTURE: f32 = 88.0;
/// Below the tab.
const DISTANCE: f32 = 6.0;

pub enum Card {
    /// It comes if the pointer stays there.
    Waiting { _rest: Task<()> },
    /// With the time of the last change.
    Shown(SharedString),
    /// A button was pressed. The next one comes when the pointer has left the tab.
    Gone,
}

pub fn last_change(editor: &Editor, id: ChangeId) -> SharedString {
    let time = Duration::from_millis(editor.last_change(id).unix_ms());
    file_time(UNIX_EPOCH + time, Some(SystemTime::now())).into()
}

/// How it differs from Main, as far as a few words can say it.
fn difference(it: &Picture, main: &Picture) -> Option<String> {
    let steady = |it: &Picture| (it.tempo.0 == it.tempo.1).then_some(it.tempo.0.get());
    let tempo = steady(it).zip(steady(main)).map_or(0.0, |(a, b)| a - b);
    // Bars of another length cannot be compared.
    let bars = match it.bars == main.bars {
        true => it.bar_count - main.bar_count,
        false => 0,
    };
    let tracks = it.tracks as i64 - main.tracks as i64;
    let count = |by: i64, thing| counted(by.unsigned_abs() as usize, thing);
    let word = |is_more, more, less| if is_more { more } else { less };
    let bpm = short_number(tempo.abs());
    let parts = [
        (bpm != "0").then(|| format!("{bpm} BPM {}", word(tempo > 0.0, "faster", "slower"))),
        (bars != 0).then(|| {
            format!(
                "{} {}",
                count(bars, "bar"),
                word(bars > 0, "longer", "shorter")
            )
        }),
        (tracks != 0).then(|| {
            format!(
                "{} {}",
                count(tracks, "track"),
                word(tracks > 0, "more", "fewer")
            )
        }),
    ];
    let parts: Vec<_> = parts.into_iter().flatten().collect();
    let than = parts.split_last().map(|(last, before)| match before {
        [] => format!("{last} than Main"),
        _ => format!("{} and {last} than Main", before.join(", ")),
    });
    let keys = it.key_text().zip(main.key_text());
    match (keys.filter(|(it, main)| it != main), than) {
        (Some((key, _)), Some(than)) => Some(format!("In {key}, {than}")),
        (Some((key, main)), None) => Some(format!("In {key} instead of {main}")),
        (None, than) => than,
    }
}

/// With all bars in the width of the card.
fn picture(it: &Rc<Known>, main: Option<&Rc<Known>>) -> impl IntoElement + use<> {
    let it = it.clone();
    let rows = rows_of(main.into_iter().chain([&it]).map(|it| &it.picture));
    let paint = move |place: Bounds<_>, (), window: &mut Window, _: &mut App| {
        const LINES: f64 = 36.0;
        let (song, width) = (&it.picture, place.size.width);
        let ticks_per_px = song.width as f64 / f64::from(width);
        let lines = bars_apart(&song.bars, song.width, LINES, ticks_per_px)
            .map(|bar| place.left() + width * (bar.start as f64 / song.width as f64) as f32);
        let scale = Scale::of_bars(place.left(), width);
        it.paint(place, &rows, &scale, lines.skip(1), window);
    };
    canvas(|_, _, _| (), paint).w_full().h(px(PICTURE))
}

impl ProjectWindow {
    /// Follows the pointer. It takes no event away from anybody.
    pub(super) fn watch_tab(&self, id: ChangeId, cx: &Context<Self>) -> impl IntoElement + use<> {
        let shell = cx.weak_entity();
        let tab = |bounds, window: &mut Window, _: &mut App| {
            window.insert_hitbox(bounds, HitboxBehavior::Normal)
        };
        let watch = move |_, tab: Hitbox, window: &mut Window, _: &mut App| {
            let point_at = Rc::new(move |is_over, is_pressed, cx: &mut App| {
                // The window may be closing.
                let _ = shell.update(cx, |this, cx| this.point_at(id, is_over, is_pressed, cx));
            });
            let (pressed, left, over) = (point_at.clone(), point_at.clone(), tab.clone());
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                if phase.capture() {
                    point_at(tab.is_hovered(window), event.pressed_button.is_some(), cx);
                }
            });
            window.on_mouse_event(move |_: &MouseDownEvent, phase, window, cx| {
                if phase.capture() {
                    pressed(over.is_hovered(window), true, cx);
                }
            });
            window.on_mouse_event(move |_: &MouseExitEvent, _, _, cx| left(false, false, cx));
        };
        canvas(tab, watch).absolute().inset_0()
    }

    fn point_at(&mut self, id: ChangeId, is_over: bool, is_pressed: bool, cx: &mut Context<Self>) {
        let card = self.title_row.card.as_ref().filter(|(tab, _)| *tab == id);
        let card = card.map(|(_, card)| card);
        let is_shown = matches!(card, Some(Card::Shown(_)));
        match (is_over, card) {
            (false, None) | (true, Some(Card::Gone)) => return,
            (false, Some(_)) => self.title_row.card = None,
            (true, _) if is_pressed => self.title_row.card = Some((id, Card::Gone)),
            (true, Some(Card::Shown(_))) => return,
            (true, _) => {
                let rest = cx.background_executor().timer(REST);
                let show = cx.spawn(async move |this, cx| {
                    rest.await;
                    let _ = this.update(cx, |this, cx| this.show_card(id, cx));
                });
                self.title_row.card = Some((id, Card::Waiting { _rest: show }));
            }
        }
        if is_shown {
            cx.notify();
        }
    }

    fn show_card(&mut self, id: ChangeId, cx: &mut Context<Self>) {
        let time = last_change(self.document.read(cx).session().editor(), id);
        self.title_row.card = Some((id, Card::Shown(time)));
        self.alternatives.update(cx, |it, _| it.want());
        cx.notify();
    }

    pub(super) fn render_card(
        &self,
        it: &Alternative,
        cx: &Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let (_, Card::Shown(time)) = self
            .title_row
            .card
            .as_ref()
            .filter(|(id, _)| *id == it.id)?
        else {
            return None;
        };
        if self.has_menu(cx) || self.has_dialog(cx) {
            return None;
        }
        let pictures = self.alternatives.read(cx);
        let (known, main) = (pictures.get(it.id), pictures.get(ChangeId::MAIN));
        let difference = known
            .zip(main)
            .and_then(|(it, main)| difference(&it.picture, &main.picture));
        let time = small(time.clone()).flex_none().text_size(px(11.0));
        let name = div()
            .flex()
            .items_baseline()
            .gap_3()
            .child(div().flex_1().min_w_0().child(it.name.clone()))
            .child(time.font_weight(FontWeight::NORMAL));
        let facts = known.map(|it| {
            let song = &it.picture;
            let facts = [Some(song.tempo_text()), song.key_text()];
            let facts = facts.into_iter().flatten();
            let facts: Vec<_> = facts
                .chain([song.length_text(), song.tracks_text()])
                .collect();
            small(facts.join("  ·  "))
        });
        let card = div()
            .debug_selector(|| "alternative-card".into())
            .relative()
            .w(px(WIDTH))
            .p(px(11.0))
            // The line of the name brings some room of its own.
            .pt(px(7.0))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .floating()
            .text_size(px(13.0))
            .text_color(theme::text())
            .font_weight(FontWeight::NORMAL)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(name.font_weight(FontWeight::SEMIBOLD))
                    .children(difference.map(|text| {
                        widgets::text("alternative-difference", text).text_size(px(12.0))
                    })),
            )
            .children(known.map(|it| picture(it, main)))
            .children(facts);
        let card = widgets::findable(card, "alternative-card", it.name.clone());
        let card = anchored()
            .anchor(Anchor::TopCenter)
            .offset(point(px(0.0), px(DISTANCE)))
            .snap_to_window_with_margin(px(8.0))
            .child(card);
        let place = div().absolute().left(relative(0.5)).top_full();
        Some(place.child(deferred(card).priority(1)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::presenters::support::Rig;
    use moss_project_model::{
        Bpm, EditError, KeySignature, TICKS_PER_WHOLE as BAR, TimeSignature, TrackKind,
    };

    fn song(edit: impl FnOnce(&mut Editor) -> Result<(), EditError>) -> Picture {
        let mut rig = Rig::new("Song");
        rig.edit(|e| {
            let track = e.add_track(TrackKind::Instrument, "Keys", None)?;
            e.add_midi_clip(track, 0, 8 * BAR, "")?;
            edit(e)
        })
        .unwrap();
        Picture::of(rig.project(), None)
    }

    #[test]
    fn it_says_in_one_line_how_a_song_differs_from_main() {
        let main = song(|e| e.set_key(0, KeySignature::new(-1, true), false));
        let says = |edit: fn(&mut Editor) -> Result<(), EditError>| difference(&song(edit), &main);
        let minor = |e: &mut Editor| e.set_key(0, KeySignature::new(-1, true), false);
        assert_eq!(
            says(|_| Ok(())),
            None,
            "nobody has said that the key is another one"
        );
        let one_bar = |e: &mut Editor| {
            let track = e.project().tracks_in_order()[0].id;
            e.add_midi_clip(track, 8 * BAR, BAR, "").map(|_| ())
        };
        assert_eq!(says(one_bar).unwrap(), "1 bar longer than Main");
        let slow = |e: &mut Editor| {
            e.set_bpm(Bpm::new(107.5).unwrap())?;
            e.add_track(TrackKind::Audio, "", None)?;
            e.add_track(TrackKind::Audio, "", None).map(|_| ())
        };
        let text = "12.5 BPM slower and 2 tracks more than Main";
        assert_eq!(says(slow).unwrap(), text);
        assert_eq!(
            says(|e| e.set_key(0, KeySignature::new(0, false), false)).unwrap(),
            "In C major instead of D minor"
        );
        // It has another number of bars, but they are not as long.
        assert_eq!(says(|e| e.set_signature(0, TimeSignature::new(3, 4))), None);
        // There is not one tempo to compare.
        assert_eq!(
            says(|e| { e.add_tempo_point(BAR, Bpm::new(90.0)).map(|_| ()) }),
            None
        );

        let other = song(|e| {
            minor(e)?;
            one_bar(e)?;
            slow(e)
        });
        let text = "12.5 BPM faster, 1 bar shorter and 2 tracks fewer than Main";
        assert_eq!(difference(&main, &other).unwrap(), text);
        let text = "In C major, 1 bar longer than Main";
        let both = song(|e| {
            e.set_key(0, KeySignature::new(0, false), false)?;
            one_bar(e)
        });
        assert_eq!(difference(&both, &main).unwrap(), text);
    }
}
