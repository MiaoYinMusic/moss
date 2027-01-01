//! What is drawn in the stage: two keyboards with the lines between them, the line of the range,
//! and the notes in time. What sounds lies in a layer of its own, so its light leaves the others
//! as they are.

use super::*;
use crate::widgets::parameters::ms;
use drawing::spot;
use gpui::{linear_color_stop, linear_gradient, rgba};
use midi::{GRID, PALE, STRONG, Sheet, TEAL, between_greens};
use parts::notes::{Look, Marks};

/// The keys that one presses, and those that sound.
pub(super) const ABOVE: Frame = (24., 110., 551., 66.);
pub(super) const BELOW: Frame = (24., 225., 551., 66.);
/// C1 to C5 as long as all that counts is between them.
pub(super) const FROM: u8 = 36;
pub(super) const COUNT: u8 = 49;
/// The height of the line that says from which key to which the device plays.
pub(super) const LINE: f32 = 97.;
const KEYS_RIGHT: f32 = ABOVE.0 + ABOVE.2;
const BETWEEN: Frame = (24., 176., 551., 49.);

/// The name of the scale of the plot, which is in milliseconds.
pub(super) const TIME: &str = "time";
pub(super) const PLOT: Frame = (624., 92., 145., 200.);
/// The bars go on behind the scale, so that also the last one has a length.
const BARS_END: f32 = PLOT.0 + PLOT.2 + 12.;
/// The highest note and the lowest one, and a single one between them.
const ROWS: [f32; 2] = [126., 267.];
const ONE_ROW: f32 = 192.;
/// Where Velocity Tilt is pulled, and how far it goes for one percent.
const TILT_AT: f32 = 789.;
const PER_CENT: f32 = 0.32;
const SILVER: u32 = 0xc4cbca;

pub(super) fn keys(from: u8) -> Keys {
    Keys { from, count: COUNT }
}

/// The octaves that show this key and the most of its notes, and the nearest of these to `now`.
pub(super) fn from_for(stroke: &Stroke, now: u8) -> u8 {
    let sees = |from: u8, key: u8| (from..from + COUNT).contains(&key);
    let all = (0..=7).map(|octave| 12 * octave);
    let all = all.filter(|from| sees(*from, stroke.key));
    let best = all.max_by_key(|&from| {
        let seen = stroke.tones.iter().filter(|tone| sees(from, tone.key));
        (seen.count(), std::cmp::Reverse(from.abs_diff(now)))
    });
    best.unwrap_or(now)
}

/// The middle of a key in the window, also of one that has no room there.
fn far_middle(keys: Keys, key: u8) -> f32 {
    let middle = |key| {
        let place = keys.place(live::bounds(ABOVE), key);
        place.map_or(0., |place| f32::from(place.center().x))
    };
    let octave = middle(keys.from + 12) - middle(keys.from);
    let end = (keys.from + keys.count).min(128);
    let (mut near, mut away) = (key, 0.);
    while near < keys.from {
        near += 12;
        away -= octave;
    }
    while near >= end {
        near -= 12;
        away += octave;
    }
    middle(near) + away
}

/// The same, but not beyond the edge of the keyboard.
pub(super) fn middle(keys: Keys, key: u8) -> f32 {
    far_middle(keys, key).clamp(ABOVE.0, KEYS_RIGHT)
}

/// How many milliseconds the plot shows for a strum of so many ticks.
pub(super) fn span(strum: f64, bpm: f64) -> f32 {
    let strum = (strum * 60_000. / (bpm.max(1.) * 960.)) as f32;
    let usual = [50., 100., 200., 400., 600.].into_iter();
    let longer = std::iter::successors(Some(1200.), |span: &f32| Some(span * 2.));
    let mut all = usual.chain(longer);
    let fits = all.find(|span| strum <= span * 0.92);
    fits.expect("one is long enough")
}

/// What Velocity Tilt is if its grip is so high beside the highest note.
pub(super) fn tilt(top: f32, y: f32) -> f64 {
    f64::from((top - y) / PER_CENT)
}

/// The notes of one stroke in time, the highest above.
#[derive(Clone)]
pub(super) struct Plot {
    stroke: Stroke,
    /// Points for one tick of the player, and ticks of Strum for one point.
    per_tick: f32,
    is_down: bool,
    tilt: f32,
}

impl Plot {
    pub fn of(own: &Chords, shown: &Shown) -> Self {
        let numbers = Numbers(shown.heard);
        let ms = 60_000. / (shown.song.bpm.max(1.) * TICKS_PER_QUARTER as f64);
        Self {
            stroke: own.stroke.clone(),
            per_tick: PLOT.2 * ms as f32 / shown.scale(TIME),
            is_down: numbers.get(DIRECTION) == HIGH_TO_LOW,
            tilt: numbers.get(TILT) as f32,
        }
    }

    /// The first stroke goes from the highest note to the lowest one.
    pub fn is_down(&self) -> bool {
        self.is_down
    }

    /// How high the note in this place stands. The lowest one is 0.
    fn y(&self, n: usize) -> f32 {
        let [top, foot] = ROWS;
        match self.stroke.tones.len() {
            0 | 1 => ONE_ROW,
            count => foot - n as f32 * (foot - top) / (count - 1) as f32,
        }
    }

    pub fn top(&self) -> f32 {
        self.y(self.stroke.tones.len().saturating_sub(1))
    }

    fn x(&self, start: Ticks) -> f32 {
        PLOT.0 + (start as f32 * self.per_tick).clamp(0., PLOT.2)
    }

    /// What Strum is if the last note starts here. Its ticks are longer than those of the player.
    pub fn strum(&self, x: f32) -> f64 {
        const TICKS: f32 = TICKS_PER_QUARTER as f32 / 960.;
        f64::from((x - PLOT.0) / self.per_tick / TICKS)
    }

    /// Where Strum and Velocity Tilt are pulled. One note alone has nothing to spread.
    pub fn grips(&self) -> Option<((f32, f32), (f32, f32))> {
        let last = self.stroke.tones.len().checked_sub(1).filter(|n| *n > 0)?;
        let end = if self.is_down { 0 } else { last };
        let strum = (self.x(self.stroke.tones[end].start), self.y(end));
        let tilt = (TILT_AT, self.y(last) - self.tilt * PER_CENT);
        Some((strum, tilt))
    }

    /// The bar of each note.
    pub fn bars(&self) -> impl Iterator<Item = Frame> {
        let bars = self.stroke.tones.iter().enumerate().map(|(n, tone)| {
            let (x, high) = (self.x(tone.start), 3. + 10. * loudness(tone));
            (x, self.y(n) - high * 0.5, BARS_END - x, high)
        });
        bars.collect::<Vec<_>>().into_iter()
    }

    fn numbers(&self, on: bool) -> Vec<f64> {
        let own = [on.into(), self.is_down.into(), self.tilt, self.per_tick];
        let tones = self.stroke.tones.iter();
        let tones =
            tones.flat_map(|tone| [tone.key.into(), tone.velocity.into(), tone.start as f64]);
        let back = self.stroke.back.iter().map(|start| *start as f64);
        own.into_iter()
            .map(f64::from)
            .chain(tones)
            .chain(back)
            .collect()
    }

    fn shapes(&self, sheet: Sheet, on: bool) -> Vec<Option<Shape>> {
        let (left, top, wide, high) = PLOT;
        let mut shapes: Vec<_> = (0..5)
            .map(|n| {
                let color = if n % 2 == 1 { GRID } else { STRONG };
                sheet.upright(left + n as f32 * wide / 4., [top, top + high], rgba(color))
            })
            .collect();
        let green = |color: u32, alpha: f32| signal(on, color).opacity(alpha);
        let rows = 0..self.stroke.tones.len();
        shapes.extend(rows.clone().map(|n| {
            let y = self.y(n).round() + 0.5;
            sheet.line(&[(left, y), (BARS_END, y)], 1., rgba(GRID))
        }));
        let through = |starts: Vec<Ticks>, color: Hsla| {
            let starts = starts.into_iter().enumerate();
            let places: Vec<_> = starts
                .map(|(n, start)| (self.x(start), self.y(n)))
                .collect();
            sheet.line(&places, 1.5, color)
        };
        let starts = self.stroke.tones.iter().map(|tone| tone.start);
        if !self.stroke.back.is_empty() {
            shapes.push(through(self.stroke.back.clone(), green(TEAL, 0.8)));
        }
        if rows.len() > 1 {
            shapes.push(through(starts.collect(), green(PALE, 0.85)));
        }
        for ((n, tone), (x, y, w, h)) in self.stroke.tones.iter().enumerate().zip(self.bars()) {
            let loud = loudness(tone);
            let alpha = 0.42 + 0.58 * loud;
            let colors = [between_greens(loud, on), between_greens(loud * 0.6, on)];
            let [from, to] = colors.map(|color| color.opacity(alpha));
            let fill =
                linear_gradient(180., linear_color_stop(from, 0.), linear_color_stop(to, 1.));
            shapes.push(sheet.block((x, y, w, h), 2., fill));
            if let Some(back) = self.stroke.back.get(n) {
                let at = sheet.at(self.x(*back), self.y(n));
                shapes.push(spot(at, 2., green(TEAL, 1.)));
            }
            shapes.push(spot(sheet.at(x, self.y(n)), 2.5, green(PALE, 1.)));
        }
        if let Some((_, (x, y))) = self.grips() {
            let top = self.top();
            let reach = 100. * PER_CENT;
            shapes.extend([
                sheet.upright(x - 0.5, [top - reach, top + reach], rgba(STRONG)),
                sheet.line(&[(BARS_END, top), (x, y)], 1.5, green(look::GREEN, 1.)),
            ]);
        }
        shapes
    }

    /// What of the bars sounds now, from the time when it has really started.
    fn shine(&self, sounds: &[(u8, Ticks)]) -> Vec<Frame> {
        let row = |key: u8| self.stroke.tones.iter().position(|tone| tone.key == key);
        let bars = sounds.iter().filter_map(|&(key, start)| {
            let (x, y) = (self.x(start), self.y(row(key)?));
            Some((x, y - 1., BARS_END - x, 2.))
        });
        bars.collect()
    }
}

fn loudness(tone: &stroke::Tone) -> f32 {
    f32::from(tone.velocity) / 127.
}

/// A line from a key above to one of its notes below. It ends at the edge of the keyboards if one
/// does not see that note.
fn bow(keys: Keys, above: u8, below: u8) -> Vec<(f32, f32)> {
    const STEPS: u8 = 12;
    let (left, top, wide, high) = BETWEEN;
    let [from, to] = [above, below].map(|key| far_middle(keys, key));
    let places = (0..=STEPS).map(|n| {
        let t = f32::from(n) / f32::from(STEPS);
        let bent = t * t * (3. - 2. * t);
        (from + (to - from) * bent, top + high * t)
    });
    let edge = if to < from { left } else { left + wide };
    let mut line = Vec::<(f32, f32)>::new();
    for (x, y) in places {
        if (x - edge) * (from - edge) >= 0. {
            line.push((x, y));
            continue;
        }
        if let Some(&(before, high)) = line.last() {
            let part = (edge - before) / (x - before);
            line.push((edge, high + part * (y - high)));
        }
        break;
    }
    line
}

fn is_seen(keys: Keys, key: u8) -> bool {
    (keys.from..keys.from + keys.count).contains(&key)
}

fn lines(own: &Chords, shown: &Shown) -> [Picture; 2] {
    let (keys, on) = (own.keys(), shown.is_on);
    let is_inside = Numbers(shown.heard).is_inside(own.stroke.key);
    let key = own.stroke.key;
    let tones: Vec<_> = own.stroke.tones.iter().map(|tone| tone.key).collect();
    let numbers = [on.into(), keys.from, is_inside.into(), key];
    let numbers = numbers.iter().chain(&tones).map(|n| f64::from(*n));
    let sheet = |b| Sheet::new(b, BETWEEN, KEYS_RIGHT);
    let silver = move || signal(on, SILVER).opacity(0.82);
    let rest = Picture {
        at: BETWEEN,
        of: numbers.collect(),
        draw: Box::new(move |b| {
            let sheet = sheet(b);
            let green = || signal(on, look::GREEN);
            let line = |tone: &u8| {
                let color = match is_inside {
                    true => linear_gradient(
                        180.,
                        linear_color_stop(silver(), 0.),
                        linear_color_stop(green().opacity(0.82), 1.),
                    ),
                    false => silver().into(),
                };
                sheet.line(&bow(keys, key, *tone), 1.5, color)
            };
            let foot = |tone: &u8| {
                let color = if is_inside { green() } else { silver() };
                spot(sheet.at(middle(keys, *tone), 222.), 2.6, color)
            };
            let seen = tones.iter().filter(|tone| is_seen(keys, **tone));
            let start = spot(sheet.at(middle(keys, key), 178.), 3., rgb(INK));
            let shapes = tones.iter().map(line).chain(seen.map(foot)).chain([start]);
            shapes.flatten().collect()
        }),
    };
    let lit: Vec<_> = (own.lit.iter())
        .flat_map(|lit| lit.sounds.iter().map(|(tone, _)| [lit.key, *tone]))
        .filter(|[key, _]| is_seen(keys, *key))
        .collect();
    let numbers = [on.into(), keys.from].into_iter();
    let numbers = numbers.chain(lit.iter().copied().flatten()).map(f64::from);
    let lit = Picture {
        at: BETWEEN,
        of: numbers.collect(),
        draw: Box::new(move |b| {
            let sheet = sheet(b);
            let shapes = lit.iter().flat_map(|&[key, tone]| {
                let start = sheet.at(middle(keys, key), 178.);
                let line = sheet.line(&bow(keys, key, tone), 2., signal(on, PALE));
                [line, spot(start, 3., rgb(INK))]
            });
            shapes.flatten().collect()
        }),
    };
    [rest, lit]
}

/// How the keys above look. In Per Key, `Pressed` is only who plays and the key that is open.
pub(super) fn marks_above(own: &Chords, shown: &Shown) -> Marks {
    let numbers = Numbers(shown.heard);
    let key = own.stroke.key;
    let held: Vec<_> = own.strikes.held.iter().map(|down| down.key).collect();
    let is_per_key = numbers.is_per_key();
    // Somebody plays another key than the one whose chord is open.
    let is_beside = is_per_key && !held.is_empty() && !held.contains(&key);
    let pressed = held.iter().copied().chain((!is_beside).then_some(key));
    let seen = || own.keys().from..own.keys().from + COUNT;
    let (with, without): (Vec<u8>, Vec<u8>) = match is_per_key {
        true => seen()
            .filter(|key| *key < 128 && numbers.is_inside(*key))
            .partition(|key| !numbers.of_key(*key).is_empty()),
        false => Default::default(),
    };
    let asleep = without.into_iter().map(|key| (key, Look::Asleep));
    Marks {
        range: Some(numbers.range()),
        lit: pressed
            .map(|key| (key, Look::Pressed))
            .chain(asleep)
            .collect(),
        edges: is_beside.then_some(key).into_iter().collect(),
        dots: with,
    }
}

/// How the keys below look. The chord is bright as long as nobody plays, and after that only what
/// sounds. A dot says where a voice is set that Voicing has moved.
pub(super) fn marks_below(own: &Chords, shown: &Shown) -> Marks {
    let numbers = Numbers(shown.heard);
    let sounds = own.lit.iter().flat_map(|lit| &lit.sounds);
    let sounds = sounds.map(|(key, _)| (*key, Look::Sounds));
    let look = if own.plays() {
        Look::Tone
    } else {
        Look::Sounds
    };
    let tones = own.stroke.tones.iter().map(|tone| (tone.key, look));
    let is_moved = numbers.get(VOICING) != AS_SET && numbers.is_inside(own.stroke.key);
    let voices = numbers.voices(own.stroke.key).into_iter().flatten();
    let voices = voices.filter_map(|pitch| u8::try_from(pitch).ok());
    let dots = voices.filter(|pitch| is_moved && !own.stroke.has(*pitch));
    Marks {
        lit: sounds.chain(tones).collect(),
        dots: dots.collect(),
        ..Marks::default()
    }
}

fn board(at: Frame, keys: Keys, marks: Marks, on: bool) -> Picture {
    let (low, high) = marks.range.unwrap_or((0, 127));
    let counts = [marks.lit.len(), marks.edges.len()].map(|n| n as u8);
    let lit = marks.lit.iter().flat_map(|(key, look)| [*key, *look as u8]);
    let numbers = [on.into(), keys.from, low, high].into_iter();
    let numbers = numbers.chain(counts).chain(lit);
    let numbers = numbers.chain(marks.edges.iter().chain(&marks.dots).copied());
    Picture {
        at,
        of: numbers.map(f64::from).collect(),
        draw: Box::new(move |b| keys.draw(b, &marks, on)),
    }
}

/// From which key to which the device plays, above the keyboard.
fn range_line(own: &Chords, shown: &Shown) -> Picture {
    const AT: Frame = (ABOVE.0, LINE - 2., ABOVE.2, 4.);
    let (low, high) = Numbers(shown.heard).range();
    let keys = own.keys();
    let [from, to] = [low, high].map(|key| middle(keys, key));
    let ends = (ABOVE.0 + 1., KEYS_RIGHT - 1.);
    Picture {
        at: AT,
        of: [from, to, (low <= high).into()].map(f64::from).into(),
        draw: Box::new(move |b| {
            let sheet = Sheet::new(b, AT, KEYS_RIGHT);
            let (from, to) = (from.max(ends.0), to.min(ends.1));
            let line = |from: f32, to: f32, color: u32| {
                sheet.block((from, LINE - 1., to - from, 2.), 0., rgb(color))
            };
            let inside = (low <= high && from < to).then(|| line(from, to, SILVER));
            let all = line(ends.0, ends.1, 0x494e50);
            [all, inside.flatten()].into_iter().flatten().collect()
        }),
    }
}

fn plots(own: &Chords, shown: &Shown) -> [Picture; 2] {
    const AT: Frame = (PLOT.0 - 39., 89., 236., 236.);
    let (plot, on) = (Plot::of(own, shown), shown.is_on);
    let sheet = |b| Sheet::new(b, AT, AT.0 + AT.2);
    let lit = own.lit.iter().find(|lit| lit.key == own.stroke.key);
    let shine = lit.map_or(Vec::new(), |lit| plot.shine(&lit.sounds));
    let of_shine = shine.iter().flat_map(|(x, y, ..)| [*x, *y]);
    let shine = Picture {
        at: AT,
        of: of_shine.chain([on.into()]).map(f64::from).collect(),
        draw: Box::new(move |b| {
            let bars = shine.iter().copied();
            let bars = bars.map(|bar| sheet(b).block(bar, 1., signal(on, 0xf0ffe0)));
            bars.flatten().collect()
        }),
    };
    let rest = Picture {
        at: AT,
        of: plot.numbers(on),
        draw: Box::new(move |b| {
            let sheet = sheet(b);
            let rule = sheet.upright(AT.0, [AT.1, AT.1 + AT.3], rgba(GRID));
            let shapes = plot.shapes(sheet, on).into_iter();
            shapes.chain([rule]).flatten().collect()
        }),
    };
    [rest, shine]
}

pub(super) fn all(own: &Chords, shown: &Shown) -> Vec<Picture> {
    let (keys, on) = (own.keys(), shown.is_on);
    let [lines, lit] = lines(own, shown);
    let [plot, shine] = plots(own, shown);
    vec![
        range_line(own, shown),
        board(ABOVE, keys, marks_above(own, shown), on),
        board(BELOW, keys, marks_below(own, shown), on),
        lines,
        lit,
        plot,
        shine,
    ]
}

/// The names of the keys, and where the range ends if that is outside of the picture.
pub(super) fn names_on_keys(own: &Chords, shown: &Shown) -> Vec<(Frame, Div)> {
    let bright = |marks: Marks| {
        let lit = marks.lit.into_iter();
        let bright = lit.filter(|(_, look)| matches!(look, Look::Pressed | Look::Sounds));
        bright.map(|(key, _)| key).collect::<Vec<_>>()
    };
    let keys = own.keys();
    let mut names = keys.names_on_dark(ABOVE, &bright(marks_above(own, shown)));
    names.extend(keys.names_on_dark(BELOW, &bright(marks_below(own, shown))));

    let (low, high) = Numbers(shown.heard).range();
    let last = (keys.from + COUNT - 1).min(127);
    let is_left = |key: u8| key < keys.from;
    for (is_low, key, other) in [(true, low, high), (false, high, low)] {
        if (keys.from..=last).contains(&key) {
            continue;
        }
        let left = is_left(key);
        let is_same = is_left(other) == left && !(keys.from..=last).contains(&other);
        // Both stand on this side: the lower one before the higher one.
        let inner = if is_same && left != is_low { 52. } else { 0. };
        let name = crate::piano_roll::key_name(key);
        let (x, says) = match left {
            true => (ABOVE.0 + inner, format!("← {name}")),
            false => (KEYS_RIGHT - 49. - inner, format!("{name} →")),
        };
        let word = div()
            .size_full()
            .flex()
            .items_center()
            .whitespace_nowrap()
            .bg(rgb(tags::GROUND))
            .text_size(px(11.))
            .line_height(px(16.))
            .text_color(rgb(INK))
            .when(!left, |word| word.justify_end())
            .debug_selector(move || format!("range-end-{is_low}"))
            .child(says);
        names.push(((x, LINE - 8., 49., 16.), word));
    }
    names
}

/// The notes in front of their bars, and the times below them.
pub(super) fn names_in_plot(own: &Chords, shown: &Shown) -> Vec<(Frame, Div)> {
    let plot = Plot::of(own, shown);
    let text = |says: String| {
        div()
            .size_full()
            .flex()
            .items_center()
            .whitespace_nowrap()
            .text_size(px(11.))
            .line_height(px(16.))
            .child(says)
    };
    let (left, _, wide, _) = PLOT;
    if own.stroke.tones.is_empty() {
        let none = text(t!("No Voices").into()).justify_center();
        let none = none.text_color(rgb(DIM));
        return vec![((left, ONE_ROW - 8., wide, 16.), none)];
    }
    let tones = own.stroke.tones.iter().enumerate();
    let mut names: Vec<_> = tones
        .map(|(n, tone)| {
            let name = text(crate::piano_roll::key_name(tone.key)).justify_end();
            let at = (left - 38., plot.y(n) - 8., 30., 16.);
            (at, name.text_color(rgb(INK)))
        })
        .collect();
    let span = f64::from(shown.scale(TIME));
    names.extend([0., 0.5, 1.].map(|part| {
        let time = (span * part).round();
        let says = match part {
            0. => "0".into(),
            // In the unit of the last one, unless that is in seconds.
            0.5 if span < 999.5 => time.to_string(),
            _ => ms(time),
        };
        let at = (left + part as f32 * wide - 30., 306., 60., 16.);
        (at, text(says).justify_center().text_color(rgb(DIM)))
    }));
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stroke(key: u8, tones: &[u8]) -> Stroke {
        let tone = |key: &u8| stroke::Tone {
            key: *key,
            velocity: 96,
            start: 0,
        };
        Stroke {
            key,
            tones: tones.iter().map(tone).collect(),
            back: Vec::new(),
        }
    }

    #[test]
    fn a_strum_of_600_ms_and_more_has_a_longer_scale() {
        // At 120 a quarter is 500 ms and 960 ticks.
        assert_eq!(span(0., 120.), 50.);
        assert_eq!(span(480., 120.), 400.);
        assert_eq!(span(960., 120.), 600.);
        assert_eq!(span(960., 100.), 1200.);
        assert_eq!(span(960., 40.), 2400.);
        assert_eq!(span(960., 20.), 4800.);
        // Without a tempo it is long, and it ends.
        assert!(span(960., 0.).is_finite());
    }

    #[test]
    fn the_keyboards_go_where_the_chord_is() {
        assert_eq!(from_for(&stroke(60, &[60, 64, 79]), FROM), FROM);
        assert_eq!(from_for(&stroke(84, &[84, 88, 91]), FROM), 48);
        assert_eq!(from_for(&stroke(20, &[8, 20]), FROM), 0);
        assert_eq!(from_for(&stroke(127, &[127]), FROM), 84);
        // It stays there while that shows all.
        assert_eq!(from_for(&stroke(60, &[60, 64]), 48), 48);
        // Without a chord the key itself counts.
        assert_eq!(from_for(&stroke(90, &[]), FROM), 48);
    }

    #[test]
    fn a_line_to_a_note_outside_ends_at_the_edge() {
        let keys = keys(FROM);
        let inside = bow(keys, 60, 67);
        assert_eq!(inside.len(), 13);
        assert_eq!(inside.last().copied(), Some((middle(keys, 67), 225.)));
        for (to, edge) in [(90, KEYS_RIGHT), (30, ABOVE.0)] {
            let line = bow(keys, 60, to);
            let (x, y) = *line.last().expect("a line");
            assert!((x - edge).abs() < 0.01 && y < 225., "{to}: {x} {y}");
            assert!(line.iter().all(|(x, _)| (ABOVE.0..=KEYS_RIGHT).contains(x)));
        }
        // An octave is as wide outside as inside.
        let octave = far_middle(keys, 96) - far_middle(keys, 84);
        assert!((octave - (middle(keys, 72) - middle(keys, 60))).abs() < 0.01);
    }
}
