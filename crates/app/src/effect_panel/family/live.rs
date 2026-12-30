//! Pictures and readings that can move without redrawing the controls.

use super::super::drawing::{Kept, Shape};
use super::super::{Rect, look, parts, room};
use super::{Family, Layout, Open};
use gpui::{Context, Div, Entity, Window, canvas, div, point, prelude::*, px, size};
use moss_effects::Meters;
use moss_ui_kit::parameters::Places;
use parts::Frame;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Song {
    /// Quarters from the start of the song.
    pub beat: f64,
    pub bpm: f64,
    /// Samples per second.
    pub rate: f64,
    pub is_playing: bool,
}

pub struct News<'a> {
    pub heard: &'a BTreeMap<u16, f64>,
    pub meters: Meters,
    pub sound: &'a [f32],
    pub song: Song,
}

pub(in crate::effect_panel) struct Picture {
    pub at: Frame,
    /// All that it depends on. It is made again only when one of these is new.
    pub of: Vec<f64>,
    pub draw: Box<dyn Fn(Rect) -> Vec<Shape>>,
}

pub(in crate::effect_panel) struct Shown<'a> {
    /// Where the knobs are set.
    pub values: &'a BTreeMap<u16, f64>,
    /// Where they sound, with their curves.
    pub heard: &'a BTreeMap<u16, f64>,
    pub meters: Meters,
    pub is_on: bool,
    pub song: Song,
    pub open: Open,
}

pub(in crate::effect_panel) trait Alive {
    /// Returns true when the news changes what is drawn.
    fn hear(&mut self, news: &News) -> bool;
    /// Returns the same number of pictures in the same order.
    fn pictures(&self, shown: &Shown, layout: Layout) -> Vec<Picture>;
    /// Numbers that move above the pictures.
    fn words(&self, _: &Shown, _: Layout) -> Vec<Div> {
        Vec::new()
    }
}

pub(in crate::effect_panel) struct Live {
    family: &'static Family,
    alive: Box<dyn Alive>,
    values: BTreeMap<u16, f64>,
    heard: BTreeMap<u16, f64>,
    meters: Meters,
    is_on: bool,
    song: Song,
    open: Open,
    browsing: bool,
    pub(super) kept: Kept<usize>,
}

impl Live {
    pub(in crate::effect_panel) fn new(
        family: &'static Family,
        values: &BTreeMap<u16, f64>,
        is_on: bool,
        open: Open,
    ) -> Self {
        Self {
            family,
            alive: (family.live)(),
            values: values.clone(),
            heard: values.clone(),
            meters: Meters::default(),
            is_on,
            song: Song::default(),
            open,
            browsing: false,
            kept: Kept::default(),
        }
    }

    pub(in crate::effect_panel) fn follow(
        &mut self,
        values: &BTreeMap<u16, f64>,
        is_on: bool,
        browsing: bool,
        open: Open,
        cx: &mut Context<Self>,
    ) {
        if self.values != *values
            || self.is_on != is_on
            || self.browsing != browsing
            || self.open != open
        {
            // The picture follows a hand at once. The next news says what a curve does.
            let is_new = |(id, value): &(&u16, &f64)| self.values.get(id) != Some(value);
            self.heard.extend(values.iter().filter(is_new));
            self.values.clone_from(values);
            self.is_on = is_on;
            self.browsing = browsing;
            self.open = open;
            cx.notify();
        }
    }

    pub(in crate::effect_panel) fn hear(&mut self, news: &News, cx: &mut Context<Self>) {
        self.heard.extend(news.heard);
        self.meters = news.meters;
        self.song = news.song;
        if self.alive.hear(news) {
            cx.notify();
        }
    }

    pub(in crate::effect_panel) fn shown(&self) -> Shown<'_> {
        Shown {
            values: &self.values,
            heard: &self.heard,
            meters: self.meters,
            is_on: self.is_on,
            song: self.song,
            open: self.open,
        }
    }
}

impl Render for Live {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shown = self.shown();
        let layout = self.family.layout(shown.open, room(w));
        let is_on = shown.is_on;
        let covered = self.browsing.then(|| bounds(layout.preset_places().whole));
        let pictures = self
            .alive
            .pictures(&shown, layout)
            .into_iter()
            .enumerate()
            .filter(move |(_, picture)| {
                covered.is_none_or(|browser| {
                    let picture = bounds(picture.at);
                    picture.left() < browser.left()
                        || picture.top() < browser.top()
                        || picture.right() > browser.right()
                        || picture.bottom() > browser.bottom()
                })
            });
        // A word has no frame of its own to check against the browser.
        let words = if self.browsing {
            Vec::new()
        } else {
            self.alive.words(&shown, layout)
        };
        let live = cx.entity();
        div()
            .relative()
            .size_full()
            .child(look::stage(layout.stage(), is_on))
            .children(pictures.map(move |(id, Picture { at, mut of, draw })| {
                // A bypass changes the palette of every picture at once.
                of.push(f64::from(u8::from(is_on)));
                let live = live.clone();
                parts::placed(at).child(
                    canvas(
                        |_, _, _| (),
                        move |b, (), w, cx| {
                            live.update(cx, |live, _| {
                                live.kept.paint(id, b, of, w, || draw(b));
                            })
                        },
                    )
                    .size_full(),
                )
            }))
            .children(words)
    }
}

pub(in crate::effect_panel) struct Dots {
    // The overlay will read the heard values when it draws the automation dots.
    #[allow(dead_code)]
    pub(in crate::effect_panel) live: Entity<Live>,
    pub(in crate::effect_panel) places: Places,
}

impl Dots {
    pub(in crate::effect_panel) fn forget(&self) {
        self.places.borrow_mut().clear();
    }
}

impl Render for Dots {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

pub(in crate::effect_panel) fn bounds((x, y, w, h): Frame) -> Rect {
    Rect::new(point(px(x), px(y)), size(px(w), px(h)))
}
