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

    fn wave(&self, empty: bool) -> Div {
        let columns = self.columns.clone();
        let duration = self
            .seconds
            .map_or_else(|| "…".into(), |s| format!("{s:.3} s"));
        let label = if self.invalid {
            format!("Cannot import {}", self.name)
        } else {
            format!(
                "Preview   ·   {}    {duration}    ·    Drop to load",
                self.name
            )
        };
        let height = if empty { 349. } else { 209. };
        area(10., 76., 878., height)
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

pub(super) fn layer(
    frame: gpui::Stateful<Div>,
    f: &Floating,
    preview: Option<&SamplePreview>,
    cx: &Context<Panels>,
) -> gpui::Stateful<Div> {
    if f.effect != Face::Instrument(Instrument::Sampler) {
        return frame;
    }
    frame
        .on_drop(cx.listener(|_, files: &gpui::ExternalPaths, _, cx| {
            cx.emit(PanelEvent::DropSamples(files.clone()))
        }))
        .children(
            preview
                .filter(|v| v.slot.raw() == f.slot)
                .map(|view| view.wave(f.panel.read(cx).data.zones.is_empty())),
        )
}
