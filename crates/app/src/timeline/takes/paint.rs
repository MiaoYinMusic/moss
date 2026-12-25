//! Draws take folders: what a comp is made of, and a lane for each take.

use gpui::{Bounds, Hsla, Pixels, point, px, size};
use moss_project_model::{Choice, Clip, Section, TakeFolder, Ticks, Track, gain_of};

use crate::project_window::workspace::Workspace;
use crate::timeline::paint::{Body, Painter};
use crate::timeline::takes::{Button, NAME_HEIGHT, TAKE_HEIGHT, buttons, piece, speaker};
use crate::timeline::waveform::Waveform;
use crate::timeline::{Gesture, Timeline};
use crate::widgets::icons::Icon;
use crate::widgets::theme::{self, TrackColors};

/// What a region with takes plays: as it is, or as it would be after the drag that
/// is going on.
pub fn sections(t: &Timeline, w: &Workspace, clip: &Clip, cx: &gpui::App) -> Vec<Section> {
    match &t.gesture {
        Some(Gesture::Swipe(swipe)) if swipe.clip == clip.id => {
            if let Some(choice) = swipe.whole_take(t.takes.quick_swipe) {
                let mut preview = clip.clone();
                if let Some(chosen) = &mut preview.chosen {
                    chosen.choice = choice;
                }
                return w.project().sections(&preview);
            }
            let strokes = t.strokes(swipe, cx);
            w.project().sections_with(clip, &strokes)
        }
        _ => w.project().sections(clip),
    }
}

/// The part of a region, or of the lane of a take, that plays this piece of it.
fn part(body: &Body, piece: &Clip, shift: Ticks) -> Bounds<Pixels> {
    let x = |tick: Ticks| body.lanes.left() + px(body.viewport.x_of((tick + shift) as f64));
    let (left, right) = (x(piece.start), x(piece.end()));
    Bounds::from_corners(
        point(left, body.bounds.top()),
        point(right, body.bounds.bottom()),
    )
}

/// The notes or the waveform of a piece, `shift` later than it lies. Nothing if its file is
/// not here.
fn sound(
    t: &Timeline,
    w: &Workspace,
    body: &Body,
    piece: &Clip,
    shift: Ticks,
    ink: Hsla,
    p: &mut Painter,
) {
    let project = w.project();
    let bounds = part(body, piece, shift);
    if !bounds.intersects(&body.visible) {
        return;
    }
    let Some(recording) = project.recording(piece.source) else {
        let start = piece.start + shift;
        return Body {
            bounds,
            ink,
            ..*body
        }
        .notes_of(project, piece, start, p);
    };
    let Some(peaks) = w.peaks(recording.file) else {
        return;
    };
    let has_flex = (project.track(piece.track)).is_some_and(|track| track.flex.is_some());
    let flex = has_flex.then(|| project.flex(piece.source));
    let columns = p.column_ticks(t);
    let wave = Waveform::recording(&peaks, recording, piece, flex.as_ref(), columns);
    let (start, end) = (piece.start + shift, piece.end() + shift);
    let gain = gain_of(w.session().region_gain(piece));
    Body {
        bounds,
        ink,
        ..*body
    }
    .wave(wave.at_pass(start), start, end, gain, p);
}

/// The waveforms of all parts in one pass of a region, with the seams between them.
pub fn comp(
    t: &Timeline,
    w: &Workspace,
    body: &Body,
    clip: &Clip,
    sections: &[Section],
    shift: Ticks,
    p: &mut Painter,
) {
    for section in sections {
        let piece = piece(clip, section);
        sound(t, w, body, &piece, shift, body.ink, p);
        let bounds = part(body, &piece, shift);
        let edges = [
            (bounds.left(), section.start > clip.source_start),
            (bounds.right(), section.end < clip.source_end),
        ];
        for (x, is_seam) in edges {
            if is_seam && body.visible.left() < x && x < body.visible.right() {
                let (top, bottom) = (body.bounds.top(), body.bounds.bottom());
                p.vertical_line(x, top, bottom, theme::window().opacity(0.8));
            }
        }
    }
}

/// The buttons in the title of a take folder. The name before them is cut off.
pub fn title_buttons(t: &Timeline, clip: &Clip, title: Bounds<Pixels>, ink: Hsla, p: &mut Painter) {
    let buttons = buttons(title, clip.kind);
    // The others are at the right end, the last one leftmost.
    if let Some((_, last)) = buttons.last().filter(|_| buttons.len() > 1) {
        p.cover_labels(Bounds::from_corners(last.origin, title.bottom_right()));
    }
    for (button, bounds) in buttons {
        let (icon, size) = match button {
            Button::Triangle if t.shows_takes(clip.id) => (Icon::TriangleDown, 11.0),
            Button::Triangle => (Icon::TriangleRight, 11.0),
            Button::Menu => (Icon::Chevron, 13.0),
            Button::QuickSwipe => (Icon::Swipe, 13.0),
        };
        let is_off = button == Button::QuickSwipe && !t.takes.quick_swipe;
        let color = if is_off { ink.opacity(0.4) } else { ink };
        p.icon(icon, bounds.center(), size, title, color);
    }
}

/// A lane for each take below an open folder, the newest first.
#[expect(clippy::too_many_arguments, reason = "all of it is known already")]
pub fn lanes(
    t: &Timeline,
    w: &Workspace,
    clip: &Clip,
    folder: &TakeFolder,
    sections: &[Section],
    row: usize,
    (track, colors): (&Track, TrackColors),
    p: &mut Painter,
) {
    // There is no room on another track while the region is dragged there.
    if t.takes_height(row) < folder.takes.len() as f32 * TAKE_HEIGHT {
        return;
    }
    let project = w.project();
    let area = t.areas.lanes;
    let shows_people = project.people().len() > 1;
    // Clip earlier labels once for the whole stack, before adding its own.
    let mut stack = t.take_bounds(clip, row, 0);
    stack.size.height = px(folder.takes.len() as f32 * TAKE_HEIGHT);
    if !stack.intersects(&area) {
        return;
    }
    p.cover_labels(stack.intersect(&area));
    for (index, take) in folder.takes.iter().rev().enumerate() {
        let lane = t.take_bounds(clip, row, index);
        let visible = lane.intersect(&area);
        if visible.size.width <= px(0.0) || visible.size.height <= px(0.0) {
            continue;
        }
        p.rect(visible, theme::window());
        let audition = w.session().auditioned_take();
        let audition = audition.filter(|a| (a.clip, a.take) == (clip.id, take.id));
        let (first, last) = (
            take.start.max(clip.source_start),
            take.end.min(clip.source_end),
        );
        if first >= last {
            continue;
        }
        let all = Section {
            start: first,
            end: last,
            source: take.source,
            take: Some(take.id),
        };
        let bounds = Bounds::from_corners(
            point(lane.left(), lane.top() + px(NAME_HEIGHT)),
            lane.bottom_right() - point(px(0.0), px(1.0)),
        );
        let body = Body {
            visible,
            bounds,
            lanes: area,
            viewport: &t.viewport,
            ink: colors.wave,
            title: theme::text(),
        };
        // What is not chosen stays in the dark.
        let mut dim = colors.body;
        dim.l *= 0.62;
        let whole = piece(clip, &all);
        let material = part(&body, &whole, 0);
        let from_top = |bounds: Bounds<Pixels>| {
            Bounds::from_corners(point(bounds.left(), lane.top()), bounds.bottom_right())
        };
        p.rect(from_top(material).intersect(&area), dim);

        let chosen = sections
            .iter()
            .filter(|section| section.take == Some(take.id));
        let mut is_chosen = clip.chosen.map(|it| it.choice) == Some(Choice::Take(take.id));
        let mut at = first;
        for section in chosen {
            is_chosen = true;
            let before = Section {
                start: at,
                end: section.start,
                ..all
            };
            at = section.end;
            if before.start < before.end {
                let ink = colors.wave.opacity(0.45);
                sound(t, w, &body, &piece(clip, &before), 0, ink, p);
            }
            let piece = piece(clip, section);
            let full = from_top(part(&body, &piece, 0));
            if !full.intersects(&area) {
                continue;
            }
            let bounds = full.intersect(&area);
            let mut bright = colors.body;
            bright.l += 0.1;
            p.rect(bounds, bright);
            p.rect(
                Bounds::new(bounds.origin, size(bounds.size.width, px(2.0))),
                colors.wave,
            );
            sound(t, w, &body, &piece, 0, colors.wave, p);
            for x in [full.left(), full.right()] {
                if area.left() <= x && x < area.right() {
                    p.vertical_line(x, lane.top(), bounds.bottom(), colors.wave);
                }
            }
        }
        let rest = Section { start: at, ..all };
        if rest.start < rest.end {
            let ink = colors.wave.opacity(0.45);
            sound(t, w, &body, &piece(clip, &rest), 0, ink, p);
        }

        let ink = if is_chosen {
            theme::text()
        } else {
            theme::text_dim()
        };
        let mut left = visible.left() + px(6.0);
        if let Some(button) = speaker(visible, lane.top()) {
            let ink = match audition {
                Some(a) if a.is_playing => {
                    p.rounded(button.intersect(&visible), 4.0, theme::accent());
                    theme::on(theme::accent())
                }
                Some(_) => theme::accent(),
                None => ink,
            };
            p.icon(Icon::Speaker, button.center(), 14.0, visible, ink);
            left = button.right() + px(2.0);
        }
        let author = (shows_people && take.author != w.me()).then(|| w.colour_of(take.author));
        if let Some(Some(color)) = author
            && left + px(6.0) <= visible.right()
        {
            let middle = lane.top() + px(NAME_HEIGHT / 2.0 + 1.0);
            p.rounded(
                Bounds::new(point(left, middle - px(3.0)), size(px(6.0), px(6.0))),
                3.0,
                color,
            );
            left += px(10.0);
        }
        let name = match take.name.is_empty() {
            true => track.name.clone(),
            false => take.name.clone(),
        };
        p.label(name, point(left, lane.top() + px(0.5)), visible, ink);
        p.horizontal_line(
            lane.bottom() - px(1.0),
            visible.left(),
            visible.right(),
            theme::border(),
        );
        if audition.is_some_and(|a| a.is_playing) {
            let pixel = px(p.device_pixel);
            for x in [visible.left(), visible.right() - pixel] {
                p.vertical_line(x, visible.top(), visible.bottom(), theme::accent());
            }
            for y in [visible.top(), visible.bottom() - pixel] {
                p.horizontal_line(y, visible.left(), visible.right(), theme::accent());
            }
        }
    }
}
