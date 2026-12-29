//! Play Together: who plays together right now, in one value for every view that shows it,
//! and the two halves in the control bar.

use gpui::{
    AnyView, App, ClickEvent, Div, Entity, FontWeight, Hsla, Stateful, Window, div, prelude::*, px,
};
use moss_project_session::{Session, SharingStatus};
use moss_ui_kit::words;

use crate::presenters::people;
use crate::project_window::people_panel::PersonData;
use crate::{widgets, widgets::theme};

/// Between the parts of the capsule.
pub const GAP: f32 = 2.0;
/// The question mark beside the halves.
pub const HELP: f32 = 28.0;
pub const FACE: f32 = 18.0;
/// From one face to the next. Each lies a little over the one before.
const STEP: f32 = 16.0;
/// Around a face, in the colour of what is behind it.
const EDGE: f32 = 1.5;
/// So many have a face, and how many more there are is a number.
const FACES: usize = 3;
const MORE: f32 = 22.0;
/// With the word Together, or the word Share.
const WORD: f32 = 67.0;
const SHARE: f32 = 52.0;
const ICON: f32 = 30.0;
/// That an agent works here too.
const SIGN: f32 = 28.0;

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
    is_connected: bool,
    /// The project plays here, for me alone or for everyone in the room.
    pub is_playing: bool,
    /// The others play, and I begin with them the next time.
    pub waits: bool,
    pub myself: PersonData,
    /// Who is online. First those who play together, then the rest, each by name.
    pub others: Vec<PersonData>,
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
        let people = session.people().into_iter();
        let (myself, mut others): (Vec<_>, Vec<_>) = people
            .filter(|person| person.is_online || person.is_me)
            .map(|person| people::person(session.project(), person))
            .partition(|person| person.you);
        others.sort_by_key(|person| !person.together);
        Some(Self {
            me,
            is_connected: session.sharing().status == SharingStatus::Connected,
            is_playing: session.transport().playing,
            waits: follow.waits,
            myself: myself.into_iter().next()?,
            others,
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

    /// One sentence on what is so right now.
    pub fn status(&self) -> String {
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
            _ if on == self.is_on() => self.status(),
            false if self.is_recording() => t!("Stay alone after this recording").into(),
            false => t!("Listen on your own").into(),
            true if self.is_recording() => t!("Play together after this recording").into(),
            true if self.others.is_empty() => t!("Wait for the others").into(),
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
    pub fn light(&self, on: bool) -> Option<Hsla> {
        (on == self.is_on()).then(|| match on {
            false => theme::lit(),
            true if self.is_with_others() => theme::accent(),
            true => theme::accent_soft(),
        })
    }

    /// One of the two halves. What is lit is so already, so that everybody can choose at any
    /// moment, and nobody switches it off for the other one.
    fn choice(
        &self,
        id: &'static str,
        on: bool,
        choose: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Stateful<Div> {
        let label = if on { t!("Together") } else { t!("Alone") };
        let lit = self.light(on);
        let half = widgets::bar_text(id, label, lit).px_0().justify_center();
        match lit {
            Some(_) => half.cursor_default(),
            None => half.on_click(choose),
        }
    }

    /// In the People panel, which has the faces in its list.
    pub fn small_half(
        &self,
        on: bool,
        choose: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Stateful<Div> {
        let (id, width) = match on {
            false => ("people-alone", 48.0),
            true => ("people-together", (word() + 1.0).max(48.0)),
        };
        let half = self.choice(id, on, choose);
        half.h(px(24.0)).min_w(px(width)).px_1()
    }

    /// In the control bar.
    pub fn half(
        &self,
        on: bool,
        shows: Shows,
        choose: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Stateful<Div> {
        let id = if on { "play-together" } else { "play-alone" };
        let half = self
            .choice(id, on, choose)
            .w(px(half_width(on, self.others.len(), shows)));
        if !on || shows == Shows::Halves {
            return half;
        }
        let behind = self.light(on).unwrap_or_else(theme::panel);
        half.justify_start()
            .pl(px(7.0))
            .child(self.faces(shows, behind))
    }

    /// Who is there, in the half Together. Those who play together are bright, and a ring
    /// is around them while I am not among them.
    fn faces(&self, shows: Shows, behind: Hsla) -> Div {
        let row = div()
            .debug_selector(|| "together-faces".to_owned())
            .absolute()
            .left(px(word()))
            .h_full()
            .flex()
            .items_center();
        if self.others.is_empty() {
            return row.when(self.is_on(), |row| row.child(dots()));
        }
        let count = self.others.len();
        let is_number = shows == Shows::Number && count > 1;
        let (together, alone) = self.badges(is_number);
        let alone = alone.into_iter().map(|badge| badge.opacity(0.6));
        let row = match !self.is_on() && !together.is_empty() {
            true => row
                .child(ring(together))
                .child(hand(alone, FACE, behind).ml(px(1.0))),
            false => row.child(hand(together.into_iter().chain(alone), FACE, behind)),
        };
        row.children(more(count).filter(|_| !is_number))
    }

    /// Of those who play together, and of those who play alone.
    fn badges(&self, is_number: bool) -> (Vec<Div>, Vec<Div>) {
        let (together, alone) = self.parted();
        if is_number {
            return match together.len() {
                0 => (vec![], vec![number(alone.len())]),
                count => (vec![number(count)], vec![]),
            };
        }
        let left = FACES.saturating_sub(together.len());
        let badges = |people: &[PersonData], count| {
            let people = people.iter().take(count);
            people.map(PersonData::badge).collect()
        };
        (badges(together, FACES), badges(alone, left))
    }
}

/// They play together without me.
fn ring(badges: Vec<Div>) -> Div {
    hand(badges, FACE, theme::accent_soft())
        .ml(px(-2.0 * EDGE))
        .mr_0()
        .pl(px(EDGE))
        .h(px(FACE + 4.0 * EDGE))
        .rounded_full()
        .border(px(EDGE))
        .border_color(theme::accent())
        .bg(theme::accent_soft())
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
    let badges = badges.into_iter().enumerate().map(|(index, badge)| {
        let card = div().flex_none().p(px(EDGE)).rounded_full();
        let card = card.child(face(badge, size));
        match index {
            0 => card.ml(px(-EDGE)),
            _ => card.ml(px(STEP - FACE - 2.0 * EDGE)).bg(behind),
        }
    });
    div().flex().items_center().mr(px(-EDGE)).children(badges)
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
            ..crate::project_window::people_panel::person(1)
        };
        Self {
            me,
            is_connected: true,
            is_playing: false,
            waits: false,
            myself: crate::project_window::people_panel::person(0),
            others: others.iter().enumerate().map(person).collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
