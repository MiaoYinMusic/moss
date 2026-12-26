//! The microphone for talking with the others. `presenters/people.rs` and
//! `project_window/people_panel.rs` have the rest.

use moss_project_session::{CallStatus, OfflineInput};

use super::*;
use crate::commands::{GoToPosition, ToggleCallMicrophone};
use crate::presenters::people::in_a_call;

/// The window of Ben, who is in a call with Anna.
fn window(cx: &mut TestAppContext) -> (support::Rig, Rig<'_>, OfflineInput) {
    let [anna, mut ben] = in_a_call();
    ben.close();
    let (session, _) = Session::open(&ben.song(), ben.setup()).unwrap();
    let mut rig = Rig::with(session, ben, cx);
    let started = std::time::Instant::now();
    // The others come in a message after the one that opens the call.
    while rig.call().status != CallStatus::Ready || rig.call().callers.is_empty() {
        assert!(started.elapsed() < support::LIMIT);
        rig.tick();
        std::thread::sleep(support::TICK);
    }
    let microphone = rig.microphone();
    (anna, rig, microphone)
}

impl Rig<'_> {
    fn call(&self) -> moss_project_session::CallState {
        self.cx
            .read(|cx| self.document.read(cx).session().call().clone())
    }

    /// Nothing asks macOS for a real one then.
    fn microphone(&mut self) -> OfflineInput {
        let document = self.document.clone();
        document.update(self.cx, |w, _| w.session_mut().use_offline_input(1))
    }

    fn said(&self) -> String {
        self.cx.read(|cx| {
            let notice = self.document.read(cx).notices.newest_first().next();
            notice.map_or_else(String::new, |notice| notice.text.to_string())
        })
    }
}

#[gpui::test]
fn the_microphone_is_there_only_where_people_elsewhere_can_listen(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let _microphone = rig.microphone();
    // Leaving calls is a preference, even in an unshared project.
    rig.document.clone().update(rig.cx, |w, cx| {
        w.with_session(cx, |session| session.set_hears_call(false));
    });
    rig.tick();
    assert!(rig.cx.debug_bounds("call-microphone").is_none());
    rig.cx.dispatch_action(ToggleCallMicrophone);
    rig.tick();
    assert!(
        rig.said().contains("Share this project first"),
        "{}",
        rig.said()
    );
    let hears = |rig: &mut Rig| {
        rig.cx
            .read(|cx| rig.document.read(cx).session().preferences().hears_call)
    };
    assert!(!hears(&mut rig), "the wish is kept");

    rig.document.clone().update(rig.cx, |w, cx| {
        w.with_session(cx, |session| session.set_hears_call(true));
    });
    let path = rig.parts.folder().join("Song.moss");
    rig.document.clone().update(rig.cx, |w, cx| {
        w.with_session(cx, |session| {
            session.save_as(&path).unwrap();
            session.share().unwrap();
        });
    });
    rig.tick();
    assert_eq!(rig.call().status, CallStatus::OnlyHere);
    assert!(rig.cx.debug_bounds("call-microphone").is_none());
    rig.cx.dispatch_action(ToggleCallMicrophone);
    rig.tick();
    assert!(!rig.call().microphone, "nothing would show that it is on");
    assert!(rig.said().contains("on this Mac only"), "{}", rig.said());
}

#[gpui::test]
fn whoever_joins_on_the_same_mac_has_no_microphone_either(cx: &mut TestAppContext) {
    let mut anna = support::Rig::new("Anna");
    anna.share().unwrap();
    anna.until("the invitation", |s| s.sharing().unsent == 0);
    let mut ben = support::Rig::without_project("Ben");
    ben.join(&anna.sharing().invite.clone().unwrap());
    ben.close();
    let (session, _) = Session::open(&ben.song(), ben.setup()).unwrap();
    let mut rig = Rig::with(session, ben, cx);
    let _microphone = rig.microphone();
    let online = |rig: &Rig| {
        rig.cx.read(|cx| {
            let people = rig.document.read(cx).session().people();
            people.iter().filter(|person| person.is_online).count()
        })
    };
    let started = std::time::Instant::now();
    while online(&rig) < 2 {
        assert!(started.elapsed() < support::LIMIT);
        anna.tick();
        rig.tick();
        std::thread::sleep(support::TICK);
    }
    assert_eq!(rig.call().status, CallStatus::OnlyHere);
    rig.click_widget("side-people");
    rig.frames();
    assert!(rig.cx.debug_bounds("call-microphone").is_none());
    assert!(rig.cx.debug_bounds("hear-call").is_none());
    rig.cx.dispatch_action(ToggleCallMicrophone);
    rig.tick();
    assert!(!rig.call().microphone);
    assert!(rig.said().contains("on this Mac only"), "{}", rig.said());
}

#[gpui::test]
fn the_microphone_has_a_place_in_every_window(cx: &mut TestAppContext) {
    let (_anna, mut rig, _microphone) = window(cx);
    check_bar(&mut rig, true);
    // An agent has its sign on the Share button.
    let shell = rig.shell.clone();
    shell.update(rig.cx, |shell, _| shell.people.pretend_agent());
    check_bar(&mut rig, true);
    assert!(rig.is_shown("agents-sign"));
}

pub(super) fn check_bar(rig: &mut Rig, microphone: bool) {
    let mut controls = CONTROL_BAR.to_vec();
    controls.extend(["play-alone", "play-together"]);
    if microphone {
        controls.push("call-microphone");
    }
    for width in (1120..1900).step_by(20).map(|width| width as f32) {
        rig.cx.simulate_resize(size(px(width), px(860.)));
        for count in 0..=6 {
            let names = &["Bartholomew", "B", "C", "D", "E", "F"][..count];
            for job in [None, Some(JobKind::Rendering), Some(JobKind::Bouncing)] {
                for drops in [false, true] {
                    pretend(rig, names, job, drops);
                    let mut all = controls.clone();
                    for id in ["master-volume", "play-together-help"] {
                        if rig.is_shown(id) {
                            all.push(id);
                        }
                    }
                    together::faces_fit(rig);
                    if let Some(sign) = rig.cx.debug_bounds("agents-sign") {
                        let share = rig.cx.debug_bounds("show-share").unwrap();
                        let is_inside =
                            sign.left() >= share.left() && sign.right() <= share.right();
                        assert!(is_inside, "{sign:?} in {share:?}, {count} in {width}");
                    }
                    if drops {
                        assert!(rig.cx.debug_bounds("load").is_some());
                    }
                    if microphone {
                        assert_eq!(
                            rig.cx.debug_bounds("call-microphone").unwrap().size.width,
                            px(crate::widgets::BAR_BUTTON)
                        );
                    }
                    match job {
                        Some(JobKind::Bouncing) => {
                            let status = rig.cx.debug_bounds("status").unwrap();
                            assert!(
                                status.size.width >= px(150.),
                                "{status:?} for {count} in {width}"
                            );
                            assert!(
                                status.contains(
                                    &rig.cx.debug_bounds("cancel-bounce").unwrap().center()
                                )
                            );
                            all.push("status");
                        }
                        Some(JobKind::Rendering) => all.push("busy"),
                        _ => {}
                    }
                    lie_apart(rig, width, &all);
                }
            }
        }
    }
}

#[gpui::test]
fn the_command_switches_it_also_while_somebody_types(cx: &mut TestAppContext) {
    let (_anna, mut rig, _microphone) = window(cx);
    rig.click_widget("call-microphone");
    assert!(rig.call().microphone);
    rig.cx.dispatch_action(GoToPosition);
    rig.frames();
    for on in [false, true] {
        rig.cx.dispatch_action(ToggleCallMicrophone);
        rig.tick();
        assert_eq!(rig.call().microphone, on);
    }
}

#[gpui::test]
fn settings_and_close_keep_the_last_click_before_a_tick(cx: &mut TestAppContext) {
    let (_anna, rig, _microphone) = window(cx);
    let id = rig.call().callers[0].person;
    rig.document
        .update(rig.cx, |w, _| w.session_mut().set_voice_volume(id, -9.));
    rig.cx
        .update(|_, cx| settings_window::change_settings(cx, |s| s.recording_delay = 75).unwrap());
    let saved = || {
        crate::settings::Settings::load(rig.parts.folder())
            .unwrap()
            .0
    };
    assert_eq!(saved().voice_volumes.get(&id), Some(&-9.));
    rig.document
        .update(rig.cx, |w, _| w.session_mut().set_hears_call(false));
    rig.cx
        .update(|window, cx| rig.shell.update(cx, |s, cx| s.put_away(window, cx)));
    assert!(!saved().hears_call);
    assert_eq!(saved().recording_delay, 75);
}
