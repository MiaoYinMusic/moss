//! What stands on the strike: the grips of Sweep, Hold and Decay, and the names of the layers with
//! their values, which a hand pulls up and down.

use super::live::{Beat, LEFT, OF_DECAY, PALE, SPAN, TIME, WIDE, strike_at};
use super::*;
use parts::look::{AROUND_BARS, Way, grip_at, name, name_to_pull};
use parts::tags::{Side, names};
use pull::Pull;

/// The values beside the layers have the color of their layer.
const OF_STRIKE: u32 = 0x6ed6b6;
const OF_NOISE: u32 = 0x81dea0;
const OF_ROOM: u32 = 0xa9df7f;

/// Nothing while the strike of another pad is still seen, or if there is no room for one.
pub(super) fn grips(panel: &Panel, layout: Layout, cx: &Context<Panel>) -> Option<Div> {
    let params = panel.parameters.read(cx);
    let (_, live) = panel.family.as_ref()?;
    let shown = live.read(cx).shown();
    let values = shown.values;
    let scale = |name| shown.scale(name);
    let (strike, plan) = panel.own::<Beat>(cx).seen(&shown, layout)?;
    if strike.pad != chosen(panel.open) {
        return None;
    }
    let ids = knobs_of_pad(strike.pad);
    let id = |of: Of| ids[of as usize];
    let value = |of: Of| values[&id(of)];
    let seconds = f64::from(scale(TIME));
    let place = |at: f64| px(LEFT + WIDE * (at.min(seconds) / seconds) as f32);
    let time = move |at: Pos| f64::from((at.x - px(LEFT)) / px(WIDE)) * seconds;
    let axis = px(plan.axis);
    let attack = value(Of::Attack);
    let start = (attack + value(Of::Hold)) * 0.001;

    let is_off = Beat::is_off(strike, &shown);
    let mut grips = Vec::new();
    let mut words = Vec::new();
    let mut taken = Vec::new();
    if let Some([top, foot]) = plan.pitch.filter(|_| !is_off)
        && let Some(first) = strike.sweep_with(values)
    {
        let [above, under] = SPAN.map(scale);
        let step = (foot - top) / (above + under);
        let at = point(px(LEFT), px(foot - (first as f32 + under) * step));
        let (id, before) = (id(Of::Sweep), value(Of::Sweep));
        let turn = move |to: Pos| vec![(id, before + f64::from((at.y - to.y) / px(step)))];
        let pull = Pull::to("strike-sweep".into(), vec![id], at, turn);
        let beside = Side::At(at + point(px(19.), px(-12.)));
        words.push(name(params, at, &[id]).side(beside));
        grips.push(grip_at(params, at, Way::Up, pull));
        let line = point(px(LEFT + 14.), px(top));
        let end = point(px(LEFT + WIDE), px(foot + 1.));
        taken.push(Rect::from_corners(line, end));
    }
    let hold = {
        let at = point(place(start), axis);
        let id = id(Of::Hold);
        let turn = move |to: Pos| vec![(id, time(to) * 1000. - attack)];
        let pull = Pull::to("strike-hold".into(), vec![id], at, turn);
        let beside = Side::At(at + point(px(-4.), px(-22.)));
        words.push(name(params, at, &[id]).side(beside));
        grips.push(grip_at(params, at, Way::Across, pull));
        at
    };
    if strike.of_decay().is_some() {
        let percent = f64::from(scale(OF_DECAY));
        let mut at = point(place(start + percent * value(Of::Decay)), axis);
        if at.x - hold.x < px(AROUND_BARS) {
            at.y -= px(AROUND_BARS);
        }
        let id = id(Of::Decay);
        let turn = move |to: Pos| vec![(id, (time(to) - start) / percent)];
        let pull = Pull::to("strike-decay".into(), vec![id], at, turn);
        words.push(name(params, at, &[id]).side(Side::Above));
        grips.push(grip_at(params, at, Way::Across, pull));
    }
    let mut layer = |of: Of, end: f64, middle: f32, color: u32, side: Side| {
        if is_off {
            return;
        }
        let at = point(place(end), px(middle));
        let name = name_to_pull(params, at, id(of), format!("layer-{}", id(of)));
        let color = if shown.is_on { color } else { look::INK };
        words.push(name.ink(color).side(side));
    };
    for (n, &(of, middle, _)) in plan.behind.iter().enumerate() {
        let color = if of == Of::Strike {
            OF_STRIKE
        } else {
            OF_NOISE
        };
        let end = strike.layer(of).map_or(0., |layer| layer.end);
        // In a low window two names below each other do not fit.
        let side = match n {
            1 if is_low(layout) => {
                Side::At(point(place(end).max(px(LEFT + 106.)), px(middle - 6.)))
            }
            _ => Side::Right,
        };
        layer(of, end, middle, color, side);
    }
    if let Some(middle) = plan.room {
        let [decay, gate] = [ROOM_DECAY, ROOM_GATE].map(|id| values[&id]);
        let end = shapes::room_end(decay, gate).min(seconds * 0.78);
        layer(Of::Room, end, middle, OF_ROOM, Side::Right);
    }
    if let Some(front) = strike.layers.first() {
        layer(front.of, front.end, plan.front.0, PALE, Side::Right);
    }
    let (.., wide, _) = strike_at(layout);
    let top = if is_low(layout) { 38. } else { 44. };
    let room = Rect::from_corners(point(px(0.), px(top)), point(px(wide - 4.), axis - px(12.)));
    let words = words.into_iter().map(|name| name.within(room)).collect();
    let words = names(words, taken).absolute().inset_0().size_full();
    Some(
        parts::placed(strike_at(layout))
            .child(words)
            .children(grips),
    )
}
