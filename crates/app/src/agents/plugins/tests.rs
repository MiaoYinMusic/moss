//! Check that agent plug-ins can be installed, recovered and removed.

use super::*;
use crate::presenters::support::{Rig, TempFolder};
use gpui::AppContext as _;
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
        keys: vec![],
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
        assert!(!queue.has_declines(cx));
        queue.access(q.job, false, cx);
        assert!(queue.has_declines(cx));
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
        queue.retry(cx);
        assert!(!queue.has_declines(cx));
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
    let mut desk = ActionRunner::new("A");
    let mut queue = Queue::default();
    cx.update(|cx| {
        cx.set_global(home);
        let args = json!({"action":"add","path":path});
        let added = queue.call(&rig, &desk, "A", &args, cx).unwrap();
        let key = added["key"].as_str().unwrap().to_owned();
        let q = queue.tick(&mut rig, cx).unwrap();
        assert_eq!(
            queue.requests[0].state.borrow()["waiting"],
            "The person must allow this in the Moss window."
        );
        queue.access(q.job, true, cx);
        // No library is open, so the first request fails before a record exists.
        assert!(queue.tick(&mut rig, cx).is_none());
        assert!(queue.requests.is_empty());
        let failed = desk.job(&mut rig, q.job).unwrap();
        assert!(failed["error"].as_str().unwrap().contains("library"));
        // Others with the same name may read the job, so it has no key.
        assert!(failed.get("key").is_none());
        let keyed = json!({"action":"add","path":path,"key":key});
        let again = queue.call(&rig, &desk, "A", &keyed, cx).unwrap();
        assert!(again.get("key").is_none());
        assert!(queue.tick(&mut rig, cx).is_none());
        let home = cx.global_mut::<Home>();
        assert!(home.allows(Some(&key), &path));
        assert!(!home.allows(None, &path));
        assert!(!home.allows(Some(&key), &path.with_extension("vst3")));
        home.records.push(record(&path, 1));
        home.forget(0);
        assert!(!home.allows(Some(&key), &path));
    });
}

#[gpui::test]
fn a_second_client_with_the_same_name_asks_for_itself(cx: &mut gpui::TestAppContext) {
    let (_dir, home, path) = folders();
    let mut rig = Rig::new("Anna");
    let mut first = ActionRunner::new("Codex");
    let mut second = ActionRunner::with_shared("Codex", first.shared());
    let mut queue = Queue::default();
    cx.update(|cx| {
        cx.set_global(home);
        let args = json!({"action":"add","path":path});
        let added = queue.call(&rig, &first, "Codex", &args, cx).unwrap();
        let key = added["key"].as_str().unwrap().to_owned();
        let asked = queue.tick(&mut rig, cx).unwrap();
        queue.answer(&asked, true, cx);
        queue.tick(&mut rig, cx);
        assert!(
            second
                .job(&mut rig, asked.job)
                .unwrap()
                .get("key")
                .is_none()
        );
        // The same name without the key has to ask for itself.
        let own = queue.call(&rig, &second, "Codex", &args, cx).unwrap();
        assert_ne!(own["key"], key);
        let again = queue.tick(&mut rig, cx).unwrap();
        assert_eq!((again.job, again.changed), (asked.job + 1, false));
        queue.answer(&again, false, cx);
        // A key that Moss never gave is no better. The name was declined.
        let mut wrong = args.clone();
        wrong["key"] = "0".repeat(32).into();
        queue.call(&rig, &second, "Codex", &wrong, cx).unwrap();
        assert!(queue.tick(&mut rig, cx).is_none());
        assert!(queue.tick(&mut rig, cx).is_none());
        for job in [asked.job + 1, asked.job + 2] {
            let error = &second.job(&mut rig, job).unwrap()["error"];
            assert!(error.as_str().unwrap().contains("Declined"));
        }
        // Declining the other one leaves the first alone.
        let keyed = json!({"action":"add","path":path,"key":key});
        queue.call(&rig, &first, "Codex", &keyed, cx).unwrap();
        assert!(queue.tick(&mut rig, cx).is_none());
        let reply = first.job(&mut rig, asked.job + 3).unwrap();
        assert!(!reply["error"].as_str().unwrap().contains("Declined"));
        // A key for one path counts for another only after the person allows it.
        let other = path.with_extension("vst3");
        fs::create_dir(&other).unwrap();
        let elsewhere = json!({"action":"add","path":other,"key":key});
        let added = queue.call(&rig, &first, "Codex", &elsewhere, cx).unwrap();
        assert!(added.get("key").is_none());
        let asked = queue.tick(&mut rig, cx).unwrap();
        assert_eq!(asked.path, other);
        queue.answer(&asked, true, cx);
        assert!(cx.global::<Home>().allows(Some(&key), &other));
    });
}

fn installed(home: &Path, path: &Path, keys: &[&str]) -> Record {
    let mut r = record(path, 1);
    r.sha256 = hex(&files::bundle(path, None, &AtomicBool::new(false)).unwrap());
    for key in keys {
        keep(&mut r.keys, key);
    }
    fs::create_dir(r.folder(home)).unwrap();
    fs::create_dir(r.bundle(home)).unwrap();
    for entry in fs::read_dir(path).unwrap() {
        let entry = entry.unwrap();
        fs::copy(entry.path(), r.bundle(home).join(entry.file_name())).unwrap();
    }
    fs::write(
        r.folder(home).join("record.json"),
        serde_json::to_vec(&r).unwrap(),
    )
    .unwrap();
    r
}

fn wait(mut check: Reply<()>) -> Result<(), PluginError> {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if let Poll::Ready(answer) = check.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
            return answer;
        }
        assert!(Instant::now() < deadline, "the check takes too long");
        thread::sleep(Duration::from_millis(1));
    }
}

/// What the person gets asked once the checks since the start are done.
fn asked_after_start(queue: &mut Queue, s: &mut Session, cx: &mut App) -> Option<Question> {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let asked = queue.changed(s, cx);
        if cx.global::<Home>().checks.is_empty() {
            return asked;
        }
        assert!(Instant::now() < deadline, "the checks take too long");
        thread::sleep(Duration::from_millis(1));
    }
}

/// Until Moss has hashed the files that the person allowed again.
fn allow_changed(queue: &mut Queue, asked: &Question, s: &mut Session, cx: &mut App) {
    queue.answer(asked, true, cx);
    assert!(queue.again.is_some());
    let deadline = Instant::now() + Duration::from_secs(30);
    while queue.again.is_some() {
        assert_eq!(queue.changed(s, cx), None, "asked while hashing");
        assert!(Instant::now() < deadline, "the hash takes too long");
        thread::sleep(Duration::from_millis(1));
    }
}

#[gpui::test]
fn only_the_files_that_the_person_allowed_load_without_a_question(cx: &mut gpui::TestAppContext) {
    let (_dir, home, path) = folders();
    let root = home.root.clone();
    let r = installed(&root, &path, &[]);
    let info = r.infos(&root).remove(0);
    let code = r.bundle(&root).join("binary");
    let mut rig = Rig::new("Anna");
    let mut queue = Queue::default();
    cx.update(|cx| {
        cx.set_global(Home::open(root.clone()).unwrap());
        assert_eq!(asked_after_start(&mut queue, &mut rig, cx), None);
        let guard = cx.global::<Home>().guard();
        // Only the profile's own builds are checked.
        let mut elsewhere = info.clone();
        elsewhere.path = path.clone();
        assert!(guard(&elsewhere).is_none());
        wait(guard(&info).unwrap()).unwrap();
        assert_eq!(queue.changed(&mut rig, cx), None);

        // A check that began earlier does not load it either, whatever it saw.
        let earlier = guard(&info).unwrap();
        fs::write(&code, b"other").unwrap();
        let Err(PluginError::NotAllowed(why)) = wait(guard(&info).unwrap()) else {
            panic!("a changed build must not load");
        };
        assert!(wait(earlier).is_err());
        assert!(why.contains("Gain changed since you allowed it"), "{why}");
        // Even if the person declined another client with the same name.
        queue.refused.insert(("A".into(), path.clone()));
        let asked = queue.changed(&mut rig, cx).unwrap();
        assert_eq!((asked.agent.as_str(), &asked.path), ("A", &path));
        assert!(asked.changed);
        // Until the person answers, it does not even look again.
        fs::write(&code, b"first").unwrap();
        assert!(wait(guard(&info).unwrap()).is_err());
        assert_eq!(
            cx.global::<Home>().look(&rig)["plugins"][0]["changed"],
            true
        );

        fs::write(&code, b"other").unwrap();
        allow_changed(&mut queue, &asked, &mut rig, cx);
        assert_eq!(queue.changed(&mut rig, cx), None);
        wait(guard(&info).unwrap()).unwrap();
        // Its slots start again, also those that failed with the files as before.
        assert_eq!(cx.global::<Home>().records[0].build, 2);
        // A check that began before a new build does not count for the new one.
        let before = guard(&info).unwrap();
        let home = cx.global_mut::<Home>();
        home.records[0].build += 1;
        home.remember();
        let Err(PluginError::NotAllowed(why)) = wait(before) else {
            panic!("an old check must not let the new build load");
        };
        assert!(why.contains("new build"), "{why}");
        assert_eq!(queue.changed(&mut rig, cx), None);
    });
    // The next start remembers what the person allowed, and sees the next change.
    let reopened = Home::open(root.clone()).unwrap();
    let hash = files::bundle(&r.bundle(&root), None, &AtomicBool::new(false)).unwrap();
    assert_eq!(reopened.records[0].sha256, hex(&hash));
    assert!(reopened.skipped.is_empty());
    fs::write(&code, b"third").unwrap();
    cx.update(|cx| {
        cx.set_global(Home::open(root.clone()).unwrap());
        let asked = asked_after_start(&mut queue, &mut rig, cx).unwrap();
        assert!(asked.changed);
        assert!(wait(cx.global::<Home>().guard()(&info).unwrap()).is_err());
        queue.answer(&asked, false, cx);
        assert_eq!(queue.changed(&mut rig, cx), None);
        assert!(queue.has_declines(cx));
        // The next project has a queue of its own, and does not ask either.
        queue = Queue::default();
        assert_eq!(queue.changed(&mut rig, cx), None);
        assert!(queue.has_declines(cx));
        queue.retry(cx);
        assert_eq!(queue.changed(&mut rig, cx), Some(asked.clone()));

        // A new build ends a decline, so the next change asks again.
        queue.answer(&asked, false, cx);
        let trust = cx.global::<Home>().trust.clone();
        trust.borrow_mut().blocked.remove(&path);
        assert_eq!(queue.changed(&mut rig, cx), None);
        assert!(!queue.has_declines(cx));
        // A click that comes too late changes nothing.
        queue.answer(&asked, false, cx);
        queue.answer(&asked, true, cx);
        assert!(!queue.has_declines(cx) && queue.again.is_none());
        trust
            .borrow_mut()
            .blocked
            .insert(path.clone(), Blocked::Changed);
        assert_eq!(queue.changed(&mut rig, cx), Some(asked.clone()));

        // Files that cannot be read are not allowed, and Settings → Plug-ins tells.
        fs::remove_dir_all(r.bundle(&root)).unwrap();
        queue.answer(&asked, true, cx);
        // A double click does not decline it.
        queue.answer(&asked, true, cx);
        let deadline = Instant::now() + Duration::from_secs(30);
        while queue.again.is_some() {
            assert_eq!(queue.changed(&mut rig, cx), None);
            assert!(Instant::now() < deadline, "the hash takes too long");
            thread::sleep(Duration::from_millis(1));
        }
        assert!(!queue.has_declines(cx));
        assert_eq!(cx.global::<Home>().skipped(), [r.folder(&root)]);
    });
}

#[gpui::test]
fn a_bundle_that_cannot_be_read_is_named_in_settings(cx: &mut gpui::TestAppContext) {
    let (_dir, home, path) = folders();
    let root = home.root.clone();
    let r = installed(&root, &path, &[]);
    let info = r.infos(&root).remove(0);
    let link = r.bundle(&root).join("outside");
    symlink(&path, &link).unwrap();
    let mut rig = Rig::new("Anna");
    let mut queue = Queue::default();
    let tab = cx.update(|cx| {
        let cache = root.parent().unwrap().join("cache");
        let lib = PluginLibrary::open_with_scanner(cache, vec![], |_| panic!("no scan")).unwrap();
        crate::settings::plugins_tab::share(lib, cx);
        cx.set_global(Home::open(root.clone()).unwrap());
        refresh(cx);
        cx.new(crate::settings::plugins_tab::PluginsTab::new)
    });
    cx.read(|cx| assert_eq!(tab.read(cx).shown()[0].0, "Ready"));
    // The check at the start finds it. There is nothing to ask, since Moss could not
    // record what the person allows.
    cx.update(|cx| {
        assert_eq!(asked_after_start(&mut queue, &mut rig, cx), None);
        assert_eq!(cx.global::<Home>().skipped(), [r.folder(&root)]);
        let entry = &cx.global::<Home>().look(&rig)["plugins"][0];
        assert_eq!(
            (&entry["changed"], &entry["unreadable"]),
            (&false.into(), &true.into())
        );
        let Err(PluginError::NotAllowed(why)) = wait(cx.global::<Home>().guard()(&info).unwrap())
        else {
            panic!("files that cannot be read must not load");
        };
        assert!(why.contains("could not check Gain") && why.contains("Settings → Plug-ins"));
    });
    cx.read(|cx| {
        let (state, detail) = tab.read(cx).shown()[0];
        assert_eq!(state, "Unreadable");
        assert!(detail.contains("add the original bundle again"));
    });
    // The next load looks again.
    fs::remove_file(link).unwrap();
    cx.update(|cx| {
        wait(cx.global::<Home>().guard()(&info).unwrap()).unwrap();
        assert_eq!(queue.changed(&mut rig, cx), None);
        assert!(cx.global::<Home>().skipped().is_empty());
    });
    cx.read(|cx| assert_eq!(tab.read(cx).shown()[0].0, "Ready"));
    // A changed one says where the person can answer, before and after a decline.
    fs::write(r.bundle(&root).join("binary"), b"other").unwrap();
    let mut asked = None;
    cx.update(|cx| {
        wait(cx.global::<Home>().guard()(&info).unwrap()).unwrap_err();
        asked = queue.changed(&mut rig, cx);
    });
    cx.read(|cx| {
        let (state, detail) = tab.read(cx).shown()[0];
        assert_eq!(state, "Changed");
        assert!(detail.contains("asks you about it in the window of a song"));
    });
    cx.update(|cx| {
        queue.answer(&asked.unwrap(), false, cx);
        queue.changed(&mut rig, cx);
    });
    cx.read(|cx| assert!(tab.read(cx).shown()[0].1.contains("Settings → Agents")));
}

/// The checks at the start end while only the start window is there.
#[gpui::test]
fn settings_tells_a_change_while_no_song_is_open(cx: &mut gpui::TestAppContext) {
    let (_dir, home, path) = folders();
    let root = home.root.clone();
    let r = installed(&root, &path, &[]);
    fs::write(r.bundle(&root).join("binary"), b"other").unwrap();
    let tab = cx.update(|cx| {
        let cache = root.parent().unwrap().join("cache");
        let lib = PluginLibrary::open_with_scanner(cache, vec![], |_| panic!("no scan")).unwrap();
        crate::settings::plugins_tab::share(lib, cx);
        cx.set_global(Home::open(root.clone()).unwrap());
        refresh(cx);
        cx.new(crate::settings::plugins_tab::PluginsTab::new)
    });
    let deadline = Instant::now() + Duration::from_secs(30);
    while cx.read(|cx| cx.global::<Home>().shown.is_empty()) {
        assert!(Instant::now() < deadline, "Settings does not hear of it");
        thread::sleep(Duration::from_millis(1));
        cx.executor().advance_clock(Duration::from_millis(100));
        cx.run_until_parked();
    }
    cx.read(|cx| {
        let shown = cx.global::<Home>().shown.get(&r.origin);
        assert_eq!(shown, Some(&Blocked::Changed));
        let rows = tab.read(cx).shown();
        // Moss lists no plug-ins of the profile outside of macOS yet.
        assert_eq!(rows.is_empty(), cfg!(not(target_os = "macos")));
        for (state, detail) in rows {
            assert_eq!(state, "Changed");
            assert!(detail.contains("in the window of a song"), "{detail}");
        }
    });
    // The question still comes, once a song is open.
    let mut rig = Rig::new("Anna");
    let asked = cx.update(|cx| Queue::default().changed(&mut rig, cx));
    assert!(asked.is_some_and(|question| question.changed));
}

#[gpui::test]
fn allow_goes_on_when_the_build_it_waits_for_is_cancelled(cx: &mut gpui::TestAppContext) {
    let (_dir, home, path) = folders();
    let root = home.root.clone();
    let r = installed(&root, &path, &["secret"]);
    fs::write(r.bundle(&root).join("binary"), b"other").unwrap();
    let mut rig = Rig::new("Anna");
    let mut desk = ActionRunner::new("A");
    let mut queue = Queue::default();
    cx.update(|cx| {
        cx.set_global(Home::open(root.clone()).unwrap());
        let asked = asked_after_start(&mut queue, &mut rig, cx).unwrap();
        let args = json!({"action":"add","path":path,"key":"secret"});
        let added = queue.call(&rig, &desk, "A", &args, cx).unwrap();
        // It is being checked, for as long as `_tx` lives.
        let (_tx, rx) = mpsc::channel();
        queue.requests[0].worker = Some(rx);
        queue.answer(&asked, true, cx);
        let deadline = Instant::now() + Duration::from_secs(30);
        while queue.again.as_ref().unwrap().hash.is_none() {
            assert_eq!(queue.changed(&mut rig, cx), None);
            assert!(Instant::now() < deadline, "the hash takes too long");
            thread::sleep(Duration::from_millis(1));
        }
        // The time for saving settings begins only after the build.
        queue.again.as_mut().unwrap().start -= Duration::from_secs(11);
        assert_eq!(queue.changed(&mut rig, cx), None);
        let again = queue.again.as_ref().expect("the build may still arrive");
        assert!(again.start.elapsed() < Duration::from_secs(10));
        // Agents are switched off. Nobody takes the request from the queue.
        queue.cancel_active();
        assert!(desk.cancel(&mut rig, added["job"].as_u64().unwrap()));
        assert_eq!(queue.changed(&mut rig, cx), None);
        assert!(
            queue.again.is_none(),
            "it waits for a build that never comes"
        );
        assert_eq!(queue.requests.len(), 1);
        assert_eq!(cx.global::<Home>().records[0].build, 2);
        let info = r.infos(&root).remove(0);
        wait(cx.global::<Home>().guard()(&info).unwrap()).unwrap();
    });
}

#[gpui::test]
fn a_build_queued_with_the_new_key_needs_no_answer_of_its_own(cx: &mut gpui::TestAppContext) {
    let (_dir, home, path) = folders();
    let mut rig = Rig::new("Anna");
    let mut desk = ActionRunner::new("A");
    let mut queue = Queue::default();
    cx.update(|cx| {
        cx.set_global(home);
        // First declined, then allowed.
        for yes in [false, true] {
            queue.retry(cx);
            let args = json!({"action":"add","path":path});
            let first = queue.call(&rig, &desk, "A", &args, cx).unwrap();
            let key = first["key"].as_str().unwrap().to_owned();
            // The person has not answered yet when the next builds arrive.
            let keyed = json!({"action":"add","path":path,"key":key});
            let next = [(); 2].map(|()| queue.call(&rig, &desk, "A", &keyed, cx).unwrap());
            assert!(next.iter().all(|answer| answer.get("key").is_none()));
            let asked = queue.tick(&mut rig, cx).unwrap();
            queue.answer(&asked, yes, cx);
            while !queue.requests.is_empty() {
                assert_eq!(queue.tick(&mut rig, cx), None, "asked twice");
            }
            assert_eq!(cx.global::<Home>().allows(Some(&key), &path), yes);
            for answer in [&first, &next[0], &next[1]] {
                let job = answer["job"].as_u64().unwrap();
                let error = desk.job(&mut rig, job).unwrap()["error"].to_string();
                // An allowed one gets as far as the library, which is not open here.
                assert!(error.contains(if yes { "library" } else { "Declined" }));
            }
        }
    });
}

#[gpui::test]
fn an_agent_allowed_by_an_older_moss_asks_once_more(cx: &mut gpui::TestAppContext) {
    let (_dir, home, path) = folders();
    let root = home.root.clone();
    let r = installed(&root, &path, &[]);
    // Moss 0.2.8 wrote names only.
    let mut old = serde_json::to_value(&r).unwrap();
    old.as_object_mut().unwrap().remove("keys");
    fs::write(r.folder(&root).join("record.json"), old.to_string()).unwrap();
    let mut rig = Rig::new("Anna");
    let desk = ActionRunner::new("A");
    let mut queue = Queue::default();
    cx.update(|cx| {
        let home = Home::open(root.clone()).unwrap();
        assert!(home.skipped.is_empty() && home.records[0].keys.is_empty());
        cx.set_global(home);
        assert_eq!(asked_after_start(&mut queue, &mut rig, cx), None);
        let args = json!({"action":"add","path":path});
        let added = queue.call(&rig, &desk, "A", &args, cx).unwrap();
        let key = added["key"].as_str().unwrap().to_owned();
        let asked = queue.tick(&mut rig, cx).unwrap();
        assert!(!asked.changed);
        queue.answer(&asked, true, cx);
        queue.tick(&mut rig, cx);
        let keyed = json!({"action":"add","path":path,"key":key});
        queue.call(&rig, &desk, "A", &keyed, cx).unwrap();
        assert!(queue.tick(&mut rig, cx).is_none());
    });
    // A record of this version keeps the key over a restart, but not the key itself.
    let echo = path.with_file_name("Echo.clap");
    fs::create_dir(&echo).unwrap();
    fs::write(echo.join("binary"), b"echo").unwrap();
    let mut r = installed(&root, &echo, &["secret"]);
    let saved = fs::read_to_string(r.folder(&root).join("record.json")).unwrap();
    assert!(!saved.contains("secret") && saved.contains(&digest("secret")));
    let reopened = Home::open(root).unwrap();
    assert!(reopened.allows(Some("secret"), &r.origin));
    assert!(!reopened.allows(Some("other"), &r.origin));
    for n in 0..9 {
        keep(&mut r.keys, &n.to_string());
    }
    assert_eq!(r.keys.len(), 8);
    assert_eq!(r.keys.last(), Some(&digest("8")));
}

#[test]
fn recording_and_bounce_restart_the_settings_timeout() {
    let mut state = json!({});
    let mut start = Instant::now();
    for (wait, message) in [
        (BuildWait::Recording, "The recording has to end first."),
        (BuildWait::Bounce, "A bounce or freeze has to end first."),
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
