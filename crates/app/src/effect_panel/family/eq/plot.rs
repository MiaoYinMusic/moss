//! The axes, samples and band centres of the EQ, in points from the corner of the stage.

use super::{AMOUNT, AUTO_GAIN, BANDS, EqBand, OUTPUT_GAIN};
use moss_effects::{Effect, EqChannels, EqCurve, EqType};
use std::rc::Rc;
use std::{cell::OnceCell, collections::BTreeMap};

pub(super) const LEFT: f64 = 42.;
pub(super) const TOP: f64 = 51.;
pub(super) const WIDTH: f64 = 730.;
pub(super) const HEIGHT: f64 = 176.;
pub(super) const RIGHT: f64 = LEFT + WIDTH;
pub(super) const BOTTOM: f64 = TOP + HEIGHT;

const ZERO: f64 = TOP + HEIGHT / 2.;
#[derive(Clone, Copy, PartialEq)]
pub(super) struct Plot {
    pub scale_db: f64,
}

impl Plot {
    pub(super) fn y(self, db: f64) -> f64 {
        ZERO - (HEIGHT / 2.) * db / self.scale_db
    }

    pub(super) fn db(self, y: f64) -> f64 {
        (ZERO - y) * self.scale_db / (HEIGHT / 2.)
    }
}

/// Whether a line changes with this number. The others only say when a band moves.
pub(super) fn is_in_a_line(id: u16) -> bool {
    let is_when = |band: &EqBand| [band.threshold, band.attack, band.release].contains(&id);
    id != AUTO_GAIN && !BANDS.iter().any(is_when)
}

pub(super) fn x(hz: f64) -> f64 {
    LEFT + WIDTH * (hz / 20.).log10() / 3.
}

pub(super) fn hz(x: f64) -> f64 {
    20. * 1000_f64.powf((x - LEFT) / WIDTH)
}

pub(super) fn spaced(steps: u16) -> impl Iterator<Item = f64> {
    (0..=steps).map(move |i| LEFT + WIDTH * (f64::from(i) / f64::from(steps)))
}

pub(super) fn value(values: &BTreeMap<u16, f64>, id: u16) -> f64 {
    Effect::Eq.parameter(id).map_or(0., |p| {
        p.clamp(values.get(&id).copied().unwrap_or(p.default))
    })
}

pub(super) fn curve(values: &BTreeMap<u16, f64>, rate: f64) -> EqCurve {
    EqCurve::new(|id| value(values, id), rate)
}

/// A place across the plot and its level in dB. A change of scale keeps these samples.
pub(super) type Line = Vec<(f64, f64)>;

#[derive(Clone)]
pub(super) struct Band {
    pub kind: EqType,
    pub channels: EqChannels,
    pub centre: f64,
    pub line: Option<Rc<Line>>,
    pub travel: Option<Rc<Line>>,
    moving: Option<Rc<Line>>,
    steps: u16,
}

impl Band {
    fn line(curve: &EqCurve, band: usize, centre: f64, steps: u16) -> Rc<Line> {
        let at = |i| {
            let u = 2. * f64::from(i) / f64::from(steps) - 1.;
            let edge = if u < 0. {
                centre - LEFT
            } else {
                RIGHT - centre
            };
            (centre + u.signum() * edge * u * u).clamp(LEFT, RIGHT)
        };
        Rc::new(
            (0..=steps)
                .map(|i| {
                    let x = at(i);
                    (x, curve.band(band, hz(x)))
                })
                .collect(),
        )
    }

    fn sample(set: &EqCurve, values: &BTreeMap<u16, f64>, band: usize, dense: bool) -> Self {
        let ids = BANDS[band];
        let centre = x(value(values, ids.frequency));
        let steps = if dense { 112 } else { 156 };
        let sample = |curve: &EqCurve| Self::line(curve, band, centre, steps);
        let travel = (value(values, ids.on) != 0. && set.range(band) != 0.).then(|| {
            let mut moved = [0.; 8];
            moved[band] = set.range(band);
            sample(&set.moved(moved))
        });
        Self {
            kind: EqType::of(value(values, ids.kind)),
            channels: EqChannels::of(value(values, ids.channels)),
            centre,
            line: set.is_heard(band).then(|| sample(set)),
            travel,
            moving: None,
            steps,
        }
    }
}

/// With less than that, in dB, a band stands where its knobs are.
pub(super) const LEAST_MOVEMENT: f64 = 0.05;

#[derive(Clone)]
pub(super) struct Curves {
    pub set: EqCurve,
    /// The same while the sound moves the bands so far, in dB.
    pub response: EqCurve,
    pub movement: [f64; 8],
    pub bands: [Band; 8],
    pub sums: Vec<(EqChannels, Line)>,
    pub values: BTreeMap<u16, f64>,
    full_sums: OnceCell<Vec<Line>>,
    rate: f64,
}

impl Curves {
    pub(super) fn new(values: &BTreeMap<u16, f64>, rate: f64) -> Self {
        let set = curve(values, rate);
        let (channels, dense) = sums_of(&set, values);
        let bands = std::array::from_fn(|i| Band::sample(&set, values, i, dense));
        let sums = sum_lines(&set, &bands, channels, dense);
        Self {
            response: set.clone(),
            set,
            movement: [0.; 8],
            bands,
            sums,
            values: values.clone(),
            full_sums: OnceCell::new(),
            rate,
        }
    }

    /// Samples again what other numbers or another movement make different.
    pub(super) fn update(&mut self, values: &BTreeMap<u16, f64>, rate: f64, movement: [f64; 8]) {
        if self.rate == rate && self.movement == movement && &self.values == values {
            return;
        }
        let changed = |id| value(&self.values, id) != value(values, id);
        let all = self.rate != rate || changed(AMOUNT);
        let turned = BANDS.map(|band| all || band.ids().into_iter().any(changed));
        let is_moved = movement != self.movement;
        if turned.contains(&true) || changed(OUTPUT_GAIN) {
            self.set = curve(values, rate);
            self.full_sums.take();
        } else if !is_moved {
            self.values.clone_from(values);
            return;
        }

        self.response = self.set.moved(movement);
        let (channels, dense) = sums_of(&self.set, values);
        for (i, band) in self.bands.iter_mut().enumerate() {
            // A band that kept its knobs can keep its samples when another changes the density.
            if turned[i] {
                *band = Band::sample(&self.set, values, i, dense);
            }
            if turned[i] || movement[i] != self.movement[i] {
                band.moving = (movement[i] != 0. && self.response.is_heard(i))
                    .then(|| Band::line(&self.response, i, band.centre, band.steps));
            }
        }
        self.sums = sum_lines(&self.response, &self.bands, channels, dense);
        self.movement = movement;
        self.values.clone_from(values);
        self.rate = rate;
    }

    /// Where the sound holds a band now, in dB. `None` if that is where its knobs are.
    pub(super) fn now(&self, band: usize) -> Option<f64> {
        (self.movement[band].abs() >= LEAST_MOVEMENT).then(|| self.response.gain(band))
    }

    /// How a band sounds now. `None` if nobody hears it.
    pub(super) fn line(&self, band: usize) -> Option<&Line> {
        let lines = &self.bands[band];
        if self.movement[band] == 0. {
            lines.line.as_deref()
        } else {
            lines.moving.as_deref()
        }
    }

    pub(super) fn full_sums(&self) -> &[Line] {
        self.full_sums.get_or_init(|| {
            let moved = std::array::from_fn(|i| {
                if value(&self.values, BANDS[i].on) != 0. {
                    self.set.range(i)
                } else {
                    0.
                }
            });
            if moved == [0.; 8] {
                return Vec::new();
            }
            let full = self.set.moved(moved);
            self.sums
                .iter()
                .map(|(channels, line)| {
                    line.iter()
                        .map(|&(x, _)| (x, full.sum(*channels, hz(x))))
                        .collect()
                })
                .collect()
        })
    }
}

/// Where the sound can take a band at most, in dB. `None` for a band that it does not move.
pub(super) fn reach(curves: &Curves, band: usize) -> Option<f64> {
    let (set, lines) = (&curves.set, &curves.bands[band]);
    (lines.travel.is_some()).then(|| set.gain(band) + set.range(band))
}

fn sums_of(set: &EqCurve, values: &BTreeMap<u16, f64>) -> (Vec<EqChannels>, bool) {
    let mut used = [false; EqChannels::ALL.len()];
    let mut ranges = 0;
    for (i, ids) in BANDS.into_iter().enumerate() {
        if state(values, set, i) == Node::Heard {
            used[EqChannels::of(value(values, ids.channels)) as usize] = true;
            ranges += usize::from(set.range(i) != 0.);
        }
    }
    let mut channels: Vec<_> = EqChannels::ALL
        .into_iter()
        .skip(1)
        .filter(|&channel| used[channel as usize])
        .collect();
    let dense = channels.len() > 1 || ranges > 3;
    channels.push(EqChannels::Stereo);
    (channels, dense)
}

fn sum_lines(
    curve: &EqCurve,
    bands: &[Band; 8],
    channels: Vec<EqChannels>,
    dense: bool,
) -> Vec<(EqChannels, Line)> {
    let mut xs: Vec<_> = spaced(if dense { 240 } else { 368 }).collect();
    for band in bands {
        if band.line.is_some() || band.travel.is_some() {
            xs.extend(
                [0., -0.25, 0.25, -0.5, 0.5, -1., 1., -2., 2.]
                    .map(|offset| (band.centre + offset).clamp(LEFT, RIGHT)),
            );
        }
    }
    xs.sort_unstable_by(f64::total_cmp);
    xs.dedup();
    let places: Vec<_> = xs.into_iter().map(|x| (x, hz(x))).collect();
    channels
        .into_iter()
        .map(|channel| {
            let line = places
                .iter()
                .map(|&(x, hz)| (x, curve.sum(channel, hz)))
                .collect();
            (channel, line)
        })
        .collect()
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Node {
    Heard,
    Idle,
    Off,
}

pub(super) fn state(values: &BTreeMap<u16, f64>, curve: &EqCurve, band: usize) -> Node {
    if value(values, BANDS[band].on) == 0. {
        Node::Off
    } else if curve.is_heard(band) || curve.range(band) != 0. {
        Node::Heard
    } else {
        Node::Idle
    }
}

pub(super) fn place(
    values: &BTreeMap<u16, f64>,
    curve: &EqCurve,
    band: usize,
    plot: Plot,
) -> (f64, f64) {
    let ids = BANDS[band];
    let frequency = value(values, ids.frequency);
    let kind = EqType::of(value(values, ids.kind));
    let db = match value(values, ids.on) != 0. {
        true if kind.is_cut() => curve.band(band, frequency),
        true => curve.gain(band),
        false => 0.,
    };
    (
        x(frequency).clamp(LEFT, RIGHT),
        plot.y(db).clamp(TOP, BOTTOM),
    )
}

/// Make room in band order, with the grip that the hand takes ahead of the others.
pub(super) fn apart(mut centres: [(f64, f64); 8], chosen: usize) -> [(f64, f64); 8] {
    let mut placed = vec![centres[chosen]];
    for (i, centre) in centres.iter_mut().enumerate() {
        if i == chosen {
            continue;
        }
        let (x, y) = *centre;
        let free = |&(x, y): &(f64, f64)| {
            (LEFT..=RIGHT).contains(&x)
                && (TOP..=BOTTOM).contains(&y)
                && placed.iter().all(|&(a, b)| (x - a).hypot(y - b) >= 23.)
        };
        let steps = |last| (1..=last).flat_map(|i| [-24., 24.].map(|step| step * f64::from(i)));
        let vertical = steps(4).map(|step| (x, y + step));
        let beside = steps(30).map(|step| (x + step, y));
        *centre = std::iter::once(*centre)
            .chain(vertical)
            .chain(beside)
            .find(free)
            .expect("there is room across the plot");
        placed.push(*centre);
    }
    centres
}

pub(super) type Pos = (f64, f64);

#[derive(Clone, Copy)]
pub(super) struct RangePlace {
    pub at: Pos,
    pub end: Pos,
}

pub(super) struct Places {
    pub points: [Pos; 8],
    pub owns: [Pos; 8],
    pub shoulders: [Option<Pos>; 2],
    pub range: Option<RangePlace>,
}

impl Places {
    pub(super) fn taken(&self) -> impl Iterator<Item = Pos> + '_ {
        self.points
            .iter()
            .copied()
            .chain(self.shoulders.into_iter().flatten())
            .chain(self.range.map(|range| range.at))
    }
}

pub(super) fn has_q(band: EqBand, kind: EqType, slope: f64) -> bool {
    kind != EqType::Tilt && (!kind.is_cut() || super::parameter(band.slope).item(slope) != 0)
}

pub(super) fn spread(q: f64) -> f64 {
    25_f64.hypot((0.5 / q).asinh() * WIDTH / 1000_f64.ln())
}

pub(super) fn q_at(spread: f64) -> f64 {
    let across = (spread.max(25.).powi(2) - 625.).sqrt();
    0.5 / (across * 1000_f64.ln() / WIDTH).max(0.0001).sinh()
}

fn crowded((x, y): Pos, (a, b): Pos) -> bool {
    (x - a).abs() < 24. && (y - b).abs() < 24.
}

fn in_width(x: f64) -> bool {
    (LEFT..=RIGHT).contains(&x)
}

fn centres(values: &BTreeMap<u16, f64>, set: &EqCurve, plot: Plot) -> [Pos; 8] {
    std::array::from_fn(|n| place(values, set, n, plot))
}

fn resting_shoulders(
    values: &BTreeMap<u16, f64>,
    curve: &EqCurve,
    plot: Plot,
    chosen: usize,
    points: &[Pos; 8],
) -> (f64, [Option<Pos>; 2]) {
    let band = BANDS[chosen];
    let middle = points[chosen].0;
    let edge = (middle - LEFT).min(RIGHT - middle);
    let h = spread(value(values, band.q));
    let distance = if edge < 25. { h } else { h.min(edge) };
    let at = |x| (x, plot.y(curve.band(chosen, hz(x))).clamp(TOP, BOTTOM));
    let free = |d| {
        [-1., 1.].into_iter().all(|sign| {
            let tip = middle + sign * d;
            !in_width(tip)
                || points
                    .iter()
                    .enumerate()
                    .all(|(i, &point)| i == chosen || !crowded(point, at(tip)))
        })
    };
    let distance = if free(distance) {
        distance
    } else {
        (1..80)
            .flat_map(|j| [distance - f64::from(j), distance + f64::from(j)])
            .find(|&d| (25.0..=edge).contains(&d) && free(d))
            .unwrap_or(distance)
    };
    let shoulders = [-1., 1.].map(|sign| {
        let x = middle + sign * distance;
        in_width(x).then(|| at(x))
    });
    (distance, shoulders)
}

fn range_offset(end: Pos, points: &[Pos; 8], shoulders: &[Option<Pos>; 2]) -> f64 {
    [0., -24., 24., -48., 48., -72., 72., -96., 96.]
        .into_iter()
        .find(|&dx| {
            let tip = (end.0 + dx, end.1);
            in_width(tip.0)
                && points
                    .iter()
                    .chain(shoulders.iter().flatten())
                    .all(|&point| !crowded(tip, point))
        })
        .unwrap_or(0.)
}

/// The same places for the controls and the lines that lead to them.
pub(super) fn places(
    curves: &Curves,
    ride: Option<&EqCurve>,
    plot: Plot,
    chosen: usize,
    press: Option<(&BTreeMap<u16, f64>, u16)>,
) -> Places {
    let (values, set) = (&curves.values, &curves.set);
    let owns = centres(values, set, plot);
    let points = apart(owns, chosen);
    let band = BANDS[chosen];
    let kind = curves.bands[chosen].kind;
    let y_on = |curve: &EqCurve, x| plot.y(curve.band(chosen, hz(x))).clamp(TOP, BOTTOM);
    let ride_on = |(x, y)| (x, ride.map_or(y, |curve| y_on(curve, x)));
    let pressed = press.map(|(values, id)| {
        let set = curve(values, curves.rate);
        let points = apart(centres(values, &set, plot), chosen);
        let (d, shoulders) = resting_shoulders(values, &set, plot, chosen, &points);
        (values, id, set, points, d, shoulders)
    });
    let middle = points[chosen].0;
    let range_db = reach(curves, chosen);
    let holding_range = press.is_some_and(|(_, id)| id == band.range);
    let has_shoulders = !kind.is_cut()
        && has_q(band, kind, value(values, band.slope))
        && (state(values, set, chosen) == Node::Heard || holding_range);
    let resting = if has_shoulders && pressed.is_none() {
        resting_shoulders(values, set, plot, chosen, &points).1
    } else {
        [None; 2]
    };
    let shoulders = if !has_shoulders {
        [None; 2]
    } else if let Some((before, id, _, _, d, shoulders)) = &pressed {
        let distance =
            (spread(value(values, band.q)) + (*d - spread(value(before, band.q)))).max(25.);
        [-1., 1.].map(|sign| {
            let from = shoulders[usize::from(sign > 0.)];
            let x = middle + sign * distance;
            if !in_width(x) && (*id != band.q || from.is_none()) {
                return None;
            }
            let x = x.clamp(LEFT, RIGHT);
            if *id == band.q
                && let Some(from) = from
            {
                Some((x, ride_on(from).1))
            } else {
                Some((x, y_on(ride.unwrap_or(set), x)))
            }
        })
    } else {
        resting.map(|at| at.map(ride_on))
    };
    let can_move = value(values, band.on) != 0. && kind.can_move() && value(values, AMOUNT) > 0.;
    let range = range_db
        .or_else(|| (holding_range && can_move).then(|| set.gain(chosen)))
        .map(|db| {
            let end = (middle, plot.y(db).clamp(TOP, BOTTOM));
            let dx = match &pressed {
                Some((_, _, before, points, _, shoulders)) if before.range(chosen) != 0. => {
                    let y = plot
                        .y(before.gain(chosen) + before.range(chosen))
                        .clamp(TOP, BOTTOM);
                    range_offset((points[chosen].0, y), points, shoulders)
                }
                Some(_) => 0.,
                None => range_offset(end, &points, &resting),
            };
            RangePlace {
                at: ((middle + dx).clamp(LEFT, RIGHT), end.1),
                end,
            }
        });
    Places {
        points,
        owns,
        shoulders,
        range,
    }
}
