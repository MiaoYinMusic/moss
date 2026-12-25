//! What asks for new tracks: a card for each kind of track. It is in the New Track dialog
//! and in the lanes of an empty song. What is around it belongs to
//! [`track_dialogs`](super::track_dialogs).

use std::rc::Rc;

use gpui::{
    App, Bounds, BoxShadow, ClickEvent, Context, Div, Entity, EventEmitter, FocusHandle,
    FontWeight, Hsla, KeyDownEvent, PathBuilder, Pixels, SharedString, Stateful, Task, Window,
    canvas, div, fill, linear_color_stop, linear_gradient, point, prelude::*, px, rgb, rgba, size,
};
use moss_project_model::{Device, EditError, InputChannels, TrackId, TrackKind};
use moss_project_session::{TrackSetup, TracksToAdd};

use crate::mixer::plugin_menu::{Dismiss, Picked, PluginCatalog, PluginChoice, PluginMenu};
use crate::presenters::library;
use crate::project_window::workspace::Workspace;
use crate::widgets::icons::{Icon, icon};
use crate::widgets::{self, MenuKey, MenuKeys, theme};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Card {
    #[default]
    Instrument,
    Audio,
    Bus,
}

/// What a list offers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Choice {
    Input(InputChannels),
    Output(TrackId),
}

#[derive(Default, PartialEq)]
struct Draft {
    card: Card,
    /// `None` is Empty.
    instrument: Option<PluginChoice>,
    /// `None` follows the one in Settings, also later.
    input: Option<InputChannels>,
    /// Of a bus. `None` is where it goes by itself.
    output: Option<TrackId>,
}

/// What is open below a field.
enum Open {
    /// Has the keys itself.
    Browser(Entity<PluginMenu>),
    /// Of the settings of this card.
    List(Card),
}

pub struct NewTrack {
    document: Entity<Workspace>,
    catalog: Entity<Rc<PluginCatalog>>,
    /// Of the dialog.
    pub focus: FocusHandle,
    /// Had the keys before the dialog.
    previous: Option<FocusHandle>,
    draft: Draft,
    open: Option<Open>,
    menu_keys: MenuKeys,
    /// The name of the input device, and how many channels it has.
    device: Option<(String, u16)>,
    /// Until it has ended nobody knows whether there is a device.
    search: Option<Task<()>>,
    /// Asks once more for the device before it creates the track.
    creation: Option<Task<()>>,
    /// Why there are no tracks yet.
    problem: Option<SharedString>,
}

/// The form has done its work.
pub struct Created(pub Vec<TrackId>);

impl EventEmitter<Created> for NewTrack {}

impl Card {
    const ALL: [Self; 3] = [Self::Instrument, Self::Audio, Self::Bus];

    fn from_key(key: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|card| card.key().eq_ignore_ascii_case(key))
    }

    /// `step` cards to the right, and round again.
    fn beside(self, step: usize) -> Self {
        Self::ALL[(self as usize + step) % Self::ALL.len()]
    }

    fn id(self) -> &'static str {
        match self {
            Self::Instrument => "new-instrument",
            Self::Audio => "new-audio",
            Self::Bus => "new-bus",
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Instrument => "Software Instrument",
            Self::Audio => "Audio",
            Self::Bus => "Bus",
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::Instrument => "S",
            Self::Audio => "A",
            Self::Bus => "B",
        }
    }

    fn colours(self) -> theme::TrackColors {
        theme::track(match self {
            Self::Instrument => 1,
            Self::Audio => 0,
            Self::Bus => 2,
        })
    }

    /// Its most important setting, and the id of the field for it.
    fn setting(self) -> (&'static str, &'static str) {
        match self {
            Self::Instrument => ("Instrument", "new-slot"),
            Self::Audio => ("Input", "new-input"),
            Self::Bus => ("Output", "new-output"),
        }
    }
}

impl NewTrack {
    pub fn new(
        document: Entity<Workspace>,
        catalog: Entity<Rc<PluginCatalog>>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&catalog, |this, catalog, cx| {
            if let Some(Open::Browser(menu)) = &this.open {
                let catalog = catalog.read(cx).clone();
                menu.update(cx, |menu, cx| menu.set_catalog(catalog, cx));
            }
        })
        .detach();
        let mut form = Self {
            document,
            catalog,
            focus: cx.focus_handle(),
            previous: None,
            draft: Draft::default(),
            open: None,
            menu_keys: MenuKeys::default(),
            device: None,
            search: None,
            creation: None,
            problem: None,
        };
        form.look_for_device(cx);
        form
    }

    /// Whether somebody would miss what is chosen here.
    pub fn is_in_use(&self) -> bool {
        self.open.is_some() || self.draft != Draft::default()
    }

    // ---- keys --------------------------------------------------------------

    /// For the dialog. In an empty song the keys stay with the window.
    pub fn take_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut previous = window.focused(cx);
        if let Some(Open::Browser(menu)) = &self.open {
            // It keeps them, and gives them to the dialog afterwards.
            let next = Some(self.focus.clone());
            previous = menu.update(cx, |menu, _| std::mem::replace(&mut menu.previous, next));
        } else {
            self.focus.focus(window, cx);
        }
        self.previous = Some(previous.unwrap_or_else(|| self.focus.clone()));
    }

    pub fn has_taken_focus(&self) -> bool {
        self.previous.is_some()
    }

    pub fn give_back_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(previous) = self.previous.take() {
            previous.focus(window, cx);
        }
    }

    /// Whether the key means something here. Without `letters`, S, A and B do not.
    pub fn key(
        &mut self,
        event: &KeyDownEvent,
        letters: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let modifiers = event.keystroke.modifiers;
        if modifiers.platform || modifiers.alt || modifiers.control {
            return false;
        }
        let (card, creates) = match event.keystroke.key.as_str() {
            "enter" => (self.draft.card, true),
            "left" => (self.draft.card.beside(Card::ALL.len() - 1), false),
            "right" => (self.draft.card.beside(1), false),
            key => match Card::from_key(key) {
                Some(card) if letters => (card, true),
                _ => return false,
            },
        };
        if !event.is_held {
            self.choose_card(card, cx);
            if creates {
                self.create(window, cx);
            }
        }
        true
    }

    /// Whether a list is open. It does not have the focus itself.
    pub fn has_menu(&self) -> bool {
        self.open_list().is_some()
    }

    fn open_list(&self) -> Option<Card> {
        match self.open {
            Some(Open::List(card)) => Some(card),
            _ => None,
        }
    }

    /// An open list gets every key.
    pub fn menu_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let Some(card) = self.open_list() else {
            return false;
        };
        let choices = self.choices(card, cx);
        match self.menu_keys.press(event, &vec![true; choices.len()]) {
            Some(MenuKey::Choose(line)) => self.choose(choices[line].0, cx),
            Some(MenuKey::Close) => self.close_menu(cx),
            None => cx.notify(),
        }
        true
    }

    // ---- choosing ----------------------------------------------------------

    /// Moss does not hear of it when a device comes or goes.
    fn find_device(&self, cx: &Context<Self>) -> Task<Option<(String, u16)>> {
        let find = self.document.read(cx).session().find_input_device();
        cx.background_spawn(async move { find() })
    }

    fn look_for_device(&mut self, cx: &mut Context<Self>) {
        let found = self.find_device(cx);
        self.search = Some(cx.spawn(async move |this, cx| {
            let device = found.await;
            let _ = this.update(cx, |this, cx| {
                this.search = None;
                if this.device != device {
                    this.device = device;
                    this.mark_chosen(cx);
                }
                if this.device.is_none() && this.open_list() == Some(Card::Audio) {
                    this.open = None;
                }
                cx.notify();
            });
        }));
    }

    /// In the open list.
    fn mark_chosen(&mut self, cx: &App) {
        let Some(card) = self.open_list() else {
            return;
        };
        let (choices, chosen) = (self.choices(card, cx), self.chosen(card, cx));
        let line = choices
            .iter()
            .position(|(choice, _)| Some(*choice) == chosen);
        self.menu_keys = line.map(MenuKeys::at).unwrap_or_default();
    }

    fn choose_card(&mut self, card: Card, cx: &mut Context<Self>) {
        self.draft.card = card;
        self.open = None;
        self.creation = None;
        self.problem = None;
        cx.notify();
    }

    fn open_browser(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.choose_card(Card::Instrument, cx);
        let (catalog, chosen) = (self.catalog.read(cx).clone(), &self.draft.instrument);
        let menu = cx.new(|cx| PluginMenu::for_new_track(chosen.as_ref(), catalog, window, cx));
        cx.subscribe(&menu, |this, _, Picked(choice), cx| {
            this.draft.instrument = choice.clone();
            cx.notify();
        })
        .detach();
        cx.subscribe(&menu, |this, _, _: &Dismiss, cx| this.close_menu(cx))
            .detach();
        self.open = Some(Open::Browser(menu));
    }

    fn open_list_of(&mut self, card: Card, cx: &mut Context<Self>) {
        self.choose_card(card, cx);
        self.open = Some(Open::List(card));
        if card == Card::Audio {
            self.look_for_device(cx);
        }
        self.mark_chosen(cx);
    }

    pub fn close_menu(&mut self, cx: &mut Context<Self>) {
        self.open = None;
        cx.notify();
    }

    fn choose(&mut self, choice: Choice, cx: &mut Context<Self>) {
        match choice {
            Choice::Input(input) => self.draft.input = Some(input),
            Choice::Output(output) => self.draft.output = Some(output),
        }
        self.problem = None;
        self.close_menu(cx);
    }

    fn choices(&self, card: Card, cx: &App) -> Vec<(Choice, String)> {
        match card {
            Card::Instrument => Vec::new(),
            Card::Audio => {
                let channels = self.device.as_ref().map_or(0, |(_, channels)| *channels);
                let (single, pairs) = InputChannels::choices(channels);
                (single.into_iter().chain(pairs))
                    .map(|input| (Choice::Input(input), input.to_string()))
                    .collect()
            }
            Card::Bus => {
                let project = self.document.read(cx).project();
                (project.track(TrackId::OUTPUT).into_iter())
                    .chain(project.buses())
                    .map(|track| (Choice::Output(track.id), track.name.clone()))
                    .collect()
            }
        }
    }

    /// What the new track gets.
    fn chosen(&self, card: Card, cx: &App) -> Option<Choice> {
        let w = self.document.read(cx);
        match card {
            Card::Instrument => None,
            Card::Audio => {
                let default = w.session().preferences().default_input;
                Some(Choice::Input(self.draft.input.unwrap_or(default)))
            }
            Card::Bus => {
                let project = w.project();
                let is_bus = |id: &TrackId| {
                    let track = project.track(*id);
                    track.is_some_and(|track| track.kind == TrackKind::Bus)
                };
                // It goes into the stack of the selected track.
                let stack = (w.selection().track)
                    .and_then(|selected| project.ancestors(selected).find(is_bus));
                let own = stack.unwrap_or(TrackId::OUTPUT);
                Some(Choice::Output(self.draft.output.unwrap_or(own)))
            }
        }
    }

    // ---- creating ----------------------------------------------------------

    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open = None;
        if self.draft.card != Card::Audio || self.draft.input.is_none() {
            return self.create_now(window, cx);
        }
        let found = self.find_device(cx);
        self.creation = Some(cx.spawn_in(window, async move |this, cx| {
            let device = found.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.device = device;
                this.create_now(window, cx);
            });
        }));
    }

    fn create_now(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let card = self.draft.card;
        let device = match self.missing(cx) {
            Some(problem) => Err(problem.to_owned()),
            None => self.device(cx),
        };
        let device = match device {
            Ok(device) => device,
            Err(problem) => {
                self.problem = Some(problem.into());
                return cx.notify();
            }
        };
        let input = self.draft.input.filter(|_| card == Card::Audio);
        let new = TracksToAdd {
            setup: match card {
                Card::Instrument => TrackSetup::Instrument(device),
                Card::Audio => TrackSetup::Audio,
                Card::Bus => TrackSetup::Bus,
            },
            name: String::new(),
            count: 1,
            colour: None,
            output: self.draft.output.filter(|_| card == Card::Bus),
            after: self.document.read(cx).selection().track,
        };
        let installed = (self.draft.instrument.clone())
            .filter(|choice| card == Card::Instrument && !choice.comes_with_moss());
        let created = self.document.update(cx, |w, cx| {
            let tracks = w.attempt(cx, |s| s.add_tracks(&new))?;
            if let Some(input) = input {
                w.change(cx, |s| s.set_track_inputs(&tracks, input));
            }
            if let Some(choice) = installed
                && let Err(problem) = library::count_use(&choice, cx)
            {
                w.complain(problem, cx);
            }
            Ok::<_, EditError>(tracks)
        });
        match created {
            Ok(tracks) => {
                self.give_back_focus(window, cx);
                cx.emit(Created(tracks));
            }
            Err(error) => self.problem = Some(error.to_string().into()),
        }
        cx.notify();
    }

    /// Only for a track that has a slot for an instrument.
    fn device(&self, cx: &App) -> Result<Option<Device>, String> {
        let chosen = self.draft.instrument.as_ref();
        let Some(choice) = chosen.filter(|_| self.draft.card == Card::Instrument) else {
            return Ok(None);
        };
        let device = match choice.native {
            Some(kind) => Device::Instrument {
                number: kind.number(),
                name: kind.name().into(),
            },
            None => library::installed(choice, cx)?,
        };
        Ok(Some(device))
    }

    /// What was chosen and is no longer there.
    fn missing(&self, cx: &App) -> Option<&'static str> {
        let card = self.draft.card;
        let (is_own_choice, text) = match card {
            Card::Instrument => return None,
            Card::Audio => (
                self.draft.input.is_some(),
                "This input is no longer connected. Choose another one.",
            ),
            Card::Bus => (
                self.draft.output.is_some(),
                "This output no longer exists. Choose another one.",
            ),
        };
        let chosen = self.chosen(card, cx);
        let is_there = (self.choices(card, cx).iter()).any(|(choice, _)| Some(*choice) == chosen);
        (is_own_choice && !is_there).then_some(text)
    }

    // ---- drawing -----------------------------------------------------------

    pub fn render_cards(&self, cx: &Context<Self>) -> Div {
        div()
            .flex()
            .gap(px(12.0))
            .px(px(18.0))
            .pb(px(10.0))
            .children(Card::ALL.map(|card| self.render_card(card, cx)))
    }

    pub fn render_problem(&self) -> Option<Div> {
        let problem = self.problem.clone()?;
        let line = div()
            .debug_selector(|| "new-track-problem".into())
            .relative()
            .flex_1()
            .min_w_0()
            .text_size(px(12.0))
            .text_color(theme::alarm())
            .child(problem.clone());
        Some(widgets::findable(line, "new-track-problem", problem))
    }

    pub fn render_create(&self, cx: &Context<Self>) -> Stateful<Div> {
        let green = [rgb(0x9cd973), rgb(0x8cc860)];
        widgets::primary("create-track", "Create")
            .h(px(29.0))
            .px(px(15.0))
            .gap(px(8.0))
            .rounded(px(7.0))
            .border_1()
            .border_color(rgba(0xffffff0e))
            .bg(downwards(green))
            .font_weight(FontWeight::SEMIBOLD)
            .child(icon(Icon::Return, 14.0, theme::on(theme::accent())))
            .on_click(cx.listener(|this, _, window, cx| this.create(window, cx)))
    }

    fn render_card(&self, card: Card, cx: &Context<Self>) -> Stateful<Div> {
        let is_chosen = card == self.draft.card;
        let surface = match is_chosen {
            true => [rgb(0x3e4143), rgb(0x36393b)],
            false => [rgb(0x35383a), rgb(0x2d3031)],
        };
        let device = (self.device.as_ref()).filter(|_| card == Card::Audio);
        let caption = div()
            .h(px(14.3))
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .text_size(px(11.0))
            .text_color(rgb(0xc0c4c6))
            .child(card.setting().0)
            .children(device.map(|(name, _)| div().min_w_0().truncate().child(name.clone())));
        let edge = is_chosen.then(|| {
            div()
                .debug_selector(|| "chosen-card".into())
                .absolute()
                .inset(px(-2.0))
                .rounded(px(12.0))
                .border_2()
                .border_color(theme::accent())
        });
        let content = div()
            .id(card.id())
            .debug_selector(|| card.id().into())
            .relative()
            .flex_1()
            .min_w_0()
            .p(px(11.0))
            .rounded(px(11.0))
            .border_1()
            // GPUI would draw it over the green edge.
            .border_color(rgba(if is_chosen { 0 } else { 0xffffff1f }))
            .bg(downwards(surface))
            .when(!is_chosen, |card| card.hover(|s| s.bg(rgb(0x3d4042))))
            .shadow(vec![
                BoxShadow::new(px(0.0), px(2.0), rgba(0x00000022).into()).blur_radius(px(3.0)),
                upper_light(),
            ])
            .cursor_pointer()
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                this.choose_card(card, cx);
                if event.click_count() == 2 {
                    this.create(window, cx);
                }
            }))
            .child(drawing(card))
            .child(
                div()
                    .mt(px(12.0))
                    .mb(px(13.0))
                    .h(px(19.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(14.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(card.name()),
                    )
                    .child(key_sign(card.key(), is_chosen)),
            )
            .child(caption)
            .child(self.render_field(card, cx).mt(px(4.0)))
            .children(edge);
        widgets::findable(content, card.id(), card.name())
    }

    fn render_field(&self, card: Card, cx: &Context<Self>) -> Div {
        let id = card.setting().1;
        let is_open = match &self.open {
            Some(Open::Browser(_)) => card == Card::Instrument,
            Some(Open::List(open)) => card == *open,
            None => false,
        };
        let is_missing = card == Card::Audio && self.device.is_none() && self.search.is_none();
        let instrument = self.draft.instrument.as_ref();
        let text: SharedString = match self.chosen(card, cx) {
            None => instrument.map_or("Empty".into(), |choice| {
                choice.plain_name().to_owned().into()
            }),
            Some(Choice::Input(_)) if is_missing => "No Input Device".into(),
            Some(Choice::Input(input)) => input.to_string().into(),
            Some(Choice::Output(output)) => {
                let output = self.document.read(cx).project().track(output);
                output.map_or("Unavailable".into(), |track| track.name.clone().into())
            }
        };
        let field = div()
            .id(id)
            .debug_selector(|| id.into())
            .relative()
            .h(px(27.0))
            .pl(px(8.0))
            .pr(px(6.0))
            .flex()
            .items_center()
            .gap(px(6.0))
            .rounded(px(6.0))
            .border_1()
            .border_color(match is_open {
                true => theme::accent(),
                false => gpui::transparent_black(),
            })
            .bg(rgba(0x181a1bd1))
            .shadow(vec![BoxShadow::new(
                px(0.0),
                px(1.0),
                rgba(0xffffff12).into(),
            )])
            .text_size(px(12.0))
            .when(is_missing, |field| field.text_color(theme::text_dim()))
            .child(div().flex_1().min_w_0().truncate().child(text.clone()))
            .child(icon(Icon::UpDown, 14.0, rgb(0xd4d7d8).into()))
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                match card {
                    Card::Instrument => this.open_browser(window, cx),
                    _ => this.open_list_of(card, cx),
                }
            }));
        let field = widgets::findable(field, id, text);
        div()
            .relative()
            .child(field)
            .when(is_open, |field| field.child(self.render_menu(card, cx)))
    }

    /// 4 below the field.
    fn render_menu(&self, card: Card, cx: &Context<Self>) -> Div {
        let place = div().absolute().top(px(31.0)).left_0();
        if let Some(Open::Browser(menu)) = &self.open {
            let (menu, shown) = (menu.clone(), menu.clone());
            let dismiss = move |_: &_, window: &mut Window, cx: &mut App| {
                menu.update(cx, |menu, cx| menu.dismiss(None, window, cx));
            };
            return place.child(widgets::popup_here(shown, dismiss));
        }
        let choices = self.choices(card, cx);
        let Some(chosen) = self.chosen(card, cx).filter(|_| !choices.is_empty()) else {
            return place;
        };
        let choose = cx.listener(|this, choice: &Option<Choice>, _, cx| match choice {
            Some(choice) => this.choose(*choice, cx),
            None => this.close_menu(cx),
        });
        place.children(widgets::popup_list(
            card.setting().1,
            px(184.0),
            choices,
            &chosen,
            Some(&self.menu_keys),
            Rc::new(choose),
        ))
    }
}

/// A line along the upper edge, below the border of 1.
pub fn upper_light() -> BoxShadow {
    BoxShadow::new(px(0.0), px(2.0), rgba(0xffffff08).into()).inset()
}

fn downwards(colours: [gpui::Rgba; 2]) -> gpui::Background {
    let [from, to] = colours;
    linear_gradient(
        180.0,
        linear_color_stop(from, 0.0),
        linear_color_stop(to, 1.0),
    )
}

fn key_sign(key: &'static str, is_chosen: bool) -> Div {
    let (text, edge): (Hsla, Hsla) = match is_chosen {
        true => (rgb(0xafe182).into(), theme::accent().opacity(0.44)),
        false => (rgb(0xd4d8d9).into(), rgba(0xffffff26).into()),
    };
    div()
        .flex_none()
        .w(px(20.0))
        .h(px(19.0))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(5.0))
        .border_1()
        .border_color(edge)
        .bg(rgba(0xffffff08))
        .text_size(px(11.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(text)
        .child(key)
}

/// A region as such a track has it.
fn drawing(card: Card) -> Div {
    const TITLE: f32 = 12.0;
    let colours = card.colours();
    let line = Hsla::from(rgba(0xffffff1c));
    let picture = canvas(
        |_, _, _| (),
        move |bounds, _, window, _| Drawing { bounds, window }.paint(card, colours.wave),
    );
    div()
        .h(px(70.0))
        .rounded(px(6.0))
        .bg(colours.body)
        .shadow(vec![
            BoxShadow::new(px(0.0), px(1.0), rgba(0x00000033).into()).blur_radius(px(2.0)),
        ])
        .child(
            div()
                .h(px(TITLE))
                .rounded_t(px(6.0))
                .bg(colours.title)
                .border_b_1()
                .border_color(line),
        )
        .child(picture.w_full().h(px(70.0 - TITLE)))
}

/// Its places are on a grid of 188 by 58, which gets as wide as the card.
struct Drawing<'a> {
    bounds: Bounds<Pixels>,
    window: &'a mut Window,
}

impl Drawing<'_> {
    fn at(&self, x: f32, y: f32) -> gpui::Point<Pixels> {
        self.bounds.origin + point(self.bounds.size.width * (x / 188.0), px(y))
    }

    fn block(&mut self, [x, y, width, height]: [f32; 4], radius: f32, colour: Hsla) {
        let bounds = Bounds::from_corners(self.at(x, y), self.at(x + width, y + height));
        self.window
            .paint_quad(fill(bounds, colour).corner_radii(px(radius)));
    }

    fn paint(&mut self, card: Card, ink: Hsla) {
        for bar in 1..4 {
            let line = Bounds::new(self.at(47.0 * bar as f32, 0.0), size(px(1.0), px(58.0)));
            let colour = rgba(0xffffff19);
            (self.window).paint_quad(fill(line - point(px(0.5), px(0.0)), colour));
        }
        match card {
            Card::Instrument => self.paint_notes(ink),
            Card::Audio => self.paint_wave(ink),
            Card::Bus => self.paint_bus(ink),
        }
    }

    fn paint_notes(&mut self, ink: Hsla) {
        for line in 0..6 {
            let y = 5.5 + 9.0 * line as f32;
            self.block([0.0, y, 188.0, 1.0], 0.0, rgba(0xffffff0b).into());
        }
        for (bar, offset) in [-1.0, 6.0, -6.0, 1.0].into_iter().enumerate() {
            for note in 0..3 {
                let y = 14.0 + offset + 12.0 * note as f32;
                self.block([47.0 * bar as f32 + 4.0, y, 39.0, 4.5], 1.4, ink);
            }
        }
    }

    /// As one path. GPUI moves each block to whole pixels, and the gaps would differ.
    fn paint_wave(&mut self, ink: Hsla) {
        let mut wave = PathBuilder::fill();
        for step in 0..145 {
            let i = step as f32;
            let loudness = (i * 0.094 + 0.14).sin().abs().powf(1.4);
            let grain = 0.42 + 0.58 * (i * 3.7).sin().powi(2);
            let height = 1.0 + loudness * grain * (33.0 + 17.0 * (i * 0.15).sin().powi(2));
            let (left, right) = (i * 1.3, (i * 1.3 + 1.27).min(188.0));
            let (top, bottom) = (29.0 - height / 2.0, 29.0 + height / 2.0);
            let corners = [(left, top), (right, top), (right, bottom), (left, bottom)];
            wave.add_polygon(&corners.map(|(x, y)| self.at(x, y)), true);
        }
        self.paint_path(wave, ink);
    }

    fn paint_path(&mut self, path: PathBuilder, ink: Hsla) {
        // Fails only for a path without any length.
        if let Ok(path) = path.build() {
            self.window.paint_path(path, ink);
        }
    }

    /// Three signals come together at a fader.
    fn paint_bus(&mut self, ink: Hsla) {
        let mut cables = PathBuilder::stroke(px(2.5));
        for y in [11.0, 47.0] {
            cables.move_to(self.at(18.0, y));
            cables.line_to(self.at(54.0, y));
            cables.cubic_bezier_to(self.at(96.0, 29.0), self.at(76.0, y), self.at(73.0, 29.0));
        }
        cables.move_to(self.at(18.0, 29.0));
        cables.line_to(self.at(136.0, 29.0));
        self.paint_path(cables, ink);
        for y in [11.0, 29.0, 47.0] {
            self.block([13.5, y - 4.5, 9.0, 9.0], 4.5, ink);
        }
        self.block([133.0, 5.0, 38.0, 48.0], 5.0, rgba(0x1a1511b3).into());
        self.block([151.0, 10.0, 2.0, 38.0], 0.0, ink);
        for tick in 0..5 {
            for x in [138.0, 161.0] {
                let y = 12.5 + 8.0 * tick as f32;
                self.block([x, y, 5.0, 1.0], 0.0, ink.opacity(0.65));
            }
        }
        self.block([141.0, 20.0, 22.0, 11.0], 3.0, ink);
        self.block([144.0, 24.5, 16.0, 2.0], 0.0, rgb(0x422a17).into());
    }
}
