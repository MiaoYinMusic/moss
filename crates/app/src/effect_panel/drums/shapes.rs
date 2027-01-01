//! What the pictures of the Drums show, worked out from the waves that the engine makes. The slow
//! half of it runs behind the window.

use super::{Of, USUAL_VELOCITY, is_used, sound_of};
use moss_project_session::drums::{PadWave, front, knobs_of_pad, pad_wave, pitch};
use std::collections::BTreeMap;

/// The numbers of one pad.
pub(super) type Numbers = Vec<(u16, f64)>;

/// This and below is Off.
pub(super) const OFF: f64 = -60.;
/// How long all pads show their sounds, in seconds.
const ON_A_PAD: f64 = 0.25;
/// Four for each point of a pad, so that each wave of a line has ten.
const PAD_COLUMNS: usize = 360;
/// More than two for each point of the axis, so that the slowest and the longest bodies are lines.
const COLUMNS: usize = 2048;
/// How long the axis can be, in seconds.
const AXES: [f64; 15] = [
    0.1, 0.15, 0.2, 0.3, 0.4, 0.6, 0.8, 1., 1.5, 2., 3., 4., 6., 8., 10.,
];

/// What the wave of a pad depends on: all its numbers but those that only say how loud, where and
/// with whom it is heard.
pub(super) fn numbers(values: &BTreeMap<u16, f64>, pad: usize) -> Numbers {
    let ids = knobs_of_pad(pad);
    let without = [Of::Level, Of::Pan, Of::Room, Of::Choke].map(|of| ids[of as usize]);
    let ids = ids.into_iter().filter(|id| !without.contains(id));
    ids.map(|id| (id, values[&id])).collect()
}

/// The first axis of which a hit fills at most four fifths, or the longest.
pub(super) fn axis(end: f64) -> f64 {
    let fits = AXES.into_iter().find(|axis| end <= axis * 0.8);
    fits.unwrap_or(AXES[AXES.len() - 1])
}

/// How loud a level in decibels is, from 0.
pub(super) fn gain(level: f64) -> f64 {
    if level <= OFF {
        return 0.;
    }
    10_f64.powf(level / 20.)
}

/// The square root, which leaves something to see of a long quiet tail.
fn root(x: f32) -> f32 {
    x.abs().sqrt().copysign(x)
}

fn peak([low, high]: [f32; 2]) -> f32 {
    low.abs().max(high.abs())
}

/// The part of a sound that a picture shows, from its beginning. All heights are roots, and the
/// highest is 1.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Outline {
    /// So slow that one sees each wave.
    Line(Vec<f32>),
    /// How far it goes up and down.
    Band(Vec<f32>),
}

impl Outline {
    pub fn heights(&self) -> &[f32] {
        let (Self::Line(heights) | Self::Band(heights)) = self;
        heights
    }
}

/// The first quarter of a second of a sound, for its pad.
pub(super) fn on_a_pad(numbers: &Numbers, pad: usize) -> Outline {
    beginning(numbers, pad, ON_A_PAD)
}

/// The same for a line of a list. That is so narrow that a slow sound shows only its first waves.
pub(super) fn in_a_list(numbers: &Numbers, pad: usize) -> Outline {
    beginning(numbers, pad, 0.1)
}

/// `seconds` is how much of it one sees if it is so slow that it is a line.
fn beginning(numbers: &Numbers, pad: usize, seconds: f64) -> Outline {
    let velocity = f64::from(USUAL_VELOCITY) / 127.;
    let wave = pad_wave(numbers, pad, velocity, Some(ON_A_PAD), PAD_COLUMNS);
    let values: BTreeMap<_, _> = numbers.iter().copied().collect();
    let sound = sound_of(&values, pad);
    let hertz = match front(sound) {
        Of::Body => pitch(sound, values[&knobs_of_pad(pad)[Of::Tune as usize]]),
        _ => None,
    };
    let is_slow = hertz.is_some_and(|hertz| hertz * ON_A_PAD * 10. <= PAD_COLUMNS as f64);
    let (until, count) = match is_slow {
        true => (seconds, (PAD_COLUMNS as f64 * seconds / ON_A_PAD) as usize),
        false => (ON_A_PAD, PAD_COLUMNS / 2),
    };
    outline(&wave, until, count, hertz, is_slow)
}

/// So many heights of a wave until this time.
fn outline(wave: &PadWave, until: f64, count: usize, hertz: Option<f64>, is_line: bool) -> Outline {
    let columns = &wave.columns;
    let most = columns.iter().copied().map(peak).fold(1e-9, f32::max);
    let per_second = columns.len() as f64 / wave.seconds.max(1e-9);
    let per_place = until * per_second / count as f64;
    // Without the last bit a column would be taken for the one before it.
    let place = |n: usize| (n as f64 * per_place + 1e-6) as usize;
    let part = |n: usize| {
        let from = place(n);
        let to = place(n + 1).max(from + 1).min(columns.len());
        columns.get(from..to).unwrap_or_default().iter().copied()
    };
    if is_line {
        let middle = |n| {
            let both = part(n).fold([f32::MAX, f32::MIN], |[low, high], [a, b]| {
                [low.min(a), high.max(b)]
            });
            if both[0] > both[1] {
                return 0.;
            }
            root((both[0] + both[1]) * 0.5 / most)
        };
        return Outline::Line((0..count).map(middle).collect());
    }
    // A body is not silent between its peaks. In four waves its tones are together at least once.
    let waves = hertz.map_or(0., |hertz| per_second * 4. / hertz) as usize;
    if waves > 0 {
        let heights: Vec<_> = columns.iter().map(|it| root(peak(*it) / most)).collect();
        let peaks = Peaks::of(&heights, waves);
        let height = |n| peaks.round(place(n), waves / 2);
        return Outline::Band((0..count).map(height).collect());
    }
    let height = |n| root(part(n).map(peak).fold(0., f32::max) / most);
    Outline::Band((0..count).map(height).collect())
}

/// A line from peak to peak.
struct Peaks(Vec<(usize, f32)>);

impl Peaks {
    /// The highest of each `part` heights, with the first and the last height.
    fn of(heights: &[f32], part: usize) -> Self {
        let mut peaks = vec![(0, heights.first().copied().unwrap_or(0.))];
        for (n, all) in heights.chunks(part).enumerate() {
            let highest = all.iter().copied().fold(0., f32::max);
            let at = all.iter().position(|height| *height == highest);
            peaks.push((n * part + at.unwrap_or(0), highest));
        }
        peaks.extend(heights.last().map(|last| (heights.len() - 1, *last)));
        Self(peaks)
    }

    /// Nothing is left behind the last one.
    fn height(&self, at: usize) -> f32 {
        let Some(next) = self.0.iter().position(|(peak, _)| *peak >= at) else {
            return 0.;
        };
        let ((from, low), (to, high)) = (self.0[next.saturating_sub(1)], self.0[next]);
        let way = at.saturating_sub(from) as f32 / (to - from).max(1) as f32;
        low + (high - low) * way
    }

    /// The same without its corners: the middle of what is this far around it.
    fn round(&self, at: usize, far: usize) -> f32 {
        let last = self.0.last().map_or(0, |(last, _)| *last);
        // A sound keeps its beginning and its end.
        let far = far.min(at).min(last.saturating_sub(at));
        let near = (0..=8).map(|n| self.height(at - far + n * far / 4));
        near.sum::<f32>() / 9.
    }
}

/// One of the three layers of a sound, struck alone.
pub(super) struct Layer {
    pub of: Of,
    /// Where it is 60 dB below its peak, in seconds.
    pub end: f64,
    /// Of a body, without its sweep.
    pub hertz: Option<f64>,
    wave: PadWave,
}

impl Layer {
    /// None if one hears nothing of it.
    fn new(numbers: &Numbers, pad: usize, of: Of) -> Option<Self> {
        let ids = knobs_of_pad(pad);
        let values: BTreeMap<_, _> = numbers.iter().copied().collect();
        let sound = sound_of(&values, pad);
        let others = [Of::Body, Of::Strike, Of::Noise].map(|of| ids[of as usize]);
        let id = ids[of as usize];
        if !is_used(sound, of) || values[&id] <= OFF {
            return None;
        }
        let alone = numbers.iter().map(|&(other, value)| {
            let is_silent = other != id && others.contains(&other);
            (other, if is_silent { OFF } else { value })
        });
        let velocity = f64::from(USUAL_VELOCITY) / 127.;
        let wave = pad_wave(&alone.collect::<Vec<_>>(), pad, velocity, None, COLUMNS);
        let most = wave.columns.iter().copied().map(peak).fold(0., f32::max);
        let last = (wave.columns.iter()).rposition(|column| peak(*column) > most * 1e-3)?;
        let tune = values[&ids[Of::Tune as usize]];
        Some(Self {
            of,
            end: (last + 1) as f64 / wave.columns.len() as f64 * wave.seconds,
            hertz: pitch(sound, tune).filter(|_| of == Of::Body),
            wave,
        })
    }

    /// How high it is at so many places from the beginning to `until`.
    pub fn outline(&self, until: f64, count: usize, is_line: bool) -> Outline {
        outline(&self.wave, until, count, self.hertz, is_line)
    }

    /// How loud it is at so many places, without what is rough in noise.
    pub fn level(&self, until: f64, count: usize) -> Vec<f32> {
        let fine = 8 * count;
        let peaks = Peaks::of(self.outline(until, fine, false).heights(), fine / 16);
        (0..count)
            .map(|n| peaks.height(n * (fine - 1) / (count - 1)))
            .collect()
    }

    /// How far its pitch is from where it comes to rest, in semitones.
    pub fn pitch(&self, at: f64) -> Option<f64> {
        let last = self.wave.pitch.len().checked_sub(1)?;
        let place = (at / self.wave.seconds * self.wave.pitch.len() as f64) as usize;
        let now = f64::from(self.wave.pitch[place.min(last)]);
        (now > 0.).then_some(12. * (now / self.hertz?).log2())
    }
}

/// The hit of the chosen pad, in its layers.
pub(super) struct Strike {
    pub pad: usize,
    /// What it was made of.
    pub numbers: Numbers,
    /// The one in front first, and then Body, Strike and Noise. Without those that are off.
    pub layers: Vec<Layer>,
}

impl Strike {
    pub fn new(numbers: Numbers, pad: usize) -> Self {
        let sound = sound_of(&numbers.iter().copied().collect(), pad);
        let layer = |of| Layer::new(&numbers, pad, of);
        let all = [Of::Body, Of::Noise, Of::Strike].into_iter();
        let mut layers: Vec<_> = all.filter_map(layer).collect();
        layers.sort_by_key(|layer| layer.of != front(sound));
        Self {
            pad,
            numbers,
            layers,
        }
    }

    /// Until none of them is heard any more.
    pub fn end(&self) -> f64 {
        self.layers.iter().map(|layer| layer.end).fold(0., f64::max)
    }

    pub fn layer(&self, of: Of) -> Option<&Layer> {
        self.layers.iter().find(|layer| layer.of == of)
    }

    /// The number that one of its knobs had.
    pub fn number(&self, of: Of) -> f64 {
        let id = knobs_of_pad(self.pad)[of as usize];
        let number = self.numbers.iter().find(|(it, _)| *it == id);
        number.map_or(0., |(_, value)| *value)
    }

    /// When Attack and Hold are over, in seconds.
    fn start(&self) -> f64 {
        (self.number(Of::Attack) + self.number(Of::Hold)) * 0.001
    }

    /// How long a percent of Decay is, in seconds. The layer Strike has a time of its own, so
    /// alone it gives none.
    pub fn of_decay(&self) -> Option<f64> {
        let follows = self.layers.iter().filter(|layer| layer.of != Of::Strike);
        let end = follows.map(|layer| layer.end).max_by(f64::total_cmp)?;
        Some((end - self.start()).max(0.001) / self.number(Of::Decay))
    }

    /// When it ends with these numbers, before the new wave is there.
    pub fn end_with(&self, values: &BTreeMap<u16, f64>) -> f64 {
        let now = |of: Of| values[&knobs_of_pad(self.pad)[of as usize]];
        let start = (now(Of::Attack) + now(Of::Hold)) * 0.001;
        let strike = self.layer(Of::Strike).map_or(0., |layer| layer.end);
        let others = self
            .of_decay()
            .map(|percent| start + percent * now(Of::Decay));
        strike.max(others.unwrap_or(0.))
    }

    /// How far the pitch is from where it comes to rest when the hit begins, with this Sweep.
    pub fn sweep_with(&self, values: &BTreeMap<u16, f64>) -> Option<f64> {
        let sweep = values[&knobs_of_pad(self.pad)[Of::Sweep as usize]];
        Some(self.layer(Of::Body)?.pitch(0.)? + sweep - self.number(Of::Sweep))
    }

    /// How many semitones the line of the pitch shows above and below where it comes to rest.
    pub fn span(&self, values: &BTreeMap<u16, f64>) -> [f32; 2] {
        let sweep = self.sweep_with(values).unwrap_or(0.) as f32;
        [1. + sweep.max(0.), 1. - sweep.min(0.)]
    }
}

/// The times that an axis of so many seconds names.
pub(super) fn ticks(seen: f64) -> Vec<f64> {
    // On its way to another length it shows the times of the one that it passes.
    let longest = AXES[AXES.len() - 1];
    let axis = AXES.into_iter().find(|axis| seen <= axis * 1.001);
    let axis = axis.unwrap_or(longest);
    let count = match axis {
        10. => 5,
        // These have no fourth that is round.
        0.15 | 0.3 | 0.6 | 1.5 | 3. | 6. => 3,
        _ => 4,
    };
    let ticks = (0..=count).map(|n| axis * f64::from(n) / f64::from(count));
    ticks.filter(|at| *at <= seen * 1.001).collect()
}

/// Where the parts of a strike lie, from the top of the stage in points. What is not there leaves
/// no gap.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Plan {
    pub axis: f32,
    /// The top and the foot of the line of the pitch.
    pub pitch: Option<[f32; 2]>,
    /// The layers behind the one in front, with the middle of each and half its height.
    pub behind: Vec<(Of, f32, f32)>,
    /// The middle of the room.
    pub room: Option<f32>,
    /// The same of the front layer.
    pub front: (f32, f32),
}

impl Plan {
    /// How far the softest hit lies above the front layer.
    pub fn depth(&self) -> f32 {
        if self.axis > 300. { 46. } else { 23. }
    }

    /// `span` is how many semitones the line of the pitch shows.
    pub fn new(strike: &Strike, span: f32, has_room: bool, is_low: bool) -> Self {
        let of = |high: f32, low: f32| if is_low { low } else { high };
        let axis = of(355., 215.);
        let front = strike.layers.first().map(|layer| layer.of);
        let top = of(67., 59.);
        let pitch = strike.layer(Of::Body);
        let pitch = pitch.map(|_| [top, top + (2. * span).clamp(of(14., 8.), of(19., 9.))]);
        let mut y = pitch.map_or(of(60., 47.), |[_, foot]| foot + 5.);
        let is_behind = |of: Of| front != Some(of) && strike.layer(of).is_some();
        let mut behind = Vec::new();
        let has_strike = is_behind(Of::Strike);
        if has_strike {
            y += of(13., 6.);
            behind.push((Of::Strike, y, of(13., 6.)));
        }
        let middle = [Of::Body, Of::Noise].into_iter().find(|&of| is_behind(of));
        if let Some(layer) = middle {
            y += if has_strike {
                of(17., 12.)
            } else {
                of(12., 6.)
            };
            behind.push((layer, y, of(12., 6.)));
        }
        let room = (has_room && front.is_some()).then(|| {
            y += match (middle, has_strike) {
                (Some(_), _) => of(13., 8.),
                (None, true) => of(23., 15.),
                (None, false) => of(8., 6.),
            };
            y
        });
        let gap = match (middle, has_strike, room) {
            (Some(_), ..) => 7.,
            (None, true, _) => 10.,
            (None, false, Some(_)) => 19.,
            _ => 0.,
        };
        let foot = axis - 38.;
        let half = (foot - (y + gap).min(foot - of(176., 84.))) * 0.5;
        Self {
            axis,
            pitch,
            behind,
            room,
            front: (foot - half, half),
        }
    }
}

/// How much of the room is left after so many seconds, from 1.
pub(super) fn tail(at: f64, decay: f64, gate: f64) -> f64 {
    let open = match gate {
        0. => 1.,
        _ => (1. - (at - gate * 0.001) / GATE_CLOSES).clamp(0., 1.),
    };
    10_f64.powf(-3. * at / decay) * open
}

/// How long the gate of the room takes to close, in seconds.
const GATE_CLOSES: f64 = 0.03;

/// Until nothing is left of it.
pub(super) fn room_end(decay: f64, gate: f64) -> f64 {
    match gate {
        0. => decay,
        _ => decay.min(gate * 0.001 + GATE_CLOSES),
    }
}
