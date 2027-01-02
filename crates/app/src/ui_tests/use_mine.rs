//! The button that brings back a value that somebody else has replaced.

use moss_project_model::{ChangeId, UndoScope};
use moss_project_session::Offer;

use super::together::{until, with_anna};
use super::*;

const MINE: f64 = -9.0;
const HERS: f64 = 3.0;

/// The track of Anna, whose fader Ben moves first and Anna a moment later. Neither has seen what
/// the other one does.
fn cross(anna: &mut support::Rig, ben: &mut Rig) -> TrackId {
    let track = anna.project().tracks_in_order()[0].id;
    ben.document.update(ben.cx, |w, cx| {
        w.edit(cx, |e| e.set_volume(track, MINE)).unwrap();
    });
    anna.edit(|e| {
        // The clocks of both differ a little, and hers has to be the later edit.
        e.set_clock_correction(60_000);
        e.set_volume(track, HERS)
    })
    .unwrap();
    track
}

fn banner(ben: &Rig) -> Option<String> {
    let banner = |w: &Workspace| Some(w.notices.banner()?.text.to_string());
    ben.document.read_with(ben.cx, |w, _| banner(w))
}

fn is_told(ben: &Rig) -> bool {
    banner(ben).is_some_and(|text| text.contains("Yours was replaced"))
}

fn volumes(anna: &support::Rig, ben: &Rig, track: TrackId) -> [f64; 2] {
    let of = |project: &Project| project.track(track).unwrap().volume_db;
    let bens = ben
        .document
        .read_with(ben.cx, |w, _| of(w.session().project()));
    [of(anna.project()), bens]
}

#[gpui::test]
fn use_mine_brings_back_a_volume_for_everybody(cx: &mut TestAppContext) {
    let (mut anna, mut ben) = with_anna(cx);
    let track = cross(&mut anna, &mut ben);
    until(&mut anna, &mut ben, "Ben is told", |_, ben| is_told(ben));
    assert_eq!(volumes(&anna, &ben, track), [HERS; 2]);

    ben.click_and_draw("use-mine");
    assert_eq!(banner(&ben), None);
    until(&mut anna, &mut ben, "both have his", |anna, ben| {
        volumes(anna, ben, track) == [MINE; 2]
    });
    // The list of all messages is there for later, and has nothing left to do.
    ben.click_and_draw("side-messages");
    assert!(ben.is_shown("messages") && !ben.is_shown("message-use-mine"));

    // After an undo, there is.
    ben.document.update(ben.cx, |w, cx| {
        w.with_session(cx, |session| drop(session.undo(UndoScope::Everything)));
    });
    ben.frames();
    ben.click_and_draw("message-use-mine");
    assert_eq!(volumes(&anna, &ben, track)[1], MINE);
}

/// The button would replace something that the message does not name.
#[gpui::test]
fn the_button_goes_away_when_the_value_changes_again(cx: &mut TestAppContext) {
    let (mut anna, mut ben) = with_anna(cx);
    let track = cross(&mut anna, &mut ben);
    until(&mut anna, &mut ben, "Ben is told", |_, ben| is_told(ben));
    assert!(ben.is_shown("use-mine"));
    // Without having seen his, she would replace it once more, and he would get a new button.
    until(&mut anna, &mut ben, "Anna has his", |anna, _| {
        let volumes = anna.history().into_iter();
        volumes.filter(|it| it.label == "Change Volume").count() == 2
    });
    anna.edit(|e| e.set_volume(track, 1.0)).unwrap();
    until(&mut anna, &mut ben, "the next one", |anna, ben| {
        volumes(anna, ben, track) == [1.0; 2]
    });
    assert!(is_told(&ben) && !ben.is_shown("use-mine"));
}

/// An edit would go into the one that is open.
#[gpui::test]
fn a_message_about_a_closed_alternative_has_no_button(cx: &mut TestAppContext) {
    let (mut anna, mut ben) = with_anna(cx);
    let slow = anna.new_alternative("Slow").unwrap();
    anna.open_alternative(ChangeId::MAIN).unwrap();
    let count = |ben: &Rig| {
        let count = |w: &Workspace| w.session().alternatives().len();
        ben.document.read_with(ben.cx, |w, _| count(w))
    };
    until(&mut anna, &mut ben, "it is there", |_, ben| count(ben) == 2);
    cross(&mut anna, &mut ben);
    ben.document.update(ben.cx, |w, cx| {
        w.with_session(cx, |session| session.open_alternative(slow).unwrap());
    });
    until(&mut anna, &mut ben, "Ben is told", |_, ben| is_told(ben));
    assert!(banner(&ben).unwrap().starts_with("In Main: "));
    let offers = |w: &Workspace| -> Vec<Offer> {
        let all = w.notices.newest_first();
        all.filter_map(|notice| notice.offer.clone()).collect()
    };
    assert_eq!(ben.document.read_with(ben.cx, |w, _| offers(w)), []);
}
