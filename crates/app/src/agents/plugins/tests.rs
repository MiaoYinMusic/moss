//! Check that agent plug-ins can be installed, recovered and removed.

use super::*;
use crate::presenters::support::{Rig, TempFolder};
use std::os::unix::fs::symlink;

fn folders() -> (TempFolder, Home, PathBuf) {
    let dir = TempFolder::new("profile-build");
    let base = dir.path().canonicalize().unwrap();
    let path = base.join("Gain.clap");
    fs::create_dir(&path).unwrap();
    fs::write(path.join("binary"), b"first").unwrap();
    let home = Home::open(base.join("profile/Plug-ins")).unwrap();
    (dir, home, path)
}

#[test]
fn only_bounded_bundles_outside_the_profile_are_copied() {
    let (_dir, home, path) = folders();
    assert_eq!(files::source(&path, &home.root).unwrap(), path);
    let inside = home.root.join("Bad.clap");
    fs::create_dir(&inside).unwrap();
    for bad in [
        Path::new("A.clap"),
        &inside,
        &path.join("binary"),
        path.parent().unwrap(),
    ] {
        assert!(files::source(bad, &home.root).is_err());
    }
    let link = path.join("link");
    symlink("binary", &link).unwrap();
    let stage = Stage::new(&home.root).unwrap();
    let dest = stage.0.join("Gain.clap");
    assert!(files::bundle(&path, Some(&dest), &AtomicBool::new(true)).is_err());
    assert!(!dest.exists());
    let hash = files::bundle(&path, Some(&dest), &AtomicBool::new(false)).unwrap();
    assert_eq!(
        hash,
        files::bundle(&dest, None, &AtomicBool::new(false)).unwrap()
    );
    assert_eq!(fs::read(dest.join("link")).unwrap(), b"first");
    fs::write(path.join("binary"), b"second").unwrap();
    assert_ne!(
        files::bundle(&path, None, &AtomicBool::new(false)).unwrap(),
        hash
    );
    symlink(&home.root, path.join("escape")).unwrap();
    assert!(files::bundle(&path, None, &AtomicBool::new(false)).is_err());
    fs::File::create(dest.join("huge"))
        .unwrap()
        .set_len(500_000_001)
        .unwrap();
    assert!(files::bundle(&dest, None, &AtomicBool::new(false)).is_err());
}

#[test]
#[cfg(target_os = "macos")]
fn quarantine_follows_the_bundle_and_its_executable() {
    use std::ffi::CString;
    let (_dir, home, path) = folders();
    let stage = Stage::new(&home.root).unwrap();
    let dest = stage.0.join("Gain.clap");
    let attr = c"com.apple.quarantine";
    let value = b"0081;65500000;MossTest;";
    for file in [&path, &path.join("binary")] {
        let name = CString::new(file.as_os_str().as_encoded_bytes()).unwrap();
        // SAFETY: names are terminated and value has the given length.
        let status = unsafe {
            libc::setxattr(
                name.as_ptr(),
                attr.as_ptr(),
                value.as_ptr().cast(),
                value.len(),
                0,
                0,
            )
        };
        assert_eq!(status, 0, "{}", io::Error::last_os_error());
    }
    files::bundle(&path, Some(&dest), &AtomicBool::new(false)).unwrap();
    for file in [&dest, &dest.join("binary")] {
        let name = CString::new(file.as_os_str().as_encoded_bytes()).unwrap();
        let mut bytes = [0; 64];
        // SAFETY: names are terminated and bytes is writable for its length.
        let n = unsafe {
            libc::getxattr(
                name.as_ptr(),
                attr.as_ptr(),
                bytes.as_mut_ptr().cast(),
                bytes.len(),
                0,
                0,
            )
        };
        assert_eq!(n, value.len() as isize, "{}", io::Error::last_os_error());
        assert_eq!(&bytes[..n as usize], value);
    }
}

fn record(origin: &Path, build: u64) -> Record {
    Record {
        origin: origin.into(),
        agent: "A".into(),
        allowed: ["A".into()].into(),
        when: 1,
        build,
        sha256: "01".repeat(32),
        classes: vec![Class {
            id: PluginId::clap("org.gain").to_string(),
            clap_id: "org.gain".into(),
            name: "Gain".into(),
            vendor: "Me".into(),
            version: "1".into(),
            categories: "Fx".into(),
        }],
    }
}

#[test]
fn swapping_the_directory_keeps_the_record_and_bundle_together_after_interruption() {
    let (_dir, home, path) = folders();
    let dest = record(&path, 1).folder(&home.root);
    for build in 1..=2 {
        let stage = Stage::new(&home.root).unwrap();
        let next = record(&path, build);
        fs::write(
            stage.0.join("record.json"),
            serde_json::to_vec(&next).unwrap(),
        )
        .unwrap();
        fs::create_dir(stage.0.join("Gain.clap")).unwrap();
        fs::write(stage.0.join("Gain.clap/code"), [build as u8]).unwrap();
        stage.publish(&dest).unwrap();
        if build == 2 {
            assert_eq!(fs::read(stage.0.join("Gain.clap/code")).unwrap(), [1]);
        }
        let reopened = Home::open(home.root.clone()).unwrap();
        assert_eq!(reopened.records[0].build, build);
        assert_eq!(
            fs::read(dest.join("Gain.clap/code")).unwrap(),
            [build as u8]
        );
        assert!(!stage.0.exists());
    }
    let interrupted = Stage::new(&home.root).unwrap();
    let reopened = Home::open(home.root.clone()).unwrap();
    assert!(!interrupted.0.exists());
    assert_eq!(reopened.records[0].build, 2);
    assert_eq!(reopened.resolve("org.gain").unwrap(), dest);
    assert_eq!(reopened.resolve("Gain").unwrap(), dest);
}

#[gpui::test]
fn consent_is_serial_and_decline_prevents_another_prompt_until_reset(
    cx: &mut gpui::TestAppContext,
) {
    let (_dir, home, path) = folders();
    let second = path.with_extension("vst3");
    fs::create_dir(&second).unwrap();
    let mut rig = Rig::new("Anna");
    let mut a = ActionRunner::new("A");
    let b = ActionRunner::with_shared("B", a.shared());
    let mut queue = Queue::default();
    cx.update(|cx| {
        cx.set_global(home);
        let first = json!({"action":"add","path":path});
        let other = json!({"action":"add","path":second});
        for _ in 0..2 {
            queue.call(&rig, &a, "A", &first, cx).unwrap();
        }
        queue.call(&rig, &b, "B", &first, cx).unwrap();
        for _ in 0..6 {
            queue.call(&rig, &a, "A", &other, cx).unwrap();
        }
        assert!(queue.call(&rig, &a, "A", &other, cx).is_err());
        let q = queue.tick(&mut rig, cx).unwrap();
        queue.access(3, true, cx);
        assert_eq!(queue.tick(&mut rig, cx), Some(q.clone()));
        assert_eq!(fs::read_dir(&cx.global::<Home>().root).unwrap().count(), 0);
        assert!(!queue.has_declines());
        queue.access(q.job, false, cx);
        assert!(queue.has_declines());
        assert!(queue.tick(&mut rig, cx).is_none());
        assert!(queue.tick(&mut rig, cx).is_none());
        for id in 1..=2 {
            assert!(
                a.job(&mut rig, id).unwrap()["error"]
                    .as_str()
                    .unwrap()
                    .contains("Declined")
            )
        }
        assert_eq!(queue.tick(&mut rig, cx).unwrap().agent, "B");
        queue.access(3, false, cx);
        queue.tick(&mut rig, cx);
        assert_eq!(queue.tick(&mut rig, cx).unwrap().path, second);
        queue.reconnect("A");
        assert_eq!(queue.refused.len(), 1);
        queue.retry();
        assert!(!queue.has_declines());
    });
}

#[test]
fn duplicate_ids_are_refused_and_sixteen_reports_fit_the_wire() {
    let (_dir, home, path) = folders();
    let infos = record(&path, 1).infos(&home.root);
    let p = &infos[0];
    assert!(validate(&infos, &[p.id].into()).is_err());
    assert!(validate(&[p.clone(), p.clone()], &BTreeSet::new()).is_err());
    let check = moss_plugin_host::Check {
        remarks: vec!["界".repeat(128); 1000],
        stderr: vec!["x".repeat(4096)],
        ..Default::default()
    };
    let mut report = result(p, &check);
    report["parameters"] = json!(vec![vec!["界".repeat(128); 4]; 40]);
    assert!(
        serde_json::to_vec(&vec![report; 16]).unwrap().len()
            < moss_actions::MAX_ANSWER_BYTES - 16384
    );
}

#[gpui::test]
fn only_an_approved_passing_build_reaches_the_catalogue(cx: &mut gpui::TestAppContext) {
    let (_dir, home, path) = folders();
    let mut rig = Rig::new("Anna");
    let mut desk = ActionRunner::new("A");
    let mut queue = Queue::default();
    cx.update(|cx| {
        let lib = PluginLibrary::open_with_scanner(
            home.root.parent().unwrap().join("cache"),
            vec![],
            |_| panic!("no scan"),
        )
        .unwrap();
        crate::settings::plugins_tab::share(lib, cx);
        cx.set_global(home);
        for job in 1..=3 {
            let args = json!({"action":"add","path":path});
            queue.call(&rig, &desk, "A", &args, cx).unwrap();
            if job == 1 {
                let ask = queue.tick(&mut rig, cx).unwrap();
                queue.access(ask.job, true, cx);
            }
            let r = queue.requests.front_mut().unwrap();
            let stage = Stage::new(&cx.global::<Home>().root).unwrap();
            let next = record(&path, job);
            if job > 1 {
                r.former.push(PluginId::clap("org.gain"));
            }
            r.tested = Some((
                Tested {
                    stage,
                    record: next,
                    answer: json!({"build":job}),
                    failed: job == 2,
                },
                Instant::now(),
            ));
            if job == 3 {
                assert!(desk.cancel(&mut rig, job));
            }
            assert!(queue.tick(&mut rig, cx).is_none());
            let reply = desk.job(&mut rig, job).unwrap();
            assert_eq!(reply["finished"], true);
            assert_eq!(reply["error"].is_string(), job != 1);
            let lib = crate::settings::plugins_tab::library(cx).unwrap();
            assert_eq!(lib.read(cx).profile[0].2, 1);
            assert_eq!(lib.read(cx).plugins()[0].name, "Gain");
            assert_eq!(cx.global::<Home>().look(&rig)["plugins"][0]["build"], 1);
        }
    });
}

#[test]
#[cfg(target_os = "linux")]
fn profile_records_are_not_offered_on_linux() {
    let (_dir, mut home, path) = folders();
    home.records.push(record(&path, 1));
    let mut lib =
        PluginLibrary::open_with_scanner(home.root.join("cache"), vec![], |_| panic!("no scan"))
            .unwrap();

    home.refresh(&mut lib);

    assert!(lib.profile.is_empty());
    assert!(lib.plugins().is_empty());
    assert!(lib.find(PluginId::clap("org.gain")).is_none());
}

#[test]
fn replacements_must_keep_every_former_id() {
    let (_dir, home, path) = folders();
    let gain = record(&path, 1).infos(&home.root).remove(0);
    let mut other = gain.clone();
    other.id = PluginId::clap("org.echo");
    other.clap_id = "org.echo".into();
    let both = [gain, other];
    for old in [&both[..1], &both[..]] {
        let error = keep_ids(old, &both[1..]).unwrap_err().to_string();
        assert!(error.contains("Gain (org.gain)") && error.contains("another path"));
    }
    keep_ids(&both[..1], &both).unwrap();
}

#[test]
fn damaged_records_can_be_replaced_without_hiding_other_bundles() {
    let (_dir, home, path) = folders();
    let broken = record(&path, 1);
    let dest = broken.folder(&home.root);
    fs::create_dir(&dest).unwrap();
    fs::write(dest.join("record.json"), []).unwrap();
    let publish = |r: &Record| {
        let stage = Stage::new(&home.root).unwrap();
        fs::create_dir(stage.0.join(r.origin.file_name().unwrap())).unwrap();
        fs::write(stage.0.join("record.json"), serde_json::to_vec(r).unwrap()).unwrap();
        stage.publish(&r.folder(&home.root)).unwrap();
    };
    publish(&record(&path.with_file_name("Other.clap"), 1));
    let reopened = Home::open(home.root.clone()).unwrap();
    assert_eq!(reopened.records.len(), 1);
    assert_eq!(reopened.skipped, [dest]);
    publish(&broken);
    let repaired = Home::open(home.root).unwrap();
    assert_eq!(repaired.records.len(), 2);
    assert!(repaired.skipped.is_empty());
}

#[test]
fn an_installed_id_is_reserved_except_for_its_existing_profile_build() {
    let (_dir, home, path) = folders();
    let mut p = record(&path, 1).infos(&home.root).remove(0);
    p.path = path.clone();
    let id = p.id;
    let mut lib = PluginLibrary::open_with_scanner(
        home.root.join("cache"),
        vec![path.parent().unwrap().into()],
        move |_| Ok(vec![p.clone()]),
    )
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    while lib.find(id).is_none() {
        assert!(Instant::now() < deadline);
        lib.poll();
        thread::sleep(Duration::from_millis(2));
    }
    assert!(reserved(&lib, &[]).contains(&id));
    assert!(!reserved(&lib, &[id]).contains(&id));
}

#[gpui::test]
fn consent_survives_a_failed_check_until_removal(cx: &mut gpui::TestAppContext) {
    let (_dir, home, path) = folders();
    let mut rig = Rig::new("Anna");
    let desk = ActionRunner::new("A");
    let mut queue = Queue::default();
    cx.update(|cx| {
        cx.set_global(home);
        let args = json!({"action":"add","path":path});
        queue.call(&rig, &desk, "A", &args, cx).unwrap();
        let q = queue.tick(&mut rig, cx).unwrap();
        assert_eq!(
            queue.requests[0].state.borrow()["waiting"],
            "The person must allow this in the Moss window."
        );
        queue.access(q.job, true, cx);
        // No library is open, so the first request fails before a record exists.
        assert!(queue.tick(&mut rig, cx).is_none());
        assert!(queue.requests.is_empty());
        queue.call(&rig, &desk, "A", &args, cx).unwrap();
        assert!(queue.tick(&mut rig, cx).is_none());
        let home = cx.global_mut::<Home>();
        assert!(home.allows(&q));
        assert!(!home.allows(&Question {
            agent: "B".into(),
            ..q.clone()
        }));
        home.records.push(record(&path, 1));
        home.forget(0);
        assert!(!home.allows(&q));
    });
}

#[test]
fn recording_and_bounce_restart_the_settings_timeout() {
    let mut state = json!({});
    let mut start = Instant::now();
    for (wait, message) in [
        (BuildWait::Recording, "The recording has to end first."),
        (BuildWait::Bounce, "A bounce has to end first."),
    ] {
        start -= Duration::from_secs(11);
        assert_eq!(
            prepare(&mut start, &mut state, |_| Err(wait)).unwrap(),
            None
        );
        assert_eq!(state["waiting"], message);
        assert_eq!(
            prepare(&mut start, &mut state, |give_up| {
                assert!(!give_up);
                Err(BuildWait::Settings("Gain on Bass".into()))
            })
            .unwrap(),
            None
        );
    }
    start -= Duration::from_secs(11);
    assert_eq!(
        prepare(&mut start, &mut state, |give_up| {
            assert!(give_up);
            Ok(2)
        })
        .unwrap(),
        Some(2)
    );
    let error = prepare(&mut start, &mut state, |_| {
        Err(BuildWait::Settings("Gain on Bass".into()))
    })
    .unwrap_err();
    assert!(error.contains("Gain on Bass") && error.contains("restart the plug-in in its slot"));
}

#[gpui::test]
fn cancellation_signals_the_worker_before_releasing_the_queue(cx: &mut gpui::TestAppContext) {
    let (_dir, home, path) = folders();
    let mut rig = Rig::new("Anna");
    let mut desk = ActionRunner::new("A");
    let mut queue = Queue::default();
    cx.update(|cx| {
        cx.set_global(home);
        for _ in 0..2 {
            queue
                .call(&rig, &desk, "A", &json!({"action":"add","path":path}), cx)
                .unwrap();
        }
        let (tx, rx) = mpsc::channel();
        queue.requests[0].worker = Some(rx);
        assert!(desk.cancel(&mut rig, 1));
        assert!(queue.tick(&mut rig, cx).is_none());
        assert!(queue.requests[0].cancelled.load(Ordering::Relaxed));
        assert_eq!(queue.requests.len(), 2);
        drop(tx);
        queue.tick(&mut rig, cx);
        assert_eq!(queue.tick(&mut rig, cx).unwrap().job, 2);
    });
}

#[test]
fn partial_sweeps_report_both_counts() {
    let (_dir, home, path) = folders();
    let p = record(&path, 1).infos(&home.root).remove(0);
    let answer = result(
        &p,
        &moss_plugin_host::Check {
            parameters_swept: 12,
            parameters_eligible: 250,
            ..Default::default()
        },
    );
    assert_eq!(answer["parameters_swept"], 12);
    assert_eq!(answer["parameters_eligible"], 250);
}

#[gpui::test]
fn nothing_is_removed_while_somebody_records(cx: &mut gpui::TestAppContext) {
    let (_dir, mut home, path) = folders();
    home.records.push(record(&path, 1));
    let mut rig = Rig::new("Anna");
    let (track, _) = rig.add_instrument("Keys");
    rig.select_track(Some(track));
    rig.record().unwrap();
    let mut queue = Queue::default();
    cx.update(|cx| {
        let plugin = home.records[0].classes[0].name.clone();
        cx.set_global(home);
        let args = json!({"action":"remove","plugin":plugin});
        let answer = queue.call(&rig, &ActionRunner::new("A"), "A", &args, cx);
        assert_eq!(answer.unwrap_err(), "The recording has to end first.");
        assert_eq!(cx.global::<Home>().records.len(), 1);
    });
}
