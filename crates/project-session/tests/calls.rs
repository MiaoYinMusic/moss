//! Two people talk while they work on one project. It is shared through a server, and
//! everything goes over 127.0.0.1. No sound card takes part.

mod support;
#[path = "support/server.rs"]
mod test_server;
#[path = "../../test-support/timing.rs"]
mod timing;

use std::f32::consts::TAU;
use std::rc::Rc;
use std::time::{Duration, Instant};

use moss_project_model::PersonId;
use moss_project_session::{CallStatus, OfflineInput, Session, SharingStatus};
use support::{Rig, TICK, peak, until};
use test_server::TestServer;

/// Anna shares her project through a server, and Ben has joined it. Both have a microphone,
/// and can talk.
fn in_a_call() -> ([Rig; 2], [OfflineInput; 2]) {
    through(&TestServer::start())
}

fn through(server: &Rc<TestServer>) -> ([Rig; 2], [OfflineInput; 2]) {
    let (mut a, mut b) = (Rig::new("Anna"), Rig::without_project("Ben"));
    a.use_server(server);
    b.use_server(server);
    a.share().unwrap();
    a.until("Anna can copy the invitation", |a| {
        a.sharing().status == SharingStatus::Connected && a.sharing().unsent == 0
    });
    let invite = a.sharing().invite.clone().unwrap();
    b.join(&invite);
    let inputs = [a.use_offline_input(1), b.use_offline_input(1)];
    until([&mut a, &mut b], "both are in the call", |[a, b]| {
        let sees_the_other = |rig: &Rig| {
            let call = rig.call();
            call.status == CallStatus::Ready && call.callers.len() == 1
        };
        sees_the_other(a) && sees_the_other(b)
    });
    ([a, b], inputs)
}

fn me(session: &Session) -> PersonId {
    session.editor().me()
}

/// What both hear while `time` passes, and Anna says something. The voices go through the
/// server in real time, so the sound cards do too. Otherwise words are left out.
fn talk(
    rigs: &mut [Rig; 2],
    inputs: &mut [OfflineInput; 2],
    time: Duration,
    mut look: impl FnMut(&[Rig; 2]),
) -> [Vec<f32>; 2] {
    let mut heard = [Vec::new(), Vec::new()];
    let mut phase = 0.0_f32;
    let start = Instant::now();
    let mut last = start;
    while last - start < time {
        std::thread::sleep(TICK);
        let now = Instant::now();
        for (index, rig) in rigs.iter_mut().enumerate() {
            rig.tick();
            let at = rig.host_time();
            let sound = rig.let_pass(now - last);
            let voice = (0..sound.len() / 2).map(|_| {
                phase += 180.0 / 48_000.0;
                // A tone with overtones, which comes and goes like syllables.
                let tone = (1..6).map(|n| (TAU * phase * n as f32).sin() / n as f32);
                let syllable = 0.5 + 0.5 * (TAU * phase / 45.0).sin();
                0.25 * syllable * tone.sum::<f32>()
            });
            let voice: Vec<f32> = match index {
                0 => voice.collect(),
                _ => vec![0.0; sound.len() / 2],
            };
            inputs[index].feed(&voice, at);
            heard[index].extend(sound);
        }
        last = now;
        look(rigs);
    }
    heard
}

const SECOND: Duration = Duration::from_secs(1);

/// How loud Ben hears Anna: the peak, and what only one sample in twenty exceeds. Of two
/// seconds of sound, however many gaps a slow machine makes.
fn loudness(rigs: &mut [Rig; 2], inputs: &mut [OfflineInput; 2]) -> [f32; 2] {
    let mut samples = Vec::new();
    for () in support::attempts() {
        let [_, heard] = talk(rigs, inputs, SECOND / 4, |_| ());
        samples.extend(heard.iter().map(|it| it.abs()).filter(|it| *it > 0.0));
        if samples.len() >= 4 * 48_000 {
            samples.sort_by(f32::total_cmp);
            return [samples[samples.len() - 1], samples[samples.len() * 19 / 20]];
        }
    }
    panic!("Ben hardly hears her");
}

#[test]
fn one_hears_what_the_other_says_and_nobody_hears_a_microphone_that_is_off() {
    let (mut rigs, mut inputs) = in_a_call();
    assert!(rigs.iter().all(|rig| !rig.call().microphone));
    let heard = talk(&mut rigs, &mut inputs, SECOND, |rigs| {
        assert!(rigs.iter().all(|rig| rig.talking().is_empty()));
    });
    assert_eq!(heard.each_ref().map(|it| peak(it)), [0.0; 2]);

    rigs[0].set_microphone(true).unwrap();
    let anna = me(&rigs[0]);
    let (mut looks, mut seen) = (0, [0; 2]);
    let heard = talk(&mut rigs, &mut inputs, 2 * SECOND, |rigs| {
        looks += 1;
        for (seen, rig) in seen.iter_mut().zip(rigs) {
            *seen += usize::from(rig.talking().contains(&anna));
        }
    });
    assert!(peak(&heard[1]) > 0.1, "{}", peak(&heard[1]));
    assert_eq!(peak(&heard[0]), 0.0, "she does not hear herself");
    assert!(seen.iter().all(|it| *it > looks / 4), "{seen:?} of {looks}");
    assert!(rigs[1].call().callers[0].microphone);
    assert!(!rigs[0].call().callers[0].microphone);

    // It is in no meter, so it is also in nothing that is made of the mix.
    assert_eq!(rigs[1].take_meters().levels, [0.0; 2]);

    rigs[0].set_microphone(false).unwrap();
    // What she has said before still comes. She talks on, but then nobody hears her.
    let is_silent = support::attempts().any(|()| {
        let heard = talk(&mut rigs, &mut inputs, SECOND / 2, |_| ());
        peak(&heard[1]) == 0.0
    });
    assert!(is_silent);
    assert!(!rigs[1].call().callers[0].microphone);
    assert!(rigs[1].talking().is_empty());
}

#[test]
fn each_person_has_a_volume_here() {
    timing::check(volume_of_one_person);
}

fn volume_of_one_person() -> bool {
    let (mut rigs, mut inputs) = in_a_call();
    let anna = me(&rigs[0]);
    rigs[0].set_microphone(true).unwrap();
    talk(&mut rigs, &mut inputs, SECOND, |_| ());
    let loud = loudness(&mut rigs, &mut inputs);
    rigs[1].set_voice_volume(anna, -20.0);
    talk(&mut rigs, &mut inputs, SECOND / 2, |_| ());
    let soft = loudness(&mut rigs, &mut inputs);
    let [peak_ratio, ratio] = [soft[0] / loud[0], soft[1] / loud[1]];
    println!("ratio {ratio}, of the peaks {peak_ratio}");
    let is_right = (0.05..0.2).contains(&ratio) && peak_ratio < 0.5;
    assert_eq!(rigs[1].call().callers[0].volume_db, -20.0);

    rigs[1].set_voice_volume(anna, f32::NEG_INFINITY);
    talk(&mut rigs, &mut inputs, SECOND / 2, |_| ());
    let nothing = talk(&mut rigs, &mut inputs, SECOND / 2, |_| ());
    assert_eq!(peak(&nothing[1]), 0.0);
    rigs[1].set_voice_volume(anna, 0.0);
    assert!(rigs[1].preferences().voice_volumes.is_empty());
    is_right
}

#[test]
fn who_leaves_the_call_is_gone_from_it_and_stays_in_the_project() {
    let ([mut a, mut b], _inputs) = in_a_call();
    b.set_microphone(true).unwrap();
    until([&mut a, &mut b], "Anna sees it", |[a, _]| {
        a.call().callers.iter().any(|caller| caller.microphone)
    });
    b.set_hears_call(false);
    until([&mut a, &mut b], "Ben is away", |[a, b]| {
        a.call().callers.is_empty() && b.call().status == CallStatus::Left
    });
    assert!(!b.call().microphone);
    assert!(a.people().iter().all(|person| person.is_online));
    // Talking is a way back.
    b.set_microphone(true).unwrap();
    until([&mut a, &mut b], "Ben is back", |[a, _]| {
        a.call().callers.iter().any(|caller| caller.microphone)
    });
    assert!(b.preferences().hears_call);

    b.close();
    a.until("Ben has closed the project", |a| {
        a.call().callers.is_empty()
    });
}

#[test]
fn the_microphone_is_off_whenever_a_project_opens() {
    let ([mut a, mut b], _inputs) = in_a_call();
    a.set_microphone(true).unwrap();
    until([&mut a, &mut b], "it is on", |[a, _]| a.call().microphone);
    a.close();
    a.open();
    assert!(!a.call().microphone);
    until([&mut a, &mut b], "the call is there again", |[a, _]| {
        a.call().status == CallStatus::Ready
    });
    assert!(!a.call().microphone);
    assert!(a.talking().is_empty());

    let notices = a.notices().len();
    a.use_offline_input(1);
    a.set_microphone(true).unwrap();
    a.stop_sharing().unwrap();
    a.tick();
    assert_eq!(a.call().status, CallStatus::NotShared);
    assert!(!a.call().microphone);
    assert_eq!(a.notices().len(), notices, "she knows why");
    assert!(a.set_microphone(true).is_err());
}

#[test]
fn the_microphone_is_seen_on_and_off_at_once() {
    let ([mut a, _b], _inputs) = in_a_call();
    // A second click can come before the next tick, and an agent asks at once.
    a.set_microphone(true).unwrap();
    assert!(a.call().microphone);
    a.set_microphone(false).unwrap();
    assert!(!a.call().microphone);
}

#[test]
fn without_sharing_there_is_no_call_to_join_or_leave() {
    let mut rig = Rig::new("Anna");
    rig.set_hears_call(false);
    rig.tick();
    assert_eq!(rig.call().status, CallStatus::NotShared);
    assert!(rig.set_microphone(true).is_err());
    assert!(!rig.preferences().hears_call, "that was no way back");
}

#[test]
fn without_an_output_the_listener_still_sees_who_speaks() {
    let ([mut a, mut b], [mut microphone, _]) = in_a_call();
    let anna = me(&a);
    a.set_microphone(true).unwrap();
    let voice: Vec<_> = (0..480).map(|i| (i as f32 * 0.05).sin() * 0.3).collect();
    for (frame, ()) in support::attempts().enumerate() {
        a.tick();
        b.tick();
        if frame >= 150 && b.talking().contains(&anna) {
            return;
        }
        microphone.feed(&voice, a.host_time());
        a.let_pass(TICK);
        std::thread::sleep(TICK);
    }
    panic!("Ben never saw Anna speak");
}

#[test]
fn sharing_again_never_reopens_the_microphone_or_changes_another_project() {
    let mut projects = [Rig::new("Anna"), Rig::new("Ben")];
    let mut inputs = Vec::new();
    let server = TestServer::start();
    for rig in &mut projects {
        rig.use_server(&server);
        rig.share().unwrap();
        rig.until("ready", |s| s.call().status == CallStatus::Ready);
        inputs.push(rig.use_offline_input(1));
        rig.set_microphone(true).unwrap();
    }
    let [a, b] = &mut projects;
    a.stop_sharing().unwrap();
    a.share().unwrap();
    a.until("back", |s| s.call().status == CallStatus::Ready);
    b.tick();
    assert!(!a.call().microphone);
    assert!(b.call().microphone);
    assert!(projects.iter().all(|s| s.call().callers.is_empty()));
}

#[test]
fn a_server_on_loopback_in_the_settings_has_a_call_too() {
    // As in the stories.
    let ([a, b], _inputs) = through(&TestServer::on_loopback());
    for rig in [&a, &b] {
        let invite = rig.sharing().invite.clone().unwrap();
        assert!(invite.starts_with("moss://") && !rig.sharing().is_host);
    }
}

#[test]
fn a_project_that_moves_from_this_mac_to_a_server_gets_a_call() {
    let mut a = Rig::new("Anna");
    a.share().unwrap();
    a.until("shared on this computer", |a| {
        a.sharing().status == SharingStatus::Connected && a.sharing().unsent == 0
    });
    assert_eq!(a.call().status, CallStatus::OnlyHere);
    a.use_server(&TestServer::start());
    a.move_to_server(false, 0).unwrap();
    a.until("the call is there", |s| {
        s.call().status == CallStatus::Ready
    });
    let invite = a.sharing().invite.clone().unwrap();
    assert!(invite.starts_with("moss+tls://") && !a.call().microphone);
}
