//! Describe a file or region being dragged over a Sampler.

use super::*;
use moss_project_model::SlotId;

pub struct SamplePreview {
    pub slot: SlotId,
    pub name: String,
    pub invalid: bool,
}

impl SamplePreview {
    pub fn new(slot: SlotId, name: String) -> Self {
        Self {
            slot,
            name,
            invalid: false,
        }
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
