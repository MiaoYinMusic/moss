//! The page Modulation: how far each source moves each part of the sound, and the two LFOs and the
//! envelope among them.

use super::*;
use family::live::Picture;
use moss_project_session::sampler::View;

/// LFO 1, LFO 2 and Mod Env.
pub(super) fn frames(layout: Layout) -> [Frame; 3] {
    Layout::split(layout.knobs(), None)
}

pub(super) fn stage(_: &Panel, _: Layout, _: &Context<Panel>) -> Div {
    div()
}

pub(super) fn cards(_: &Panel, _: Layout, _: &Context<Panel>) -> Div {
    div()
}

/// Whether a dot is at another place now.
pub(super) fn is_new(old: &View, now: &View) -> bool {
    (old.envelopes[2], old.lfos) != (now.envelopes[2], now.lfos)
}

pub(super) fn pictures(_: &Shown, _: &View, _: Layout) -> Vec<Picture> {
    Vec::new()
}
