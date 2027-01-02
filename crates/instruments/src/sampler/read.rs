//! A sample as a note hears it: from its start to its end, around its loop, forwards or
//! backwards. Places are counted in frames of the file from the first that is heard.

use super::banks::{Bank, LONGEST};
use super::losses::Losses;
use super::map::Known;
use crate::Sample;
use moss_project_model::ZoneId;

/// A zone with its file.
pub struct Take {
    pub sample: Sample,
    /// How many frames the zone has, and how many the file has on both sides of it.
    pub frames: i64,
    before: i64,
    behind: i64,
    pub lap: Option<Lap>,
    /// A short loop without a fade as a note hears it that has been around, in one piece: from
    /// [`BESIDE`] frames before its start to as many behind its end.
    round: Box<[f32]>,
    /// What Drive has to give back.
    pub losses: Losses,
    /// It takes turns with the others that have the same one here: that of the first of them.
    pub first: ZoneId,
    /// Which of them it is, and how many there are.
    pub turn: (u8, u8),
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

/// As many frames as a filter reads at most on each side of a place.
const BESIDE: i64 = LONGEST as i64 / 2;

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
    /// `last` has what the last map knew, and `known` gets what this one does.
    pub fn new(sample: Sample, last: &Known, known: &mut Known) -> Self {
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
            round: Box::default(),
            losses: Losses::default(),
            first: sound.turn_of.unwrap_or(sound.id),
            turn: (0, 1),
            sample,
        };
        take.lap = take.find_lap(last, known);
        take.round = take.unroll();
        let (sound, data) = &take.sample;
        let of = (sound.zone.file, sound.zone.start, sound.zone.end);
        // Many zones can play the same of one file.
        let losses = last.losses.get(&of).or_else(|| known.losses.get(&of));
        take.losses = losses
            .copied()
            .unwrap_or_else(|| Losses::new(&data[2 * start as usize..2 * end as usize]));
        known.losses.insert(of, take.losses);
        take
    }

    /// Of a short loop most places are near its seam, where each frame would have to be looked
    /// for.
    fn unroll(&self) -> Box<[f32]> {
        /// In a longer one the seam is far away most of the time.
        const MOST: i64 = 2048;
        let straight = |lap: &Lap| lap.fade == 0. && lap.corner.is_none();
        let Some(lap) = self.lap.filter(straight) else {
            return Box::default();
        };
        let (start, length) = (lap.start as i64, (lap.end - lap.start) as i64);
        if length > MOST {
            return Box::default();
        }
        let places = (-BESIDE..=length + BESIDE).map(|n| start + n.rem_euclid(length));
        places.flat_map(|place| self.frame(place)).collect()
    }

    fn find_lap(&self, last: &Known, known: &mut Known) -> Option<Lap> {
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
            // As up to 0.2.14: the jump goes behind the fade, so the loop is shorter by it.
            a += fade;
        } else {
            let (before, after) = (self.before + a, self.frames + self.behind - b);
            fade = fade.min(before + after);
            // Too little lies before the loop, so it moves.
            let late = (fade - before).max(0);
            (a, b) = (a + late, b + late);
        }
        // In frames of the file, because the zone can begin elsewhere now.
        let places = [a - fade, b - fade].map(|place| self.in_file(place));
        let of = (zone.file, zone.reverse, [places[0], places[1], fade]);
        let likeness = last.likenesses.get(&of).copied();
        let likeness = likeness.unwrap_or_else(|| self.likeness(a - fade, b - fade, fade));
        known.likenesses.insert(of, likeness);
        Some(Lap {
            start: a as f64,
            end: b as f64,
            fade: fade as f64,
            likeness,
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

    /// Whether notes can go on in this one that began in `other`.
    pub fn goes_on_from(&self, other: &Self) -> bool {
        let [new, old] = [self, other].map(|take| &take.sample.0);
        new.id == old.id && new.zone.file == old.zone.file && new.zone.reverse == old.zone.reverse
    }

    /// Where a place in `other`, which plays the same file in the same direction, lies here.
    pub fn place_of(&self, other: &Self, place: f64) -> f64 {
        place + (other.before - self.before) as f64
    }

    /// Whether the file is silent before this place.
    pub fn is_first(&self, place: f64) -> bool {
        place <= -(self.before as f64)
    }

    /// Which frame of the file is heard at this place.
    #[inline(always)]
    fn in_file(&self, place: i64) -> i64 {
        let zone = &self.sample.0.zone;
        if zone.reverse {
            zone.end as i64 - 1 - place
        } else {
            zone.start as i64 + place
        }
    }

    #[inline(always)]
    fn frame(&self, place: i64) -> [f32; 2] {
        let (_, data) = &self.sample;
        let i = 2 * self.in_file(place) as usize;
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

/// Where a note is after somebody has edited its zone.
pub enum Follow {
    There,
    /// The loop is another, so the sound jumps.
    Elsewhere,
    /// The zone ends before it.
    Gone,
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
    pub fn at_start(percent: f64, take: &Take, loops: bool) -> Self {
        let start = (percent.clamp(0., 100.) * 0.01 * take.frames as f64).round();
        Self::new(start.min((take.frames - 1) as f64), take, loops)
    }

    /// Behind the end of a loop it is some turns earlier.
    pub fn new(x: f64, take: &Take, loops: bool) -> Self {
        let mut reader = Self {
            x,
            way: if loops { Way::Around } else { Way::Out },
            has_turned: false,
            fade: if loops { 1. } else { 0. },
        };
        if let Some(lap) = take.lap.filter(|lap| loops && x >= lap.end) {
            let length = lap.end - lap.start;
            reader.x -= (((x - lap.end) / length).floor() + 1.) * length;
            reader.has_turned = true;
        }
        reader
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

    /// Which frame of the file is heard.
    pub fn frame(&self, take: &Take) -> u32 {
        take.in_file(self.place(take) as i64).max(0) as u32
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

    /// Whether a loop changes the sound just here.
    fn is_at_seam(&self, take: &Take) -> bool {
        let Some(lap) = take.lap.filter(|_| self.fade > 0.) else {
            return false;
        };
        match lap.corner {
            None => self.x > lap.end - lap.fade,
            Some(_) => self.x != self.place(take),
        }
    }

    /// The same place after somebody has edited the zone.
    pub fn follow(&mut self, old: &Take, new: &Take) -> Follow {
        let moved = new.place_of(old, 0.);
        let is_same = |old: Lap| {
            let (start, end) = (old.start + moved, old.end + moved);
            Some(Lap { start, end, ..old }) == new.lap
        };
        if old.lap.is_some_and(is_same) {
            self.x += moved;
            return if self.is_over(new) {
                Follow::Gone
            } else {
                Follow::There
            };
        }
        let place = self.place(old);
        let was_back = self.way != Way::Out
            && old
                .lap
                .is_some_and(|lap| lap.corner.is_some() && self.x > lap.end);
        let had_seam = self.is_at_seam(old);
        self.x = new.place_of(old, place);
        let Some(lap) = new.lap.filter(|_| self.way != Way::Out) else {
            return if self.is_over(new) {
                Follow::Gone
            } else if was_back || had_seam {
                Follow::Elsewhere
            } else {
                Follow::There
            };
        };
        if was_back && lap.corner.is_some() && self.x < lap.end {
            // It goes on backwards.
            self.x = 2. * lap.end - self.x;
        } else if self.x >= lap.end {
            // As many turns earlier as there are.
            let length = lap.end - lap.start;
            self.x -= (((self.x - lap.end) / length).floor() + 1.) * length;
            self.has_turned = true;
            return Follow::Elsewhere;
        }
        if !(had_seam || self.is_at_seam(new)) {
            Follow::There
        } else {
            Follow::Elsewhere
        }
    }

    fn is_at_end(&self, take: &Take) -> bool {
        (self.x - take.frames as f64).abs() <= 2.
    }

    pub fn can_pass_to(&self, take: &Take, next: &Take, ends: bool) -> bool {
        let [a, b] = [take, next].map(|take| &take.sample.0.zone);
        a.file == b.file
            && a.reverse == b.reverse
            && (take.lap.is_none() || self.way == Way::Out)
            && (ends || self.is_at_end(take))
    }

    /// Goes on where `other` ends, if that is at most two frames from here in the same file.
    pub fn take_over(&mut self, take: &Take, other: &Self, other_take: &Take, ends: bool) -> bool {
        let there = take.place_of(other_take, other.x);
        let meets = other.can_pass_to(other_take, take, ends) && (there - self.x).abs() <= 2.;
        if meets {
            self.x = there;
        }
        meets
    }

    /// Whether it begins where `other` ends, as the first slice of a loop does after the last
    /// one: in the same file, and with a smaller step than there is from silence.
    pub fn closes_a_loop(&self, take: &Take, other: &Self, other_take: &Take) -> bool {
        if !other.can_pass_to(other_take, take, false) {
            return false;
        }
        let last = other_take.frames - 1;
        let [end, back] = [last, (last - 1).max(0)].map(|n| other_take.frame(n));
        let new = take.frame((self.x.round() as i64).clamp(0, take.frames - 1));
        // From where the sound would go on by itself.
        let step = [0, 1].map(|i| new[i] - (2. * end[i] - back[i]));
        let size = |[left, right]: [f32; 2]| left.abs().max(right.abs());
        // Nobody hears a step of -60 dBFS.
        size(step) <= size(new).max(0.001)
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
        if self.has_turned
            && self.way != Way::Out
            && let Some(lap) = take.lap
        {
            // Nothing is there for a long loop or one with a fade.
            let from = n - lap.start as i64 - half + 1 + BESIDE;
            let from = usize::try_from(2 * from).unwrap_or(usize::MAX / 2);
            if let Some(frames) = take.round.get(from..from + 2 * bank.points) {
                return bank.read(place, frames);
            }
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
        let points = bank.points as i64;
        let first = n + 1 - points / 2;
        // Where the file is as it is heard, it comes in one piece.
        let mut whole = first.max(straight.0)..(first + points).min(straight.1 + 1);
        if take.sample.0.zone.reverse || whole.is_empty() {
            whole = first..first;
        } else {
            let from = 2 * take.in_file(whole.start) as usize;
            let [start, end] = [whole.start, whole.end].map(|place| 2 * (place - first) as usize);
            let data = &take.sample.1[from..from + end - start];
            frames[start..end].copy_from_slice(data);
        }
        for (place, frame) in (first..).zip(frames.as_chunks_mut::<2>().0) {
            if !whole.contains(&place) {
                *frame = self.at(take, place, straight);
            }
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
