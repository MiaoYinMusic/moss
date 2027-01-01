use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::{Arc, Weak};

use gpui::{Bounds, Div, Hsla, Pixels, canvas, div, fill, point, px, size};
use moss_media_files::Peaks;
use moss_project_session::FileState;

use super::*;
use crate::timeline::paint::colors;
use crate::widgets::editor_paint::at_least_a_pixel;
use crate::{widgets, widgets::theme};

pub(super) fn colour(project: &Project, id: TrackId) -> Hsla {
    project
        .track(id)
        .map_or_else(theme::text_dim, |t| colors(t.created, t.colour, false).wave)
}

fn ink(project: &Project, audio: &AudioFile) -> Hsla {
    let region = audio
        .regions
        .iter()
        .filter_map(|&id| project.clip(id))
        .find(|c| {
            !c.muted
                && (c.chosen.is_none()
                    || project.sections(c).iter().any(|part| {
                        project
                            .recording(part.source)
                            .is_some_and(|r| r.file == audio.file)
                    }))
        });
    let sampler = audio
        .zones
        .first()
        .and_then(|&id| project.zone(id))
        .and_then(|(slot, _)| project.slot(slot));
    region
        .map(|c| c.track)
        .or_else(|| sampler.map(|s| s.track))
        .map_or_else(theme::text_dim, |id| colour(project, id))
}

type WaveKey = (FileHash, Range<u64>, usize);

struct Columns {
    source: Weak<Peaks>,
    bars: Vec<(f32, f32, bool)>,
}

#[derive(Default)]
pub(super) struct Waves {
    // A scrolled-away row must not keep the full peaks of a recording in memory.
    cache: RefCell<HashMap<WaveKey, Rc<Columns>>>,
    pub bounds: Rc<Cell<Bounds<Pixels>>>,
}

impl Waves {
    pub fn clear(&self) {
        self.cache.borrow_mut().clear();
    }

    fn columns(
        &self,
        audio: &AudioFile,
        peaks: &Arc<Peaks>,
        frames: u64,
        range: Range<u64>,
        width: usize,
    ) -> Rc<Columns> {
        let mut cache = self.cache.borrow_mut();
        let key = (audio.file, range.clone(), width);
        let source = Arc::downgrade(peaks);
        if let Some(columns) = cache.get(&key)
            && source.ptr_eq(&columns.source)
        {
            return columns.clone();
        }
        let length = range.end.saturating_sub(range.start);
        // The invented peaks of the demo have a lower rate.
        let rate = peaks.frames() as f64 / frames.max(1) as f64;
        let level = peaks.level_for((length as f64 * rate) as usize / width);
        let at = |i: usize| range.start + (length as f64 * i as f64 / width as f64) as u64;
        let mut heard = audio.heard.iter().peekable();
        let bars = (0..width)
            .map(|i| {
                let start = at(i);
                let end = at(i + 1).max(start + 1);
                while heard.peek().is_some_and(|r| r.end <= start) {
                    heard.next();
                }
                let used = heard.peek().is_some_and(|r| r.start < end);
                let block = (start as f64 * rate) as usize..(end as f64 * rate).ceil() as usize;
                let (lo, hi) = peaks.range(level, block);
                (lo, hi, used)
            })
            .collect();
        let columns = Rc::new(Columns { source, bars });
        cache.insert(key, columns.clone());
        columns
    }

    pub fn draw(&self, row: &Row, w: &Workspace, range: Range<u64>, width: usize) -> Div {
        let file = row.audio.file;
        let area = div()
            .relative()
            .size_full()
            .rounded(px(4.))
            .overflow_hidden()
            .bg(theme::lcd());
        let label = |text: String| {
            div()
                .w_full()
                .text_size(px(11.))
                .text_center()
                .truncate()
                .child(text)
        };
        match w.file_state(file) {
            FileState::Missing if w.is_with_others(file) => {
                return area
                    .flex()
                    .items_center()
                    .child(label(t!("With {who}", who = row.who)));
            }
            FileState::Missing | FileState::Damaged | FileState::Unsupported(_) => {
                return area.child(canvas(|_, _, _| (), |b, _, w, _| dashed(b, w)).size_full());
            }
            FileState::Downloading(done) => {
                let text = t!(
                    "Receiving {percent}%",
                    percent = format_args!("{:.0}", done * 100.)
                );
                return area
                    .flex()
                    .flex_col()
                    .justify_center()
                    .gap_1()
                    .child(label(text))
                    .child(widgets::progress(done));
            }
            _ => {}
        }
        let session = w.session();
        let peaks = w
            .peaks(file)
            .or_else(|| session.file_overview(file).map(|o| o.peaks.clone()));
        let Some(peaks) = peaks else { return area };
        let frames = session.file_frames(file).unwrap_or(row.audio.frames);
        let columns = self.columns(&row.audio, &peaks, frames, range.clone(), width);
        let colour = ink(session.project(), &row.audio);
        let position = session
            .listening()
            .filter(|p| p.file == file)
            .and_then(|p| p.frame)
            .filter(|at| range.contains(at))
            .map(|at| (at - range.start) as f32 / (range.end - range.start) as f32);
        area.child(
            canvas(
                |_, _, _| (),
                move |bounds, _, window, _| paint(bounds, &columns, colour, position, window),
            )
            .size_full(),
        )
    }
}

fn paint(b: Bounds<Pixels>, columns: &Columns, ink: Hsla, position: Option<f32>, w: &mut Window) {
    let step = b.size.width / columns.bars.len() as f32;
    let y = |value: f32| b.center().y - b.size.height * (0.48 * value.clamp(-1., 1.));
    for (i, &(lo, hi, used)) in columns.bars.iter().enumerate() {
        let origin = point(b.left() + step * i as f32, y(hi));
        let height = (y(lo) - y(hi)).max(px(1.));
        let color = if used { ink } else { theme::text_dim() };
        // A column can be a little narrower than a point.
        let column = at_least_a_pixel(w, Bounds::new(origin, size(step, height)));
        w.paint_quad(fill(column, color));
    }
    if let Some(fraction) = position {
        let origin = point(b.left() + b.size.width * fraction, b.top());
        w.paint_quad(fill(
            Bounds::new(origin, size(px(1.), b.size.height)),
            theme::playhead(),
        ));
    }
}

fn dashed(b: Bounds<Pixels>, w: &mut Window) {
    for y in [b.top(), b.bottom() - px(1.)] {
        for x in (0..f32::from(b.size.width) as usize).step_by(5) {
            let at = point(b.left() + px(x as f32), y);
            w.paint_quad(fill(
                Bounds::new(at, size(px(3.), px(1.))),
                theme::outline(),
            ));
        }
    }
    for x in [b.left(), b.right() - px(1.)] {
        for y in (0..f32::from(b.size.height) as usize).step_by(5) {
            let at = point(x, b.top() + px(y as f32));
            w.paint_quad(fill(
                Bounds::new(at, size(px(1.), px(3.))),
                theme::outline(),
            ));
        }
    }
}

#[cfg(test)]
#[gpui::test]
fn each_column_is_there_on_every_display(cx: &mut gpui::TestAppContext) {
    struct Wave(Rc<Columns>);
    impl gpui::Render for Wave {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let columns = self.0.clone();
            let paint = move |bounds: Bounds<Pixels>, (), window: &mut Window, _: &mut App| {
                paint(bounds, &columns, gpui::white(), None, window);
            };
            // The columns are for a whole number of points, which the place is not always.
            canvas(|_, _, _| (), paint).w(px(217.)).h(px(40.))
        }
    }
    let columns = Rc::new(Columns {
        source: Weak::new(),
        bars: vec![(-0.5, 0.5, true); 218],
    });
    let (_, cx) = cx.add_window_view(|_, _| Wave(columns));
    for scale in [1., 1.25, 1.5, 2.] {
        let window = cx.window_handle();
        cx.simulate_window_scale_factor_change(window, scale);
        cx.run_until_parked();
        let quads = cx.update(|window, _| window.painted_quads());
        let there = quads.iter().filter(|quad| quad.bounds.size.width.0 >= 1.);
        assert_eq!(there.count(), 218, "at {scale}");
    }
}
