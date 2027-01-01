//! The page Mapping: all samples on their keys and velocities above a keyboard, and the one that is
//! open with the recordings that take turns with it.

use super::*;
use family::live::Picture;
use moss_project_session::sampler::View;

/// The sample that is open, and the recordings that take turns with it.
pub(super) fn frames(layout: Layout) -> [Frame; 2] {
    Layout::split(layout.knobs(), Some([530., 338.]))
}

pub(super) fn stage(_: &Panel, _: Layout, _: &Context<Panel>) -> Div {
    div()
}

pub(super) fn cards(_: &Panel, _: Layout, _: &Context<Panel>) -> Div {
    div()
}

/// Whether a zone or a key is brighter or darker now.
pub(super) fn is_new(old: &View, now: &View) -> bool {
    old.voices != now.voices
}

pub(super) fn pictures(_: &Shown, _: &View, _: Layout) -> Vec<Picture> {
    Vec::new()
}

pub(super) fn words(_: &Shown, _: Layout) -> Vec<(Frame, Div)> {
    Vec::new()
}
