//! What the window remembers of alternatives that are not open.

use std::time::Instant;

use moss_media_files::{Format, write_wav};
use moss_project_model::ChangeId;

use super::*;
use crate::project_window::alternative_pictures::Known;

impl Rig<'_> {
    pub(super) fn known(&self, id: ChangeId) -> Option<Rc<Known>> {
        let shell = self.shell.clone();
        (self.cx).read(|cx| shell.read(cx).alternatives.read(cx).get(id).cloned())
    }

    fn known_tracks(&self) -> Vec<Option<usize>> {
        let all = self.alternatives().into_iter();
        all.map(|it| Some(self.known(it.id)?.picture.tracks))
            .collect()
    }

    fn add_audio_track(&mut self) {
        (self.document)
            .update(self.cx, |w, cx| {
                w.edit(cx, |e| e.add_track(TrackKind::Audio, "", None))
            })
            .unwrap();
        self.tick();
    }
}

#[gpui::test]
fn all_are_read_after_opening_and_then_only_the_one_that_was_left(cx: &mut TestAppContext) {
    let mut r = alternatives::song(&["Slow", "Short"], cx);
    assert_eq!(r.known_tracks(), [Some(1); 3]);
    let ids = r.alternatives().into_iter().map(|it| it.id);
    let ids: Vec<_> = ids.collect();
    let before: Vec<_> = ids.iter().map(|id| r.known(*id).unwrap()).collect();
    let is_same = |r: &Rig, i: usize| Rc::ptr_eq(&before[i], &r.known(ids[i]).unwrap());

    // It would be read for each edit.
    r.add_audio_track();
    assert!((0..3).all(|i| is_same(&r, i)));
    r.open_alternative(ids[1]);
    r.tick();
    assert_eq!([0, 1, 2].map(|i| is_same(&r, i)), [true, true, false]);
    assert_eq!(r.known_tracks(), [Some(1), Some(1), Some(2)]);

    // Somebody looks at the one that is open.
    r.add_audio_track();
    let shell = r.shell.clone();
    (shell.update(r.cx, |it, _| it.alternatives.clone())).update(r.cx, |it, _| it.want());
    r.tick();
    assert_eq!(r.known_tracks(), [Some(1), Some(2), Some(2)]);
    assert!(is_same(&r, 0));
}

#[gpui::test]
fn an_older_edit_that_arrives_late_changes_the_picture_when_somebody_looks(
    cx: &mut TestAppContext,
) {
    let mut r = alternatives::song(&["Slow"], cx);
    let slow = r.alternatives()[1].id;
    let mut ben = r.join_ben();
    ben.open_alternative(slow).unwrap();
    ben.edit(|e| e.add_track(TrackKind::Audio, "Bass", None))
        .unwrap();
    let older = ben.editor().last_change(slow);
    let last = r.document.update(r.cx, |w, cx| {
        w.edit(cx, |e| {
            e.set_clock_correction(120_000);
            e.add_track(TrackKind::Audio, "Choir", None)
        })
        .unwrap();
        w.session().editor().last_change(slow)
    });
    assert!(older < last);
    r.open_alternative(ChangeId::MAIN);
    r.tick();
    assert_eq!(r.known(slow).unwrap().picture.tracks, 2);

    let seen = ben.editor().seen();
    r.follow_ben(
        &mut ben,
        "the older edit is sent and received",
        |anna, ben| {
            ben.editor().seen() > seen
                && ben.editor().unsent().count() == 0
                && anna.editor().seen() == ben.editor().seen()
        },
    );
    assert_eq!(r.known(slow).unwrap().picture.tracks, 2);
    let latest = r
        .document
        .read_with(r.cx, |w, _| w.session().editor().last_change(slow));
    assert_eq!(latest, last);
    let pictures = r.shell(|shell| shell.alternatives.clone());
    pictures.update(r.cx, |it, _| it.want());
    r.tick();
    assert_eq!(r.known(slow).unwrap().picture.tracks, 3);
}

#[gpui::test]
fn a_song_without_alternatives_is_not_read(cx: &mut TestAppContext) {
    let mut r = alternatives::song(&[], cx);
    r.add_audio_track();
    assert!(r.known(ChangeId::MAIN).is_none());
    r.document.update(r.cx, |w, cx| {
        w.change(cx, |session| session.new_alternative("Slow"))
    });
    r.tick();
    assert_eq!(r.known_tracks(), [Some(2); 2]);
}

/// Nothing is decoded for a picture.
#[gpui::test]
fn a_region_has_a_wave_once_its_file_is_in_memory(cx: &mut TestAppContext) {
    let mut parts = support::Rig::new("window");
    let path = parts.folder().join("Voice.wav");
    write_wav(&path, &[0.5; 48_000], 48_000.0, 1, Format::Float32).unwrap();
    let slow = parts.new_alternative("Slow").unwrap();
    parts.import_audio(&path, None, 0).unwrap();
    parts.until("imported", |s| s.project().clips().len() == 1);
    parts.open_alternative(ChangeId::MAIN).unwrap();
    parts.close();
    let (session, _) = Session::open(&parts.song(), parts.setup()).unwrap();

    let mut r = Rig::with(session, parts, cx);
    r.tick();
    let has_wave = |r: &Rig| {
        let known = r.known(slow).unwrap();
        assert_eq!(known.waves.len(), 1);
        known.waves[0].iter().any(Option::is_some)
    };
    assert!(!has_wave(&r));
    // The open one begins to play it as well.
    (r.document).update(r.cx, |w, cx| {
        w.change(cx, |session| session.import_audio(&path, None, 0))
    });
    let started = Instant::now();
    while !has_wave(&r) {
        assert!(started.elapsed() < support::LIMIT);
        std::thread::sleep(Duration::from_millis(2));
        r.tick();
    }
}
