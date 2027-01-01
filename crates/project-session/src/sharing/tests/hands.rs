//! Somebody holds a number of a device, and the others see whose hand it is.
//!
//! Nobody says that a hand is gone. So each test holds something, then takes away what kept it.

use moss_sharing::Server;
use moss_sharing::test_relay::{Relay, available};

use super::alternatives::{agree, invite, together};
use super::*;
use crate::{Effect, Hand};

const THRESHOLD: u32 = 0;
const RATIO: u32 = 1;

/// Ben has a compressor in the song, and everybody has it.
fn compressor(a: &mut Rig, b: &mut Rig, voice: moss_project_model::TrackId) -> Hand {
    let device = b.insert_effect(voice, Effect::Compressor, None).unwrap();
    agree([a, b]);
    Hand {
        device,
        numbers: [Some(THRESHOLD), None],
    }
}

/// What the others hold, as it is seen here.
fn seen(rig: &Session) -> Vec<(Hand, String)> {
    let hands = rig.hands();
    hands.map(|(hand, name)| (hand, name.to_owned())).collect()
}

fn of_ben(hand: Hand) -> Vec<(Hand, String)> {
    vec![(hand, "Ben".to_owned())]
}

fn nothing() -> Vec<(Hand, String)> {
    Vec::new()
}

/// Ben holds it, and Anna sees that.
fn holds(a: &mut Rig, b: &mut Rig, hand: Hand) {
    until([a, b], "Anna sees the hand", |[a, b]| {
        b.show_hand(hand);
        seen(a) == of_ben(hand)
    });
}

/// It stays as long as Ben holds it, also over a move, and nothing of it is in the song.
#[test]
fn a_hand_is_seen_until_it_lets_go() {
    let (mut a, mut b, voice) = together();
    let hand = compressor(&mut a, &mut b, voice);
    let steps = a.history().len();
    holds(&mut a, &mut b, hand);

    // A busy computer can take longer for a look than a hand is told.
    let mut time = Instant::now() + Duration::from_secs(1);
    let mut passes = |b: &mut Rig| {
        time += Duration::from_millis(50);
        b.set_time_of_hands(time);
    };
    let mut looks = 0;
    until([&mut a, &mut b], "a long pull", |[a, b]| {
        passes(b);
        b.show_hand(hand);
        let to = -10.0 - f64::from(looks) / 20.0;
        b.turn_by_hand(hand.device, &[(THRESHOLD as u16, to)], false)
            .unwrap();
        assert_eq!(seen(a), of_ben(hand), "it does not go and come");
        looks += 1;
        looks > 30
    });
    assert_eq!(seen(&b), nothing(), "one does not see one's own");
    let me = |rig: &Rig| rig.people()[0].hand;
    assert_eq!((me(&a), me(&b)), (None, Some(hand)));
    assert_eq!(b.sharing().unsent, 0);
    assert_eq!(a.history().len(), steps);

    // A point of a picture instead of the knob: at no time both.
    let point = Hand {
        numbers: [Some(THRESHOLD), Some(RATIO)],
        ..hand
    };
    until([&mut a, &mut b], "Anna sees the other one", |[a, b]| {
        passes(b);
        b.show_hand(point);
        let now = seen(a);
        assert!(now == of_ben(hand) || now == of_ben(point));
        now == of_ben(point)
    });

    // Then the finger goes up, and what it has turned is one step.
    let to = [(THRESHOLD as u16, -30.0)];
    b.turn_by_hand(hand.device, &to, true).unwrap();
    until([&mut a, &mut b], "Ben has let go", |[a, b]| {
        passes(b);
        seen(a).is_empty()
    });
    agree([&mut a, &mut b]);
    assert_eq!(a.history().len(), steps + 1);
}

/// A click of the wheel is over before the next message goes out.
#[test]
fn a_quick_turn_is_seen_long_enough_to_read_the_name() {
    let (mut a, mut b, voice) = together();
    let hand = compressor(&mut a, &mut b, voice);
    // His time stands still until she has seen it, however long that takes here.
    let now = Instant::now() + Duration::from_secs(1);
    b.set_time_of_hands(now);
    b.show_hand(hand);
    until([&mut a, &mut b], "Anna sees the turn", |[a, _]| {
        seen(a) == of_ben(hand)
    });
    let told = |b: &Rig| b.people()[0].hand;
    b.set_time_of_hands(now + Duration::from_millis(400));
    assert_eq!(told(&b), Some(hand));
    b.set_time_of_hands(now + Duration::from_millis(500));
    assert_eq!(told(&b), None);
    until([&mut a, &mut b], "it is over", |[a, _]| seen(a).is_empty());
}

/// A hand in “Slow” says nothing about the same device in Main, and stays where it was.
#[test]
fn a_hand_is_seen_only_in_the_same_alternative() {
    let (mut a, mut b, voice) = together();
    let hand = compressor(&mut a, &mut b, voice);
    let slow = b.new_alternative("Slow").unwrap();
    b.open_alternative(slow).unwrap();
    agree([&mut a, &mut b]);
    let ben = |a: &Rig| a.people()[1].clone();
    until(
        [&mut a, &mut b],
        "Anna knows where he holds it",
        |[a, b]| {
            b.show_hand(hand);
            assert_eq!(seen(a), nothing());
            ben(a).alternative == Some(slow) && ben(a).hand == Some(hand)
        },
    );
    a.open_alternative(slow).unwrap();
    holds(&mut a, &mut b, hand);

    // He goes to Main in the middle of it, and Anna is there before the half second is over.
    b.show_hand(hand);
    b.open_alternative(ChangeId::MAIN).unwrap();
    a.open_alternative(ChangeId::MAIN).unwrap();
    until([&mut a, &mut b], "both are in Main", |[a, _]| {
        let is_here = ben(a).alternative == Some(ChangeId::MAIN);
        assert!(!is_here || seen(a).is_empty());
        is_here
    });
}

/// Of two hands on one number everybody sees the same one, however often both move.
#[test]
fn two_hands_on_one_number_have_one_name() {
    let (mut a, mut b, voice) = together();
    let hand = compressor(&mut a, &mut b, voice);
    let mut c = Rig::without_project("Cleo");
    c.join(&invite(&a));
    let mut d = Rig::without_project("Dan");
    d.join(&invite(&a));
    agree([&mut a, &mut b, &mut c, &mut d]);
    let first = |rig: &Rig| seen(rig).first().map(|(_, name)| name.clone());
    until(
        [&mut a, &mut b, &mut c, &mut d],
        "everybody sees both",
        |[a, b, c, d]| {
            b.show_hand(hand);
            c.show_hand(hand);
            [&**a, &**d].iter().all(|rig| seen(rig).len() == 2)
        },
    );
    let name = first(&a).unwrap();
    let start = Instant::now();
    until(
        [&mut a, &mut b, &mut c, &mut d],
        "a second of both",
        |[a, b, c, d]| {
            // Now the one comes later, now the other.
            let is_even = (start.elapsed().as_millis() / 100).is_multiple_of(2);
            let [one, other] = if is_even { [b, c] } else { [c, b] };
            one.show_hand(hand);
            other.show_hand(Hand {
                numbers: [
                    Some(THRESHOLD),
                    Some(start.elapsed().as_millis() as u32 / 60),
                ],
                ..hand
            });
            for rig in [&**a, &**d] {
                assert_eq!(first(rig).as_ref(), Some(&name));
            }
            start.elapsed() > Duration::from_secs(1)
        },
    );
}

/// He closes the song while he holds something.
#[test]
fn a_hand_goes_with_the_song() {
    let (mut a, mut b, voice) = together();
    let hand = compressor(&mut a, &mut b, voice);
    holds(&mut a, &mut b, hand);
    b.close();
    a.until("Ben is gone", |a| !a.people()[1].is_online);
    assert_eq!(seen(&a), nothing());
    assert_eq!(a.people()[1].hand, None);
    b.open();
    until([&mut a, &mut b], "Ben is back", |[a, _]| {
        assert_eq!(seen(a), nothing(), "and holds nothing");
        a.people()[1].is_online
    });
}

/// Anna, Ben and a server, with a line of his own to it.
fn with_a_line_for_ben() -> Option<(Rig, Rig, Hand, [Relay; 2], Server)> {
    if !available() {
        return None;
    }
    let (mut a, server, line_of_anna) = on_server();
    let voice = (a.edit(|e| e.add_track(TrackKind::Audio, "Voice", None))).unwrap();
    let line = Relay::start(server.address(), false);
    let mut b = Rig::without_project("Ben");
    b.profile.set_tls_options(line.options());
    b.join(&invite(&a));
    agree([&mut a, &mut b]);
    let hand = compressor(&mut a, &mut b, voice);
    Some((a, b, hand, [line_of_anna, line], server))
}

/// He turns on without a line, and lets go before it is back.
#[test]
fn a_hand_goes_with_the_line_and_does_not_come_back_with_it() {
    let Some((mut a, mut b, hand, [_other, line], _server)) = with_a_line_for_ben() else {
        return;
    };
    holds(&mut a, &mut b, hand);
    line.cut(true);
    until([&mut a, &mut b], "Ben has lost the line", |[a, b]| {
        b.show_hand(hand);
        !a.people()[1].is_online
    });
    assert_eq!(seen(&a), nothing());
    let is_connected = |rig: &Rig| rig.sharing().status == SharingStatus::Connected;
    until([&mut a, &mut b], "Ben knows it too", |[_, b]| {
        b.show_hand(hand);
        !is_connected(b)
    });
    let released = Instant::now();
    until([&mut a, &mut b], "he has let go", |_| {
        released.elapsed() > Duration::from_secs(1)
    });
    line.cut(false);
    until([&mut a, &mut b], "Ben is back", |[a, b]| {
        assert_eq!(seen(a), nothing());
        is_connected(b) && a.people()[1].is_online
    });

    // With a hand that stays on it, it is seen again.
    line.cut(true);
    until([&mut a, &mut b], "the line is gone again", |[a, b]| {
        b.show_hand(hand);
        !a.people()[1].is_online
    });
    line.cut(false);
    holds(&mut a, &mut b, hand);
}

/// His computer sleeps with a hand on the mouse: it says nothing any more, not even goodbye.
#[test]
fn a_hand_goes_when_a_computer_falls_silent() {
    let Some((mut a, mut b, hand, [_other, line], _server)) = with_a_line_for_ben() else {
        return;
    };
    holds(&mut a, &mut b, hand);
    line.let_up(0);
    let start = Instant::now();
    // Only she goes on.
    a.until("the server misses him", |a| seen(a).is_empty());
    assert!(start.elapsed() < Duration::from_secs(20));
    assert!(!a.people()[1].is_online);
}
