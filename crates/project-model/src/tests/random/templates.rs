//! A project that begins from a template of a random song is that song.

use super::*;
use crate::tests::project_folder::Scratch;
use crate::{NewPrint, Snapshot, SourceKind};

/// Everything that a project shows and plays, but not who did it or when.
fn shown(project: &Project) -> String {
    let tracks = project.strips_in_order();
    let takes = project.clips().map(|clip| {
        let of = |source| {
            let recording = project.recording(source).cloned();
            let midi = project.source(source).map(|s| match s.kind {
                SourceKind::Midi { signature, .. } => Some(signature),
                SourceKind::Recording(_) => None,
            });
            let events = project.events.get(&source).cloned();
            (
                recording,
                midi,
                events.unwrap_or_default(),
                project.flex(source),
            )
        };
        (
            project.takes_of(clip),
            project.sections(clip),
            project.sources_of(clip).map(of).collect::<Vec<_>>(),
            project
                .render_passes(clip)
                .into_iter()
                .map(|pass| {
                    let version = project.version_at(clip, pass);
                    let whole = project.whole_version(clip, pass);
                    (
                        version.map(|(v, fit)| (v.clone(), fit)),
                        whole.map(|(v, fit)| (v.clone(), fit)),
                    )
                })
                .collect::<Vec<_>>(),
        )
    });
    let mixer = tracks.iter().map(|track| {
        let prints = project.passages(track.id).into_iter().flat_map(|passage| {
            let segments = project.segments(track.id).into_iter();
            let prints = segments.map(|segment| {
                let exact = project.exact_print(&passage, &segment).cloned();
                let older = || project.older_print(&passage, &segment, |_| false, |_| true);
                (exact.is_none().then(older), exact)
            });
            prints.collect::<Vec<_>>()
        });
        (
            heard_on(project, track.id),
            project.midi_strips.get(&track.id),
            project
                .slots(track.id)
                .iter()
                .flat_map(|slot| project.sounds(slot.id))
                .collect::<Vec<_>>(),
            project.sends(track.id),
            project.groups_of(track.id).collect::<Vec<_>>(),
            project
                .automated(track.id)
                .into_iter()
                .map(|of| (of, project.points(of), project.curve(of).cloned()))
                .collect::<Vec<_>>(),
            prints.collect::<Vec<_>>(),
        )
    });
    let text = format!(
        "{:?}",
        (
            project.tempo_points().collect::<Vec<_>>(),
            (project.bars(), project.keys(), project.chords()),
            (project.markers(), &project.song_sections, &project.children),
            &project.groups.groups,
            mixer.collect::<Vec<_>>(),
            takes.collect::<Vec<_>>(),
            project.end,
        )
    );
    // One value in each line, so that the difference between two of them can be found.
    let mut shown = without(&text, "ChangeId(");
    shown = without(&shown, "PersonId(").replace("owner: Some()", "owner: None");
    shown.replace(", ", "\n")
}

/// The text without everything that begins like this, up to the next bracket.
fn without(text: &str, begin: &str) -> String {
    let mut parts = text.split(begin);
    let first = parts.next().unwrap_or_default().to_owned();
    parts.fold(first, |text, part| {
        text + part.split_once(')').expect("it ends").1
    })
}

fn print(e: &mut Editor) {
    let jobs = e
        .project()
        .print_jobs(e.me(), |_| true, |_| true, |_, _| false);
    for job in jobs {
        let print = NewPrint {
            file: FileHash(job.recipe),
            job,
            gain: 1.0,
            bpm: e.project().bpm(),
            frames: 48_000,
        };
        e.publish_print(&print).unwrap();
    }
}

fn assert_same(now: &Project, before: &Project, seed: u64) {
    let (now, before) = (shown(now), shown(before));
    let [now, before] = [&now, &before].map(|text| text.lines().collect::<Vec<_>>());
    let same = now.iter().zip(&before).take_while(|(a, b)| a == b).count();
    // With what comes before it, which says what it is about.
    let near =
        |lines: &[&str]| lines[same.saturating_sub(30)..lines.len().min(same + 3)].join(", ");
    assert_eq!(near(&now), near(&before), "seed {seed}");
}

#[test]
fn a_template_is_the_song_as_it_is_now() {
    let scratch = Scratch::new("random-templates");
    let seeds = std::env::var("MOSS_SEEDS")
        .ok()
        .and_then(|n| n.parse().ok());
    for seed in seed_range(seeds.unwrap_or(60)) {
        let mut session = Session::new(seed);
        session.run_with(|session, who| {
            let clips: Vec<_> = session.editors[who]
                .project()
                .clips()
                .map(|c| c.id)
                .collect();
            match (session.below(12), session.pick(&clips)) {
                (0, Some(clip)) => drop(session.editors[who].render(clip)),
                (1, _) => print(&mut session.editors[who]),
                _ => {}
            }
            session.act(who)
        });
        let e = &session.editors[0];
        let template = e.snapshot().unwrap();
        let path = scratch.0.join(format!("{seed}.moss"));
        fs::create_dir_all(scratch.0.join("files")).unwrap();
        let nothing = scratch.0.join("files");
        template
            .write(&path, "Template", "Template", &nothing, false)
            .unwrap();
        let song = scratch.0.join(format!("{seed} again.moss"));
        let again = Snapshot::read(&path, person(3).id).unwrap();
        again
            .write(&song, "Song", "New from Template", &nothing, false)
            .unwrap();
        let (again, repaired) = Editor::open(&song, person(3)).unwrap();
        assert_eq!(repaired, None);
        check(&again);
        assert_same(again.project(), e.project(), seed);
        assert_eq!(again.undo_label(UndoScope::Everything), None);
        // Nothing gets lost from one project to the next.
        let [first, second] = [&path, &song].map(|path| {
            let snapshot = Snapshot::read(path, person(2).id).unwrap();
            snapshot.into_writes()
        });
        assert_eq!(first, second);

        // Two people go on from here as in every other project.
        if seed % 4 == 0 {
            let mut session = Session::empty(SplitMix64(seed), 2);
            let begun = again.unsent().cloned().collect();
            session.editors[0] = again;
            // Every session has a number of its own, also in another project.
            session.editors[1] =
                Editor::with_session(person(1), 200 << 40, Clock::fixed(1_000_000));
            session.publish(0, begun);
            session.deliver(1, true);
            session.run();
        }
    }
}
