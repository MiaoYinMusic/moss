//! The sound that the EQ window hears, and the controls that follow it.

use super::super::live::{BETWEEN_BLOCKS, Picture, SILENT, Wants};
use super::plot::{Curves, Plot};
use super::*;
use crate::effect_panel::spectrum::Spectrum;
use drawing::Shape;
use gpui::{FontWeight, SharedString, rgba};
use moss_effects::{EqChannels, EqCurve};
use parts::Frame;
use std::cell::RefCell;
use std::time::Instant;

const SAMPLES: usize = 4096;
/// As many of them end with the sound that is heard now.
const NEWEST: usize = 480;
/// The level at the bottom of the plot, where a spectrum ends.
const FLOOR: f32 = -72.;
/// What the engine says of a band that listens to nothing.
const NOBODY_LISTENS: f32 = -120.;
/// How many dB the upper half of the plot has.
const SCALE: &str = "scale";

pub(in crate::effect_panel) fn alone(panel: &Panel, cx: &App) -> Option<u16> {
    (panel.solo && solo_refusal(panel, cx).is_none()).then(|| number(chosen(panel.open)))
}

pub(super) fn solo_refusal(panel: &Panel, cx: &App) -> Option<&'static str> {
    let (_, live) = panel.family.as_ref().expect("an EQ family window");
    if panel.data.bypassed {
        return Some(t!("The EQ is off. Turn it on first."));
    }
    cannot_sound_alone(live.read(cx).shown().heard, chosen(panel.open))
}

/// What is heard counts, so a curve can be the reason, too.
fn cannot_sound_alone(heard: &BTreeMap<u16, f64>, band: EqBand) -> Option<&'static str> {
    let value = |id| plot::value(heard, id);
    if value(band.on) == 0. {
        Some(t!("The band is off. Turn the band on first."))
    } else if EqType::of(value(band.kind)) == EqType::Tilt {
        Some(t!("A Tilt has no range to hear alone"))
    } else {
        None
    }
}

/// Whether Set from Sound could only say why it does nothing. The song knows the reason, and a
/// press asks it.
pub(in crate::effect_panel) fn cannot_listen(panel: &Panel, cx: &App) -> bool {
    let (_, live) = panel.family.as_ref().expect("an EQ family window");
    let shown = live.read(cx).shown();
    let band = chosen(panel.open);
    let has_curve = (panel.parameters.read(cx).dot(band.threshold)).is_some();
    let can_listen = shown.is_on && shown.song.is_playing && follows(shown.values, band);
    !can_listen || shown.data.is_tried || has_curve
}

/// Whether a sound could move this band, or a side chain.
fn follows(values: &BTreeMap<u16, f64>, band: EqBand) -> bool {
    let value = |id| plot::value(values, id);
    let has_range = value(band.range) != 0. && value(AMOUNT) != 0.;
    value(band.on) != 0. && !is_still(value(band.kind)) && has_range
}

pub(super) fn any_follows(values: &BTreeMap<u16, f64>) -> bool {
    BANDS.into_iter().any(|band| follows(values, band))
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Analyzer {
    Off,
    Before,
    After,
    #[default]
    Both,
}

impl Analyzer {
    pub(super) const ALL: [Self; 4] = [Self::Off, Self::Before, Self::After, Self::Both];

    pub(super) fn name(self) -> SharedString {
        match self {
            Self::Off => t!("Off"),
            Self::Before => t!("Before"),
            Self::After => t!("After"),
            Self::Both => t!("Before and After"),
        }
        .into()
    }

    pub(super) fn before(self) -> bool {
        matches!(self, Self::Before | Self::Both)
    }

    pub(super) fn after(self) -> bool {
        matches!(self, Self::After | Self::Both)
    }
}

/// One side of the device: what it sounds like, and the samples of the last time.
struct Tap {
    spectrum: Spectrum,
    samples: Vec<f32>,
}

impl Default for Tap {
    fn default() -> Self {
        let columns = plot::spaced(450).map(plot::hz).collect();
        Self {
            spectrum: Spectrum::new(columns, FLOOR, 1. / 6.),
            samples: Vec::new(),
        }
    }
}

impl Tap {
    /// Whether sound has come in, and whether it looks different now. While the song stands, only
    /// new samples count: the engine keeps the old ones, and an instrument can be played by hand.
    /// A spectrum of sound that has stopped in the middle would show tones that nobody has heard.
    fn hear(&mut self, samples: &[f32], news: &News) -> (bool, bool) {
        let is_new = self.samples != samples;
        if is_new {
            self.samples = samples.to_vec();
        }
        let newest = &samples[samples.len().saturating_sub(NEWEST)..];
        let is_loud = || newest.iter().any(|sample| sample.abs() > SILENT);
        let sounds = match news.song.is_playing {
            true => !samples.is_empty(),
            false => is_new && is_loud(),
        };
        let is_other = sounds && (self.spectrum).update(samples, news.song.rate, news.now);
        (sounds, is_other)
    }

    fn forget(&mut self) {
        if !self.samples.is_empty() {
            *self = Self::default();
        }
    }
}

#[derive(Default)]
pub(super) struct Heard {
    before: Tap,
    after: Tap,
    /// What each band hears and how far that moves it, in dB.
    bands: Option<[(f32, f32); 8]>,
    /// When sound came in for the last time.
    sounded: Option<Instant>,
    is_live: bool,
}

impl Heard {
    /// The levels before and after the EQ. The last ones stay when the sound ends.
    pub(super) fn levels(&self) -> Option<[&[f32]; 2]> {
        let taps = [&self.before, &self.after];
        self.sounded.map(|_| taps.map(|tap| tap.spectrum.db()))
    }

    pub(super) fn is_live(&self) -> bool {
        self.is_live
    }

    pub(super) fn level(&self, band: usize) -> Option<f32> {
        let (level, _) = self.bands?[band];
        (self.is_live && level > NOBODY_LISTENS).then_some(level)
    }

    /// How far the sound moves each band now, in dB.
    fn movement(&self) -> [f64; 8] {
        let bands = self.bands.filter(|_| self.is_live).unwrap_or_default();
        let movement = bands.map(|(_, moved)| f64::from(moved));
        match movement.iter().any(|db| db.abs() >= plot::LEAST_MOVEMENT) {
            true => movement,
            false => [0.; 8],
        }
    }

    /// Whether a picture is different.
    pub(super) fn hear(&mut self, news: &News, analyzer: Analyzer) -> bool {
        let mut samples = [[0.; SAMPLES]; 2];
        let [into_before, into_after] = &mut samples;
        // Right after each other, so that both are of the same moment.
        let after = analyzer.after().then(|| news.ask.output(into_after));
        let before = analyzer.before().then(|| news.ask.input(into_before));
        let taps = [&mut self.before, &mut self.after];
        let [mut sounds, mut is_other] = [false; 2];
        for ((tap, samples), count) in taps.into_iter().zip(&samples).zip([before, after]) {
            if let Some(count) = count {
                let (here, other) = tap.hear(&samples[..count], news);
                (sounds, is_other) = (sounds | here, is_other | other);
            }
        }
        // Nobody listens there, so what it has is of another sound now.
        if (sounds || news.song.is_playing) && !analyzer.before() {
            self.before.forget();
        }
        if (sounds || news.song.is_playing) && !analyzer.after() {
            self.after.forget();
        }
        if sounds {
            self.sounded = Some(news.now);
        }
        let is_live = news.song.is_playing
            || (self.sounded).is_some_and(|last| news.now.duration_since(last) < BETWEEN_BLOCKS);
        let bands = news.ask.bands();
        is_other |= std::mem::replace(&mut self.is_live, is_live) != is_live;
        let levels = |bands: Option<[(f32, f32); 8]>| bands.map(|bands| bands.map(|band| band.0));
        is_other |= levels(self.bands) != levels(bands);
        self.bands = bands;
        is_other
    }
}

/// What only this person sees of the EQ, and what it hears.
pub(super) struct Eq {
    pub(super) analyzer: Analyzer,
    pub(super) scale: u8,
    pub(super) heard: Heard,
    is_playing: bool,
    /// Whether any band follows a sound, with the curves that are heard.
    follows: bool,
    /// Why Solo does not work with the chosen band.
    refusal: Option<&'static str>,
    /// The curves that are heard, and those of the knobs.
    curves: RefCell<[Option<Rc<Curves>>; 2]>,
    /// The response that the shoulders of a band ride on. It stands still while a hand has one.
    ride: RefCell<Option<(usize, EqCurve)>>,
}

impl Default for Eq {
    fn default() -> Self {
        Self {
            analyzer: Analyzer::Both,
            scale: 12,
            heard: Heard::default(),
            is_playing: false,
            follows: false,
            refusal: None,
            curves: RefCell::default(),
            ride: RefCell::default(),
        }
    }
}

impl Eq {
    fn curves(
        &self,
        which: usize,
        values: &BTreeMap<u16, f64>,
        rate: f64,
        movement: [f64; 8],
    ) -> Rc<Curves> {
        let kept = &mut self.curves.borrow_mut()[which];
        let curves = kept.get_or_insert_with(|| Rc::new(Curves::new(values, rate)));
        Rc::make_mut(curves).update(values, rate, movement);
        curves.clone()
    }

    pub(super) fn heard(&self, shown: &Shown) -> Rc<Curves> {
        let mut movement = self.heard.movement();
        for (movement, band) in movement.iter_mut().zip(BANDS) {
            // The engine still says how far it had moved when somebody switched it off.
            if !shown.is_on || shown.heard[&band.on] == 0. {
                *movement = 0.;
            }
        }
        self.curves(0, shown.heard, shown.song.rate, movement)
    }

    /// Where the knobs are, and so the grips.
    pub(super) fn set(&self, shown: &Shown) -> Rc<Curves> {
        self.curves(1, shown.values, shown.song.rate, [0.; 8])
    }

    pub(super) fn places(&self, shown: &Shown, set: &Curves, plot: Plot, n: usize) -> plot::Places {
        let mut ride = self.ride.borrow_mut();
        if shown.held != Some(BANDS[n].q) {
            let heard = self.heard(shown);
            *ride = (heard.movement[n] != 0.).then(|| (n, heard.response.clone()));
        }
        let ride = ride
            .as_ref()
            .filter(|(band, _)| *band == n)
            .map(|(_, curve)| curve);
        plot::places(set, ride, plot, n, shown.before.zip(shown.held))
    }

    fn level(&self, shown: &Shown) -> Option<f32> {
        let band = chosen(shown.open);
        let can_listen = shown.heard[&band.on] != 0. && !is_still(shown.heard[&band.kind]);
        let level = self.heard.level(index(band));
        level.filter(|_| shown.is_on && can_listen)
    }
}

pub(super) fn plot(shown: &Shown) -> Plot {
    Plot {
        scale_db: shown.scale(SCALE).into(),
    }
}

impl Alive for Eq {
    fn forget(&mut self) {
        self.heard = Heard::default();
        self.is_playing = false;
        self.ride.get_mut().take();
    }

    fn hear(&mut self, news: &News, open: Open) -> Wants {
        let before = self.heard.movement();
        let is_other = self.heard.hear(news, self.analyzer);
        let after = self.heard.movement();
        // The caption writes one place behind the point, and a tenth of a dB is less than a point
        // for the shoulders.
        let written = |movement: [f64; 8]| (movement[index(chosen(open))] * 10.).round();
        // Set from Sound works only while the song plays, and a side chain wants a Range.
        let controls = |eq: &Self| (eq.is_playing, eq.follows, eq.refusal);
        let old = controls(self);
        self.is_playing = news.song.is_playing;
        self.follows = any_follows(news.heard);
        self.refusal = cannot_sound_alone(news.heard, chosen(open));
        Wants {
            pictures: is_other || before != after,
            controls: written(before) != written(after) || old != controls(self),
        }
    }

    fn scales(&self, _: &Shown) -> Vec<(&'static str, f32)> {
        vec![(SCALE, f32::from(self.scale))]
    }

    fn grounds(&self, _: &Shown, layout: Layout) -> Vec<Frame> {
        vec![layout.knobs()]
    }

    fn pictures(&self, shown: &Shown, layout: Layout) -> Vec<Picture> {
        let (stage, on, plot) = (layout.stage(), shown.is_on, plot(shown));
        let band = chosen(shown.open);
        let n = index(band);
        let [heard, set] = [self.heard(shown), self.set(shown)];
        let scale = plot.scale_db;
        // A rate moves the curves near its half.
        let of = |values: &BTreeMap<u16, f64>| {
            let numbers = values.iter().filter(|(id, _)| plot::is_in_a_line(**id));
            let numbers = numbers.map(|(_, value)| *value);
            numbers.chain([scale, shown.song.rate]).collect::<Vec<_>>()
        };
        let mut whole = of(shown.heard);
        whole.extend(heard.movement);
        let selected = (heard.movement != [0.; 8]).then(|| {
            let channel = set.bands[n].channels;
            set.sums
                .iter()
                .find(|sum| sum.0 == channel)
                .map_or(EqChannels::Stereo, |sum| sum.0)
        });
        let different = pictures::different(&set, &heard, selected);
        let setting = if different.contains(&true) {
            of(shown.values)
                .into_iter()
                .chain(different.iter().map(|&yes| f64::from(u8::from(yes))))
                .collect()
        } else {
            Vec::new()
        };

        let is_live = self.heard.is_live();
        let levels = self.heard.levels();
        let side = |side: usize, is_shown: bool| {
            let levels = levels.map(|levels| levels[side]);
            let is_seen = |levels: &&[f32]| is_shown && levels.iter().any(|db| *db > FLOOR);
            levels.filter(is_seen).map_or(Vec::new(), <[f32]>::to_vec)
        };
        let spectrum = |levels: Vec<f32>, draw: fn(Rect, &[f32], bool, bool) -> Vec<Shape>| {
            let numbers = levels.iter().copied().map(f64::from);
            Picture {
                at: stage,
                of: numbers.chain([f64::from(u8::from(is_live))]).collect(),
                draw: Box::new(move |b| match levels.is_empty() {
                    true => Vec::new(),
                    false => draw(b, &levels, is_live, on),
                }),
            }
        };
        let letters = pictures::letters(&heard, plot);

        // From the point of the chosen band as far as the sound can move it, and from each point
        // that has made room to where its numbers say.
        let places = plot::places(&set, None, plot, n, shown.before.zip(shown.held));
        let leads = (0..8)
            .filter(|&i| places.points[i] != places.owns[i])
            .map(|band| {
                let is_off = plot::state(&set.values, &set.set, band) == plot::Node::Off;
                (
                    color(band, on && !is_off).opacity(0.65),
                    places.points[band],
                    places.owns[band],
                    1.,
                )
            });
        let travel = places
            .range
            .map(|range| (color(n, on), places.owns[n], range.end, 1.4));
        let aside = places
            .range
            .filter(|range| range.at != range.end)
            .map(|range| (rgba(0xd7dad988).into(), range.at, range.end, 1.));
        let stems: Vec<_> = leads.chain(travel).chain(aside).collect();
        let dot = heard.now(n).map(|db| {
            (
                plot::x(heard.values[&BANDS[n].frequency]),
                plot.y(db).clamp(plot::TOP, plot::BOTTOM),
            )
        });

        let surfaces = heard.clone();
        vec![
            Picture {
                at: stage,
                of: vec![scale],
                draw: Box::new(move |b| pictures::grid(b, plot)),
            },
            spectrum(side(1, self.analyzer.after()), pictures::after),
            spectrum(side(0, self.analyzer.before()), pictures::before),
            Picture {
                at: stage,
                of: [&whole[..], &[n as f64]].concat(),
                draw: Box::new(move |b| pictures::bands(b, &surfaces, plot, n, on)),
            },
            Picture {
                at: stage,
                of: setting,
                draw: Box::new(move |b| pictures::setting(b, &set, &different, plot)),
            },
            Picture {
                at: stage,
                of: whole,
                draw: Box::new(move |b| {
                    let discs = pictures::letter_discs(b, &letters);
                    let sums = pictures::sums(b, &heard, plot, on);
                    sums.into_iter().chain(discs).collect()
                }),
            },
            Picture {
                at: stage,
                of: (stems.iter())
                    .flat_map(|(ink, from, to, width)| {
                        [
                            ink.h.into(),
                            ink.s.into(),
                            ink.l.into(),
                            ink.a.into(),
                            from.0,
                            from.1,
                            to.0,
                            to.1,
                            f64::from(*width),
                        ]
                    })
                    .chain(dot.into_iter().flat_map(|(x, y)| [x, y, n as f64]))
                    .collect(),
                draw: Box::new(move |b| {
                    let stem =
                        |&(ink, from, to, width): &_| pictures::stem(b, [from, to], width, ink);
                    let dot = dot.and_then(|at| pictures::movement(b, at, color(n, on)));
                    stems.iter().filter_map(stem).chain(dot).collect()
                }),
            },
            self.threshold(shown, layout),
        ]
    }

    fn words(&self, shown: &Shown, layout: Layout) -> Vec<(Frame, Div)> {
        let (left, top, ..) = layout.stage();
        let plot = plot(shown);
        let at_stage = |(x, y, w, h): Frame, word: Div| ((left + x, top + y, w, h), word);
        let labels = pictures::labels(plot).into_iter();
        let labels = labels.map(|label| {
            let word = space::word(label.says);
            let word = word.when(label.is_main, |word| word.text_color(rgb(look::INK)));
            let word = match label.is_level {
                true => word.text_right(),
                false => word.text_center(),
            };
            at_stage(label.at, word)
        });
        let letters = pictures::letters(&self.heard(shown), plot).into_iter();
        let letters = letters.map(|((x, y), channels)| {
            let word = space::word(initial(channels).into()).text_center();
            let word = word.text_color(rgb(look::INK)).text_size(px(10.));
            at_stage((x as f32 - 8., y as f32 - 8., 16., 16.), word)
        });

        let level = self.level(shown);
        let is_quiet = is_still(shown.heard[&chosen(shown.open).kind]);
        let ink = match level {
            Some(_) if !is_quiet => look::signal(shown.is_on, look::HELD_TEXT),
            _ => rgb(look::DIM).into(),
        };
        let (x, y, w, h) = controls::detector_frame(layout);
        let value = centered()
            .justify_end()
            .size_full()
            .debug_selector(|| "detector-value".into())
            .text_color(ink)
            .text_size(px(11.))
            .font_weight(FontWeight::SEMIBOLD)
            .font_features(widgets::even_digits())
            .child(level.map_or("—".into(), |level| decibels(f64::from(level.round()))));
        let value = ((x + w - 41., y, 41., h), value);
        labels.chain(letters).chain([value]).collect()
    }
}

impl Eq {
    /// The face of the field for the Threshold, with what the band hears along its foot. The words
    /// and the hand of the control lie over it.
    fn threshold(&self, shown: &Shown, layout: Layout) -> Picture {
        let band = chosen(shown.open);
        let level = self.level(shown);
        let (threshold, on) = (shown.values[&band.threshold], shown.is_on);
        let is_quiet = is_still(shown.heard[&band.kind]);
        Picture {
            at: controls::threshold_frame(layout),
            of: vec![
                level.map_or(-120., f64::from),
                threshold,
                f64::from(u8::from(is_quiet)),
            ],
            draw: Box::new(move |b| {
                let along = |db: f32| 160. * (1. + db / 60.).clamp(0., 1.);
                let rail = |width, ink: Hsla| {
                    let start = b.origin + point(px(7.), px(19.5));
                    drawing::straight(&[start, start + point(px(width), px(0.))], 3., ink)
                };
                let heard = level.map(along).filter(|width| *width > 0.);
                let at = b.origin + point(px(grips::threshold_x(threshold) as f32), px(19.));
                let mark = Rect::centered_at(at, size(px(6.), px(10.)));
                let ink = match is_quiet {
                    true => Hsla::from(rgb(look::INK)).opacity(0.45),
                    false => look::signal(on, look::INK),
                };
                [
                    look::datum_ground(b, is_quiet),
                    rail(160., rgb(0x141716).into()),
                    heard.and_then(|width| rail(width, look::signal(on, look::GREEN))),
                    drawing::rounded(mark, px(3.), rgb(0x121414)),
                    drawing::rounded(mark.inset(px(1.)), px(2.), ink),
                ]
                .into_iter()
                .flatten()
                .collect()
            }),
        }
    }
}

/// What a channel is called on a small disc, in every language.
fn initial(channels: EqChannels) -> &'static str {
    match channels {
        EqChannels::Stereo => "",
        EqChannels::Left => "L",
        EqChannels::Right => "R",
        EqChannels::Mid => "M",
        EqChannels::Side => "S",
    }
}
