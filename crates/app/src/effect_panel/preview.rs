use super::*;
use moss_project_model::SlotId;
use std::sync::Arc;

pub struct SamplePreview {
    pub slot: SlotId,
    pub name: String,
    pub seconds: Option<f64>,
    pub columns: Arc<[(f32, f32)]>,
    pub invalid: bool,
}

impl SamplePreview {
    pub fn new(slot: SlotId, name: String) -> Self {
        Self {
            slot,
            name,
            seconds: None,
            columns: Arc::default(),
            invalid: false,
        }
    }

    pub(super) fn wave(&self, empty: bool) -> Div {
        let columns = self.columns.clone();
        let duration = self
            .seconds
            .map_or_else(|| "…".into(), |s| format!("{s:.3} s"));
        let label = if self.invalid {
            t!("Cannot import {file}", file = self.name)
        } else {
            t!(
                "Preview   ·   {file}    {duration}    ·    Drop to load",
                file = self.name,
                duration
            )
        };
        let height = if empty { 349. } else { 209. };
        area(10., 76., 878., height)
            .debug_selector(|| "sample-preview".into())
            .bg(theme::lcd())
            .rounded(px(6.))
            .border_1()
            .border_color(theme::accent())
            .text_color(theme::text())
            .text_size(px(12.))
            .overflow_hidden()
            .child(area(12., 6., 854., 22.).child(label))
            .child(
                area(0., 30., 878., height - 37.).child(
                    canvas(
                        |_, _, _| (),
                        move |b, _, w, _| {
                            for (i, &(lo, hi)) in columns.iter().enumerate() {
                                let at =
                                    point(b.left() + px(i as f32), b.center().y - px(hi * 57.));
                                w.paint_quad(gpui::fill(
                                    Rect::new(at, size(px(1.), px((hi - lo) * 57. + 1.))),
                                    theme::accent(),
                                ));
                            }
                        },
                    )
                    .size_full(),
                ),
            )
    }
}

impl Panels {
    pub fn show_sample(&self, mut preview: Option<SamplePreview>, cx: &mut App) {
        for f in &self.stack {
            let target = preview.as_ref().is_some_and(|v| v.slot.raw() == f.slot);
            if target || f.panel.read(cx).preview.is_some() {
                f.panel.update(cx, |p, cx| {
                    p.preview = if target { preview.take() } else { None };
                    cx.notify();
                });
            }
        }
    }

    #[cfg(test)]
    pub fn preview<'a>(&'a self, cx: &'a App) -> Option<&'a SamplePreview> {
        self.stack
            .iter()
            .find_map(|f| f.panel.read(cx).preview.as_ref())
    }
}
