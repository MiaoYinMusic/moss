//! What a hand and the keys write into the pattern, and the grips that say how long it is.

use super::*;
use crate::effect_panel::instrument::named;
use crate::widgets::parameters::{Parameters, Press};
use gpui::{FocusHandle, MouseDownEvent, RenderOnce, px};
use look::{Way, grip_at};
use moss_project_model::{DrawnSteps, SlotId};
use parts::over::Command;
use parts::tags::{Side, names};
use pull::Pull;

/// The key of the stop for Tab.
pub(super) const PATTERN: &str = "pattern";
/// The field for the value of a step. No number of the table has this ID.
const TYPED: u16 = u16::MAX;
/// The height of the grip at the end of a lane.
const LANE_GRIP: f32 = BAR + 16.;

/// A step in the hand.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Touch {
    pub lane: StepLane,
    pub column: usize,
    pub step: usize,
    pub value: i32,
}

pub(super) fn column_at(x: f32, width: f32, count: usize) -> usize {
    let column = ((x - LEFT) / width).floor().max(0.) as usize;
    column.min(count.saturating_sub(1))
}

/// What the picture of this lane has at this height.
pub(super) fn value_at(lane: StepLane, y: f32) -> i32 {
    let down = ((y - BAR) / (FOOT - BAR)).clamp(0., 1.);
    match lane {
        StepLane::Kind => ROWS[((down * ROWS.len() as f32) as usize).min(ROWS.len() - 1)],
        StepLane::Hits => 8 - ((down * 8.) as i32).min(7),
        _ => {
            let (least, most) = lane.range().into_inner();
            (most as f32 - down * (most - least) as f32).round() as i32
        }
    }
}

/// The columns behind that of `from` up to that of `to`, each with the height at which the line
/// between the two crosses its middle. The last one has the height of `to`.
pub(super) fn between(from: Pos, to: Pos, width: f32, count: usize) -> Vec<(usize, f32)> {
    let [from, to] = [from, to].map(|at| (f32::from(at.x), f32::from(at.y)));
    let [first, last] = [from, to].map(|(x, _)| column_at(x, width, count));
    let height = |column: usize| {
        let middle = LEFT + (column as f32 + 0.5) * width;
        let part = ((middle - from.0) / (to.0 - from.0)).clamp(0., 1.);
        (column, from.1 + part * (to.1 - from.1))
    };
    let mut way: Vec<_> = if first < last {
        (first + 1..last).map(height).collect()
    } else {
        (last + 1..first).rev().map(height).collect()
    };
    way.push((last, to.1));
    way
}

/// All that one press draws. It stays in the lane in which it began, and with the steps that the
/// columns had then.
struct Stroke {
    lane: StepLane,
    /// Which step each column is.
    steps: Vec<usize>,
    /// Each step gets this. Else it gets what lies under the hand.
    value: Option<i32>,
    drawn: BTreeMap<usize, i32>,
}

impl Stroke {
    /// Gives the step where the hand is now.
    fn follow(&mut self, from: Pos, to: Pos, width: f32) -> Option<Touch> {
        let way = between(from, to, width, self.steps.len()).into_iter();
        let drawn = way.filter_map(|(column, y)| {
            let step = *self.steps.get(column)?;
            let value = self.value.unwrap_or_else(|| value_at(self.lane, y));
            self.drawn.insert(step, value);
            Some(Touch {
                lane: self.lane,
                column,
                step,
                value,
            })
        });
        drawn.last()
    }
}

/// Once for each change, and once more when the hand lets go. Each call has all steps so far.
fn draw(
    panel: &Panel,
    lane: StepLane,
    values: BTreeMap<usize, i32>,
    finished: bool,
    cx: &mut Context<Panel>,
) {
    let slot = SlotId::from_raw(panel.data.slot);
    let steps = DrawnSteps { slot, lane, values };
    cx.emit(PanelEvent::Draw { steps, finished });
}

fn take(panel: &mut Panel, press: &MouseDownEvent, mut stroke: Stroke, cx: &mut Context<Panel>) {
    let follow = move |panel: &mut Panel, hand: Hand, phase, cx: &mut Context<Panel>| {
        let touch = match phase {
            Phase::Moves => {
                let before = stroke.drawn.clone();
                let width = panel.scale(COLUMN, cx);
                let touch = stroke.follow(hand.before, hand.now, width);
                if stroke.drawn != before {
                    draw(panel, stroke.lane, stroke.drawn.clone(), false, cx);
                }
                touch
            }
            Phase::Ends => {
                draw(
                    panel,
                    stroke.lane,
                    std::mem::take(&mut stroke.drawn),
                    true,
                    cx,
                );
                // The keys go on from there.
                if let Some(touch) = panel.own::<Arpeggio>(cx).touch {
                    let place = Place {
                        column: touch.column,
                        ..Place::of(panel.open)
                    };
                    panel.open = place.open(panel.open);
                }
                None
            }
            Phase::IsGivenUp => {
                cx.emit(PanelEvent::Undraw);
                None
            }
        };
        if panel.own::<Arpeggio>(cx).touch != touch {
            panel.tell(cx, |own: &mut Arpeggio| own.touch = touch);
        }
    };
    panel.take_hold(press, |_, _| Some(()), follow, cx);
}

/// In the picture of the lane: draws, with Shift a straight line, with Option back to neutral.
fn take_lane(panel: &mut Panel, e: &MouseDownEvent, _: &mut Window, cx: &mut Context<Panel>) {
    cx.stop_propagation();
    let lane = Place::of(panel.open).lane;
    let y = f32::from(panel.parameters.read(cx).inside(e.position).y);
    let value = match e.modifiers {
        keys if keys.alt => Some(lane.neutral()),
        keys if keys.shift => Some(value_at(lane, y)),
        _ => None,
    };
    let stroke = Stroke {
        lane,
        steps: panel.own::<Arpeggio>(cx).pass.steps(lane).to_vec(),
        value,
        drawn: BTreeMap::new(),
    };
    take(panel, e, stroke, cx);
}

/// In the row of steps: a note becomes a rest and everything else a note, as the first one.
fn take_cells(panel: &mut Panel, e: &MouseDownEvent, _: &mut Window, cx: &mut Context<Panel>) {
    cx.stop_propagation();
    let x = f32::from(panel.parameters.read(cx).inside(e.position).x);
    let lane = StepLane::Kind;
    let steps = panel.own::<Arpeggio>(cx).pass.steps(lane).to_vec();
    let column = column_at(x, panel.scale(COLUMN, cx), steps.len());
    let Some(step) = steps.get(column) else {
        return;
    };
    let is_note = with_heard(panel, cx, |heard| heard.step(lane, *step)) == lane.neutral();
    let value = if is_note { REST } else { lane.neutral() };
    let stroke = Stroke {
        lane,
        steps,
        value: Some(value),
        drawn: BTreeMap::new(),
    };
    take(panel, e, stroke, cx);
}

/// What the song and the curves say now, with the lanes.
pub(super) fn with_heard<T>(panel: &Panel, cx: &App, read: impl FnOnce(Numbers) -> T) -> T {
    let (_, live) = panel.family.as_ref().expect("a family window");
    read(Numbers(live.read(cx).shown().heard))
}

/// The step at which the keys are, and what it has.
pub(super) fn at_keys(panel: &Panel, cx: &App) -> Option<Touch> {
    let Place { lane, column } = Place::of(panel.open);
    let steps = panel.own::<Arpeggio>(cx).pass.steps(lane);
    let column = column.min(steps.len().checked_sub(1)?);
    let step = steps[column];
    Some(Touch {
        lane,
        column,
        step,
        value: match panel.own::<Arpeggio>(cx).written {
            Some((of, n, value)) if (of, n) == (lane, step) => value,
            _ => with_heard(panel, cx, |heard| heard.step(lane, step)),
        },
    })
}

fn set(panel: &Panel, lane: StepLane, step: usize, value: i32, cx: &mut Context<Panel>) {
    let (least, most) = lane.range().into_inner();
    let value = value.clamp(least, most);
    draw(panel, lane, [(step, value)].into(), true, cx);
    panel.tell(cx, |own: &mut Arpeggio| {
        own.written = Some((lane, step, value))
    });
}

/// Left and Right go from step to step, the others change the step. Each press is one change.
fn type_key(panel: &mut Panel, e: &gpui::KeyDownEvent, w: &mut Window, cx: &mut Context<Panel>) {
    let Some(at) = at_keys(panel, cx) else { return };
    let Touch {
        lane, step, value, ..
    } = at;
    let moved = |by: i32| match lane {
        StepLane::Kind => {
            let row = ROWS.iter().position(|kind| *kind == value).unwrap_or(0) as i32;
            ROWS[(row - by).clamp(0, ROWS.len() as i32 - 1) as usize]
        }
        _ => value + by,
    };
    let is_plain = !e.keystroke.modifiers.modified();
    let deletes = is_plain && matches!(e.keystroke.key.as_str(), "backspace" | "delete");
    match Press::of(e, cx) {
        _ if deletes => set(panel, lane, step, lane.neutral(), cx),
        Some(Press::Usual) => set(panel, lane, step, lane.neutral(), cx),
        Some(Press::Step { across: 0, up, .. }) => set(panel, lane, step, moved(up.into()), cx),
        Some(Press::Step { across, .. }) => go(panel, at.column as i32 + i32::from(across), cx),
        Some(Press::End(to)) => go(panel, if to < 0 { 0 } else { i32::MAX }, cx),
        Some(Press::Ten(by)) => set(panel, lane, step, moved(10 * i32::from(by)), cx),
        Some(Press::Click) if lane == StepLane::Kind => {
            panel.open_menu_of(&key_of_cell(at.column), cx);
        }
        Some(Press::Click) => type_value(panel, at, w, cx),
        None => return,
    }
    cx.stop_propagation();
}

fn go(panel: &mut Panel, column: i32, cx: &mut Context<Panel>) {
    let place = Place::of(panel.open);
    let count = panel.own::<Arpeggio>(cx).pass.steps(place.lane).len() as i32;
    let place = Place {
        column: column.clamp(0, count - 1) as usize,
        ..place
    };
    panel.show(place.open(panel.open), cx);
}

fn type_value(panel: &Panel, at: Touch, w: &mut Window, cx: &mut Context<Panel>) {
    let text = at.value.to_string();
    panel.open_field(TYPED, text, w, cx, move |panel, text, cx| {
        let number = text.trim().trim_start_matches('+').replace('−', "-");
        let number = number.trim_end_matches(|c: char| !c.is_ascii_digit());
        let Ok(value) = number.parse::<f64>() else {
            return false;
        };
        set(panel, at.lane, at.step, value.round() as i32, cx);
        true
    });
}

fn key_of_cell(column: usize) -> String {
    format!("cell-{column}")
}

/// The six kinds of a step, for the one that this cell stands for now.
fn kinds_of(panel: &Panel, column: usize, cx: &App) -> Vec<Command> {
    // The page can turn while the menu is open.
    let steps = panel.own::<Arpeggio>(cx).pass.steps(StepLane::Kind);
    let Some(&step) = steps.get(column) else {
        return Vec::new();
    };
    let kinds = ROWS.into_iter().map(|kind| Command {
        name: says(StepLane::Kind, kind).into(),
        run: Rc::new(move |panel, cx| set(panel, StepLane::Kind, step, kind, cx)),
    });
    kinds.collect()
}

/// "Step 5  96 %" over its column, and beside the grip at the end of the lane if that is there.
pub(super) fn tag(touch: Touch, end: Option<f32>, width: f32) -> (Frame, Div) {
    const WIDE: f32 = 130.;
    // Of the grip and its name.
    const TAKEN: f32 = 125.;
    let Touch {
        lane, step, value, ..
    } = touch;
    let (x, _) = ends_of(touch.column, width);
    let y = match lane {
        StepLane::Kind => BAR + 10.,
        _ => (height_of(lane, value) - 14.).clamp(BAR + 10., FOOT - 9.),
    };
    let word = |text: String, ink| {
        let word = div().flex_none().text_size(px(11.)).text_color(rgb(ink));
        word.child(text)
    };
    let says = div()
        .flex()
        .gap(px(5.))
        .px(px(6.))
        .rounded(px(3.))
        .bg(rgb(tags::GROUND))
        .child(word(t!("Step {n}", n = step + 1), DIM))
        .child(word(says(lane, value), midi::PALE).font_weight(FontWeight::SEMIBOLD));
    let middle = (x + width * 0.5).clamp(LEFT + WIDE * 0.5, RIGHT - WIDE * 0.5);
    let is_beside = |end: &f32| {
        let is_level = (y - LANE_GRIP).abs() < 20.;
        is_level && middle + WIDE * 0.5 > end - 12. && middle - WIDE * 0.5 < end + TAKEN
    };
    let row = div().flex().w_full();
    let (left, row) = match end.filter(is_beside) {
        None => (middle - WIDE * 0.5, row.justify_center()),
        Some(end) if end - 12. - WIDE >= LEFT => (end - 12. - WIDE, row.justify_end()),
        Some(end) => (end + TAKEN, row),
    };
    let says = says.debug_selector(|| "step-in-hand".into());
    ((left, y - 8., WIDE, 16.), row.child(says))
}

/// Where the grip of a lane stands that has a length of its own.
pub(super) fn end_of_lane(lane: StepLane, numbers: Numbers, width: f32) -> Option<f32> {
    let has_own = lane.lengths().1.is_some();
    has_own.then(|| end_x(numbers.length(lane), width))
}

/// The left and the right edge of a column.
pub(super) fn ends_of(column: usize, width: f32) -> (f32, f32) {
    let x = LEFT + column as f32 * width;
    (x, (x + width).min(RIGHT))
}

/// Where the keys are, while the pattern has them and the last thing was a key.
#[derive(IntoElement)]
struct Cursor {
    focus: FocusHandle,
    at: Frame,
    tag: (Frame, Div),
}

impl RenderOnce for Cursor {
    fn render(self, w: &mut Window, _: &mut App) -> impl IntoElement {
        let is_seen = self.focus.is_focused(w) && w.last_input_was_keyboard();
        let outline = placed(self.at)
            .rounded(px(3.))
            .border_2()
            .border_color(rgb(INK))
            .debug_selector(|| "step-at-keys".into());
        let (at, tag) = self.tag;
        div().when(is_seen, |all| {
            all.child(outline).child(placed(at).child(tag))
        })
    }
}

/// All that one can take hold of between the roll and the numbers of the steps.
pub(super) fn area(panel: &Panel, cx: &Context<Panel>) -> Div {
    let params = panel.parameters.read(cx);
    let width = panel.scale(COLUMN, cx);
    let own = panel.own::<Arpeggio>(cx);
    let steps = own.pass.steps(Place::of(panel.open).lane);
    let count = columns_in_sight(steps.len(), width);
    let right = ends_of(count.max(1) - 1, width).1;

    let cells = (0..count).map(|column| {
        let (x, end) = ends_of(column, width);
        let key = key_of_cell(column);
        let cell = placed((x - LEFT, 0., end - x, CELL)).id(key.clone());
        panel.with_menu(cell, key, move |panel, cx| kinds_of(panel, column, cx), cx)
    });
    let cells = div()
        .absolute()
        .top(px(FOOT - BAR))
        .size_full()
        .h(px(CELL))
        .debug_selector(|| "cells".into())
        .on_mouse_down(MouseButton::Left, cx.listener(take_cells))
        .children(cells);
    let lane = div()
        .size_full()
        .h(px(FOOT - BAR))
        .debug_selector(|| "lane".into())
        .on_mouse_down(MouseButton::Left, cx.listener(take_lane));
    let at_keys = at_keys(panel, cx);
    let name = at_keys.map(|at| {
        let lane = lanes()[at.lane as usize];
        let step = t!("Step {n}", n = at.step + 1);
        format!("{step}, {lane}, {}", says(at.lane, at.value))
    });
    let face = named(div().size_full(), PATTERN.into(), name.unwrap_or_default());
    let face = params
        .stop(face, PATTERN, cx)
        // The outline of the step says it better than one around all of them.
        .focus_visible(|s| s)
        .on_key_down(cx.listener(type_key))
        .child(lane)
        .child(cells);

    let lane = Place::of(panel.open).lane;
    let grip = end_of_lane(lane, Numbers(params.values()), width);
    let cursor = at_keys.map(|at| {
        let (x, end) = ends_of(at.column, width);
        Cursor {
            focus: params.stop_focus(PATTERN, cx),
            at: (x + 1., BAR, end - x - 2., FOOT + CELL - BAR),
            tag: tag(at, grip, width),
        }
    });
    let field = params.editor(TYPED).zip(at_keys).map(|(field, at)| {
        let x = (ends_of(at.column, width).0 + width * 0.5 - 35.).clamp(LEFT, RIGHT - 70.);
        placed((x, BAR + 4., 70., 26.)).child(field)
    });
    div()
        .child(placed((LEFT, BAR, right - LEFT, FOOT + CELL - BAR)).child(face))
        .children(cursor)
        .child(grips(panel, width, cx))
        .children(field)
}

/// How far to the right the end of so many steps is. It stays in sight while the hand goes on.
fn end_x(steps: usize, width: f32) -> f32 {
    (LEFT + steps as f32 * width).min(RIGHT)
}

fn grips(panel: &Panel, width: f32, cx: &Context<Panel>) -> Div {
    let params = panel.parameters.read(cx);
    let own = panel.own::<Arpeggio>(cx);
    let numbers = Numbers(params.values());
    let lane = Place::of(panel.open).lane;
    let length = move |id: u16| {
        move |at: Pos| {
            let steps = (f32::from(at.x) - LEFT) / width;
            vec![(id, f64::from(steps.round().clamp(1., MIDI_STEPS as f32)))]
        }
    };
    let grip = |params: &Parameters, key: &str, id, at, value: Rc<Value>| {
        let pull = Pull::to(key.into(), vec![id], at, move |at| value(at));
        grip_at(params, at, Way::Across, pull)
    };

    let mut names_of = Vec::new();
    let mut all = Vec::new();
    if let Some(swung) = own.pass.swung {
        let at = point(
            px(swung.x(numbers.get(SWING), width)),
            px((BASE + BAR) * 0.5),
        );
        let value = move |at: Pos| vec![(SWING, swung.swing(at.x.into(), width))];
        names_of.push(look::name(params, at, &[SWING]).needed());
        all.push(grip(params, "swing", SWING, at, Rc::new(value)));
    }
    if let Some((id, end)) = (lane.lengths().1).zip(end_of_lane(lane, numbers, width)) {
        let at = point(px(end), px(LANE_GRIP));
        let as_steps = numbers.get(id) == 0.;
        names_of.push(look::name(params, at, &[id]));
        let length = length(id);
        // "As Steps" is a number of its own. The end of the lane stands where Steps says, and it
        // stays so until the hand comes to another step.
        let value = move |to: Pos| match as_steps && length(to) == length(at) {
            true => vec![(id, 0.)],
            false => length(to),
        };
        all.push(grip(params, "lane-steps", id, at, Rc::new(value)));
    }
    let at = point(px(end_x(numbers.count(STEPS), width)), px(RULER));
    // Else the field below it says it.
    if params.holds(STEPS) {
        names_of.push(look::name(params, at, &[STEPS]).side(Side::Left));
    }
    all.push(grip(params, "steps", STEPS, at, Rc::new(length(STEPS))));

    let bars = with_heard(panel, cx, |heard| {
        let steps = own.pass.steps(lane).iter().enumerate();
        let bar = |(column, step): (usize, &usize)| {
            let (x, end) = ends_of(column, width);
            let y = height_of(lane, heard.step(lane, *step));
            let ground = if lane == StepLane::Pitch {
                MIDDLE
            } else {
                FOOT
            };
            live::bounds((x, y.min(ground), end - x, (y - ground).abs()))
        };
        steps.map(bar).collect::<Vec<_>>()
    });
    let tag = own.touch.map(|touch| {
        let end = end_of_lane(lane, numbers, width);
        live::bounds(self::tag(touch, end, width).0)
    });
    let taken = bars.into_iter().chain(tag).collect();
    let names = names(names_of, taken).absolute().inset_0().size_full();
    div()
        .child(placed((0., 0., RIGHT + 24., FOOT + 75.)).child(names))
        .children(all)
}

type Value = dyn Fn(Pos) -> Vec<(u16, f64)>;
