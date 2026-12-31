//! Alone and Together in the control bar, and what hangs below them.
//! `presenters/together.rs` has the words.

use gpui::{Hsla, Rgba};
use moss_project_model::ChangeId;

use super::*;
use crate::presenters::together::GRAY;
use crate::project_window::layout::SavedWindow;
use crate::project_window::together_popup::TogetherPopup;
use crate::widgets::theme;

/// It is there as soon as the project is shared, without opening a panel.
pub(super) fn share(rig: &mut Rig) {
    for id in ["play-alone", "play-together", "play-together-help"] {
        assert!(!rig.is_shown(id));
    }
    let path = rig.parts.folder().join("Song.moss");
    rig.document.clone().update(rig.cx, |w, cx| {
        w.with_session(cx, |session| {
            session.save_as(&path).unwrap();
            session.share().unwrap();
        });
    });
    rig.tick();
}

fn choose(rig: &mut Rig, half: &'static str) {
    rig.click_widget(half);
    rig.tick();
}

#[gpui::test]
fn a_click_on_what_is_lit_changes_nothing(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    share(&mut rig);
    let state = |rig: &Rig| (rig.cx).read(|cx| rig.document.read(cx).session().follow_state());
    for (half, on) in [
        ("play-alone", false),
        ("play-together", true),
        ("play-together", true),
        ("play-alone", false),
        ("play-alone", false),
        ("play-together", true),
    ] {
        choose(&mut rig, half);
        assert_eq!(state(&rig).is_following, on, "{half}");
    }

    // During a recording, it shows what comes afterwards.
    let _microphone = rig.document.update(rig.cx, |w, cx| {
        w.select_track(TrackId::from_raw(2), cx);
        w.session_mut().use_offline_input(1)
    });
    rig.press("r", false);
    rig.tick();
    assert!(rig.transport().recording);
    assert!(state(&rig).comes_back && !state(&rig).is_following);
    for (half, on) in [
        ("play-together", true),
        ("play-alone", false),
        ("play-alone", false),
        ("play-together", true),
    ] {
        choose(&mut rig, half);
        assert_eq!(state(&rig).comes_back, on, "{half}");
        assert!(rig.transport().recording);
    }
    (rig.document).update(rig.cx, |w, _| w.session_mut().cancel_recording());
    rig.tick();
    assert!(state(&rig).is_following);
}

/// Moving there and clicking takes less time than a tooltip waits.
#[gpui::test]
fn after_a_quick_click_the_tooltip_says_what_is_so(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    share(&mut rig);
    let half = rig.center("play-together");
    (rig.cx).simulate_mouse_move(half, None, Modifiers::default());
    choose(&mut rig, "play-together");
    rig.cx.executor().advance_clock(Duration::from_secs(1));
    rig.frames();
    assert!(rig.is_shown("Nobody else is here right now."));
    assert!(!rig.is_shown("Wait for the others"));
}

/// They are at the end of the half Together, and go only together with the question mark.
pub(super) fn faces_fit(rig: &mut Rig) {
    let half = rig.cx.debug_bounds("play-together").unwrap();
    let faces = rig.cx.debug_bounds("together-faces");
    let has_help = rig.cx.debug_bounds("play-together-help").is_some();
    assert_eq!(faces.is_some(), has_help);
    if let Some(faces) = faces {
        let more = rig.cx.debug_bounds("together-more");
        for it in [faces].into_iter().chain(more) {
            let is_inside = it.left() >= half.left() && it.right() <= half.right();
            assert!(is_inside, "{it:?} in {half:?}");
        }
    }
}

/// Whoever switches it on or off, the halves stay under the pointer.
#[gpui::test]
fn who_plays_together_moves_nothing(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    share(&mut rig);
    let me = [
        Me::Alone,
        Me::Here,
        Me::Recording { comes_back: true },
        Me::Recording { comes_back: false },
        Me::PlaysOn,
    ];
    let names = ["Anna", "Mei", "Ben", "Cleo", "Dora"];
    for width in [1120., 1300., 1440.] {
        rig.cx.simulate_resize(size(px(width), WINDOW.height));
        for job in [None, Some(JobKind::Bouncing)] {
            for online in 0..=names.len() {
                pretend(&mut rig, &names[..online], job, false);
                let places = |rig: &mut Rig| {
                    let ids = ["autopunch", "play-alone", "play-together", "show-share"];
                    ids.map(|id| rig.cx.debug_bounds(id).unwrap())
                };
                let before = places(&mut rig);
                for me in me {
                    for (together, is_in_main) in (0..=online).flat_map(|n| [(n, true), (n, false)])
                    {
                        rig.shell.update(rig.cx, |shell, cx| {
                            let all = Together::pretend(me, &names[..online], together);
                            shell.people.pretend(match is_in_main {
                                true => all,
                                false => all.pretend_in("Slow, for the Radio"),
                            });
                            cx.notify();
                        });
                        rig.frames();
                        assert_eq!(places(&mut rig), before, "{me:?} {together} of {online}");
                        faces_fit(&mut rig);
                    }
                }
            }
        }
    }
}

/// Also where the sign of an agent is all that there is room for on the button.
#[gpui::test]
fn the_share_button_always_opens_the_dialog(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    share(&mut rig);
    rig.cx.simulate_resize(size(px(1120.), WINDOW.height));
    let shell = rig.shell.clone();
    shell.update(rig.cx, |shell, _| shell.people.pretend_agent());
    pretend(&mut rig, &["Anna", "Mei", "Ben"], None, false);
    assert!(!rig.is_shown("share-close"));
    rig.click_widget("agents-sign");
    rig.frames();
    assert!(rig.is_shown("share-close"));
}

// ---- with Anna --------------------------------------------------------------

/// Anna has shared a project on this Mac, and Ben has a copy of it.
fn anna_and_ben() -> [support::Rig; 2] {
    let mut anna = support::Rig::new("Anna");
    anna.edit(|e| e.add_track(TrackKind::Audio, "Voice", None))
        .unwrap();
    anna.share().unwrap();
    anna.until("the invitation", |s| s.sharing().unsent == 0);
    let mut ben = support::Rig::without_project("Ben");
    ben.join(&anna.sharing().invite.clone().unwrap());
    ben.close();
    [anna, ben]
}

/// The window of Ben, with Anna there.
pub(super) fn with_anna(cx: &mut TestAppContext) -> (support::Rig, Rig<'_>) {
    let [mut anna, ben] = anna_and_ben();
    let mut rig = Rig::open(ben, cx);
    until(
        &mut anna,
        &mut rig,
        "both are there, and her track",
        |_, ben| {
            ben.session(|s| {
                let online = s.people().iter().filter(|p| p.is_online).count();
                online == 2 && !s.project().tracks_in_order().is_empty()
            })
        },
    );
    (anna, rig)
}

pub(super) fn until(
    anna: &mut support::Rig,
    ben: &mut Rig,
    what: &str,
    done: impl Fn(&support::Rig, &mut Rig) -> bool,
) {
    for () in support::attempts() {
        anna.tick();
        ben.tick();
        if done(anna, ben) {
            return ben.frames();
        }
        std::thread::sleep(support::TICK);
    }
    panic!("waited for too long: {what}");
}

impl Rig<'_> {
    fn session<R>(&self, read: impl FnOnce(&Session) -> R) -> R {
        self.cx.read(|cx| read(self.document.read(cx).session()))
    }

    fn is_in(&self) -> bool {
        self.session(|s| s.follow_state().is_following)
    }
}

/// Also if she has pressed it before.
fn anna_brings_him_in(anna: &mut support::Rig, ben: &mut Rig) {
    anna.follow(false);
    anna.follow(true);
    until(anna, ben, "Ben is in", |_, ben| ben.is_in());
}

#[gpui::test]
fn together_can_be_turned_on_when_everyone_else_is_outside_main(cx: &mut TestAppContext) {
    let (mut anna, mut ben) = with_anna(cx);
    let tip = |rig: &mut Rig| rig.shell(|shell| shell.people.together().unwrap().tip(true));
    assert_eq!(tip(&mut ben), "Bring the others in");

    let slow = anna.new_alternative("Slow").unwrap();
    until(&mut anna, &mut ben, "Anna is in Slow", |_, ben| {
        ben.session(|session| {
            session.people().iter().any(|person| {
                person.name == "Anna" && person.is_online && person.alternative == Some(slow)
            })
        })
    });
    let nobody = "Nobody else is in Main right now.";
    let half = ben.center("play-together");
    ben.cx.simulate_mouse_move(half, None, Modifiers::default());
    ben.cx.run_until_parked();
    ben.cx.executor().advance_clock(Duration::from_secs(1));
    ben.frames();
    assert!(ben.is_shown(nobody));
    choose(&mut ben, "play-together");
    assert!(ben.is_in());
    assert_eq!(tip(&mut ben), nobody);
}

#[gpui::test]
fn the_people_panel_has_the_same_choice(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    rig.click_and_draw("side-people");
    assert!(
        !rig.is_shown("people-together"),
        "there is nobody to play with"
    );
    share(&mut rig);
    rig.frames();
    for (half, on) in [
        ("people-alone", false),
        ("people-together", true),
        ("people-together", true),
        ("people-alone", false),
    ] {
        choose(&mut rig, half);
        assert_eq!(rig.is_in(), on, "{half}");
    }
}

// ---- the help ---------------------------------------------------------------

const HELP: &str = "about-together";

fn open_help(rig: &mut Rig) {
    rig.click_and_draw("play-together-help");
    assert!(rig.is_shown(HELP));
}

#[gpui::test]
fn the_help_closes_in_each_way(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    share(&mut rig);
    assert!(!rig.is_shown(HELP));
    open_help(&mut rig);
    rig.click_and_draw("play-together-help");
    assert!(!rig.is_shown(HELP), "the question mark again");

    open_help(&mut rig);
    let before = rig.cycle();
    let beside = rig.center("cycle");
    rig.click(beside);
    rig.frames();
    assert!(!rig.is_shown(HELP), "a press beside it");
    assert_eq!(rig.cycle(), before, "which does nothing else");

    open_help(&mut rig);
    rig.press("escape", false);
    rig.frames();
    assert!(!rig.is_shown(HELP), "Escape");

    // What wants an answer, or has come from the menu bar.
    open_help(&mut rig);
    rig.cx.dispatch_action(crate::commands::Share);
    rig.frames();
    assert!(rig.is_shown("share-close") && !rig.is_shown(HELP));
    rig.click_and_draw("share-close");

    open_help(&mut rig);
    (rig.document.clone()).update(rig.cx, |w, cx| {
        w.with_session(cx, |session| session.stop_sharing().unwrap());
    });
    rig.tick();
    rig.frames();
    assert!(!rig.is_shown("play-together-help") && !rig.is_shown(HELP));
}

#[gpui::test]
fn the_help_leaves_the_keys_alone_and_is_never_too_long(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    share(&mut rig);
    open_help(&mut rig);
    for plays in [true, false] {
        rig.press("space", false);
        rig.tick();
        rig.frames();
        assert_eq!(rig.is_playing(), plays);
        assert!(rig.is_shown(HELP));
    }
    for (width, height) in [(1120., 620.), (1440., 860.)] {
        rig.cx.simulate_resize(size(px(width), px(height)));
        rig.frames();
        let help = rig.cx.debug_bounds(HELP).unwrap();
        let mark = rig.cx.debug_bounds("play-together-help").unwrap();
        assert!(
            help.right() <= px(width) && help.bottom() <= px(height),
            "{help:?}"
        );
        assert!(help.top() >= mark.bottom());
        assert!((help.left()..help.right()).contains(&mark.center().x));
        let [alone, together] = [
            "Listen on your own. The others keep playing together.",
            "Anyone can play, stop, jump or set the cycle for everyone.",
        ]
        .map(|text| rig.cx.debug_bounds(text).unwrap());
        assert!(help.left() < alone.left() && alone.right() < together.left());
        assert!(together.right() < help.right(), "{together:?} in {help:?}");
        let joins = "Choose Together. Others in Main join automatically unless they’re \
                     playing or recording.";
        let joins = rig.cx.debug_bounds(joins).unwrap();
        assert!(joins.bottom() <= help.bottom(), "{joins:?} in {help:?}");
    }

    // A long sentence takes another line, beside the faces.
    let names = ["Bartholomews Smith", "Anna", "Mei", "Cleo"];
    rig.shell.update(rig.cx, |shell, cx| {
        (shell.people).pretend(Together::pretend(Me::Alone, &names, 4));
        cx.notify();
    });
    rig.frames();
    let status = "Bartholomew… and 3 others play together without you.";
    let status = rig.cx.debug_bounds(status).unwrap();
    let help = rig.cx.debug_bounds(HELP).unwrap();
    assert_eq!(status.size.height, px(34.));
    assert!(
        status.right() < help.right() - px(80.),
        "{status:?} in {help:?}"
    );
}

#[gpui::test]
fn the_help_says_what_is_so_now(cx: &mut TestAppContext) {
    let (mut anna, mut ben) = with_anna(cx);
    anna_brings_him_in(&mut anna, &mut ben);
    open_help(&mut ben);
    assert!(ben.is_shown("You and Anna play together."));
    anna.follow(false);
    let status = "Nobody else plays together right now.";
    until(&mut anna, &mut ben, status, |_, ben| ben.is_shown(status));
    assert!(ben.is_shown(HELP));
}

// ---- the bubble -------------------------------------------------------------

const BUBBLE: &str = "brought-in";

#[gpui::test]
fn a_bubble_says_who_has_brought_me_in(cx: &mut TestAppContext) {
    let (mut anna, mut ben) = with_anna(cx);
    choose(&mut ben, "play-together");
    until(&mut anna, &mut ben, "Anna is in", |anna, _| {
        anna.follow_state().is_following
    });
    assert!(!ben.is_shown(BUBBLE), "it was my own click");

    // It hangs from the half Together, inside of the window.
    for width in [1120., 1440.] {
        ben.cx.simulate_resize(size(px(width), WINDOW.height));
        choose(&mut ben, "play-alone");
        anna_brings_him_in(&mut anna, &mut ben);
        let bubble = ben.cx.debug_bounds(BUBBLE).unwrap();
        let half = ben.cx.debug_bounds("play-together").unwrap();
        assert!((bubble.center().x - half.center().x).abs() <= px(1.));
        assert!(bubble.top() > half.bottom() && bubble.right() <= px(width));
    }

    // Space plays for both, and then nobody needs the bubble any more.
    ben.press("space", false);
    ben.frames();
    assert!(!ben.is_shown(BUBBLE));
    until(&mut anna, &mut ben, "both play", |anna, ben| {
        anna.transport().playing && ben.is_playing()
    });
    assert!(!ben.is_shown(BUBBLE));
}

#[gpui::test]
fn a_second_space_stops_a_play_the_room_has_not_answered(cx: &mut TestAppContext) {
    use gpui::{InputEvent, KeyUpEvent};

    let (mut anna, mut ben) = with_anna(cx);
    choose(&mut ben, "play-together");
    until(&mut anna, &mut ben, "Anna is in", |anna, _| {
        anna.follow_state().is_following
    });
    let leader = Some(ben.session(|session| session.editor().me()));
    assert_eq!(anna.follow_state().leader, None);
    assert_eq!(ben.session(|session| session.follow_state().leader), None);

    // Dispatch both keys before either session polls for room echoes or timeouts.
    ben.cx.update(|window, cx| {
        let space = crate::commands::pressed_keystroke("space");
        for _ in 0..2 {
            window.dispatch_keystroke(space.clone(), cx);
            window.dispatch_event(
                KeyUpEvent {
                    keystroke: space.clone(),
                }
                .to_platform_input(),
                cx,
            );
        }
    });

    until(
        &mut anna,
        &mut ben,
        "Ben has stopped the room",
        |anna, ben| {
            anna.follow_state().leader == leader
                && ben.session(|session| session.follow_state().leader) == leader
                && !anna.transport().playing
                && !ben.is_playing()
        },
    );
}

#[gpui::test]
fn the_bubble_goes_with_what_it_says(cx: &mut TestAppContext) {
    let (mut anna, mut ben) = with_anna(cx);
    for (what, stays_in) in [
        ("play", true),
        ("stop", true),
        ("play-alone", false),
        ("bubble-alone", false),
        ("close-bubble", true),
        ("play-together-help", true),
    ] {
        if ben.is_in() {
            choose(&mut ben, "play-alone");
        }
        anna_brings_him_in(&mut anna, &mut ben);
        assert!(ben.is_shown(BUBBLE), "before {what}");
        choose(&mut ben, what);
        ben.frames();
        assert!(!ben.is_shown(BUBBLE), "{what}");
        assert_eq!(ben.is_in(), stays_in, "{what}");
        if what == "play" {
            until(&mut anna, &mut ben, "both play", |anna, ben| {
                anna.transport().playing && ben.is_playing()
            });
            ben.click_widget("stop");
            until(&mut anna, &mut ben, "both rest", |anna, ben| {
                !anna.transport().playing && !ben.is_playing()
            });
        }
    }

    // The help says more, so no bubble comes while it is open.
    assert!(ben.is_shown(HELP));
    ben.press("escape", false);
    choose(&mut ben, "play-alone");
    ben.click_and_draw("play-together-help");
    anna_brings_him_in(&mut anna, &mut ben);
    assert!(ben.is_shown(HELP) && !ben.is_shown(BUBBLE));
    ben.press("escape", false);
    ben.frames();
    assert!(!ben.is_shown(BUBBLE), "it is not made up for");

    // Nobody is there any more.
    choose(&mut ben, "play-alone");
    anna_brings_him_in(&mut anna, &mut ben);
    assert!(ben.is_shown(BUBBLE));
    anna.follow(false);
    until(&mut anna, &mut ben, "it is gone", |_, ben| {
        !ben.is_shown(BUBBLE)
    });
    assert!(ben.is_in());
}

/// That is for oneself, so the press of Anna counts when it is over. If she plays already,
/// Space would take her away from where she is.
#[gpui::test]
fn the_bubble_comes_after_a_recording(cx: &mut TestAppContext) {
    for plays in [false, true] {
        let (mut anna, mut ben) = with_anna(cx);
        let document = ben.document.clone();
        let _microphone = document.update(ben.cx, |w, cx| {
            let voice = w.project().tracks_in_order()[0].id;
            w.select_track(voice, cx);
            w.session_mut().use_offline_input(1)
        });
        ben.press("r", false);
        ben.tick();
        assert!(ben.transport().recording);
        anna.follow(true);
        if plays {
            anna.play();
        }
        until(&mut anna, &mut ben, "her press is there", |_, ben| {
            let her = ben.session(|s| s.people()[1].clone());
            ben.session(|s| s.follow_state().comes_back) && her.is_playing == plays
        });
        assert!(!ben.is_shown(BUBBLE));
        ben.click_widget("stop");
        until(&mut anna, &mut ben, "it is over", |_, ben| ben.is_in());
        assert!(ben.is_shown("Anna turned on Play Together."));
        assert_eq!(ben.is_shown("to play for both of you."), !plays);
        assert_eq!(ben.is_shown("You join Anna at the next start."), plays);
        if plays {
            open_help(&mut ben);
            assert!(ben.is_shown("Anna is playing. You join at the next start."));
            anna.stop();
            let status = "You and Anna play together.";
            until(&mut anna, &mut ben, status, |_, ben| ben.is_shown(status));
        }
    }
}

/// Anna stands still, so what he plays after his recording is for himself.
#[gpui::test]
fn who_plays_on_after_a_recording_sees_that_he_is_alone(cx: &mut TestAppContext) {
    let (mut anna, mut ben) = with_anna(cx);
    anna_brings_him_in(&mut anna, &mut ben);
    let document = ben.document.clone();
    let _microphone = document.update(ben.cx, |w, cx| {
        let voice = w.project().tracks_in_order()[0].id;
        w.select_track(voice, cx);
        w.session_mut().use_offline_input(1)
    });
    for is_recording in [true, false] {
        ben.press("r", false);
        ben.tick();
        assert_eq!(ben.transport().recording, is_recording);
    }
    assert!(ben.is_playing() && !ben.is_in());
    open_help(&mut ben);
    assert!(ben.is_shown("You play on alone. You join at the next start."));
    ben.press("escape", false);
    // Together is lit, so he can choose the other half.
    choose(&mut ben, "play-alone");
    ben.click_widget("stop");
    until(&mut anna, &mut ben, "he stands", |_, ben| !ben.is_playing());
    assert!(!ben.is_in() && !anna.transport().playing);
}

#[gpui::test]
fn closing_during_a_recording_remembers_the_personal_cycle(cx: &mut TestAppContext) {
    let (mut anna, mut ben) = with_anna(cx);
    let own = Some((3 * BAR, 4 * BAR));
    let room = Some((BAR, 2 * BAR));
    ben.document.update(ben.cx, |w, cx| {
        let session = w.session_mut();
        let track = session
            .edit(|e| e.add_track(TrackKind::Instrument, "Keys", None))
            .unwrap();
        session
            .insert_plugin(track, support::instrument(), None)
            .unwrap();
        session.set_cycle(own, false);
        w.select_track(track, cx);
    });
    anna_brings_him_in(&mut anna, &mut ben);
    anna.set_cycle(room, true);
    anna.play();
    until(&mut anna, &mut ben, "Ben follows Anna's cycle", |_, ben| {
        ben.transport().playing && ben.transport().active_cycle() == room
    });
    ben.press("r", false);
    assert!(ben.transport().recording);
    assert_eq!(ben.transport().active_cycle(), room);

    ben.cx.update(|window, cx| {
        ben.shell.update(cx, |shell, cx| shell.put_away(window, cx));
    });
    ben.document.update(ben.cx, |w, _| w.close()).unwrap();
    let (session, _) = Session::open(&ben.parts.song(), ben.parts.setup()).unwrap();
    let saved = SavedWindow::read(session.window_state()).unwrap();
    assert_eq!((saved.cycle, saved.cycle_is_on), (own, false));
}

/// The list of the people comes first, and only then the history that has their names.
#[gpui::test]
fn the_bubble_names_who_is_new_in_the_project(cx: &mut TestAppContext) {
    let [mut anna, ben] = anna_and_ben();
    // With so many changes, the editor waits for more.
    for _ in 0..40 {
        anna.edit(|e| e.add_track(TrackKind::Audio, "Voice", None))
            .unwrap();
    }
    let mut cleo = support::Rig::without_project("Cleo");
    cleo.join(&anna.sharing().invite.clone().unwrap());
    let is_in = |rig: &support::Rig| rig.follow_state().is_following;
    cleo.until("Cleo is there", |s| {
        s.sharing().status == SharingStatus::Connected && s.sharing().unsent == 0
    });
    cleo.follow(true);
    support::until([&mut anna, &mut cleo], "Anna is in", |[anna, _]| {
        is_in(anna)
    });
    let mut ben = Rig::open(ben, cx);
    until(&mut anna, &mut ben, "the bubble", |_, ben| {
        ben.is_shown(BUBBLE)
    });
    assert!(ben.is_shown("Cleo turned on Play Together."));
}

/// The longest that `short` leaves, in the widest letters.
#[gpui::test]
fn a_long_name_leaves_room_for_the_words_of_the_bubble(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    share(&mut rig);
    for by in ["Al", "BeatsByMarc…", "WWWWWWWWWWW…"] {
        rig.shell.clone().update(rig.cx, |shell, cx| {
            shell.people.pretend(Together::pretend(Me::Here, &[by], 1));
            let by = by.to_owned();
            shell.together_popup = Some(TogetherPopup::BroughtIn { by, until: None });
            cx.notify();
        });
        rig.frames();
        let mut place = |id| rig.cx.debug_bounds(id).unwrap();
        let words = place("turned on Play Together.");
        let [bubble, close] = [BUBBLE, "close-bubble"].map(place);
        assert!(words.right() < close.left(), "{by}: {words:?}, {close:?}");
        assert_eq!(bubble.right() - close.right(), px(12.));
    }
}

/// It says less than the bubble, which begins just below the half.
#[gpui::test]
fn no_tooltip_lies_over_the_bubble(cx: &mut TestAppContext) {
    let (mut anna, mut ben) = with_anna(cx);
    let half = ben.center("play-together");
    (ben.cx).simulate_mouse_move(half, None, Modifiers::default());
    anna_brings_him_in(&mut anna, &mut ben);
    ben.cx.executor().advance_clock(Duration::from_secs(1));
    ben.frames();
    assert!(ben.is_shown(BUBBLE) && !ben.is_shown("You and Anna play together."));
    ben.click_and_draw("close-bubble");
    (ben.cx).simulate_mouse_move(half, None, Modifiers::default());
    ben.cx.executor().advance_clock(Duration::from_secs(1));
    ben.frames();
    assert!(ben.is_shown("You and Anna play together."));
}

/// Who has just shared a project often still has the dialog open.
#[gpui::test]
fn the_bubble_waits_behind_a_dialog_and_hides_no_other_words(cx: &mut TestAppContext) {
    let (mut anna, mut ben) = with_anna(cx);
    ben.click_and_draw("show-share");
    anna_brings_him_in(&mut anna, &mut ben);
    assert!(ben.is_shown("share-close") && !ben.is_shown(BUBBLE));
    ben.click_and_draw("share-close");
    assert!(ben.is_shown(BUBBLE));
    assert!(ben.is_shown("Anna turned on Play Together."));
    assert!(ben.is_shown("to play for both of you."));

    // They go up again when it is gone.
    let document = ben.document.clone();
    document.update(ben.cx, |w, cx| w.complain("Record something first.", cx));
    let shell = ben.shell.clone();
    shell.update(ben.cx, |shell, cx| {
        shell.people.pretend_work("Listening");
        cx.notify();
    });
    let tops = |ben: &mut Rig| {
        ben.frames();
        ["notice", "agent-working"].map(|id| ben.cx.debug_bounds(id).unwrap().top())
    };
    let below = tops(&mut ben);
    let bubble = ben.cx.debug_bounds(BUBBLE).unwrap();
    assert!(below.iter().all(|top| *top > bubble.bottom()));

    // It has had its time.
    shell.update(ben.cx, |shell, _| {
        let Some(TogetherPopup::BroughtIn { until, .. }) = &mut shell.together_popup else {
            panic!("the bubble is not there");
        };
        assert!(until.unwrap() > std::time::Instant::now() + Duration::from_secs(5));
        *until = Some(std::time::Instant::now());
    });
    ben.tick();
    let above = tops(&mut ben);
    assert!(!ben.is_shown(BUBBLE));
    assert!(above[0] < below[0] && above[1] < below[1]);
}

// ---- the light --------------------------------------------------------------

/// The light, Alone and Together, in the control bar and in the People panel.
const LIGHTS: [[&str; 3]; 2] = [
    ["play-light", "play-alone", "play-together"],
    ["people-light", "people-alone", "people-together"],
];

/// The window with both.
fn with_lights(cx: &mut TestAppContext) -> Rig<'_> {
    let mut rig = Rig::new(cx);
    share(&mut rig);
    rig.click_and_draw("side-people");
    rig.tick();
    rig.frames();
    rig
}

/// The left and the right side.
fn sides(rig: &mut Rig, id: &'static str) -> [f32; 2] {
    let bounds = rig.cx.debug_bounds(id);
    let bounds = bounds.unwrap_or_else(|| panic!("missing {id}"));
    [bounds.left(), bounds.right()].map(f32::from)
}

/// Draws the window as it is so many milliseconds later. Says how often it has asked for that.
fn later(rig: &mut Rig, millis: u64) -> usize {
    (rig.cx.executor()).advance_clock(Duration::from_millis(millis));
    let asked = (rig.cx).update(|window, cx| window.simulate_next_frame(cx));
    rig.cx.run_until_parked();
    asked
}

#[gpui::test]
fn the_light_slides_between_alone_and_together(cx: &mut TestAppContext) {
    let mut rig = with_lights(cx);
    for [light, alone, together] in LIGHTS {
        let [a, b] = [alone, together].map(|id| sides(&mut rig, id));
        // Both sides are as far on their way.
        let on_its_way = |part: f32| [0, 1].map(|side| a[side] + (b[side] - a[side]) * part);
        let is_near = |one: [f32; 2], other: [f32; 2]| {
            (one.iter().zip(other)).all(|(one, other)| (one - other).abs() <= 0.5)
        };
        assert_eq!(
            sides(&mut rig, light),
            a,
            "{light} is there when it appears"
        );
        choose(&mut rig, together);
        assert_eq!(sides(&mut rig, light), a, "{light} begins where it was");

        // Whatever the frame rate, this is the way of the spring in the design.
        let frames = [
            (17, 0.069),
            (16, 0.202),
            (17, 0.358),
            (50, 0.715),
            (100, 0.96),
        ];
        for (millis, part) in frames {
            later(&mut rig, millis);
            let now = sides(&mut rig, light);
            assert!(is_near(now, on_its_way(part)), "{light} {part}: {now:?}");
        }
        for _ in 0..20 {
            later(&mut rig, 16);
        }
        assert_eq!(sides(&mut rig, light), b, "{light} has arrived");

        // Turned round on its way back. No side makes a step that is larger than all others.
        choose(&mut rig, alone);
        let mut last = b;
        let mut steps = |rig: &mut Rig, count: usize, millis: u64| {
            for _ in 0..count {
                later(rig, millis);
                let now = sides(rig, light);
                for side in [0, 1] {
                    let (step, way) = (now[side] - last[side], b[side] - a[side]);
                    assert!(step.abs() <= 0.15 * way + 0.5, "{light} jumps by {step}");
                    assert!((a[side]..=b[side]).contains(&now[side]), "{light} {now:?}");
                }
                last = now;
            }
            last
        };
        let middle = steps(&mut rig, 6, 16);
        assert!(
            is_near(middle, on_its_way(1.0 - 0.694)),
            "{light} {middle:?}"
        );
        choose(&mut rig, together);
        assert_eq!(sides(&mut rig, light), middle, "{light} turns where it is");
        // As fast as before, so that it still goes on for some milliseconds.
        for part in [0.718, 0.709, 0.68] {
            let now = steps(&mut rig, 1, 8);
            let way = on_its_way(1.0 - part);
            assert!(is_near(now, way), "{light} {part}: {now:?}, not {way:?}");
        }
        assert_eq!(steps(&mut rig, 40, 16), b, "{light} is back");

        choose(&mut rig, alone);
        steps(&mut rig, 40, 16);
    }
}

/// The light covers them and has a copy of both, which lies exactly on them.
#[gpui::test]
fn the_words_stay_where_they_are_while_the_light_passes(cx: &mut TestAppContext) {
    let mut rig = with_lights(cx);
    let words = [
        ["play-alone", "play-light-alone"],
        ["play-together", "play-light-together"],
        ["people-alone", "people-light-alone"],
        ["people-together", "people-light-together"],
    ];
    let before = words.map(|[word, _]| rig.cx.debug_bounds(word).unwrap());
    for half in ["play-together", "play-alone"] {
        choose(&mut rig, half);
        for frame in 0..25 {
            for (ids, before) in words.iter().zip(before) {
                for id in ids {
                    let now = rig.cx.debug_bounds(id).unwrap();
                    assert_eq!(now, before, "{id} in frame {frame} after {half}");
                }
            }
            later(&mut rig, 16);
        }
    }
}

/// Everything of it works only in Main. In another alternative, it is as gray as a tab that nobody
/// can open, and says why.
#[gpui::test]
fn outside_main_both_halves_are_gray_and_do_nothing(cx: &mut TestAppContext) {
    let mut rig = alternatives::song(&["Slow"], cx);
    let _ben = rig.join_ben();
    rig.click_and_draw("side-people");
    rig.tick();
    rig.frames();
    // The uppermost one, because a half lies below its light.
    let color = |rig: &mut Rig, id| {
        let shape = rig.cx.debug_bounds(id).unwrap();
        let is_near = |one: Pixels, other: Pixels| (one - other).abs() <= px(1.0);
        let color = rig.cx.update(|window, _| {
            let mut quads = window.painted_quads().into_iter().filter_map(|quad| {
                let bounds = quad.bounds.map(|v| px(v.0 / window.scale_factor()));
                let is_it = is_near(bounds.left(), shape.left())
                    && is_near(bounds.right(), shape.right())
                    && is_near(bounds.top(), shape.top())
                    && is_near(bounds.bottom(), shape.bottom());
                quad.background.as_solid().filter(|_| is_it)
            });
            quads.next_back()
        });
        color.expect("it is drawn")
    };
    let colors = |rig: &mut Rig| LIGHTS.map(|[light, ..]| color(rig, light));
    let places = |rig: &mut Rig| LIGHTS.map(|ids| ids.map(|id| rig.cx.debug_bounds(id).unwrap()));
    let lit = theme::lit();
    assert_eq!(colors(&mut rig), [lit.opacity(GRAY); 2]);
    let before = places(&mut rig);
    for half in LIGHTS.iter().flat_map(|[_, halves @ ..]| halves) {
        let still = color(&mut rig, half);
        choose(&mut rig, half);
        rig.frames();
        assert!(!rig.is_in(), "{half}");
        assert_eq!(color(&mut rig, half), still, "{half} below the pointer");
        assert_eq!(colors(&mut rig), [lit.opacity(GRAY); 2], "{half}");
    }
    open_help(&mut rig);
    assert!(rig.is_shown("Play Together works only in Main. You are in “Slow”."));
    rig.press("escape", false);

    // Main has all of it, at the same places.
    rig.open_alternative(ChangeId::MAIN);
    rig.tick();
    rig.frames();
    assert_eq!(colors(&mut rig), [lit; 2]);
    assert_eq!(places(&mut rig), before);
    choose(&mut rig, "play-together");
    assert!(rig.is_in());
    // Going away ends it, and it is gray at once.
    let slow = rig.alternatives()[1].id;
    rig.open_alternative(slow);
    rig.tick();
    later(&mut rig, 1000);
    assert!(!rig.is_in());
    assert_eq!(colors(&mut rig), [lit.opacity(GRAY); 2]);
}

/// The colour of the half Together, or of the light over it. The two lines between three faces, each
/// a circle behind a face, have the same.
fn behind_the_faces(rig: &mut Rig) -> Rgba {
    let half = rig.cx.debug_bounds("play-together").unwrap();
    let line = size(px(21.), px(21.));
    let mut shapes: Vec<(_, Rgba)> = rig.cx.update(|window, _| {
        let quads = window.painted_quads().into_iter().filter_map(|quad| {
            let bounds = quad.bounds.map(|v| px(v.0 / window.scale_factor()));
            let is_line = bounds.size == line && half.contains(&bounds.center());
            let color = quad.background.as_solid()?;
            (bounds == half || is_line).then(|| (bounds, color.into()))
        });
        quads.collect()
    });
    // Each of them is painted in several parts.
    shapes.dedup();
    let [.., (_, behind), one, other] = shapes[..] else {
        panic!("not enough: {shapes:?}");
    };
    for (bounds, color) in [one, other] {
        assert_eq!(bounds.size, line);
        assert!(is_same(color, behind), "{color:?} on {behind:?}");
    }
    behind
}

fn is_same(one: impl Into<Rgba>, other: impl Into<Rgba>) -> bool {
    let [one, other] = [one.into(), other.into()].map(|it| [it.r, it.g, it.b]);
    (one.iter().zip(other)).all(|(one, other)| (one - other).abs() < 0.002)
}

/// So many others are there, and the first `together` of them play together. Draws them at once.
fn invent(rig: &mut Rig, me: Me, others: &[&str], together: usize) {
    rig.shell.update(rig.cx, |shell, cx| {
        (shell.people).pretend(Together::pretend(me, others, together));
        cx.notify();
    });
    rig.cx.run_until_parked();
}

/// Also while the button is down, and when the pointer goes elsewhere with it.
#[gpui::test]
fn the_lines_between_the_faces_have_the_colour_behind_them(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    share(&mut rig);
    let three_come = |rig: &mut Rig, me| {
        invent(rig, me, &["Anna", "Mei", "Ben"], 0);
        ["play-together", "cycle"].map(|id| rig.center(id))
    };
    let check = |rig: &mut Rig, color: Hsla, when| {
        let behind = behind_the_faces(rig);
        assert!(is_same(behind, color), "{when}: {behind:?}, not {color:?}");
    };
    let (left, none) = (MouseButton::Left, Modifiers::default());

    let [half, beside] = three_come(&mut rig, Me::Alone);
    check(&mut rig, theme::panel(), "at rest");
    rig.cx.simulate_mouse_move(half, None, none);
    check(&mut rig, theme::control_hover(), "under the pointer");
    rig.cx.simulate_mouse_down(half, left, none);
    check(&mut rig, theme::control_press(), "pressed");
    rig.cx.simulate_mouse_move(beside, left, none);
    check(&mut rig, theme::control_press(), "still pressed");
    rig.cx.simulate_mouse_up(beside, left, none);
    check(&mut rig, theme::panel(), "not chosen");

    // It is lit, but the light is still on its way.
    let [half, _] = three_come(&mut rig, Me::Here);
    rig.cx.simulate_mouse_move(half, None, none);
    rig.cx.simulate_mouse_down(half, left, none);
    check(&mut rig, theme::control_hover(), "a press on what is lit");
    rig.cx.simulate_mouse_up(half, left, none);

    three_come(&mut rig, Me::Alone);
    choose(&mut rig, "play-together");
    for _ in 0..40 {
        later(&mut rig, 16);
    }
    three_come(&mut rig, Me::Here);
    check(&mut rig, theme::accent_soft(), "under the light");
}

/// Only a choice slides. When people come, the window gets narrow or a half gets wider for
/// another reason, the light is there with it.
#[gpui::test]
fn the_light_follows_its_half_at_once(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    share(&mut rig);
    let names = ["Anna", "Mei", "Ben", "Cleo", "Dora"];
    for (me, half) in [(Me::Alone, "play-alone"), (Me::Here, "play-together")] {
        choose(&mut rig, half);
        for _ in 0..40 {
            later(&mut rig, 16);
        }
        for width in [1440., 1120.] {
            (rig.cx).simulate_resize(size(px(width), WINDOW.height));
            for online in [1, 2, 5, 3, 0] {
                rig.shell.update(rig.cx, |shell, cx| {
                    let together = Together::pretend(me, &names[..online], 0);
                    shell.people.pretend(together);
                    cx.notify();
                });
                rig.cx.run_until_parked();
                let [light, half] = ["play-light", half].map(|id| sides(&mut rig, id));
                assert_eq!(light, half, "{me:?} {online} in {width}");
            }
        }
    }
}

/// As the pictures of a script need it.
#[gpui::test]
fn without_motion_the_end_shows_at_once(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_global(crate::widgets::Still));
    let mut rig = with_lights(cx);
    for [light, alone, together] in LIGHTS {
        for half in [together, alone] {
            choose(&mut rig, half);
            assert_eq!(sides(&mut rig, light), sides(&mut rig, half));
            assert_eq!(later(&mut rig, 16), 0, "no frame was asked for");
        }
    }
}

#[gpui::test]
fn a_light_at_rest_asks_for_no_frames(cx: &mut TestAppContext) {
    let mut rig = with_lights(cx);
    assert_eq!(later(&mut rig, 16), 0, "before the first choice");
    for half in ["play-together", "play-alone"] {
        choose(&mut rig, half);
        // Both views draw each frame of the way, which takes 367 ms.
        for _ in 0..22 {
            assert!(later(&mut rig, 16) >= 2, "{half}");
        }
        later(&mut rig, 32);
        for _ in 0..5 {
            assert_eq!(later(&mut rig, 16), 0, "{half} is lit and rests");
        }
    }
}

#[gpui::test]
fn with_reduce_motion_the_light_fades_in_its_place(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_reduce_motion(true));
    let mut rig = with_lights(cx);
    let halves = LIGHTS
        .map(|[_, alone, together]| [alone, together])
        .concat();
    let places = |rig: &mut Rig| -> Vec<_> { halves.iter().map(|id| sides(rig, id)).collect() };
    let before = places(&mut rig);
    for half in ["play-together", "play-alone"] {
        choose(&mut rig, half);
        for _ in 0..22 {
            assert!(later(&mut rig, 16) >= 2, "{half} fades");
            assert!(LIGHTS.iter().all(|[light, ..]| !rig.is_shown(light)));
            assert_eq!(places(&mut rig), before);
        }
        later(&mut rig, 32);
        assert_eq!(later(&mut rig, 16), 0, "{half} is lit and rests");
    }
}
