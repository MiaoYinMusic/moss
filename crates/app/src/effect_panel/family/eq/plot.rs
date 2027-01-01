//! The axes, samples and band centres of the EQ, in points from the corner of the stage.

use super::{AMOUNT, AUTO_GAIN, BANDS, EqBand, OUTPUT_GAIN};
use moss_effects::{Effect, EqChannels, EqCurve, EqType};
use std::collections::BTreeMap;
use std::rc::Rc;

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

    #[cfg_attr(all(not(test), feature = "capture"), expect(dead_code))]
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
}

impl Band {
    fn sample(set: &EqCurve, values: &BTreeMap<u16, f64>, band: usize, dense: bool) -> Self {
        let ids = BANDS[band];
        let centre = x(value(values, ids.frequency));
        let steps = if dense { 112 } else { 156 };
        let at = |i| {
            let u = 2. * f64::from(i) / f64::from(steps) - 1.;
            let edge = if u < 0. {
                centre - LEFT
            } else {
                RIGHT - centre
            };
            (centre + u.signum() * edge * u * u).clamp(LEFT, RIGHT)
        };
        let sample = |curve: &EqCurve| {
            Rc::new(
                (0..=steps)
                    .map(|i| {
                        let x = at(i);
                        (x, curve.band(band, hz(x)))
                    })
                    .collect(),
            )
        };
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
        }
    }
}

#[derive(Clone)]
pub(super) struct Curves {
    pub set: EqCurve,
    pub bands: [Band; 8],
    pub sums: Vec<(EqChannels, Line)>,
    pub values: BTreeMap<u16, f64>,
    rate: f64,
}

impl Curves {
    pub(super) fn new(values: &BTreeMap<u16, f64>, rate: f64) -> Self {
        let set = curve(values, rate);
        let (channels, dense) = sums_of(&set, values);
        let bands = std::array::from_fn(|i| Band::sample(&set, values, i, dense));
        let sums = sum_lines(&set, &bands, channels, dense);
        Self {
            set,
            bands,
            sums,
            values: values.clone(),
            rate,
        }
    }

    /// Whether the new numbers changed the basis of a picture.
    pub(super) fn update(&mut self, values: &BTreeMap<u16, f64>, rate: f64) -> bool {
        if self.rate == rate && &self.values == values {
            return false;
        }
        let changed = |id| value(&self.values, id) != value(values, id);
        let all = self.rate != rate || changed(AMOUNT);
        let turned = BANDS.map(|band| all || band.ids().into_iter().any(changed));
        if !turned.contains(&true) && !changed(OUTPUT_GAIN) {
            self.values.clone_from(values);
            return false;
        }

        self.set = curve(values, rate);
        let (channels, dense) = sums_of(&self.set, values);
        // A band that kept its knobs can keep its samples when another changes the density.
        for (i, turned) in turned.into_iter().enumerate() {
            if turned {
                self.bands[i] = Band::sample(&self.set, values, i, dense);
            }
        }
        self.sums = sum_lines(&self.set, &self.bands, channels, dense);
        self.values.clone_from(values);
        self.rate = rate;
        true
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
