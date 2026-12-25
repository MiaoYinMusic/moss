//! What asks for new tracks: a card for each kind of track. It is in the New Track dialog
//! and in the lanes of an empty song. What is around it belongs to
//! [`track_dialogs`](super::track_dialogs).

mod details;

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    App, Bounds, BoxShadow, ClickEvent, Context, Div, Entity, EventEmitter, FocusHandle, Focusable,
    FontWeight, Hsla, KeyDownEvent, PathBuilder, Pixels, SharedString, Stateful, Task, Window,
    canvas, div, fill, linear_color_stop, linear_gradient, point, prelude::*, px, rgb, rgba, size,
};
use moss_project_model::{Device, EditError, InputChannels, TrackId, TrackKind};
use moss_project_session::{SessionError, TrackSetup, TracksToAdd};

use crate::mixer::plugin_menu::{Dismiss, Picked, PluginCatalog, PluginChoice, PluginMenu};
use crate::presenters::library;
use crate::project_window::workspace::{RecordingSetup, Workspace};
use crate::settings_window;
use crate::widgets::icons::{Icon, icon};
use crate::widgets::text_field::{TextField, TextFieldEvent};
use crate::widgets::{self, MenuKey, MenuKeys, theme};

/// At once.
const MOST_TRACKS: u16 = 64;
/// All that the cards and the details need, also with the cards in the middle.
const HEIGHT_FOR_DRAWINGS: f32 = 560.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Card {
    #[default]
    Instrument,
    Audio,
    Bus,
}

/// A field with a list below it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum List {
    Input,
    /// On the card of a bus.
    Output,
    /// The same, for every kind of track.
    DetailsOutput,
}

/// What a list offers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Choice {
    Input(InputChannels),
    Output(TrackId),
}

/// Beside the name, which is in its field.
#[derive(PartialEq)]
struct Draft {
    card: Card,
    /// `None` is Empty.
    instrument: Option<PluginChoice>,
    /// `None` follows the one in Settings, also later.
    input: Option<InputChannels>,
    /// `None` is where a new track goes by itself.
    output: Option<TrackId>,
    colour: Option<u32>,
    /// From 1 to [`MOST_TRACKS`].
    count: u16,
    monitoring: bool,
    armed: bool,
}

impl Default for Draft {
    fn default() -> Self {
        Self {
            card: Card::default(),
            instrument: None,
            input: None,
            output: None,
            colour: None,
            count: 1,
            monitoring: false,
            armed: false,
        }
    }
}

/// What is open below a field.
enum Open {
    /// Has the keys itself.
    Browser(Entity<PluginMenu>),
    List(List),
}

/// What the dialog and an empty song put together, each in its own way.
pub struct Parts {
    pub cards: Div,
    pub disclosure: Stateful<Div>,
    pub details: Option<Div>,
    pub message: Option<Div>,
    pub create: Stateful<Div>,
}

pub struct NewTrack {
    document: Entity<Workspace>,
    catalog: Entity<Rc<PluginCatalog>>,
    /// Of the dialog.
    pub focus: FocusHandle,
    /// Had the keys before the dialog.
    previous: Option<FocusHandle>,
    draft: Draft,
    name: Entity<TextField>,
    /// The number of tracks. Empty is one.
    number: Entity<TextField>,
    open: Option<Open>,
    /// Of the field for the instrument, in the window.
    slot: Rc<Cell<Bounds<Pixels>>>,
    menu_keys: MenuKeys,
    /// The name of the input device, and how many channels it has.
    device: Option<(String, u16)>,
    /// Until it has ended nobody knows whether there is a device.
    search: Option<Task<()>>,
    /// Asks once more for the device before it creates the track.
    creation: Option<Task<()>>,
    /// Why there are no tracks yet.
    problem: Option<SharedString>,
    /// It stays on the screen until the next frame, and somebody may click twice.
    is_done: bool,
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

    fn kind(self) -> TrackKind {
        match self {
            Self::Instrument => TrackKind::Instrument,
            Self::Audio => TrackKind::Audio,
            Self::Bus => TrackKind::Bus,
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

    /// Its most important setting.
    fn setting(self) -> &'static str {
        match self {
            Self::Instrument => "Instrument",
            Self::Audio => "Input",
            Self::Bus => "Output",
        }
    }

    /// For that setting. An instrument has a browser instead.
    fn list(self) -> Option<List> {
        match self {
            Self::Instrument => None,
            Self::Audio => Some(List::Input),
            Self::Bus => Some(List::Output),
        }
    }
}

impl List {
    fn id(self) -> &'static str {
        match self {
            Self::Input => "new-input",
            Self::Output => "new-output",
            Self::DetailsOutput => "details-output",
        }
    }

    /// At least as wide as its field. A bus can have a long name.
    fn width(self) -> Pixels {
        match self {
            Self::Input => px(184.0),
            Self::Output | Self::DetailsOutput => px(257.0),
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
            // What is chosen may be gone, or back.
            cx.notify();
        })
        .detach();
        let name = cx.new(|cx| TextField::new("", cx).bare());
        cx.subscribe(&name, |this, _, event, cx| {
            if let TextFieldEvent::Changed = event {
                this.change(cx, |_| ());
            }
        })
        .detach();
        let number = cx.new(|cx| {
            let mut field = TextField::new("1", cx).bare();
            field.set_value("1".into(), false, cx);
            field
        });
        cx.subscribe(&number, |this, _, event, cx| {
            if let TextFieldEvent::Changed = event {
                this.number_changed(cx);
            }
        })
        .detach();
        let mut form = Self {
            document,
            catalog,
            focus: cx.focus_handle(),
            previous: None,
            draft: Draft::default(),
            name,
            number,
            open: None,
            slot: Rc::default(),
            menu_keys: MenuKeys::default(),
            device: None,
            search: None,
            creation: None,
            problem: None,
            is_done: false,
        };
        form.look_for_device(cx);
        form
    }

    /// Whether somebody would miss what is chosen here.
    pub fn is_in_use(&self, cx: &App) -> bool {
        let has_name = !self.name.read(cx).text().is_empty();
        self.open.is_some() || has_name || self.draft != Draft::default()
    }

    // ---- keys --------------------------------------------------------------

    /// For the dialog. In an empty song the keys stay with the `tracks`.
    pub fn take_focus(
        &mut self,
        tracks: &FocusHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut previous = window.focused(cx);
        if let Some(Open::Browser(menu)) = &self.open {
            // It keeps them, and gives them to the dialog afterwards.
            let next = Some(self.focus.clone());
            previous = menu.update(cx, |menu, _| std::mem::replace(&mut menu.previous, next));
        } else if self.typing_in(window, cx).is_some() {
            previous = None;
        } else {
            self.focus.focus(window, cx);
        }
        self.previous = Some(previous.unwrap_or_else(|| tracks.clone()));
    }

    fn typing_in(&self, window: &Window, cx: &App) -> Option<&Entity<TextField>> {
        let mut fields = [&self.name, &self.number].into_iter();
        fields.find(|field| field.focus_handle(cx).is_focused(window))
    }

    /// Whether something in the form has the keys.
    pub fn has_keys(&self, window: &Window, cx: &App) -> bool {
        match &self.open {
            Some(Open::Browser(menu)) => menu.read(cx).has_keys(window, cx),
            _ => self.typing_in(window, cx).is_some(),
        }
    }

    /// These keys are for the form, also while somebody types a name.
    pub fn ends_typing(&self, event: &KeyDownEvent, window: &Window, cx: &App) -> bool {
        matches!(event.keystroke.key.as_str(), "enter" | "escape" | "tab")
            && (self.typing_in(window, cx)).is_some_and(|field| !field.read(cx).is_composing())
    }

    pub fn has_taken_focus(&self) -> bool {
        self.previous.is_some()
    }

    /// The cards of an empty song stay after that, and could still make the tracks.
    pub fn call_off(&mut self) {
        self.creation = None;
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
            "escape" => {
                self.call_off();
                return false;
            }
            "tab" => return self.next_field(modifiers.shift, window, cx),
            "down" => {
                if !event.is_held {
                    self.open_setting(window, cx);
                }
                return true;
            }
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

    /// From the cards to Name, to Number of Tracks and back. `false` if the keys have to
    /// go back to the tracks, which are not known here.
    fn next_field(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !settings_window::shows_new_track_details(cx) {
            return false;
        }
        let fields = [self.name.clone(), self.number.clone()];
        let now = (fields.iter()).position(|field| field.focus_handle(cx).is_focused(window));
        let next = match (now, back) {
            (None, false) => Some(0),
            (None, true) => Some(1),
            (Some(now), false) => Some(now + 1),
            (Some(now), true) => now.checked_sub(1),
        };
        if let Some(field) = next.and_then(|next| fields.get(next)) {
            field.focus_handle(cx).focus(window, cx);
            field.update(cx, |field, cx| {
                let text = field.text().to_owned();
                field.set_value(text, true, cx);
            });
        } else if self.has_taken_focus() {
            self.focus.focus(window, cx);
        } else {
            return false;
        }
        true
    }

    /// Whether a list is open. It does not have the focus itself.
    pub fn has_menu(&self) -> bool {
        self.open_list().is_some()
    }

    fn open_list(&self) -> Option<List> {
        match self.open {
            Some(Open::List(list)) => Some(list),
            _ => None,
        }
    }

    /// An open list gets every key.
    pub fn menu_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let Some(list) = self.open_list() else {
            return false;
        };
        let choices = self.choices(list, cx);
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
                // The project does not wait for the answer.
                if this.document.read(cx).is_closed() {
                    return;
                }
                this.search = None;
                if this.device != device {
                    this.device = device;
                    this.mark_chosen(cx);
                }
                if this.device.is_none() && this.open_list() == Some(List::Input) {
                    this.open = None;
                }
                cx.notify();
            });
        }));
    }

    /// In the open list.
    fn mark_chosen(&mut self, cx: &App) {
        let Some(list) = self.open_list() else {
            return;
        };
        let (choices, chosen) = (self.choices(list, cx), self.chosen(list, cx));
        let line = choices.iter().position(|(choice, _)| *choice == chosen);
        self.menu_keys = line.map(MenuKeys::at).unwrap_or_default();
    }

    /// A creation that still waits would not make what is chosen now.
    fn change(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Draft)) {
        change(&mut self.draft);
        self.call_off();
        self.problem = None;
        cx.notify();
    }

    fn choose_card(&mut self, card: Card, cx: &mut Context<Self>) {
        self.open = None;
        self.change(cx, |draft| draft.card = card);
    }

    /// Below the field of the chosen card.
    fn open_setting(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.draft.card.list() {
            None => self.open_browser(window, cx),
            Some(list) => self.show_list(list, cx),
        }
        cx.notify();
    }

    fn open_browser(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (catalog, chosen) = (self.catalog.read(cx).clone(), &self.draft.instrument);
        let menu = cx.new(|cx| PluginMenu::for_new_track(chosen.as_ref(), catalog, window, cx));
        cx.subscribe(&menu, |this, _, Picked(choice), cx| {
            this.change(cx, |draft| draft.instrument = choice.clone());
        })
        .detach();
        cx.subscribe(&menu, |this, _, _: &Dismiss, cx| this.close_menu(cx))
            .detach();
        self.open = Some(Open::Browser(menu));
    }

    fn show_list(&mut self, list: List, cx: &mut Context<Self>) {
        self.call_off();
        self.open = Some(Open::List(list));
        if list == List::Input {
            self.look_for_device(cx);
        }
        self.mark_chosen(cx);
        cx.notify();
    }

    pub fn close_menu(&mut self, cx: &mut Context<Self>) {
        self.open = None;
        cx.notify();
    }

    fn choose(&mut self, choice: Choice, cx: &mut Context<Self>) {
        self.change(cx, |draft| match choice {
            Choice::Input(input) => draft.input = Some(input),
            Choice::Output(output) => draft.output = Some(output),
        });
        self.close_menu(cx);
    }

    fn choices(&self, list: List, cx: &App) -> Vec<(Choice, String)> {
        if list == List::Input {
            let (single, pairs) = InputChannels::choices(self.channels());
            return (single.into_iter().chain(pairs))
                .map(|input| (Choice::Input(input), self.input_text(input)))
                .collect();
        }
        let project = self.document.read(cx).project();
        (project.track(TrackId::OUTPUT).into_iter())
            .chain(project.buses())
            .map(|track| (Choice::Output(track.id), track.name.clone()))
            .collect()
    }

    /// For the new tracks. What is folded away must not surprise anybody.
    fn output(&self, cx: &App) -> Option<TrackId> {
        let is_shown = self.draft.card == Card::Bus || settings_window::shows_new_track_details(cx);
        self.draft.output.filter(|_| is_shown)
    }

    /// What the new track gets.
    fn chosen(&self, list: List, cx: &App) -> Choice {
        let w = self.document.read(cx);
        if list == List::Input {
            return Choice::Input(self.first_input(cx));
        }
        // It goes into the stack of the selected track.
        let own = (w.selection().track).map_or(TrackId::OUTPUT, |track| w.project().home(track));
        Choice::Output(self.draft.output.unwrap_or(own))
    }

    // ---- inputs ------------------------------------------------------------

    fn default_input(&self, cx: &App) -> InputChannels {
        self.document.read(cx).session().preferences().default_input
    }

    fn first_input(&self, cx: &App) -> InputChannels {
        self.draft.input.unwrap_or(self.default_input(cx))
    }

    /// Of the input device.
    fn channels(&self) -> u16 {
        self.device.as_ref().map_or(0, |(_, channels)| *channels)
    }

    /// Whether there is surely no input device.
    fn has_no_device(&self) -> bool {
        self.device.is_none() && self.search.is_none()
    }

    fn input_text(&self, input: InputChannels) -> String {
        match self.draft.count {
            1 => input.to_string(),
            _ => format!("{input} and following"),
        }
    }

    /// Input Monitoring and Record Enable are shown as off then.
    fn cannot_record(&self) -> bool {
        self.draft.card == Card::Audio && self.has_no_device()
    }

    fn recording_setup(&self, cx: &App) -> RecordingSetup {
        let is_audio = self.draft.card == Card::Audio;
        let (input, channels, count) = (self.first_input(cx), self.channels(), self.draft.count);
        // Several tracks get inputs side by side, as far as there are any.
        let with_input = match count {
            _ if !is_audio => 0,
            // What nobody has chosen is not written, and goes on following Settings.
            1 => u16::from(self.draft.input.is_some()),
            _ => input.room(channels).min(count),
        };
        // Those that keep the input in Settings would all open the same one, or take it
        // from another track.
        let ready = match count {
            _ if is_audio && count > 1 => with_input,
            _ => count,
        };
        // Folded away, nobody sees that a microphone will be heard. Record Enable lets it
        // through, too.
        let is_shown = settings_window::shows_new_track_details(cx);
        let first = |on: bool| if on && is_shown { ready.into() } else { 0 };
        RecordingSetup {
            input,
            with_input: with_input.into(),
            channels,
            monitored: first(self.draft.monitoring && is_audio),
            armed: first(self.draft.armed && self.draft.card != Card::Bus),
        }
    }

    /// What somebody might not expect.
    fn hint(&self, cx: &App) -> Option<String> {
        let (_, channels) = (self.device.as_ref()).filter(|_| self.draft.card == Card::Audio)?;
        let (own, count) = (
            self.recording_setup(cx).with_input,
            usize::from(self.draft.count),
        );
        // Then Create makes no tracks.
        let is_gone = own == 0 && self.draft.input.is_some();
        if count == 1 || own == count || is_gone {
            return None;
        }
        let inputs = if *channels == 1 { "input" } else { "inputs" };
        let (who, are) = match count - own {
            _ if own == 0 => ("The tracks keep", "are"),
            1 => ("The other track keeps", "is"),
            _ => ("The other tracks keep", "are"),
        };
        let default = self.default_input(cx);
        let off = match (self.draft.monitoring, self.draft.armed) {
            _ if !settings_window::shows_new_track_details(cx) => None,
            (false, false) => None,
            (true, false) => Some("not monitored"),
            (false, true) => Some("not record-enabled"),
            (true, true) => Some("not monitored or record-enabled"),
        };
        let rest = off.map_or_else(String::new, |off| format!(" and {are} {off}"));
        Some(format!("Only {channels} {inputs}. {who} {default}{rest}."))
    }

    // ---- creating ----------------------------------------------------------

    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_done {
            return;
        }
        self.open = None;
        // What is shown as off stays off, also if a device comes just now.
        let records = !self.cannot_record();
        let draft = &self.draft;
        if draft.card != Card::Audio || (draft.input.is_none() && draft.count == 1) {
            return self.create_now(records, window, cx);
        }
        let found = self.find_device(cx);
        self.creation = Some(cx.spawn_in(window, async move |this, cx| {
            let device = found.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if !this.document.read(cx).is_closed() {
                    this.device = device;
                    this.create_now(records, window, cx);
                }
            });
        }));
    }

    fn create_now(&mut self, records: bool, window: &mut Window, cx: &mut Context<Self>) {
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
        let mut setup = self.recording_setup(cx);
        if !records {
            (setup.monitored, setup.armed) = (0, 0);
        }
        let new = TracksToAdd {
            setup: match card {
                Card::Instrument => TrackSetup::Instrument(device),
                Card::Audio => TrackSetup::Audio,
                Card::Bus => TrackSetup::Bus,
            },
            name: self.name.read(cx).text().to_owned(),
            count: self.draft.count,
            colour: self.draft.colour,
            output: self.output(cx),
            after: self.document.read(cx).selection().track,
        };
        let installed = (self.draft.instrument.clone())
            .filter(|choice| card == Card::Instrument && !choice.comes_with_moss());
        let created = self.document.update(cx, |w, cx| {
            let tracks = w.attempt(cx, |s| s.add_tracks(&new))?;
            w.set_up_tracks(tracks.clone(), setup, cx);
            if let Some(choice) = installed
                && let Err(problem) = library::count_use(&choice, cx)
            {
                w.complain(problem, cx);
            }
            Ok::<_, EditError>(tracks)
        });
        match created {
            Ok(tracks) => {
                self.is_done = true;
                self.give_back_focus(window, cx);
                cx.emit(Created(tracks));
            }
            Err(error) => self.problem = Some(SessionError::from(error).to_string().into()),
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
    fn missing(&mut self, cx: &App) -> Option<&'static str> {
        let is_gone = |list: List| {
            let chosen = self.chosen(list, cx);
            (self.choices(list, cx).iter()).all(|(choice, _)| *choice != chosen)
        };
        let has_own_input = self.draft.card == Card::Audio && self.draft.input.is_some();
        if has_own_input && is_gone(List::Input) {
            if self.device.is_some() {
                return Some("This input is no longer connected. Choose another one.");
            }
            // There is no other one to choose.
            self.draft.input = None;
            return Some(
                "The input device is not connected. Press Create again to go on without it.",
            );
        }
        (self.output(cx).is_some() && is_gone(List::Output))
            .then_some("This output no longer exists. Choose another one.")
    }

    // ---- drawing -----------------------------------------------------------

    /// `height` is of the place where all of this is.
    pub fn parts(&self, height: Pixels, window: &Window, cx: &mut Context<Self>) -> Parts {
        Parts {
            cards: self.render_cards(height >= px(HEIGHT_FOR_DRAWINGS), window, cx),
            disclosure: self.render_disclosure(cx),
            details: (settings_window::shows_new_track_details(cx))
                .then(|| self.render_details(window, cx)),
            message: self.render_message(cx),
            create: self.render_create(cx),
        }
    }

    fn render_cards(&self, has_drawings: bool, window: &Window, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .gap(px(12.0))
            .px(px(18.0))
            .pb(px(10.0))
            .children(Card::ALL.map(|card| self.render_card(card, has_drawings, window, cx)))
    }

    fn render_message(&self, cx: &App) -> Option<Div> {
        let (id, text, colour) = match &self.problem {
            Some(problem) => ("new-track-problem", problem.clone(), theme::alarm()),
            None => ("new-track-hint", self.hint(cx)?.into(), theme::text_dim()),
        };
        let line = div()
            .debug_selector(|| id.into())
            .relative()
            .flex_1()
            .min_w_0()
            .text_size(px(12.0))
            .text_color(colour)
            .child(text.clone());
        Some(widgets::findable(line, id, text))
    }

    fn render_create(&self, cx: &Context<Self>) -> Stateful<Div> {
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

    fn render_card(
        &self,
        card: Card,
        has_drawing: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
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
            .child(card.setting())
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
            .children(has_drawing.then(|| drawing(card)))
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
                            .min_w_0()
                            .truncate()
                            .text_size(px(14.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(card.name()),
                    )
                    .child(key_sign(card.key(), is_chosen)),
            )
            .child(caption)
            .child(self.render_field(card, window, cx).mt(px(4.0)))
            .children(edge);
        widgets::findable(content, card.id(), card.name())
    }

    fn render_field(&self, card: Card, window: &Window, cx: &mut Context<Self>) -> Div {
        let is_missing = card == Card::Audio && self.has_no_device();
        let (id, text, is_open) = match card.list() {
            None => (
                "new-slot",
                self.instrument_text(cx),
                matches!(self.open, Some(Open::Browser(_))),
            ),
            Some(list) => (
                list.id(),
                self.list_text(list, cx),
                self.open_list() == Some(list),
            ),
        };
        let field = list_field(id, text, is_open)
            .h(px(27.0))
            .bg(rgba(0x181a1bd1))
            .shadow(vec![under_light()])
            .text_size(px(12.0))
            .when(is_missing, |field| field.text_color(theme::text_dim()))
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.choose_card(card, cx);
                this.open_setting(window, cx);
            }));
        let place = div().relative().child(field);
        if card != Card::Instrument {
            return place.when(is_open, |place| place.child(self.render_menu(px(27.0), cx)));
        }
        let slot = self.slot.clone();
        let measure = move |bounds, window: &mut Window, _: &mut App| {
            // The browser was drawn for the place that the field had before.
            if slot.replace(bounds) != bounds && is_open {
                window.on_next_frame(|window, _| window.refresh());
            }
        };
        place
            .child(canvas(measure, |_, _, _, _| ()).absolute().inset_0())
            .children(self.render_browser(window, cx))
    }

    /// 4 below its field, or beside the card if that has too little room. It never covers
    /// the field.
    fn render_browser(&self, window: &Window, cx: &mut Context<Self>) -> Option<Div> {
        const GAP: Pixels = px(4.0);
        let Some(Open::Browser(menu)) = &self.open else {
            return None;
        };
        let room = window.viewport_size().height - self.slot.get().bottom() - GAP;
        let place = match menu.update(cx, |menu, _| menu.fit_into(room)) {
            true => div().top_full().mt(GAP).left_0(),
            false => div().top_0().left_full().ml(GAP),
        };
        let shown = menu.clone();
        let dismiss = move |_: &_, window: &mut Window, cx: &mut App| {
            shown.update(cx, |menu, cx| menu.dismiss(None, window, cx));
        };
        Some((place.absolute()).child(widgets::popup_here(menu.clone(), dismiss)))
    }

    pub fn instrument_text(&self, cx: &App) -> SharedString {
        let Some(chosen) = &self.draft.instrument else {
            return "Empty".into();
        };
        let mut choices = self.catalog.read(cx).choices.iter();
        match choices.any(|choice| choice.key == chosen.key) {
            true => chosen.plain_name().to_owned().into(),
            false => "Unavailable".into(),
        }
    }

    fn list_text(&self, list: List, cx: &App) -> SharedString {
        match self.chosen(list, cx) {
            Choice::Input(_) if self.has_no_device() => "No Input Device".into(),
            Choice::Input(input) => self.input_text(input).into(),
            Choice::Output(output) => {
                let output = self.document.read(cx).project().track(output);
                output.map_or("Unavailable".into(), |track| track.name.clone().into())
            }
        }
    }

    /// The open list, 4 below a field of this height.
    fn render_menu(&self, field: Pixels, cx: &Context<Self>) -> Div {
        let place = div().absolute().top(field + px(4.0)).left_0();
        let Some(list) = self.open_list() else {
            return place;
        };
        let choices = self.choices(list, cx);
        if choices.is_empty() {
            return place;
        }
        let choose = cx.listener(|this, choice: &Option<Choice>, _, cx| match choice {
            Some(choice) => this.choose(*choice, cx),
            None => this.close_menu(cx),
        });
        place.children(widgets::popup_list(
            list.id(),
            list.width(),
            choices,
            &self.chosen(list, cx),
            Some(&self.menu_keys),
            Rc::new(choose),
        ))
    }
}

/// Shows what is chosen, and opens a list. Whoever draws it gives it a height and a colour.
fn list_field(id: &'static str, text: SharedString, is_open: bool) -> Stateful<Div> {
    // What is longer can be cut.
    let tip = (text.chars().count() > 20).then(|| widgets::tip(text.to_string()));
    let field = div()
        .id(id)
        .debug_selector(|| id.into())
        .relative()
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
        .when_some(tip, |field, tip| field.tooltip(tip))
        .child(div().flex_1().min_w_0().truncate().child(text.clone()))
        .child(icon(Icon::UpDown, 14.0, rgb(0xd4d7d8).into()));
    widgets::findable(field, id, text)
}

/// A line along the lower edge of a field.
fn under_light() -> BoxShadow {
    BoxShadow::new(px(0.0), px(1.0), rgba(0xffffff12).into())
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
        .debug_selector(|| format!("key-{key}"))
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
