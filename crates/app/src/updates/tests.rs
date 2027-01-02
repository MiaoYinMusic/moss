//! Test downloading and replacing Moss, with a GitHub on this Mac and apps whose program is a script.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

use gpui::TestAppContext;
use moss_sharing::{TlsOptions, test_relay::Relay};
use reqwest::blocking::{ClientBuilder, RequestBuilder};
use serde_json::json;

use super::release::Limit;
use super::*;
use crate::presenters::support::Rig;

const NEW: &str = "99.1.0";
const LATEST: &str = "/repos/MiaoYinMusic/moss/releases/latest";
const ASSET: &str = "/repos/MiaoYinMusic/moss/releases/assets/7";
/// GitHub keeps the files somewhere else, and says where.
const FILE: &str = "/storage/published.zip";
/// The apps here are signed ad hoc, so only their name can be asked for.
const TEST_SIGNER: &str = "identifier \"com.example.moss-test\"";

/// How to reach a [`GitHub`].
#[derive(Clone)]
pub struct Server {
    address: String,
    tls: TlsOptions,
}

impl Server {
    pub fn request(&self, client: ClientBuilder, page: &str) -> reqwest::Result<RequestBuilder> {
        // This Mac may have a proxy, which does not know the server.
        let mut client = client.no_proxy();
        if let Some((name, address)) = &self.tls.resolve {
            client = client.resolve(name, *address);
        }
        if let Some(root) = &self.tls.extra_root_pem {
            client = client.tls_certs_merge([reqwest::Certificate::from_pem(root)?]);
        }
        Ok(client.build()?.get(format!("{}/{page}", self.address)))
    }
}

#[derive(Default)]
struct Pages {
    /// The whole answer for each path. GitHub does not have the others.
    answers: HashMap<String, Vec<u8>>,
    /// What was asked for, with the headers.
    requests: Vec<String>,
    /// Sends one byte after the other.
    is_slow: bool,
    is_closed: bool,
}

/// The part of GitHub that Moss talks to, on 127.0.0.1. It speaks TLS through the
/// relay of the sharing tests.
struct GitHub {
    relay: Relay,
    behind: SocketAddr,
    pages: Arc<Mutex<Pages>>,
}

impl GitHub {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let behind = listener.local_addr().unwrap();
        let pages = Arc::<Mutex<Pages>>::default();
        let served = pages.clone();
        thread::spawn(move || {
            for stream in listener.incoming() {
                if served.lock().unwrap().is_closed {
                    break;
                }
                // Moss may go away at any time.
                let _ = serve(stream.unwrap(), &served);
            }
        });
        Self {
            relay: Relay::start(behind, false),
            behind,
            pages,
        }
    }

    fn address(&self) -> String {
        format!("https://{}", self.relay.address())
    }

    fn server(&self) -> Server {
        Server {
            address: self.address(),
            tls: self.relay.options(),
        }
    }
}

impl Drop for GitHub {
    fn drop(&mut self) {
        self.pages.lock().unwrap().is_closed = true;
        let _ = TcpStream::connect(self.behind);
    }
}

fn serve(mut stream: TcpStream, pages: &Mutex<Pages>) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(3)))?;
    let mut request = Vec::new();
    let mut byte = [0];
    while !request.ends_with(b"\r\n\r\n") {
        stream.read_exact(&mut byte)?;
        request.push(byte[0]);
    }
    let request = String::from_utf8(request).unwrap();
    let path = request.split(' ').nth(1).unwrap().to_owned();
    let (answer, is_slow) = {
        let mut pages = pages.lock().unwrap();
        pages.requests.push(request);
        let answer = pages.answers.get(&path).cloned();
        let missing = || http("404 Not Found", "", b"{\"message\": \"Not Found\"}");
        (answer.unwrap_or_else(missing), pages.is_slow)
    };
    if !is_slow {
        return stream.write_all(&answer);
    }
    for byte in answer {
        stream.write_all(&[byte])?;
        thread::sleep(Duration::from_millis(5));
    }
    Ok(())
}

/// `headers` has a line end after each one.
fn http(status: &str, headers: &str, body: &[u8]) -> Vec<u8> {
    let head = format!(
        "HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    [head.as_bytes(), body].concat()
}

fn ok(body: &[u8]) -> Vec<u8> {
    http("200 OK", "", body)
}

/// What GitHub says about a release, without the parts that Moss does not read.
fn release(tag: &str, digest: Option<&str>) -> Vec<u8> {
    let version = tag.trim_start_matches('v');
    let file = |id: u32, name: String| {
        json!({
            "id": id,
            "name": name,
            "state": "uploaded",
            "digest": digest.map(|digest| format!("sha256:{digest}")),
        })
    };
    let answer = json!({
        "tag_name": tag,
        "draft": false,
        "body": "Louder.\r\n\r\nFaster.\r\n",
        "assets": [
            file(6, format!("Moss-{version}-x86_64.zip")),
            file(7, format!("Moss-{version}-arm64.zip")),
        ],
    });
    ok(answer.to_string().as_bytes())
}

/// A folder of its own, with an installed Moss in it.
pub struct Place(PathBuf, GitHub);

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
    #[cfg(unix)]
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
        let place = Self(std::env::temp_dir().join(name), GitHub::start());
        // An earlier process with the same number may have left one behind.
        let _ = fs::remove_dir_all(&place.0);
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
        self.answer(LATEST, release(tag, Some(&digest)));
        let there = format!("Location: {}{FILE}\r\n", self.1.address());
        self.answer(ASSET, http("302 Found", &there, b""));
        self.answer(FILE, ok(&fs::read(zip).unwrap()));
        self.source()
    }

    /// GitHub gives this answer from now on.
    fn answer(&self, path: &str, answer: Vec<u8>) {
        let mut pages = self.1.pages.lock().unwrap();
        pages.answers.insert(path.to_owned(), answer);
    }

    fn source(&self) -> Source {
        Source {
            folder: self.0.join("profile/Updates"),
            signer: TEST_SIGNER,
            server: Some(self.1.server()),
        }
    }

    /// Lets the open Moss find version 99.1.0, as [`install`] does for the real one.
    pub fn install(&self, cx: &mut App) {
        let source = self.publish("v99.1.0", NEW);
        self.open(source, cx);
    }

    fn open(&self, source: Source, cx: &mut App) {
        cx.set_global(Updates::new(source, self.installed()));
        cx.set_global(Restart::new(self.installed()));
    }

    /// What the next Moss finds.
    pub fn reopen(&self, cx: &mut App) {
        self.open(self.source(), cx);
    }

    pub fn stage_with_notes(&self, notes: &str, cx: &mut App) {
        let source = self.publish("v99.1.0", NEW);
        let mut release = source.newest().unwrap();
        release.notes = notes.to_owned();
        source.fetch(&release).unwrap();
        self.open(source, cx);
    }

    /// The newest release is older than any Moss that has this test in it.
    pub fn take_release_back(&self) {
        self.answer(LATEST, release("v0.0.1", None));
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
        cx.global_mut::<Restart>().options.take()
    }

    /// What was asked for so far.
    pub fn log(&self) -> Vec<String> {
        let name = |request: &String| match request.split(' ').nth(1)? {
            LATEST => Some("latest".to_owned()),
            FILE => Some("file".to_owned()),
            _ => None,
        };
        let pages = self.1.pages.lock().unwrap();
        pages.requests.iter().filter_map(name).collect()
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
    let mut bytes = fs::read(place.0.join("published.zip")).unwrap();
    bytes[100] ^= 1;
    place.answer(FILE, ok(&bytes));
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
fn an_app_without_a_signature_is_not_used() {
    let place = Place::new();
    let app = place.make_app("release/Moss.app", NEW, "abc1234");
    tool("/usr/bin/codesign", &["--remove-signature", text(&app)]);
    let source = place.publish_app("v99.1.0", &app);
    let problem = source.fetch(&source.newest().unwrap()).unwrap_err();
    assert!(problem.text().contains("not signed at all"), "{problem:?}");
    assert_eq!(source.staged(), None);
}

#[test]
fn it_says_what_is_wrong_with_github() {
    let place = Place::new();
    let source = place.source();
    let problem = |answer: Vec<u8>| {
        place.answer(LATEST, answer);
        source.newest().unwrap_err()
    };
    let missing = source.newest().unwrap_err();
    assert!(matches!(&missing, Problem::Lasting(text) if text.contains("/releases")));
    for nonsense in ["nonsense", "[]", "{\"tag_name\": \"v99.1.0\"}"] {
        let problem = problem(ok(nonsense.as_bytes()));
        assert!(
            matches!(&problem, Problem::Lasting(text) if text.contains("does not understand")),
            "{problem:?}"
        );
    }
    let none_left = "X-RateLimit-Limit: 60\r\nX-RateLimit-Remaining: 0\r\n";
    for (answer, hint) in [
        (http("403 Forbidden", none_left, b"{}"), "in an hour"),
        (http("429 Too Many Requests", "", b"{}"), "in an hour"),
        (http("403 Forbidden", "", b"{}"), "403 Forbidden"),
        (http("502 Bad Gateway", "", b""), "502 Bad Gateway"),
        (
            b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\n{".to_vec(),
            "GitHub",
        ),
        (Vec::new(), "GitHub"),
    ] {
        let problem = problem(answer);
        assert!(
            matches!(&problem, Problem::Passing(text) if text.contains(hint)),
            "{problem:?}"
        );
    }
    // A release that is still being made.
    place.answer(LATEST, release("v99.1.0", None));
    let problem = source.fetch(&source.newest().unwrap()).unwrap_err();
    assert!(problem.text().contains("without a file"), "{problem:?}");
}

#[test]
fn without_a_network_it_is_tried_again_later() {
    let place = Place::new();
    let mut source = place.publish("v99.1.0", NEW);
    // The end of a connection has a port to itself, and nobody listens there.
    let connection = TcpStream::connect(place.1.behind).unwrap();
    let closed = connection.local_addr().unwrap();
    let server = source.server.as_mut().unwrap();
    server.address = format!("https://relay.moss.test:{}", closed.port());
    server.tls.resolve = Some(("relay.moss.test".into(), closed));
    let problem = source.newest().unwrap_err();
    assert!(
        matches!(&problem, Problem::Passing(text) if text.contains("Connection refused")),
        "{problem:?}"
    );
}

#[test]
fn github_learns_the_version_of_moss_and_nothing_else() {
    let place = Place::new();
    place.stage();
    let requests = place.1.pages.lock().unwrap().requests.clone();
    let agent = format!("user-agent: Moss/{}", Version::current());
    assert_eq!(requests.len(), 3, "the release, its file and where that is");
    for request in requests {
        let mut headers: Vec<_> = request.lines().skip(1).filter(|l| !l.is_empty()).collect();
        headers.retain(|line| !line.starts_with("accept: ") && !line.starts_with("host: "));
        assert_eq!(headers, [&agent], "{request}");
    }
}

#[test]
fn only_a_server_with_a_trusted_certificate_is_believed() {
    let place = Place::new();
    let mut source = place.publish("v99.1.0", NEW);
    source.server.as_mut().unwrap().tls.extra_root_pem = None;
    let problem = source.newest().unwrap_err();
    assert!(matches!(problem, Problem::Passing(_)), "{problem:?}");
    assert!(place.log().is_empty(), "it must not even be asked");
}

#[test]
fn a_redirect_does_not_leave_the_encrypted_connection() {
    let place = Place::new();
    let source = place.publish("v99.1.0", NEW);
    // The same good file, but anybody on the way could exchange it.
    let there = format!("Location: http://{}{FILE}\r\n", place.1.behind);
    place.answer(ASSET, http("302 Found", &there, b""));
    let problem = source.fetch(&source.newest().unwrap()).unwrap_err();
    assert!(matches!(problem, Problem::Passing(_)), "{problem:?}");
    assert_eq!(place.log(), ["latest"]);
    assert_eq!(source.staged(), None);
}

#[test]
fn a_download_has_an_end() {
    let place = Place::new();
    let source = place.source();
    let answer = place.0.join("answer");
    let ask = |time, size| {
        let limit = Limit { time, size };
        let missing = Problem::Lasting("It is missing.".into());
        source.ask_github("latest", "*/*", &answer, limit, missing)
    };
    let long = Duration::from_secs(60);
    let body = [7; 1000];
    let chunked =
        "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n3e8\r\n";
    let chunked = [chunked.as_bytes(), &body, b"\r\n0\r\n\r\n"].concat();
    for page in [ok(&body), chunked] {
        place.answer(LATEST, page);
        ask(long, 1000).unwrap();
        assert_eq!(fs::read(&answer).unwrap(), body);
        let problem = ask(long, 999).unwrap_err();
        assert!(problem.text().contains("more than Moss expects"));
    }
    // There is always something new, but it would take five seconds.
    place.1.pages.lock().unwrap().is_slow = true;
    let start = std::time::Instant::now();
    let problem = ask(Duration::from_secs(1), 1000).unwrap_err();
    assert!(matches!(problem, Problem::Passing(_)), "{problem:?}");
    assert!(start.elapsed() < Duration::from_secs(4));
}

/// Asks the real GitHub about the newest release, but does not download it.
#[test]
#[ignore = "needs the internet"]
fn the_real_github_answers() {
    let place = Place::new();
    let mut source = place.source();
    source.server = None;
    let release = source.newest().unwrap();
    assert!(release.version >= Version::parse("0.2.8").unwrap());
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
    let news = format!("Moss was updated to version {current}.");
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
    // Another Moss still has the file open. It must not write into the new zip.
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
    place.answer(FILE, http("502 Bad Gateway", "", b""));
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
    let digest = fs::read_to_string(source.folder.join("ready.txt")).unwrap();
    let digest = digest.lines().nth(1).unwrap();
    place.answer(LATEST, release("v99.2.0", Some(digest)));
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
    // The connection is lost after half of it.
    let mut half = ok(&fs::read(place.0.join("published.zip")).unwrap());
    half.truncate(half.len() / 2);
    place.answer(FILE, half);
    assert!(matches!(source.fetch(&release), Err(Problem::Passing(_))));
    assert_eq!(source.staged(), Some(good));
}

#[test]
fn a_file_that_disappears_may_come_back() {
    let place = Place::new();
    let source = place.publish("v99.1.0", NEW);
    let release = source.newest().unwrap();
    place.1.pages.lock().unwrap().answers.remove(ASSET);
    let problem = source.fetch(&release).unwrap_err();
    assert!(
        matches!(&problem, Problem::Passing(text) if text.contains("no longer on GitHub")),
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
    let source = place.source();
    cx.update(|cx| cx.set_global(Updates::new(source, place.installed())));
    let news = || {
        cx.update(look);
        cx.run_until_parked();
        assert!(!cx.has_pending_prompt());
        cx.update(take_news)
    };
    assert!(news()[0].contains("could not find the latest Moss"));
    assert!(news().is_empty());
    place.answer(LATEST, http("429 Too Many Requests", "", b""));
    assert!(news().is_empty());
    place.take_release_back();
    assert!(news().is_empty());
    place.answer(LATEST, http("404 Not Found", "", b""));
    assert!(news()[0].contains("could not find the latest Moss"));
}

#[cfg(unix)]
#[test]
fn a_folder_that_cannot_be_written_does_not_mean_github_is_offline() {
    let place = Place::new();
    let source = place.publish("v99.1.0", NEW);
    let release = source.newest().unwrap();
    let access = |mode| {
        fs::set_permissions(&source.folder, fs::Permissions::from_mode(mode)).unwrap();
    };
    access(0o555);
    let problem = source.fetch(&release).unwrap_err();
    access(0o755);
    assert!(problem.text().contains("Permission denied"), "{problem:?}");
    assert!(!problem.text().contains("GitHub"), "{problem:?}");
    assert_eq!(source.staged(), None);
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

fn notes_window(cx: &TestAppContext) -> Option<gpui::WindowHandle<window::NotesWindow>> {
    cx.windows().iter().find_map(|w| w.downcast())
}

pub fn notes_title(cx: &mut TestAppContext) -> Option<String> {
    notes_window(cx)?
        .update(cx, |view, _, _| view.title.clone())
        .ok()
}

pub fn assert_offer(cx: &mut TestAppContext, notes: &str) -> gpui::AnyWindowHandle {
    assert!(!cx.has_pending_prompt());
    let handle = notes_window(cx).unwrap();
    handle
        .update(cx, |view, _, _| {
            assert_eq!(view.title, "Moss 99.1.0 is ready.");
            assert_eq!(view.blocks, notes::parse(notes));
        })
        .unwrap();
    *handle
}

pub fn click(cx: &mut TestAppContext, id: &'static str) {
    let mut visual = gpui::VisualTestContext::from_window(*notes_window(cx).unwrap(), cx);
    let point = visual.debug_bounds(id).unwrap().center();
    visual.simulate_click(point, Default::default());
}

#[test]
fn a_newer_staged_release_does_not_repeat_whats_new() {
    let place = Place::new();
    let current = Version::current().to_string();
    let source = place.publish(&current, &current);
    source.fetch(&source.newest().unwrap()).unwrap();
    source.mark_installed().unwrap();
    let source = place.stage();
    let start = || Updates::new(source.clone(), place.installed());
    assert!(start().show_notes);
    let again = start();
    assert_eq!(again.ready.unwrap().version.to_string(), NEW);
    assert!(!again.show_notes);
}

#[test]
fn a_second_profile_shows_and_keeps_the_notes_once() {
    let place = Place::new();
    let current = Version::current().to_string();
    let ann = place.publish(&current, &current);
    let mut ben = ann.clone();
    ben.folder = place.0.join("Ben/Updates");
    let a = Updates::new(ann.clone(), place.installed());
    let b = Updates::new(ben.clone(), place.installed());
    let mut release = ann.newest().unwrap();
    let first = ann.fetch(&release).unwrap();
    release.notes = "Ben's notes".into();
    let second = ben.fetch(&release).unwrap();
    a.change_places(&first).unwrap();
    b.change_places(&second).unwrap();
    assert!(ben.installed().is_none());
    let start = || Updates::new(ben.clone(), place.installed());
    let first = start();
    assert!(first.show_notes);
    assert_eq!(first.installed_notes, release.notes);
    let again = start();
    assert!(!again.show_notes);
    assert_eq!(again.installed_notes, release.notes);
}

#[gpui::test]
fn the_last_request_while_opening_wins(cx: &mut TestAppContext) {
    cx.update(|cx| {
        whats_new(cx);
        window::show_offer(Version::current(), "First", cx);
        window::show_offer(Version::parse(NEW).unwrap(), "Last", cx);
    });
    cx.run_until_parked();
    assert_eq!(cx.windows().len(), 1);
    assert_offer(cx, "Last");
}

#[gpui::test]
fn the_key_for_closing_a_window_closes_the_notes(cx: &mut TestAppContext) {
    cx.update(whats_new);
    cx.run_until_parked();
    let notes = *notes_window(cx).unwrap();
    cx.simulate_keystrokes(notes, &crate::commands::pressed("cmd-w"));
    assert!(notes_window(cx).is_none());
}

#[gpui::test]
fn only_a_new_press_answers_or_closes_the_notes(cx: &mut TestAppContext) {
    for key in ["enter", "escape"] {
        cx.update(whats_new);
        cx.run_until_parked();
        let mut visual = gpui::VisualTestContext::from_window(*notes_window(cx).unwrap(), cx);
        for is_held in [true, false] {
            visual.simulate_event(gpui::KeyDownEvent {
                keystroke: crate::commands::pressed_keystroke(key),
                is_held,
                prefer_character_input: false,
            });
            assert_eq!(notes_window(cx).is_some(), is_held, "{key}");
        }
    }
}

#[gpui::test]
fn the_first_start_shows_the_installed_notes_once_and_the_menu_reopens_them(
    cx: &mut TestAppContext,
) {
    let place = Place::new();
    let current = Version::current().to_string();
    let source = place.publish(&current, &current);
    let mut release = source.newest().unwrap();
    release.notes = include_str!("../../../../scripts/ui-tests/notes-027.md").to_owned();
    source.fetch(&release).unwrap();
    source.mark_installed().unwrap();
    let start = |cx: &mut App| {
        cx.set_global(Updates::new(source.clone(), place.installed()));
        welcome(cx);
        take_news(cx)
    };
    cx.update(crate::commands::listen);
    assert_eq!(
        cx.update(start),
        [format!("Moss was updated to version {current}.")]
    );
    cx.run_until_parked();
    for first in [true, false] {
        let handle = notes_window(cx).unwrap();
        handle
            .update(cx, |view, _, _| {
                assert_eq!(view.title, format!("What's New in Moss {current}"));
                assert_eq!(view.blocks, notes::parse(&release.notes));
            })
            .unwrap();
        click(cx, "accept");
        cx.run_until_parked();
        assert!(notes_window(cx).is_none());
        if first {
            cx.update(welcome);
            assert!(cx.update(start).is_empty());
            cx.run_until_parked();
            assert!(notes_window(cx).is_none());
            cx.update(|cx| cx.dispatch_action(&crate::commands::WhatsNew));
            cx.run_until_parked();
        }
    }
}

#[gpui::test]
fn without_notes_the_menu_explains_and_opens_only_one_window(cx: &mut TestAppContext) {
    cx.update(|cx| {
        whats_new(cx);
        whats_new(cx);
    });
    cx.run_until_parked();
    assert_eq!(cx.windows().len(), 1);
    notes_window(cx)
        .unwrap()
        .update(cx, |view, _, _| {
            assert_eq!(
                view.blocks,
                notes::parse("No release notes are available for this version.")
            );
        })
        .unwrap();
}

/// As if this were an app. Nothing may quit then, as there is none to open.
pub fn let_restart(cx: &mut App) {
    cx.set_global(Restart::new(Bundle("Moss.app".into())));
}

#[cfg(feature = "drive")]
pub fn wanted(cx: &mut App) -> bool {
    cx.global::<Updates>().is_wanted
}

#[gpui::test]
fn only_web_links_open_and_scrolling_keeps_the_buttons_in_reach(cx: &mut TestAppContext) {
    use gpui::{ScrollDelta, ScrollEvent, VisualTestContext, point, px};

    let notes = format!(
        "[local](file:///tmp)\n\n[guide](https://example.org)\n\n[more](http://example.org)\n{}",
        "- More\n".repeat(100)
    );
    cx.update(|cx| window::show_offer(Version::current(), &notes, cx));
    cx.run_until_parked();
    let mut visual = VisualTestContext::from_window(*notes_window(cx).unwrap(), cx);
    for (id, url) in [
        ("note-0", None),
        ("note-1", Some("https://example.org")),
        ("note-2", Some("http://example.org")),
    ] {
        let row = visual.debug_bounds(id).unwrap();
        visual.simulate_click(
            point(row.origin.x + px(8.), row.center().y),
            Default::default(),
        );
        assert_eq!(cx.opened_url().as_deref(), url);
    }
    let button = visual.debug_bounds("accept").unwrap();
    let before = visual.debug_bounds("note-2").unwrap();
    visual.simulate_event(ScrollEvent {
        position: before.center(),
        delta: ScrollDelta::Pixels(point(px(0.), px(-48.))),
        ..Default::default()
    });
    assert!(visual.debug_bounds("note-2").unwrap().origin.y < before.origin.y);
    assert_eq!(visual.debug_bounds("accept").unwrap(), button);
}

#[gpui::test]
fn long_notes_show_that_they_go_on(cx: &mut TestAppContext) {
    use crate::widgets::thumb;
    use gpui::{Modifiers, MouseButton, ScrollHandle, VisualTestContext, point, px, size};

    fn open(notes: &str, cx: &mut TestAppContext) -> (ScrollHandle, VisualTestContext) {
        cx.update(|cx| window::show_offer(Version::current(), notes, cx));
        cx.run_until_parked();
        let handle = notes_window(cx).unwrap();
        let scroll = handle.read_with(cx, |view, _| view.scroll.clone()).unwrap();
        (scroll, VisualTestContext::from_window(*handle, cx))
    }
    let (scroll, mut visual) = open(&"- More\n".repeat(100), cx);
    let area = scroll.bounds();
    let above = thumb(&scroll).expect("there is more");
    assert_eq!(above.start, area.top());
    assert!(above.end < area.bottom());
    let last = visual.debug_bounds("note-99").unwrap();
    assert!(last.top() > area.bottom());

    let rail = visual.debug_bounds("rail").expect("it is drawn");
    assert_eq!(rail.bottom(), area.bottom());
    // macOS resizes or moves the window with a press in the last three points.
    assert!(rail.right() <= area.right() - px(3.), "{rail:?}");
    let (from, to) = (
        point(rail.center().x, above.start + px(9.)),
        rail.bottom_right(),
    );
    let none = Modifiers::default();
    visual.simulate_mouse_down(from, MouseButton::Left, none);
    visual.simulate_mouse_move(to, MouseButton::Left, none);
    visual.simulate_mouse_up(to, MouseButton::Left, none);
    let last = visual.debug_bounds("note-99").unwrap();
    assert!(last.bottom() <= area.bottom(), "{last:?}");
    assert_eq!(thumb(&scroll).unwrap().end, area.bottom());
    // The pointer has let go of it.
    visual.simulate_mouse_move(from, None, none);
    assert_eq!(thumb(&scroll).unwrap().end, area.bottom());

    for short in ["Louder.", "更响亮。"] {
        let (scroll, _) = open(short, cx);
        assert_eq!(thumb(&scroll), None, "{short}");
    }

    // Somebody makes the window as small as it gets.
    let (scroll, mut visual) = open(
        include_str!("../../../../scripts/ui-tests/notes-027.md"),
        cx,
    );
    visual.simulate_resize(size(px(340.), px(160.)));
    assert!(thumb(&scroll).is_some());
    visual.simulate_keystrokes("enter");
    assert!(notes_window(cx).is_none());
}
