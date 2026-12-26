//! Test what a frozen track refuses, and how somebody freezes and unfreezes from the window.

use super::*;
use moss_project_model::{NewNote, StackKind};
use moss_project_session::{FreezeState, Instrument, Offer};

use crate::commands::{FreezeChangedTracks, FreezeTrack, UnfreezeTrack};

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
}

#[gpui::test]
fn a_refused_edit_offers_to_unfreeze_the_tracks_that_it_needs(cx: &mut TestAppContext) {
    let mut song = Song::frozen(cx);
    let (tracks, regions) = (song.tracks, song.regions);
    song.rig.cx.simulate_keystrokes("cmd-a backspace");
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
    song.rig.cx.simulate_keystrokes("cmd-a backspace");
    song.rig.frames();
    assert!(song.rig.is_shown("unfreeze"));
    let tracks = song.tracks;
    song.change(|s| s.unfreeze_tracks(&tracks).unwrap());
    song.rig.frames();
    assert!(song.banner().is_some());
    assert!(!song.rig.is_shown("unfreeze"));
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
    song.rig.click_widget("freeze-again");
    song.wait_for([FreezeState::Frozen; 2]);
    assert!(!song.rig.is_shown("freeze-again"));
}

#[gpui::test]
fn the_menu_of_a_track_names_what_can_be_done(cx: &mut TestAppContext) {
    let mut song = Song::new(cx);
    let about_freezing = |song: &mut Song| {
        let labels = song.rig.labels(Popup::Track);
        let mut found = labels.into_iter().filter(|label| label.contains("reeze"));
        let label = found.next();
        assert_eq!(found.next(), None);
        label
    };
    song.select(&[BASS]);
    assert_eq!(about_freezing(&mut song).as_deref(), Some("Freeze Track"));
    song.rig.choose(Popup::Track, "Freeze Track");
    song.wait_for([FreezeState::Frozen, FreezeState::Live]);
    assert_eq!(about_freezing(&mut song).as_deref(), Some("Unfreeze Track"));
    song.select(&[BASS, KEYS]);
    assert_eq!(about_freezing(&mut song).as_deref(), Some("Freeze Track"));
    song.rig.choose(Popup::Track, "Freeze Track");
    song.wait_for([FreezeState::Frozen; 2]);
    assert_eq!(
        about_freezing(&mut song).as_deref(),
        Some("Unfreeze 2 Tracks")
    );
    song.change(|s| s.edit(|e| e.set_tempo_of(None, moss_project_model::Bpm::new(90.).unwrap())))
        .unwrap();
    assert_eq!(about_freezing(&mut song).as_deref(), Some("Freeze Again"));
    let tracks = song.tracks;
    song.change(|s| s.unfreeze_tracks(&tracks).unwrap());
    assert_eq!(
        about_freezing(&mut song).as_deref(),
        Some("Freeze 2 Tracks")
    );
    song.rig.press("shift-cmd-d", false);
    song.rig.click_widget("folder-stack");
    let main = song.rig.selected_track();
    let kind = song.rig.project(|p| p.stack_kind(main));
    assert_eq!(kind, Some(StackKind::Folder));
    assert_eq!(
        about_freezing(&mut song).as_deref(),
        Some("Freeze 2 Tracks")
    );
    song.rig.choose(Popup::Track, "Freeze 2 Tracks");
    song.wait_for([FreezeState::Frozen; 2]);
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
