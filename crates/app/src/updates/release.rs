//! The releases of Moss on GitHub, and the one that has been downloaded.
//!
//! The repository is public, so Moss needs no login. It tells GitHub its version
//! and nothing else.

use std::error::Error;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use std::{fmt, thread};

use reqwest::StatusCode;
use reqwest::blocking::{Client, RequestBuilder};
use reqwest::header::ACCEPT;
use serde::Deserialize;
use sha2::{Digest, Sha256};

pub const REPOSITORY: &str = "MiaoYinMusic/moss";
/// No setting and no variable changes this address.
const API: &str = "https://api.github.com";
const USER_AGENT: &str = concat!("Moss/", env!("CARGO_PKG_VERSION"));

/// Where a file of the repository can be read, as it is now.
pub fn page(path: &str) -> String {
    format!("https://github.com/{REPOSITORY}/blob/main/{path}")
}

/// Who may sign Moss, in the language of `codesign`. An update that somebody else
/// has signed is not installed, wherever it comes from.
pub const SIGNER: &str = include_str!("signer.txt");

/// What is in the folder for updates.
const APP: &str = "Moss.app";
/// Describes the new version in [`APP`].
const READY: &str = "ready.txt";
/// The same, once the new version and the old one have changed places.
const INSTALLED: &str = "installed.txt";
const ZIP: &str = "Moss.zip";
const UNPACKED: &str = "unpacked";
const ANSWER: &str = "release";
const OUTPUT: &str = "output";

/// What GitHub may take until everything is there.
pub struct Limit {
    pub time: Duration,
    /// In bytes.
    pub size: u64,
}

const ANSWER_LIMIT: Limit = Limit {
    time: Duration::from_secs(60),
    size: 2 << 20,
};
/// Moss 0.2.8 has 25 MiB.
const DOWNLOAD_LIMIT: Limit = Limit {
    time: Duration::from_secs(30 * 60),
    size: 512 << 20,
};
/// macOS looks for malware in a new program before it runs for the first time.
const FIRST_CHECK_LIMIT: Duration = Duration::from_secs(60);
/// Somebody is waiting for Moss to quit.
const LAST_CHECK_LIMIT: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version([u32; 3]);

impl Version {
    /// Of this program.
    pub fn current() -> Self {
        Self::parse(env!("CARGO_PKG_VERSION")).expect("Cargo.toml has three numbers")
    }

    /// Reads "0.2.0" and the tag "v0.2.0".
    pub fn parse(text: &str) -> Option<Self> {
        let mut numbers = text.strip_prefix('v').unwrap_or(text).split('.');
        let mut next = || numbers.next()?.parse().ok();
        let version = Self([next()?, next()?, next()?]);
        numbers.next().is_none().then_some(version)
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let [major, minor, patch] = self.0;
        write!(f, "{major}.{minor}.{patch}")
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub version: Version,
    pub notes: String,
    file: Option<ReleaseFile>,
}

#[derive(Clone, Debug, PartialEq)]
struct ReleaseFile {
    id: u64,
    sha256: String,
}

/// The part of GitHub's answer that Moss needs.
#[derive(Deserialize)]
struct Answer {
    tag_name: String,
    body: Option<String>,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    id: u64,
    name: String,
    digest: Option<String>,
}

impl Asset {
    /// See `scripts/release.sh`.
    fn is_for_this_mac(&self) -> bool {
        let name = self.name.strip_prefix("Moss-");
        let version = name.and_then(|name| name.strip_suffix("-arm64.zip"));
        version.and_then(Version::parse).is_some()
    }
}

impl Release {
    fn parse(json: &[u8]) -> Option<Self> {
        let answer: Answer = serde_json::from_slice(json).ok()?;
        let asset = answer.assets.iter().find(|asset| asset.is_for_this_mac());
        let file = asset.and_then(|asset| {
            let sha256 = asset.digest.as_ref()?.strip_prefix("sha256:")?;
            Some(ReleaseFile {
                id: asset.id,
                sha256: sha256.to_owned(),
            })
        });
        let notes = answer.body.unwrap_or_default();
        Some(Self {
            version: Version::parse(&answer.tag_name)?,
            // Notes that were edited on github.com have the line ends of Windows.
            notes: notes.replace('\r', "").trim().to_owned(),
            file,
        })
    }
}

/// In English, for the log and for the next Moss, too.
#[derive(Clone, Debug, PartialEq)]
pub enum Problem {
    /// Goes away by itself, such as a broken connection.
    Passing(String),
    /// Somebody has to do something.
    Lasting(String),
}

impl Problem {
    pub fn text(&self) -> &str {
        match self {
            Self::Passing(text) | Self::Lasting(text) => text,
        }
    }
}

/// A new version that is ready to take the place of this one.
#[derive(Clone, Debug, PartialEq)]
pub struct Staged {
    pub version: Version,
    sha256: String,
    pub notes: String,
    pub app: PathBuf,
}

impl Staged {
    pub fn is(&self, release: &Release) -> bool {
        let sha256 = release.file.as_ref().map(|file| &file.sha256);
        self.version == release.version && Some(&self.sha256) == sha256
    }
}

#[derive(Clone)]
pub struct Source {
    /// Only for updates. Other files in it are not touched.
    pub folder: PathBuf,
    /// [`SIGNER`], except in tests.
    pub signer: &'static str,
    /// Stands in for GitHub. Only tests are built with it.
    #[cfg(test)]
    pub server: Option<super::tests::Server>,
}

impl Source {
    pub fn newest(&self) -> Result<Release, Problem> {
        self.prepare()?;
        let answer = self.folder.join(ANSWER);
        let missing = Problem::Lasting(n!(
            "GitHub could not find the latest Moss release. Check https://github.com/{repository}/releases.",
            repository = REPOSITORY
        ));
        let json = "application/vnd.github+json";
        self.ask_github("latest", json, &answer, ANSWER_LIMIT, missing)?;
        let json = fs::read(&answer).map_err(failed)?;
        let _ = fs::remove_file(answer);
        Release::parse(&json).ok_or_else(|| {
            let text = n!("Moss does not understand what GitHub says about its releases.");
            Problem::Lasting(text.0.into())
        })
    }

    /// Downloads the release, unless that has been done already, and makes sure
    /// that it is complete and starts on this Mac.
    pub fn fetch(&self, release: &Release) -> Result<Staged, Problem> {
        let version = release.version;
        let Some(file) = &release.file else {
            return Err(Problem::Lasting(n!(
                "Moss {version} is out, but without a file for this Mac.",
                version = version
            )));
        };
        if let Some(staged) = self.staged().filter(|staged| staged.is(release)) {
            return Ok(staged);
        }
        self.prepare()?;
        let (zip, unpacked) = (self.folder.join(ZIP), self.folder.join(UNPACKED));
        remove(&unpacked).map_err(failed)?;
        let path = format!("assets/{}", file.id);
        let missing = Problem::Passing(n!(
            "The file of Moss {version} is no longer on GitHub. Try again later.",
            version = version
        ));
        let bytes = "application/octet-stream";
        self.ask_github(&path, bytes, &zip, DOWNLOAD_LIMIT, missing)?;
        if hash(&zip).map_err(failed)? != file.sha256 {
            return Err(Problem::Passing(n!(
                "The download of Moss {version} was damaged. Try again.",
                version = version
            )));
        }
        self.run_tool(
            Command::new("/usr/bin/ditto")
                .args(["-x", "-k"])
                .args([&zip, &unpacked]),
            FIRST_CHECK_LIMIT,
        )?;
        let new = unpacked.join(APP);
        self.check(&new, version, FIRST_CHECK_LIMIT)?;
        // An earlier one was good until here.
        for name in [READY, APP] {
            remove(&self.folder.join(name)).map_err(failed)?;
        }
        let staged = Staged {
            version,
            sha256: file.sha256.clone(),
            notes: release.notes.clone(),
            app: self.folder.join(APP),
        };
        fs::rename(new, &staged.app).map_err(failed)?;
        // This comes last, because it says that the app is complete.
        let record = format!("{version}\n{}\n{}", staged.sha256, staged.notes);
        fs::write(self.folder.join(READY), record).map_err(failed)?;
        let _ = remove(&zip);
        let _ = remove(&unpacked);
        Ok(staged)
    }

    /// Whether the app is still as it was when it was downloaded.
    pub fn check_again(&self, staged: &Staged) -> Result<(), Problem> {
        self.check(&staged.app, staged.version, LAST_CHECK_LIMIT)
    }

    /// What was downloaded before, also by a Moss that has been closed since.
    pub fn staged(&self) -> Option<Staged> {
        self.recorded(READY)
    }

    /// The app in the folder is now the one that was replaced by `staged`.
    pub fn mark_installed(&self) -> io::Result<()> {
        fs::rename(self.folder.join(READY), self.folder.join(INSTALLED))
    }

    /// What has taken the place of another version.
    pub fn installed(&self) -> Option<Staged> {
        self.recorded(INSTALLED)
    }

    fn recorded(&self, name: &str) -> Option<Staged> {
        let record = fs::read_to_string(self.folder.join(name)).ok()?;
        let mut parts = record.splitn(3, '\n');
        let staged = Staged {
            version: Version::parse(parts.next()?)?,
            sha256: parts.next()?.to_owned(),
            notes: parts.next()?.to_owned(),
            app: self.folder.join(APP),
        };
        staged.app.is_dir().then_some(staged)
    }

    /// The version that the app `app` says it has.
    pub fn version_of(&self, app: &Path) -> Option<Version> {
        let mut command = Command::new(app.join(super::PROGRAM));
        let says = self.run_tool(command.arg("--version"), LAST_CHECK_LIMIT);
        Version::parse(says.ok()?.split_whitespace().nth(1)?)
    }

    /// Deletes what Moss has put there, and leaves everything else alone.
    pub fn clear(&self) -> io::Result<()> {
        for name in [READY, INSTALLED, APP, ZIP, UNPACKED, ANSWER, OUTPUT] {
            remove(&self.folder.join(name))?;
        }
        // Fails if there is more in it, and that is right.
        let _ = fs::remove_dir(&self.folder);
        Ok(())
    }

    fn prepare(&self) -> Result<(), Problem> {
        fs::create_dir_all(&self.folder).map_err(failed)
    }

    /// Writes a page about the releases into the file `answer`. `missing` is the
    /// problem if GitHub does not have it.
    pub fn ask_github(
        &self,
        page: &str,
        format: &str,
        answer: &Path,
        limit: Limit,
        missing: Problem,
    ) -> Result<(), Problem> {
        let request = self.request(page).map_err(|error| no_answer(&error))?;
        let request = request.header(ACCEPT, format).timeout(limit.time);
        let mut response = request.send().map_err(|error| no_answer(&error))?;
        let status = response.status();
        if status == StatusCode::NOT_FOUND {
            return Err(missing);
        }
        let left = response.headers().get("x-ratelimit-remaining");
        if status == StatusCode::TOO_MANY_REQUESTS
            || status == StatusCode::FORBIDDEN && left.is_some_and(|left| left == "0")
        {
            let text = n!(
                "GitHub has answered too many requests from this network. Try again in an hour."
            );
            return Err(Problem::Passing(text.0.into()));
        }
        if status != StatusCode::OK {
            return Err(Problem::Passing(n!(
                "Moss could not get the new version from GitHub. It answered {status}.",
                status = status
            )));
        }
        let too_large = || {
            let text = n!("GitHub sent more than Moss expects. Try again later.");
            Problem::Passing(text.0.into())
        };
        if response
            .content_length()
            .is_some_and(|size| size > limit.size)
        {
            return Err(too_large());
        }
        remove(answer).map_err(failed)?;
        let mut file = File::create_new(answer).map_err(failed)?;
        let mut space = limit.size;
        let mut buffer = vec![0; 1 << 16];
        loop {
            let read = response.read(&mut buffer);
            let read = read.map_err(|error| no_answer(&error))?;
            if read == 0 {
                return Ok(());
            }
            space = space.checked_sub(read as u64).ok_or_else(too_large)?;
            file.write_all(&buffer[..read]).map_err(failed)?;
        }
    }

    fn request(&self, page: &str) -> reqwest::Result<RequestBuilder> {
        // Fails if it is there already. Nothing in Moss uses another one.
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
        let client = Client::builder()
            .user_agent(USER_AGENT)
            // The file is on another server, which must be as safe.
            .https_only(true)
            .referer(false);
        let page = format!("repos/{REPOSITORY}/releases/{page}");
        #[cfg(test)]
        if let Some(server) = &self.server {
            return server.request(client, &page);
        }
        Ok(client.build()?.get(format!("{API}/{page}")))
    }

    fn check(&self, app: &Path, version: Version, limit: Duration) -> Result<(), Problem> {
        /// The exit code of `codesign` if the app is whole, but not from the signer.
        const ANOTHER_SIGNER: i32 = 3;
        // This comes before the app is started for the first time.
        let mut command = Command::new("/usr/bin/codesign");
        command
            .args(["--verify", "--deep", "--strict"])
            .args(["-R", &format!("={}", self.signer)])
            .arg(app);
        let finished = run(&mut command, &self.folder.join(OUTPUT), limit).map_err(failed)?;
        match finished.code {
            Some(0) => {}
            Some(ANOTHER_SIGNER) => {
                return Err(Problem::Lasting(n!(
                    "The file that should be Moss {version} was not signed by the makers of \
                     Moss, so it is not installed.",
                    version = version
                )));
            }
            _ => return Err(unusable(&finished.errors)),
        }
        let mut command = Command::new(app.join(super::PROGRAM));
        let says = self.run_tool(command.arg("--version"), limit)?;
        let name = format!("Moss {version}");
        match says.lines().next() {
            Some(line) if line == name || line.starts_with(&format!("{name} ")) => Ok(()),
            _ => Err(Problem::Lasting(n!(
                "The app that should be {name} is another version.",
                name = name
            ))),
        }
    }

    /// Returns what it prints.
    fn run_tool(&self, command: &mut Command, limit: Duration) -> Result<String, Problem> {
        let answer = self.folder.join(OUTPUT);
        let finished = run(command, &answer, limit).map_err(failed)?;
        match finished.code {
            Some(0) => fs::read_to_string(answer).map_err(failed),
            _ => Err(unusable(&finished.errors)),
        }
    }
}

fn failed(error: io::Error) -> Problem {
    let text = n!("Moss could not get the new version.").0;
    Problem::Passing(format!("{text} {error}"))
}

fn unusable(errors: &str) -> Problem {
    let text = n!("The new version of Moss does not work on this Mac.").0;
    Problem::Lasting(format!("{text} {errors}"))
}

/// What is at the bottom of it says most: the rest is about requests and streams.
fn no_answer(error: &dyn Error) -> Problem {
    let mut cause = error;
    while let Some(deeper) = cause.source() {
        cause = deeper;
    }
    let text = n!("Moss could not get the new version from GitHub.").0;
    Problem::Passing(format!("{text} {cause}"))
}

fn hash(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut digest = Sha256::new();
    let mut buffer = vec![0; 1 << 16];
    loop {
        match file.read(&mut buffer)? {
            0 => break,
            read => digest.update(&buffer[..read]),
        }
    }
    Ok(digest
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

/// Deletes a file or folder, if it is there.
fn remove(path: &Path) -> io::Result<()> {
    let result = match path.is_dir() {
        true => fs::remove_dir_all(path),
        false => fs::remove_file(path),
    };
    match result {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

struct Finished {
    code: Option<i32>,
    errors: String,
}

/// Runs a program that writes into the file `output`. Pipes would block it as
/// soon as it has much to say.
fn run(command: &mut Command, output: &Path, limit: Duration) -> io::Result<Finished> {
    let errors = output.with_extension("errors");
    // A program that the last Moss has started may still be writing into these.
    remove(output)?;
    remove(&errors)?;
    let mut child = command
        .stdin(Stdio::null())
        .stdout(File::create_new(output)?)
        .stderr(File::create_new(&errors)?)
        .spawn()?;
    let end = Instant::now() + limit;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() >= end {
            child.kill()?;
            child.wait()?;
            let text = n!("It took too long").0;
            return Err(io::Error::new(io::ErrorKind::TimedOut, text));
        }
        thread::sleep(Duration::from_millis(50));
    };
    let text = String::from_utf8_lossy(&fs::read(&errors)?)
        .trim()
        .to_owned();
    fs::remove_file(errors)?;
    Ok(Finished {
        code: status.code(),
        errors: text,
    })
}
