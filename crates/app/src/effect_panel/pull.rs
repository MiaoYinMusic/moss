//! A point in a picture that turns one knob or two.

use crate::widgets::parameters::{Handle, Movement};
use gpui::px;

/// Something in a picture that a hand pulls. Each of the two ways can turn a knob, over its whole
/// range within so many points.
pub(super) struct Pull {
    key: String,
    ids: Vec<u16>,
    ways: [Option<(u16, f32)>; 2],
}

impl Pull {
    /// To the right and up, the value grows.
    pub(super) fn new(key: String, across: Option<(u16, f32)>, up: Option<(u16, f32)>) -> Self {
        let ways = [across, up.map(|(id, travel)| (id, -travel))];
        let ids = ways.iter().flatten().map(|way| way.0).collect();
        Self { key, ids, ways }
    }
}

impl Handle for Pull {
    fn key(&self) -> String {
        self.key.clone()
    }
    fn ids(&self) -> &[u16] {
        &self.ids
    }
    fn drag(&self) -> Box<Movement> {
        let ways = self.ways;
        let mut units = [None; 2];
        Box::new(move |params, delta, _, held| {
            let mut turns = held.to_vec();
            for ((way, unit), delta) in ways.iter().zip(&mut units).zip([delta.x, delta.y]) {
                let Some((id, travel)) = *way else { continue };
                if delta == px(0.) && unit.is_none() {
                    continue;
                }
                let knob = params.parameter(id);
                let from = unit.unwrap_or_else(|| knob.to_unit(params.value(id)));
                let to = (from + f64::from(delta / px(travel))).clamp(0., 1.);
                *unit = Some(to);
                turns.retain(|turn| turn.0 != id);
                turns.push((id, knob.from_unit(to)));
            }
            turns
        })
    }
}
