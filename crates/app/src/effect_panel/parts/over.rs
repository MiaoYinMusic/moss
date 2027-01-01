//! What lies over a window for a while: a card with things to choose from over the right half of
//! the stage, and the menu of a thing in a picture, such as a pad, a zone or a step.

use super::look::{self, INK};
use super::{Frame, heading, placed};
use crate::effect_panel::family::Layout;
use crate::effect_panel::keys::goes_back;
use crate::effect_panel::reveal::Reveal;
use crate::effect_panel::{Panel, Rect, instrument::named};
use crate::project_window::layout::BARS_HEIGHT;
use crate::widgets::icons::{Icon, icon};
use crate::widgets::parameters::{Lines, List, Parameters, Press, centered};
use crate::widgets::words::Text;
use crate::widgets::{self};
use gpui::{
    App, BoxShadow, Canvas, Context, Div, FocusHandle, FontWeight, KeyDownEvent, MouseButton,
    MouseDownEvent, Pixels, Role, SharedString, Stateful, Window, canvas, div, prelude::*, px, rgb,
    rgba,
};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::{Rc, Weak};

/// The stop for Tab that is all lines of a card.
const LINES: &str = "card-lines";
/// How high the title of a group is.
const TITLE: Pixels = px(20.);

/// A card of menu size over the right half of the stage. What somebody chooses in it is heard at
/// once, and the card stays, so that he can go on trying. It closes with its cross, Return, Escape
/// and a press beside it, and when the window shows another page or another thing.
pub(in crate::effect_panel) struct Card {
    pub name: fn(&Panel) -> Text,
    /// Its lines, column by column from the top down.
    pub columns: fn(&Panel) -> Vec<Vec<Line>>,
    /// How high a line is.
    pub height: f32,
    /// The one that the device has now.
    pub chosen: fn(&Panel, &App) -> Option<usize>,
    /// What stands in the line of an item.
    pub draw: fn(&Panel, usize, &Context<Panel>) -> Div,
    pub choose: fn(&mut Panel, usize, &mut Context<Panel>),
    /// The card has closed, whatever has closed it. True keeps what was chosen last. Escape, a
    /// device that is gone and another song give it up.
    pub end: fn(&mut Panel, bool, &mut Context<Panel>),
    /// What stands beside its name, such as the buttons of two cards that belong together.
    pub head: fn(&Panel, &Context<Panel>) -> Div,
    /// What stands at the left below the lines, such as a button, 24 high. In a high window long
    /// columns go on beside it, so keep the first one short.
    pub foot: Option<fn(&Panel, &Context<Panel>) -> Div>,
    /// What of the window one can press while it is open, such as the button that opens it.
    pub free: fn(Layout) -> Vec<Frame>,
}

pub(in crate::effect_panel) enum Line {
    /// Above the items of a group.
    Title(SharedString),
    /// The number of an item, and what a screen reader says.
    Item(usize, SharedString),
}

/// A line in the menu of a thing.
pub(in crate::effect_panel) struct Command {
    pub name: SharedString,
    pub run: Rc<Run>,
}

type Run = dyn Fn(&mut Panel, &mut Context<Panel>);
type Commands = dyn Fn(&Panel, &App) -> Vec<Command>;
type Choose = dyn Fn(usize, &mut App);

struct Thing {
    /// In the main window.
    at: Rect,
    commands: Rc<Commands>,
}

struct OpenCard {
    card: &'static Card,
    /// What had the keys, if they were in this window.
    before: Option<FocusHandle>,
}

/// The menu of a thing. It has closed when nobody holds its list any more.
struct OpenMenu {
    of: String,
    list: Weak<Choose>,
}

pub(in crate::effect_panel) struct Layers {
    /// Around the row of the open tile.
    pub row: FocusHandle,
    around_card: FocusHandle,
    card: Option<OpenCard>,
    asked: Option<&'static Card>,
    lines: Reveal,
    /// Those with a menu that are in the picture.
    things: Rc<RefCell<BTreeMap<String, Thing>>>,
    menu: Option<OpenMenu>,
    /// The first of them goes. If it has the keys, the second one gets them.
    heir: Option<[FocusHandle; 2]>,
}

impl Layers {
    pub fn new(cx: &App) -> Self {
        Self {
            row: cx.focus_handle(),
            around_card: cx.focus_handle(),
            card: None,
            asked: None,
            lines: Reveal::below(TITLE),
            things: Rc::default(),
            menu: None,
            heir: None,
        }
    }

    pub fn has_card(&self) -> bool {
        self.card.is_some()
    }

    pub fn open_card(&self) -> Option<&'static Card> {
        self.card.as_ref().map(|open| open.card)
    }

    /// `gone` is not drawn from now on.
    pub fn leaves(&mut self, gone: &FocusHandle, heir: FocusHandle) {
        self.heir = Some([gone.clone(), heir]);
    }

    /// Before the window is drawn anew.
    pub fn begin(&mut self, w: &mut Window, cx: &mut App) {
        self.things.borrow_mut().clear();
        if let Some([gone, heir]) = self.heir.take()
            && gone.contains_focused(w, cx)
        {
            heir.focus(w, cx);
        }
    }
}

/// Says whether something in it has the keys. It has no size itself, because GPUI would give it the
/// keys at each press, even while the tracks have them.
pub(super) fn around(focus: &FocusHandle) -> Div {
    let nowhere = div().absolute().left_0().top_0().size_0();
    nowhere.track_focus(focus)
}

/// The button that closes a card or the row of a tile.
pub(super) fn cross(
    panel: &Panel,
    key: &'static str,
    cx: &Context<Panel>,
    close: impl Fn(&mut Panel, &mut Context<Panel>) + 'static,
) -> Stateful<Div> {
    let face = centered()
        .rounded(px(5.))
        .cursor_pointer()
        .hover(|s| s.bg(rgba(0xffffff0a)))
        .child(icon(Icon::Close, 16., rgb(INK).into()));
    let face = named(face, key.into(), t!("Close"));
    panel.pressed(face, key, cx, move |panel, _, _, cx| close(panel, cx))
}

impl Panel {
    pub(in crate::effect_panel) fn has_card(&self, card: &'static Card) -> bool {
        let open = self.layers.card.as_ref();
        open.is_some_and(|open| std::ptr::eq(open.card, card))
    }

    /// Opens a card with the next picture, for who has no `Window`, such as the command of a menu.
    pub(in crate::effect_panel) fn ask_for_card(
        &mut self,
        card: &'static Card,
        cx: &mut Context<Self>,
    ) {
        self.layers.asked = Some(card);
        cx.notify();
    }

    /// Before the window is drawn anew.
    pub(in crate::effect_panel) fn open_asked_card(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(card) = self.layers.asked.take()
            && !self.has_card(card)
        {
            self.toggle_card(card, w, cx);
        }
    }

    /// Opens a card, also in the place of another one, or closes it if it is open.
    pub(in crate::effect_panel) fn toggle_card(
        &mut self,
        card: &'static Card,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.has_card(card) {
            self.close_card(true, cx);
            return;
        }
        self.leave_presets(cx);
        let before = match self.layers.card.take() {
            Some(open) => {
                (open.card.end)(self, true, cx);
                open.before
            }
            None => {
                let is_here = self.sets().any(|set| set.read(cx).has_focus(w));
                let focus = w.focused(cx).filter(|_| is_here);
                if focus.is_some() {
                    let lines = self.parameters.read(cx).stop_focus(LINES, cx);
                    lines.focus(w, cx);
                }
                focus
            }
        };
        self.layers.card = Some(OpenCard { card, before });
        self.layers.lines = Reveal::below(TITLE);
        self.show_line((card.chosen)(self, cx));
        self.follow_family(cx);
        cx.notify();
    }

    /// Returns false if none is open.
    pub(in crate::effect_panel) fn close_card(
        &mut self,
        keep: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(open) = self.layers.card.take() else {
            return false;
        };
        if let Some(before) = open.before {
            let card = self.layers.around_card.clone();
            self.layers.leaves(&card, before);
        }
        (open.card.end)(self, keep, cx);
        self.follow_family(cx);
        cx.notify();
        true
    }

    fn show_line(&self, item: Option<usize>) {
        self.layers.lines.want(item.map(|item| item.to_string()));
    }

    /// The arrows, Return and Tab belong to a card while it is open. Returns nothing if none is.
    pub(in crate::effect_panel) fn card_key(
        &mut self,
        event: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<bool> {
        let card = self.layers.card.as_ref()?.card;
        if let Some(back) = goes_back(event) {
            return Some(self.tab_in_card(back, w, cx));
        }
        let (across, down) = match Press::of(event, cx) {
            Some(Press::Step { across, up, .. }) => (isize::from(across), -isize::from(up)),
            Some(Press::Click) => {
                let lines = self.parameters.read(cx).stop_focus(LINES, cx);
                let on_button = self.layers.around_card.contains_focused(w, cx);
                if on_button && !lines.is_focused(w) {
                    return Some(false);
                }
                return Some(self.close_card(true, cx));
            }
            _ => return Some(false),
        };
        let columns = (card.columns)(self);
        let next = next(&columns, (card.chosen)(self, cx), across, down);
        if let Some(item) = next {
            self.choose_in_card(card, item, cx);
        }
        Some(true)
    }

    fn choose_in_card(&mut self, card: &Card, item: usize, cx: &mut Context<Self>) {
        (card.choose)(self, item, cx);
        self.show_line(Some(item));
        cx.notify();
    }

    fn tab_in_card(&mut self, back: bool, w: &mut Window, cx: &mut Context<Self>) -> bool {
        let mut passed = Vec::new();
        while Parameters::tab(&[&self.parameters], back, w, cx) {
            // The knobs below the card are stops too, but not now.
            let stop = w.focused(cx);
            if self.layers.around_card.contains_focused(w, cx) || passed.contains(&stop) {
                break;
            }
            passed.push(stop);
        }
        true
    }

    /// The card that is open.
    pub(in crate::effect_panel) fn card(
        &self,
        layout: Layout,
        cx: &Context<Self>,
    ) -> Option<Stateful<Div>> {
        let open = self.layers.card.as_ref()?;
        let card = open.card;
        let name = (card.name)(self).look_up();
        let params = self.parameters.read(cx);
        let (x, y, wide, high) = layout.preset_places().whole;
        let close = cross(self, "card-close", cx, |p, cx| {
            p.close_card(true, cx);
        });
        let head = placed((12., 8., wide - 52., 24.))
            .flex()
            .items_center()
            .gap(px(10.))
            .child(heading(name))
            .child((card.head)(self, cx));
        let chosen = (card.chosen)(self, cx);
        let columns = (card.columns)(self).into_iter().map(|lines| {
            let lines = lines.into_iter().map(|line| match line {
                Line::Title(text) => div()
                    .h(TITLE)
                    .pt(px(3.))
                    .px(px(6.))
                    .truncate()
                    .text_size(px(11.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(0xc0c9c7))
                    .child(text),
                Line::Item(item, name) => {
                    self.card_line(card, item, name, chosen == Some(item), cx)
                }
            });
            div().flex_1().min_w_0().children(lines)
        });
        let lines = div()
            .id("card-scroll")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.layers.lines.scroll)
            .child(div().flex().gap(px(4.)).children(columns));
        let lines = div()
            .id(LINES)
            .debug_selector(|| LINES.into())
            .role(Role::List)
            .aria_label(name)
            .relative()
            .size_full()
            .rounded(px(5.))
            .p(px(2.))
            .child(lines);
        let lines = params.stop(lines, LINES, cx);
        let free = (card.free)(layout);
        let outside = cx.listener(move |p, e: &MouseDownEvent, _, cx| {
            let at = p.parameters.read(cx).inside(e.position);
            let is_free = free.iter().any(|&(x, y, w, h)| {
                let at = (f32::from(at.x) - x, f32::from(at.y) - y);
                (0. ..w).contains(&at.0) && (0. ..h).contains(&at.1)
            });
            // Who tries sounds goes on when he starts the song in the bars above.
            let in_bars = e.position.y <= px(BARS_HEIGHT);
            if !is_free && !in_bars {
                p.close_card(true, cx);
            }
        });
        let foot = card.foot.map(|foot| foot(self, cx));
        let is_low = high < 300.;
        let under = if foot.is_some() && is_low { 36. } else { 0. };
        let foot = foot.map(|foot| placed((10., high - 34., 120., 24.)).child(foot));
        let shadow = |color: u32| BoxShadow::new(px(-4.), px(1.), rgba(color).into());
        let face = super::card((x, y, wide, high), name)
            .debug_selector(|| "card-over-the-stage".into())
            .occlude()
            .on_mouse_down_out(outside)
            .rounded(px(7.))
            .bg(rgb(0x282b2c))
            .shadow(vec![shadow(0x00000044).blur_radius(px(10.))])
            .child(
                around(&self.layers.around_card)
                    .child(head)
                    .child(placed((6., 38., wide - 12., high - 44. - under)).child(lines))
                    .children(foot)
                    .child(placed((wide - 32., 8., 24., 24.)).child(close)),
            );
        Some(face)
    }

    fn card_line(
        &self,
        card: &'static Card,
        item: usize,
        name: SharedString,
        is_chosen: bool,
        cx: &Context<Self>,
    ) -> Div {
        let line = div()
            .rounded(px(5.))
            .cursor_pointer()
            .px(px(6.))
            .flex()
            .items_center()
            .text_size(px(11.))
            .map(|line| match is_chosen {
                true => line
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(look::signal(!self.data.bypassed, look::HELD_TEXT))
                    .bg(look::power(!self.data.bypassed).1),
                false => line.hover(|s| s.bg(rgba(0xffffff0b))),
            })
            .child((card.draw)(self, item, cx).flex_1().min_w_0())
            .children(self.layers.lines.mark(&item.to_string()));
        let line = named(line, format!("card-item-{item}"), name)
            .role(Role::ListItem)
            .aria_selected(is_chosen)
            .when(is_chosen, |line| line.aria_active_descendant())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |p, _, _, cx| p.choose_in_card(card, item, cx)),
            );
        div().h(px(card.height)).pb(px(1.)).child(line)
    }

    /// Gives a thing in a picture a menu: with a click of the right button, and with
    /// [the key for it](on_menu_key) while it has the keys. `key` names the thing in this window, and the menu
    /// closes when no thing with that name is drawn any more. Without commands no menu opens.
    pub(in crate::effect_panel) fn with_menu(
        &self,
        thing: Stateful<Div>,
        key: String,
        commands: impl Fn(&Panel, &App) -> Vec<Command> + 'static,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let things = self.layers.things.clone();
        let commands: Rc<Commands> = Rc::new(commands);
        let [name, pressed, typed] = [(); 3].map(|()| key.clone());
        let mark = canvas(
            |_, _, _| (),
            move |at, (), _, _| {
                things.borrow_mut().insert(name, Thing { at, commands });
            },
        );
        thing
            .on_any_mouse_down(cx.listener(move |p, e, _, cx| {
                if widgets::wants_menu(e) {
                    cx.stop_propagation();
                    p.open_menu_of(&pressed, cx);
                }
            }))
            .map(|thing| on_menu_key(thing, cx, move |p, cx| p.open_menu_of(&typed, cx)))
            .child(mark.absolute().inset_0())
    }

    /// For a picture that is one stop for Tab and has several things.
    pub(in crate::effect_panel) fn open_menu_of(&mut self, key: &str, cx: &mut Context<Self>) {
        let things = self.layers.things.borrow();
        let thing = things
            .get(key)
            .map(|thing| (thing.at, thing.commands.clone()));
        drop(things);
        let Some((at, commands)) = thing else { return };
        let commands = commands(self, cx);
        if commands.is_empty() {
            return;
        }
        let items = commands.iter().map(|command| command.name.clone());
        let items = items.collect();
        let view = cx.weak_entity();
        let choose: Rc<Choose> = Rc::new(move |item, cx| {
            let run = commands[item].run.clone();
            view.update(cx, |p, cx| run(p, cx)).ok();
        });
        self.layers.menu = Some(OpenMenu {
            of: key.into(),
            list: Rc::downgrade(&choose),
        });
        let list = List {
            items,
            chosen: None,
            lines: Lines::Names,
            choose,
        };
        self.parameters
            .update(cx, |p, cx| p.open_list(at, list, cx));
    }

    /// Lies behind all things, and closes the menu of one that has gone.
    pub(in crate::effect_panel) fn menu_guard(&self) -> Option<Canvas<()>> {
        let menu = self.layers.menu.as_ref()?;
        menu.list.upgrade()?;
        let (key, list) = (menu.of.clone(), menu.list.clone());
        let things = self.layers.things.clone();
        let params = self.parameters.clone();
        let guard = move |_, (), w: &mut Window, cx: &mut App| {
            if !things.borrow().contains_key(&key) {
                w.defer(cx, move |_, cx| {
                    if list.upgrade().is_some() {
                        params.update(cx, |p, cx| p.close_menu(cx));
                    }
                });
            }
        };
        Some(canvas(|_, _, _| (), guard).absolute())
    }
}

/// Calls `open` when somebody asks for the menu of `thing` with a key, as in the list of presets:
/// Control-Return on a Mac, the menu key or Shift-F10 elsewhere.
pub(in crate::effect_panel) fn on_menu_key(
    thing: Stateful<Div>,
    cx: &Context<Panel>,
    open: impl Fn(&mut Panel, &mut Context<Panel>) + 'static,
) -> Stateful<Div> {
    #[cfg(target_os = "macos")]
    let thing = thing.on_key_down(cx.listener(move |p, event: &KeyDownEvent, _, cx| {
        let key = &event.keystroke;
        if key.key == "enter" && key.modifiers == gpui::Modifiers::control() {
            cx.stop_propagation();
            open(p, cx);
        }
    }));
    #[cfg(not(target_os = "macos"))]
    let thing = thing
        .on_action(cx.listener(move |p, _: &crate::commands::OpenContextMenu, _, cx| open(p, cx)));
    thing
}

/// The item that an arrow reaches: up and down through all of them, and to a side at about the
/// same height.
fn next(columns: &[Vec<Line>], now: Option<usize>, across: isize, down: isize) -> Option<usize> {
    let lines = columns.iter().enumerate().flat_map(|(column, lines)| {
        let lines = lines.iter().enumerate();
        lines.filter_map(move |(row, line)| match line {
            Line::Item(item, _) => Some((*item, column, row)),
            Line::Title(_) => None,
        })
    });
    let all: Vec<_> = lines.collect();
    let Some(at) = all.iter().position(|(item, ..)| Some(*item) == now) else {
        return all.first().map(|(item, ..)| *item);
    };
    if across == 0 {
        let to = at.saturating_add_signed(down).min(all.len() - 1);
        return Some(all[to].0);
    }
    let (_, column, row) = all[at];
    let column = column.checked_add_signed(across)?;
    let beside = all.iter().filter(|(_, it, _)| *it == column);
    let nearest = beside.min_by_key(|(_, _, it)| it.abs_diff(row));
    nearest.map(|(item, ..)| *item)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_arrows_go_through_all_columns_and_over_their_titles() {
        let title = || Line::Title("Kicks".into());
        let item = |item| Line::Item(item, "Kick".into());
        let columns = [
            vec![title(), item(0), item(1), title(), item(2)],
            vec![title(), item(3)],
        ];
        let next = |now, across, down| next(&columns, now, across, down);
        assert_eq!(next(None, 0, 1), Some(0));
        assert_eq!(next(Some(1), 0, 1), Some(2));
        assert_eq!(next(Some(2), 0, 1), Some(3));
        assert_eq!(
            [next(Some(3), 0, 1), next(Some(0), 0, -1)],
            [Some(3), Some(0)]
        );
        assert_eq!(
            [next(Some(2), 1, 0), next(Some(3), -1, 0)],
            [Some(3), Some(0)]
        );
        assert_eq!([next(Some(3), 1, 0), next(Some(0), -1, 0)], [None, None]);
    }
}
