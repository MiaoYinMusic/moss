//! Test downloading and replacing Moss, with a `gh` that is a script and apps whose program is one.

use std::os::unix::fs::PermissionsExt;
use std::sync::atomic::{AtomicU32, Ordering};

use gpui::TestAppContext;

use super::*;
use crate::presenters::support::Rig;

const NEW: &str = "99.1.0";
/// The apps here are signed ad hoc, so only their name can be asked for.
const TEST_SIGNER: &str = "identifier \"com.example.moss-test\"";

/// A folder of its own, with an installed Moss in it.
pub struct Place(PathBuf);

impl Drop for Place {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn tool(program: &str, args: &[&str]) {
    let status = std::process::Command::new(program)
        .args(args)
        .status()
        .unwrap();
    assert!(status.success(), "{program} {args:?}");
}

fn write_program(path: &Path, script: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, format!("#!/bin/sh\n{script}\n")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn text(path: &Path) -> &str {
    path.to_str().unwrap()
}

impl Place {
    pub fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let name = format!(
            "moss-updates-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let place = Self(std::env::temp_dir().join(name));
        fs::create_dir_all(&place.0).unwrap();
        place.make_app("Applications/Moss.app", "0.0.1", "abc1234");
        place
    }

    fn make_app(&self, path: &str, version: &str, commit: &str) -> PathBuf {
        let program = format!("echo 'Moss {version} ({commit})'; echo 'macOS 14.0'");
        self.app_with_program(path, &program)
    }

    fn app_with_program(&self, path: &str, program: &str) -> PathBuf {
        let app = self.0.join(path);
        let _ = fs::remove_dir_all(&app);
        write_program(&app.join(PROGRAM), program);
        let info = "<?xml version=\"1.0\"?><plist version=\"1.0\"><dict>\
             <key>CFBundleExecutable</key><string>moss</string>\
             <key>CFBundleIdentifier</key><string>com.example.moss-test</string>\
             </dict></plist>";
        fs::write(app.join("Contents/Info.plist"), info).unwrap();
        tool("/usr/bin/codesign", &["--force", "--sign", "-", text(&app)]);
        app
    }

    fn installed(&self) -> Bundle {
        Bundle(self.0.join("Applications/Moss.app"))
    }

    /// GitHub has a Moss with the tag `tag`, whose app says that it is `says`.
    fn publish(&self, tag: &str, says: &str) -> Source {
        let app = self.make_app("release/Moss.app", says, "abc1234");
        self.publish_app(tag, &app)
    }

    fn publish_app(&self, tag: &str, app: &Path) -> Source {
        let zip = self.0.join("published.zip");
        let _ = fs::remove_file(&zip);
        tool(
            "/usr/bin/ditto",
            &["-c", "-k", "--keepParent", text(app), text(&zip)],
        );
        let digest = std::process::Command::new("/usr/bin/shasum")
            .args(["-a", "256", text(&zip)])
            .output()
            .unwrap();
        let digest = String::from_utf8(digest.stdout).unwrap();
        let digest = digest.split_whitespace().next().unwrap().to_owned();
        self.answer(&format!(
            "case \"$*\" in\n\
             *releases/latest*) echo latest >> '{log}'; printf '%s\\n' '{tag}' '7 sha256:{digest}' 'Louder.' '' 'Faster.' ;;\n\
             *releases/assets/7) echo file >> '{log}'; cat '{zip}' ;;\n\
             *) echo \"What is $*?\" >&2; exit 1 ;;\n\
             esac",
            log = self.0.join("log").display(),
            zip = zip.display(),
        ))
    }

    /// GitHub answers with this script.
    fn answer(&self, script: &str) -> Source {
        let gh = self.0.join("gh");
        write_program(&gh, script);
        Source {
            folder: self.0.join("profile/Updates"),
            gh: Some(gh),
            signer: TEST_SIGNER,
        }
    }

    /// Lets the open Moss find version 99.1.0, as [`install`] does for the real one.
    pub fn install(&self, cx: &mut App) {
        let source = self.publish("v99.1.0", NEW);
        cx.set_global(Updates::new(source, self.installed()));
    }

    pub fn stage_with_notes(&self, notes: &str, cx: &mut App) {
        let source = self.publish("v99.1.0", NEW);
        let mut release = source.newest().unwrap();
        release.notes = notes.to_owned();
        source.fetch(&release).unwrap();
        cx.set_global(Updates::new(source, self.installed()));
    }

    /// The newest release is older than any Moss that has this test in it.
    pub fn take_release_back(&self) {
        self.answer("printf '%s\\n' v0.0.1 '' ''");
    }

    pub fn replace_release(&self, version: &str) {
        let app = self.make_app("release/Moss.app", version, "def5678");
        self.publish_app(version, &app);
    }

    fn stage(&self) -> Source {
        let source = self.publish("v99.1.0", NEW);
        source.fetch(&source.newest().unwrap()).unwrap();
        source
    }

    /// What the installed app says about itself.
    pub fn installed_version(&self) -> String {
        says(&self.installed().0)
    }

    /// The options for the new Moss. Without them, the test does not open any.
    pub fn take_restart(cx: &mut App) -> Option<Vec<OsString>> {
        cx.global_mut::<Updates>().restart.take()
    }

    /// What was asked for so far.
    pub fn log(&self) -> Vec<String> {
        let log = fs::read_to_string(self.0.join("log")).unwrap_or_default();
        log.lines().map(str::to_owned).collect()
    }
}

/// What the app in this place says about itself.
fn says(app: &Path) -> String {
    // Without it, a real Moss would open.
    let output = std::process::Command::new(app.join(PROGRAM))
        .arg("--version")
        .output()
        .unwrap();
    let text = String::from_utf8(output.stdout).unwrap();
    text.lines().next().unwrap().to_owned()
}

#[test]
fn versions_are_numbers_and_not_words() {
    let version = |text| Version::parse(text).unwrap();
    assert!(version("v0.10.0") > version("0.9.12"));
    assert!(version("1.0.0") > version("0.99.99"));
    assert_eq!(version("v1.2.3").to_string(), "1.2.3");
    for wrong in ["", "1.2", "1.2.3.4", "1.2.x", "vv1.2.3", "1.2.3-beta"] {
        assert_eq!(Version::parse(wrong), None, "{wrong}");
    }
}

#[test]
fn a_release_is_downloaded_once_and_takes_the_place_of_the_old_one() {
    let place = Place::new();
    let source = place.publish("v99.1.0", NEW);
    let release = source.newest().unwrap();
    assert_eq!(release.version.to_string(), NEW);
    assert_eq!(release.notes, "Louder.\n\nFaster.");

    let staged = source.fetch(&release).unwrap();
    assert_eq!(source.staged().as_ref(), Some(&staged));
    assert_eq!(source.fetch(&release).as_ref(), Ok(&staged));
    assert_eq!(place.log(), ["latest", "file"], "one download is enough");

    let bundle = place.installed();
    assert_eq!(bundle.obstacle(), None);
    bundle.swap_with(&staged.app).unwrap();
    assert_eq!(says(&bundle.0), "Moss 99.1.0 (abc1234)");
    assert_eq!(says(&staged.app), "Moss 0.0.1 (abc1234)");
}

#[test]
fn a_damaged_download_is_not_used() {
    let place = Place::new();
    let source = place.publish("v99.1.0", NEW);
    let release = source.newest().unwrap();
    let zip = place.0.join("published.zip");
    let mut bytes = fs::read(&zip).unwrap();
    bytes[100] ^= 1;
    fs::write(&zip, bytes).unwrap();
    let problem = source.fetch(&release).unwrap_err();
    assert!(matches!(&problem, Problem::Passing(text) if text.contains("damaged")));
    assert_eq!(source.staged(), None);
}

#[test]
fn an_app_that_was_changed_or_is_another_version_is_not_used() {
    let place = Place::new();
    let source = place.publish("v99.1.0", "98.0.0");
    let problem = source.fetch(&source.newest().unwrap()).unwrap_err();
    assert!(problem.text().contains("another version"), "{problem:?}");
    assert_eq!(source.staged(), None);

    let app = place.make_app("release/Moss.app", NEW, "abc1234");
    fs::write(app.join("Contents/Info.plist"), "changed after signing").unwrap();
    let source = place.publish_app("v99.1.0", &app);
    let problem = source.fetch(&source.newest().unwrap()).unwrap_err();
    assert!(problem.text().contains("does not work"), "{problem:?}");
    assert_eq!(source.staged(), None);
}

/// An ad hoc signature with the right name is what everybody can make.
#[test]
fn an_app_that_somebody_else_has_signed_is_not_even_started() {
    let place = Place::new();
    let started = place.0.join("started");
    let program = format!("touch '{}'; echo 'Moss {NEW} (abc1234)'", started.display());
    let app = place.app_with_program("release/Moss.app", &program);
    let name = "com.miaoyinmusic.moss";
    let sign = ["--force", "--sign", "-", "--identifier", name, text(&app)];
    tool("/usr/bin/codesign", &sign);
    let mut source = place.publish_app("v99.1.0", &app);
    source.signer = SIGNER;
    let problem = source.fetch(&source.newest().unwrap()).unwrap_err();
    assert!(
        matches!(&problem, Problem::Lasting(text) if text.contains("not signed by the makers")),
        "{problem:?}"
    );
    assert_eq!(source.staged(), None);
    assert!(!started.exists());

    source.signer = "identifier \"com.miaoyinmusic.moss\"";
    source.fetch(&source.newest().unwrap()).unwrap();
    assert!(started.exists(), "nothing else was wrong with it");
}

#[gpui::test]
fn an_update_that_was_exchanged_after_the_download_is_not_installed(cx: &mut TestAppContext) {
    let place = Place::new();
    let mut updates = Updates::new(place.stage(), place.installed());
    updates.is_wanted = true;
    let app = updates.ready.as_ref().unwrap().app.clone();
    let sign = [
        "--force",
        "--sign",
        "-",
        "--identifier",
        "another",
        text(&app),
    ];
    tool("/usr/bin/codesign", &sign);
    cx.update(|cx| {
        cx.set_global(updates);
        at_quit(cx);
    });
    assert_eq!(place.installed_version(), "Moss 0.0.1 (abc1234)");
}

/// With MOSS_TEST_SIGNED_APP as the path of a Moss.app from `scripts/release.sh`.
#[test]
#[ignore = "needs a signed app"]
fn the_real_signature_is_accepted() {
    let app = PathBuf::from(std::env::var_os("MOSS_TEST_SIGNED_APP").unwrap());
    let place = Place::new();
    let version = says(&app);
    let version = version.split_whitespace().nth(1).unwrap();
    let mut source = place.publish_app(version, &app);
    source.signer = SIGNER;
    let staged = source.fetch(&source.newest().unwrap()).unwrap();
    source.check_again(&staged).unwrap();
}

#[test]
fn it_says_what_has_to_be_done_about_github() {
    let place = Place::new();
    let problem = |script: &str| place.answer(script).newest().unwrap_err();
    let lasting = |script: &str, hint: &str| match problem(script) {
        Problem::Lasting(text) => assert!(text.contains(hint), "{text}"),
        problem => panic!("{problem:?}"),
    };
    lasting(
        "echo 'To get started, run gh auth login' >&2; exit 4",
        "gh auth login",
    );
    lasting(
        "echo 'gh: Bad credentials (HTTP 401)' >&2; exit 1",
        "gh auth login",
    );
    lasting("echo 'gh: Not Found (HTTP 404)' >&2; exit 1", "/releases");
    lasting("echo nonsense", "does not understand");
    for script in [
        "echo 'dial tcp: no such host' >&2; exit 1",
        "echo 'gh: Server Error (HTTP 502)' >&2; exit 1",
        "kill -9 $$",
    ] {
        assert!(matches!(problem(script), Problem::Passing(_)), "{script}");
    }
    // A release that is still being made.
    let source = place.answer("printf '%s\\n' v99.1.0 '' ''");
    let problem = source.fetch(&source.newest().unwrap()).unwrap_err();
    assert!(problem.text().contains("without a file"), "{problem:?}");
}

#[test]
fn the_next_start_says_what_has_become_of_an_update() {
    let place = Place::new();
    let source = place.publish("v99.1.0", NEW);
    source.fetch(&source.newest().unwrap()).unwrap();

    // Moss was closed before it could be installed, or that has failed.
    fs::write(source.folder.join("problem.txt"), "No luck.").unwrap();
    let updates = Updates::new(source.clone(), place.installed());
    assert_eq!(updates.news, ["No luck."]);
    let updates = Updates::new(source.clone(), place.installed());
    assert!(updates.news.is_empty(), "it is said only once");
    assert_eq!(updates.ready.as_ref().unwrap().version.to_string(), NEW);

    // This is the new version.
    let current = Version::current().to_string();
    let source = place.publish(&current, &current);
    let staged = source.fetch(&source.newest().unwrap()).unwrap();
    updates.change_places(&staged).unwrap();
    let updates = Updates::new(source.clone(), place.installed());
    let news = format!("Moss was updated to version {current}.\nLouder.\n\nFaster.");
    assert_eq!(updates.news, [news]);
    assert!(updates.ready.is_none());
    assert!(!source.folder.exists(), "the old version is deleted");
}

#[test]
fn a_folder_of_somebody_else_is_an_obstacle() {
    let bundle = |path: &str| Bundle(path.into());
    let obstacle = bundle("/System/Applications/Chess.app").obstacle().unwrap();
    assert!(obstacle.contains("/System/Applications"), "{obstacle}");
    let obstacle = bundle("/private/var/folders/x/AppTranslocation/y/d/Moss.app").obstacle();
    assert!(obstacle.unwrap().contains("Applications folder"));
}

#[test]
fn a_download_interrupted_by_quitting_can_start_again() {
    let place = Place::new();
    let source = place.publish("v99.1.0", NEW);
    let release = source.newest().unwrap();
    // The previous gh still has the file open. It must not write into the new zip.
    let zip = source.folder.join("Moss.zip");
    let old = fs::File::create(&zip).unwrap();
    old.set_len(123).unwrap();
    fs::create_dir_all(source.folder.join("unpacked/Moss.app")).unwrap();
    let updates = Updates::new(source.clone(), place.installed());
    assert!(updates.ready.is_none());
    let staged = source.fetch(&release).unwrap();
    assert_eq!(old.metadata().unwrap().len(), 123);
    assert_eq!(says(&staged.app), "Moss 99.1.0 (abc1234)");
    assert_eq!(place.installed_version(), "Moss 0.0.1 (abc1234)");
}

#[test]
fn an_incomplete_record_is_never_an_offer() {
    let place = Place::new();
    let source = place.stage();
    let record = source.folder.join("ready.txt");
    for partial in ["", "99.1.0", "99.1.0\nabc"] {
        fs::create_dir_all(&source.folder).unwrap();
        fs::write(&record, partial).unwrap();
        let updates = Updates::new(source.clone(), place.installed());
        assert!(updates.ready.is_none(), "{partial:?}");
        assert!(updates.news.is_empty());
    }
    source.fetch(&source.newest().unwrap()).unwrap();
    assert_eq!(place.log(), ["latest", "file", "latest", "file"]);
}

#[test]
fn the_old_digest_does_not_accept_a_replacement_during_download() {
    let place = Place::new();
    let source = place.publish("v99.1.0", NEW);
    let first = source.newest().unwrap();
    place.publish("v99.2.0", "99.2.0");
    assert!(matches!(source.fetch(&first), Err(Problem::Passing(_))));
    assert_eq!(source.staged(), None);
    let second = source.fetch(&source.newest().unwrap()).unwrap();
    assert_eq!(says(&second.app), "Moss 99.2.0 (abc1234)");
}

#[test]
fn downloading_must_leave_projects_in_a_preexisting_updates_folder_alone() {
    let place = Place::new();
    let rig = Rig::without_project("Ann");
    let mut source = place.publish("v99.1.0", NEW);
    source.folder = rig.profile.folder().join("Updates");
    fs::create_dir(&source.folder).unwrap();
    let song = source.folder.join("Song.moss");
    moss_project_session::Session::create(&song, rig.setup())
        .unwrap()
        .close()
        .unwrap();
    let release = source.newest().unwrap();
    // Even a failed download must leave the project usable.
    fs::remove_file(place.0.join("published.zip")).unwrap();
    assert!(source.fetch(&release).is_err());
    assert!(
        song.join("changes.log").is_file(),
        "the project was deleted"
    );
    moss_project_session::Session::open(&song, rig.setup()).unwrap();
}

#[gpui::test]
fn losing_the_staged_executable_before_quit_keeps_the_working_app(cx: &mut TestAppContext) {
    let place = Place::new();
    let mut updates = Updates::new(place.stage(), place.installed());
    updates.is_wanted = true;
    let program = updates.ready.as_ref().unwrap().app.join(PROGRAM);
    fs::remove_file(program).unwrap();
    cx.update(|cx| {
        cx.set_global(updates);
        at_quit(cx);
    });
    assert!(
        place.installed().0.join(PROGRAM).is_file(),
        "the installed app cannot start"
    );
    assert_eq!(place.installed_version(), "Moss 0.0.1 (abc1234)");
}

#[gpui::test]
fn the_last_profile_to_quit_must_not_downgrade_the_first(cx: &mut TestAppContext) {
    let place = Place::new();
    let mut ann = Updates::new(place.stage(), place.installed());
    ann.is_wanted = true;
    let mut ben = place.publish("v99.2.0", "99.2.0");
    ben.folder = place.0.join("Ben/Updates");
    ben.fetch(&ben.newest().unwrap()).unwrap();
    let mut ben = Updates::new(ben, place.installed());
    ben.is_wanted = true;
    cx.update(|cx| {
        cx.set_global(ben);
        at_quit(cx);
        assert_eq!(place.installed_version(), "Moss 99.2.0 (abc1234)");
        cx.set_global(ann);
        at_quit(cx);
    });
    assert_eq!(place.installed_version(), "Moss 99.2.0 (abc1234)");
}

#[test]
fn a_new_tag_on_an_old_zip_does_not_pass_the_version_check() {
    let place = Place::new();
    let source = place.stage();
    let script = source.gh.as_ref().unwrap();
    let old = fs::read_to_string(script).unwrap();
    fs::write(script, old.replace("v99.1.0", "v99.2.0")).unwrap();
    let release = source.newest().unwrap();
    assert_eq!(release.version.to_string(), "99.2.0");
    assert!(source.fetch(&release).is_err());
}

#[test]
fn a_failed_newer_download_preserves_the_verified_update() {
    let place = Place::new();
    let source = place.stage();
    let good = source.staged().unwrap();
    place.publish("v99.2.0", "99.2.0");
    let release = source.newest().unwrap();
    place.answer("echo 'connection lost' >&2; exit 1");
    assert!(matches!(source.fetch(&release), Err(Problem::Passing(_))));
    assert_eq!(source.staged(), Some(good));
}

#[test]
fn a_disappearing_asset_is_not_a_missing_invitation() {
    let place = Place::new();
    let source = place.publish("v99.1.0", NEW);
    let release = source.newest().unwrap();
    place.answer("echo 'gh: Not Found (HTTP 404)' >&2; exit 1");
    let problem = source.fetch(&release).unwrap_err();
    assert!(!problem.text().contains("invitation"), "{problem:?}");
    assert!(matches!(problem, Problem::Passing(_)));
}

#[test]
fn a_gh_that_cannot_run_needs_attention() {
    let place = Place::new();
    let source = place.answer("exit 0");
    fs::set_permissions(
        source.gh.as_ref().unwrap(),
        fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    let problem = source.newest().unwrap_err();
    assert!(
        matches!(&problem, Problem::Lasting(text) if text.contains("gh")),
        "{problem:?}"
    );
}

#[gpui::test]
fn a_failed_swap_is_reported_and_can_be_retried(cx: &mut TestAppContext) {
    let place = Place::new();
    let source = place.stage();
    let mut updates = Updates::new(source.clone(), place.installed());
    updates.is_wanted = true;
    let installed = place.installed().0;
    let moved = place.0.join("Moved.app");
    fs::rename(&installed, &moved).unwrap();
    cx.update(|cx| {
        cx.set_global(updates);
        at_quit(cx);
    });
    assert_eq!(says(&moved), "Moss 0.0.1 (abc1234)");
    fs::rename(moved, installed).unwrap();
    let mut again = Updates::new(source, place.installed());
    assert!(again.news[0].contains("99.1.0 could not be installed"));
    again.is_wanted = true;
    cx.update(|cx| {
        cx.set_global(again);
        assert_eq!(take_news(cx).len(), 1);
        assert!(take_news(cx).is_empty());
        at_quit(cx);
    });
    assert_eq!(place.installed_version(), "Moss 99.1.0 (abc1234)");
    assert_eq!(place.log(), ["latest", "file"]);
}

#[gpui::test]
fn automatic_checks_say_a_lasting_problem_once_and_recover(cx: &mut TestAppContext) {
    let place = Place::new();
    let source = place.answer("exit 4");
    cx.update(|cx| cx.set_global(Updates::new(source, place.installed())));
    let news = || {
        cx.update(look);
        cx.run_until_parked();
        assert!(!cx.has_pending_prompt());
        cx.update(take_news)
    };
    assert!(news()[0].contains("gh auth login"));
    assert!(news().is_empty());
    place.answer("exit 1");
    assert!(news().is_empty());
    place.answer("printf '%s\\n' v0.0.1 '' ''");
    assert!(news().is_empty());
    place.answer("exit 4");
    assert!(news()[0].contains("gh auth login"));
}

#[test]
fn a_full_disk_does_not_mean_github_is_offline() {
    let place = Place::new();
    let source = place.publish("v99.1.0", NEW);
    let release = source.newest().unwrap();
    place.answer("printf 'partial'; echo 'write /dev/stdout: no space left on device' >&2; exit 1");
    let problem = source.fetch(&release).unwrap_err();
    assert_eq!(source.staged(), None);
    assert!(
        !problem.text().contains("GitHub could not be reached"),
        "{problem:?}"
    );
}

#[test]
fn an_older_copy_started_after_the_swap_must_not_offer_the_backup() {
    let place = Place::new();
    let source = place.stage();
    let staged = source.staged().unwrap();
    let updates = Updates::new(source.clone(), place.installed());
    updates.change_places(&staged).unwrap();
    assert_eq!(says(&staged.app), "Moss 0.0.1 (abc1234)");

    // The user starts another installation with the same profile before ever
    // starting the new one.
    let current = Version::current().to_string();
    let other = place.make_app("Other/Moss.app", &current, "abc1234");
    let updates = Updates::new(source, Bundle(other));
    assert!(updates.ready.is_none());
    assert!(updates.news.is_empty(), "nothing happened to this one");
}

/// With MOSS_TEST_OTHER_DISK as the path of a folder that is not on the disk with
/// the temporary files, such as a mounted disk image.
#[test]
#[ignore = "needs another disk"]
fn an_app_on_another_disk_is_replaced_too() {
    let place = Place::new();
    let disk = PathBuf::from(std::env::var_os("MOSS_TEST_OTHER_DISK").unwrap());
    let app = disk.join("Moss.app");
    let _ = fs::remove_dir_all(&app);
    tool("/usr/bin/ditto", &[text(&place.installed().0), text(&app)]);
    let source = place.stage();
    let updates = Updates::new(source.clone(), Bundle(app.clone()));
    updates.change_places(&source.staged().unwrap()).unwrap();
    assert_eq!(says(&app), "Moss 99.1.0 (abc1234)");
    tool("/usr/bin/codesign", &["--verify", "--strict", text(&app)]);
    assert!(!disk.join(".Moss update.app").exists());
}

#[test]
fn a_signed_app_that_prints_the_version_but_exits_unsuccessfully_is_rejected() {
    let place = Place::new();
    let app = place.app_with_program(
        "release/Moss.app",
        "test \"$1\" = --version || exit 2; echo 'Moss 99.1.0'; echo 'startup failed' >&2; exit 1",
    );
    let source = place.publish_app("v99.1.0", &app);
    let problem = source.fetch(&source.newest().unwrap()).unwrap_err();
    assert!(problem.text().contains("startup failed"), "{problem:?}");
    assert_eq!(source.staged(), None);
    assert_eq!(place.installed_version(), "Moss 0.0.1 (abc1234)");
}

#[test]
fn the_notes_for_0_2_7_are_plain_text_and_the_preview_ends_before_calls() {
    let markdown = "Talk to each other in a shared project, and cut, map and shape samples in the Sampler.

- **Calls:** click the microphone beside **Play together**. Wear headphones. Everybody needs 0.2.7, and so does the sharing server.
- **Sampler:** trim, zoom, and cut a loop into slices with their own keys. Drag the envelopes as curves, in the Synth too.
- **Drag preview:** a dragged file shows where it lands and how long it is.
- **Plug-ins:** Moss loads CLAP, and agents can write native plug-ins.

Moss 0.2.6 and 0.2.7 can work on a project together until it gets a CLAP plug-in.

**Calls**
- The microphone is off until you click it. Recordings, meters and bounces contain nothing of a call.
- The server stores no speech. There is no end-to-end encryption, so its owner could listen.
- This is the first version with calls. Please tell us how they sound with your microphone and headset.

**Sampler and Synth**
- Every sample that you drop gets its own key, and pressing it plays only that one. Start and End cannot cross any more.
- Slices come from transients, beats, equal parts or your own cuts, and each goes to a key.
- Classic, One Shot and Slice are tabs above the waveform.

**Plug-ins**
- Update everybody before you add a CLAP plug-in to a shared project. Older copies of Moss stop receiving changes then, say so, and go on after their update.
- Moss asks you before it adds a plug-in that an agent has written, and checks it in a separate process first.

**More**
- The keyboard of the Piano Roll shows the keys that you hold.
- Space and the other key commands work again right after you type in a field.
- A region with a missing or damaged recording is no longer silent after you convert it to the Sampler. Moss keeps it and names the recording.

The [guides](https://github.com/MiaoYinMusic/moss/tree/main/docs) are sorted anew, in English and Chinese.
";
    let expected = "Talk to each other in a shared project, and cut, map and shape samples in the Sampler.

• Calls: click the microphone beside Play together. Wear headphones. Everybody needs 0.2.7, and so does the sharing server.
• Sampler: trim, zoom, and cut a loop into slices with their own keys. Drag the envelopes as curves, in the Synth too.
• Drag preview: a dragged file shows where it lands and how long it is.
• Plug-ins: Moss loads CLAP, and agents can write native plug-ins.

Moss 0.2.6 and 0.2.7 can work on a project together until it gets a CLAP plug-in.

Calls
• The microphone is off until you click it. Recordings, meters and bounces contain nothing of a call.
• The server stores no speech. There is no end-to-end encryption, so its owner could listen.
• This is the first version with calls. Please tell us how they sound with your microphone and headset.

Sampler and Synth
• Every sample that you drop gets its own key, and pressing it plays only that one. Start and End cannot cross any more.
• Slices come from transients, beats, equal parts or your own cuts, and each goes to a key.
• Classic, One Shot and Slice are tabs above the waveform.

Plug-ins
• Update everybody before you add a CLAP plug-in to a shared project. Older copies of Moss stop receiving changes then, say so, and go on after their update.
• Moss asks you before it adds a plug-in that an agent has written, and checks it in a separate process first.

More
• The keyboard of the Piano Roll shows the keys that you hold.
• Space and the other key commands work again right after you type in a field.
• A region with a missing or damaged recording is no longer silent after you convert it to the Sampler. Moss keeps it and names the recording.

The guides are sorted anew, in English and Chinese.";
    assert_eq!(
        notes::preview(markdown, usize::MAX),
        (expected.into(), false)
    );
    let (text, shortened) = notes::preview(markdown, NOTES_SHOWN);
    assert!(!text.contains(['*', '`', '[', ']', '#']));
    assert_eq!(text, expected.split_once("\n\nCalls\n").unwrap().0);
    assert!(shortened);
    assert_eq!(
        buttons(shortened),
        ["Restart Now", "When I Quit", "Release Notes"]
    );
    assert_eq!(
        release::release_page(Version::parse("0.2.7").unwrap()),
        "https://github.com/MiaoYinMusic/moss/releases/tag/v0.2.7"
    );
}

#[test]
fn short_notes_keep_names_and_formulas_and_need_only_two_buttons() {
    let markdown = "## Changes ##\r\n<!-- a\ncomment -->\n\n\n* __Open__ `moss_server`\n+ _Try_ <b>my_file_1.wav</b>\n1. [*Read*](url) a*b*c and 2 * 3 * 4";
    let (text, shortened) = notes::preview(markdown, NOTES_SHOWN);
    assert_eq!(
        text,
        "Changes\n\n• Open moss_server\n• Try my_file_1.wav\n1. Read a*b*c and 2 * 3 * 4"
    );
    assert!(!text.contains(['`', '[', ']', '#', '…']));
    assert!(!shortened);
    assert_eq!(buttons(shortened), ["Restart Now", "When I Quit"]);
}

#[test]
fn a_list_item_and_its_heading_fit_together_or_are_left_out() {
    let notes = "New\n\n# Keys\n- Play";
    assert_eq!(
        notes::preview(notes, 16),
        ("New\n\nKeys\n• Play".into(), false)
    );
    assert_eq!(notes::preview(notes, 15), ("New".into(), true));
}

#[test]
fn long_lines_end_at_a_word_or_a_whole_character() {
    assert_eq!(
        notes::preview("One two three", 10),
        ("One two…".into(), true)
    );
    assert_eq!(
        notes::preview("更新\n说明", 5),
        ("更新\n说明".into(), false)
    );
    assert_eq!(notes::preview("- 更新说明", 5), ("• 更新…".into(), true));
    assert_eq!(notes::preview("更新\n说明", 4), ("更新".into(), true));
    assert_eq!(
        notes::preview("新的更新说明", 5),
        ("新的更新…".into(), true)
    );
}

#[test]
fn only_the_notice_shortens_the_recorded_notes_and_points_to_all_releases() {
    let place = Place::new();
    let current = Version::current().to_string();
    let source = place.publish(&current, &current);
    let mut release = source.newest().unwrap();
    release.notes = format!("**New**\n- Faster.\n{}", "More. ".repeat(100));
    source.fetch(&release).unwrap();
    source.mark_installed().unwrap();
    assert_eq!(source.installed().unwrap().notes, release.notes);
    let updates = Updates::new(source, place.installed());
    assert_eq!(
        updates.news,
        [format!(
            "Moss was updated to version {current}.\nNew\n• Faster.\nAll notes: github.com/MiaoYinMusic/moss/releases"
        )]
    );
}
