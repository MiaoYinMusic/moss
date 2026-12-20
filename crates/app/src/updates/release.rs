//! The releases of Moss on GitHub, and the one that has been downloaded.
//!
//! Updates require a signed-in GitHub CLI (`gh`). Moss asks it for release
//! details and downloads without handling passwords or tokens.

use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use std::{env, fmt, thread};

use sha2::{Digest, Sha256};

pub const REPOSITORY: &str = "MiaoYinMusic/moss";

/// Where a file of the repository can be read, as it is now.
pub fn page(path: &str) -> String {
    format!("https://github.com/{REPOSITORY}/blob/main/{path}")
}

pub fn release_page(version: Version) -> String {
    format!("https://github.com/{REPOSITORY}/releases/tag/v{version}")
}

/// The tag, the file for this kind of Mac, and the notes. See `scripts/release.sh`.
const QUERY: &str = r#".tag_name,
    ([.assets[] | select(.name | test("^Moss-[0-9.]+-arm64\\.zip$"))
        | "\(.id) \(.digest)"][0] // ""),
    (.body // "")"#;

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

const ANSWER_LIMIT: Duration = Duration::from_secs(60);
const DOWNLOAD_LIMIT: Duration = Duration::from_secs(30 * 60);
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

impl Release {
    /// Reads what [`QUERY`] prints.
    fn parse(text: &str) -> Option<Self> {
        let (tag, rest) = text.split_once('\n')?;
        let (file, notes) = rest.split_once('\n')?;
        let file = file.split_once(' ').and_then(|(id, digest)| {
            Some(ReleaseFile {
                id: id.parse().ok()?,
                sha256: digest.strip_prefix("sha256:")?.to_owned(),
            })
        });
        Some(Self {
            version: Version::parse(tag)?,
            // Notes that were edited on github.com have the line ends of Windows.
            notes: notes.replace('\r', "").trim().to_owned(),
            file,
        })
    }
}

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
    /// Tests have their own `gh`. Otherwise Moss looks for it each time, because
    /// it may have been installed meanwhile.
    pub gh: Option<PathBuf>,
    /// [`SIGNER`], except in tests.
    pub signer: &'static str,
}

impl Source {
    pub fn newest(&self) -> Result<Release, Problem> {
        self.prepare()?;
        let path = format!("repos/{REPOSITORY}/releases/latest");
        let answer = self.folder.join(ANSWER);
        let missing = Problem::Lasting(format!(
            "GitHub could not find the latest Moss release. Check https://github.com/{REPOSITORY}/releases."
        ));
        self.ask_github(&[&path, "--jq", QUERY], &answer, ANSWER_LIMIT, missing)?;
        let text = fs::read_to_string(&answer).map_err(failed)?;
        let _ = fs::remove_file(answer);
        Release::parse(&text).ok_or_else(|| {
            Problem::Lasting("Moss does not understand what GitHub says about its releases.".into())
        })
    }

    /// Downloads the release, unless that has been done already, and makes sure
    /// that it is complete and starts on this Mac.
    pub fn fetch(&self, release: &Release) -> Result<Staged, Problem> {
        let version = release.version;
        let Some(file) = &release.file else {
            return Err(Problem::Lasting(format!(
                "Moss {version} is out, but without a file for this Mac."
            )));
        };
        if let Some(staged) = self.staged().filter(|staged| staged.is(release)) {
            return Ok(staged);
        }
        self.prepare()?;
        let (zip, unpacked) = (self.folder.join(ZIP), self.folder.join(UNPACKED));
        remove(&unpacked).map_err(failed)?;
        let path = format!("repos/{REPOSITORY}/releases/assets/{}", file.id);
        let header = "Accept: application/octet-stream";
        let missing = Problem::Passing(format!(
            "The file of Moss {version} is no longer on GitHub. Try again later."
        ));
        self.ask_github(&["-H", header, &path], &zip, DOWNLOAD_LIMIT, missing)?;
        if hash(&zip).map_err(failed)? != file.sha256 {
            return Err(Problem::Passing(format!(
                "The download of Moss {version} was damaged. Try again."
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

    /// `missing` is the problem if GitHub does not have it.
    fn ask_github(
        &self,
        args: &[&str],
        answer: &Path,
        limit: Duration,
        missing: Problem,
    ) -> Result<(), Problem> {
        let Some(gh) = self.gh.clone().or_else(find_gh) else {
            return Err(Problem::Lasting(
                "Moss gets its updates through the GitHub CLI, and this Mac does not have it. \
                 In Terminal, type “brew install gh” and then “gh auth login”."
                    .into(),
            ));
        };
        let mut command = Command::new(&gh);
        command
            .args(["api", "--hostname", "github.com"])
            .args(args)
            .env("GH_PROMPT_DISABLED", "1")
            .env("GH_NO_UPDATE_NOTIFIER", "1");
        let finished = run(&mut command, answer, limit).map_err(|error| match error.kind() {
            io::ErrorKind::PermissionDenied => Problem::Lasting(format!(
                "Moss gets its updates through the GitHub CLI, but cannot start {}. {error}",
                gh.display()
            )),
            _ => failed(error),
        })?;
        match finished.code {
            Some(0) => Ok(()),
            _ if finished.errors.contains("(HTTP 404)") => Err(missing),
            code => Err(github_problem(code, &finished.errors)),
        }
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
                return Err(Problem::Lasting(format!(
                    "The file that should be Moss {version} was not signed by the makers of \
                     Moss, so it is not installed."
                )));
            }
            _ => return Err(unusable(&finished.errors)),
        }
        let mut command = Command::new(app.join(super::PROGRAM));
        let says = self.run_tool(command.arg("--version"), limit)?;
        let name = format!("Moss {version}");
        match says.lines().next() {
            Some(line) if line == name || line.starts_with(&format!("{name} ")) => Ok(()),
            _ => Err(Problem::Lasting(format!(
                "The app that should be {name} is another version."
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
    Problem::Passing(format!("Moss could not get the new version. {error}"))
}

fn unusable(errors: &str) -> Problem {
    Problem::Lasting(format!(
        "The new version of Moss does not work on this Mac. {errors}"
    ))
}

fn github_problem(code: Option<i32>, errors: &str) -> Problem {
    /// The exit code of `gh` without a login.
    const NOT_LOGGED_IN: i32 = 4;
    if code == Some(NOT_LOGGED_IN) || errors.contains("(HTTP 401)") {
        return Problem::Lasting(
            "Moss gets its updates through the GitHub CLI, which is not logged in. \
             In Terminal, type “gh auth login”."
                .into(),
        );
    }
    Problem::Passing(format!(
        "Moss could not get the new version from GitHub. {errors}"
    ))
}

/// An app that was opened in the Finder does not know the PATH of the Terminal.
fn find_gh() -> Option<PathBuf> {
    let path = env::var_os("PATH").unwrap_or_default();
    let home = env::home_dir().unwrap_or_default();
    env::split_paths(&path)
        .chain(["/opt/homebrew/bin", "/usr/local/bin", "/opt/local/bin"].map(PathBuf::from))
        .chain([home.join(".local/bin"), home.join("bin")])
        .map(|folder| folder.join("gh"))
        .find(|gh| gh.is_file())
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
            return Err(io::Error::new(io::ErrorKind::TimedOut, "It took too long"));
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
