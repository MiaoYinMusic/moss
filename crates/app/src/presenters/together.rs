//! Play Together: who plays together right now, in one value for every view that shows it,
//! and the two halves with the light that slides between them.

use gpui::{
    AnyView, App, ClickEvent, Div, ElementId, Entity, FontWeight, Hsla, Rgba, Stateful,
    StyleRefinement, Window, div, prelude::*, px,
};
use moss_project_model::ChangeId;
use moss_project_session::{Session, SharingStatus};
use moss_ui_kit::words;

use crate::presenters::people;
use crate::project_window::people_panel::PersonData;
use crate::widgets::{self, mix, theme};

/// Between the parts of the capsule.
pub const GAP: f32 = 2.0;
/// The question mark beside the halves.
pub const HELP: f32 = 28.0;
pub const FACE: f32 = 18.0;
/// From one face to the next. Each lies a little over the one before.
const STEP: f32 = 16.0;
/// Around a face, in the colour of what is behind it.
const EDGE: f32 = 1.5;
/// The ring takes so much more room before the first face after it.
const AFTER_RING: f32 = 6.0;
/// So many have a face, and how many more there are is a number.
const FACES: usize = 3;
const MORE: f32 = 22.0;
/// With the word Together, or the word Share.
const WORD: f32 = 67.0;
const SHARE: f32 = 52.0;
const ICON: f32 = 30.0;
/// That an agent works here too.
const SIGN: f32 = 28.0;
/// Outside Main, as a tab that nobody can open now.
pub const GRAY: f32 = 0.45;

/// How much the capsule of the people shows. Each leaves out one thing more than the one
/// before. The halves always have their words.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Shows {
    All,
    /// Faces on the Share button for its word.
    ShareFaces,
    /// An icon for these faces.
    ShareIcon,
    /// A number for the faces in the half Together.
    Number,
    /// Neither that nor the question mark.
    Halves,
}

/// What has to find room in the capsule. Who plays together makes no difference, so that
/// nothing moves under the pointer.
pub struct Capsule {
    /// Those who are online, without me.
    pub others: usize,
    pub has_microphone: bool,
    pub has_agent: bool,
}

impl Capsule {
    pub fn width(&self, shows: Shows) -> f32 {
        let microphone = if self.has_microphone {
            widgets::BAR_BUTTON + GAP
        } else {
            0.0
        };
        let help = if shows == Shows::Halves {
            0.0
        } else {
            HELP + GAP
        };
        let halves: f32 = [false, true]
            .map(|on| half_width(on, self.others, shows))
            .iter()
            .sum();
        // Three pixels and a line on each side.
        8.0 + microphone + halves + GAP + help + self.share_width(shows)
    }

    pub fn share_width(&self, shows: Shows) -> f32 {
        match shows {
            Shows::All => SHARE,
            Shows::ShareFaces => {
                let sign = if self.has_agent { SIGN } else { 0.0 };
                // I have one as well.
                sign + hand_width(self.others + 1).max(ICON)
            }
            _ => ICON,
        }
    }
}

fn half_width(on: bool, others: usize, shows: Shows) -> f32 {
    // What is beside the last face is also above and below it.
    let end = 7.0;
    match (on, shows) {
        (false, Shows::Halves) => 44.0,
        (false, _) => 50.0,
        (true, Shows::Halves) => word() + end,
        (true, Shows::Number) => word() + FACE + end,
        // With nobody there it waits, which takes the same place as one face.
        (true, _) => word() + hand_width(others) + end,
    }
}

/// Up to the first face. The bar has to know it before it draws, and in Chinese the word is
/// half as long.
fn word() -> f32 {
    let is_short = t!("Together").chars().count() < 4;
    if is_short { WORD - 27.0 } else { WORD }
}

fn hand_width(count: usize) -> f32 {
    let steps = count.clamp(1, FACES) - 1;
    FACE + STEP * steps as f32 + if count > FACES { MORE } else { 0.0 }
}

#[derive(Clone, PartialEq)]
pub struct Together {
    me: Me,
    /// The alternative that is open here, if it is not Main. All of this works only in Main.
    outside: Option<String>,
    is_connected: bool,
    /// The project plays here, for me alone or for everyone in the room.
    pub is_playing: bool,
    /// The others play, and I begin with them the next time.
    pub waits: bool,
    pub myself: PersonData,
    /// Who is online. First those who play together, then the rest, each by name.
    pub others: Vec<PersonData>,
    others_in_main: usize,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Me {
    Alone,
    Here,
    /// That is for oneself, whatever was chosen.
    Recording {
        comes_back: bool,
    },
    /// After a recording, for myself, because it would start the others.
    PlaysOn,
}

impl Together {
    /// None if the project is not shared.
    pub fn of(session: &Session) -> Option<Self> {
        session.sharing().invite.as_ref()?;
        let follow = session.follow_state();
        let me = match (session.transport().recording, follow.is_following) {
            (true, _) => Me::Recording {
                comes_back: follow.comes_back,
            },
            (_, true) => Me::Here,
            _ if follow.comes_back => Me::PlaysOn,
            _ => Me::Alone,
        };
        let people = session.people();
        let others_in_main = people
            .iter()
            .filter(|person| {
                person.is_online && !person.is_me && person.alternative == Some(ChangeId::MAIN)
            })
            .count();
        let (myself, mut others): (Vec<_>, Vec<_>) = people
            .into_iter()
            .filter(|person| person.is_online || person.is_me)
            .map(|person| people::person(session.project(), person, None))
            .partition(|person| person.you);
        others.sort_by_key(|person| !person.together);
        let editor = session.editor();
        Some(Self {
            me,
            outside: (editor.alternative() != ChangeId::MAIN).then(|| editor.alternative_name()),
            is_connected: session.sharing().status == SharingStatus::Connected,
            is_playing: session.transport().playing,
            waits: follow.waits,
            myself: myself.into_iter().next()?,
            others,
            others_in_main,
        })
    }

    /// What I have chosen, also if it has to wait for the end of a recording.
    pub fn is_on(&self) -> bool {
        !matches!(self.me, Me::Alone | Me::Recording { comes_back: false })
    }

    fn is_recording(&self) -> bool {
        matches!(self.me, Me::Recording { .. })
    }

    /// Everybody who is online, me first.
    pub fn online(&self) -> Vec<PersonData> {
        let me = self.is_connected.then_some(&self.myself);
        me.into_iter().chain(&self.others).cloned().collect()
    }

    /// Those who play together, without me, and those who are there but play alone.
    fn parted(&self) -> (&[PersonData], &[PersonData]) {
        let count = self.others.iter().filter(|other| other.together).count();
        self.others.split_at(count)
    }

    /// Why nothing can be chosen here, in English for an agent.
    pub fn only_in_main(&self) -> Option<String> {
        let alternative = self.outside.as_ref()?;
        Some(n!(
            "Play Together works only in Main. You are in “{alternative}”.",
            alternative = alternative
        ))
    }

    /// One sentence on what is so right now.
    pub fn status(&self) -> String {
        if let Some(why) = self.only_in_main() {
            return words::say(&why);
        }
        let (together, _) = self.parted();
        let (is_empty, names) = (self.others.is_empty(), names(together));
        match (self.me, together.len()) {
            _ if !self.is_connected => t!("You are not connected to the others right now.").into(),
            (Me::Recording { comes_back: true }, _) => {
                t!("You are recording. Play Together is on afterwards.").into()
            }
            (Me::Recording { .. }, _) => t!("You are recording.").into(),
            (Me::PlaysOn, _) => t!("You play on alone. You join at the next start.").into(),
            _ if is_empty => t!("Nobody else is here right now.").into(),
            _ if self.others_in_main == 0 => t!("Nobody else is in Main right now.").into(),
            (Me::Alone, 0) => t!("Nobody plays together right now.").into(),
            (Me::Here, 0) => t!("Nobody else plays together right now.").into(),
            (Me::Alone, 1) => t!("{names} has Together on. You listen alone.", names),
            (Me::Alone, _) => t!("{names} play together without you.", names),
            (Me::Here, 1) if self.waits => {
                t!("{names} is playing. You join at the next start.", names)
            }
            (Me::Here, _) if self.waits => {
                t!("The others are playing. You join at the next start.").into()
            }
            (Me::Here, 1) => t!("You and {names} play together.", names),
            (Me::Here, _) => t!("You, {names} play together.", names),
        }
    }

    /// What is so, on the half that is lit, and on the other one what a click does.
    pub fn tip(&self, on: bool) -> String {
        let (together, _) = self.parted();
        match on {
            _ if on == self.is_on() || self.outside.is_some() => self.status(),
            false if self.is_recording() => t!("Stay alone after this recording").into(),
            false => t!("Listen on your own").into(),
            true if self.is_recording() => t!("Play together after this recording").into(),
            true if self.others.is_empty() => t!("Wait for the others").into(),
            true if self.others_in_main == 0 => self.status(),
            true if together.is_empty() && self.others_in_main < self.others.len() => {
                t!("Play together with others in Main").into()
            }
            true if together.is_empty() => t!("Bring the others in").into(),
            true => t!("Play together with {names}", names = names(together)),
        }
    }

    /// I am in it, and somebody else is too.
    pub fn is_with_others(&self) -> bool {
        self.me == Me::Here && !self.parted().0.is_empty()
    }

    /// Everybody who plays together, me first.
    pub fn room(&self) -> Vec<PersonData> {
        let me = (self.me == Me::Here).then_some(&self.myself);
        let (together, _) = self.parted();
        me.into_iter().chain(together).cloned().collect()
    }

    /// The colour of a half that is lit.
    pub fn color(&self, on: bool) -> Option<Hsla> {
        (on == self.is_on()).then(|| match on {
            false => theme::lit(),
            true if self.is_with_others() => theme::accent(),
            true => theme::accent_soft(),
        })
    }

    /// A number is in the place of the faces.
    fn has_number(&self, shows: Option<Shows>) -> bool {
        shows == Some(Shows::Number) && self.others.len() > 1
    }

    /// Where the light is in this frame. Only a choice moves it, mine or that of somebody else.
    pub fn light(&self, shows: Option<Shows>, window: &mut Window, cx: &mut App) -> Light {
        let has_company = !self.parted().0.is_empty();
        let has_ring = has_company && !self.is_on();
        let has_people = !matches!(shows, None | Some(Shows::Halves));
        let has_number = self.has_number(shows);
        let way = widgets::glide("light-way", self.is_on(), window, cx);
        let green = widgets::glide("light-green", self.is_with_others(), window, cx);
        // What is not drawn here must not ask for frames.
        let mut glide =
            |is_seen, id: ElementId, is_on| widgets::glide_if(is_seen, id, is_on, window, cx);
        // When nobody is left in it, it is gone at once.
        let ring = glide(has_people && has_company, "light-ring".into(), has_ring);
        let number = glide(has_number, "light-number".into(), has_company);
        let people = self.others.iter().take(FACES);
        let has_faces = has_people && !has_number;
        let faces = people.map(|it| glide(has_faces, it.face_id(), it.together));
        let faces = faces.collect();
        let fades = cx.reduce_motion();
        Light {
            way,
            green,
            ring,
            room: match fades {
                true => f32::from(u8::from(has_ring)),
                false => ring,
            },
            number,
            faces,
            moves: way != f32::from(u8::from(self.is_on())),
            fades,
        }
    }

    /// Of Alone and Together. `shows` is for the control bar. The People panel, which has the
    /// faces in its list, has none.
    fn widths(&self, shows: Option<Shows>) -> [f32; 2] {
        match shows {
            Some(shows) => [false, true].map(|on| half_width(on, self.others.len(), shows)),
            None => [48.0, (word() + 1.0).max(48.0)],
        }
    }

    /// One of the two halves. What is lit is so already, so that everybody can choose at any
    /// moment, and nobody switches it off for the other one.
    pub fn half(
        &self,
        on: bool,
        shows: Option<Shows>,
        light: &Light,
        choose: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Stateful<Div> {
        let id = match (shows.is_some(), on) {
            (true, false) => "play-alone",
            (true, true) => "play-together",
            (false, false) => "people-alone",
            (false, true) => "people-together",
        };
        let (color, ink) = light.under(on, track(shows));
        let half = widgets::bar_text(id, label(on), Some(color.into())).text_color(ink);
        let half = self.with_words(half, on, shows, light);
        let shown = |color| {
            let (color, ink) = light.under(on, color);
            move |style: StyleRefinement| style.bg(color).text_color(ink)
        };
        let hover = shown(theme::control_hover());
        match on == self.is_on() || self.outside.is_some() {
            // The pointer that has chosen it is still there. It is covered from one side.
            true => (half.cursor_default()).when(light.moves, |half| half.hover(hover)),
            false => (half.hover(hover))
                .active(shown(theme::control_press()))
                .on_click(choose),
        }
    }

    /// As wide as the half is now, with how many more there are than have a face. The light has
    /// the same words at the same places.
    fn with_words<E: Styled + ParentElement>(
        &self,
        half: E,
        on: bool,
        shows: Option<Shows>,
        light: &Light,
    ) -> E {
        let height = if shows.is_some() { 32.0 } else { 24.0 };
        let width = self.widths(shows)[usize::from(on)];
        let half = half.h(px(height)).w(px(width)).px_0().justify_center();
        if !on || matches!(shows, None | Some(Shows::Halves)) {
            return half;
        }
        let more = more(self.others.len()).filter(|_| shows != Some(Shows::Number));
        // The ring alone needs less room than the ring and a face after it.
        let has_face = self.parted().0.len() < FACES;
        let room = light.room * if has_face { AFTER_RING } else { 2.5 };
        half.justify_start().pl(px(7.0)).children(more.map(|more| {
            div()
                .debug_selector(|| "together-more".to_owned())
                .absolute()
                .left(px(word() + hand_width(FACES) + room))
                .h_full()
                .flex()
                .items_center()
                .child(more)
        }))
    }

    /// Both halves, over them the light with their words in its own ink, and the faces above all.
    pub fn with_light(
        &self,
        halves: [Stateful<Div>; 2],
        shows: Option<Shows>,
        light: &Light,
        window: &Window,
    ) -> Div {
        let [alone, together] = self.widths(shows);
        let sides = [alone * light.way, alone + together * light.way];
        let [left, right] = sides.map(|x| window.pixel_snap(px(x)));
        let id = if shows.is_some() {
            "play-light"
        } else {
            "people-light"
        };
        let words = [false, true].map(|on| {
            let half = div().flex_none().flex().items_center().whitespace_nowrap();
            let half = half.debug_selector(|| {
                let word = if on { "together" } else { "alone" };
                format!("{id}-{word}")
            });
            self.with_words(half.child(label(on)), on, shows, light)
        });
        let color = light.color();
        let slides = div()
            .debug_selector(|| id.to_owned())
            .absolute()
            .top_0()
            .left(left)
            .w(right - left)
            .h_full()
            .overflow_hidden()
            .child(div().size_full().rounded_full().bg(color))
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left(-left)
                    .flex()
                    .text_color(theme::on_moving(color))
                    .children(words),
            );
        let faces = shows.filter(|shows| *shows != Shows::Halves);
        div()
            .relative()
            .flex_none()
            .flex()
            .rounded_full()
            .bg(track(shows))
            .when(self.outside.is_some(), |row| row.opacity(GRAY))
            .children(halves)
            .when(!light.fades, |row| row.child(slides))
            .children(faces.map(|shows| self.faces(shows, light)))
    }

    /// Who is there, in the half Together. Those who play together are bright, and a ring
    /// is around them while I am not among them.
    fn faces(&self, shows: Shows, light: &Light) -> Div {
        const HALF: &str = "together-half";
        let [alone, together] = self.widths(Some(shows));
        let row = div()
            .debug_selector(|| "together-faces".to_owned())
            .absolute()
            .left(px(word()))
            .h_full()
            .flex()
            .items_center();
        let count = self.others.len();
        let in_ring = self.parted().0.len();
        let (badges, bright, in_ring) = match self.has_number(Some(shows)) {
            true => {
                let count = if in_ring > 0 { in_ring } else { count };
                (vec![number(count)], &[light.number][..], in_ring.min(1))
            }
            false => {
                let people = self.others.iter().take(FACES);
                let badges = people.map(PersonData::badge).collect();
                (badges, &light.faces[..], in_ring.min(FACES))
            }
        };
        let cards = badges.into_iter().zip(bright).enumerate();
        let cards = cards.map(|(index, (badge, bright))| {
            let is_after_ring = index > 0 && index == in_ring;
            let room = if index >= in_ring { light.room } else { 0.0 };
            let x = word() + STEP * index as f32 + AFTER_RING * room;
            let edge = |color| {
                let color = light.behind(x, together, color);
                let ring = if index < in_ring { light.ring } else { 0.0 };
                let color = Hsla::from(mix(color, theme::accent_soft(), ring));
                color.opacity(if is_after_ring { 1.0 - room } else { 1.0 })
            };
            let (color, hover) = (edge(track(Some(shows))), edge(theme::control_hover()));
            let press = edge(theme::control_press());
            card(badge.opacity(0.6 + 0.4 * bright), FACE, index)
                .id(("together-face", index))
                .when(is_after_ring, |card| {
                    card.ml(px(NEXT_CARD + AFTER_RING * room))
                })
                .when(index > 0, |card| {
                    let card = card.bg(color).group_hover(HALF, |card| card.bg(hover));
                    // What is lit answers no press.
                    card.when(!self.is_on(), |card| {
                        card.group_active(HALF, |card| card.bg(press))
                    })
                })
        });
        let ring = (light.ring > 0.0).then(|| ring(in_ring, light.ring));
        let waits = (count == 0 && light.way > 0.0).then(|| dots().opacity(light.way));
        let row = row.children(ring).children(waits).children(cards);
        div()
            .group(HALF)
            .absolute()
            .top_0()
            .left(px(alone))
            .w(px(together))
            .h_full()
            .child(row)
    }
}

/// The light over the half that is on, and what changes with it, as they are in this frame. Each
/// number goes from 0 to 1, see [`widgets::glide`].
pub struct Light {
    /// From Alone to Together: its place, its width and its colour.
    way: f32,
    /// From soft green to green, which says that somebody else is in it.
    green: f32,
    /// The ring around those who play together without me.
    ring: f32,
    /// How much of its room is there.
    room: f32,
    /// The faces that are shown, or the number in their place. Those who play together are bright.
    faces: Vec<f32>,
    number: f32,
    moves: bool,
    /// With Reduce Motion, each half has a light of its own, which comes or goes where it is.
    fades: bool,
}

impl Light {
    fn color(&self) -> Rgba {
        mix(theme::lit(), self.of_together(), self.way)
    }

    fn of_together(&self) -> Rgba {
        mix(theme::accent_soft(), theme::accent(), self.green)
    }

    /// The colour of a half and of its word, if it is `color` without its light.
    fn under(&self, on: bool, color: Hsla) -> (Rgba, Hsla) {
        let (light, part) = match on {
            true => (self.of_together(), self.way),
            false => (theme::lit().into(), 1.0 - self.way),
        };
        if !self.fades || part == 0.0 {
            return (color.into(), theme::text());
        }
        let color = mix(color, light, part);
        (color, theme::on_moving(color))
    }

    /// Behind the left side of a face at `x` in the half Together, which is so wide.
    fn behind(&self, x: f32, width: f32, color: Hsla) -> Rgba {
        if self.fades {
            return self.under(true, color).0;
        }
        // The right side of the light goes past it.
        let part = ((width * self.way - x + 3.0) / 8.0).clamp(0.0, 1.0);
        mix(color, self.color(), part * part * (3.0 - 2.0 * part))
    }
}

fn label(on: bool) -> &'static str {
    if on { t!("Together") } else { t!("Alone") }
}

/// Behind both halves.
fn track(shows: Option<Shows>) -> Hsla {
    match shows {
        Some(_) => theme::panel(),
        None => theme::control(),
    }
}

/// So many play together without me. Their faces lie over it.
fn ring(count: usize, opacity: f32) -> Div {
    div()
        .debug_selector(|| "together-ring".to_owned())
        .absolute()
        .left(px(-2.0 * EDGE))
        .w(px(hand_width(count) + 4.0 * EDGE))
        .h(px(FACE + 4.0 * EDGE))
        .rounded_full()
        .border(px(EDGE))
        .border_color(theme::accent())
        .bg(theme::accent_soft())
        .opacity(opacity)
}

/// On a half in this view. Made when it is shown: after a quick click, that is later than the
/// click.
pub fn tip<V: 'static>(
    view: Entity<V>,
    on: bool,
    together: impl Fn(&V) -> Option<&Together> + 'static,
) -> impl Fn(&mut Window, &mut App) -> AnyView {
    move |window, cx| {
        let text = together(view.read(cx)).map(|it| it.tip(on));
        widgets::tip(text.unwrap_or_default())(window, cx)
    }
}

/// The first of them, and how many more there are. `behind` is the colour behind them.
pub fn faces(people: &[PersonData], size: f32, behind: Hsla) -> Div {
    let badges = people.iter().take(FACES).map(PersonData::badge);
    let row = div().flex().items_center();
    row.child(hand(badges, size, behind))
        .children(more(people.len()))
}

/// Like cards in a hand.
fn hand(badges: impl IntoIterator<Item = Div>, size: f32, behind: Hsla) -> Div {
    let badges = badges.into_iter().enumerate();
    let cards = badges
        .map(|(index, badge)| card(badge, size, index).when(index > 0, |card| card.bg(behind)));
    div().flex().items_center().mr(px(-EDGE)).children(cards)
}

/// From the edge around one card to that of the next.
const NEXT_CARD: f32 = STEP - FACE - 2.0 * EDGE;

fn card(badge: Div, size: f32, index: usize) -> Div {
    let card = div().flex_none().p(px(EDGE)).rounded_full();
    let left = if index == 0 { -EDGE } else { NEXT_CARD };
    card.ml(px(left)).child(face(badge, size))
}

/// With letters of 10 in one of 18, and of 11 in one of 22.
pub fn face(badge: Div, size: f32) -> Div {
    badge.size(px(size)).text_size(px(5.5 + size / 4.0))
}

fn more(count: usize) -> Option<Div> {
    let text = div().ml(px(3.0)).text_size(px(11.0));
    (count > FACES).then(|| text.child(format!("+{}", count - FACES)))
}

fn number(count: usize) -> Div {
    div()
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(theme::text())
        .text_color(theme::lcd())
        .font_weight(FontWeight::SEMIBOLD)
        .child(count.to_string())
}

/// It is on, and nobody is there yet.
fn dots() -> Div {
    let dot = || div().size(px(2.5)).rounded_full().bg(theme::text());
    div()
        .w(px(FACE))
        .flex()
        .justify_center()
        .gap(px(2.5))
        .children([dot(), dot(), dot()])
}

/// How a sentence speaks of somebody with this name.
pub fn name_in_words(name: &str) -> String {
    match people::short(name) {
        name if name.is_empty() => t!("Somebody" as who).to_owned(),
        name => name,
    }
}

/// "Anna", "Anna and Mei" or "Anna and 2 others".
fn names(people: &[PersonData]) -> String {
    let name = |person: &PersonData| name_in_words(&person.name);
    match people {
        [] => String::new(),
        [one] => name(one),
        [one, two] => words::listed(&[name(one), name(two)]),
        [one, rest @ ..] => t!(
            rest.len(),
            "{who} and {n} other" | "{who} and {n} others",
            who = name(one)
        ),
    }
}

#[cfg(any(test, feature = "capture"))]
impl Together {
    /// So many others are online, and the first `together` of them play together.
    pub fn pretend(me: Me, others: &[&str], together: usize) -> Self {
        let person = |(index, name): (usize, &&str)| PersonData {
            name: (*name).to_owned(),
            together: index < together,
            ..crate::project_window::people_panel::person(index as u8 + 1)
        };
        Self {
            me,
            outside: None,
            is_connected: true,
            is_playing: false,
            waits: false,
            myself: crate::project_window::people_panel::person(0),
            others: others.iter().enumerate().map(person).collect(),
            others_in_main: others.len(),
        }
    }

    /// The same in this alternative.
    pub fn pretend_in(mut self, alternative: &str) -> Self {
        self.outside = Some(alternative.to_owned());
        self
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use gpui::{Context, TestAppContext, VisualTestContext};

    use super::*;

    /// Only the halves, with people who are not in a session.
    struct Bar {
        together: Together,
        shows: Option<Shows>,
    }

    impl Render for Bar {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let Self { together, shows } = self;
            let light = together.light(*shows, window, cx);
            let halves = [false, true].map(|on| together.half(on, *shows, &light, |_, _, _| ()));
            together.with_light(halves, *shows, &light, window)
        }
    }

    /// Draws these people in the next frame, 16 ms later. Says how many more frames it asks for.
    fn draw(
        bar: &Entity<Bar>,
        (me, others, together): (Me, &[&str], usize),
        cx: &mut VisualTestContext,
    ) -> usize {
        cx.executor().advance_clock(Duration::from_millis(16));
        cx.update(|window, cx| window.simulate_next_frame(cx));
        bar.update(cx, |bar, cx| {
            bar.together = Together::pretend(me, others, together);
            cx.notify();
        });
        cx.run_until_parked();
        // At the same moment, so nothing moves on.
        cx.update(|window, cx| window.simulate_next_frame(cx))
    }

    fn bar(shows: Option<Shows>, cx: &mut TestAppContext) -> (Entity<Bar>, &mut VisualTestContext) {
        cx.add_window_view(|_, _| Bar {
            together: Together::pretend(Me::Alone, &[], 0),
            shows,
        })
    }

    const RING: &str = "together-ring";

    /// It fades when I come into it, but it is never around somebody who listens alone.
    #[gpui::test]
    fn the_ring_goes_at_once_when_nobody_is_left_in_it(cx: &mut TestAppContext) {
        let (bar, cx) = bar(Some(Shows::All), cx);
        for (me, together, is_there) in [
            (Me::Alone, 1, true),
            (Me::Here, 1, true),
            (Me::Alone, 1, true),
            (Me::Alone, 0, false),
        ] {
            for _ in 0..3 {
                draw(&bar, (me, &["Anna", "Mei"], together), cx);
            }
            assert_eq!(
                cx.debug_bounds(RING).is_some(),
                is_there,
                "{me:?} {together}"
            );
        }
    }

    #[gpui::test]
    fn what_has_gone_at_once_asks_for_no_frames(cx: &mut TestAppContext) {
        let (bar, cx) = bar(Some(Shows::All), cx);
        let (with_anna, alone) = ((Me::Alone, &["Anna"][..], 1), (Me::Alone, &[][..], 0));
        assert!(draw(&bar, with_anna, cx) > 0, "the ring comes");
        for _ in 0..40 {
            draw(&bar, with_anna, cx);
        }
        assert!(cx.debug_bounds(RING).is_some());
        assert_eq!(draw(&bar, with_anna, cx), 0, "it rests");
        assert_eq!(draw(&bar, alone, cx), 0, "Anna is gone");
        // The ring comes from nothing again, not from where nobody has seen it.
        assert!(draw(&bar, with_anna, cx) > 0);
        assert!(cx.debug_bounds(RING).is_none());
    }

    /// The number is there instead of the faces, and the People panel has neither.
    #[gpui::test]
    fn what_a_narrow_bar_leaves_out_asks_for_no_frames(cx: &mut TestAppContext) {
        let (bar, cx) = bar(None, cx);
        let others = &["Anna", "Mei"][..];
        // How many springs move when somebody turns it on.
        for (shows, springs) in [
            (None, 0),
            (Some(Shows::Halves), 0),
            (Some(Shows::Number), 2),
            (Some(Shows::ShareIcon), 2),
        ] {
            bar.update(cx, |bar, _| bar.shows = shows);
            for _ in 0..40 {
                draw(&bar, (Me::Alone, others, 0), cx);
            }
            assert_eq!(draw(&bar, (Me::Alone, others, 1), cx), springs, "{shows:?}");
        }
    }

    fn light(way: f32, green: f32, fades: bool) -> Light {
        Light {
            way,
            green,
            ring: 0.0,
            room: 0.0,
            faces: vec![],
            number: 0.0,
            moves: true,
            fades,
        }
    }

    /// 0xRRGGBB
    fn hex(color: impl Into<Rgba>) -> u32 {
        let Rgba { r, g, b, .. } = color.into();
        let parts = [r, g, b].map(|part| (part * 255.0).round() as u32);
        parts.iter().fold(0, |hex, part| hex << 8 | part)
    }

    /// The numbers are those of the design, after 0, 33, 67 and 100 ms and at rest: if nobody else
    /// is in it, and if somebody is, so that both springs begin at the click.
    #[test]
    fn the_light_changes_its_colour_on_the_way() {
        const WHITE: u32 = 0xffffff;
        const BLACK: u32 = 0x111311;
        for (way, waits, plays, ink) in [
            (0.0, 0x575c60, 0x575c60, WHITE),
            (0.20181, 0x525a56, 0x555f58, WHITE),
            (0.50174, 0x495648, 0x5e7454, WHITE),
            (0.71542, 0x44543e, 0x6d9156, BLACK),
            (1.0, 0x3c5130, 0x8cc860, BLACK),
        ] {
            assert_eq!(hex(light(way, 0.0, false).color()), waits, "{way}");
            let color = light(way, way, false).color();
            assert_eq!(
                [hex(color), hex(theme::on_moving(color))],
                [plays, ink],
                "{way}"
            );
        }

        // At rest it is that of the picture in the help.
        for (me, together) in [(Me::Alone, 1), (Me::Here, 0), (Me::Here, 1)] {
            let it = Together::pretend(me, &["Anna"], together);
            let [way, green] = [it.is_on(), it.is_with_others()].map(|is| f32::from(u8::from(is)));
            let color = light(way, green, false).color();
            assert_eq!(hex(color), hex(it.color(it.is_on()).unwrap()), "{me:?}");
        }
    }

    /// Then each half has a light of its own, and its word is always readable.
    #[test]
    fn with_reduce_motion_one_half_fades_out_and_the_other_in() {
        let under = |way, fades| {
            let light = light(way, 1.0, fades);
            [false, true].map(|on| light.under(on, theme::panel()))
        };
        let colors = |halves: [(Rgba, Hsla); 2]| halves.map(|(color, ink)| [hex(color), hex(ink)]);
        let unlit = [0x242627, 0xe8eaea];
        assert_eq!(colors(under(0.0, true)), [[0x575c60, 0xffffff], unlit]);
        assert_eq!(
            colors(under(0.5, true)),
            [[0x3e4144, 0xffffff], [0x587744, 0xffffff]]
        );
        assert_eq!(colors(under(1.0, true)), [unlit, [0x8cc860, 0x111311]]);
        // What slides lies over the halves, which stay as they are.
        assert_eq!(colors(under(0.5, false)), [unlit, unlit]);
    }

    #[test]
    fn each_state_says_what_is_so_and_what_a_click_does() {
        const COMES_BACK: Me = Me::Recording { comes_back: true };
        const STAYS_OUT: Me = Me::Recording { comes_back: false };
        let check = |me, others: &[&str], together, status: &str, click: &str| {
            let it = Together::pretend(me, others, together);
            let is_on = matches!(me, Me::Here | COMES_BACK | Me::PlaysOn);
            assert_eq!(it.is_on(), is_on, "{status}");
            assert_eq!([it.status(), it.tip(it.is_on())], [status, status]);
            assert_eq!(it.tip(!it.is_on()), click, "{status}");
            let it = it.pretend_in("Slow");
            let why = "Play Together works only in Main. You are in “Slow”.";
            assert_eq!([it.status(), it.tip(false), it.tip(true)], [why; 3]);
        };
        let (anna, mei, all) = (&["Anna"], &["Anna", "Mei"], &["Anna", "Mei", "Ben"]);
        let nobody = "Nobody else is here right now.";
        check(Me::Alone, &[], 0, nobody, "Wait for the others");
        let status = "Nobody plays together right now.";
        check(Me::Alone, anna, 0, status, "Bring the others in");
        let status = "Anna has Together on. You listen alone.";
        check(Me::Alone, mei, 1, status, "Play together with Anna");
        let (status, click) = (
            "Anna and Mei play together without you.",
            "Play together with Anna and Mei",
        );
        check(Me::Alone, all, 2, status, click);
        let (status, click) = (
            "Anna and 2 others play together without you.",
            "Play together with Anna and 2 others",
        );
        check(Me::Alone, all, 3, status, click);

        let alone = "Listen on your own";
        check(Me::Here, mei, 1, "You and Anna play together.", alone);
        check(Me::Here, all, 2, "You, Anna and Mei play together.", alone);
        let status = "You, Anna and 2 others play together.";
        check(Me::Here, all, 3, status, alone);
        let status = "Nobody else plays together right now.";
        check(Me::Here, all, 0, status, alone);
        check(Me::Here, &[], 0, nobody, alone);

        let status = "You are recording. Play Together is on afterwards.";
        let click = "Stay alone after this recording";
        check(COMES_BACK, all, 1, status, click);
        let click = "Play together after this recording";
        check(STAYS_OUT, all, 1, "You are recording.", click);
        let status = "You play on alone. You join at the next start.";
        check(Me::PlaysOn, all, 1, status, alone);

        // First names, and none longer than there is room for.
        let status = "You and Bartholomew… play together.";
        check(Me::Here, &["Bartholomews Smith"], 1, status, alone);
        check(
            Me::Here,
            &[" "],
            1,
            "You and Somebody play together.",
            alone,
        );

        // After a recording, the others may play already.
        for (together, status) in [
            (1, "Anna is playing. You join at the next start."),
            (2, "The others are playing. You join at the next start."),
        ] {
            let mut waits = Together::pretend(Me::Here, all, together);
            waits.waits = true;
            assert_eq!(waits.status(), status);
        }

        for me in [Me::Alone, Me::Here, COMES_BACK, STAYS_OUT, Me::PlaysOn] {
            let offline = Together {
                is_connected: false,
                ..Together::pretend(me, &[], 0)
            };
            let status = "You are not connected to the others right now.";
            assert_eq!(offline.tip(offline.is_on()), status);
        }
    }

    #[test]
    fn the_tip_only_offers_to_play_with_people_in_main() {
        let nobody = "Nobody else is in Main right now.";
        let anna = &["Anna"][..];
        let both = &["Cleo", "Anna"][..];
        for (me, others, in_main, following, tip) in [
            (Me::Alone, anna, 0, 0, nobody),
            (Me::Here, anna, 0, 0, nobody),
            (Me::Alone, both, 1, 0, "Play together with others in Main"),
            (Me::Alone, both, 1, 1, "Play together with Cleo"),
        ] {
            let mut it = Together::pretend(me, others, following);
            it.others_in_main = in_main;
            assert_eq!(it.tip(true), tip, "{me:?}");
        }
    }
}
