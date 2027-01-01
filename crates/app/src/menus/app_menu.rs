//! The menu bar drawn inside the window on Windows and Linux.
//!
//! The platform stores the menus given to `set_menus` without drawing them.

use std::ops::Range;
use std::time::{Duration, Instant};

use gpui::{
    Action, AnchoredPositionMode, AnyElement, AnyWindowHandle, App, Bounds, Context, Div, Entity,
    EntityId, FocusHandle, HighlightStyle, InputHandler, KeyBinding, KeyUpEvent, Keystroke,
    KeystrokeEvent, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    OwnedMenu, OwnedMenuItem, Pixels, Point, ScrollEvent, ScrollHandle, SharedString, Stateful,
    StyledText, Subscription, UTF16Selection, UnderlineStyle, WeakEntity, Window, actions,
    anchored, canvas, deferred, div, point, prelude::*, px,
};

use crate::commands::{COMMANDS, Command};
use crate::widgets::text_field::EndComposition;
use crate::widgets::{self, Floating, Repeats, theme};

actions!(
    app_menu,
    [
        ToggleMenus,
        AltMenus,
        PreviousMenu,
        NextMenu,
        PreviousItem,
        NextItem,
        RunItem,
        CloseMenu
    ]
);

#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = app_menu, no_json)]
struct AccessMenu {
    index: usize,
    with_alt: bool,
}

// In the order of `commands::app_menus`. The letters stay the same in every language.
const ACCESS_LETTERS: [char; 10] = ['f', 'e', 't', 'n', 'c', 'm', 'u', 'v', 'w', 'h'];

// GPUI taps Alt with SendInput to activate a window. A person's tap takes longer.
const ALT_TAP_MINIMUM: Duration = Duration::from_millis(15);

/// The key context of the root of a window while one of its menus is open. In
/// a project window it takes the place of the window's own, so that none of
/// the project's bindings match.
const MENU_OPEN: &str = "AppMenu";

/// The strip as the first row of the root of a window. `opened` runs when a
/// menu opens over what the window was doing.
pub fn with_strip(
    root: Div,
    opened: impl Fn(&mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let strip = window.use_keyed_state(STRIP_KEY, cx, |window, cx| {
        AppMenu::new(Some(Box::new(opened)), window, cx)
    });
    with_keys(root, &strip, cx).child(strip)
}

/// The strip above what fills a window.
pub fn above(content: impl IntoElement) -> Above {
    Above(content.into_any_element())
}

#[derive(IntoElement)]
pub struct Above(AnyElement);

impl RenderOnce for Above {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let strip =
            window.use_keyed_state(STRIP_KEY, cx, |window, cx| AppMenu::new(None, window, cx));
        with_keys(div(), &strip, cx)
            .size_full()
            .flex()
            .flex_col()
            .child(strip)
            .child(div().flex_1().min_h_0().child(self.0))
    }
}

const STRIP_KEY: &str = "app-menu-strip";
const MENU_KEY: &str = "f10";

#[derive(Default)]
struct Strips(Vec<(AnyWindowHandle, EntityId, WeakEntity<AppMenu>)>);
impl gpui::Global for Strips {}

pub(crate) fn is_open(window: &Window, cx: &App) -> bool {
    let Some(strips) = cx.try_global::<Strips>() else {
        return false;
    };
    let window = window.window_handle();
    strips.0.iter().any(|(owner, _, strip)| {
        *owner == window
            && strip
                .upgrade()
                .is_some_and(|strip| strip.read(cx).open.is_some())
    })
}

fn bind_menu_keys(cx: &mut App) {
    struct Bound;
    impl gpui::Global for Bound {}
    if cx.has_global::<Bound>() {
        return;
    }
    cx.set_global(Bound);
    let is_x11 = cx.compositor_name() == "X11";
    let keys = cx.default_global::<Keys>();
    keys.is_x11 = is_x11;
    keys.alt_opens_menu = cfg!(windows);
    let open = Some(MENU_OPEN);
    cx.bind_keys([
        KeyBinding::new(MENU_KEY, ToggleMenus, None),
        KeyBinding::new("left", PreviousMenu, open),
        KeyBinding::new("right", NextMenu, open),
        KeyBinding::new("up", PreviousItem, open),
        KeyBinding::new("down", NextItem, open),
        KeyBinding::new("enter", RunItem, open),
        KeyBinding::new("escape", CloseMenu, open),
    ]);
    cx.intercept_keystrokes(only_menu_keys).detach();
}

/// What the strip knows of the keys in all windows.
#[derive(Default)]
struct Keys {
    /// The key that went down last, until it comes up, and when it last came.
    down: Option<(String, Instant)>,
    /// Those that went down before it and have not come up either.
    before: Vec<String>,
    /// That key has opened or closed a menu or a question. It repeats, and what has the keys by then
    /// must not get it: Enter is also Go to Beginning.
    is_used: bool,
    /// The field opened by the last press. While it has focus, a stall cannot end the press.
    field_opener: Option<FocusHandle>,
    /// The key that goes down now is for the strip alone.
    has_taken: bool,
    /// X11 sends each repeat as a new press. Wayland says what repeats, but an input method there
    /// can send a letter without telling that it comes up.
    is_x11: bool,
    alt_opens_menu: bool,
}
impl gpui::Global for Keys {}

impl Keys {
    /// Longer than the wait before the first repeat. The key may come up in another program, so
    /// after this pause it counts as a new press.
    const PAUSE: Duration = Duration::from_secs(1);

    /// GPUI reports one that is tapped as a key, too. It does not end the repeats of the last key.
    const MODIFIERS: [&str; 5] = ["shift", "control", "alt", "platform", "function"];

    fn is_last(&self, key: &str) -> bool {
        self.down.as_ref().is_some_and(|(last, _)| {
            // Shift can change the name of the held punctuation key.
            last == key
                || self.field_opener.is_some()
                    && matches!((last.as_str(), key), ("\"", "'") | ("/", "?"))
        })
    }

    /// Whether this press is a repeat, as far as nobody has heard that the key came up. Only the
    /// last key repeats, so another one ends it.
    fn repeats(&mut self, key: &str, now: Instant) -> bool {
        if Self::MODIFIERS.contains(&key) {
            return false;
        }
        if self.field_opener.is_some()
            && self.is_last(key)
            && let Some((_, seen)) = self.down.as_mut()
        {
            *seen = now;
            return true;
        }
        self.field_opener = None;
        let is_repeat = (self.down.as_ref())
            .is_some_and(|(last, seen)| last == key && now.duration_since(*seen) < Self::PAUSE);
        self.is_used &= is_repeat;
        self.before.retain(|older| older != key);
        let last = self.down.replace((key.to_owned(), now));
        (self.before).extend(last.map(|(last, _)| last).filter(|last| last != key));
        is_repeat
    }

    /// Whether the key that came up was a used one. X11 names a key by the modifiers of the moment:
    /// with Shift let go first, the French “.” comes up as “;”. So the last key is over with any
    /// name but that of an older one. For a field opener, modifiers may come up first.
    fn end(key: &str, cx: &mut App) -> bool {
        let keys = cx.default_global::<Self>();
        if keys.field_opener.is_some() && Self::MODIFIERS.contains(&key) {
            return false;
        }
        if let Some(older) = keys.before.iter().position(|older| older == key) {
            keys.before.remove(older);
            return false;
        }
        let is_last = keys.is_last(key);
        if is_last || !keys.is_used {
            keys.down = None;
            keys.field_opener = None;
        }
        is_last && std::mem::take(&mut keys.is_used)
    }
}

/// The key that is down has done what it was for, and does nothing more until it comes up.
pub fn use_up_key(cx: &mut App) {
    cx.default_global::<Keys>().is_used = true;
}

/// X11 can send repeats as fresh presses, even after a stall.
#[cfg(target_os = "linux")]
pub fn consume_field_opener(key: &str, window: &Window, cx: &mut App) {
    let focus = window.focused(cx);
    let keys = cx.default_global::<Keys>();
    if keys.is_x11
        && keys
            .down
            .as_ref()
            .is_some_and(|(last, _)| last == key || (key == "/" && last == "／"))
    {
        keys.field_opener = focus;
    }
}

/// A panel in another program may have answered with this key. On X11 this lets the window
/// recognize a repeat of a press it did not see.
#[cfg(target_os = "linux")]
pub fn key_is_down(key: &str, cx: &mut App) {
    let now = cx.background_executor().now();
    let keys = cx.default_global::<Keys>();
    if keys.is_x11 {
        keys.repeats(key, now);
    }
}

/// Whether the key that goes down is for the strip alone. GPUI asks the first who listens on the
/// way to what has the keys even then, so that one has to know.
pub fn has_taken_key(cx: &App) -> bool {
    cx.try_global::<Keys>().is_some_and(|keys| keys.has_taken)
}

/// A test has no desktop. Whatever the computer has, this is X11 now.
#[cfg(test)]
pub fn pretend_x11(cx: &mut App) {
    bind_menu_keys(cx);
    cx.default_global::<Keys>().is_x11 = true;
}

/// Alt alone opens the menus now, as on Windows.
#[cfg(test)]
pub fn pretend_alt_opens_menus(cx: &mut App) {
    bind_menu_keys(cx);
    cx.default_global::<Keys>().alt_opens_menu = true;
}

/// See [`widgets::without_menu_key`].
pub fn without_menu_key(root: Div) -> Div {
    root.capture_key_down(|_, _, cx| {
        if has_taken_key(cx) {
            cx.stop_propagation();
        }
    })
    .capture_key_up(|event, _, cx| {
        Keys::end(&event.keystroke.key, cx);
    })
}

fn access_key(key: &Keystroke, is_open: bool) -> Option<AccessMenu> {
    let with_alt = key.modifiers == Modifiers::alt();
    if !with_alt && !(is_open && !key.modifiers.modified()) {
        return None;
    }
    let mut letters = key.key.chars();
    let letter = letters.next()?;
    if letters.next().is_some() {
        return None;
    }
    let index = ACCESS_LETTERS
        .iter()
        .position(|it| it.eq_ignore_ascii_case(&letter))?;
    Some(AccessMenu { index, with_alt })
}

/// While a menu is open, a key runs nothing but the menu. The bindings of what
/// has the keys, such as Undo in a text field or the keys a field takes while
/// an input method composes, are deeper than those of the menu on the root and
/// would win, so the key of the menu is run here and goes no further. Neither
/// does the one that has opened or closed a menu, question or field, until it comes up.
fn only_menu_keys(event: &KeystrokeEvent, window: &mut Window, cx: &mut App) {
    let stack = &event.context_stack;
    let is_open = stack.iter().any(|context| context.contains(MENU_OPEN));
    let key = &event.keystroke.key;
    let now = cx.background_executor().now();
    let keys = cx.default_global::<Keys>();
    if keys
        .field_opener
        .as_ref()
        .is_some_and(|focus| !focus.is_focused(window))
    {
        keys.field_opener = None;
    }
    let is_held = keys.repeats(key, now);
    let is_used = is_held && (keys.is_used || keys.field_opener.is_some());
    let system_key = widgets::is_window_system_key(&event.keystroke);
    keys.has_taken = !system_key && (is_open || is_used);
    let is_unnamed = is_held && keys.is_x11;
    cx.set_global(Repeats(is_unnamed));
    if system_key {
        if is_open && let Some(focus) = window.focused(cx) {
            focus.dispatch_action(&CloseMenu, window, cx);
            cx.propagate();
        }
        return;
    }
    if key == "alt"
        && let Some(focus) = window.focused(cx)
    {
        // GPUI dispatches this key before sending the modifier release to the views.
        focus.dispatch_action(&AltMenus, window, cx);
        cx.propagate();
        return;
    }
    if let Some(action) = access_key(&event.keystroke, is_open)
        && window.is_action_available(&action, cx)
    {
        cx.default_global::<Keys>().has_taken = true;
        if !is_used && let Some(focus) = window.focused(cx) {
            use_up_key(cx);
            focus.dispatch_action(&action, window, cx);
        }
        cx.stop_propagation();
        return;
    }
    if !is_open && !is_used {
        return;
    }
    if is_used || is_held && matches!(key.as_str(), "enter" | "escape") {
        return cx.stop_propagation();
    }
    let keymap = cx.key_bindings();
    let (bindings, _) =
        (keymap.borrow()).bindings_for_input(std::slice::from_ref(&event.keystroke), stack);
    let menu_action = bindings
        .iter()
        .find(|binding| binding.action().name().starts_with("app_menu::"))
        .map(|binding| binding.action().boxed_clone());
    // The context of the menu is only on the way to what has the keys.
    if let (Some(action), Some(focus)) = (menu_action, window.focused(cx)) {
        if action.partial_eq(&RunItem) || action.partial_eq(&CloseMenu) {
            use_up_key(cx);
        }
        focus.dispatch_action(&*action, window, cx);
    }
    cx.stop_propagation();
}

/// The keys of the menu, on the root of the window. The menu never has the keys
/// itself, so this is on what holds all that may have them.
fn with_keys(root: Div, strip: &Entity<AppMenu>, cx: &App) -> Div {
    let root = match strip.read(cx).open.is_some() {
        true => root.key_context(MENU_OPEN),
        false => root,
    };
    let run = strip.clone();
    let access = strip.clone();
    let modifiers = strip.clone();
    let root = root
        .on_modifiers_changed(move |event, window, cx| {
            modifiers.update(cx, |menu, cx| {
                menu.modifiers_changed(event.modifiers, window, cx)
            });
        })
        .on_action(on::<AltMenus>(strip, AppMenu::alt_released))
        .on_action(move |action: &AccessMenu, window, cx| {
            access.update(cx, |menu, cx| menu.access(action, window, cx));
        })
        .on_action(|_: &crate::commands::ToggleFullScreen, window, cx| {
            use_up_key(cx);
            #[cfg(feature = "drive")]
            if cx.has_global::<crate::drive::Hidden>() {
                return;
            }
            window.toggle_fullscreen();
        });
    let root = if cx.global::<Keys>().alt_opens_menu {
        let keys = strip.clone();
        root.child(watch_pointer(strip))
            .capture_key_down(move |event, _, cx| {
                keys.update(cx, |menu, _| menu.key_went_down(&event.keystroke.key));
            })
    } else {
        root
    };
    root.on_action(on::<ToggleMenus>(strip, AppMenu::f10))
        .on_action(on::<PreviousMenu>(strip, |s, w, cx| s.step_menu(-1, w, cx)))
        .on_action(on::<NextMenu>(strip, |s, w, cx| s.step_menu(1, w, cx)))
        .on_action(on::<PreviousItem>(strip, |s, w, cx| s.step_item(-1, w, cx)))
        .on_action(on::<NextItem>(strip, |s, w, cx| s.step_item(1, w, cx)))
        .on_action(on::<CloseMenu>(strip, |s, w, cx| {
            s.close(w, cx);
        }))
        .on_action(move |_: &RunItem, window, cx| AppMenu::run_selected(&run, window, cx))
        .capture_key_up(key_up_stays(strip))
}

// GPUI counts a tap of Alt even if the mouse was used. Hear it before the views do.
fn watch_pointer(strip: &Entity<AppMenu>) -> impl IntoElement {
    let strip = strip.clone();
    canvas(
        |_, _, _| (),
        move |_, (), window, _| {
            let down = strip.clone();
            window.on_mouse_event(move |event: &MouseDownEvent, phase, _, cx| {
                if phase.capture() {
                    down.update(cx, |menu, _| {
                        menu.alt_down = None;
                        if !menu.buttons_down.contains(&event.button) {
                            menu.buttons_down.push(event.button);
                        }
                    });
                }
            });
            let up = strip.clone();
            window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                if phase.capture() {
                    up.update(cx, |menu, _| {
                        menu.alt_down = None;
                        menu.buttons_down.retain(|button| *button != event.button);
                    });
                }
            });
            let drag = strip.clone();
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                if phase.capture() && event.pressed_button.is_some() {
                    drag.update(cx, |menu, _| menu.alt_down = None);
                }
            });
            let wheel = strip;
            window.on_mouse_event(move |_: &ScrollEvent, phase, _, cx| {
                if phase.capture() {
                    wheel.update(cx, |menu, _| menu.alt_down = None);
                }
            });
        },
    )
    .absolute()
    .size(px(0.0))
}

fn on<A: Action>(
    strip: &Entity<AppMenu>,
    run: fn(&mut AppMenu, &mut Window, &mut Context<AppMenu>),
) -> impl Fn(&A, &mut Window, &mut App) + 'static {
    let strip = strip.clone();
    move |_, window, cx| strip.update(cx, |strip, cx| run(strip, window, cx))
}

/// While a menu is open, a key that comes up goes nowhere else in the window, and
/// neither does the one that has closed it. [`only_menu_keys`] sees only keys that
/// go down.
fn key_up_stays(strip: &Entity<AppMenu>) -> impl Fn(&KeyUpEvent, &mut Window, &mut App) + 'static {
    let strip = strip.clone();
    move |event, _, cx| {
        let key = &event.keystroke.key;
        strip.update(cx, |menu, _| menu.key_came_up(key));
        let was_for_menu = Keys::end(key, cx);
        if was_for_menu || strip.read(cx).open.is_some() {
            cx.stop_propagation();
        }
    }
}

/// What the window does when a menu opens over it.
type Opened = Box<dyn Fn(&mut App)>;

/// Where the items of a menu run.
enum Back {
    /// Nothing had the keys when the menu opened.
    Window,
    /// What had the keys when the menu opened, so that Copy in a text field
    /// copies the text. If it is gone, the items run nowhere.
    Focus(FocusHandle),
}

/// The menus of the menu bar, in a row at the top of a window.
pub struct AppMenu {
    menus: Vec<StripMenu>,
    open: Option<usize>,
    /// The row that Enter runs, as section and row.
    selected: Option<(usize, usize)>,
    /// Where the items of the open menu run.
    back: Back,
    /// Runs when a menu opens and none was open.
    opened: Option<Opened>,
    scroll: ScrollHandle,
    alt_held: bool,
    alt_down: Option<Instant>,
    /// With one of them down, Alt is not tapped alone.
    keys_down: Vec<String>,
    buttons_down: Vec<MouseButton>,
    _activation: Subscription,
}

impl AppMenu {
    fn new(opened: Option<Opened>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        bind_menu_keys(cx);
        let id = cx.entity().entity_id();
        let strip = cx.weak_entity();
        cx.default_global::<Strips>()
            .0
            .push((window.window_handle(), id, strip));
        cx.on_release(move |_, cx| {
            cx.global_mut::<Strips>()
                .0
                .retain(|(_, other, _)| *other != id);
        })
        .detach();
        let activation = cx.observe_window_activation(window, |this, window, cx| {
            if !window.is_window_active() {
                this.alt_down = None;
                this.alt_held = false;
                this.keys_down.clear();
                this.buttons_down.clear();
                this.close(window, cx);
                cx.notify();
            }
        });
        Self {
            menus: read_menus(cx),
            open: None,
            selected: None,
            back: Back::Window,
            opened,
            scroll: ScrollHandle::new(),
            alt_held: false,
            alt_down: None,
            keys_down: Vec::new(),
            buttons_down: Vec::new(),
            _activation: activation,
        }
    }

    fn open(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.menus = read_menus(cx);
        if self.menus.get(index).is_none_or(|menu| menu.disabled) {
            return;
        }
        if self.open.is_none() {
            self.back = window.focused(cx).map_or(Back::Window, Back::Focus);
            // Input methods stop for the menu, so what one composes stays as typed.
            // Deferred: a dispatch inside the mouse handler lets the press
            // propagate again, and the strip would then close the menu.
            if let Back::Focus(focus) = &self.back {
                let focus = focus.clone();
                window.defer(cx, move |window, cx| {
                    focus.dispatch_action(&EndComposition, window, cx);
                });
            }
            if let Some(opened) = &self.opened {
                opened(cx);
            }
        }
        self.open = Some(index);
        self.selected = None;
        self.scroll.set_offset(Point::default());
        cx.notify();
    }

    fn modifiers_changed(&mut self, modifiers: Modifiers, window: &Window, cx: &mut Context<Self>) {
        let was_held = std::mem::replace(&mut self.alt_held, modifiers.alt);
        if modifiers.alt != was_held {
            cx.notify();
        }
        if modifiers != Modifiers::alt() {
            self.alt_down = None;
        } else if !was_held
            && cx.global::<Keys>().alt_opens_menu
            && window.is_window_active()
            && self.keys_down.is_empty()
            && self.buttons_down.is_empty()
            && !cx.has_active_drag()
        {
            self.alt_down = Some(cx.background_executor().now());
        }
    }

    fn key_went_down(&mut self, key: &str) {
        if !Keys::MODIFIERS.contains(&key) && !self.keys_down.iter().any(|it| it == key) {
            self.keys_down.push(key.to_owned());
        }
    }

    /// A sign comes up with another name if Shift is let go first. Then none of them counts any
    /// more, or Alt would stay dead.
    fn key_came_up(&mut self, key: &str) {
        match self.keys_down.iter().position(|it| it == key) {
            Some(place) => {
                self.keys_down.remove(place);
            }
            None => self.keys_down.clear(),
        }
    }

    fn alt_released(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.alt_held = false;
        let down = self.alt_down.take();
        cx.notify();
        if down.is_some_and(|at| cx.background_executor().now() - at >= ALT_TAP_MINIMUM)
            && window.is_window_active()
            && self.buttons_down.is_empty()
            && !cx.has_active_drag()
        {
            self.toggle(window, cx);
        }
    }

    fn access(&mut self, action: &AccessMenu, window: &mut Window, cx: &mut Context<Self>) {
        if self.open == Some(action.index) {
            if action.with_alt {
                self.close(window, cx);
            }
            return;
        }
        self.open(action.index, window, cx);
        if self.open == Some(action.index) {
            self.step_item(1, window, cx);
        }
    }

    fn f10(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use_up_key(cx);
        self.toggle(window, cx);
    }

    /// Opens the first menu with its first row selected, or closes.
    fn toggle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open.is_some() {
            self.close(window, cx);
            return;
        }
        self.menus = read_menus(cx);
        if let Some(first) = self.menus.iter().position(|menu| !menu.disabled) {
            self.open(first, window, cx);
            self.step_item(1, window, cx);
        }
    }

    /// The next menu to the right, or with -1 to the left, with its first row
    /// selected.
    fn step_menu(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = self.open else { return };
        let count = self.menus.len() as isize;
        let next = (1..count)
            .map(|step| (open as isize + delta * step).rem_euclid(count) as usize)
            .find(|&index| !self.menus[index].disabled);
        if let Some(next) = next {
            self.open(next, window, cx);
            self.step_item(1, window, cx);
        }
    }

    /// The next row that can run, or with -1 the one before. It goes around.
    fn step_item(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(menu) = self.open.and_then(|open| self.menus.get(open)) else {
            return;
        };
        let rows: Vec<(usize, usize)> = (menu.sections.iter().enumerate())
            .flat_map(|(section, items)| {
                let rows = items.iter().enumerate();
                rows.map(move |(row, item)| (section, row, item))
            })
            .filter(|(_, _, item)| self.is_enabled(item, window, cx))
            .map(|(section, row, _)| (section, row))
            .collect();
        let count = rows.len() as isize;
        let at = self
            .selected
            .and_then(|at| rows.iter().position(|&row| row == at));
        self.selected = match (at, delta > 0) {
            _ if count == 0 => None,
            (Some(at), _) => Some(rows[(at as isize + delta).rem_euclid(count) as usize]),
            (None, true) => rows.first().copied(),
            (None, false) => rows.last().copied(),
        };
        if let Some((section, row)) = self.selected {
            self.scroll.scroll_to_item(menu.child_index(section, row));
        }
        cx.notify();
    }

    /// Closes the open menu and gives the keys back. Returns where its items
    /// run.
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Back> {
        self.open.take()?;
        self.selected = None;
        let back = std::mem::replace(&mut self.back, Back::Window);
        if let Back::Focus(focus) = &back
            && focus.is_rendered(window)
            // A question over the menu has the keys, and gives them back itself.
            && !window.has_active_prompt()
        {
            focus.focus(window, cx);
        }
        cx.notify();
        Some(back)
    }

    /// The action of a row of the open menu, which closes.
    fn take(
        &mut self,
        section: usize,
        row: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<(Box<dyn Action>, Back)> {
        let menu = self.menus.get(self.open?)?;
        let action = menu.sections.get(section)?.get(row)?.action.boxed_clone();
        Some((action, self.close(window, cx)?))
    }

    /// Runs a row. The strip is not borrowed meanwhile, as what runs may draw.
    fn choose(
        this: &WeakEntity<Self>,
        section: usize,
        row: usize,
        window: &mut Window,
        cx: &mut App,
    ) {
        let chosen = this.update(cx, |this, cx| this.take(section, row, window, cx));
        match chosen {
            Ok(Some((action, Back::Window))) => window.dispatch_action(action, cx),
            Ok(Some((action, Back::Focus(focus)))) if focus.is_rendered(window) => {
                focus.dispatch_action(&*action, window, cx);
            }
            _ => {}
        }
    }

    /// Enter: runs the selected row. Nothing else sees the key.
    fn run_selected(this: &Entity<Self>, window: &mut Window, cx: &mut App) {
        let menu = this.read(cx);
        let selected = menu.selected.filter(|&(section, row)| {
            let item = menu
                .open
                .and_then(|open| menu.menus.get(open)?.sections.get(section)?.get(row));
            item.is_some_and(|item| menu.is_enabled(item, window, cx))
        });
        if let Some((section, row)) = selected {
            Self::choose(&this.downgrade(), section, row, window, cx);
        }
        // Running the row dispatches again, which lets the key go on when
        // nothing there handles the action. The menu is closed by then.
        cx.stop_propagation();
    }

    fn is_enabled(&self, item: &StripItem, window: &Window, cx: &App) -> bool {
        !item.disabled
            && match &self.back {
                // False once what had the keys is gone.
                Back::Focus(focus) => window.is_action_available_in(&*item.action, focus, cx),
                Back::Window => window.is_action_available(&*item.action, cx),
            }
    }

    /// A press on a button opens its menu, also in place of another one, or
    /// closes it if it is open.
    fn press(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        match self.open == Some(index) {
            true => {
                self.close(window, cx);
            }
            false => self.open(index, window, cx),
        }
    }

    fn button(&self, index: usize, menu: &StripMenu, cx: &Context<Self>) -> Stateful<Div> {
        let name = menu.name.clone();
        let (label, letter) = ACCESS_LETTERS.get(index).map_or_else(
            || (name.to_string(), 0..0),
            |&letter| access_label(&name, letter),
        );
        let underline = HighlightStyle {
            underline: Some(UnderlineStyle {
                thickness: px(1.0),
                ..Default::default()
            }),
            ..Default::default()
        };
        let marks = (self.alt_held || self.open.is_some()).then_some((letter, underline));
        let text = StyledText::new(label).with_highlights(marks);
        let button = widgets::menu_button_with_label(
            "app-menu",
            name.clone(),
            text,
            self.open == Some(index),
        )
        .debug_selector(|| format!("app-menu {name}"));
        let button = match menu.disabled {
            true => button.opacity(0.45),
            false => button.on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                    this.press(index, window, cx);
                }),
            ),
        };
        div().id(("app-menu", index)).relative().child(button)
    }

    /// The open menu, below its button.
    fn dropdown(&self, menu: &StripMenu, window: &Window, cx: &Context<Self>) -> Div {
        // Rows and dividers are all children of the list, which scrolls to the
        // selected row by its place among them.
        let mut children = Vec::new();
        for (section, items) in menu.sections.iter().enumerate() {
            if section > 0 {
                children.push(divider().into_any_element());
            }
            for (row, item) in items.iter().enumerate() {
                let this = cx.weak_entity();
                let enabled = self.is_enabled(item, window, cx);
                let is_selected = self.selected == Some((section, row));
                let place = children.len();
                let row = strip_row(place, item, enabled, is_selected, move |window, cx| {
                    Self::choose(&this, section, row, window, cx);
                });
                children.push(row.into_any_element());
            }
        }
        let list = div()
            .id("app-menu-list")
            .debug_selector(|| "app-menu-list".to_owned())
            .track_scroll(&self.scroll)
            .min_h_0()
            .overflow_y_scroll()
            .py_1()
            .flex()
            .flex_col()
            .text_size(px(13.0))
            .children(children);
        let list = div()
            .occlude()
            .max_h(window.viewport_size().height - px(32.0))
            .flex()
            .flex_col()
            .floating()
            .child(list);
        div()
            .absolute()
            .top(px(STRIP_HEIGHT))
            .left_0()
            .child(deferred(anchored().snap_to_window().child(list)).priority(2))
    }

    /// Covers the window below the strip, so that a press next to the open menu
    /// only closes it, while one on another button of the strip opens that.
    fn backdrop(window: &Window, cx: &Context<Self>) -> Div {
        // The strip is at the top of the window, so this is the rest of it. A
        // larger one would be moved up over the strip to fit in the window.
        let below = window.viewport_size();
        let cover = anchored().position_mode(AnchoredPositionMode::Local).child(
            div()
                .occlude()
                .w(below.width)
                .h(below.height - px(STRIP_HEIGHT))
                .on_any_mouse_down(cx.listener(|this, _, window, cx| {
                    window.prevent_default();
                    this.close(window, cx);
                })),
        );
        div()
            .absolute()
            .top(px(STRIP_HEIGHT))
            .left_0()
            .child(deferred(cover).priority(1))
    }
}

/// The row of the strip is this high.
pub const STRIP_HEIGHT: f32 = 24.0;

impl Render for AppMenu {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.menus.is_empty() {
            self.menus = read_menus(cx);
        }
        let buttons = self.menus.iter().enumerate().map(|(index, menu)| {
            let button = self.button(index, menu, cx);
            match self.open == Some(index) {
                true => button.child(self.dropdown(menu, window, cx)),
                false => button,
            }
        });
        let buttons: Vec<_> = buttons.collect();
        let backdrop = self.open.is_some().then(|| Self::backdrop(window, cx));
        let no_text = self.open.is_some().then(no_text_input);
        div()
            .id("app-menu-strip")
            .debug_selector(|| "app-menu-strip".to_owned())
            .flex_none()
            .relative()
            .h(px(STRIP_HEIGHT))
            .px_1()
            .flex()
            .items_center()
            .bg(theme::panel())
            .border_b_1()
            .border_color(theme::border())
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .on_any_mouse_down(cx.listener(|this, _, window, cx| {
                this.close(window, cx);
            }))
            .children(backdrop)
            .children(no_text)
            .children(buttons)
    }
}

/// While a menu is open, what an input method sends goes nowhere. What has
/// the keys keeps them, so that the items of the menu still run there.
fn no_text_input() -> impl IntoElement {
    let take = canvas(
        |_, _, _| {},
        |_, _, window, cx| {
            if let Some(focus) = window.focused(cx) {
                window.handle_input(&focus, NoTextInput, cx);
            }
        },
    );
    // The window gives the platform the input handler painted last, so this
    // one is painted after everything else.
    deferred(take).priority(usize::MAX)
}

/// Takes no text: it inserts nothing, marks nothing and shows nothing.
struct NoTextInput;

impl InputHandler for NoTextInput {
    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut App,
    ) -> Option<UTF16Selection> {
        None
    }

    fn marked_text_range(&mut self, _: &mut Window, _: &mut App) -> Option<Range<usize>> {
        None
    }

    fn text_for_range(
        &mut self,
        _: Range<usize>,
        _: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut App,
    ) -> Option<String> {
        None
    }

    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        _: &str,
        _: &mut Window,
        _: &mut App,
    ) {
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        _: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        _: &mut App,
    ) {
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut App) {}

    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        _: &mut Window,
        _: &mut App,
    ) -> Option<Bounds<Pixels>> {
        None
    }

    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut App,
    ) -> Option<usize> {
        None
    }

    fn accepts_text_input(&mut self, _: &mut Window, _: &mut App) -> bool {
        false
    }
}

/// The line between two sections of a menu.
fn divider() -> Div {
    div()
        .flex_none()
        .my_1()
        .border_t_1()
        .border_color(theme::divider())
}

/// A row of a menu, which looks like those of the menus in the window.
fn strip_row(
    index: usize,
    item: &StripItem,
    enabled: bool,
    is_selected: bool,
    run: impl Fn(&mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let label = item.label.clone();
    let row = div()
        .id(("app-menu-item", index))
        .debug_selector(|| label.to_string())
        .relative()
        .h(px(24.0))
        .px_3()
        .flex()
        .items_center()
        .gap_2()
        .whitespace_nowrap()
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
        .when(!enabled, |row| row.opacity(0.45))
        .when(is_selected, |row| row.bg(theme::accent_soft()))
        .when(enabled, |row| {
            row.cursor_pointer()
                .hover(|style| style.bg(theme::accent_soft()))
                .on_click(move |_, window, cx| run(window, cx))
        });
    widgets::findable(row, "menu-item", label.clone())
        .child(widgets::check(item.checked))
        .child(div().flex_1().child(label))
        .child(
            div()
                .pl_4()
                .text_color(theme::text_dim())
                .child(item.hint.clone()),
        )
}

fn access_label(name: &str, letter: char) -> (String, Range<usize>) {
    if let Some((index, found)) = name
        .char_indices()
        .find(|(_, it)| it.eq_ignore_ascii_case(&letter))
    {
        return (name.to_owned(), index..index + found.len_utf8());
    }
    let index = name.len() + 1;
    (
        format!("{name}({})", letter.to_ascii_uppercase()),
        index..index + 1,
    )
}

/// Keeps the menu at the edge when its selected item has scrolled away.
pub fn menu_position(at: Point<Pixels>, visible: Bounds<Pixels>) -> Point<Pixels> {
    let edge = px(1.0);
    let last = visible.bottom_right() - point(edge, edge);
    at.clamp(&visible.origin, &last.max(&visible.origin))
}

fn read_menus(cx: &App) -> Vec<StripMenu> {
    cx.get_menus().map(strip_menus).unwrap_or_default()
}

/// One menu of the strip, such as File.
pub struct StripMenu {
    pub name: SharedString,
    pub disabled: bool,
    /// Groups of items, with a divider between each two.
    pub sections: Vec<Vec<StripItem>>,
}

impl StripMenu {
    /// The place of a row among the rows and dividers of the drawn menu.
    fn child_index(&self, section: usize, row: usize) -> usize {
        let before: usize = self.sections[..section].iter().map(Vec::len).sum();
        before + section + row
    }
}

pub struct StripItem {
    /// The name in the menu, after the names of the submenus it is in, such as
    /// "Takes > Show/Hide Takes".
    pub label: SharedString,
    pub action: Box<dyn Action>,
    pub disabled: bool,
    pub checked: bool,
    /// The key of the command, such as Ctrl+Shift+Z. Empty if it has none.
    pub hint: String,
}

/// The menus of the strip. Each submenu becomes sections of its own.
pub fn strip_menus(menus: Vec<OwnedMenu>) -> Vec<StripMenu> {
    menus
        .into_iter()
        .map(|menu| {
            let mut sections = Sections::default();
            sections.add(menu.items, "", false);
            StripMenu {
                name: menu.name,
                disabled: menu.disabled,
                sections: sections.finish(),
            }
        })
        .collect()
}

#[derive(Default)]
struct Sections {
    done: Vec<Vec<StripItem>>,
    current: Vec<StripItem>,
}

impl Sections {
    fn add(&mut self, items: Vec<OwnedMenuItem>, prefix: &str, is_disabled: bool) {
        for item in items {
            match item {
                OwnedMenuItem::Separator | OwnedMenuItem::SystemMenu(_) => self.divide(),
                OwnedMenuItem::Submenu(submenu) => {
                    self.divide();
                    let prefix = format!("{prefix}{} > ", submenu.name);
                    self.add(submenu.items, &prefix, is_disabled || submenu.disabled);
                    self.divide();
                }
                OwnedMenuItem::Action {
                    name,
                    action,
                    checked,
                    disabled,
                    ..
                } => {
                    let hint = hint(action.as_ref());
                    self.current.push(StripItem {
                        label: format!("{prefix}{name}").into(),
                        action,
                        disabled: is_disabled || disabled,
                        checked,
                        hint,
                    });
                }
            }
        }
    }

    fn divide(&mut self) {
        if !self.current.is_empty() {
            self.done.push(std::mem::take(&mut self.current));
        }
    }

    fn finish(mut self) -> Vec<Vec<StripItem>> {
        self.divide();
        self.done
    }
}

fn hint(action: &dyn Action) -> String {
    COMMANDS
        .iter()
        .find(|command| (command.action)().partial_eq(action))
        .map(Command::key_hint)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use gpui::{Menu, MenuItem, TestAppContext};

    use super::*;
    use crate::commands::*;
    use crate::updates::Version;

    fn recents() -> Vec<PathBuf> {
        [
            "/music/a/Song.moss",
            "/music/b/Song.moss",
            "/music/Other.moss",
        ]
        .into_iter()
        .map(PathBuf::from)
        .collect()
    }

    /// The menus that the menu bar was given, and the strip made from them.
    fn menus(cx: &mut TestAppContext) -> (Vec<OwnedMenu>, Vec<StripMenu>) {
        cx.update(|cx| {
            let update = Version::parse("9.8.7");
            cx.set_menus(app_menus(&recents(), &[], &[], update, Default::default()));
            let given = cx.get_menus().expect("the menus are set");
            (given.clone(), strip_menus(given))
        })
    }

    fn items(strip: &[StripMenu]) -> impl Iterator<Item = &StripItem> {
        strip.iter().flat_map(|menu| &menu.sections).flatten()
    }

    fn find<'a>(strip: &'a [StripMenu], label: &str) -> &'a StripItem {
        items(strip)
            .find(|item| item.label == label)
            .unwrap_or_else(|| panic!("missing {label}"))
    }

    /// The names and actions of all items, those in submenus too.
    fn actions(items: &[OwnedMenuItem], out: &mut Vec<(String, Box<dyn Action>)>) {
        for item in items {
            match item {
                OwnedMenuItem::Submenu(menu) => actions(&menu.items, out),
                OwnedMenuItem::Action { name, action, .. } => {
                    out.push((name.clone(), action.boxed_clone()));
                }
                OwnedMenuItem::Separator | OwnedMenuItem::SystemMenu(_) => {}
            }
        }
    }

    #[gpui::test]
    fn every_item_of_the_menu_bar_is_in_the_strip_once(cx: &mut TestAppContext) {
        let (given, strip) = menus(cx);

        let mut wanted = Vec::new();
        for menu in &given {
            actions(&menu.items, &mut wanted);
        }

        assert_eq!(items(&strip).count(), wanted.len());
        for (name, action) in &wanted {
            let found = items(&strip)
                .filter(|item| {
                    (item.label == name.as_str() || item.label.ends_with(&format!(" > {name}")))
                        && item.action.partial_eq(action.as_ref())
                })
                .count();
            assert_eq!(found, 1, "{name}");
        }
        let opened: Vec<PathBuf> = items(&strip)
            .filter_map(|item| item.action.as_any().downcast_ref::<OpenRecent>())
            .map(|open| open.path.clone())
            .collect();
        assert_eq!(opened, recents());
    }

    #[gpui::test]
    fn submenus_are_sections_named_after_them(cx: &mut TestAppContext) {
        let (_, strip) = menus(cx);

        for (menu, label) in [
            ("File", "Open Recent > Song".to_owned()),
            ("File", "Open Recent > Other".to_owned()),
            (
                "File",
                format!("Import > {}", Command::of::<ImportMidi>().label()),
            ),
            (
                "File",
                format!("Export > {}", Command::of::<ExportTrack>().label()),
            ),
            (
                "File",
                format!("Export > {}", Command::of::<ExportMidi>().label()),
            ),
            (
                "File",
                format!("Bounce > {}", Command::of::<BounceTrack>().label()),
            ),
            (
                "Functions",
                format!("Takes > {}", Command::of::<ToggleTakes>().label()),
            ),
            (
                "Mix",
                format!(
                    "Delete Automation > {}",
                    Command::of::<DeleteAllAutomation>().label()
                ),
            ),
        ] {
            let menu = strip.iter().find(|strip| strip.name == menu).unwrap();
            let section = menu
                .sections
                .iter()
                .find(|section| section.iter().any(|item| item.label == label))
                .unwrap_or_else(|| panic!("missing {label}"));
            let (submenu, _) = label.split_once(" > ").unwrap();
            for item in section {
                assert!(
                    item.label.starts_with(&format!("{submenu} > ")),
                    "{}",
                    item.label
                );
            }
        }
        let import_audio = find(&strip, "Import > Audio File\u{2026}");
        assert!(import_audio.action.partial_eq(&ImportAudio));
    }

    #[gpui::test]
    fn hints_show_the_pc_keys_of_the_commands(cx: &mut TestAppContext) {
        let (_, strip) = menus(cx);

        assert_eq!(find(&strip, "Redo").hint, "Ctrl+Shift+Z");
        assert_eq!(find(&strip, "Open Recent > Song").hint, "");
        assert_eq!(find(&strip, "Update to Moss 9.8.7\u{2026}").hint, "");
    }

    #[gpui::test]
    fn the_pc_menus_put_their_commands_in_file_edit_window_and_help(cx: &mut TestAppContext) {
        let (_, strip) = menus(cx);
        let names: Vec<_> = strip.iter().map(|menu| menu.name.as_ref()).collect();
        assert_eq!(
            names,
            [
                "File",
                "Edit",
                "Track",
                "Navigate",
                "Record",
                "Mix",
                "Functions",
                "View",
                "Window",
                "Help",
            ],
        );
        let file = strip[0].sections.last().unwrap();
        let quit = if cfg!(windows) { "Exit" } else { "Quit Moss" };
        assert_eq!(file.len(), 1);
        assert_eq!(file[0].label, quit);
        assert!(file[0].action.partial_eq(&Quit));
        let edit = strip[1].sections.last().unwrap();
        assert_eq!(edit.len(), 1);
        assert!(edit[0].action.partial_eq(&Settings));
        let window = strip[8].sections.last().unwrap();
        assert!(window[0].action.partial_eq(&ToggleFullScreen));
        assert_eq!(window[0].hint, "F11");
        assert!(window[1].action.partial_eq(&Minimize));
        let help = &strip[9].sections;
        assert_eq!(help.iter().map(Vec::len).collect::<Vec<_>>(), [2, 1]);
        assert!(help[0][0].action.partial_eq(&CheckForUpdates));
        assert!(help[0][1].action.partial_eq(&WhatsNew));
        assert!(help[1][0].action.partial_eq(&ReportProblem));
    }

    #[gpui::test]
    fn access_letters_are_unique_and_free_of_alt_commands(cx: &mut TestAppContext) {
        let (_, strip) = menus(cx);
        assert_eq!(ACCESS_LETTERS.len(), strip.len());
        assert_eq!(
            ACCESS_LETTERS,
            ['f', 'e', 't', 'n', 'c', 'm', 'u', 'v', 'w', 'h']
        );
        for letter in ACCESS_LETTERS {
            let alt = format!("Alt+{}", letter.to_ascii_uppercase());
            assert!(COMMANDS.iter().all(|it| it.key_hint() != alt), "{alt}");
        }
    }

    #[test]
    fn access_letters_keep_the_case_of_the_label_and_follow_chinese_names() {
        for (name, letter, shown, underlined) in [
            ("File", 'f', "File", "F"),
            ("Record", 'c', "Record", "c"),
            ("文件", 'f', "文件(F)", "F"),
        ] {
            let (label, range) = access_label(name, letter);
            assert_eq!(label, shown);
            assert_eq!(&label[range], underlined);
        }
    }

    mod in_windows {
        use std::cell::Cell;
        use std::rc::Rc;
        use std::time::Duration;

        use gpui::{
            ClipboardItem, Entity, EntityInputHandler, Focusable, Modifiers, MouseButton, Pixels,
            Point, TestAppContext, VisualTestContext, point, size,
        };
        use moss_project_model::{Automated, ChangeKind, Project, TrackId, demo};
        use moss_project_session::Session;

        use super::*;
        use crate::file_dialogs::{self, Wanted};
        use crate::presenters::devices::SessionDevices;
        use crate::presenters::library::Library;
        use crate::presenters::support;
        use crate::project_window::ProjectWindow;
        use crate::project_window::workspace::Workspace;
        use crate::settings_window::{self, SettingsWindow};
        use crate::start_window::{StartData, StartWindow};
        use crate::timeline::Tool;
        use crate::widgets::text_field::TextField;

        struct Rig<'a> {
            document: Entity<Workspace>,
            shell: Entity<ProjectWindow>,
            cx: &'a mut VisualTestContext,
            _parts: support::Rig,
        }

        /// A project with regions, in a window in front, with the menus of the
        /// menu bar.
        fn project(cx: &mut TestAppContext) -> Rig<'_> {
            let parts = support::Rig::without_project("strip");
            let session = Session::with_editor(demo::editor(40, 7), parts.setup()).unwrap();
            let document = cx.new(|_| Workspace::demo(session));
            let library = cx.update(|cx| {
                bind_keys(cx);
                listen(cx);
                cx.set_menus(app_menus(&[], &[], &[], None, Default::default()));
                let devices = SessionDevices::new(parts.profile.clone(), parts.keyboards.clone());
                devices.attach(&document);
                settings_window::install(parts.folder().into(), Rc::new(devices), cx);
                Library::new(Rc::default(), cx)
            });
            let (shell, cx) = cx.add_window_view(|window, cx| {
                ProjectWindow::new(document.clone(), &library, None, None, window, cx)
            });
            cx.simulate_resize(size(px(1440.0), px(860.0)));
            cx.update(|window, _| window.activate_window());
            cx.run_until_parked();
            Rig {
                document,
                shell,
                cx,
                _parts: parts,
            }
        }

        fn click(cx: &mut VisualTestContext, selector: &'static str) {
            let at = cx
                .debug_bounds(selector)
                .unwrap_or_else(|| panic!("missing {selector}"))
                .center();
            cx.simulate_click(at, Modifiers::default());
            cx.run_until_parked();
        }

        fn is_open(cx: &mut VisualTestContext) -> bool {
            cx.debug_bounds("app-menu-list").is_some()
        }

        #[gpui::test]
        fn the_menu_bar_hides_the_tooltip_of_a_project_button(cx: &mut TestAppContext) {
            let r = project(cx);
            let stop = r.cx.debug_bounds("stop").unwrap().center();
            let tip = "Stop. Again, Go to Beginning";
            r.cx.simulate_mouse_move(stop, None, Modifiers::default());
            r.cx.executor().advance_clock(Duration::from_secs(1));
            r.cx.run_until_parked();
            assert!(r.cx.debug_bounds(tip).is_some());

            r.cx.dispatch_action(ToggleMenus);
            r.cx.run_until_parked();
            assert!(is_open(r.cx));
            assert!(r.cx.debug_bounds(tip).is_none());
        }

        /// Opens a menu of the strip and clicks one of its items.
        fn choose(cx: &mut VisualTestContext, menu: &'static str, item: &'static str) {
            click(cx, menu);
            assert!(is_open(cx), "{menu}");
            click(cx, item);
            assert!(!is_open(cx), "{item}");
        }

        impl Rig<'_> {
            fn project(&self) -> Project {
                self.cx.read(|cx| self.document.read(cx).project().clone())
            }

            fn regions(&self) -> Vec<moss_project_model::ClipId> {
                self.cx
                    .read(|cx| self.document.read(cx).selection().regions.clone())
            }

            fn has_copied_regions(&self) -> bool {
                self.cx
                    .read(|cx| !self.shell.read(cx).timeline.read(cx).clipboard.is_empty())
            }

            fn select_a_region(&mut self) {
                let project = self.project();
                let clip = project.clips().next().unwrap();
                let (track, id) = (clip.track, clip.id);
                self.document
                    .update(self.cx, |w, cx| w.select(Some(track), vec![id], cx));
                // The window tells its parts about the selection.
                let shell = self.shell.clone();
                self.cx
                    .update(|window, cx| shell.update(cx, |shell, cx| shell.tick(window, cx)));
                self.cx.run_until_parked();
                assert_eq!(self.regions(), [id]);
            }

            /// The name of the selected track in the inspector, being edited with
            /// all of it selected.
            fn rename_track(&mut self) -> FocusHandle {
                let at = self.cx.debug_bounds("track-name").unwrap().center();
                for count in [1, 2] {
                    self.cx.simulate_event(gpui::MouseDownEvent {
                        position: at,
                        button: MouseButton::Left,
                        modifiers: Modifiers::default(),
                        click_count: count,
                        first_mouse: false,
                    });
                    self.cx.simulate_event(gpui::MouseUpEvent {
                        position: at,
                        button: MouseButton::Left,
                        modifiers: Modifiers::default(),
                        click_count: count,
                    });
                }
                self.cx.run_until_parked();
                let field = self.cx.update(|window, cx| window.focused(cx)).unwrap();
                let project = self.shell.read_with(self.cx, |s, _| s.focus.clone());
                assert_ne!(field, project);
                field
            }
        }

        #[gpui::test]
        fn a_nested_command_without_a_key_runs_from_the_strip(cx: &mut TestAppContext) {
            let r = project(cx);
            let track = r.project().tracks_in_order()[0].id;
            let curves = [Automated::Volume(track), Automated::Pan(TrackId::OUTPUT)];
            r.document.update(r.cx, |w, cx| {
                for of in curves {
                    w.edit(cx, |e| e.add_points(of, &[(0, 0.25)])).unwrap();
                }
            });
            r.cx.run_until_parked();
            let label = Command::of::<DeleteAllAutomation>().label();
            assert_eq!(label, "Delete All Track Automation");
            assert_eq!(Command::of::<DeleteAllAutomation>().key_hint(), "");

            choose(
                r.cx,
                "app-menu Mix",
                "Delete Automation > Delete All Track Automation",
            );

            let project = r.project();
            for of in curves {
                assert!(project.points(of).is_empty(), "{of:?}");
            }
        }

        #[gpui::test]
        fn copy_in_a_text_field_copies_its_text_and_not_the_region(cx: &mut TestAppContext) {
            let mut r = project(cx);
            r.select_a_region();
            let selected = r.regions();
            let name = r.project().tracks_in_order()[0].name.clone();
            let field = r.rename_track();
            r.cx.write_to_clipboard(ClipboardItem::new_string("before".into()));

            choose(r.cx, "app-menu Edit", "Copy");

            let copied = r.cx.read_from_clipboard().and_then(|item| item.text());
            assert_eq!(copied.as_deref(), Some(name.as_str()));
            assert!(!r.has_copied_regions());
            assert_eq!(r.regions(), selected);
            let still = r.cx.update(|window, _| field.is_focused(window));
            assert!(still, "the field keeps the keys");
        }

        #[gpui::test]
        fn copy_with_the_tracks_focused_copies_the_region(cx: &mut TestAppContext) {
            let mut r = project(cx);
            r.select_a_region();
            r.shell
                .update_in(r.cx, |shell, window, cx| shell.focus_tracks(window, cx));
            r.cx.run_until_parked();
            assert!(!r.has_copied_regions());

            choose(r.cx, "app-menu Edit", "Copy");

            assert!(r.has_copied_regions());
        }

        #[gpui::test]
        fn closing_a_menu_runs_nothing(cx: &mut TestAppContext) {
            let mut r = project(cx);
            r.select_a_region();
            let before = r.project();
            let selected = r.regions();
            let focus = r.cx.update(|window, cx| window.focused(cx));
            // Escape in the tracks would also put the Pointer back.
            r.shell.update(r.cx, |shell, cx| {
                shell.timeline.update(cx, |t, _| t.tool = Tool::Pencil);
            });
            r.cx.write_to_clipboard(ClipboardItem::new_string("kept".into()));
            let away: Point<Pixels> = point(px(900.0), px(500.0));
            type Close = fn(&mut VisualTestContext, Point<Pixels>);
            let ways: [(&str, Close); 4] = [
                ("Escape", |cx, _| {
                    cx.simulate_keystrokes("escape");
                    release(cx, "escape");
                }),
                ("a click next to it", |cx, at| {
                    cx.simulate_click(at, Modifiers::default());
                }),
                ("the right button next to it", |cx, at| {
                    cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::default());
                    cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::default());
                }),
                ("another window", |cx, _| cx.deactivate_window()),
            ];
            for menu in ["app-menu Edit", "app-menu Track", "app-menu Navigate"] {
                for (way, close) in ways {
                    r.cx.update(|window, _| window.activate_window());
                    click(r.cx, menu);
                    assert!(is_open(r.cx), "{menu}");
                    close(r.cx, away);
                    r.cx.run_until_parked();
                    assert!(!is_open(r.cx), "{menu}, then {way}");
                    assert_eq!(r.project(), before, "{menu}, then {way}");
                    assert_eq!(r.regions(), selected, "{menu}, then {way}");
                    assert!(!r.has_copied_regions(), "{menu}, then {way}");
                    let text = r.cx.read_from_clipboard().and_then(|item| item.text());
                    assert_eq!(text.as_deref(), Some("kept"), "{menu}, then {way}");
                    let tool = r.cx.read(|cx| r.shell.read(cx).timeline.read(cx).tool);
                    assert_eq!(tool, Tool::Pencil, "{menu}, then {way}");
                    let now = r.cx.update(|window, cx| window.focused(cx));
                    assert_eq!(now, focus, "{menu}, then {way}");
                    let transport =
                        r.cx.read(|cx| r.document.read(cx).session().transport().clone());
                    assert!(
                        !transport.playing && !transport.recording,
                        "{menu}, then {way}"
                    );
                }
            }
        }

        #[gpui::test]
        fn a_press_on_another_menu_opens_it_and_keeps_where_the_items_run(cx: &mut TestAppContext) {
            let mut r = project(cx);
            r.select_a_region();
            let name = r.project().tracks_in_order()[0].name.clone();
            let field = r.rename_track();
            let new_tracks = Command::of::<NewTracks>().label();

            click(r.cx, "app-menu Edit");
            assert!(r.cx.debug_bounds("Copy").is_some());
            click(r.cx, "app-menu Track");

            assert!(is_open(r.cx), "one press opens Track");
            assert!(r.cx.debug_bounds(new_tracks).is_some());
            assert!(r.cx.debug_bounds("Copy").is_none());
            click(r.cx, "app-menu Track");
            assert!(!is_open(r.cx), "a press on the open one closes it");

            click(r.cx, "app-menu Track");
            click(r.cx, "app-menu Edit");
            r.cx.write_to_clipboard(ClipboardItem::new_string("before".into()));
            click(r.cx, "Copy");
            let copied = r.cx.read_from_clipboard().and_then(|item| item.text());
            assert_eq!(copied.as_deref(), Some(name.as_str()));
            assert!(r.cx.update(|window, _| field.is_focused(window)));
        }

        #[gpui::test]
        fn nothing_runs_when_what_had_the_keys_is_gone(cx: &mut TestAppContext) {
            let mut r = project(cx);
            r.select_a_region();
            let name = r.project().tracks_in_order()[0].name.clone();
            r.rename_track();
            // File, Edit, then down to Copy.
            let to_copy = "f10 right down down down";
            let clipboard = |r: &mut Rig| r.cx.read_from_clipboard().and_then(|i| i.text());
            r.cx.write_to_clipboard(ClipboardItem::new_string("before".into()));
            r.cx.simulate_keystrokes(to_copy);
            r.cx.simulate_keystrokes("enter");
            assert_eq!(clipboard(&mut r).as_deref(), Some(name.as_str()));
            r.cx.write_to_clipboard(ClipboardItem::new_string("before".into()));

            r.cx.simulate_keystrokes(to_copy);
            // The inspector goes, and the name with it.
            r.shell.update(r.cx, |shell, cx| shell.toggle_inspector(cx));
            r.cx.run_until_parked();
            r.cx.simulate_keystrokes("enter");
            assert!(is_open(r.cx), "Enter ran nothing");
            click(r.cx, "Copy");

            assert!(is_open(r.cx), "Copy cannot be clicked");
            assert!(!r.has_copied_regions());
            assert_eq!(clipboard(&mut r).as_deref(), Some("before"));
        }

        #[gpui::test]
        fn the_strip_counts_in_the_height_of_the_window(cx: &mut TestAppContext) {
            let mut r = project(cx);
            r.select_a_region();
            let height = px(500.0);
            r.cx.simulate_resize(size(px(1440.0), height));
            r.shell.update_in(r.cx, |shell, window, cx| {
                shell.open_lower(crate::project_window::layout::Lower::Editor, window, cx);
            });
            r.document
                .update(r.cx, |w, cx| w.complain("Something went wrong.", cx));
            r.cx.run_until_parked();

            let strip = r.cx.debug_bounds("app-menu-strip").unwrap();
            assert_eq!(strip.size.height, px(STRIP_HEIGHT));
            let bars = px(crate::project_window::layout::BARS_HEIGHT);
            let editor = r.cx.debug_bounds("region-editor").unwrap();
            assert_eq!(editor.bottom(), height);
            // The tracks keep the least they may have.
            assert_eq!(editor.top() - bars, px(160.0));
            let lanes =
                r.cx.read(|cx| r.shell.read(cx).timeline.read(cx).areas.lanes);
            let notice = r.cx.debug_bounds("notice").unwrap();
            // As in a window without the strip, a little below the ruler.
            assert_eq!(notice.top() - lanes.top(), px(10.0));
        }

        fn playhead(r: &Rig) -> f64 {
            r.cx.read(|cx| r.document.read(cx).playhead())
        }

        #[gpui::test]
        fn the_keys_open_a_menu_and_run_the_selected_item_once(cx: &mut TestAppContext) {
            let r = project(cx);
            let one_bar = r.project().bars().at(0).end as f64;
            assert_eq!(playhead(&r), 0.0);

            // File, Edit, Track, Navigate.
            r.cx.simulate_keystrokes("f10 right right right");
            assert!(is_open(r.cx));
            assert_eq!(playhead(&r), 0.0, "Right moves through the menus only");
            // Play or Stop, Play from Selection, Go to Beginning, Go to End of
            // Last Region, Go to Position, Rewind, Forward.
            r.cx.simulate_keystrokes("down down down down down down");
            assert_eq!(playhead(&r), 0.0, "Down moves through the rows only");
            // Enter is also Go to Beginning in the project, which must not run.
            r.cx.simulate_keystrokes("enter");

            assert!(!is_open(r.cx));
            assert_eq!(playhead(&r), one_bar);
            let transport =
                r.cx.read(|cx| r.document.read(cx).session().transport().clone());
            assert!(!transport.playing);
        }

        /// X11 does not say of a press that it is a repeat.
        fn repeat(cx: &mut VisualTestContext, key: &'static str) {
            for _ in 0..5 {
                cx.executor().advance_clock(Duration::from_millis(500));
                cx.simulate_keystrokes(key);
            }
        }

        fn release(cx: &mut VisualTestContext, key: &'static str) {
            let keystroke = gpui::Keystroke::parse(key).unwrap();
            cx.simulate_event(gpui::KeyUpEvent { keystroke });
        }

        #[gpui::test]
        fn a_fresh_escape_closes_the_menu_after_a_chooser_cancels_on_wayland(
            cx: &mut TestAppContext,
        ) {
            let (_parts, cx) = start(cx);
            cx.update(|_, cx| {
                cx.default_global::<Keys>().is_x11 = false;
                file_dialogs::open(Wanted::Folder, cx).detach();
            });
            assert!(cx.did_prompt_for_paths());
            cx.simulate_path_prompt_response(|_| None);
            cx.run_until_parked();
            click(cx, "app-menu Edit");
            assert!(is_open(cx));
            cx.simulate_keystrokes("escape");
            cx.run_until_parked();
            assert!(!is_open(cx));
        }

        /// Only Linux has file panels in another program.
        #[cfg(target_os = "linux")]
        #[gpui::test]
        fn a_key_already_down_cannot_choose_or_close_a_menu(cx: &mut TestAppContext) {
            let (_parts, cx) = start(cx);
            cx.update(|_, cx| pretend_x11(cx));
            let count = cx.windows().len();
            for (key, windows) in [("escape", count), ("enter", count + 1)] {
                // Help: Check for Updates, What's New.
                cx.simulate_keystrokes("alt-h down");
                cx.run_until_parked();
                assert!(is_open(cx));
                cx.update(|_, cx| key_is_down(key, cx));
                repeat(cx, key);
                assert!(is_open(cx), "{key}");
                assert_eq!(cx.windows().len(), count);

                release(cx, key);
                cx.simulate_keystrokes(key);
                cx.run_until_parked();
                assert!(!is_open(cx), "{key}");
                assert_eq!(cx.windows().len(), windows);
            }
        }

        #[gpui::test]
        fn a_key_that_stays_down_after_a_menu_does_nothing_more(cx: &mut TestAppContext) {
            let r = project(cx);
            r.document.update(r.cx, |w, cx| {
                w.with_session(cx, |session| session.seek(480));
            });
            r.cx.simulate_keystrokes("f10");
            repeat(r.cx, "f10");
            assert!(is_open(r.cx), "F10 opens the menu once");
            release(r.cx, "f10");

            // Navigate > Forward, as above. Enter alone is Go to Beginning.
            r.cx.simulate_keystrokes("right right right down down down down down down enter");
            let there = playhead(&r);
            assert!(there > 480.0);
            repeat(r.cx, "enter");
            assert_eq!(playhead(&r), there);
            release(r.cx, "enter");
            r.cx.simulate_keystrokes("enter");
            assert_eq!(playhead(&r), 0.0, "a new press of Enter counts");

            // Its key may come up in a window that has no strip.
            r.cx.simulate_keystrokes("f10 right right right down down down down down down enter");
            assert_ne!(playhead(&r), 0.0);
            r.cx.executor().advance_clock(Duration::from_secs(2));
            r.cx.simulate_keystrokes("enter");
            assert_eq!(playhead(&r), 0.0);
        }

        /// Enter closes the notes, so a held one would close what it has just opened.
        #[gpui::test]
        fn a_key_that_stays_down_does_nothing_in_a_window_that_the_menu_opened(
            cx: &mut TestAppContext,
        ) {
            let (_parts, cx) = start(cx);
            let count = cx.windows().len();
            // Help: Check for Updates, What's New.
            cx.simulate_keystrokes("alt-h down enter");
            cx.run_until_parked();
            assert_eq!(cx.windows().len(), count + 1);
            let notes = *cx.windows().last().unwrap();
            for _ in 0..5 {
                cx.cx.executor().advance_clock(Duration::from_millis(500));
                cx.cx.simulate_keystrokes(notes, "enter");
            }
            assert_eq!(cx.windows().len(), count + 1);
            cx.cx.executor().advance_clock(Duration::from_secs(2));
            cx.cx.simulate_keystrokes(notes, "enter");
            assert_eq!(cx.windows().len(), count);

            // The notes see the key come up, so the next press counts at once.
            cx.simulate_keystrokes("alt-h down enter");
            cx.run_until_parked();
            let notes = *cx.windows().last().unwrap();
            let up = gpui::PlatformInput::KeyUp(KeyUpEvent {
                keystroke: gpui::Keystroke::parse("enter").unwrap(),
            });
            (cx.cx)
                .update_window(notes, |_, window, cx| window.dispatch_event(up, cx))
                .unwrap();
            cx.cx.simulate_keystrokes(notes, "enter");
            assert_eq!(cx.windows().len(), count);
        }

        #[gpui::test]
        fn keys_of_the_project_do_nothing_while_a_menu_is_open(cx: &mut TestAppContext) {
            let r = project(cx);
            let track = r.project().tracks_in_order()[0].id;
            r.document.update(r.cx, |w, cx| {
                w.edit(cx, |e| e.add_points(Automated::Volume(track), &[(0, 0.25)]))
                    .unwrap();
            });
            r.cx.run_until_parked();
            let history = |r: &Rig| r.cx.read(|cx| r.document.read(cx).session().history());
            let transport = |r: &Rig| {
                r.cx.read(|cx| r.document.read(cx).session().transport().clone())
            };
            // Record in this project only says that the instrument is missing.
            let notices = |r: &Rig| {
                r.cx.read(|cx| r.document.read(cx).notices.newest_first().count())
            };
            let before = (r.project(), history(&r));
            assert_eq!(notices(&r), 0);
            // Settings is bound in every context, so only a key that never gets
            // to the bindings keeps it shut.
            let keys = ["r", "space", "cmd-s", "cmd-z", "cmd-,"].map(pressed);

            r.cx.simulate_keystrokes("f10");
            assert!(is_open(r.cx));
            for key in keys {
                r.cx.simulate_keystrokes(&key);
                assert!(is_open(r.cx), "{key}");
                assert_eq!((r.project(), history(&r)), before, "{key}");
                let now = transport(&r);
                assert!(!now.playing && !now.recording, "{key}");
                assert_eq!(notices(&r), 0, "{key}");
                assert!(settings(r.cx).is_none(), "{key}");
            }

            // With the menu closed, each of them does what it does.
            r.cx.simulate_keystrokes("escape");
            assert!(!is_open(r.cx));
            r.cx.simulate_keystrokes(&pressed("cmd-z"));
            assert_ne!(r.project(), before.0, "Undo");
            let saves = |r: &Rig| {
                let history = history(r);
                history
                    .iter()
                    .filter(|e| e.kind == ChangeKind::Save)
                    .count()
            };
            let saved = saves(&r);
            r.cx.simulate_keystrokes(&pressed("cmd-s"));
            assert_eq!(saves(&r), saved + 1, "Save");
            r.cx.simulate_keystrokes("space");
            assert!(transport(&r).playing, "Play");
            r.cx.simulate_keystrokes("r");
            assert_eq!(notices(&r), 1, "Record");
            r.cx.simulate_keystrokes(&pressed("cmd-,"));
            assert!(settings(r.cx).is_some(), "Settings");
        }

        fn note(r: &mut Rig, key: &'static str, is_down: bool) {
            let keystroke = gpui::Keystroke::parse(key).unwrap();
            match is_down {
                true => r.cx.simulate_event(gpui::KeyDownEvent {
                    keystroke,
                    is_held: false,
                    prefer_character_input: false,
                }),
                false => r.cx.simulate_event(gpui::KeyUpEvent { keystroke }),
            }
        }

        fn held(r: &Rig) -> Vec<u8> {
            r.cx.read(|cx| r.document.read(cx).session().held_keys().collect())
        }

        #[gpui::test]
        fn a_held_note_stops_when_a_menu_opens_and_a_new_one_plays_after(cx: &mut TestAppContext) {
            let mut r = project(cx);
            r.shell
                .update_in(r.cx, |shell, window, cx| shell.toggle_typing(window, cx));
            r.cx.run_until_parked();
            note(&mut r, "a", true);
            let played = held(&r);
            assert_eq!(played.len(), 1, "a plays a note");

            click(r.cx, "app-menu Edit");

            assert!(held(&r).is_empty(), "the note stops when the menu opens");
            note(&mut r, "a", false);
            note(&mut r, "s", true);
            assert!(held(&r).is_empty(), "no note plays while the menu is open");
            note(&mut r, "s", false);
            r.cx.simulate_keystrokes("escape");
            assert!(!is_open(r.cx));
            note(&mut r, "a", true);
            assert_eq!(held(&r), played, "a plays again");
            note(&mut r, "a", false);
            assert!(held(&r).is_empty());
        }

        fn settings(cx: &mut VisualTestContext) -> Option<gpui::WindowHandle<SettingsWindow>> {
            cx.run_until_parked();
            cx.update(|_, cx| {
                (cx.windows().iter()).find_map(|window| window.downcast::<SettingsWindow>())
            })
        }

        fn start(cx: &mut TestAppContext) -> (support::Rig, &mut VisualTestContext) {
            let parts = support::Rig::without_project("strip-start");
            cx.update(|cx| {
                bind_keys(cx);
                listen(cx);
                cx.set_menus(app_menus(&[], &[], &[], None, Default::default()));
                let devices = SessionDevices::new(parts.profile.clone(), parts.keyboards.clone());
                settings_window::install(parts.folder().into(), Rc::new(devices), cx);
            });
            let data = StartData::without_recents(parts.folder().into());
            let (_, cx) =
                cx.add_window_view(|window, cx| StartWindow::new(data, false, window, cx));
            cx.simulate_resize(size(px(640.0), px(500.0)));
            cx.update(|window, _| window.activate_window());
            cx.run_until_parked();
            (parts, cx)
        }

        #[gpui::test]
        fn an_item_runs_where_the_keys_were_when_its_menu_opened(cx: &mut TestAppContext) {
            let (_parts, cx) = start(cx);
            // The name of the new project, all selected, has the keys.
            let field = cx.update(|window, cx| window.focused(cx)).unwrap();
            cx.write_to_clipboard(ClipboardItem::new_string("before".into()));
            click(cx, "app-menu Edit");
            // Something else takes the keys while the menu is open, as the keys
            // that move through the menu will.
            let elsewhere = cx.update(|window, cx| {
                let elsewhere = cx.focus_handle();
                elsewhere.focus(window, cx);
                elsewhere
            });
            assert!(cx.update(|window, _| elsewhere.is_focused(window)));
            assert!(is_open(cx));

            click(cx, "Copy");

            let copied = cx.read_from_clipboard().and_then(|item| item.text());
            assert_eq!(copied.as_deref(), Some("Untitled"));
            assert!(cx.update(|window, _| field.is_focused(window)));
        }

        #[gpui::test]
        fn the_keys_of_the_menu_win_over_those_of_the_start_window(cx: &mut TestAppContext) {
            let (_parts, cx) = start(cx);
            let field = cx.update(|window, cx| window.focused(cx)).unwrap();
            assert!(settings(cx).is_none());

            // Left and Right would change the page, and Enter would make the project.
            cx.simulate_keystrokes("alt-e left right up enter");

            assert!(settings(cx).is_some());
            assert!(!is_open(cx));
            assert!(cx.update(|window, _| field.is_focused(window)));
            // The name is still all selected, so no arrow got to it.
            cx.write_to_clipboard(ClipboardItem::new_string("before".into()));
            cx.simulate_keystrokes(&pressed("cmd-c"));
            let copied = cx.read_from_clipboard().and_then(|item| item.text());
            assert_eq!(copied.as_deref(), Some("Untitled"));
        }

        #[cfg(target_os = "linux")]
        #[gpui::test]
        fn a_question_in_the_start_window_has_the_keys_while_a_menu_is_open(
            cx: &mut TestAppContext,
        ) {
            let (_parts, cx) = start(cx);
            cx.simulate_keystrokes("f10");
            assert!(is_open(cx));
            cx.update(|window, cx| {
                crate::file_dialogs::install(cx);
                let buttons = &[n!("OK")];
                crate::file_dialogs::ask("It is gone.", None, buttons, window, cx).detach();
                assert!(window.has_active_prompt());
            });
            cx.simulate_keystrokes("enter");
            assert!(!cx.update(|window, _| window.has_active_prompt()));
        }

        #[gpui::test]
        fn the_start_window_has_the_strip_and_it_opens_the_settings(cx: &mut TestAppContext) {
            let (_parts, cx) = start(cx);
            for menu in [
                "app-menu File",
                "app-menu Edit",
                "app-menu Window",
                "app-menu Help",
            ] {
                assert!(cx.debug_bounds(menu).is_some(), "{menu}");
            }
            let strip = cx.debug_bounds("app-menu File").unwrap();
            let tab = cx.debug_bounds("open-panel").unwrap();
            assert!(strip.bottom() <= tab.top(), "{strip:?} {tab:?}");
            assert!(settings(cx).is_none());

            choose(cx, "app-menu Edit", "Settings\u{2026}");

            assert!(settings(cx).is_some());
        }

        #[gpui::test]
        fn access_letters_open_and_switch_menus_even_in_a_text_field(cx: &mut TestAppContext) {
            let (_parts, cx) = start(cx);
            let field = cx.update(|window, cx| window.focused(cx)).unwrap();
            let width = cx.debug_bounds("app-menu Edit").unwrap().size.width;
            cx.simulate_modifiers_change(Modifiers::alt());
            cx.run_until_parked();
            assert_eq!(cx.debug_bounds("app-menu Edit").unwrap().size.width, width);

            cx.simulate_keystrokes("alt-e");
            release(cx, "e");
            assert!(cx.debug_bounds("Copy").is_some());
            assert_eq!(cx.debug_bounds("app-menu Edit").unwrap().size.width, width);
            cx.simulate_modifiers_change(Modifiers::default());
            cx.simulate_keystrokes("h q");
            assert!(cx.debug_bounds("What's New in Moss").is_some());
            cx.simulate_keystrokes("alt-e");
            release(cx, "e");
            assert!(cx.debug_bounds("Copy").is_some());
            cx.simulate_keystrokes("alt-e");
            assert!(!is_open(cx));
            assert!(cx.update(|window, _| field.is_focused(window)));
        }

        #[gpui::test]
        fn an_access_letter_selects_the_first_item_like_f10(cx: &mut TestAppContext) {
            let r = project(cx);
            assert!(
                !r.cx
                    .read(|cx| r.document.read(cx).session().transport().playing)
            );
            r.cx.simulate_keystrokes("alt-n enter");
            assert!(!is_open(r.cx));
            assert!(r.cx.read(|cx| r.document.read(cx).session().transport().playing));
        }

        fn alt_opens_menus(cx: &mut VisualTestContext, yes: bool) {
            cx.update(|window, cx| {
                cx.default_global::<Keys>().alt_opens_menu = yes;
                window.refresh();
            });
            cx.run_until_parked();
        }

        fn alt_down(cx: &mut VisualTestContext) {
            cx.simulate_modifiers_change(Modifiers::alt());
            cx.executor().advance_clock(Duration::from_millis(30));
        }

        fn alt_up(cx: &mut VisualTestContext) {
            cx.simulate_modifiers_change(Modifiers::default());
            cx.run_until_parked();
        }

        #[gpui::test]
        fn a_tap_of_alt_toggles_menus_only_where_it_is_enabled(cx: &mut TestAppContext) {
            let (_parts, cx) = start(cx);
            for use_alt in [false, true] {
                alt_opens_menus(cx, use_alt);
                alt_down(cx);
                assert!(!is_open(cx));
                alt_up(cx);
                assert_eq!(is_open(cx), use_alt);
            }
            alt_down(cx);
            alt_up(cx);
            assert!(!is_open(cx));
        }

        #[gpui::test]
        fn a_tap_of_alt_while_a_note_is_held_leaves_menus_closed(cx: &mut TestAppContext) {
            let mut r = project(cx);
            alt_opens_menus(r.cx, true);
            r.shell
                .update_in(r.cx, |shell, window, cx| shell.toggle_typing(window, cx));
            r.cx.run_until_parked();
            note(&mut r, "a", true);
            note(&mut r, "s", true);
            note(&mut r, "s", false);
            alt_down(r.cx);
            alt_up(r.cx);
            assert!(!is_open(r.cx));
            assert_eq!(held(&r).len(), 1, "a still plays");
            note(&mut r, "a", false);
            assert!(held(&r).is_empty());

            // On a US keyboard, ! is Shift+1. With Shift let go first, it comes up as 1.
            note(&mut r, "!", true);
            note(&mut r, "1", false);
            alt_down(r.cx);
            alt_up(r.cx);
            assert!(is_open(r.cx), "no key is down");
        }

        /// There Musical Typing takes the key before anything else in the window hears it.
        #[gpui::test]
        fn a_tap_of_alt_while_a_note_is_held_over_the_piano_roll_leaves_menus_closed(
            cx: &mut TestAppContext,
        ) {
            use gpui::Focusable;

            let mut r = project(cx);
            alt_opens_menus(r.cx, true);
            let project = r.project();
            let mut clips = project.clips();
            let clip = clips.find(|clip| !project.notes(clip.source).is_empty());
            let (track, id) = clip.map(|clip| (clip.track, clip.id)).unwrap();
            r.document
                .update(r.cx, |w, cx| w.select(Some(track), vec![id], cx));
            r.shell
                .update_in(r.cx, |shell, window, cx| shell.tick(window, cx));
            r.cx.simulate_keystrokes("p");
            release(r.cx, "p");
            assert!(r.cx.debug_bounds("region-editor").is_some());
            let roll = r.shell.update_in(r.cx, |shell, window, cx| {
                shell.toggle_typing(window, cx);
                let roll = shell.roll.focus_handle(cx);
                roll.focus(window, cx);
                roll
            });
            r.cx.run_until_parked();

            note(&mut r, "a", true);
            assert!(r.cx.update(|window, _| roll.is_focused(window)));
            assert_eq!(held(&r).len(), 1, "a plays");
            alt_down(r.cx);
            alt_up(r.cx);
            assert!(!is_open(r.cx));
            assert_eq!(held(&r).len(), 1, "a still plays");
            note(&mut r, "a", false);
            assert!(held(&r).is_empty());
            alt_down(r.cx);
            alt_up(r.cx);
            assert!(is_open(r.cx), "no key is down");
        }

        #[gpui::test]
        fn a_tap_of_alt_to_activate_a_window_is_too_short_to_open_menus(cx: &mut TestAppContext) {
            let (_parts, cx) = start(cx);
            alt_opens_menus(cx, true);
            cx.simulate_modifiers_change(Modifiers::alt());
            alt_up(cx);
            assert!(!is_open(cx));
        }

        #[gpui::test]
        fn alt_tab_and_alt_with_another_modifier_leave_menus_closed(cx: &mut TestAppContext) {
            let (_parts, cx) = start(cx);
            alt_opens_menus(cx, true);
            alt_down(cx);
            cx.deactivate_window();
            cx.run_until_parked();
            cx.update(|w, _| w.activate_window());
            cx.run_until_parked();
            alt_up(cx);
            assert!(!is_open(cx), "Alt+Tab");
            for mut other in [Modifiers::control(), Modifiers::shift()] {
                alt_down(cx);
                other.alt = true;
                cx.simulate_modifiers_change(other);
                cx.simulate_modifiers_change(Modifiers::alt());
                alt_up(cx);
                assert!(!is_open(cx), "{other:?}");
            }
        }

        #[gpui::test]
        fn alt_does_not_open_menus_after_clicking_dragging_or_scrolling(cx: &mut TestAppContext) {
            let (_parts, cx) = start(cx);
            alt_opens_menus(cx, true);
            let p = point(px(350.0), px(280.0));
            alt_down(cx);
            cx.simulate_click(p, Modifiers::alt());
            alt_up(cx);
            assert!(!is_open(cx), "click");

            let button = MouseButton::Left;
            cx.simulate_mouse_down(p, button, Modifiers::default());
            alt_down(cx);
            alt_up(cx);
            assert!(!is_open(cx), "the button was already down");
            cx.simulate_mouse_up(p, button, Modifiers::default());
            alt_down(cx);
            cx.simulate_mouse_down(p, button, Modifiers::alt());
            cx.simulate_mouse_move(p + point(px(20.0), px(10.0)), button, Modifiers::alt());
            cx.simulate_mouse_up(p, button, Modifiers::alt());
            alt_up(cx);
            assert!(!is_open(cx), "drag");

            alt_down(cx);
            cx.simulate_event(ScrollEvent {
                position: p,
                delta: gpui::ScrollDelta::Lines(point(0.0, 1.0)),
                modifiers: Modifiers::alt(),
                ..Default::default()
            });
            alt_up(cx);
            assert!(!is_open(cx), "wheel");
        }

        #[cfg(windows)]
        #[gpui::test]
        fn windows_receives_its_system_keys_even_with_a_menu_open(cx: &mut TestAppContext) {
            let (_parts, cx) = start(cx);
            for key in ["alt-f4", "alt-space"] {
                cx.simulate_keystrokes("alt-e");
                release(cx, "e");
                assert!(is_open(cx));
                let event = gpui::PlatformInput::KeyDown(gpui::KeyDownEvent {
                    keystroke: Keystroke::parse(key).unwrap(),
                    is_held: false,
                    prefer_character_input: false,
                });
                assert!(
                    cx.update(|w, cx| w.dispatch_event(event, cx).propagate),
                    "{key}"
                );
                cx.run_until_parked();
                assert!(!is_open(cx));
            }
        }

        #[gpui::test]
        fn f11_enters_and_leaves_full_screen_in_the_start_window(cx: &mut TestAppContext) {
            let (_parts, cx) = start(cx);
            assert!(!cx.update(|window, _| window.is_fullscreen()));
            cx.simulate_keystrokes("f11");
            assert!(cx.update(|window, _| window.is_fullscreen()));
            release(cx, "f11");
            cx.simulate_keystrokes("f11");
            assert!(!cx.update(|window, _| window.is_fullscreen()));
        }

        #[gpui::test]
        fn the_window_menu_enters_full_screen_and_f11_leaves_it(cx: &mut TestAppContext) {
            let r = project(cx);
            choose(r.cx, "app-menu Window", "Full Screen");
            assert!(r.cx.update(|window, _| window.is_fullscreen()));
            r.cx.simulate_keystrokes("f11");
            assert!(!r.cx.update(|window, _| window.is_fullscreen()));
        }

        #[cfg(feature = "drive")]
        #[gpui::test]
        fn full_screen_leaves_a_hidden_drive_window_alone(cx: &mut TestAppContext) {
            let (_parts, cx) = start(cx);
            cx.update(|_, cx| cx.set_global(crate::drive::Hidden));
            cx.simulate_keystrokes("f11");
            assert!(!cx.update(|window, _| window.is_fullscreen()));
        }

        #[gpui::test]
        fn the_selected_row_of_a_long_menu_is_scrolled_into_view(cx: &mut TestAppContext) {
            let r = project(cx);
            r.cx.simulate_resize(size(px(1440.0), px(300.0)));
            r.cx.run_until_parked();
            let target = Command::of::<CreateMarker>().label();
            let downs = r.cx.update(|window, cx| {
                let menus = strip_menus(cx.get_menus().unwrap());
                let navigate = menus.iter().find(|menu| menu.name == "Navigate").unwrap();
                let rows = navigate.sections.iter().flatten();
                let enabled: Vec<_> = rows
                    .filter(|item| !item.disabled && window.is_action_available(&*item.action, cx))
                    .map(|item| item.label.clone())
                    .collect();
                enabled.iter().position(|label| label == target).unwrap() + 1
            });
            assert!(r.project().markers().is_empty());

            click(r.cx, "app-menu Navigate");
            let list = r.cx.debug_bounds("app-menu-list").unwrap();
            let first = r.cx.debug_bounds("Play or Stop").unwrap();
            assert!(list.top() <= first.top() && first.bottom() <= list.bottom());
            for _ in 0..downs {
                r.cx.simulate_keystrokes("down");
            }

            let list = r.cx.debug_bounds("app-menu-list").unwrap();
            let row = r.cx.debug_bounds(target).unwrap();
            assert!(
                list.top() <= row.top() && row.bottom() <= list.bottom(),
                "{row:?} in {list:?}"
            );
            r.cx.simulate_keystrokes("enter");
            assert!(!is_open(r.cx));
            assert_eq!(r.project().markers().len(), 1);
        }

        /// A window with the strip over a text field and a view that counts
        /// the keys that come up in it.
        struct Host {
            field: Entity<TextField>,
            focus: FocusHandle,
            key_ups: Rc<Cell<usize>>,
            /// The field is in a popup drawn over the window.
            in_popup: bool,
        }

        impl Render for Host {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                let key_ups = self.key_ups.clone();
                let field = match self.in_popup {
                    true => div()
                        .child(deferred(anchored().child(self.field.clone())).priority(2))
                        .into_any_element(),
                    false => self.field.clone().into_any_element(),
                };
                above(
                    div().size_full().child(field).child(
                        div()
                            .size_full()
                            .track_focus(&self.focus)
                            .on_key_up(move |_, _, _| key_ups.set(key_ups.get() + 1)),
                    ),
                )
            }
        }

        fn host(cx: &mut TestAppContext) -> (support::Rig, Entity<Host>, &mut VisualTestContext) {
            host_with(cx, false)
        }

        fn host_with(
            cx: &mut TestAppContext,
            in_popup: bool,
        ) -> (support::Rig, Entity<Host>, &mut VisualTestContext) {
            let parts = support::Rig::without_project("strip-host");
            cx.update(|cx| {
                listen(cx);
                cx.set_menus(app_menus(&[], &[], &[], None, Default::default()));
                let devices = SessionDevices::new(parts.profile.clone(), parts.keyboards.clone());
                settings_window::install(parts.folder().into(), Rc::new(devices), cx);
            });
            let (host, cx) = cx.add_window_view(|_, cx| Host {
                field: cx.new(|cx| TextField::with_value("name".into(), cx)),
                focus: cx.focus_handle(),
                key_ups: Rc::default(),
                in_popup,
            });
            cx.simulate_resize(size(px(640.0), px(500.0)));
            cx.update(|window, _| window.activate_window());
            cx.run_until_parked();
            (parts, host, cx)
        }

        #[gpui::test]
        fn the_keys_of_the_menu_win_over_a_field_that_composes(cx: &mut TestAppContext) {
            let (_parts, host, cx) = host(cx);
            let field = host.read_with(cx, |host, _| host.field.clone());
            field.update_in(cx, |field, window, cx| {
                field.focus_handle(cx).focus(window, cx);
                field.replace_and_mark_text_in_range(None, "ni", None, window, cx);
            });
            cx.run_until_parked();
            let mut events = cx.events(&field);
            let state = |cx: &mut VisualTestContext| {
                field.update_in(cx, |field, window, cx| {
                    let marked = field.marked_text_range(window, cx);
                    (field.text().to_owned(), marked)
                })
            };
            let composing = state(cx);
            assert_eq!(composing, ("ni".to_owned(), Some(0..2)));
            assert!(settings(cx).is_none());

            // Settings is the last row of Edit.
            cx.simulate_keystrokes("alt-e up down up enter");

            assert!(settings(cx).is_some(), "Up, Down and Enter ran the menu");
            assert!(!is_open(cx));
            cx.simulate_keystrokes("f10");
            assert!(is_open(cx));
            cx.simulate_keystrokes("escape");
            assert!(!is_open(cx), "Escape closed the menu");
            // Opening the menu kept what was composed as typed.
            assert_eq!(state(cx), ("ni".to_owned(), None));
            assert!(events.try_recv().is_err(), "no key got to the field");
            let focused = cx.update(|window, cx| field.focus_handle(cx).is_focused(window));
            assert!(focused);
        }

        /// Whether the window would give a key that prefers text to what takes
        /// text, as the input handler that the platform has says.
        fn takes_text(cx: &mut VisualTestContext) -> bool {
            let preference = Rc::new(Cell::new(None));
            let seen = preference.clone();
            let _watch = cx.update(|_, cx| {
                cx.intercept_keystrokes(move |event, _, _| seen.set(Some(event.input_preference)))
            });
            cx.simulate_event(gpui::KeyDownEvent {
                keystroke: gpui::Keystroke::parse("f13").unwrap(),
                is_held: false,
                prefer_character_input: true,
            });
            preference.get().unwrap() == gpui::InputPreference::CharacterInput
        }

        fn composed(
            field: &Entity<TextField>,
            cx: &mut VisualTestContext,
        ) -> (String, Option<Range<usize>>) {
            field.update_in(cx, |field, window, cx| {
                (field.text().to_owned(), field.marked_text_range(window, cx))
            })
        }

        #[gpui::test]
        fn an_open_menu_takes_the_text_of_an_input_method_from_the_field(cx: &mut TestAppContext) {
            for (place, in_popup) in [("in the window", false), ("in a popup", true)] {
                let mut cx = cx.new_app();
                let (_parts, host, cx) = host_with(&mut cx, in_popup);
                let field = host.read_with(cx, |host, _| host.field.clone());
                field.update_in(cx, |field, window, cx| {
                    field.focus_handle(cx).focus(window, cx);
                    field.set_value(String::new(), false, cx);
                    field.replace_and_mark_text_in_range(None, "ni", None, window, cx);
                });
                cx.run_until_parked();
                assert!(
                    takes_text(cx),
                    "{place}: with the menus closed, the field takes text"
                );

                click(cx, "app-menu Edit");
                assert!(is_open(cx), "{place}");
                assert_eq!(
                    composed(&field, cx),
                    ("ni".to_owned(), None),
                    "{place}: committed and unmarked at open"
                );
                assert!(
                    !takes_text(cx),
                    "{place}: with a menu open, nothing takes text"
                );
                let focused = cx.update(|window, cx| field.focus_handle(cx).is_focused(window));
                assert!(
                    focused,
                    "{place}: the field keeps the keys for the menu items"
                );

                cx.simulate_keystrokes("escape");
                assert!(!is_open(cx), "{place}");
                assert!(
                    takes_text(cx),
                    "{place}: closed again, the field takes text"
                );
                // A new composition starts after what was kept.
                let marked = field.update_in(cx, |field, window, cx| {
                    field.replace_and_mark_text_in_range(None, "hao", None, window, cx);
                    field.marked_text_range(window, cx)
                });
                assert_eq!(marked, Some(2..5), "{place}");
                field.update_in(cx, |field, window, cx| {
                    field.replace_text_in_range(None, "\u{597d}", window, cx);
                });
                assert_eq!(
                    composed(&field, cx),
                    ("ni\u{597d}".to_owned(), None),
                    "{place}"
                );
            }
        }

        #[gpui::test]
        fn what_takes_no_text_changes_nothing_in_the_field(cx: &mut TestAppContext) {
            let (_parts, host, cx) = host(cx);
            let field = host.read_with(cx, |host, _| host.field.clone());
            field.update_in(cx, |field, window, cx| {
                field.focus_handle(cx).focus(window, cx)
            });
            cx.run_until_parked();
            let before = composed(&field, cx);

            cx.update(|window, cx| {
                let mut handler = NoTextInput;
                handler.replace_text_in_range(None, "typed", window, cx);
                handler.replace_and_mark_text_in_range(None, "ni", None, window, cx);
                handler.unmark_text(window, cx);
                handler.replace_text_in_range(Some(0..4), "", window, cx);
                assert!(!handler.accepts_text_input(window, cx));
            });
            cx.run_until_parked();

            assert_eq!(composed(&field, cx), before);
        }

        #[gpui::test]
        fn a_key_that_comes_up_stays_with_an_open_menu(cx: &mut TestAppContext) {
            let (_parts, host, cx) = host(cx);
            let (focus, key_ups) =
                host.read_with(cx, |host, _| (host.focus.clone(), host.key_ups.clone()));
            cx.update(|window, cx| focus.focus(window, cx));
            let key_up = |cx: &mut VisualTestContext| {
                let keystroke = gpui::Keystroke::parse("a").unwrap();
                cx.simulate_event(gpui::KeyUpEvent { keystroke });
            };
            key_up(cx);
            assert_eq!(key_ups.get(), 1, "with the menus closed, the view sees it");

            click(cx, "app-menu Edit");
            assert!(is_open(cx));
            key_up(cx);
            assert_eq!(key_ups.get(), 1, "with a menu open, the view does not");

            cx.simulate_keystrokes("escape");
            assert!(!is_open(cx));
            key_up(cx);
            assert_eq!(key_ups.get(), 2, "closed again, the view sees it");
        }
    }

    #[test]
    fn items_keep_checked_and_disabled_and_dividers_group_them() {
        let menus = vec![
            Menu::new("Menu")
                .items([
                    MenuItem::separator(),
                    MenuItem::action("On", Undo).checked(true),
                    MenuItem::action("Off", Redo).disabled(true),
                    MenuItem::separator(),
                    MenuItem::separator(),
                    MenuItem::action("Plain", Cut),
                    MenuItem::submenu(
                        Menu::new("Sub")
                            .items([
                                MenuItem::action("Inner", Copy),
                                MenuItem::submenu(
                                    Menu::new("Deeper").items([MenuItem::action("Deepest", Paste)]),
                                ),
                            ])
                            .disabled(true),
                    ),
                ])
                .owned(),
            Menu::new("Gone").disabled(true).owned(),
        ];

        let strip = strip_menus(menus);

        let sections: Vec<Vec<(&str, bool, bool)>> = strip[0]
            .sections
            .iter()
            .map(|section| {
                section
                    .iter()
                    .map(|item| (item.label.as_ref(), item.checked, item.disabled))
                    .collect()
            })
            .collect();
        assert_eq!(
            sections,
            [
                vec![("On", true, false), ("Off", false, true)],
                vec![("Plain", false, false)],
                vec![("Sub > Inner", false, true)],
                vec![("Sub > Deeper > Deepest", false, true)],
            ]
        );
        assert!(!strip[0].disabled);
        assert_eq!(strip[1].name, "Gone");
        assert!(strip[1].disabled);
        assert!(strip[1].sections.is_empty());
    }
}
