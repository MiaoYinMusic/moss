//! Pictures and readings that can move without redrawing the controls.

use super::super::drawing::{Kept, Shape, dot, orbit};
use super::super::{Panel, PanelData, Pos, Rect, look, parts, room};
use super::{Family, Layout, Open};
use crate::widgets::Scales;
use gpui::{
    App, Context, Div, Entity, EventEmitter, Hsla, MouseMoveEvent, Task, Window, canvas, div,
    point, prelude::*, px, rgb, size,
};
use moss_effects::{Loudness, Meters};
use moss_project_model::{Bars, KeySignature, MidiChain, MidiLights, Ticks, chord_start};
use moss_project_session::{EffectSlice, drums, sampler};
use moss_ui_kit::parameters::{Place, Places, around};
use parts::Frame;
use parts::over::Card;
use parts::tiles::{Change, Tile, faces};
use std::any::Any;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

/// The peak below which nobody plays anything. The levels of the tracks end there, too.
pub(in crate::effect_panel) const SILENT: f32 = 0.001;
/// The longest time between two blocks of sound, with some room. Pictures come more often.
pub(in crate::effect_panel) const BETWEEN_BLOCKS: Duration = Duration::from_millis(150);

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Song {
    /// Quarters from the start of the song.
    pub beat: f64,
    pub bpm: f64,
    /// Samples per second.
    pub rate: f64,
    pub is_playing: bool,
}

/// What every window gets, whatever it draws. All else it asks for.
#[derive(Clone, Copy)]
pub struct News<'a> {
    pub heard: &'a BTreeMap<u16, f64>,
    pub meters: Meters,
    pub song: Song,
    /// The time of this picture, for what falls or fades. A window behind another gets news less
    /// often, so count neither them nor pictures.
    pub now: Instant,
    pub ask: &'a dyn Ask,
}

#[cfg(any(test, feature = "capture"))]
impl<'a> News<'a> {
    /// The song stands, nothing sounds, and every question is answered with nothing.
    pub fn quiet(heard: &'a BTreeMap<u16, f64>) -> Self {
        Self {
            heard,
            meters: Meters::default(),
            song: Song::default(),
            now: Instant::now(),
            ask: &(),
        }
    }
}

/// What a window can ask the session about its own device. Nothing of it is worked out before a
/// window asks, so ask only for what is on the screen. A new question is a method here and one in
/// `presenters/effects.rs`. The answers here are those for a device that has no such thing.
pub trait Ask {
    /// Puts the newest samples that the device gives out into `into`, the oldest of them first,
    /// and says how many there were. The first time there can be none, because nobody keeps them
    /// until somebody asks. Of a Delay these are the echoes alone, of a Reverb the space before
    /// Wet.
    fn output(&self, _into: &mut [f32]) -> usize {
        0
    }
    /// The same for what comes into an EQ.
    fn input(&self, _into: &mut [f32]) -> usize {
        0
    }
    /// The same for both sides of a Gain, of a Reverb and of the echoes of a Delay.
    fn pair(&self, _left: &mut [f32], _right: &mut [f32]) -> usize {
        0
    }
    /// What any effect but an EQ and a Reverb has done since the last time, the oldest first, and
    /// where in the song that was, in quarters. `seen` belongs to the window: it begins at 0, and
    /// the next call wants what this one leaves there. It jumps if the window has missed something
    /// or if the device was made anew. Only the newest 1023 are kept, which is about 5.5 seconds.
    fn slices(&self, _seen: &mut u64) -> Vec<(Option<f64>, EffectSlice)> {
        Vec::new()
    }
    /// What each band of an EQ hears and how far that moves its gain now, in dB.
    fn bands(&self) -> Option<[(f32, f32); 8]> {
        None
    }
    /// How loud the sound of a Limiter is and was. [`PanelEvent::RestartLoudness`] begins anew.
    ///
    /// [`PanelEvent::RestartLoudness`]: crate::effect_panel::PanelEvent::RestartLoudness
    fn loudness(&self) -> Option<Loudness> {
        None
    }
    /// By how many frames the output of a slice comes later than its input.
    fn latency(&self) -> u32 {
        0
    }
    /// Those of the song.
    fn bars(&self) -> &Bars {
        static IN_FOUR: LazyLock<Bars> = LazyLock::new(Bars::default);
        &IN_FOUR
    }
    fn drums(&self) -> Option<drums::View> {
        None
    }
    fn sampler(&self) -> Option<sampler::View> {
        None
    }
    /// The written key of the song at this place.
    fn song_key(&self, _at: Ticks) -> KeySignature {
        KeySignature::default()
    }
    /// A MIDI effect alone, with all that it is heard with: the knob and the steps in a hand, the
    /// curves, the bars, the tempo and the key of the song. It says what becomes of notes and
    /// where the steps and the tones are. While it is equal to the last one, so is every picture
    /// that is made of it.
    fn chain(&self) -> Option<MidiChain> {
        None
    }
    /// What the MIDI effects of this track do just now.
    fn lights(&self) -> Option<&MidiLights> {
        None
    }
    /// Which of those lights are its own. `None` while it is off.
    fn place(&self) -> Option<usize> {
        None
    }
}

/// The answers without a session, for tests and pictures.
#[cfg(any(test, feature = "capture"))]
impl Ask for () {}

/// What [`Alive::hear`] asks for after the news.
#[derive(Debug, Default, PartialEq)]
pub(in crate::effect_panel) struct Wants {
    /// A picture, a word or a scale is different.
    pub pictures: bool,
    /// So is something that the controls show, such as how far a search has come.
    pub controls: bool,
}

impl Wants {
    pub fn pictures(pictures: bool) -> Self {
        Self {
            pictures,
            ..Self::default()
        }
    }
}

pub(in crate::effect_panel) struct Picture {
    pub at: Frame,
    /// All that it depends on. It is made again only when one of these is new.
    pub of: Vec<f64>,
    pub draw: Box<dyn Fn(Rect) -> Vec<Shape>>,
}

/// Work for a picture that takes longer than a frame. It is done behind the window.
pub(in crate::effect_panel) struct Job {
    /// The thing that it is about, such as a pad or a zone. A result about another one than is
    /// shown when it comes is let go.
    pub about: u128,
    /// All that the result depends on. While this stays, nothing is made again.
    pub of: Vec<f64>,
    pub make: Box<dyn FnOnce() -> Made + Send>,
}

/// What a [`Job`] has made. The `Alive` that gave the job knows its type.
pub(in crate::effect_panel) type Made = Box<dyn Any + Send>;

pub(in crate::effect_panel) struct Shown<'a> {
    /// Where the knobs are set.
    pub values: &'a BTreeMap<u16, f64>,
    /// Where they sound, with their curves.
    pub heard: &'a BTreeMap<u16, f64>,
    pub meters: Meters,
    pub is_on: bool,
    pub is_browsing: bool,
    /// The zones, the name of the side chain, and what the place of this device asks of a preset.
    /// Its `values` have only what the parameters do not know, such as the chord of a key. In a
    /// window with `Own`, they have all that the song has.
    pub data: &'a PanelData,
    /// Its tempo makes milliseconds of a note value. The notes are asked again when it changes.
    pub song: Song,
    pub open: Open,
    /// The settings at the press, while a hand is on a grip. A picture can show both.
    pub before: Option<&'a BTreeMap<u16, f64>>,
    /// The number in the hand.
    pub held: Option<u16>,
    /// Reduce Motion is on, so nothing in a picture travels or grows. It can still fade.
    pub is_still: bool,
    /// The card that lies over the stage.
    pub card: Option<&'static Card>,
    scales: &'a Scales,
    alive: &'a (dyn Alive + 'static),
}

impl Shown<'_> {
    /// What is seen now of a scale from `Alive::scales`. A picture that uses it names it in
    /// `Picture::of`.
    pub fn scale(&self, name: &'static str) -> f32 {
        seen(self.scales, name)
    }

    /// Whether it is the window that keeps a `T`. Of a device there can be several families.
    pub fn has_own<T: Alive>(&self) -> bool {
        let own: &dyn Any = self.alive;
        own.is::<T>()
    }

    /// What this window keeps for itself: its [`Alive`]. Panics if that is no `T`.
    pub fn own<T: Alive>(&self) -> &T {
        own(self.alive)
    }
}

fn own<'a, T: Alive>(alive: &'a (dyn Alive + 'static)) -> &'a T {
    let own: &dyn Any = alive;
    own.downcast_ref().expect("the `Alive` of this family")
}

fn seen(scales: &Scales, name: &'static str) -> f32 {
    scales.seen(name).expect("a scale from `Alive::scales`")
}

impl Panel {
    /// The same for the grips and the labels on the pictures.
    pub(in crate::effect_panel) fn scale(&self, name: &'static str, cx: &App) -> f32 {
        let (_, live) = self.family.as_ref().expect("a family window");
        seen(&live.read(cx).scales, name)
    }

    /// The card that the field of a choice opens here.
    pub(in crate::effect_panel) fn list_card(&self, cx: &App) -> Option<&'static Card> {
        let (_, live) = self.family.as_ref()?;
        live.read(cx).lists().map(|(_, card)| card)
    }

    /// What this window keeps for itself: its [`Alive`]. Panics if that is no `T`.
    pub(in crate::effect_panel) fn own<'a, T: Alive>(&self, cx: &'a App) -> &'a T {
        let (_, live) = self.family.as_ref().expect("a family window");
        own(&*live.read(cx).alive)
    }

    /// Changes that. The controls and the pictures are drawn again. Panics if it is no `T`.
    pub(in crate::effect_panel) fn tell<T: Alive, R>(
        &self,
        cx: &mut Context<Self>,
        say: impl FnOnce(&mut T) -> R,
    ) -> R {
        let (_, live) = self.family.as_ref().expect("a family window");
        cx.notify();
        live.update(cx, |live, cx| {
            cx.notify();
            let own: &mut dyn Any = &mut *live.alive;
            say(own.downcast_mut().expect("the `Alive` of this family"))
        })
    }
}

/// What moves in a window, and what the window keeps for itself and not in the song: the lane that
/// is open, a zoom, a stroke in the hand. It stays while the window is closed.
pub(in crate::effect_panel) trait Alive: Any {
    /// Another song: what was played belongs to the old one.
    fn forget(&mut self) {}

    /// Before each picture, with the page, the tile and the band, pad or zone that are open.
    fn hear(&mut self, _: &News, _: Open) -> Wants {
        Wants::default()
    }
    /// The grip the hand has, also before its first movement and when it lets go.
    fn holding(&mut self, _grip: Option<u16>, _on: bool) {}
    /// How much its pictures should show, by name, such as decibels or milliseconds, never 0.
    /// While a hand is on a grip, what is seen stays. After that it glides there.
    fn scales(&self, _: &Shown) -> Vec<(&'static str, f32)> {
        Vec::new()
    }
    /// Whether a scale waits until the hand lets go. One that answers no glides meanwhile, too, and
    /// must not move what is in the hand.
    fn waits(&self, _scale: &'static str, _: &Shown) -> bool {
        true
    }
    /// Returns the same number of pictures in the same order.
    fn pictures(&self, shown: &Shown, layout: Layout) -> Vec<Picture>;
    /// The cards that have pictures. Their faces lie below the pictures, and the controls of such
    /// a card are in a `look::open_card`.
    fn grounds(&self, _: &Shown, _: Layout) -> Vec<Frame> {
        Vec::new()
    }

    /// How far modulation can move a ring that is on this page.
    fn arcs(&self, _: &Shown) -> Vec<RingArc> {
        Vec::new()
    }

    /// The parts of the sound that have tiles below the knobs. The controls of them are
    /// `parts::tiles::controls`.
    fn tiles(&self, _: &Shown) -> Option<[Tile; 4]> {
        None
    }
    /// The picture of one of them, in its tile or in the row of its knobs, which is wider.
    fn part(&self, _: &Shown, _part: u8, at: Frame, _is_row: bool) -> Picture {
        Picture {
            at,
            of: Vec::new(),
            draw: Box::new(|_| Vec::new()),
        }
    }

    /// A number that moves over that picture, with its place in it.
    fn part_says(&self, _: &Shown, _part: u8) -> Option<Div> {
        None
    }

    /// A hand has let go of a number of `Family::own`, or has given up what it did there.
    /// `numbers` are all of them, as the hand had them.
    fn let_go(&self, _numbers: &BTreeMap<u16, f64>, _: &Shown, _is_kept: bool) {}

    /// What has to be made behind the window for these numbers. It is asked before each picture. One
    /// job runs at a time, and only the newest numbers wait for it, so a pull never makes a queue.
    /// Until [`Self::arrive`], draw what came last.
    fn ahead(&self, _: &Shown) -> Option<Job> {
        None
    }
    fn arrive(&mut self, _: Made) {}

    /// The choices whose field opens a card of this window and not a list.
    fn lists(&self) -> Option<(&'static [u16], &'static Card)> {
        None
    }

    /// What is open after somebody has pressed this key on a real keyboard. `None` leaves it.
    fn learns(&self, _: &Shown, _key: u8) -> Option<Open> {
        None
    }

    /// Numbers that move above the pictures, each with its frame.
    fn words(&self, _: &Shown, _: Layout) -> Vec<(Frame, Div)> {
        Vec::new()
    }
}

pub(in crate::effect_panel) struct Live {
    family: &'static Family,
    alive: Box<dyn Alive>,
    values: BTreeMap<u16, f64>,
    heard: BTreeMap<u16, f64>,
    meters: Meters,
    data: PanelData,
    song: Song,
    open: Open,
    browsing: bool,
    scales: Scales,
    pub(in crate::effect_panel) change: Rc<Change>,
    /// The settings at the press, while a hand is on a grip.
    before: Option<BTreeMap<u16, f64>>,
    held: Option<u16>,
    card: Option<&'static Card>,
    is_still: bool,
    pub(in crate::effect_panel) kept: Kept<usize>,
    /// The job that runs now, and what the last one was made of.
    pub(super) job: Option<Task<()>>,
    last_job: Option<(Subject, Vec<f64>)>,
}

/// The first of the pictures in tiles, behind those of `Alive::pictures`.
pub(in crate::effect_panel) const OF_TILES: usize = 1000;

/// The preset and the thing in the window that a job is about.
pub(super) type Subject = (String, u128);

impl Live {
    /// `alive` is that of the last time, if the window was open before.
    pub(in crate::effect_panel) fn new(
        family: &'static Family,
        values: &BTreeMap<u16, f64>,
        data: &PanelData,
        open: Open,
        alive: Option<Box<dyn Alive>>,
    ) -> Self {
        Self {
            family,
            alive: alive.unwrap_or_else(family.live),
            values: values.clone(),
            heard: values.clone(),
            meters: Meters::default(),
            data: data.clone(),
            song: Song::default(),
            open,
            browsing: false,
            scales: Scales::default(),
            change: Rc::default(),
            before: None,
            held: None,
            card: None,
            is_still: false,
            kept: Kept::default(),
            job: None,
            last_job: None,
        }
    }

    pub(in crate::effect_panel) fn lists(&self) -> Option<(&'static [u16], &'static Card)> {
        self.alive.lists()
    }

    /// The window closes. This is for the next time that it opens.
    pub(in crate::effect_panel) fn leave(&mut self) -> Box<dyn Alive> {
        self.alive.holding(None, !self.data.bypassed);
        std::mem::replace(&mut self.alive, (self.family.live)())
    }

    pub(in crate::effect_panel) fn forget(&mut self, cx: &mut Context<Self>) {
        self.alive.forget();
        // Nor does a curve of the other song move anything here, and no key has a chord of it. The
        // next news say what this song has.
        self.heard.clone_from(&self.values);
        // A history counts its pictures anew.
        self.kept.clear();
        cx.notify();
    }

    /// The number that a hand has now, also one that it has not turned yet, and the open card.
    pub(in crate::effect_panel) fn hold(
        &mut self,
        held: Option<u16>,
        card: Option<&'static Card>,
        cx: &mut Context<Self>,
    ) {
        self.alive
            .holding(held.filter(|_| self.before.is_some()), !self.data.bypassed);
        let is_other = |old: Option<&'static Card>| match (old, card) {
            (Some(old), Some(card)) => !std::ptr::eq(old, card),
            (old, card) => old.is_some() != card.is_some(),
        };
        if std::mem::replace(&mut self.held, held) != held || is_other(self.card) {
            self.card = card;
            cx.notify();
        }
    }

    pub(in crate::effect_panel) fn follow(
        &mut self,
        values: &BTreeMap<u16, f64>,
        data: &PanelData,
        browsing: bool,
        open: Open,
        is_pulled: bool,
        cx: &mut Context<Self>,
    ) {
        if self.values != *values
            || self.data != *data
            || self.browsing != browsing
            || self.open != open
            || self.before.is_some() != is_pulled
        {
            self.before =
                is_pulled.then(|| self.before.take().unwrap_or_else(|| self.values.clone()));
            // Where no curve moves the knob, the picture follows a hand at once.
            for (&id, &value) in values {
                let old = self.values.insert(id, value);
                if old != Some(value) && self.heard.get(&id).copied() == old {
                    self.heard.insert(id, value);
                }
            }
            self.data.clone_from(data);
            self.browsing = browsing;
            self.open = open;
            cx.notify();
        }
    }

    /// A hand has given this key a chord. The window shows it at once, and the next news say
    /// whether the song has it.
    pub(in crate::effect_panel) fn take_chord(
        &mut self,
        key: u8,
        notes: &[u8],
        cx: &mut Context<Self>,
    ) {
        for n in 0..6 {
            let id = chord_start(key) + n;
            match notes.get(usize::from(n)) {
                Some(note) => self.heard.insert(id, (*note).into()),
                None => self.heard.remove(&id),
            };
        }
        cx.notify();
    }

    /// Returns true when the notes of the controls can be different now, and what the window wants.
    pub(in crate::effect_panel) fn hear(
        &mut self,
        news: &News,
        cx: &mut Context<Self>,
    ) -> (bool, Wants) {
        // The chord of a key that is gone from the song is not heard any more. Every parameter
        // stays, also one that these news leave out.
        let before = self.heard.len();
        let values = &self.values;
        (self.heard).retain(|id, _| values.contains_key(id) || news.heard.contains_key(id));
        let mut moved = self.heard.len() != before;
        for (&id, &value) in news.heard {
            moved |= self.heard.insert(id, value) != Some(value);
        }
        let wants = self.alive.hear(news, self.open);
        if wants.pictures || moved {
            cx.notify();
        }
        // A knob that does nothing to a sound that Freeze holds says so.
        let is_told =
            moved || self.song.bpm != news.song.bpm || self.meters.held != news.meters.held;
        self.meters = news.meters;
        self.song = news.song;
        (is_told, wants)
    }

    /// The controls and the pictures are two views. Whichever is drawn first moves the scales and
    /// the tiles, so that a grip and the picture below it have the same one in each frame.
    pub(in crate::effect_panel) fn move_scales(&self, w: &mut Window, cx: &App) {
        let shown = self.shown();
        for (name, goal) in self.alive.scales(&shown) {
            let waits = self.before.is_some() && self.alive.waits(name, &shown);
            self.scales.at(name, goal, waits, w, cx);
        }
        if self.tiles().is_some() {
            self.change.go(self.open.part, w, cx);
        }
    }

    pub(in crate::effect_panel) fn learns(&self, key: u8) -> Option<Open> {
        self.alive.learns(&self.shown(), key)
    }

    pub(in crate::effect_panel) fn tiles(&self) -> Option<[Tile; 4]> {
        self.alive.tiles(&self.shown())
    }

    pub(in crate::effect_panel) fn shown(&self) -> Shown<'_> {
        Shown {
            values: &self.values,
            heard: &self.heard,
            meters: self.meters,
            is_on: !self.data.bypassed,
            is_browsing: self.browsing,
            data: &self.data,
            song: self.song,
            open: self.open,
            before: self.before.as_ref(),
            held: self.held,
            is_still: self.is_still,
            card: self.card,
            scales: &self.scales,
            alive: &*self.alive,
        }
    }

    #[cfg(test)]
    pub(super) fn pictures_for_test(&self, layout: Layout) -> Vec<Picture> {
        self.alive.pictures(&self.shown(), layout)
    }

    /// The same with another song, such as what it will be when a hand has let go.
    pub(in crate::effect_panel) fn shown_of<'a>(&'a self, data: &'a PanelData) -> Shown<'a> {
        Shown {
            data,
            ..self.shown()
        }
    }

    pub(in crate::effect_panel) fn let_go(&self, numbers: &BTreeMap<u16, f64>, is_kept: bool) {
        self.alive.let_go(numbers, &self.shown(), is_kept);
    }

    fn work(&mut self, cx: &mut Context<Self>) {
        if self.job.is_some() {
            return;
        }
        let Some(Job { about, of, make }) = self.alive.ahead(&self.shown()) else {
            return;
        };
        let subject = (self.data.sound.name.clone(), about);
        let next = Some((subject.clone(), of));
        if self.last_job == next {
            return;
        }
        self.last_job = next;
        let made = cx.background_spawn(async move { make() });
        self.job = Some(cx.spawn(async move |live, cx| {
            let made = made.await;
            live.update(cx, |live, cx| live.arrive(&subject, made, cx))
                .ok();
        }));
    }

    pub(super) fn arrive(&mut self, of: &Subject, made: Made, cx: &mut Context<Self>) {
        self.job = None;
        let wish = self.alive.ahead(&self.shown()).map(|job| job.about);
        if self.data.sound.name == of.0 && wish == Some(of.1) {
            self.alive.arrive(made);
        } else {
            self.last_job = None;
        }
        // The next picture begins the job for the numbers that have waited.
        cx.notify();
        cx.emit(Arrived);
    }
}

/// What was made behind the window has come. The controls over the pictures stand by it.
pub(in crate::effect_panel) struct Arrived;

impl EventEmitter<Arrived> for Live {}

impl Render for Live {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.is_still = cx.reduce_motion();
        self.work(cx);
        self.move_scales(w, cx);
        let shown = self.shown();
        let layout = self.family.layout(shown.open, room(w));
        let is_on = shown.is_on;
        let covered = self.browsing.then(|| bounds(layout.preset_places().whole));
        let is_seen = move |frame| {
            covered.is_none_or(|browser| {
                let frame = bounds(frame);
                frame.left() < browser.left()
                    || frame.top() < browser.top()
                    || frame.right() > browser.right()
                    || frame.bottom() > browser.bottom()
            })
        };
        let grounds = self.alive.grounds(&shown, layout).into_iter();
        let pictures = self
            .alive
            .pictures(&shown, layout)
            .into_iter()
            .enumerate()
            .filter(move |(_, picture)| is_seen(picture.at));
        let words = self.alive.words(&shown, layout).into_iter();
        let live = cx.entity();
        let paint = move |id, Picture { at, mut of, draw }| {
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
        };
        let tiles = self.tiles().map(|tiles| {
            let picture = |part: u8, at, is_row| {
                let mut picture = self.alive.part(&shown, part, at, is_row);
                picture.of.push(part.into());
                // One row stands for all of them.
                let id = if is_row { 4 } else { usize::from(part) };
                let says = self.alive.part_says(&shown, part);
                paint(OF_TILES + id, picture).children(says)
            };
            faces(&tiles, layout, &self.change, picture, is_on)
        });
        div()
            .relative()
            .size_full()
            .child(look::stage(layout.stage(), is_on))
            .children(
                grounds
                    .filter(move |&frame| is_seen(frame))
                    .map(|frame| look::lit(parts::placed(frame))),
            )
            .children(tiles)
            .children(pictures.map(|(id, picture)| paint(id, picture)))
            .children(
                words
                    .filter(move |&(frame, _)| is_seen(frame))
                    .map(|(frame, word)| parts::placed(frame).child(word)),
            )
    }
}

#[derive(Clone, PartialEq)]
pub(in crate::effect_panel) struct RingArc {
    pub knob: u16,
    pub route: u16,
    pub reach: [f32; 2],
    pub offset: f32,
    pub color: Hsla,
    pub tip: String,
}

/// The white dots around the rings, where a curve is heard and not the setting. It lies over the
/// controls and is drawn with them, because each of their pictures says anew where the rings are.
pub(in crate::effect_panel) struct Dots {
    pub(in crate::effect_panel) live: Entity<Live>,
    pub(in crate::effect_panel) places: Places,
    arcs: Vec<(Rect, RingArc)>,
    shapes: Vec<Shape>,
    hover: Option<(Pos, u16)>,
    origin: Pos,
}

impl Dots {
    pub(in crate::effect_panel) fn new(live: Entity<Live>, places: Places) -> Self {
        Self {
            live,
            places,
            arcs: Vec::new(),
            shapes: Vec::new(),
            hover: None,
            origin: Pos::default(),
        }
    }

    pub(in crate::effect_panel) fn arc_at(&self, at: Pos) -> Option<u16> {
        self.arcs
            .iter()
            .filter_map(|(b, arc)| {
                // The inside of the ring still belongs to its knob.
                if (at - b.center()).magnitude() as f32 <= f32::from(b.size.width) * 0.5 {
                    return None;
                }
                let near = parts::arcs::away_at(*b, arc.reach, arc.offset, at);
                (near < 3.).then_some((near, arc.route))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|it| it.1)
    }

    #[cfg(test)]
    pub(in crate::effect_panel) fn on_arc(&self, route: u16) -> Option<Pos> {
        let (b, arc) = self.arcs.iter().find(|(_, it)| it.route == route)?;
        let mid = (arc.reach[0] + arc.reach[1]) * 0.5;
        Some(around(*b, mid, f32::from(b.size.width) * 0.5 + arc.offset))
    }

    fn paint(&mut self, b: Rect, w: &mut Window, cx: &App) {
        self.origin = b.origin;
        let live = self.live.read(cx);
        let arcs = live.alive.arcs(&live.shown());
        let places = self.places.borrow();
        let arcs: Vec<_> = arcs
            .into_iter()
            .filter_map(|arc| {
                let b = places.get(&arc.knob)?.bounds;
                (b.size.width == b.size.height).then_some((b, arc))
            })
            .collect();
        if self.arcs != arcs {
            self.shapes = arcs
                .iter()
                .filter_map(|(b, arc)| {
                    parts::arcs::arc_at(*b, arc.reach, arc.offset, 1.25, arc.color)
                })
                .collect();
            self.arcs = arcs;
        }
        drop(places);
        for (path, color) in &self.shapes {
            w.paint_path(path.clone(), *color);
        }
        for (id, b, unit) in self.heard(cx) {
            let has_arcs = self.arcs.iter().any(|(_, arc)| arc.knob == id);
            let radius = f32::from(b.size.width) * 0.5 + if has_arcs { 6.5 } else { 4. };
            let silver = Hsla::from(rgb(look::SILVER)).opacity(0.45);
            orbit(w, b, radius, 1.2, silver);
            dot(w, around(b, unit, radius), 3., rgb(0xffffff).into());
        }
    }

    pub(in crate::effect_panel) fn forget(&self) {
        self.places.borrow_mut().clear();
    }

    /// The rings that have a dot, and how far along its way it is. A field has none.
    fn heard(&self, cx: &App) -> Vec<(u16, Rect, f32)> {
        let live = self.live.read(cx);
        let places = self.places.borrow();
        let dot = |(&id, place): (&u16, &Place)| {
            let b = place.bounds;
            let is_ring = (b.size.width - b.size.height).abs() < px(1.);
            let heard = place.unit(*live.heard.get(&id)?);
            // A hand or a curve is told as a part of the way, so the same value comes back a hair
            // beside its setting. What no eye can see is no curve.
            let set = live.values.get(&id).map(|&value| place.unit(value));
            let is_moved = set.is_none_or(|set| (set - heard).abs() > 0.001);
            (is_ring && is_moved).then_some((id, b, heard))
        };
        places.iter().filter_map(dot).collect()
    }
}

impl Render for Dots {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity();
        let tip = self.hover.and_then(|(at, route)| {
            let (_, arc) = self.arcs.iter().find(|(_, arc)| arc.route == route)?;
            let at = at - self.origin;
            let frame = (f32::from(at.x) - 3., f32::from(at.y) - 3., 6., 6.);
            let tip = parts::placed(frame).id(("route-tip", usize::from(route)));
            Some(tip.tooltip(crate::widgets::tip(arc.tip.clone())))
        });
        let paint = move |b, (), w: &mut Window, cx: &mut App| {
            view.update(cx, |dots, cx| dots.paint(b, w, cx));
            if view.read(cx).arcs.is_empty() && view.read(cx).hover.is_none() {
                return;
            }
            let view = view.downgrade();
            w.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                if phase.bubble() {
                    let _ = view.update(cx, |dots, cx| {
                        let next = dots.arc_at(event.position);
                        let moved = dots
                            .hover
                            .is_some_and(|(at, _)| (event.position - at).magnitude() > 2.);
                        if dots.hover.map(|it| it.1) != next || moved {
                            dots.hover = next.map(|id| (event.position, id));
                            cx.notify();
                        }
                    });
                }
            });
        };
        div()
            .relative()
            .size_full()
            .child(canvas(|_, _, _| (), paint).size_full())
            .children(tip)
    }
}

pub(in crate::effect_panel) fn bounds((x, y, w, h): Frame) -> Rect {
    Rect::new(point(px(x), px(y)), size(px(w), px(h)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::effect_panel::family::{reverb, stand};
    use crate::effect_panel::{Face, Sound};
    use gpui::{TestAppContext, VisualTestContext};
    use moss_effects::Effect;

    fn settings([size, decay]: [f64; 2]) -> BTreeMap<u16, f64> {
        let mut values: BTreeMap<_, _> = Effect::Reverb
            .parameters()
            .iter()
            .map(|p| (p.id, p.default))
            .collect();
        values.extend([(1, size), (2, decay)]);
        values
    }

    /// With this size and decay.
    fn reverb(cx: &mut TestAppContext, values: [f64; 2]) -> Entity<Live> {
        let data = stand::data(Face::Fx(Effect::Reverb), 7, Sound::default());
        cx.new(|_| {
            Live::new(
                &reverb::REVERB,
                &settings(values),
                &data,
                Open::default(),
                None,
            )
        })
    }

    #[gpui::test]
    fn a_picture_reads_the_latest_heard_value_and_keeps_omitted_values(cx: &mut TestAppContext) {
        let (panels, cx) = stand::open_window(cx, Face::Fx(Effect::Reverb), &reverb::REVERB);
        panels.update(cx, |panels, cx| {
            panels.set_values(7, &BTreeMap::from([(1, 100.), (2, 2.4)]), cx);
        });
        cx.update(|w, cx| w.draw(cx).clear(cx));
        let live = cx.read(|cx| {
            let panel = panels.read(cx).get(7).unwrap().panel.read(cx);
            panel.family.as_ref().unwrap().1.clone()
        });
        live.update(cx, |live, cx| {
            live.hear(&News::quiet(&BTreeMap::from([(2, 3.5)])), cx);
            live.hear(&News::quiet(&BTreeMap::from([(1, 80.)])), cx);
            let shown = live.shown();
            assert_eq!(shown.values[&2], 2.4);
            assert_eq!(shown.heard[&2], 3.5);
            assert_eq!(shown.heard[&1], 80.);
            let layout = (reverb::REVERB.sizes)(Open::default())[0];
            let picture = &live.alive.pictures(&shown, layout)[3];
            assert_eq!(picture.of[1..3], [80., 3.5]);
            assert!(!(picture.draw)(bounds(picture.at)).is_empty());
        });
    }

    #[gpui::test]
    fn a_ring_that_sounds_different_from_its_setting_has_a_dot(cx: &mut TestAppContext) {
        let device = Face::Fx(Effect::Reverb);
        let (panels, cx) = stand::open_window(cx, device, &reverb::REVERB);
        let panel = cx.read(|cx| panels.read(cx).get(7).unwrap().panel.clone());
        let drawn = |cx: &mut VisualTestContext| {
            cx.run_until_parked();
            cx.update(|w, cx| {
                w.draw(cx).clear(cx);
                let panel = panel.read(cx);
                let live = panel.family.as_ref().unwrap().1.read(cx);
                let dots = panel.dots.as_ref().unwrap().read(cx);
                (live.kept.times_made(0), dots.heard(cx))
            })
        };
        let (made, dots) = drawn(cx);
        assert!(dots.is_empty());

        // Decay is a ring and Low Cut a field.
        let decay = &Effect::Reverb.parameters()[2];
        for value in [1.5, 3.] {
            let heard = BTreeMap::from([(2, value), (5, 500.)]);
            panels.update(cx, |p, cx| p.hear(7, &News::quiet(&heard), cx));
            let (now, dots) = drawn(cx);
            let [(2, b, unit)] = dots[..] else {
                panic!("one ring should have a dot: {dots:?}")
            };
            assert_eq!(b.size, size(px(74.), px(74.)));
            assert_eq!(unit, decay.to_unit(value) as f32);
            assert_eq!(now, made, "the cut axis stays the same");
        }

        // The setting has come to where the curve is.
        panels.update(cx, |p, cx| p.set_values(7, &BTreeMap::from([(2, 3.)]), cx));
        assert_eq!(drawn(cx), (made, Vec::new()));
        // A hand is told as a part of the way, and comes back from there a hair beside it.
        panels.update(cx, |p, cx| {
            p.hear(7, &News::quiet(&BTreeMap::from([(2, 3.00001)])), cx)
        });
        assert!(drawn(cx).1.is_empty(), "no curve moves it");
        // While the browser covers the rings there is nothing around them.
        panels.update(cx, |p, cx| {
            p.hear(7, &News::quiet(&BTreeMap::from([(2, 1.5)])), cx)
        });
        assert_eq!(drawn(cx).1.len(), 1);
        cx.update(|w, cx| panel.update(cx, |p, cx| p.search(w, cx)));
        assert!(drawn(cx).1.is_empty());
    }

    #[gpui::test]
    fn a_chord_that_is_gone_from_the_song_is_not_shown_any_more(cx: &mut TestAppContext) {
        let live = reverb(cx, [100., 2.4]);
        live.update(cx, |live, cx| {
            let mut heard = BTreeMap::from([(2, 3.5), (3160, 5.)]);
            live.hear(&News::quiet(&heard), cx);
            assert_eq!(live.shown().heard[&3160], 5.);
            heard.remove(&3160);
            let (is_noted, _) = live.hear(&News::quiet(&heard), cx);
            assert!(is_noted, "the window draws it again");
            let shown = live.shown();
            assert!(!shown.heard.contains_key(&3160));
            assert_eq!((shown.heard[&1], shown.heard[&2]), (100., 3.5));
        });
    }

    #[gpui::test]
    fn a_setting_moves_what_is_heard_only_where_no_curve_does(cx: &mut TestAppContext) {
        let data = stand::data(Face::Fx(Effect::Reverb), 7, Sound::default());
        let live = reverb(cx, [100., 2.4]);
        live.update(cx, |live, cx| {
            live.hear(&News::quiet(&BTreeMap::from([(2, 3.5)])), cx);
            live.follow(
                &settings([80., 5.]),
                &data,
                false,
                Open::default(),
                false,
                cx,
            );
            assert_eq!(*live.shown().heard, settings([80., 3.5]));
        });
    }
}
