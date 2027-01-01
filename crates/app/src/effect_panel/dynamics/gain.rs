//! The Gain window shows levels and the directions of the stereo output.

use super::*;
use family::Open;
use family::live::Wants;
use moss_effects::gain_matrix;
use parts::look::{Ring, Slot, Way};
use parts::says::{say_off, say_silence};
use parts::tags::{Side, names};
use pull::Pull;
use sketch::{Ink, Sketch};
use std::f64::consts::{FRAC_1_SQRT_2, FRAC_PI_2, PI};
use std::time::Instant;

#[cfg(test)]
mod tests;

const LEVEL: u16 = 0;
const BALANCE: u16 = 1;
const WIDTH: u16 = 2;
const MONO: u16 = 3;
const INVERT_LEFT: u16 = 4;
const INVERT_RIGHT: u16 = 5;
const SWAP: u16 = 6;
const CHANNEL: u16 = 7;
const MID: u16 = 8;
const SIDE: u16 = 9;
const BASS_MONO: u16 = 10;
const DC_FILTER: u16 = 11;

const LAYOUT: Layout = Layout::NARROW.with_preset_width(228.);
const OVER: u32 = 0xff9185;
const WARNING: u32 = 0xedc456;

// Places in the stage.
const LEFT: f32 = 12.;
const LEVELS: f32 = 228.;
const HEADS: [f32; 2] = [48., 108.];
const BARS: [[Frame; 2]; 2] = [
    [(25., 72., 215., 5.), (25., 89., 215., 5.)],
    [(25., 132., 215., 5.), (25., 149., 215., 5.)],
];
const PEAK_CHANGE: Frame = (LEFT, 168., LEVELS, 32.);
const DIVIDER: Frame = (251., 12., 1., 188.);
const RIGHT: f32 = 263.;
const RIGHT_END: f32 = 524.;
const CORRELATION: Frame = (RIGHT, 175., RIGHT_END - RIGHT, 16.);
const CORRELATION_SCALE: Frame = (RIGHT, 191., 217., 16.);
const CORRELATION_VALUE: Frame = (489., 191., 35., 16.);
const RAIL: Frame = (293., 26., 200., 2.);
const FAN: Frame = (283., 44., 220., 110.);
const CENTER: f32 = FAN.0 + FAN.2 * 0.5;
const FOOT: f32 = FAN.1 + FAN.3;
const TIP: f32 = 78.;
const BALANCE_KEY: &str = "gain-balance";
const WIDTH_KEYS: [&str; 2] = ["gain-width-left", "gain-width-right"];
const BINS: usize = 49;
/// A line that is on the ground at one width is on its own side of the fan at one so far beside it,
/// in %.
const INSIDE: f64 = 1e-3;

pub(in crate::effect_panel) const GAIN: Family = Family {
    sizes: |_| &[LAYOUT],
    title: |_, _, _| Vec::new(),
    aside: |_| None,
    stage,
    cards,
    notes,
    live: || Box::new(Gain::default()),
    sketch,
    own: None,
};

fn place(x: f32, y: f32) -> Pos {
    point(px(x), px(y))
}

fn bounds((x, y, w, h): Frame) -> Rect {
    Rect::new(place(x, y), size(px(w), px(h)))
}

fn in_stage(layout: Layout, (x, y, w, h): Frame) -> Frame {
    let (left, top, ..) = layout.stage();
    (left + x, top + y, w, h)
}

fn fan_point(center: Pos, angle: f64, radius: f32) -> Pos {
    let (sine, cosine) = angle.sin_cos();
    center + place(radius * sine as f32, -radius * cosine as f32)
}

/// A pair and its negative lie on the same axis.
fn direction([left, right]: [f64; 2]) -> Option<f64> {
    if left == 0. && right == 0. {
        return None;
    }
    let angle = (right - left).atan2(right + left);
    Some(if angle > FRAC_PI_2 {
        angle - PI
    } else if angle < -FRAC_PI_2 {
        angle + PI
    } else {
        angle
    })
}

/// What comes out of each input alone, whatever Gain is.
fn columns(values: &Values, width: f64) -> [[f64; 2]; 2] {
    let [a, b, c, d] = gain_matrix(&|id| match id {
        LEVEL => 0.,
        WIDTH => width,
        _ => values[&id],
    });
    [[a, c], [b, d]]
}

/// Of the left input and of the right one. Both ends of the ground are the same direction, and a
/// line on it goes to the end where it lies with a little less width, or at no width with a little
/// more. If no width takes it away from there, each side has its own end, or both go left if they
/// come out the same.
fn angles(values: &Values) -> [Option<f64>; 2] {
    let width = values[&WIDTH];
    let [left, right] = columns(values, width);
    let found = [left, right].map(direction);
    let beside = if width > INSIDE {
        width - INSIDE
    } else {
        width + INSIDE
    };
    let beside = columns(values, beside).map(direction);
    let ends = if left == right {
        [-FRAC_PI_2; 2]
    } else if values[&SWAP] == 0. {
        [-FRAC_PI_2, FRAC_PI_2]
    } else {
        [FRAC_PI_2, -FRAC_PI_2]
    };
    let is_off_ground = |angle: &f64| angle.abs() < FRAC_PI_2 - 1e-9;
    std::array::from_fn(|i| {
        let angle = found[i]?;
        let end = beside[i].filter(is_off_ground).unwrap_or(ends[i]);
        Some(if is_off_ground(&angle) {
            angle
        } else {
            FRAC_PI_2.copysign(end)
        })
    })
}

fn close(a: Pos, b: Pos) -> bool {
    (a - b).magnitude() < 0.01
}

fn one_channel(values: &Values) -> bool {
    values[&CHANNEL] != 0.
}

fn width_turns(values: &Values) -> bool {
    values[&MONO] == 0.
        && !one_channel(values)
        && values[&MID] > -96.
        && values[&SIDE] > -96.
        && values[&BALANCE].abs() < 100.
}

/// The ends of the two lines in the stage, of the left input and of the right one.
fn tips(values: &Values) -> [Option<Pos>; 2] {
    angles(values).map(|angle| angle.map(|a| fan_point(place(CENTER, FOOT), a, TIP)))
}

fn are_one(tips: [Option<Pos>; 2]) -> bool {
    matches!(tips, [Some(a), Some(b)] if close(a, b))
}

/// To which side each tip lies from the other one. Where both are one, the left input goes left.
fn sides(tips: [Option<Pos>; 2]) -> [f32; 2] {
    match tips {
        [Some(a), Some(b)] if a.x > b.x => [1., -1.],
        _ => [-1., 1.],
    }
}

/// How far each grip stands beside its tip, so that a hand finds both where the tips are near.
fn aside(tips: [Option<Pos>; 2]) -> [f32; 2] {
    let [Some(a), Some(b)] = tips else {
        return [0.; 2];
    };
    if close(a, b) {
        return [0.; 2];
    }
    let by = (12. - f32::from((a.x - b.x).abs()) * 0.5).max(0.);
    sides(tips).map(|side| side * by)
}

/// Turns Stereo Width so that the line of this input ends at a place across the fan.
struct WidthAt {
    /// The sum and the difference of both sides at no width and at the usual one. Between them
    /// and beyond both are straight lines.
    ends: [[f64; 2]; 2],
    /// The widths that a pull reaches from where it begins, without a jump of the line to the
    /// other end of the ground. A closed fan opens to either side, because one input goes where
    /// the other one would go with a width below 0.
    reach: [f64; 2],
}

impl WidthAt {
    fn new(values: &Values, side: usize) -> Self {
        let ends = [0., 100.].map(|width| {
            let [l, r] = columns(values, width)[side];
            [r + l, r - l]
        });
        let least = if are_one(tips(values)) { -200. } else { 0. };
        let [[a, _], [c, _]] = ends;
        let ground = 100. * a / (a - c);
        // On the ground itself, the line is where less width has it, and at no width where more has.
        let reach = if ground.abs() < 1e-6 {
            [least, 200.]
        } else if values[&WIDTH] > ground + 1e-6 {
            [f64::max(least, ground + INSIDE).min(200.), 200.]
        } else if ground > least {
            [least, ground.min(200.)]
        } else {
            [least, 200.]
        };
        Self { ends, reach }
    }

    /// From -1 at the left end of the fan to 1 at the right.
    fn place(&self, width: f64) -> f64 {
        let [[a, b], [c, d]] = self.ends;
        let way = width * 0.01;
        let (sum, difference) = (a + way * (c - a), b + way * (d - b));
        direction([sum - difference, sum + difference]).map_or(0., f64::sin)
    }

    fn width(&self, at: f64) -> f64 {
        let at = at.clamp(-1., 1.);
        let [[a, b], [c, d]] = self.ends;
        let up = (1. - at * at).sqrt();
        let [least, most] = self.reach;
        let (from, to) = (self.place(least + INSIDE), self.place(most - INSIDE));
        let width = if (at - from) * (at - to) < 0. {
            100. * (at * a - up * b) / (up * (d - b) - at * (c - a))
        } else if (at - from).abs() < (at - to).abs() {
            least
        } else {
            most
        };
        width.clamp(least, most).abs()
    }
}

fn balance_at(value: f64) -> Pos {
    place(CENTER + value as f32, RAIL.1 + RAIL.3 * 0.5)
}

fn stage(panel: &Panel, layout: Layout, cx: &Context<Panel>) -> Div {
    let params = panel.parameters.read(cx);
    let values = params.values();
    let balance = balance_at(values[&BALANCE]);
    let pull = Pull::to(BALANCE_KEY.into(), vec![BALANCE], balance, |at| {
        vec![(BALANCE, f64::from((at.x - px(CENTER)) / px(1.)))]
    });
    let caption_at = point(balance.x, px(RAIL.1 - 12.));
    let side = if caption_at.x > px(CENTER) {
        Side::EndsAt(caption_at - place(14., 0.))
    } else {
        Side::At(caption_at + place(14., 0.))
    };
    let balance_name = look::name(params, balance, &[BALANCE])
        .side(side)
        .within(bounds((RIGHT, RAIL.1 - 20., RIGHT_END - RIGHT, 16.)))
        .without_leader();

    let ends = tips(values);
    let (_, live) = panel.family.as_ref().expect("the window of a Gain");
    let shown = live.read(cx).shown();
    // While a hand pulls, the grips keep their distance, so that they stay under it.
    let aside = aside(shown.before.map_or(ends, tips));
    let beside: [_; 2] = std::array::from_fn(|i| ends[i].map(|tip| tip + place(aside[i], 0.)));
    let can_turn = width_turns(values) && !look::is_quiet(params, WIDTH);
    let has_grip = [can_turn && !are_one(ends), can_turn];
    let grips: [_; 2] = std::array::from_fn(|i| beside[i].filter(|_| has_grip[i]));
    let ink = look::signal(!panel.data.bypassed, look::INK);
    let letter = |says, at: Pos| {
        let near = grips
            .iter()
            .flatten()
            .any(|grip| (at.x - grip.x).abs() < px(12.) && (at.y - grip.y).abs() < px(18.));
        let x = f32::from(at.x) - 6.;
        let y = f32::from(at.y) - if near { 29. } else { 8. };
        placed((x, y, 12., 16.)).child(axis_word(says).text_color(ink).text_center())
    };
    let leaders = gpui::canvas(
        |_, _, _| (),
        move |b, (), w, _| {
            for (tip, grip) in ends.into_iter().zip(grips) {
                if let (Some(tip), Some(at)) = (tip, grip)
                    && (at.x - tip.x).abs() > px(1.)
                {
                    let line = || straight(&[b.origin + tip, b.origin + at], 1., ink.opacity(0.58));
                    if let Some((path, color)) = drawing::made_for(w.scale_factor(), line) {
                        w.paint_path(path, color);
                    }
                }
            }
        },
    );
    let width_name = look::name(params, place(CENTER, FOOT + 11.), &[WIDTH]);
    let width_name = placed((RIGHT, FOOT + 3., RIGHT_END - RIGHT, 16.))
        .flex()
        .justify_center()
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(4.))
                .px(px(4.))
                .rounded(px(3.))
                .bg(rgb(parts::tags::GROUND))
                .children(width_name.texts()),
        );

    placed(layout.stage())
        .child(leaders.absolute().size_full())
        .child(names(vec![balance_name], Vec::new()).size_full())
        .when(can_turn, |stage| stage.child(width_name))
        .child(letter("M", place(CENTER, FAN.1 + 8.)))
        .children(["L", "R"].into_iter().enumerate().filter_map(|(i, says)| {
            let x = beside[i]?.x + px(15. * sides(ends)[i]);
            let x = x.clamp(px(RIGHT + 6.), px(RIGHT_END - 6.));
            Some(letter(says, point(x, ends[i]?.y.min(px(FOOT - 8.)))))
        }))
        .child(look::grip_at(params, balance, Way::Across, pull))
        .children(grips.into_iter().enumerate().filter_map(|(i, at)| {
            let at = at?;
            let (start, turn) = (values[&WIDTH], WidthAt::new(values, i));
            let middle = px(CENTER + aside[i]);
            let pull = Pull::to(WIDTH_KEYS[i].into(), vec![WIDTH], at, move |to| {
                let is_moved = (to.x - at.x).abs() > px(0.001);
                let place = f64::from((to.x - middle) / px(TIP));
                vec![(WIDTH, if is_moved { turn.width(place) } else { start })]
            });
            Some(look::grip_at(params, at, Way::Across, pull))
        }))
}

fn cards(panel: &Panel, layout: Layout, cx: &Context<Panel>) -> Div {
    let params = panel.parameters.read(cx);
    let dials = [
        Slot::new(LEVEL, Ring::Large).wide(150.),
        Slot::new(BALANCE, Ring::Middle).wide(126.),
        Slot::new(WIDTH, Ring::Middle).wide(138.),
        Slot::new(BASS_MONO, Ring::Small).wide(122.),
    ];
    let knobs = look::knob_row(
        layout.knobs(),
        n!("Gain"),
        params,
        !panel.data.bypassed,
        dials,
    );
    let buttons = [
        (SWAP, n!("Swap Channels")),
        (INVERT_LEFT, n!("Invert L")),
        (INVERT_RIGHT, n!("Invert R")),
        (DC_FILTER, n!("DC Filter")),
    ];
    let card = look::lit_card(layout.cards(), n!("Channel"))
        .child(
            placed((8., 8., 102., 24.)).child(
                look::switch(params, MONO, n!("Mono"))
                    .w_full()
                    .text_size(px(13.))
                    .font_weight(FontWeight::SEMIBOLD),
            ),
        )
        .child(
            placed((118., 8., 260., 24.))
                .flex()
                .items_center()
                .gap(px(9.))
                .child(axis_word(t!("Channel")).text_color(rgb(look::DIM)))
                .child(look::tabs(params, CHANNEL).flex_1()),
        )
        .child(placed((386., 8., 142., 24.)).child(look::datum(params, MID)))
        .child(placed((8., 40., 370., 24.)).flex().gap(px(4.)).children(
            buttons.map(|(id, name)| look::switch(params, id, name).flex_auto().px(px(5.))),
        ))
        .child(placed((386., 40., 142., 24.)).child(look::datum(params, SIDE)));
    div().child(knobs).child(card)
}

fn notes(shown: &Shown) -> BTreeMap<u16, Note> {
    let mut notes = BTreeMap::<u16, Note>::new();
    for id in [LEVEL, MID, SIDE] {
        let value = shown.values[&id];
        let note = notes.entry(id).or_default();
        say_silence(note, value);
        if value >= 0.05 {
            let knob = Effect::Gain.parameter(id).expect("a Gain has it");
            let value = crate::widgets::parameters::value_of(knob, value);
            note.says = Some(format!("+{value}"));
        }
    }
    say_off(
        notes.entry(BASS_MONO).or_default(),
        0.,
        shown.values[&BASS_MONO],
    );
    notes.entry(INVERT_LEFT).or_default().name = Some(t!("Invert L"));
    notes.entry(INVERT_RIGHT).or_default().name = Some(t!("Invert R"));
    // One side alone goes to both, and then nothing is left of the difference between them.
    let one_side = one_channel(shown.heard).then(|| t!("Needs both channels"));
    let in_mono = (shown.heard[&MONO] != 0.).then(|| t!("Has no effect in Mono"));
    for id in [WIDTH, SIDE, BASS_MONO, SWAP] {
        notes.entry(id).or_default().quiet = one_side.or(in_mono);
    }
    notes.entry(MONO).or_default().quiet = one_side;
    notes
}

#[derive(Clone, Copy, Default, PartialEq)]
struct Readings {
    bars: [[f32; 2]; 2],
    high: Option<[f32; 2]>,
    correlation: Option<f64>,
}

impl Readings {
    fn change(self) -> String {
        self.high.filter(|high| high[0] > 0.).map_or_else(
            || "—".into(),
            |[input, output]| signed_db(db(output) - db(input), true),
        )
    }
}

struct Gain {
    seen: u64,
    /// The next answer is still about another song.
    skips: bool,
    ear: Ear,
    /// Whether the bars, the fan and the correlation are those of now.
    is_live: bool,
    readings: Readings,
    bins: [f64; BINS],
    /// When the fan was made.
    shaped: Option<Instant>,
    new_highs: bool,
}

impl Default for Gain {
    fn default() -> Self {
        Self {
            seen: 0,
            skips: false,
            ear: Ear::default(),
            is_live: false,
            readings: Readings::default(),
            bins: [0.; BINS],
            shaped: None,
            new_highs: true,
        }
    }
}

fn db(peak: f32) -> f64 {
    20. * f64::from(peak).log10()
}

fn meter_way(peak: f32) -> f32 {
    ((db(peak) + 48.) / 54.).clamp(0., 1.) as f32
}

fn signed_db(db: f64, always_signed: bool) -> String {
    if db == f64::NEG_INFINITY {
        return t!("{db} dB", db = "−∞");
    }
    let sign = if db < 0. {
        "−"
    } else if db > 0. || always_signed {
        "+"
    } else {
        ""
    };
    let db = format!("{sign}{:.1}", db.abs());
    t!("{db} dB", db)
}

fn pair_stats(left: &[f32], right: &[f32]) -> ([f64; BINS], Option<f64>) {
    let mut bins = [0_f64; BINS];
    let (mut ll, mut rr, mut lr) = (0., 0., 0.);
    for (&left, &right) in left.iter().zip(right) {
        let (l, r) = (f64::from(left), f64::from(right));
        ll += l * l;
        rr += r * r;
        lr += l * r;
        if let Some(angle) = direction([l, r]) {
            let bin = (24. + 48. * angle / PI).round() as usize;
            bins[bin] = bins[bin].max(l.hypot(r) * FRAC_1_SQRT_2);
        }
    }
    let horizon = bins[0].max(bins[BINS - 1]);
    (bins[0], bins[BINS - 1]) = (horizon, horizon);
    let correlation = (ll > 0. && rr > 0.).then(|| (lr / (ll * rr).sqrt()).clamp(-1., 1.));
    (bins, correlation)
}

impl Gain {
    fn listen(&mut self, news: &News) -> bool {
        let before = self.readings;
        let old_bins = self.bins;
        let seen = self.seen;
        let mut slices = news.ask.slices(&mut self.seen);
        if std::mem::take(&mut self.skips) {
            slices.clear();
        }
        let was_song = self.ear.is_song;
        let is_live = self.ear.hear(&slices, news);
        let was_live = std::mem::replace(&mut self.is_live, is_live);
        let begins = self.ear.is_song && !was_song;
        self.new_highs |= begins;
        if begins || is_live && !was_live {
            self.bins.fill(0.);
            self.shaped = None;
        }
        // The window was closed for so long that it does not know what it has missed, or the
        // device was made anew meanwhile.
        self.new_highs |= self.seen < seen || self.seen - seen > slices.len() as u64;
        for (at, slice) in slices {
            if at.is_none() {
                // A window can miss a short stop between two pictures. What one plays while the
                // song stands is not a part of it.
                self.new_highs = true;
                continue;
            }
            let high = if std::mem::take(&mut self.new_highs) {
                [0.; 2]
            } else {
                self.readings.high.unwrap_or_default()
            };
            self.readings.high = Some([high[0].max(slice.input), high[1].max(slice.output)]);
        }
        let (mut left, mut right) = ([0.; 2048], [0.; 2048]);
        // None while the device writes, and none of a bypassed one: then the last picture stays.
        // Asked also in silence, so that the samples are there when a sound begins.
        let n = news.ask.pair(&mut left, &mut right);
        self.readings.bars = [[0.; 2]; 2];
        if is_live {
            self.readings.bars =
                [news.meters.input, news.meters.output].map(|side| side.map(meter_way));
            let last = *self.shaped.get_or_insert(news.now);
            if n > 0 {
                self.shaped = Some(news.now);
                let dt = news.now.saturating_duration_since(last).as_secs_f64();
                let fall = (-1.6 * dt).exp();
                let (bins, correlation) = pair_stats(&left[..n], &right[..n]);
                for (old, now) in self.bins.iter_mut().zip(bins) {
                    let next = now.max(*old * fall);
                    *old = if next < 1e-5 { 0. } else { next };
                }
                self.readings.correlation = correlation;
            }
        } else {
            self.readings.correlation = None;
        }
        self.readings != before
            || self.bins != old_bins
            || (is_live != was_live && self.bins.iter().any(|&bin| bin > 0.))
    }
}

impl Alive for Gain {
    fn forget(&mut self) {
        *self = Self {
            seen: self.seen,
            skips: true,
            ..Self::default()
        };
    }

    fn hear(&mut self, news: &News, _: Open) -> Wants {
        Wants::pictures(self.listen(news))
    }

    fn pictures(&self, shown: &Shown, layout: Layout) -> Vec<Picture> {
        let on = shown.is_on;
        let is_live = self.is_live && on;
        let bars = if is_live {
            self.readings.bars
        } else {
            [[0.; 2]; 2]
        };
        let correlation = self.readings.correlation.filter(|_| is_live);
        vec![
            grid_picture(layout, on),
            meters(layout, bars, on),
            contour(layout, self.bins, is_live, on),
            directions(layout, shown.heard, shown.values, on),
            correlation_picture(layout, correlation, on),
        ]
    }

    fn words(&self, shown: &Shown, layout: Layout) -> Vec<(Frame, Div)> {
        let on = shown.is_on;
        let Readings {
            high, correlation, ..
        } = self.readings;
        let correlation = correlation.filter(|_| on);
        let warning = correlation.filter(|&r| r < 0.).map(|_| warning_word(on));
        let number = |text: String, tint, size| {
            axis_word(text)
                .text_size(px(size))
                .line_height(px(if size > 12. { 32. } else { 16. }))
                .text_color(look::signal(on, tint))
                .font_weight(FontWeight::SEMIBOLD)
                .font_features(widgets::even_digits())
                .text_right()
        };
        let label = |text| {
            axis_word(text)
                .text_size(px(12.))
                .text_color(look::signal(on, look::DIM))
                .font_weight(FontWeight::SEMIBOLD)
        };
        let mut words = Vec::new();
        for (i, name) in [t!("Input"), t!("Output")].into_iter().enumerate() {
            let peak = high.map(|peaks| peaks[i]);
            let ink = if peak.is_some_and(|peak| peak > 1.) {
                OVER
            } else {
                look::INK
            };
            let y = HEADS[i] + 1.;
            let says = peak.map_or_else(|| "—".into(), |peak| signed_db(db(peak), false));
            words.push(((LEFT, y, 90., 16.), label(name)));
            words.push(((LEFT + LEVELS - 66., y, 66., 16.), number(says, ink, 12.)));
            for (letter, (_, y, _, h)) in ["L", "R"].into_iter().zip(BARS[i]) {
                let word = axis_word(letter).text_color(look::signal(on, look::DIM));
                words.push(((LEFT, y + h * 0.5 - 8., 9., 16.), word));
            }
        }
        let (x, y, w, h) = PEAK_CHANGE;
        words.push(((x, y + 8., 100., 16.), label(t!("Peak Change"))));
        words.push((
            (x + 100., y, w - 100., h),
            number(self.readings.change(), look::HELD_TEXT, 25.),
        ));
        let row = div()
            .flex()
            .items_center()
            .justify_between()
            .child(label(t!("Correlation")))
            .children(warning);
        words.push((CORRELATION, row));
        let says = correlation.map_or_else(|| "—".into(), correlation_text);
        let ink = if correlation.is_some_and(|r| r < 0.) {
            WARNING
        } else {
            look::HELD_TEXT
        };
        words.push((CORRELATION_VALUE, number(says, ink, 12.)));
        let (x, y, w, h) = CORRELATION_SCALE;
        let ends = div()
            .flex()
            .justify_between()
            .text_color(look::signal(on, look::DIM))
            .child(axis_word("−1"))
            .child(axis_word("+1"));
        words.push(((x, y, w, h), ends));
        words
            .into_iter()
            .map(|(at, word)| (in_stage(layout, at), word))
            .collect()
    }
}

fn correlation_text(r: f64) -> String {
    format!("{r:+.2}").replace('-', "−")
}

fn warning_word(on: bool) -> Div {
    axis_word(t!("Gets quieter in mono")).text_color(look::signal(on, WARNING))
}

fn grid_picture(layout: Layout, on: bool) -> Picture {
    Picture {
        at: layout.stage(),
        of: Vec::new(),
        draw: Box::new(move |b| {
            let inside = |(x, y, w, h)| Rect::new(b.origin + place(x, y), size(px(w), px(h)));
            let mut shapes = Vec::new();
            let divider = inside(DIVIDER);
            shapes.extend(upright(divider, divider.left(), 1., rgba(0xffffff1c)));
            let rail = inside(RAIL);
            shapes.extend(level(rail, rail.center().y, 2., rgba(0xffffff40)));
            for x in [rail.left(), rail.center().x, rail.right()] {
                let tick = Rect::centered_at(point(x, rail.center().y), size(px(1.), px(8.)));
                shapes.extend(upright(tick, x, 1., look::signal(on, look::DIM)));
            }
            let center = b.origin + place(CENTER, FOOT);
            for n in 1..=3 {
                let radius = FAN.3 * n as f32 / 3.;
                let arc =
                    (0..=56).map(|i| fan_point(center, PI * (f64::from(i) / 56. - 0.5), radius));
                let ink = rgba(if n == 3 { 0xffffff30 } else { LINE });
                shapes.extend(straight(&arc.collect::<Vec<_>>(), 1., ink));
            }
            for n in -2..=2 {
                let end = fan_point(center, f64::from(n) * PI / 4., FAN.3);
                shapes.extend(straight(&[center, end], 1., rgba(0xffffff32)));
            }
            shapes
        }),
    }
}

fn meters(layout: Layout, bars: [[f32; 2]; 2], on: bool) -> Picture {
    const UNITY: f32 = 48. / 54.;
    Picture {
        at: layout.stage(),
        of: bars.into_iter().flatten().map(f64::from).collect(),
        draw: Box::new(move |b| {
            let mut shapes = Vec::new();
            for (i, (frames, fills)) in BARS.into_iter().zip(bars).enumerate() {
                for ((x, y, w, h), fill) in frames.into_iter().zip(fills) {
                    let rail = Rect::new(b.origin + place(x, y), size(px(w), px(h)));
                    let edge = |way| drawing::on_edge(rail.left() + rail.size.width * way);
                    let tint = look::signal(on, [0xbfc7c7, look::GREEN][i]);
                    shapes.extend(drawing::rounded(rail, px(2.), rgb(0x333738)));
                    let mut colored = |from, to, tint| {
                        let width = edge(to) - edge(from);
                        if width >= drawing::whole(px(1.)) {
                            let part = Rect::new(
                                point(edge(from), rail.top()),
                                size(width, rail.size.height),
                            );
                            shapes.extend(drawing::rounded(part, px(2.).min(width * 0.5), tint));
                        }
                    };
                    colored(0., fill.min(UNITY), tint);
                    colored(UNITY, fill, look::signal(on, OVER));
                    let x = rail.left() + rail.size.width * UNITY;
                    let tick = Rect::centered_at(point(x, rail.center().y), size(px(1.), px(9.)));
                    shapes.extend(upright(tick, x, 1., look::signal(on, 0xbec5c4)));
                }
            }
            shapes
        }),
    }
}

fn radii(bins: [f64; BINS]) -> [f64; BINS] {
    let mut radii = bins.map(|bin| 108. * bin.clamp(0., 1.).sqrt());
    let most = radii.into_iter().fold(0., f64::max);
    if most > 0. {
        for _ in 0..2 {
            radii = std::array::from_fn(|i| {
                let before = if i == 0 { BINS - 2 } else { i - 1 };
                let after = if i == BINS - 1 { 1 } else { i + 1 };
                0.25 * radii[before] + 0.5 * radii[i] + 0.25 * radii[after]
            });
        }
        let scale = most / radii.into_iter().fold(0., f64::max);
        radii = radii.map(|r| r * scale);
    }
    radii
}

fn contour(layout: Layout, bins: [f64; BINS], is_live: bool, on: bool) -> Picture {
    let strength: f32 = if is_live { 1. } else { 0.5 };
    let has_shape = bins != [0.; BINS];
    let strength_in_picture = if has_shape { f64::from(strength) } else { 0. };
    Picture {
        at: in_stage(layout, FAN),
        of: bins.into_iter().chain([strength_in_picture]).collect(),
        draw: Box::new(move |b| {
            if !has_shape {
                return Vec::new();
            }
            let center = point(b.center().x, b.bottom());
            let edge = radii(bins);
            let points: [Pos; BINS] = std::array::from_fn(|i| {
                fan_point(center, PI * (i as f64 / 48. - 0.5), edge[i] as f32)
            });
            let colors = [0xa7eb75, 0x49ab79].map(|ink| look::signal(on, ink));
            let colors = [
                colors[0].opacity(0.66 * strength),
                colors[1].opacity(0.21 * strength),
            ];
            shaded_below(&points, b, colors)
                .into_iter()
                .chain(straight(
                    &points,
                    1.6,
                    look::signal(on, look::GREEN).opacity(strength),
                ))
                .collect()
        }),
    }
}

/// The lines and the part of the balance rail that follow what sounds.
fn directions(layout: Layout, heard: &Values, set: &Values, on: bool) -> Picture {
    let balance = heard[&BALANCE];
    let heard = angles(heard);
    let set = angles(set);
    let of = set
        .into_iter()
        .chain(heard)
        .map(|angle| angle.unwrap_or(10.));
    Picture {
        at: layout.stage(),
        of: of.chain([balance]).collect(),
        draw: Box::new(move |b| {
            let center = b.origin + place(CENTER, FOOT);
            let ends = |angles: [Option<f64>; 2]| {
                angles.map(|angle| angle.map(|a| fan_point(center, a, TIP)))
            };
            let heard = ends(heard);
            let set = ends(set);
            let ink = look::signal(on, 0xf5f8f5);
            let mut shapes = Vec::new();
            let middle = b.origin + balance_at(0.);
            if balance != 0. {
                let to = b.origin + balance_at(balance);
                shapes.extend(straight(&[middle, to], 2., look::signal(on, look::GREEN)));
            }
            let mut drawn: Vec<Pos> = heard.into_iter().flatten().collect();
            for end in set.into_iter().flatten() {
                if !drawn.iter().any(|&other| close(end, other)) {
                    shapes.extend(straight(&[center, end], 1.4, ink.opacity(0.55)));
                    drawn.push(end);
                }
            }
            for (i, end) in heard.into_iter().enumerate() {
                if let Some(end) = end
                    && (i == 0 || heard[0].is_none_or(|other| !close(end, other)))
                {
                    shapes.extend(straight(&[center, end], 1.65, ink));
                }
            }
            shapes
        }),
    }
}

fn correlation_picture(layout: Layout, correlation: Option<f64>, on: bool) -> Picture {
    let (x, y, w, h) = CORRELATION_SCALE;
    Picture {
        at: in_stage(layout, (x + 22., y, w - 44., h)),
        of: vec![correlation.unwrap_or(2.)],
        draw: Box::new(move |b| {
            let y = b.center().y;
            let mut shapes = Vec::from_iter(level(b, y, 3., rgb(0x414745)));
            let x = b.center().x;
            let tick = Rect::centered_at(point(x, y), size(px(1.), px(9.)));
            shapes.extend(upright(tick, x, 1., look::signal(on, look::DIM)));
            if let Some(r) = correlation {
                let x = b.left() + b.size.width * ((1. + r) * 0.5) as f32;
                let mark = Rect::centered_at(point(x, y), size(px(4.), px(11.)));
                let ink = if r < 0. { WARNING } else { look::GREEN };
                let edge = Rect::centered_at(point(x, y), size(px(6.), px(13.)));
                shapes.extend(drawing::rounded(edge, px(3.), rgb(0x111111)));
                shapes.extend(drawing::rounded(mark, px(2.), look::signal(on, ink)));
            }
            shapes
        }),
    }
}

fn sketch(values: &Values, (w, h): (f32, f32)) -> Sketch {
    let foot = h - 2.;
    let center = (w * 0.5, foot);
    let gain = if values[&LEVEL] == -96. {
        0.
    } else {
        10_f64.powf(values[&LEVEL] / 20.)
    };
    let radius = 15. * gain.sqrt().clamp(0.2, 1.2) as f32;
    let mut sketch = Sketch::default().line(vec![(1., foot), (w - 1., foot)], 1., Ink::Behind);
    let mut previous = None;
    for angle in angles(values).into_iter().flatten() {
        let end = fan_point(place(center.0, center.1), angle, radius);
        if previous.is_none_or(|other| !close(end, other)) {
            sketch = sketch.line(vec![center, (end.x.into(), end.y.into())], 1.6, Ink::Front);
            previous = Some(end);
        }
    }
    sketch
}

#[cfg(feature = "capture")]
pub(in crate::effect_panel) mod captures {
    use super::*;
    use crate::effect_panel::capture::FamilyCapture;
    use bench::{Bench, guitars, preset};

    const PLAIN: FamilyCapture = FamilyCapture::new(Face::Fx(Effect::Gain), LAYOUT, &GAIN);
    const PLAYING: FamilyCapture = FamilyCapture {
        prepare: Some(|panels, data, cx| play(panels, data, &[], cx)),
        ..PLAIN
    };

    pub(in crate::effect_panel) const ROWS: &[(&str, FamilyCapture)] = &[
        ("effect-gain", PLAYING),
        (
            "effect-gain-pulled",
            FamilyCapture {
                prepare: Some(|panels, data, cx| play(panels, data, &[(WIDTH, 150.)], cx)),
                input: Some(hold_width),
                ..PLAYING
            },
        ),
        (
            "effect-gain-balance",
            FamilyCapture {
                prepare: Some(|panels, data, cx| play(panels, data, &[(BALANCE, -40.)], cx)),
                input: Some(hold_balance),
                ..PLAYING
            },
        ),
        (
            "effect-gain-presets",
            FamilyCapture {
                browse: true,
                ..PLAYING
            },
        ),
        (
            "effect-gain-rest",
            FamilyCapture {
                prepare: Some(|panels, data, cx| {
                    let (slot, mut bench) = prepare(panels, data, &[], &[], cx);
                    bench.show(2., (&guitars, None), slot, panels, cx);
                    bench.stand(9_600, &|_| [0.; 2]);
                    bench.tell(|news| panels.hear(slot, news, cx));
                }),
                ..PLAIN
            },
        ),
        (
            "effect-gain-live",
            FamilyCapture {
                prepare: Some(|panels, data, cx| {
                    let (slot, mut bench) = prepare(panels, data, &[], &[], cx);
                    bench.show(2., (&guitars, None), slot, panels, cx);
                    bench.stand(9_600, &|_| [0.; 2]);
                    bench.tell(|news| panels.hear(slot, news, cx));
                    let sound = |frame| {
                        let [left, right] = guitars(frame);
                        [left * 0.5, right]
                    };
                    for _ in 0..2 {
                        bench.stand(4_096, &sound);
                        bench.tell(|news| panels.hear(slot, news, cx));
                    }
                }),
                ..PLAIN
            },
        ),
        (
            "effect-gain-fresh",
            FamilyCapture {
                prepare: Some(|panels, data, cx| {
                    let (slot, bench) = prepare(panels, data, &[], &[], cx);
                    bench.tell(|news| panels.hear(slot, news, cx));
                }),
                ..PLAIN
            },
        ),
        (
            "effect-gain-curve",
            FamilyCapture {
                prepare: Some(|panels, mut data, cx| {
                    data.automated.extend([BALANCE, WIDTH]);
                    let heard = [(BALANCE, 35.), (WIDTH, 150.)];
                    let (slot, mut bench) = prepare(panels, data, &[], &heard, cx);
                    bench.show(2., (&guitars, None), slot, panels, cx);
                }),
                ..PLAYING
            },
        ),
        (
            "effect-gain-hands",
            FamilyCapture {
                family: &OTHERS,
                ..PLAYING
            },
        ),
        (
            "effect-gain-mono",
            FamilyCapture {
                prepare: Some(|panels, data, cx| play(panels, data, &[(MONO, 1.)], cx)),
                ..PLAYING
            },
        ),
        (
            "effect-gain-flipped",
            FamilyCapture {
                prepare: Some(|panels, data, cx| play(panels, data, &[(INVERT_LEFT, 1.)], cx)),
                ..PLAYING
            },
        ),
        (
            "effect-gain-closed",
            FamilyCapture {
                prepare: Some(|panels, data, cx| play(panels, data, &[(WIDTH, 0.)], cx)),
                ..PLAYING
            },
        ),
    ];

    const OTHERS: Family = Family {
        notes: |shown| {
            let mut notes = notes(shown);
            for knob in Effect::Gain.parameters() {
                notes.entry(knob.id).or_default().hand = Some("Anna".into());
            }
            notes
        },
        ..GAIN
    };

    fn prepare(
        panels: &mut Panels,
        data: PanelData,
        changes: &[(u16, f64)],
        heard: &[(u16, f64)],
        cx: &mut Context<Panels>,
    ) -> (u128, Bench) {
        let changes = [&[(LEVEL, -2.)], changes].concat();
        let data = preset(data, ("Wider", t!("Guitars")), &changes);
        let slot = data.slot;
        let playing = with(&data.values, heard);
        panels.set_data(vec![data], cx);
        (slot, Bench::new(Effect::Gain, &playing))
    }

    fn play(
        panels: &mut Panels,
        data: PanelData,
        changes: &[(u16, f64)],
        cx: &mut Context<Panels>,
    ) {
        let (slot, mut bench) = prepare(panels, data, changes, &[], cx);
        bench.show(2., (&guitars, None), slot, panels, cx);
    }

    fn hold_width(panels: &Entity<Panels>, w: &mut Window, cx: &mut App) {
        let at = |panel: &Panel, _: &Window, cx: &App| {
            let [_, right] = tips(panel.parameters.read(cx).values());
            let (x, y, ..) = LAYOUT.stage();
            place(x, y) + right.expect("the line of the right input")
        };
        bench::press(panels, at, w, cx);
    }

    fn hold_balance(panels: &Entity<Panels>, w: &mut Window, cx: &mut App) {
        let at = |panel: &Panel, _: &Window, cx: &App| {
            let balance = panel.parameters.read(cx).value(BALANCE);
            let (x, y, ..) = LAYOUT.stage();
            place(x, y) + balance_at(balance)
        };
        bench::press(panels, at, w, cx);
    }
}
