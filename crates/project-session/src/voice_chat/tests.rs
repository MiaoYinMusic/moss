//! Check what happens when a call loses its microphone or stops receiving audio.
//!
//! What cannot be brought about from outside. `tests/calls.rs` has the rest.

use std::time::{Duration, Instant, SystemTime};

use super::*;
use crate::support::{Rig, texts};
use crate::test_server::TestServer;

/// Anna with a microphone that is on, in a project that she shares through a server.
fn talking() -> (Rig, moss_audio_engine::OfflineInput) {
    let mut rig = Rig::new("Anna");
    rig.use_server(&TestServer::start());
    let microphone = rig.use_offline_input(1);
    rig.share().unwrap();
    rig.until("the call is there", |s| {
        s.call().status == CallStatus::Ready
    });
    rig.set_microphone(true).unwrap();
    rig.tick();
    assert!(rig.call().microphone);
    (rig, microphone)
}

fn mic(session: &Session) -> MutexGuard<'_, Microphone> {
    lock(&session.call.line.as_ref().unwrap().shared.microphone)
}

fn is_off_because(rig: &mut Rig, reason: &str) {
    let changed = rig.tick();
    assert_eq!(texts(&changed), [reason]);
    assert!(changed.sharing);
    assert!(!rig.call().microphone);
    assert_eq!(rig.recording.talks_on(), None);
    assert!(rig.tick().notices.is_empty(), "it says so once");
}

/// On a busy Mac that took most of a minute. The microphone was on, and nobody heard Anna.
#[test]
fn a_call_is_ready_only_when_macos_has_found_the_codec() {
    static MACOS: Mutex<()> = Mutex::new(());
    let is_busy = lock(&MACOS);
    let mut rig = Rig::new("Anna");
    rig.call.find_codec = FindCodec(|| drop(lock(&MACOS)));
    rig.use_server(&TestServer::start());
    rig.share().unwrap();
    rig.until("the server has let her in", |s| {
        let line = s.call.line.as_ref();
        line.is_some_and(|line| line.shared.voice.state() == VoiceState::On)
    });
    rig.tick();
    assert_eq!(rig.call().status, CallStatus::Connecting);
    drop(is_busy);
    rig.until("the call is there", |s| {
        s.call().status == CallStatus::Ready
    });
}

#[test]
fn nobody_is_heard_after_a_sleep() {
    let (mut rig, _microphone) = talking();
    let an_hour_ago = SystemTime::now() - Duration::from_secs(3600);
    mic(&rig).looked = Some((Instant::now(), an_hour_ago));
    is_off_because(&mut rig, OFF_AFTER_SLEEP);
    // The clock that was set back is no sleep, and neither is a busy window.
    rig.set_microphone(true).unwrap();
    let later = SystemTime::now() + Duration::from_secs(3600);
    mic(&rig).looked = Some((Instant::now(), later));
    rig.tick();
    let seconds = Duration::from_secs(20);
    let before = (Instant::now() - seconds, SystemTime::now() - seconds);
    mic(&rig).looked = Some(before);
    rig.tick();
    assert!(rig.call().microphone);
}

#[test]
fn a_new_client_does_not_inherit_the_microphone() {
    let (mut rig, _microphone) = talking();
    // Another client can have other listeners.
    rig.sharing.client_number += 1_000;
    is_off_because(&mut rig, OFF_AFTER_GAP);
    rig.until("there is a new call", |s| {
        s.call().status == CallStatus::Ready
    });
}

fn voice(session: &Session) -> &VoiceConnection {
    &session.call.line.as_ref().unwrap().shared.voice
}

fn next_message(rig: &mut Rig) {
    let now = Instant::now();
    rig.until("the idle server still answers", |s| {
        voice(s).last_message() > now
    });
}

#[test]
fn an_open_but_silent_line_turns_the_microphone_off_until_clicked() {
    let (mut rig, _microphone) = talking();
    voice(&rig).advance_silence(LINE_GAP + BUSY);
    is_off_because(&mut rig, OFF_AFTER_GAP);
    next_message(&mut rig);
    assert_eq!(rig.call().status, CallStatus::Ready);
    assert!(!rig.call().microphone);
    rig.set_microphone(true).unwrap();
    rig.tick();
    assert!(rig.call().microphone);
}

#[test]
fn each_message_restarts_the_timeout_after_a_short_silence() {
    let (mut rig, _microphone) = talking();
    voice(&rig).advance_silence(Duration::from_secs(8));
    next_message(&mut rig);
    voice(&rig).advance_silence(Duration::from_secs(4));
    rig.tick();
    assert!(rig.call().microphone);
    next_message(&mut rig);
    voice(&rig).advance_silence(LINE_GAP + BUSY);
    is_off_because(&mut rig, OFF_AFTER_GAP);
}

#[test]
fn a_quiet_minute_keeps_the_microphone_on_until_the_server_stops_answering() {
    let (mut rig, _microphone) = talking();
    for _ in 0..12 {
        voice(&rig).advance_silence(Duration::from_secs(5));
        next_message(&mut rig);
        assert!(rig.call().microphone);
    }
    voice(&rig).advance_silence(LINE_GAP + BUSY);
    is_off_because(&mut rig, OFF_AFTER_GAP);
}

#[test]
fn another_microphone_never_takes_over() {
    let (mut rig, mut microphone) = talking();
    microphone.disconnect();
    rig.until("it has noticed", |s| mic(s).without_input.is_some());
    assert!(rig.call().microphone, "it may come back");
    mic(&rig).without_input = Some(Instant::now() - INPUT_GAP - Duration::from_millis(1));
    is_off_because(&mut rig, OFF_WITHOUT_INPUT);
}

#[test]
fn the_call_keeps_the_input_open_beside_a_recording() {
    let (mut rig, _microphone) = talking();
    let add = rig.edit(|e| e.add_track(moss_project_model::TrackKind::Audio, "Voice", None));
    let track = add.unwrap();
    rig.arm_track(track, true);
    rig.arm_track(track, false);
    rig.tick();
    assert!(rig.call().microphone);
    assert_eq!(rig.recording.talks_on(), Some(InputChannels::default()));
    // Another channel of the same input, from the settings.
    let second = InputChannels {
        first: 1,
        stereo: false,
    };
    let mut preferences = rig.preferences().clone();
    preferences.call_input = Some(second);
    rig.set_preferences(preferences).unwrap();
    is_off_because(&mut rig, OFF_WITHOUT_INPUT);
}

#[test]
fn what_was_said_about_the_old_input_does_not_end_the_new_one() {
    let (mut rig, mut microphone) = talking();
    microphone.disconnect();
    rig.until("it has noticed", |s| mic(s).without_input.is_some());
    let _microphone = rig.use_offline_input(1);
    let input = rig.recording.take_voice().unwrap();
    {
        // An old loss must not win over a replacement the thread has yet to take.
        let mut mic = mic(&rig);
        mic.replace_input(input);
        mic.lost_input();
    }
    assert_eq!(mic(&rig).without_input, None);
    rig.tick();
    assert_eq!(mic(&rig).without_input, None);
    assert!(rig.call().microphone);
}

#[test]
fn the_end_of_the_call_opens_no_other_microphone_for_an_armed_track() {
    let (mut rig, mut microphone) = talking();
    let add = rig.edit(|e| e.add_track(moss_project_model::TrackKind::Audio, "Voice", None));
    rig.arm_track(add.unwrap(), true);
    microphone.disconnect();
    rig.tick();
    // It would have to open one, and there is none here.
    let session = &mut *rig;
    let ended = session.recording.set_talking(&mut session.core, None);
    ended.unwrap();
}

#[test]
fn a_call_that_has_failed_says_so_and_sends_nothing_unnoticed() {
    let (mut rig, _microphone) = talking();
    let line = rig.call.line.as_ref().unwrap();
    // As after a panic, the thread is not there any more.
    line.shared.stop.store(true, Release);
    line.shared.voice.wake();
    let start = Instant::now();
    while !line.thread.is_finished() && start.elapsed() < crate::support::LIMIT {
        std::thread::sleep(Duration::from_millis(1));
    }
    is_off_because(&mut rig, FAILED);
    let error = rig.set_microphone(true).unwrap_err();
    assert_eq!(error.to_string(), FAILED);
}

#[test]
fn nobody_talks_when_nothing_comes_from_the_microphone() {
    let (mut rig, mut microphone) = talking();
    let voice: Vec<_> = (0..480).map(|i| (i as f32 * 0.05).sin() * 0.3).collect();
    let me = rig.editor().me();
    rig.until("she talks", |s| {
        microphone.feed(&voice, s.host_time());
        s.talking().contains(&me)
    });
    // The device says nothing about it.
    rig.until("nothing comes any more", |s| s.talking().is_empty());
    assert!(rig.call().microphone);
}

#[test]
fn a_late_replacement_cannot_turn_the_microphone_back_on() {
    let (mut rig, mut microphone) = talking();
    microphone.disconnect();
    rig.until("it has noticed", |s| mic(s).without_input.is_some());
    mic(&rig).without_input = Some(Instant::now() - INPUT_GAP - BUSY);
    let _back = rig.use_offline_input(1);
    is_off_because(&mut rig, OFF_WITHOUT_INPUT);
}

#[test]
fn switching_back_on_replaces_the_input_before_the_next_tick() {
    let (mut rig, _microphone) = talking();
    rig.set_microphone(false).unwrap();
    rig.set_microphone(true).unwrap();
    assert!(rig.recording.take_voice().is_none());
    assert!(rig.talking().is_empty());
}

#[test]
fn a_failed_attempt_to_talk_does_not_rejoin_the_call() {
    let (mut rig, _microphone) = talking();
    rig.set_hears_call(false);
    let mut preferences = rig.preferences().clone();
    preferences.call_input = Some(InputChannels {
        first: 1,
        stereo: false,
    });
    rig.set_preferences(preferences).unwrap();
    assert!(rig.set_microphone(true).is_err());
    assert!(!rig.preferences().hears_call);
    assert!(rig.call.line.is_none());
    assert_eq!(rig.call().status, CallStatus::Left);
}

#[test]
fn a_copy_has_no_call_even_before_the_next_tick() {
    let (mut rig, _microphone) = talking();
    rig.until("sent", |s| s.sharing().unsent == 0);
    let copy = rig.folder().join("Copy.moss");
    rig.save_as(&copy).unwrap();
    assert_eq!(rig.call(), &CallState::default());
    assert!(rig.recording.talks_on().is_none());
}

#[test]
fn invalid_volumes_never_boost_a_caller_or_keep_the_window_changing() {
    let mut rig = Rig::new("Anna");
    let id = rig.editor().me();
    for (db, expected) in [
        (f32::NAN, None),
        (f32::INFINITY, Some(MOST_VOLUME_DB)),
        (f32::NEG_INFINITY, Some(f32::NEG_INFINITY)),
    ] {
        let mut preferences = rig.preferences().clone();
        preferences.voice_volumes.insert(id, db);
        rig.set_preferences(preferences).unwrap();
        assert_eq!(rig.preferences().voice_volumes.get(&id).copied(), expected);
    }
    assert_eq!(gains(&rig.preferences().voice_volumes)[&id], 0.);
}

fn offline_talk(
    rig: &Rig,
) -> (
    Arc<Shared>,
    Talk,
    moss_audio_engine::AudioInput,
    moss_audio_engine::OfflineInput,
) {
    let shared = rig.call.line.as_ref().unwrap().shared.clone();
    mic(rig).input.take();
    let mut engine = moss_audio_engine::Engine::offline(Default::default(), 48_000.);
    let mut talk = Talk::new(Arc::new(Mutex::new(engine.take_voice_output().unwrap())));
    let (mut input, feed) = engine.open_offline_input(48_000., 1, Duration::ZERO);
    talk.input = input.start_voice(InputChannels::default());
    (shared, talk, input, feed)
}

#[test]
fn a_skip_of_four_frames_is_counted_before_the_next_word() {
    let (rig, _microphone) = talking();
    let (shared, mut talk, _input, mut feed) = offline_talk(&rig);
    for i in 0..4 {
        feed.feed(
            &[0.; FRAME],
            moss_audio_engine::host_time_from_nanos(i * 20_000_000),
        );
    }
    feed.feed(
        &[0.; FRAME + 128],
        moss_audio_engine::host_time_from_nanos(80_000_000),
    );
    talk.begun = Instant::now() - Duration::from_millis(100);
    talk.send(&shared);
    assert!(talk.number >= 5);
}

#[test]
fn muting_clears_the_speaking_light_even_before_the_thread_runs() {
    let (mut rig, _microphone) = talking();
    let me = rig.editor().me();
    let shared = rig.call.line.as_ref().unwrap().shared.clone();
    rig.set_microphone(false).unwrap();
    lock(&shared.talking).insert(me);
    assert!(!rig.talking().contains(&me));
}

#[test]
fn a_long_break_is_not_forgotten_when_the_line_comes_back() {
    let (mut rig, _microphone) = talking();
    // Neither thread can check the microphone until the next message has arrived.
    let mic = mic(&rig);
    let line = voice(&rig);
    line.advance_silence(LINE_GAP + BUSY);
    let start = Instant::now();
    while line.last_message() <= start {
        assert!(start.elapsed() < crate::support::LIMIT);
        std::thread::sleep(BUSY);
    }
    drop(mic);
    is_off_because(&mut rig, OFF_AFTER_GAP);
}

#[test]
fn the_voice_thread_mutes_after_sleep_without_a_window_tick() {
    let (mut rig, _microphone) = talking();
    let shared = rig.call.line.as_ref().unwrap().shared.clone();
    mic(&rig).looked = Some((
        Instant::now(),
        SystemTime::now() - Duration::from_secs(3600),
    ));
    shared.voice.wake();
    let start = Instant::now();
    while mic(&rig).looked.is_some() && start.elapsed() < crate::support::LIMIT {
        std::thread::sleep(BUSY);
    }
    assert!(mic(&rig).looked.is_none());
    is_off_because(&mut rig, OFF_AFTER_SLEEP);
}

#[test]
fn leaving_never_joins_a_busy_call_thread() {
    let (mut rig, _microphone) = talking();
    let (done, wait) = std::sync::mpsc::channel();
    let line = rig.call.line.as_mut().unwrap();
    line.thread = std::thread::spawn(move || {
        let _ = wait.recv_timeout(crate::support::LIMIT);
    });
    rig.set_hears_call(false);
    assert!(done.send(()).is_ok());
    assert!(!rig.call().microphone);
}

#[test]
fn a_stopped_output_pulls_fifty_frames_a_second_and_never_catches_up_in_a_burst() {
    let mut engine = moss_audio_engine::Engine::offline(Default::default(), 48_000.);
    let mut output = engine.take_voice_output().unwrap();
    let now = Instant::now();
    let mut next = now;
    assert!(time_to_pull(&mut next, output.wanted() > 0, now));
    output.push(&[0.; FRAME]);
    assert_eq!(output.wanted(), 0);
    assert!(!time_to_pull(&mut next, false, now + FRAME_TIME));
    let pulls = (0..200).filter(|i| {
        time_to_pull(
            &mut next,
            output.wanted() > 0,
            now + 5 * FRAME_TIME + *i * BUSY,
        )
    });
    assert_eq!(pulls.count(), 50);
    let later = now + Duration::from_secs(60);
    assert!(time_to_pull(&mut next, false, later));
    assert!(!time_to_pull(&mut next, false, later));
    assert!(time_to_pull(&mut next, true, later));
}

#[test]
fn a_missing_encoder_is_reported_when_someone_tries_to_speak() {
    let (mut rig, _microphone) = talking();
    let (shared, mut talk, _input, mut feed) = offline_talk(&rig);
    let voice: Vec<_> = (0..3 * FRAME)
        .map(|i| (i as f32 * 0.05).sin() * 0.3)
        .collect();
    feed.feed(&voice, 0);
    talk.send(&shared);
    assert_eq!(texts(&rig.tick()), [CANNOT_SEND]);
    assert!(rig.tick().notices.is_empty());
}

#[test]
fn whoever_stops_sharing_is_heard_no_longer_while_the_last_edits_go_out() {
    let (mut rig, _microphone) = talking();
    let shared = rig.call.line.as_ref().unwrap().shared.clone();
    rig.stop_sharing().unwrap();
    assert!(shared.stop.load(Acquire));
    assert!(!rig.call().microphone && rig.recording.talks_on().is_none());
    let notices = rig.notices().len();
    rig.tick();
    assert_eq!(rig.notices().len(), notices, "she knows why");
}

/// Anna shares on this Mac only, and Ben works beside her in another copy of Moss.
fn side_by_side() -> [Rig; 2] {
    let (mut a, mut b) = (Rig::new("Anna"), Rig::without_project("Ben"));
    a.share().unwrap();
    a.until("Anna can copy the invitation", |a| {
        a.sharing().status == crate::SharingStatus::Connected && a.sharing().unsent == 0
    });
    b.join(&a.sharing().invite.clone().unwrap());
    crate::support::until([&mut a, &mut b], "both are there", |rigs| {
        let online = |rig: &Rig| rig.people().iter().filter(|p| p.is_online).count();
        rigs.iter().all(|rig| online(rig) == 2)
    });
    [a, b]
}

#[test]
fn two_copies_of_moss_on_one_mac_never_join_a_call() {
    let mut rigs = side_by_side();
    let _microphones = rigs.each_mut().map(|rig| rig.use_offline_input(1));
    for rig in &mut rigs {
        rig.tick();
        assert!(rig.call.line.is_none(), "{:?} is in a call", rig.sharing());
        assert_eq!(rig.call().status, CallStatus::OnlyHere);
        assert!(rig.call().callers.is_empty());
        let error = rig.set_microphone(true).unwrap_err();
        assert_eq!(error.to_string(), ONLY_HERE);
        assert!(!rig.call().microphone);
        assert!(rig.recording.talks_on().is_none());
        assert!(rig.call.line.is_none());
        // Hearing the call is a wish for the next project shared through a server.
        rig.set_hears_call(false);
        rig.set_hears_call(true);
        rig.tick();
        assert!(rig.call.line.is_none());
        assert_eq!(rig.call().status, CallStatus::OnlyHere);
    }
    // Anna's copy of Moss runs the server, whatever an old entry in her settings says.
    let [anna, _] = &mut rigs;
    let invite = anna.sharing().invite.clone().unwrap();
    let (address, _) = invite["moss://".len()..].split_once('/').unwrap();
    let address: std::net::SocketAddr = address.parse().unwrap();
    let link = moss_sharing::ServerLink {
        address: address.into(),
        key: [1; 32],
    };
    anna.profile.add_server(link.into()).unwrap();
    anna.tick();
    assert!(anna.call.line.is_none());
    assert_eq!(anna.call().status, CallStatus::OnlyHere);
}

#[cfg(not(target_os = "macos"))]
mod linux {
    use super::*;
    use crate::SharingStatus;
    use crate::support::{TICK, until};

    #[test]
    fn speech_is_never_encoded_and_she_is_told_once() {
        let (mut rig, mut microphone) = talking();
        let voice: Vec<_> = (0..480).map(|i| (i as f32 * 0.05).sin() * 0.3).collect();
        let told = |rig: &Rig| rig.notices().iter().filter(|n| *n == CANNOT_SEND).count();
        let start = Instant::now();
        while told(&rig) == 0 {
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "{:?}",
                rig.notices()
            );
            microphone.feed(&voice, rig.host_time());
            rig.tick();
            std::thread::sleep(BUSY);
        }
        for _ in 0..50 {
            microphone.feed(&voice, rig.host_time());
            rig.tick();
            std::thread::sleep(BUSY);
        }
        assert_eq!(told(&rig), 1, "{:?}", rig.notices());
        assert!(rig.call().microphone);
    }

    #[test]
    fn a_real_microphone_stays_closed_and_the_click_says_why() {
        let mut rig = Rig::new("Anna");
        rig.use_server(&TestServer::start());
        let _microphone = rig.use_offline_input(1);
        rig.share().unwrap();
        rig.until("the call is there", |s| {
            s.call().status == CallStatus::Ready
        });
        // From here on as with a sound card. None is opened, because the input is there.
        rig.core.is_offline = false;
        let refused = rig.set_microphone(true).map_err(|error| error.to_string());
        let system = if cfg!(windows) { "Windows" } else { "Linux" };
        let why = format!("Voice calls are not available on {system} yet.");
        assert_eq!(refused, Err(why));
        assert!(!rig.call().microphone);
        assert_eq!(rig.recording.talks_on(), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn nobody_with_a_sound_card_is_in_a_call_that_they_cannot_hear() {
        let mut rig = Rig::new("Anna");
        rig.use_server(&TestServer::start());
        let _microphone = rig.use_offline_input(1);
        rig.share().unwrap();
        rig.until("the call is there", |s| {
            s.call().status == CallStatus::Ready
        });
        // As above, but nobody clicks the microphone.
        rig.core.is_offline = false;
        for hears_call in [true, false, true] {
            rig.set_hears_call(hears_call);
            rig.tick();
            assert!(rig.call.line.is_none(), "{hears_call}");
            assert_eq!(rig.call().status, CallStatus::Unavailable, "{hears_call}");
            assert_eq!(rig.call().status.problem(), Some(UNAVAILABLE));
            assert!(rig.call().callers.is_empty());
        }
        assert_eq!(UNAVAILABLE, Encoder::new().err().unwrap().to_string());
        assert_eq!(rig.recording.talks_on(), None);
    }

    #[test]
    fn what_another_says_arrives_and_is_never_played() {
        let (mut a, mut b) = (Rig::new("Anna"), Rig::without_project("Ben"));
        let server = TestServer::start();
        a.use_server(&server);
        b.use_server(&server);
        let _microphone = a.use_offline_input(1);
        a.share().unwrap();
        a.until("Anna can copy the invitation", |a| {
            a.sharing().status == SharingStatus::Connected && a.sharing().unsent == 0
        });
        b.join(&a.sharing().invite.clone().unwrap());
        a.set_microphone(true).unwrap();
        until([&mut a, &mut b], "Ben sees her microphone on", |[_, b]| {
            let call = b.call();
            call.status == CallStatus::Ready && call.callers.iter().any(|c| c.microphone)
        });
        let says = a.call.line.as_ref().unwrap().shared.clone();
        let hears = b.call.line.as_ref().unwrap().shared.clone();
        // Ben's own thread would take the frames first.
        hears.stop.store(true, Release);
        hears.voice.wake();
        let line = &b.call.line.as_ref().unwrap().thread;
        let start = Instant::now();
        while !line.is_finished() && start.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(BUSY);
        }
        hears.stop.store(false, Release);
        let mut engine = moss_audio_engine::Engine::offline(Default::default(), 48_000.);
        let mut talk = Talk::new(Arc::new(Mutex::new(engine.take_voice_output().unwrap())));

        let mut number = 0;
        let mut say = || {
            says.voice.say(number, vec![0x55; 120]);
            number += 1;
            std::thread::sleep(TICK);
        };
        let start = Instant::now();
        while hears.voice.hear().is_none() {
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "nothing came from Anna"
            );
            say();
        }
        for _ in 0..10 {
            say();
            talk.play(&hears, Instant::now());
        }

        assert!(talk.speakers.is_empty());
        assert!(lock(&hears.talking).is_empty());
    }
}
