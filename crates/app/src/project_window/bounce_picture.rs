//! The song in the Bounce window: a thin line for each region of each track below a ruler, and
//! a frame around the part that gets into the file.

use std::collections::HashMap;
use std::rc::Rc;

use gpui::{
    App, Bounds, Canvas, Font, Hsla, Pixels, TextAlign, TextRun, Window, canvas, fill, point, px,
    rgb, rgba, size,
};
use moss_project_model::{Bars, Project, Ticks, TrackId};

use crate::song_picture::{LEAST_BARS, lane_tracks};
use crate::timeline::grid::{bars_apart, bars_between};
use crate::timeline::paint::colors;
use crate::widgets::{self, theme};

pub const RULER: f32 = 29.0;
pub const LANES: f32 = 88.0;
/// On both sides of the song, for the grips and half of a number.
pub const MARGIN: f32 = 20.0;
/// From one lane to the next, at most. A line takes this much of it.
const MOST_PITCH: f32 = 16.0;
const FILLED: f32 = 0.6;
/// What the file has silent steps back behind what is heard.
const SILENT: f32 = 0.45;
/// Of the numbers in the ruler, at least.
const APART: f64 = 34.0;

// ---- the lines -------------------------------------------------------------

/// A region with its loops, in ticks of the song or in points of the picture.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Line<T = Ticks> {
    pub from: T,
    pub to: T,
    pub color: Hsla,
}

/// All tracks that have regions, as they stand in the timeline. What lies on top comes last.
pub struct Lines(pub Vec<Vec<Line>>);

impl Lines {
    /// Gray is what the file has silent, too. Only a solo is not in the project.
    pub fn of(project: &Project, is_silenced_by_solo: impl Fn(TrackId) -> bool) -> Self {
        let tracks = lane_tracks(project);
        let song = (0, project.end());
        let is_quiet = |id| project.silent_path(id, song).is_some() || is_silenced_by_solo(id);
        let quiet: Vec<bool> = tracks.iter().map(|track| is_quiet(track.id)).collect();
        let places: HashMap<_, _> = tracks.iter().zip(0..).map(|(t, i)| (t.id, i)).collect();
        let mut lanes = vec![Vec::new(); tracks.len()];
        let mut clips: Vec<_> = project.clips().collect();
        clips.sort_by_cached_key(|clip| clip.height());
        for clip in clips {
            let Some(&lane) = places.get(&clip.track) else {
                continue;
            };
            let (track, is_quiet) = (tracks[lane], clip.muted || quiet[lane]);
            let color = colors(track.created, clip.colour.or(track.colour), is_quiet).wave;
            let color = color.opacity(if is_quiet { SILENT } else { 1.0 });
            lanes[lane].push(Line {
                from: clip.start,
                to: clip.repeats_until,
                color,
            });
        }
        lanes.retain(|lane| !lane.is_empty());
        Self(lanes)
    }
}

/// How much of the song it shows: whole bars, with everything that somebody can choose in it.
pub fn width_for(bars: &Bars, ends: impl IntoIterator<Item = Ticks>) -> Ticks {
    let latest = ends.into_iter().max().unwrap_or(0).max(1);
    bars.at(latest - 1).end.max(bars.get(LEAST_BARS - 1).end)
}

/// Of one lane, in points from the left. Regions that touch stay two as long as there is room
/// for a gap. Narrower ones become one if nobody could see them apart.
fn blocks(lane: &[Line], width: Ticks, points: f32, pixel: f32) -> Vec<Line<f32>> {
    let place = |tick: Ticks| (tick as f64 / width as f64 * f64::from(points)) as f32;
    let mut blocks: Vec<Line<f32>> = Vec::new();
    let mut is_after_narrow = false;
    for line in lane {
        let (from, to) = (place(line.from), place(line.to));
        let is_narrow = to - from < 3.0;
        let block = match is_narrow {
            true => {
                let from = from.min(points - pixel);
                Line {
                    from,
                    to: to.max(from + pixel),
                    color: line.color,
                }
            }
            false => Line {
                from: from + 1.0,
                to: to - 1.0,
                color: line.color,
            },
        };
        let last = blocks.last_mut().filter(|_| is_narrow && is_after_narrow);
        is_after_narrow = is_narrow;
        if let Some(last) = last
            && block.from >= last.from
            && (block.from < last.to || block.color == last.color && block.from < last.to + pixel)
        {
            last.to = last.to.max(block.to);
            continue;
        }
        blocks.push(block);
    }
    blocks
}

/// The upper edge and the height of each of `count` lanes. Together they stand in the middle.
fn lanes(count: usize, pixel: f32) -> impl Iterator<Item = (f32, f32)> {
    let pitch = (80.0 / count as f32).min(MOST_PITCH);
    let whole = move |x: f32| (x / pixel).round() * pixel;
    let height = whole(FILLED * pitch).max(pixel);
    let first = (LANES - (count as f32 - 1.0 + FILLED) * pitch) / 2.0;
    (0..count).map(move |i| (whole(first + i as f32 * pitch), height))
}

/// The marks in the ruler from bar `index`, which has a number, to `last`, with their heights:
/// one for each quarter of the way to the next number that is a bar line.
fn marks(bars: &Bars, index: i64, every: i64, last: Ticks) -> impl Iterator<Item = (Ticks, f32)> {
    let quarters = [(0, 7.0), (1, 3.0), (2, 5.0), (3, 3.0)];
    (quarters.into_iter())
        .filter(move |(quarter, _)| every * quarter % 4 == 0)
        .map(move |(quarter, height)| (bars.get(index + every * quarter / 4).start, height))
        .take_while(move |&(line, _)| line <= last)
}

// ---- drawing ---------------------------------------------------------------

pub struct Picture {
    pub lines: Rc<Lines>,
    pub bars: Bars,
    /// As far as it shows the song.
    pub width: Ticks,
    /// The edges of the range in points from the start of the song, also on their way.
    pub frame: Option<[f32; 2]>,
}

impl Picture {
    /// As wide as the song with a [`MARGIN`] on both sides, as high as [`RULER`] and [`LANES`]
    /// with some room below.
    pub fn draw(self) -> Canvas<()> {
        let paint = move |place: Bounds<Pixels>, (), window: &mut Window, cx: &mut App| {
            window.paint_layer(|window| {
                let points = f32::from(place.size.width) - 2.0 * MARGIN;
                let at = |x: f32, y: f32| place.origin + point(px(MARGIN + x), px(RULER + y));
                let brush = Brush {
                    origin: at(0.0, 0.0),
                    points,
                    pixel: 1.0 / window.scale_factor(),
                };
                self.paint(&brush, window, cx);
            });
        };
        canvas(|_, _, _| (), paint)
    }

    fn paint(&self, brush: &Brush, window: &mut Window, cx: &mut App) {
        brush.block([0.0, 0.0, brush.points, LANES], rgb(0x1c2021), window);
        self.paint_bars(brush, window, cx);
        for (lane, (top, height)) in
            (self.lines.0.iter()).zip(lanes(self.lines.0.len(), brush.pixel))
        {
            // GPUI makes five rectangles of one with round corners.
            let radius = if height < 3.0 { 0.0 } else { 1.5 };
            for block in blocks(lane, self.width, brush.points, brush.pixel) {
                let place = brush.place([block.from, top, block.to - block.from, height]);
                window.paint_quad(fill(place, block.color).corner_radii(px(radius)));
            }
        }
        let [from, to] = self.frame.unwrap_or([0.0; 2]);
        let veil = Hsla::from(rgb(0x080a0b)).opacity(0.66);
        brush.block([0.0, 0.0, from, LANES], veil, window);
        brush.block([to, 0.0, brush.points - to, LANES], veil, window);
        if self.frame.is_some() {
            let width = (to - from).max(1.0);
            brush.block([from, 0.0, width, LANES], rgba(0xa5e67008), window);
            for y in [-1.0, LANES] {
                brush.block([from, y, width, 1.0], theme::accent(), window);
            }
        }
    }

    /// The ruler, and what goes on below it as lines and stripes.
    fn paint_bars(&self, brush: &Brush, window: &mut Window, cx: &mut App) {
        let scale = self.width as f64 / f64::from(brush.points);
        let x = |tick: Ticks| (tick as f64 / scale) as f32;
        let numbers: Vec<_> = bars_apart(&self.bars, self.width + 1, APART, scale).collect();
        for (i, bar) in numbers.iter().enumerate() {
            let next = numbers.get(i + 1);
            let end = next.map_or(self.width, |next| next.start);
            if i % 2 == 0 {
                let stripe = [x(bar.start), 0.0, x(end) - x(bar.start), LANES];
                brush.block(stripe, rgba(0xffffff06), window);
            }
            let every = bars_between(bar.signature, APART, scale);
            // The next number has a mark of its own. The end of the picture has only this one.
            let last = next.map_or(self.width, |next| next.start - 1);
            for (line, height) in marks(&self.bars, bar.index, every, last) {
                let [mark, below] = match line == bar.start {
                    true => [0xffffff4a, 0xffffff22],
                    false => [0xffffff26, 0xffffff09],
                };
                brush.block([x(line), -height, 1.0, height], rgba(mark), window);
                if line < self.width {
                    brush.block([x(line), 0.0, 1.0, LANES], rgba(below), window);
                }
            }
            self.paint_number(bar.index + 1, x(bar.start), brush, window, cx);
        }
    }

    fn paint_number(&self, bar: i64, x: f32, brush: &Brush, window: &mut Window, cx: &mut App) {
        let text = bar.to_string();
        let run = TextRun {
            len: text.len(),
            font: Font {
                features: widgets::even_digits(),
                ..window.text_style().font()
            },
            color: rgb(0xb1b7b8).into(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let line = (window.text_system()).shape_line(text.into(), px(11.0), &[run], None);
        let at = brush.origin + point(px(x) - line.width / 2.0, px(6.0 - RULER));
        // Fails only without the font, and then there are no texts at all.
        let _ = line.paint(at, px(15.0), TextAlign::Left, None, window, cx);
    }
}

/// Where the lanes begin, how wide they are, and the size of a pixel of the screen.
struct Brush {
    origin: gpui::Point<Pixels>,
    points: f32,
    pixel: f32,
}

impl Brush {
    /// On whole pixels, or a line would be two gray ones.
    fn place(&self, [x, y, width, height]: [f32; 4]) -> Bounds<Pixels> {
        let whole = |at: Pixels| px((f32::from(at) / self.pixel).round() * self.pixel);
        let from = self.origin + point(px(x), px(y));
        let to = from + point(px(width), px(height));
        let from = from.map(whole);
        let to = to.map(whole);
        Bounds::new(from, size(to.x - from.x, to.y - from.y))
    }

    fn block(&self, block: [f32; 4], color: impl Into<Hsla>, window: &mut Window) {
        window.paint_quad(fill(self.place(block), color.into()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::presenters::support::Rig;
    use moss_project_model::{
        Automated, Loop, StackKind, TICKS_PER_WHOLE as BAR, TimeSignature, TrackKind,
    };

    fn gray() -> Hsla {
        theme::text_dim().opacity(0.45)
    }

    #[test]
    fn every_track_with_regions_has_a_line() {
        let mut rig = Rig::new("Anna");
        let tracks = rig.edit(|e| {
            let tracks = (0..40)
                .map(|_| {
                    let track = e.add_track(TrackKind::Instrument, "Keys", None)?;
                    e.add_midi_clip(track, BAR, BAR, "")?;
                    Ok(track)
                })
                .collect::<Result<Vec<_>, _>>()?;
            e.add_track(TrackKind::Instrument, "Empty", None)?;
            e.mute_tracks(&[tracks[1]], true)?;
            let clip = e.project().clips().find(|clip| clip.track == tracks[2]);
            let clip = clip.unwrap().id;
            e.loop_clips(&[clip], Loop::Until(5 * BAR))?;
            // One with a color of its own lies on a muted one, which came later.
            let above = e.add_midi_clip(tracks[39], 7 * BAR, 2 * BAR, "")?;
            e.set_clip_colour(&[above], Some(0xff8800))?;
            let below = e.add_midi_clip(tracks[39], 6 * BAR, 2 * BAR, "")?;
            e.mute_clips(&[below], true)?;
            Ok(tracks)
        });
        let tracks = tracks.unwrap();
        // The subtracks of a closed stack are in the file as well.
        rig.edit(|e| e.create_track_stack(&tracks[4..9], StackKind::Folder, ""))
            .unwrap();
        let lines = Lines::of(rig.project(), |track| track == tracks[3]);
        assert_eq!(lines.0.len(), 40);
        let of = |i: usize| lines.0[i].as_slice();
        assert_eq!((of(0)[0].from, of(0)[0].to), (BAR, 2 * BAR));
        assert_ne!(of(0)[0].color, gray());
        assert_eq!(of(1)[0].color, gray(), "muted");
        assert_eq!(of(2).len(), 1, "a loop is one line");
        assert_eq!(of(2)[0].to, 5 * BAR);
        assert_eq!(of(3)[0].color, gray(), "somebody else is soloed");
        let last = of(39);
        let starts: Vec<_> = last.iter().map(|line| line.from).collect();
        assert_eq!(starts, [BAR, 6 * BAR, 7 * BAR], "what is on top comes last");
        assert_eq!(last[1].color, gray(), "only this region is muted");
        let orange = colors(0, Some(0xff8800), false).wave;
        assert_eq!(last[2].color, orange);
        assert_ne!(last[0].color, orange);

        for (count, pixel) in [(1, 0.5), (8, 0.5), (9, 0.5), (40, 0.5), (150, 1.0)] {
            let lanes: Vec<_> = lanes(count, pixel).collect();
            let (top, height) = lanes[count - 1];
            assert!(height >= pixel && top + height <= LANES, "{count}");
        }
        let eight: Vec<_> = lanes(8, 0.5).collect();
        assert_eq!((eight[0], eight[7]), ((6.0, 6.0), (76.0, 6.0)));
        // Those of a new song stand in the middle, and are not much higher.
        for count in 1..=16 {
            let lanes: Vec<_> = lanes(count, 0.5).collect();
            let (last, height) = lanes[count - 1];
            let (above, below) = (lanes[0].0, LANES - last - height);
            assert!((above - below).abs() <= 1.0, "{count}: {above} {below}");
            assert!(height <= 10.0, "{count}: {height}");
        }
    }

    /// Not what is silent just now, where the playhead stands.
    #[test]
    fn gray_is_what_the_file_has_silent_from_start_to_end() {
        let mut rig = Rig::new("Anna");
        let (track, folder) = rig
            .edit(|e| {
                let track = e.add_track(TrackKind::Instrument, "Keys", None)?;
                e.add_midi_clip(track, 0, 4 * BAR, "")?;
                let folder = e.create_track_stack(&[track], StackKind::Folder, "")?;
                Ok((track, folder))
            })
            .unwrap();
        let is_gray = |rig: &Rig| Lines::of(rig.project(), |_| false).0[0][0].color == gray();
        assert!(!is_gray(&rig));
        for muted in [folder, track] {
            rig.edit(|e| e.mute_tracks(&[muted], true)).unwrap();
            assert!(is_gray(&rig));
            // The curve counts instead of the switch, and opens after the first bar.
            let of = Automated::Mute(muted);
            rig.edit(|e| e.add_points(of, &[(0, 1.), (BAR, 0.)]))
                .unwrap();
            assert!(!is_gray(&rig));
        }
    }

    #[test]
    fn the_ruler_has_a_mark_at_the_end_of_the_picture() {
        let bars = Bars::default();
        let places = |index, last| {
            let marks = marks(&bars, index, 4, last);
            marks.map(|(line, _)| line / BAR).collect::<Vec<_>>()
        };
        // Until the next number, or until the end of the picture.
        assert_eq!(places(16, 20 * BAR - 1), [16, 17, 18, 19]);
        assert_eq!(places(20, 23 * BAR), [20, 21, 22, 23]);
        assert_eq!(places(20, 22 * BAR), [20, 21, 22]);
        let heights: Vec<_> = marks(&bars, 0, 2, 2 * BAR - 1).collect();
        assert_eq!(heights, [(0, 7.0), (BAR, 5.0)]);
    }

    #[test]
    fn the_picture_shows_the_whole_range() {
        let mut bars = Bars::default();
        assert_eq!(width_for(&bars, []), 8 * BAR);
        assert_eq!(width_for(&bars, [0, 3 * BAR]), 8 * BAR);
        // The cycle is behind the song.
        assert_eq!(width_for(&bars, [9 * BAR, 30 * BAR]), 30 * BAR);
        assert_eq!(width_for(&bars, [30 * BAR + 1]), 31 * BAR);
        let mut rig = Rig::new("Anna");
        let seven = TimeSignature::new(7, 8).unwrap();
        rig.edit(|e| e.set_signature(10 * BAR, Some(seven)))
            .unwrap();
        bars.clone_from(rig.project().bars());
        assert_eq!(width_for(&bars, [11 * BAR]), 10 * BAR + 2 * BAR * 7 / 8);
    }

    #[test]
    fn regions_that_touch_stay_apart_until_they_are_too_narrow() {
        let [one, other] = [theme::accent(), theme::text_dim()];
        let row = |count: Ticks, color: fn(Ticks) -> Hsla| -> Vec<Line> {
            let line = |i| Line {
                from: i * BAR,
                to: (i + 1) * BAR,
                color: color(i),
            };
            (0..count).map(line).collect()
        };
        let wide = blocks(&row(8, |_| theme::accent()), 8 * BAR, 64.0, 0.5);
        assert_eq!(wide.len(), 8);
        assert_eq!((wide[0].from, wide[0].to), (1.0, 7.0));
        assert_eq!(wide[1].from, 9.0);
        // Two points each.
        let narrow = blocks(&row(32, |_| theme::accent()), 32 * BAR, 64.0, 0.5);
        assert_eq!(
            narrow,
            [Line {
                from: 0.0,
                to: 64.0,
                color: one
            }]
        );
        let mixed = |i| {
            if i % 2 == 0 {
                theme::accent()
            } else {
                theme::text_dim()
            }
        };
        let two = blocks(&row(32, mixed), 32 * BAR, 64.0, 0.5);
        assert_eq!((two.len(), two[1].color), (32, other));
        // Never more than one for each pixel.
        let many = blocks(&row(2_000, mixed), 2_000 * BAR, 64.0, 0.5);
        assert!(many.len() <= 128, "{}", many.len());
        assert_eq!(many.last().unwrap().to, 64.0);
        // A gap that can be seen stays one.
        let apart = [0, 2].map(|i| Line {
            from: i * BAR,
            to: (i + 1) * BAR,
            color: one,
        });
        assert_eq!(blocks(&apart, 32 * BAR, 64.0, 0.5).len(), 2);
    }
}
