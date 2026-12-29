//! A sample as a note hears it: from its start to its end, around its loop, forwards or
//! backwards. Places are counted in frames of the file from the first that is heard.

use super::banks::{Bank, LONGEST};
use crate::Sample;

/// A zone with its file.
pub struct Take {
    pub sample: Sample,
    /// How many frames the zone has, and how many the file has on both sides of it.
    pub frames: i64,
    before: i64,
    behind: i64,
    pub lap: Option<Lap>,
}

/// A loop. It keeps its length, whatever happens at its seam.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Lap {
    start: f64,
    end: f64,
    /// So many frames before the end, what lies before the start begins to come in.
    fade: f64,
    /// How alike the two sides of the fade are, from -0.5 to 1.
    likeness: f32,
    /// For a loop that runs back and forth: so many frames before a turn it gets slower.
    corner: Option<f64>,
    /// Whether it goes on after the key is up.
    pub is_endless: bool,
}

/// How loud the old and the new sound are in the fade of a loop. `way` goes from 0 to 1. If the
/// two are alike they add up as they are, and if not then their powers do.
pub fn loop_gains(way: f64, likeness: f64) -> [f64; 2] {
    let scale = 1. / (1. - 2. * (1. - likeness) * way * (1. - way)).sqrt();
    [(1. - way) * scale, way * scale]
}

/// How long the fade of a loop can be: as many frames as the file has before and behind it.
pub fn room_for_fade(file_frames: u64, (start, end): (u64, u64)) -> u64 {
    start + file_frames.saturating_sub(end)
}

impl Take {
    pub fn new(sample: Sample) -> Self {
        let (sound, data) = &sample;
        let zone = &sound.zone;
        let file = data.len() as i64 / 2;
        let (start, end) = (zone.start as i64, zone.end as i64);
        let (before, behind) = if zone.reverse {
            (file - end, start)
        } else {
            (start, file - end)
        };
        let mut take = Self {
            frames: end - start,
            before,
            behind,
            lap: None,
            sample,
        };
        take.lap = take.find_lap();
        take
    }

    fn find_lap(&self) -> Option<Lap> {
        /// So many frames before a turn, a tone of 60 Hz turns at -69 dB of clicks.
        const CORNER: f64 = 48.;
        let (sound, _) = &self.sample;
        let zone = &sound.zone;
        let (a, b) = zone.sustain.map(|(a, b)| (a as i64, b as i64))?;
        let (mut a, mut b) = if zone.reverse {
            (zone.end as i64 - b, zone.end as i64 - a)
        } else {
            (a - zone.start as i64, b - zone.start as i64)
        };
        let mut fade = zone.crossfade as i64;
        if sound.bounce {
            fade = 0;
        } else if sound.release.is_none() {
            // As up to 0.2.13: the jump goes behind the fade, so the loop is shorter by it.
            a += fade;
        } else {
            let (before, after) = (self.before + a, self.frames + self.behind - b);
            fade = fade.min(before + after);
            // Too little lies before the loop, so it moves.
            let late = (fade - before).max(0);
            (a, b) = (a + late, b + late);
        }
        Some(Lap {
            start: a as f64,
            end: b as f64,
            fade: fade as f64,
            likeness: self.likeness(a - fade, b - fade, fade),
            corner: sound.bounce.then(|| CORNER.min((b - a) as f64 * 0.5)),
            is_endless: sound.release == Some(true),
        })
    }

    /// Of two parts of the file, from so many frames in the whole of them.
    fn likeness(&self, a: i64, b: i64, frames: i64) -> f32 {
        const MOST: i64 = 4096;
        let count = frames.min(MOST);
        let [mut both, mut one, mut other] = [0f64; 3];
        for i in 0..count {
            let i = i * frames / count;
            let (x, y) = (self.frame(a + i), self.frame(b + i));
            for (x, y) in x.into_iter().zip(y) {
                let (x, y) = (f64::from(x), f64::from(y));
                both += x * y;
                one += x * x;
                other += y * y;
            }
        }
        let power = (one * other).sqrt();
        if power > 0. {
            (both / power).clamp(-0.5, 1.) as f32
        } else {
            1.
        }
    }

    /// Where a place in `other`, which plays the same file in the same direction, lies here.
    pub fn from_other(&self, other: &Self, place: f64) -> f64 {
        place + (other.before - self.before) as f64
    }

    /// Whether the file is silent before this place.
    pub fn is_first(&self, place: f64) -> bool {
        place <= -(self.before as f64)
    }

    #[inline(always)]
    fn frame(&self, place: i64) -> [f32; 2] {
        let (sound, data) = &self.sample;
        let i = if sound.zone.reverse {
            sound.zone.end as i64 - 1 - place
        } else {
            sound.zone.start as i64 + place
        };
        let i = 2 * i as usize;
        [data[i], data[i + 1]]
    }
}

/// Where a loop has a note.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Way {
    /// Going around, or there is no loop.
    Around,
    /// The key is up, but it runs backwards. It turns once more and then leaves.
    Turning,
    /// On the way to the end of the zone.
    Out,
}

/// Where a note reads its sample.
#[derive(Clone, Copy)]
pub struct Reader {
    /// In a loop that runs back and forth, it goes from the start to one length behind the end.
    x: f64,
    way: Way,
    /// Whether it has been around once.
    has_turned: bool,
    /// How much of the fade is still there after the key went up.
    fade: f32,
}

impl Reader {
    pub fn new(x: f64) -> Self {
        Self {
            x,
            way: Way::Around,
            has_turned: false,
            fade: 1.,
        }
    }

    /// Where in the sample.
    pub fn place(&self, take: &Take) -> f64 {
        let Some(lap @ Lap { start, end, .. }) = take.lap else {
            return self.x;
        };
        let Some(corner) = lap.corner else {
            return self.x;
        };
        let length = end - start;
        let gone = self.x - start;
        let round = |way: f64| (way * way / corner + corner) * 0.5;
        if gone < corner && self.has_turned {
            start + round(gone)
        } else if gone <= length - corner || self.way == Way::Out {
            self.x
        } else if gone < length + corner {
            end - round(gone - length)
        } else if gone <= 2. * length - corner {
            end - (gone - length)
        } else {
            start + round(2. * length - gone)
        }
    }

    pub fn go(&mut self, take: &Take, speed: f64) {
        self.x += speed;
        let Some(lap) = take.lap.filter(|_| self.way != Way::Out) else {
            return;
        };
        let length = lap.end - lap.start;
        let (end, around) = match lap.corner {
            None => (lap.end, length),
            Some(_) => (lap.end + length, 2. * length),
        };
        if self.x >= end {
            self.x -= (((self.x - end) / around).floor() + 1.) * around;
            self.has_turned = true;
            if self.way == Way::Turning {
                self.way = Way::Out;
            }
        }
    }

    /// Leaves the loop for the end of the sample.
    pub fn leave(&mut self, take: &Take) {
        let Some(lap) = take.lap else {
            self.way = Way::Out;
            return;
        };
        if self.way == Way::Around {
            let is_back = (lap.corner).is_some_and(|corner| self.x > lap.end - corner);
            self.way = if is_back { Way::Turning } else { Way::Out };
        }
    }

    /// Without a loop from the beginning.
    pub fn ignore_loop(&mut self) {
        self.way = Way::Out;
        self.fade = 0.;
    }

    /// For each frame behind the loop.
    #[inline(always)]
    pub fn end_fade(&mut self, step: f32) {
        if self.way == Way::Out && self.fade > 0. {
            self.fade = (self.fade - step).max(0.);
        }
    }

    /// Whether it is behind the last frame.
    pub fn is_over(&self, take: &Take) -> bool {
        (self.way == Way::Out || take.lap.is_none()) && self.x > (take.frames - 1) as f64
    }

    /// Goes on where `other` is, if that is at most two frames from here in the same file.
    pub fn take_over(&mut self, take: &Take, other: &Self, other_take: &Take) -> bool {
        let [a, b] = [take, other_take].map(|take| &take.sample.0.zone);
        let is_same = a.file == b.file && a.reverse == b.reverse;
        let leaves = other_take.lap.is_none() || other.way == Way::Out;
        let there = take.from_other(other_take, other.x);
        let meets = is_same && leaves && (there - self.x).abs() <= 2.;
        if meets {
            self.x = there;
        }
        meets
    }

    /// What is heard here. `is_whole` is for a sample that is played as it is: then a place on
    /// a frame is that frame.
    #[inline(always)]
    pub fn sound(&self, take: &Take, bank: &Bank, is_whole: bool) -> [f32; 2] {
        let place = self.place(take);
        let Some(lap) = take.lap.filter(|lap| lap.fade > 0. && self.fade > 0.) else {
            return self.read(take, place, bank, is_whole);
        };
        let into = (self.x - (lap.end - lap.fade)) / lap.fade;
        if into <= 0. {
            return self.read(take, place, bank, is_whole);
        }
        let way = into.min(1.) * f64::from(self.fade);
        let [old, new] = loop_gains(way, lap.likeness.into()).map(|x| x as f32);
        let before = place - (lap.end - lap.start);
        let from = self.read(take, place, bank, is_whole);
        let to = self.read(take, before, bank, is_whole);
        [0, 1].map(|i| from[i] * old + to[i] * new)
    }

    /// The first and the last place at which the file is as it is heard.
    #[inline(always)]
    fn straight(&self, take: &Take) -> (i64, i64) {
        match take.lap {
            Some(lap) if self.way != Way::Out => {
                if lap.fade > 0. || lap.corner.is_some() {
                    (-take.before, take.frames + take.behind - 1)
                } else if self.has_turned {
                    (lap.start as i64, lap.end as i64 - 1)
                } else {
                    (-take.before, lap.end as i64 - 1)
                }
            }
            _ => (-take.before, take.frames - 1),
        }
    }

    #[inline(always)]
    fn read(&self, take: &Take, x: f64, bank: &Bank, is_whole: bool) -> [f32; 2] {
        let straight @ (first, last) = self.straight(take);
        let frame = x.floor();
        let place = x - frame;
        let n = frame as i64;
        if is_whole && place == 0. {
            return self.at(take, n, straight);
        }
        let half = bank.points as i64 / 2;
        // One more on the left, for a place on a frame that is read backwards.
        if n - half >= first && n + half <= last {
            let (sound, data) = &take.sample;
            let zone = &sound.zone;
            let (from, place) = if zone.reverse {
                let n = zone.end as i64 - 1 - n;
                if place == 0. {
                    (n, 0.)
                } else {
                    (n - 1, 1. - place)
                }
            } else {
                (zone.start as i64 + n, place)
            };
            let from = 2 * (from - half + 1) as usize;
            return bank.read(place, &data[from..from + 2 * bank.points]);
        }
        self.read_border(take, n, place, bank, straight)
    }

    #[inline(never)]
    fn read_border(
        &self,
        take: &Take,
        n: i64,
        place: f64,
        bank: &Bank,
        straight: (i64, i64),
    ) -> [f32; 2] {
        let mut frames = [0.; 2 * LONGEST];
        let frames = &mut frames[..2 * bank.points];
        let first = n + 1 - bank.points as i64 / 2;
        for (i, frame) in frames.chunks_exact_mut(2).enumerate() {
            frame.copy_from_slice(&self.at(take, first + i as i64, straight));
        }
        bank.read(place, frames)
    }

    /// Which frame stands at a place. This alone knows of the ends of files, zones and loops.
    fn at(&self, take: &Take, place: i64, (first, last): (i64, i64)) -> [f32; 2] {
        if (first..=last).contains(&place) {
            return take.frame(place);
        }
        if let Some(lap) = take.lap
            && self.way != Way::Out
            && lap.fade == 0.
            && lap.corner.is_none()
        {
            // What comes before the start is the end, and behind the end is the start.
            let (start, end) = (lap.start as i64, lap.end as i64);
            if place >= end || self.has_turned {
                return take.frame(start + (place - start).rem_euclid(end - start));
            }
        }
        if place < first {
            // Before the file.
            return [0.; 2];
        }
        // The sound turned over at its last frame, so its value and its slope go on.
        let [end, back] = [last, (2 * last - place).max(0)].map(|n| take.frame(n));
        [0, 1].map(|i| 2. * end[i] - back[i])
    }
}
