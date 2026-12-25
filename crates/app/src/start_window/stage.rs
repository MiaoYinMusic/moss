//! The song that ⌘↩ opens: what there is to know about it, and its arrangement.

use gpui::{
    App, Bounds, Context, Div, FontWeight, Hsla, Pixels, Point, SharedString, Stateful, TextAlign,
    TransformationMatrix, Window, canvas, div, fill, point, prelude::*, px, rgb, size,
};
use moss_project_model::{Bars, Ticks};

use super::frame::{FOOTER, TOOLBAR};
use super::picture::{Lane, Picture};
use super::waves::{self, Wave};
use super::{Recent, StartEvent, StartWindow, dim, soft};
use crate::musical_time::bpm_text;
use crate::project_window::people_panel::PersonData;
use crate::timeline::grid::bars_between;
use crate::timeline::paint::paint_playhead_handle;
use crate::timeline::track_header::icon_of;
use crate::widgets::icons::{Icon, icon};
use crate::{widgets, widgets::theme};

/// What the rest of the window needs.
const REST: f32 = 410.;
/// Left of the lanes, for the signs of the tracks.
const SIGNS: f32 = 28.;
/// Above the lanes, for the numbers of the bars.
const RULER: f32 = 20.;
const LANE: f32 = 24.;
const LEAST_LANE: f32 = 6.;
/// Below and behind each region.
const GAP: f32 = 1.5;
/// The least distances of bar lines, and of those with a number.
const LINES: f64 = 8.;
const NUMBERS: f64 = 60.;
/// A row that lights up under the pointer.
pub(super) const ROW: &str = "row";
/// With more people there are only their badges.
pub(super) const MOST_PEOPLE: usize = 3;

fn background() -> Hsla {
    rgb(0x191b1c).into()
}

fn height(window: &Window) -> f32 {
    (f32::from(window.viewport_size().height) - REST).clamp(120., 230.)
}

/// How much height there is below it, above the footer.
pub(super) fn room_below(window: &Window) -> f32 {
    f32::from(window.viewport_size().height) - TOOLBAR - height(window) - FOOTER
}

impl StartWindow {
    pub(super) fn stage(&self, window: &Window, cx: &Context<Self>) -> impl IntoElement + use<> {
        let height = height(window);
        let recent = self.place_on_stage().map(|i| &self.data.recents[i]);
        let picture = recent.and_then(|it| self.pictures.get(&it.path));
        let (picture, problem) = match picture {
            Some(Ok(picture)) => (Some(picture), None),
            Some(Err(problem)) => (None, Some(problem.clone())),
            None => (None, None),
        };
        let is_missing = recent.is_some_and(|it| it.missing);
        let arrangement = div().flex_1().min_w_0().h_full().flex().flex_col();
        let arrangement = if let Some(problem) = problem.filter(|_| !is_missing) {
            let problem = widgets::text("stage-problem", problem);
            let problem = problem.max_w(px(420.)).text_center().text_color(soft());
            arrangement.items_center().justify_center().child(problem)
        } else {
            let picture = picture.cloned();
            let is_damaged = picture.as_ref().is_some_and(|it| it.is_damaged);
            let waves = self
                .waves
                .as_ref()
                .filter(|it| Some(&it.song) == self.stage.as_ref());
            let waves = waves.map(|it| it.lanes.clone()).unwrap_or_default();
            let lanes = canvas(
                |_, _, _| (),
                move |place, (), window, cx| paint(picture.as_deref(), &waves, place, window, cx),
            );
            let damaged = "The end of this song is damaged. Opening it keeps the damaged part in a separate file.";
            let damaged = widgets::text("stage-problem", damaged);
            let damaged = damaged.flex_none().pl(px(SIGNS)).pt(px(9.));
            arrangement
                .child(lanes.flex_1().min_h_0().w_full())
                .when(is_damaged, |it| {
                    it.child(damaged.text_size(px(12.)).text_color(theme::cycle()))
                })
        };
        div()
            .debug_selector(|| "stage".into())
            .flex_none()
            .h(px(height))
            .flex()
            .items_center()
            .bg(background())
            .border_b_1()
            .border_color(theme::border())
            .child(
                div()
                    .flex_none()
                    .w(px(292.))
                    .pl(px(24.))
                    .pr(px(12.))
                    .children(recent.map(|it| self.about(it, height < 190., window, cx))),
            )
            .child(arrangement.h(px(height - 18.)).mr(px(23.)))
    }

    /// Without much room the people are beside the button.
    fn about(&self, recent: &Recent, is_low: bool, window: &Window, cx: &Context<Self>) -> Div {
        let picture = self.pictures.get(&recent.path);
        let picture = picture.and_then(|it| it.as_ref().ok());
        let facts = match picture {
            _ if recent.missing => vec![(None, "Not found".into())],
            Some(picture) => picture.facts(),
            None => Vec::new(),
        };
        let facts = facts.into_iter().map(|(sign, text)| {
            div()
                .flex()
                .items_center()
                .gap_1()
                .children(sign.map(|sign| icon(sign, 14.5, soft())))
                .child(text)
        });
        let name = div()
            .id("stage-name")
            .relative()
            .w_full()
            .truncate()
            .text_size(px(if is_low { 24. } else { 30. }))
            .font_weight(FontWeight::BOLD)
            .tooltip(widgets::tip(recent.name.clone()));
        let name = widgets::findable(name, "stage-name", recent.name.clone());
        let space = |full: f32, low: f32| px(if is_low { low } else { full });
        let behind = background();
        let people = || self.people(recent, 26., behind);
        div()
            .flex()
            .flex_col()
            .items_start()
            .child(dim(recent.when.clone()))
            .child(name.mt(space(6., 1.)).child(recent.name.clone()))
            .child(
                div()
                    .mt(space(7., 2.))
                    .min_h(px(15.6))
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_x(px(9.))
                    .text_size(px(12.))
                    .text_color(soft())
                    .whitespace_nowrap()
                    .children(facts),
            )
            .when(!is_low, |it| it.children(people().map(|it| it.mt(px(17.)))))
            .child(
                div()
                    .mt(space(21., 8.))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(self.stage_button(recent, window, cx))
                    .when(is_low, |it| it.children(self.badges(recent, 26., behind))),
            )
    }

    fn stage_button(&self, recent: &Recent, window: &Window, cx: &Context<Self>) -> Stateful<Div> {
        let path = recent.path.clone();
        if recent.missing {
            return widgets::button("forget-stage", "Remove from List")
                .h(px(32.))
                .px(px(16.))
                .rounded(px(7.))
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.emit(StartEvent::Forget { path: path.clone() })
                }));
        }
        // The other sign stands on the button that Return presses now.
        let sign = if self.is_in_list(window) {
            "↩"
        } else {
            "⌘↩"
        };
        widgets::frame("open-stage", "Open")
            .h(px(32.))
            .px(px(16.))
            .gap(px(18.))
            .rounded(px(7.))
            .bg(theme::text())
            .text_color(theme::on(theme::text()))
            .font_weight(FontWeight::SEMIBOLD)
            .hover(|style| style.bg(gpui::white()))
            .cursor_pointer()
            .child(div().font_weight(FontWeight::MEDIUM).child(sign))
            .on_click(cx.listener(|this, _, _, cx| this.open_stage(cx)))
    }

    /// Whoever has been in this song, except the one who uses this Mac.
    pub(super) fn people(&self, recent: &Recent, size: f32, behind: Hsla) -> Option<Div> {
        let names: Vec<_> = match self.people_in(recent) {
            Some(people) => people.into_iter().map(|it| it.name).collect(),
            None => recent.shared_with.clone(),
        };
        if names.is_empty() {
            return None;
        }
        let with = format!("Shared with {}", names.join(", "));
        let row = div().w_full().flex().items_center().gap(px(9.));
        let row = row.children(self.badges(recent, size, behind));
        Some(row.when(names.len() <= MOST_PEOPLE, |row| {
            row.child(
                div()
                    .id("names")
                    .min_w_0()
                    .truncate()
                    .text_color(soft())
                    .tooltip(widgets::tip(with.clone()))
                    .child(with),
            )
        }))
    }

    pub(super) fn badges(&self, recent: &Recent, size: f32, behind: Hsla) -> Option<Stateful<Div>> {
        let people = self.people_in(recent)?;
        let names: Vec<_> = people.iter().map(|it| &*it.name).collect();
        let more = people.len().saturating_sub(MOST_PEOPLE);
        let badge = |badge: Div| badge.size(px(size)).text_size(px(size * 0.2 + 6.8));
        let badges = people.iter().take(MOST_PEOPLE).map(|it| {
            let badge = badge(it.badge());
            badge.when(it.online, |badge| {
                badge.relative().child(online_dot(size, behind))
            })
        });
        let row = div().id("people").flex_none().flex().gap_1();
        let row = row
            .children(badges)
            .when(more > 0, |row| row.child(badge(more_people(more))));
        (!names.is_empty()).then(|| row.tooltip(widgets::tip(names.join(", "))))
    }
}

/// On the lower right edge of a badge of this size, with a ring in the colour behind it.
fn online_dot(size: f32, behind: Hsla) -> Div {
    const DOT: f32 = 7.;
    const RING: f32 = DOT + 4.;
    let place = px(size * (0.5 + 0.5 * std::f32::consts::FRAC_1_SQRT_2) - RING / 2.);
    let dot = div().size(px(DOT)).rounded_full().bg(rgb(0x9fe26c));
    div()
        .absolute()
        .left(place)
        .top(place)
        .size(px(RING))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(behind)
        .group_hover(ROW, |it| it.bg(theme::card()))
        .child(dot)
}

fn more_people(count: usize) -> Div {
    let nobody = PersonData {
        id: [0; 16],
        name: String::new(),
        colour: rgb(0xaeb3b5).into(),
        you: false,
        online: false,
        together: false,
        voice: None,
        status: String::new(),
    };
    nobody.badge().child(format!("+{count}"))
}

impl Picture {
    fn facts(&self) -> Vec<(Option<Icon>, SharedString)> {
        let (slow, fast) = (bpm_text(self.tempo.0), bpm_text(self.tempo.1));
        let tempo = match slow == fast {
            true => format!("{slow} BPM"),
            false => format!("{slow}–{fast} BPM"),
        };
        let mut facts = vec![(Some(Icon::Metronome), tempo.into())];
        if let Some(key) = self.key {
            let mode = if key.is_minor() { "minor" } else { "major" };
            facts.push((None, format!("{} {mode}", key.tonic()).into()));
        }
        let seconds = self.seconds.round() as u64;
        let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
        let length = match hours {
            0 => format!("{minutes}:{seconds:02}"),
            _ => format!("{hours}:{minutes:02}:{seconds:02}"),
        };
        facts.push((Some(Icon::Clock), length.into()));
        let tracks = match self.tracks {
            1 => "1 track".into(),
            count => format!("{count} tracks"),
        };
        facts.push((Some(Icon::Tracks), tracks.into()));
        facts
    }
}

/// How many lanes there are in this room, and how high each one is. They fill it, also if there
/// are fewer tracks. If there are too many, the last lane makes room for a line of text.
fn lanes(tracks: usize, room: f32) -> (usize, f32) {
    let most = (room / LEAST_LANE) as usize;
    if tracks > most {
        return (most - 1, room / most as f32);
    }
    let count = tracks.max((room / LANE).ceil() as usize);
    (count, room / count as f32)
}

/// Each bar line, and its number if there is room for it.
fn bar_lines(bars: &Bars, end: Ticks, ticks_per_px: f64) -> Vec<(Ticks, Option<i64>)> {
    let mut lines = Vec::new();
    let mut bar = bars.get(0);
    while bar.start < end {
        let every = |distance| bars_between(bar.signature, distance, ticks_per_px);
        let is_numbered = bar.index % every(NUMBERS) == 0;
        lines.push((bar.start, is_numbered.then_some(bar.index + 1)));
        bar = bars.get((bar.index / every(LINES) + 1) * every(LINES));
    }
    lines
}

/// Without a picture there are only empty lanes.
fn paint(
    picture: Option<&Picture>,
    waves: &[Wave],
    place: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    let origin = place.origin + point(px(SIGNS), px(RULER));
    let area = Bounds::from_corners(origin, place.bottom_right());
    let tracks = picture.map_or(0, |it| it.tracks);
    let (count, height) = lanes(tracks, area.size.height.into());
    let top = |i: usize| area.top() + px(height) * i as f32;
    for i in 0..count {
        let lane = Bounds::new(
            point(area.left(), top(i)),
            size(area.size.width, px(height - 1.)),
        );
        let color = [rgb(0x101213), rgb(0x141617)][i % 2];
        window.paint_quad(fill(lane, color));
    }
    let Some(picture) = picture else { return };
    let ticks_per_px = picture.width as f64 / f64::from(area.size.width);
    for (tick, number) in bar_lines(&picture.bars, picture.width, ticks_per_px) {
        let x = window.pixel_snap(area.left() + px((tick as f64 / ticks_per_px) as f32));
        let strength = if number.is_some() { 0x23 } else { 0x0f };
        let line =
            Bounds::from_corners(point(x, area.top() - px(5.)), point(x + px(1.), top(count)));
        window.paint_quad(fill(line, gpui::white().opacity(strength as f32 / 255.)));
        if let Some(number) = number {
            let at = point(x + px(5.), place.top());
            text(number.to_string(), at, area.right(), window, cx);
        }
    }
    for (i, lane) in picture.lanes.iter().take(count).enumerate() {
        let left = point(place.left(), top(i));
        let lane_area = Bounds::from_corners(left, point(area.right(), top(i + 1)));
        paint_lane(lane, waves.get(i), lane_area, window, cx);
    }
    if tracks > count {
        let more = format!("and {} more tracks", tracks - count);
        text(
            more,
            point(area.left(), top(count)),
            area.right(),
            window,
            cx,
        );
    }
    if picture.playhead <= picture.width {
        let x = area.left() + px((picture.playhead as f64 / ticks_per_px) as f32);
        paint_playhead(x, place, window);
    }
}

fn paint_playhead(x: Pixels, place: Bounds<Pixels>, window: &mut Window) {
    let line = Bounds::from_corners(
        point(x - px(0.75), place.top() + px(1.)),
        point(x + px(0.75), place.bottom()),
    );
    window.paint_quad(fill(line, theme::playhead()));
    paint_playhead_handle(point(x, place.top() + px(RULER)), window);
}

/// Its sign, and its regions with their notes and waves.
fn paint_lane(
    lane: &Lane,
    wave: Option<&Wave>,
    area: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    let height = f32::from(area.size.height) - GAP;
    let side = height.min(20.);
    let sign = Bounds::new(
        area.origin + point(px(20. - side), px((height - side) / 2.)),
        size(px(side), px(side)),
    );
    window.paint_quad(fill(sign, lane.color).corner_radii(px(side / 5.)));
    if height >= 14. - GAP {
        let shape = icon_of(lane.kind);
        let (data, still) = (shape.svg().as_bytes(), TransformationMatrix::unit());
        let color = theme::on(lane.color);
        // Fails only if the icon is not valid, which a test makes sure of.
        let _ = window.paint_svg(
            sign.dilate(px(-2.)),
            shape.path().into(),
            Some(data),
            still,
            color,
            cx,
        );
    }
    let left = area.left() + px(SIGNS);
    let width = area.right() - left;
    let strip = (height / 4.).min(3.);
    let room = height - strip - 1.;
    let thickness = (room * 0.11).clamp(0.5, 2.);
    for region in &lane.regions {
        let from = left + width * region.from;
        let to = (left + width * region.to - px(GAP)).max(from + px(0.5));
        let body = Bounds::new(point(from, area.top()), size(to - from, px(height)));
        let round = |radius: f32| px(radius).min(body.size.width / 2.);
        window.paint_quad(fill(body, region.colors.body).corner_radii(round(2.)));
        let title = Bounds::new(body.origin, size(body.size.width, px(strip)));
        window.paint_quad(fill(title, region.colors.title).corner_radii(round(1.)));
        for [start, end, middle] in &region.notes {
            let start = (left + width * *start).max(from + px(0.5));
            let end = (left + width * *end - px(0.5)).min(to - px(0.5));
            let note = Bounds::new(
                point(
                    start,
                    area.top() + px(strip + 0.5 + (room - thickness) * middle),
                ),
                size((end - start).max(px(0.5)), px(thickness)),
            );
            window.paint_quad(fill(note, region.colors.wave).corner_radii(px(0.45)));
        }
        if let Some(wave) = wave {
            let lanes = (left, width);
            let place = Bounds::from_corners(
                point(from, area.top() + px(strip + 0.5)),
                point(to, area.top() + px(height - 0.5)),
            );
            paint_wave(wave, lanes, place, region.colors.wave, window);
        }
    }
}

/// The part of `wave` in `place`. All of it is as wide as the `lanes`.
fn paint_wave(
    wave: &Wave,
    (left, width): (Pixels, Pixels),
    place: Bounds<Pixels>,
    color: Hsla,
    window: &mut Window,
) {
    let pixel = px(1. / window.scale_factor());
    let column = |x: Pixels| ((x - left) / width * waves::COLUMNS as f32).max(0.) as usize;
    let (middle, half) = (place.center().y, place.size.height / 2.);
    let mut x = window.pixel_snap(place.left());
    while x < place.right() {
        let last = column(x + pixel).clamp(1, wave.len());
        let columns = &wave[column(x).min(last - 1)..last];
        if let Some((low, high)) = waves::extremes(columns.iter().flatten().copied()) {
            let (top, bottom) = (middle - half * high, middle - half * low);
            let height = (bottom - top).max(pixel);
            let bar = Bounds::new(point(x, top), size(pixel, height));
            window.paint_quad(fill(bar, color));
        }
        x += pixel;
    }
}

/// Small, and only if it ends before `right`.
fn text(text: String, at: Point<Pixels>, right: Pixels, window: &mut Window, cx: &mut App) {
    let mut style = window.text_style();
    style.color = rgb(0xbec2c4).into();
    style.font_features = widgets::even_digits();
    let run = style.to_run(text.len());
    let line = (window.text_system()).shape_line(text.into(), px(11.), &[run], None);
    if at.x + line.width <= right {
        let _ = line.paint(at, px(14.), TextAlign::Left, None, window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::presenters::support::Rig;
    use moss_project_model::{Bpm, KeySignature, TICKS_PER_WHOLE as BAR, TimeSignature, TrackKind};

    #[test]
    fn what_there_is_to_know_about_a_song() {
        let mut rig = Rig::new("Sam");
        let facts = |rig: &Rig| {
            let facts = Picture::of(rig.project(), None).facts();
            let facts: Vec<_> = facts.iter().map(|it| it.1.to_string()).collect();
            facts.join(", ")
        };
        assert_eq!(facts(&rig), "120 BPM, 0:00, 0 tracks");
        rig.edit(|e| {
            let track = e.add_track(TrackKind::Instrument, "Keys", None)?;
            e.add_midi_clip(track, 0, 32 * BAR, "")?;
            e.set_key(0, KeySignature::new(-1, true), false)?;
            e.set_bpm(Bpm::new(96.).unwrap())
        })
        .unwrap();
        assert_eq!(facts(&rig), "96 BPM, D minor, 1:20, 1 track");
        rig.edit(|e| {
            let track = e.project().tracks_in_order()[0].id;
            e.add_midi_clip(track, 32 * BAR, 1_500 * BAR, "")?;
            e.set_key(0, KeySignature::new(3, false), false)?;
            e.add_tempo_point(BAR, Bpm::new(92.5))
        })
        .unwrap();
        assert_eq!(facts(&rig), "92.5–96 BPM, A major, 1:06:15, 1 track");
    }

    #[test]
    fn lanes_shrink_until_the_last_one_makes_room_for_words() {
        // Fewer tracks leave empty lanes below them.
        for tracks in [0, 1, 8] {
            assert_eq!(lanes(tracks, 192.), (8, 24.));
        }
        assert_eq!(lanes(16, 192.), (16, 12.));
        assert_eq!(lanes(32, 192.), (32, 6.));
        assert_eq!(lanes(40, 192.), (31, 6.));
        // In a low window.
        let (count, height) = lanes(3, 82.);
        assert_eq!((count, height * count as f32), (4, 82.));
        assert_eq!(lanes(40, 82.).0, 12);
    }

    #[test]
    fn bar_lines_and_numbers_keep_their_distance() {
        let mut bars = Bars::default();
        let numbers = |bars: &Bars, count: i64| {
            let end = count * BAR;
            let lines = bar_lines(bars, end, end as f64 / 633.);
            let numbers: Vec<_> = lines.iter().filter_map(|it| it.1).collect();
            (lines.len(), numbers)
        };
        assert_eq!(numbers(&bars, 32), (32, vec![1, 5, 9, 13, 17, 21, 25, 29]));
        assert_eq!(numbers(&bars, 8), (8, (1..=8).collect()));
        assert_eq!(numbers(&bars, 64).1, [1, 9, 17, 25, 33, 41, 49, 57]);
        let (lines, numbers_of_many) = numbers(&bars, 3_000);
        assert!(lines <= 80 && numbers_of_many.len() <= 11);
        // Bars that are half as long count twice.
        bars.set(16 * BAR, TimeSignature::new(2, 4));
        assert_eq!(numbers(&bars, 32), (48, vec![1, 5, 9, 13, 17, 25, 33, 41]));
    }
}
