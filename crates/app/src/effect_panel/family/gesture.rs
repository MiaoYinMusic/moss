//! What a hand does in a picture without turning a number of the device: it draws steps, moves a
//! zone, picks voices. There is one hand, so a panel has one gesture at a time.

use super::super::{Panel, Pos};
use crate::widgets;
use gpui::{App, Context, IntoElement, Modifiers, MouseDownEvent, canvas, prelude::*};

/// Where the hand is, in the points of the panel, as the frames of a `Layout` are.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::effect_panel) struct Hand {
    pub from: Pos,
    /// Where it was the last time. A quick hand leaves out what lies between.
    pub before: Pos,
    pub now: Pos,
    /// Those of the press. A key that goes down or up later changes nothing.
    pub modifiers: Modifiers,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::effect_panel) enum Phase {
    /// The press itself, where `before` and `now` are the same, and each movement after it.
    Moves,
    /// What it has done goes into the song, as one step.
    Ends,
    /// As if there had been no press.
    IsGivenUp,
}

type HasThing = dyn Fn(&Panel, &App) -> bool;
type Follow = dyn FnMut(&mut Panel, Hand, Phase, &mut Context<Panel>);

pub(in crate::effect_panel) struct Gesture {
    hand: Hand,
    has_thing: Box<HasThing>,
    follow: Box<Follow>,
}

impl Panel {
    /// Begins a gesture. `thing` gives what the hand holds, as the song has it, such as a zone:
    /// if it is not there any more or is another one, because a friend or Undo has changed it, the
    /// gesture is given up. Nothing begins without it. `follow` hears of the press, of each
    /// movement and once of the end, whatever ends it: the hand, Escape, another page or another
    /// app, a window or a song that closes.
    #[cfg_attr(all(not(test), feature = "capture"), expect(dead_code))]
    pub(in crate::effect_panel) fn take_hold<T: PartialEq + 'static>(
        &mut self,
        press: &MouseDownEvent,
        thing: impl Fn(&Self, &App) -> Option<T> + 'static,
        mut follow: impl FnMut(&mut Self, Hand, Phase, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        self.end_gesture(true, cx);
        let Some(held) = thing(self, cx) else {
            return;
        };
        let at = self.parameters.read(cx).inside(press.position);
        let hand = Hand {
            from: at,
            before: at,
            now: at,
            modifiers: press.modifiers,
        };
        follow(self, hand, Phase::Moves, cx);
        self.gesture = Some(Gesture {
            hand,
            has_thing: Box::new(move |panel, cx| thing(panel, cx).as_ref() == Some(&held)),
            follow: Box::new(follow),
        });
        self.follow_family(cx);
        cx.notify();
    }

    fn move_hand(&mut self, to: Pos, cx: &mut Context<Self>) {
        let Some(mut gesture) = self.gesture.take() else {
            return;
        };
        if to != gesture.hand.now {
            gesture.hand.before = std::mem::replace(&mut gesture.hand.now, to);
            (gesture.follow)(self, gesture.hand, Phase::Moves, cx);
        }
        self.gesture = Some(gesture);
    }

    /// Returns false if there is none.
    pub(in crate::effect_panel) fn end_gesture(
        &mut self,
        keep: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(mut gesture) = self.gesture.take() else {
            return false;
        };
        let phase = if keep { Phase::Ends } else { Phase::IsGivenUp };
        (gesture.follow)(self, gesture.hand, phase, cx);
        self.follow_family(cx);
        cx.notify();
        true
    }

    /// The song can have changed.
    pub(in crate::effect_panel) fn check_gesture(&mut self, cx: &mut Context<Self>) {
        let is_over = |gesture: &Gesture| !(gesture.has_thing)(self, cx);
        if self.gesture.as_ref().is_some_and(is_over) {
            self.end_gesture(false, cx);
        }
    }

    /// Follows the hand also outside of the window. It always listens, because a tap can end before
    /// the next picture.
    pub(in crate::effect_panel) fn hand_tracker(
        &self,
        cx: &Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        self.family.as_ref()?;
        let panel = cx.weak_entity();
        let follow = canvas(
            |_, _, _| (),
            move |_, (), w, _| {
                let follow = move |at: Option<Pos>, is_over: bool, cx: &mut App| {
                    let _ = panel.update(cx, |panel, cx| {
                        if let Some(at) = at {
                            let at = panel.parameters.read(cx).inside(at);
                            panel.move_hand(at, cx);
                        }
                        if is_over {
                            panel.end_gesture(true, cx);
                        }
                    });
                };
                let release = follow.clone();
                widgets::follow_hand(
                    w,
                    move |event, _, cx| follow(event.map(|it| it.position), event.is_none(), cx),
                    // It can be further than the last movement.
                    move |event, _, cx| release(Some(event.position), true, cx),
                );
            },
        );
        Some(follow.absolute())
    }
}
