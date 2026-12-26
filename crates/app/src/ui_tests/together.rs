//! Alone and Together in the control bar. `presenters/together.rs` has the words.

use super::*;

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

/// They are at the end of the half Together, if there is room for them.
pub(super) fn faces_fit(rig: &mut Rig) {
    let half = rig.cx.debug_bounds("play-together").unwrap();
    if let Some(faces) = rig.cx.debug_bounds("together-faces") {
        let is_inside = faces.left() >= half.left() && faces.right() <= half.right();
        assert!(is_inside, "{faces:?} in {half:?}");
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
    ];
    let names = ["Anna", "Mei", "Ben", "Cleo", "Dora"];
    for width in [1120., 1300., 1440.] {
        rig.cx.simulate_resize(size(px(width), px(860.)));
        for job in [None, Some(JobKind::Bouncing)] {
            for online in 0..=names.len() {
                pretend(&mut rig, &names[..online], job, false);
                let places = |rig: &mut Rig| {
                    let ids = ["autopunch", "play-alone", "play-together", "show-share"];
                    ids.map(|id| rig.cx.debug_bounds(id).unwrap())
                };
                let before = places(&mut rig);
                for me in me {
                    for together in 0..=online {
                        rig.shell.update(rig.cx, |shell, cx| {
                            let names = &names[..online];
                            (shell.people).pretend(Together::pretend(me, names, together));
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
    rig.cx.simulate_resize(size(px(1120.), px(860.)));
    let shell = rig.shell.clone();
    shell.update(rig.cx, |shell, _| shell.people.pretend_agent());
    pretend(&mut rig, &["Anna", "Mei", "Ben"], None, false);
    assert!(!rig.is_shown("share-close"));
    rig.click_widget("agents-sign");
    rig.frames();
    assert!(rig.is_shown("share-close"));
}

impl Rig<'_> {
    fn session<R>(&self, read: impl FnOnce(&Session) -> R) -> R {
        self.cx.read(|cx| read(self.document.read(cx).session()))
    }

    fn is_in(&self) -> bool {
        self.session(|s| s.follow_state().is_following)
    }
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
