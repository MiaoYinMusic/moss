//! What hangs below Alone and Together: the help of the question mark, and a bubble when
//! another person has just brought me in. `presenters/together.rs` knows who plays together.

use std::time::{Duration, Instant};

use gpui::{
    App, Context, Div, FontWeight, Hsla, PathBuilder, deferred, div, point, prelude::*, px,
};
use moss_project_model::PersonId;

use crate::presenters::together::{self, Together};
use crate::project_window::ProjectWindow;
use crate::project_window::cards::{Drawing, drawing};
use crate::project_window::people_panel::PersonData;
use crate::widgets::icons::Icon;
use crate::widgets::{self, Floating, theme};

/// Longer than a notice: whoever reads it has done nothing to expect it.
const BUBBLE_TIME: Duration = Duration::from_secs(10);
const BUBBLE_WIDTH: f32 = 292.0;
const BUBBLE_HEIGHT: f32 = 100.0;
/// Below the upper edge of the half Together, which is 12 below that of the control bar.
const BUBBLE_TOP: f32 = 47.0;
/// What else lies over the tracks begins so far below the title row while the bubble is there.
pub const BELOW_BUBBLE: f32 = 12.0 + BUBBLE_TOP + BUBBLE_HEIGHT + 8.0;

pub enum TogetherPopup {
    Help,
    BroughtIn {
        /// The name of who has chosen Together.
        by: String,
        /// None as long as it waits behind something else.
        until: Option<Instant>,
    },
}

impl TogetherPopup {
    pub fn is_help(&self) -> bool {
        matches!(self, Self::Help)
    }
}

impl ProjectWindow {
    pub(super) fn play_together(&mut self, on: bool, cx: &mut Context<Self>) {
        self.document.update(cx, |w, cx| {
            w.with_session(cx, |session| session.follow(on));
        });
    }

    /// Somebody else has chosen Together, and that has brought me in.
    pub(super) fn show_brought_in(&mut self, by: PersonId, cx: &mut Context<Self>) {
        if self.shows_together_help() {
            return;
        }
        // The project does not know somebody new yet.
        let people = self.document.read(cx).session().people();
        let person = people.iter().find(|person| person.id == by);
        let by = together::name_in_words(person.map_or("", |person| &person.name));
        self.together_popup = Some(TogetherPopup::BroughtIn { by, until: None });
        cx.notify();
    }

    /// Closes what has had its time, or no longer says what is so. Returns whether it has.
    pub(super) fn check_together_popup(&mut self, cx: &App) -> bool {
        if self.together_popup.is_none() {
            return false;
        }
        let waits = self.asks_something(cx);
        let has_menu = self.has_menu(cx);
        let together = self.people.together();
        let is_over = |popup: &mut TogetherPopup| match popup {
            TogetherPopup::Help => waits || has_menu || together.is_none(),
            TogetherPopup::BroughtIn { until, .. } => {
                let now = Instant::now();
                *until = (!waits).then(|| until.unwrap_or(now + BUBBLE_TIME));
                until.is_some_and(|until| until <= now)
                    || !together.is_some_and(Together::is_with_others)
            }
        };
        self.together_popup.take_if(is_over).is_some()
    }

    fn shows_together_help(&self) -> bool {
        (self.together_popup.as_ref()).is_some_and(TogetherPopup::is_help)
    }

    pub(super) fn close_together_help(&mut self, cx: &mut Context<Self>) -> bool {
        self.close_popup_if(TogetherPopup::is_help, cx)
    }

    /// It has said what it had to say.
    pub(super) fn close_bubble(&mut self, cx: &mut Context<Self>) {
        self.close_popup_if(|popup| !popup.is_help(), cx);
    }

    fn close_popup_if(
        &mut self,
        is_it: impl Fn(&TogetherPopup) -> bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let closed = self.together_popup.take_if(|popup| is_it(popup)).is_some();
        if closed {
            cx.notify();
        }
        closed
    }

    pub(super) fn shows_bubble(&self) -> bool {
        matches!(
            self.together_popup,
            Some(TogetherPopup::BroughtIn { until: Some(_), .. })
        )
    }

    /// A dialog, which would lie below the bubble, or the question of an agent.
    fn asks_something(&self, cx: &App) -> bool {
        self.timeline.read(cx).dialog.is_some()
            || self.entry.as_ref().is_some_and(|entry| entry.in_dialog)
            || self.bounce_dialog.is_some()
            || self.share_dialog.is_some()
            || self.people.agent_asks()
    }

    // ---- the help ----------------------------------------------------------

    /// The question mark, with the help below it.
    pub(super) fn render_together_help(&self, cx: &Context<Self>) -> Option<Div> {
        let together = self.people.together()?;
        let is_open = self.shows_together_help();
        let lit = is_open.then(theme::control_hover);
        let button = widgets::bar_icon(
            "play-together-help",
            t!("Play Together Help"),
            Icon::Help,
            theme::text(),
            lit,
        )
        .size(px(together::HELP))
        .on_click(cx.listener(|this, _, _, cx| {
            this.together_popup = Some(TogetherPopup::Help);
            cx.notify();
        }));
        let button = match is_open {
            true => button,
            false => button.tooltip(widgets::tip(t!("What is Play Together?"))),
        };
        // A press on the question mark meets what lies behind the help, too.
        let dismiss = cx.listener(|this, _, _, cx| {
            this.close_together_help(cx);
        });
        let help = is_open.then(|| {
            let place = div().absolute().left(px(-158.0)).top(px(38.0));
            place.child(widgets::popup_here(help(together), dismiss))
        });
        Some(div().relative().flex_none().child(button).children(help))
    }

    // ---- the bubble --------------------------------------------------------

    /// In the half Together, below which it hangs. It takes neither the focus nor any keys:
    /// Space has to play.
    pub(super) fn render_bubble(&self, cx: &Context<Self>) -> Option<Div> {
        let Some(TogetherPopup::BroughtIn { by, until: Some(_) }) = &self.together_popup else {
            return None;
        };
        let alone = widgets::button("bubble-alone", t!("Play Alone")).on_click(cx.listener(
            |this, _, _, cx| {
                this.close_bubble(cx);
                this.play_together(false, cx);
            },
        ));
        let close = widgets::close("close-bubble")
            .bg(theme::control())
            .on_click(cx.listener(|this, _, _, cx| this.close_bubble(cx)));
        let bubble = div()
            .debug_selector(|| "brought-in".to_owned())
            .occlude()
            .w(px(BUBBLE_WIDTH))
            .h(px(BUBBLE_HEIGHT))
            .flex()
            .flex_col()
            .justify_between()
            .pl(px(14.0))
            .pr(px(11.0))
            .pt(px(8.0))
            .pb(px(10.0))
            .floating()
            .cursor_default()
            .text_color(theme::text())
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .child(title(by))
                    .child(close),
            )
            .child(what_comes_next(self.people.together()?))
            .child(div().flex().justify_end().child(alone));
        // As wide as the half, which has it in its middle.
        let place = div()
            .absolute()
            .top(px(BUBBLE_TOP))
            .left_0()
            .right_0()
            .flex()
            .justify_center();
        let bubble = div().relative().flex_none().child(bubble).child(beak());
        Some(place.child(deferred(bubble)))
    }
}

/// Points at the half Together, and hides the edge of the bubble there.
fn beak() -> Div {
    let picture = drawing(20.0, |to| {
        let mut inside = PathBuilder::fill();
        let corners = [(0.0, 11.5), (0.0, 10.0), (10.0, 0.0), (20.0, 10.0)];
        let corners = corners.into_iter().chain([(20.0, 11.5)]);
        let corners: Vec<_> = corners.map(|(x, y)| to.at(x, y)).collect();
        inside.add_polygon(&corners, true);
        to.path(inside, theme::raised());
        let mut edge = PathBuilder::stroke(px(1.0));
        edge.move_to(to.at(0.0, 10.0));
        edge.line_to(to.at(10.0, 0.0));
        edge.line_to(to.at(20.0, 10.0));
        to.path(edge, theme::outline());
    });
    div()
        .absolute()
        .top(px(-10.0))
        .left(px(BUBBLE_WIDTH / 2.0 - 10.0))
        .child(picture.w(px(20.0)).h(px(12.0)))
}

/// If there is no room for all of it, the name gets shorter.
fn title(by: &str) -> Div {
    let sentence = |who: &str| t!("{who} turned on Play Together.", who);
    let (text, [before, after]) = (sentence(by), around(&sentence(HERE)));
    let selector = text.clone();
    let title = div()
        .debug_selector(|| selector)
        .relative()
        .min_w_0()
        .flex()
        .gap(px(4.0))
        .font_weight(FontWeight::SEMIBOLD)
        .children(words(before))
        .child(div().min_w_0().truncate().child(by.to_owned()))
        .children(words(after));
    widgets::findable(title, "bubble-title", text)
}

/// In a sentence, the place of a value that is drawn by itself.
const HERE: &str = "\u{fffc}";

/// What the sentence says before that place, and behind it.
fn around(sentence: &str) -> [String; 2] {
    let (before, after) = sentence.split_once(HERE).unwrap_or((sentence, ""));
    [before, after].map(|part| part.trim().to_owned())
}

/// A part of a sentence, which tests find by its words. Not every language has something there.
fn words(part: String) -> Option<Div> {
    let selector = part.clone();
    let words = div().flex_none().debug_selector(|| selector);
    (!part.is_empty()).then(|| words.child(part))
}

/// What Space does now, and for whom.
fn press(key: &str, together: &Together) -> String {
    let is_for_two = together.room().len() < 3;
    match (together.is_playing, is_for_two) {
        (false, true) => t!("Press {key} to play for both of you.", key),
        (false, false) => t!("Press {key} to play for everyone.", key),
        (true, true) => t!("Press {key} to stop for both of you.", key),
        (true, false) => t!("Press {key} to stop for everyone.", key),
    }
}

/// That sentence behind the key.
fn space_does(together: &Together) -> String {
    let [_, does] = around(&press(HERE, together));
    does
}

fn what_comes_next(together: &Together) -> Div {
    if !together.waits {
        return press_space(together);
    }
    // Space would take the others away from where they are.
    let text = match &together.room()[..] {
        [_, other] => t!(
            "You join {who} at the next start.",
            who = together::name_in_words(&other.name)
        ),
        _ => t!("You join the others at the next start.").to_owned(),
    };
    said("bubble-waits", text)
}

fn press_space(together: &Together) -> Div {
    let space = t!("Space" as key);
    let [before, _] = around(&press(HERE, together));
    let key = div()
        .h(px(20.0))
        .px(px(6.0))
        .flex()
        .items_center()
        .rounded(px(4.0))
        .bg(theme::control_hover())
        .border_b_1()
        .border_color(theme::lit())
        .child(space);
    let row = div().relative().flex().items_center().gap(px(5.0));
    let row = (row.children(words(before)).child(key)).children(words(space_does(together)));
    widgets::findable(row, "bubble-keys", press(space, together))
}

/// A sentence that scripts find by its id, and tests by its words.
fn said(id: &'static str, text: String) -> Div {
    let words = text.clone();
    widgets::text(id, text).debug_selector(move || words)
}

// ---- what the help says -----------------------------------------------------

fn help(together: &Together) -> Div {
    let line = || div().h(px(1.0)).bg(theme::divider());
    div()
        .debug_selector(|| "about-together".to_owned())
        .occlude()
        .w(px(338.0))
        .floating()
        .text_size(px(13.0))
        .line_height(px(17.0))
        .text_color(theme::text())
        .child(what_is_so(together))
        .child(line())
        .child(what_they_mean(together))
        .child(line())
        .child(two_facts(together))
}

fn what_is_so(together: &Together) -> Div {
    let color = match together.is_with_others() {
        true => theme::accent(),
        false => theme::text_dim(),
    };
    let words = div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .child(
            div()
                .font_weight(FontWeight::SEMIBOLD)
                .child(t!("Play Together")),
        )
        .child(said("together-status", together.status()).text_color(color));
    let faces = together::faces(&together.room(), 22.0, theme::raised()).flex_none();
    div()
        .flex()
        .items_center()
        .gap(px(12.0))
        .px(px(14.0))
        .py(px(9.0))
        .child(words)
        .child(faces)
}

/// The two halves as they are now. They are a picture, and the control is just above.
fn what_they_mean(together: &Together) -> Div {
    let half = |on: bool| {
        let color = together.color(on);
        let half = div()
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .gap(px(8.0))
            .rounded_full()
            .when_some(color, |half, color| {
                half.bg(color).text_color(theme::on(color))
            })
            .child(if on { t!("Together") } else { t!("Alone") });
        let other = together.others.first().filter(|_| on);
        half.children(other.map(|other| together::face(other.badge(), 18.0)))
    };
    let halves = div()
        .h(px(32.0))
        .flex()
        .rounded_full()
        .bg(theme::panel())
        .when(together.only_in_main().is_some(), |halves| {
            halves.opacity(together::GRAY)
        })
        .children([half(false), half(true)]);
    let meaning = |playheads: Div, text: &'static str| {
        let words = div().w_full().debug_selector(|| text.to_owned());
        div()
            .flex_1()
            .min_w_0()
            .px(px(6.0))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(6.0))
            .text_center()
            .child(playheads)
            .child(words.child(text))
    };
    let two = two(together);
    let alone = meaning(
        playheads(&two, [0.25, 0.78], theme::text()),
        t!("Listen on your own. The others keep playing together."),
    );
    let in_step = meaning(
        playheads(&two, [0.56, 0.56], theme::accent()),
        t!("Anyone can play, stop, jump or set the cycle for everyone."),
    );
    let rule = div().w(px(1.0)).bg(theme::divider());
    div()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .px(px(13.0))
        .pt(px(12.0))
        .pb(px(14.0))
        .child(halves)
        .child(div().flex().child(alone).child(rule).child(in_step))
}

fn two_facts(together: &Together) -> Div {
    let fact = |picture: Div, text: &'static str| {
        let place = div().flex_none().w(px(60.0)).flex().justify_center();
        div()
            .flex()
            .items_center()
            .gap(px(12.0))
            .child(place.child(picture))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .debug_selector(|| text.to_owned())
                    .child(text),
            )
    };
    let [me, other] = two(together).map(|person| together::face(person.badge(), 20.0));
    let arrow = drawing(18.0, paint_arrow).size(px(18.0));
    let joins = div()
        .flex()
        .items_center()
        .gap(px(1.0))
        .child(me)
        .child(arrow)
        .child(other);
    let clock = div().child(drawing(24.0, paint_clock).size(px(24.0)));
    div()
        .flex()
        .flex_col()
        .gap(px(14.0))
        .pl(px(12.0))
        .pr(px(24.0))
        .pt(px(12.0))
        .pb(px(16.0))
        .child(fact(
            joins,
            t!(
                "Choose Together. Others in Main join automatically unless they’re \
                playing or recording."
            ),
        ))
        .child(fact(
            clock,
            t!("Playback starts a moment later, so everyone starts at the same time."),
        ))
}

/// Me and somebody else, for the pictures. That is a gray face if nobody is there.
fn two(together: &Together) -> [PersonData; 2] {
    let nobody = || PersonData {
        name: String::new(),
        colour: theme::lit(),
        ..together.myself.clone()
    };
    let other = together.others.first().cloned();
    [together.myself.clone(), other.unwrap_or_else(nobody)]
}

/// Where the song is for each of them.
fn playheads(people: &[PersonData; 2], at: [f32; 2], color: Hsla) -> Div {
    let rows = people.iter().zip(at).map(|(person, at)| {
        let ruler = drawing(80.0, move |to| paint_ruler(to, at, color));
        div()
            .flex()
            .items_center()
            .gap(px(4.0))
            .child(together::face(person.badge(), 18.0))
            .child(ruler.w(px(80.0)).h(px(14.0)))
    });
    div().flex().flex_col().gap(px(2.0)).children(rows)
}

fn paint_ruler(to: &mut Drawing, at: f32, color: Hsla) {
    to.block([0.0, 0.0, 80.0, 14.0], 3.0, theme::lcd());
    for tick in 0..12_u8 {
        let height = if tick % 2 == 0 { 5.0 } else { 3.0 };
        let x = 6.0 + 6.0 * f32::from(tick);
        to.block([x, 2.0, 1.0, height], 0.0, theme::lit());
    }
    to.block([3.0, 9.0, 74.0, 1.0], 0.0, theme::lit());
    let x = (80.0 * at).round();
    to.block([x, -1.0, 1.0, 16.0], 0.0, color);
    to.block([x - 2.0, -1.0, 5.0, 5.0], 1.5, color);
}

fn paint_arrow(to: &mut Drawing) {
    let mut arrow = PathBuilder::stroke(px(2.0));
    arrow.move_to(to.at(2.0, 9.0));
    arrow.line_to(to.at(15.5, 9.0));
    arrow.move_to(to.at(11.0, 4.5));
    arrow.line_to(to.at(15.5, 9.0));
    arrow.line_to(to.at(11.0, 13.5));
    to.path(arrow, theme::accent());
}

/// Half of the way round, as for a job that is half done.
fn paint_clock(to: &mut Drawing) {
    let (top, bottom) = (to.at(12.0, 2.0), to.at(12.0, 22.0));
    let radius = point(px(10.0), px(10.0));
    for (from, end, color) in [(bottom, top, theme::lit()), (top, bottom, theme::accent())] {
        let mut half = PathBuilder::stroke(px(2.5));
        half.move_to(from);
        half.arc_to(radius, px(0.0), false, true, end);
        to.path(half, color);
    }
    let mut hands = PathBuilder::stroke(px(2.0));
    hands.move_to(to.at(12.0, 7.0));
    hands.line_to(to.at(12.0, 12.5));
    hands.line_to(to.at(15.5, 14.5));
    to.path(hands, theme::text());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::presenters::together::Me;

    #[test]
    fn space_plays_or_stops_for_those_who_play_together() {
        for (others, together, is_playing, does) in [
            (&["Anna"][..], 1, false, "to play for both of you."),
            (&["Anna", "Mei"], 1, true, "to stop for both of you."),
            (&["Anna", "Mei"], 2, false, "to play for everyone."),
            (&["Anna", "Mei", "Ben"], 3, true, "to stop for everyone."),
        ] {
            let mut together = Together::pretend(Me::Here, others, together);
            together.is_playing = is_playing;
            assert_eq!(space_does(&together), does);
        }
    }
}
