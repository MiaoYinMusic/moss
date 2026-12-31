//! Test what a frozen track refuses, and how somebody freezes and unfreezes from the window.

use super::*;
use moss_project_model::{Automated, ChangeId, NewNote, SlotId, StackKind, UndoScope};
use moss_project_session::{Effect, FreezeState, Instrument, Offer};

use crate::commands::{FreezeChangedTracks, FreezeTrack, OpenAlternative, UnfreezeTrack};

/// Two tracks with a synthesizer and one region each.
struct Song<'a> {
    rig: Rig<'a>,
    tracks: [TrackId; 2],
    regions: [ClipId; 2],
}

const BASS: usize = 0;
const KEYS: usize = 1;

impl<'a> Song<'a> {
    fn new(cx: &'a mut TestAppContext) -> Self {
        let parts = support::Rig::without_project("freeze");
        let mut session = Session::create(&parts.song(), parts.setup()).unwrap();
        let song = ["Bass", "Keys"].map(|name| {
            let made = session.edit(|e| {
                let track = e.add_track(TrackKind::Instrument, name, None)?;
                let clip = e.add_midi_clip(track, 0, 4 * TICKS_PER_QUARTER, name)?;
                let source = e.project().clip(clip).unwrap().source;
                let note = NewNote {
                    hold: Default::default(),
                    start: 0,
                    length: 1000,
                    key: 48,
                    velocity: 90,
                };
                e.add_notes(source, &[note])?;
                Ok((track, clip))
            });
            let (track, clip) = made.unwrap();
            session.insert_instrument(track, Instrument::Synth).unwrap();
            (track, clip)
        });
        Self {
            rig: Rig::with(session, parts, cx),
            tracks: song.map(|it| it.0),
            regions: song.map(|it| it.1),
        }
    }

    fn frozen(cx: &'a mut TestAppContext) -> Self {
        let mut song = Self::new(cx);
        let tracks = song.tracks;
        song.change(|s| s.freeze_tracks(&tracks).unwrap());
        song.wait_for([FreezeState::Frozen; 2]);
        song
    }

    /// The first track is frozen, and has a curve for its fader and one for an effect.
    fn with_curves(cx: &'a mut TestAppContext) -> (Self, Automated) {
        let mut song = Self::new(cx);
        let track = song.tracks[BASS];
        let knob = song.change(|s| {
            let effect = s.insert_effect(track, Effect::Reverb, None).unwrap();
            let knob = Automated::Knob(effect, Effect::Reverb.parameters()[0].id);
            for of in [Automated::Volume(track), knob] {
                let points = [(0, 0.5), (8, 0.5), (10, 0.9)];
                let points = points.map(|(beat, value)| (beat * TICKS_PER_QUARTER, value));
                s.edit(|e| e.add_points(of, &points)).unwrap();
            }
            s.freeze_track(track).unwrap();
            knob
        });
        song.wait_for([FreezeState::Frozen, FreezeState::Live]);
        (song, knob)
    }

    /// The curve in the lane of the first track.
    fn show(&mut self, of: Automated) {
        let (track, timeline) = (self.tracks[BASS], self.rig.timeline.clone());
        timeline.update(self.rig.cx, |t, cx| {
            t.automation.is_shown = true;
            t.show_in_lane(track, 0, of, cx);
        });
        self.rig.frames();
    }

    fn change<R>(&mut self, change: impl FnOnce(&mut Session) -> R) -> R {
        let document = self.rig.document.clone();
        let result = document.update(self.rig.cx, |w, cx| w.with_session(cx, change));
        self.rig.tick();
        result
    }

    fn states(&self) -> [FreezeState; 2] {
        self.rig.cx.read(|cx| {
            let session = self.rig.document.read(cx).session();
            self.tracks.map(|track| session.freeze_state(track))
        })
    }

    fn wait_for(&mut self, states: [FreezeState; 2]) {
        let start = std::time::Instant::now();
        while self.states() != states {
            assert!(start.elapsed() < support::LIMIT, "{:?}", self.states());
            self.rig.tick();
            std::thread::sleep(Duration::from_millis(2));
        }
        self.rig.frames();
    }

    /// The text of the banner, and what its button does.
    fn banner(&self) -> Option<(String, Option<Offer>)> {
        self.rig.cx.read(|cx| {
            let notice = self.rig.document.read(cx).notices.banner()?;
            Some((notice.text.to_string(), notice.offer.clone()))
        })
    }

    fn dismiss(&mut self) {
        let document = self.rig.document.clone();
        document.update(self.rig.cx, Workspace::dismiss_notice);
    }

    fn select(&mut self, tracks: &[usize]) {
        for (n, &track) in tracks.iter().enumerate() {
            let shift = n > 0;
            self.rig.pick(
                track,
                Modifiers {
                    shift,
                    ..Default::default()
                },
            );
        }
        self.rig.frames();
    }

    /// What the menu of the selected tracks says about it.
    fn freeze_label(&mut self) -> Option<String> {
        let labels = self.rig.labels(Popup::Track);
        let mut found = labels.into_iter().filter(|label| label.contains("reeze"));
        let label = found.next();
        assert_eq!(found.next(), None);
        label
    }

    fn slot(&mut self, track: usize) -> SlotId {
        let track = self.tracks[track];
        self.rig.project(|p| p.instrument(track).unwrap().id)
    }

    /// In the region of a track, a quarter from its start.
    fn in_region(&mut self, track: usize) -> Point<Pixels> {
        let at = self.rig.at(TICKS_PER_QUARTER, track);
        point(at.x, self.rig.at(0, track).y)
    }
}

#[gpui::test]
fn a_refused_edit_offers_to_unfreeze_the_tracks_that_it_needs(cx: &mut TestAppContext) {
    let mut song = Song::frozen(cx);
    let (tracks, regions) = (song.tracks, song.regions);
    song.rig
        .cx
        .simulate_keystrokes(&crate::commands::pressed("cmd-a backspace"));
    assert_eq!(song.rig.project(|p| p.clips().count()), 2);
    let (text, offer) = song.banner().expect("it says why");
    assert_eq!(text, "“Bass” and “Keys” are frozen. Unfreeze them first.");
    assert_eq!(offer, Some(Offer::Unfreeze(tracks.to_vec())));
    assert_eq!(song.rig.selected().len(), regions.len(), "to try it again");

    song.rig.frames();
    song.rig.click_widget("unfreeze");
    assert_eq!(song.states(), [FreezeState::Live; 2]);
    assert_eq!(song.banner(), None);
    song.rig.press("backspace", false);
    assert_eq!(song.rig.project(|p| p.clips().count()), 0);
}

#[gpui::test]
fn a_notice_offers_only_what_is_left_to_do(cx: &mut TestAppContext) {
    let mut song = Song::frozen(cx);
    song.rig
        .cx
        .simulate_keystrokes(&crate::commands::pressed("cmd-a backspace"));
    song.rig.frames();
    assert!(song.rig.is_shown("unfreeze"));
    let tracks = song.tracks;
    song.change(|s| s.unfreeze_tracks(&tracks).unwrap());
    song.rig.frames();
    assert!(song.banner().is_some());
    assert!(!song.rig.is_shown("unfreeze"));
}

/// It was about the song that was open then, and the button would change the other one.
#[gpui::test]
fn a_message_offers_nothing_in_another_alternative(cx: &mut TestAppContext) {
    let mut song = Song::frozen(cx);
    song.change(|s| s.new_alternative("Slow").unwrap());
    song.wait_for([FreezeState::Frozen; 2]);
    song.rig.click_widget("side-messages");
    song.rig
        .cx
        .simulate_keystrokes(&crate::commands::pressed("cmd-a backspace"));
    song.rig.frames();
    assert!(song.rig.is_shown("message-unfreeze"));
    let main = OpenAlternative { id: ChangeId::MAIN };
    song.rig.cx.dispatch_action(main);
    song.wait_for([FreezeState::Frozen; 2]);
    assert!(song.rig.is_shown("messages"));
    assert!(!song.rig.is_shown("message-unfreeze"));
}

#[gpui::test]
fn nothing_is_frozen_again_once_an_undo_has_brought_the_files_back(cx: &mut TestAppContext) {
    let mut song = Song::frozen(cx);
    song.change(|s| s.edit(|e| e.set_tempo_of(None, moss_project_model::Bpm::new(90.).unwrap())))
        .unwrap();
    song.wait_for([FreezeState::Changed; 2]);
    assert!(song.rig.is_shown("freeze-again"));
    // By an agent. An own edit takes the message away.
    song.change(|s| s.undo(UndoScope::Everything).map(drop))
        .unwrap();
    song.wait_for([FreezeState::Frozen; 2]);
    assert!(song.banner().is_some());
    assert!(!song.rig.is_shown("freeze-again"));
}

#[gpui::test]
fn a_drag_on_a_frozen_track_ends_where_it_begins(cx: &mut TestAppContext) {
    let mut song = Song::frozen(cx);
    let from = song.in_region(BASS);
    let none = Modifiers::default();
    song.rig
        .cx
        .simulate_mouse_down(from, MouseButton::Left, none);
    // A click selects it all the same.
    song.rig
        .cx
        .simulate_mouse_move(from + point(px(2.), px(0.)), MouseButton::Left, none);
    assert_eq!(song.banner(), None);
    let step = |song: &mut Song, x: f32| {
        let to = from + point(px(x), px(0.));
        song.rig.cx.simulate_mouse_move(to, MouseButton::Left, none);
    };
    step(&mut song, 6.);
    let (text, _) = song.banner().expect("it says why at once");
    assert_eq!(text, "“Bass” is frozen. Unfreeze it first.");
    song.rig
        .timeline(|t| assert!(t.gesture.is_none() && t.preview.is_empty()));
    song.dismiss();
    step(&mut song, 60.);
    step(&mut song, 120.);
    let to = from + point(px(120.), px(0.));
    song.rig.cx.simulate_mouse_up(to, MouseButton::Left, none);
    assert_eq!(song.banner(), None, "once is enough");
    let bass = song.regions[BASS];
    assert_eq!(song.rig.clip(bass), (song.tracks[BASS], 0));
    assert_eq!(song.rig.selected(), [bass]);
}

#[gpui::test]
fn a_copy_leaves_a_frozen_track_as_it_is(cx: &mut TestAppContext) {
    let mut song = Song::frozen(cx);
    let keys = song.tracks[KEYS];
    song.change(|s| s.unfreeze_track(keys).unwrap());
    let (from, to) = (song.in_region(BASS), song.rig.at(20 * TICKS_PER_QUARTER, 1));
    let alt = Modifiers {
        alt: true,
        ..Default::default()
    };
    song.rig.drag_moves(from, to, alt);
    song.rig.cx.simulate_mouse_up(to, MouseButton::Left, alt);
    assert_eq!(song.banner(), None);
    assert_eq!(song.rig.project(|p| p.clips_on(keys).count()), 2);
    assert_eq!(song.states()[BASS], FreezeState::Frozen);
}

#[gpui::test]
fn curves_of_a_frozen_plug_in_are_refused_and_those_of_the_fader_are_not(cx: &mut TestAppContext) {
    let (mut song, knob) = Song::with_curves(cx);
    let track = song.tracks[BASS];
    for (of, is_refused) in [(Automated::Volume(track), false), (knob, true)] {
        song.show(of);
        let lane = song.rig.lanes(0)[0];
        assert_eq!(lane.of, of);
        let from = song.rig.on_curve(lane, 4 * TICKS_PER_QUARTER, 0.5);
        song.rig
            .drag_moves(from, from - point(px(0.), px(12.)), Modifiers::default());
        assert_eq!(song.banner().is_some(), is_refused, "{of:?}");
        song.rig.lift(from - point(px(0.), px(12.)));
        let moved = song
            .rig
            .project(|p| p.points(of)[..2].iter().any(|it| it.value != 0.5));
        assert_eq!(moved, !is_refused, "{of:?}");
    }
    assert_eq!(song.states()[BASS], FreezeState::Frozen);
}

#[gpui::test]
fn a_refused_cut_keeps_the_points_selected_and_the_clipboard(cx: &mut TestAppContext) {
    let (mut song, knob) = Song::with_curves(cx);
    song.show(knob);
    let lane = song.rig.lanes(0)[0];
    let end = song.rig.on_curve(lane, 10 * TICKS_PER_QUARTER, 0.9);
    song.rig.click(end);
    let point = song.rig.project(|p| p.points(knob)[2].id);
    let copied = vec![(0, 0.25, moss_project_model::Bend::STRAIGHT)];
    let timeline = song.rig.timeline.clone();
    timeline.update(song.rig.cx, |t, _| {
        assert!(t.automation.is_selected(knob, point));
        t.automation.copied = copied.clone();
    });
    song.rig.press("cmd-x", false);
    assert!(song.banner().is_some());
    song.rig.timeline(|t| {
        assert!(t.automation.is_selected(knob, point));
        assert_eq!(t.automation.copied, copied);
    });
    // The same if a double-click should delete it.
    song.dismiss();
    song.rig.double_click(end);
    assert!(song.banner().is_some());
    song.rig
        .timeline(|t| assert!(t.automation.is_selected(knob, point)));

    let track = song.tracks[BASS];
    song.change(|s| s.unfreeze_track(track).unwrap());
    song.rig.press("cmd-x", false);
    assert_eq!(song.rig.project(|p| p.points(knob).len()), 2);
    song.rig
        .timeline(|t| assert_eq!(t.automation.copied.len(), 1));
    song.rig
        .timeline(|t| assert_ne!(t.automation.copied, copied));
}

#[gpui::test]
fn all_tracks_that_have_changed_are_frozen_again_by_one_click(cx: &mut TestAppContext) {
    let mut song = Song::frozen(cx);
    // Nobody is asked before the tempo of the whole song changes.
    song.change(|s| s.edit(|e| e.set_tempo_of(None, moss_project_model::Bpm::new(90.).unwrap())))
        .unwrap();
    song.wait_for([FreezeState::Changed; 2]);
    let (_, offer) = song.banner().expect("it says that they play live again");
    assert_eq!(offer, Some(Offer::FreezeAgain));
    let document = song.rig.document.clone();
    let label = document.update(song.rig.cx, |w, _| w.offer_label(&Offer::FreezeAgain));
    assert_eq!(label, "Freeze 2 Tracks Again");
    song.rig.click_widget("freeze-again");
    song.wait_for([FreezeState::Frozen; 2]);
    assert!(!song.rig.is_shown("freeze-again"));
}

#[gpui::test]
fn the_menu_of_a_track_names_what_can_be_done(cx: &mut TestAppContext) {
    let mut song = Song::new(cx);
    song.select(&[BASS]);
    assert_eq!(song.freeze_label().as_deref(), Some("Freeze Track"));
    song.rig.choose(Popup::Track, "Freeze Track");
    song.wait_for([FreezeState::Frozen, FreezeState::Live]);
    assert_eq!(song.freeze_label().as_deref(), Some("Unfreeze Track"));
    song.select(&[BASS, KEYS]);
    assert_eq!(song.freeze_label().as_deref(), Some("Freeze Track"));
    song.rig.choose(Popup::Track, "Freeze Track");
    song.wait_for([FreezeState::Frozen; 2]);
    assert_eq!(song.freeze_label().as_deref(), Some("Unfreeze 2 Tracks"));
    song.change(|s| s.edit(|e| e.set_tempo_of(None, moss_project_model::Bpm::new(90.).unwrap())))
        .unwrap();
    assert_eq!(
        song.freeze_label().as_deref(),
        Some("Freeze 2 Tracks Again")
    );
    song.select(&[BASS]);
    assert_eq!(song.freeze_label().as_deref(), Some("Freeze Again"));
    song.select(&[BASS, KEYS]);
    let tracks = song.tracks;
    song.change(|s| s.unfreeze_tracks(&tracks).unwrap());
    assert_eq!(song.freeze_label().as_deref(), Some("Freeze 2 Tracks"));
    song.rig.press("shift-cmd-d", false);
    song.rig.click_and_draw("folder-stack");
    song.rig.click_widget("create-stack");
    let main = song.rig.selected_track();
    let kind = song.rig.project(|p| p.stack_kind(main));
    assert_eq!(kind, Some(StackKind::Folder));
    assert_eq!(song.freeze_label().as_deref(), Some("Freeze 2 Tracks"));
    song.rig.choose(Popup::Track, "Freeze 2 Tracks");
    song.wait_for([FreezeState::Frozen; 2]);
}

#[gpui::test]
fn the_menu_of_a_track_counts_only_what_it_will_freeze(cx: &mut TestAppContext) {
    let mut song = Song::new(cx);
    let bass = song.tracks[BASS];
    song.select(&[BASS, KEYS]);
    // Without a tick, so that it is still on its way.
    let document = song.rig.document.clone();
    document.update(song.rig.cx, |w, _| {
        w.session_mut().freeze_track(bass).unwrap();
    });
    assert_eq!(song.freeze_label().as_deref(), Some("Freeze Track"));
    song.select(&[BASS]);
    assert_eq!(song.freeze_label(), None);
    song.wait_for([FreezeState::Frozen, FreezeState::Live]);
    song.select(&[BASS, KEYS]);
    assert_eq!(song.freeze_label().as_deref(), Some("Freeze Track"));
}

/// An empty track has nothing to freeze, so it does not hide that the others can be unfrozen.
#[gpui::test]
fn the_menu_of_a_frozen_stack_offers_to_unfreeze_beside_an_empty_track(cx: &mut TestAppContext) {
    let mut song = Song::frozen(cx);
    let empty = song
        .change(|s| s.edit(|e| e.add_track(TrackKind::Instrument, "Empty", None)))
        .unwrap();
    song.rig.frames();
    song.select(&[KEYS, 2]);
    assert_eq!(song.freeze_label().as_deref(), Some("Unfreeze Track"));
    song.select(&[2]);
    assert_eq!(song.freeze_label().as_deref(), Some("Freeze Track"));

    let [bass, keys] = song.tracks;
    for kind in [StackKind::Folder, StackKind::Summing] {
        song.wait_for([FreezeState::Frozen; 2]);
        let stack = song
            .change(|s| s.create_track_stack(&[bass, keys, empty], kind, "Band", None))
            .unwrap();
        song.rig.frames();
        song.select(&[0]);
        assert_eq!(song.rig.selected_track(), stack);
        assert_eq!(song.freeze_label().as_deref(), Some("Unfreeze 2 Tracks"));
        song.rig.choose(Popup::Track, "Unfreeze 2 Tracks");
        assert_eq!(song.states(), [FreezeState::Live; 2]);
        assert_eq!(song.freeze_label().as_deref(), Some("Freeze 2 Tracks"));
        song.change(|s| {
            s.flatten_track_stack(stack).unwrap();
            s.freeze_tracks(&[bass, keys]).unwrap();
        });
    }
}

#[gpui::test]
fn the_freeze_command_renders_the_kept_trial(cx: &mut TestAppContext) {
    let mut song = Song::new(cx);
    let track = song.tracks[BASS];
    let slot = song.change(|s| {
        let slot = s.insert_effect(track, Effect::Gain, None).unwrap();
        let device = moss_project_session::FactoryDevice::Fx(Effect::Gain);
        s.turn_knobs(slot, &[(0, Some(-24.))]).unwrap();
        s.save_instrument_preset(slot, "Quiet", "", None, false)
            .unwrap();
        let preset = s.instrument_presets().named(device, "Quiet").unwrap();
        s.turn_knobs(slot, &[(0, Some(0.))]).unwrap();
        let live = s.project().freeze_key(track).unwrap();
        s.try_preset(slot, Some(&preset)).unwrap();
        assert_eq!(s.project().freeze_key(track), Some(live));
        slot
    });
    song.select(&[BASS]);
    song.rig.cx.dispatch_action(FreezeTrack);
    song.wait_for([FreezeState::Frozen, FreezeState::Live]);
    // The freeze is still valid with the quiet preset in the song.
    assert_eq!(song.rig.project(|p| p.slot(slot).unwrap().knobs[&0]), -24.);
    assert_eq!(song.states(), [FreezeState::Frozen, FreezeState::Live]);
}

#[gpui::test]
fn the_commands_freeze_the_selected_tracks(cx: &mut TestAppContext) {
    let mut song = Song::new(cx);
    song.select(&[BASS, KEYS]);
    song.rig.cx.dispatch_action(UnfreezeTrack);
    song.rig.cx.dispatch_action(FreezeChangedTracks);
    assert_eq!(song.states(), [FreezeState::Live; 2]);
    song.rig.cx.dispatch_action(FreezeTrack);
    song.wait_for([FreezeState::Frozen; 2]);
    song.select(&[KEYS]);
    song.rig.cx.dispatch_action(UnfreezeTrack);
    assert_eq!(song.states(), [FreezeState::Frozen, FreezeState::Live]);
}

#[gpui::test]
fn the_plug_ins_of_a_frozen_track_do_not_open(cx: &mut TestAppContext) {
    let mut song = Song::new(cx);
    let (slot, shell) = (song.slot(BASS), song.rig.shell.clone());
    shell.update(song.rig.cx, |s, cx| s.open_plugin(slot, cx));
    let open = |song: &Song| song.rig.cx.read(|cx| shell.read(cx).effects.slots(cx));
    assert_eq!(open(&song), [slot]);

    song.select(&[BASS]);
    song.rig.cx.dispatch_action(FreezeTrack);
    song.wait_for([FreezeState::Frozen, FreezeState::Live]);
    assert_eq!(open(&song), [], "no knob is left that does nothing");
    song.dismiss();
    shell.update(song.rig.cx, |s, cx| s.open_plugin(slot, cx));
    assert_eq!(open(&song), []);
    let (text, _) = song.banner().expect("it says why");
    assert_eq!(text, "“Bass” is frozen. Unfreeze it first.");
    song.rig.frames();
    song.rig.click_widget("unfreeze");
    shell.update(song.rig.cx, |s, cx| s.open_plugin(slot, cx));
    assert_eq!(open(&song), [slot]);
}

#[gpui::test]
fn a_notice_with_a_button_lies_between_the_panels(cx: &mut TestAppContext) {
    let mut song = Song::frozen(cx);
    for text in LONG_NOTICES {
        let offer = Offer::Unfreeze(song.tracks.to_vec());
        let notice = moss_project_session::Notice::offering(text, offer);
        notice_lies_over_the_tracks(&mut song.rig, &notice);
    }
}
