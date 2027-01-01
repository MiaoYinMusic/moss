//! Local bundles supplied by agents. Only the window can release a queued add, and
//! files that differ from what the person allowed do not load.
//!
//! This finds accidents and programs that do not know of the check. The record lies
//! beside the bundle, and Moss runs as the person, so a program with the same rights
//! can change both. The documents say so.
mod files;
use files::Stage;
use gpui::{App, Global};
use moss_actions::ActionRunner;
use moss_plugin_host::{PluginId, PluginInfo, PluginLibrary};
use moss_project_session::{BuildWait, PluginError, Reply, Session, SystemPlugins};
use moss_ui_kit::words::Text;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet, VecDeque},
    fs, io,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    task::{Context, Poll, Waker},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes.iter().fold(String::new(), |mut s, b| {
        write!(s, "{b:02x}").unwrap();
        s
    })
}
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}
fn clean(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).take(128).collect()
}

/// Each agent that the person allows gets a key of its own. A name is chosen by
/// the client, so another program can give the same one.
fn new_key() -> io::Result<String> {
    let mut bytes = [0; 16];
    moss_sharing::random(&mut bytes)?;
    Ok(hex(&bytes))
}
/// Only this is kept, so the profile does not hold the keys themselves.
fn digest(key: &str) -> String {
    hex(&Sha256::digest(key.as_bytes()))
}
/// The newest keys of one path. An agent that lost its key asks again.
fn keep(keys: &mut Vec<String>, key: &str) {
    let key = digest(key);
    keys.retain(|k| *k != key);
    keys.push(key);
    keys.drain(..keys.len().saturating_sub(8));
}

#[derive(Clone, Serialize, Deserialize)]
struct Class {
    id: String,
    clap_id: String,
    name: String,
    vendor: String,
    version: String,
    categories: String,
}
#[derive(Clone, Serialize, Deserialize)]
struct Record {
    origin: PathBuf,
    agent: String,
    /// Names, which Moss 0.2.8 and older go by. Newer ones only read `keys`.
    allowed: BTreeSet<String>,
    /// Digests of the keys of the agents allowed to add builds, newest last.
    /// Records of older versions have none, so their agents ask once more.
    #[serde(default)]
    keys: Vec<String>,
    when: u64,
    build: u64,
    sha256: String,
    classes: Vec<Class>,
}

impl Record {
    fn folder(&self, home: &Path) -> PathBuf {
        home.join(hex(&Sha256::digest(
            self.origin.as_os_str().as_encoded_bytes(),
        )))
    }
    fn bundle(&self, home: &Path) -> PathBuf {
        self.folder(home).join(self.origin.file_name().unwrap())
    }
    fn infos(&self, home: &Path) -> Vec<PluginInfo> {
        let path = self.bundle(home);
        self.classes
            .iter()
            .map(|p| PluginInfo {
                path: path.clone(),
                id: p.id.parse().unwrap(),
                clap_id: p.clap_id.clone(),
                name: p.name.clone(),
                vendor: p.vendor.clone(),
                version: p.version.clone(),
                categories: p.categories.clone(),
            })
            .collect()
    }
    fn hash(&self) -> [u8; 16] {
        u128::from_str_radix(&self.sha256[..32], 16)
            .unwrap()
            .to_be_bytes()
    }
}

/// An installed bundle as the person allowed it.
#[derive(Clone, PartialEq)]
struct Allowed {
    origin: PathBuf,
    sha256: String,
    build: u64,
}

/// What may load, shared with the check before each load.
#[derive(Default)]
pub(crate) struct Trust {
    /// By the path of each installed bundle.
    bundles: BTreeMap<PathBuf, Allowed>,
    /// By origin. The answer outlives the project that it was given in.
    blocked: BTreeMap<PathBuf, Blocked>,
}

/// Why an installed bundle does not load.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Blocked {
    /// The files differ from what the person allowed. The window asks.
    Changed,
    /// The same, but it asks only after Settings → Agents lets it.
    Declined,
    /// Moss could not read the files. The next load tries again.
    Unreadable,
}

impl Trust {
    fn has_changed(&self, origin: &Path) -> bool {
        matches!(
            self.blocked.get(origin),
            Some(Blocked::Changed | Blocked::Declined)
        )
    }
}

impl Record {
    fn allowed(&self) -> Allowed {
        Allowed {
            origin: self.origin.clone(),
            sha256: self.sha256.clone(),
            build: self.build,
        }
    }
}

pub(crate) struct Home {
    pub(crate) system: std::rc::Weak<SystemPlugins>,
    root: PathBuf,
    records: Vec<Record>,
    /// Digests of keys allowed in this run, for paths without a record yet.
    grants: BTreeSet<(String, PathBuf)>,
    /// Folders without a record that Moss can use.
    skipped: Vec<PathBuf>,
    trust: Rc<RefCell<Trust>>,
    /// What Settings → Plug-ins tells of `Trust::blocked`.
    shown: BTreeMap<PathBuf, Blocked>,
    /// Of the installed files, since Moss started.
    checks: Vec<Reply<()>>,
}
impl Global for Home {}
impl Home {
    fn forget(&mut self, index: usize) {
        let removed = self.records.remove(index);
        self.grants.retain(|(_, path)| *path != removed.origin);
        self.trust.borrow_mut().blocked.remove(&removed.origin);
        self.remember();
    }

    /// Damaged folders, and bundles that Moss could not read.
    pub fn skipped(&self) -> Vec<PathBuf> {
        let trust = self.trust.borrow();
        let unreadable = self.records.iter().filter(|r| {
            let folder = r.folder(&self.root);
            trust.blocked.get(&r.origin) == Some(&Blocked::Unreadable)
                && !self.skipped.contains(&folder)
        });
        let unreadable = unreadable.map(|r| r.folder(&self.root));
        self.skipped.iter().cloned().chain(unreadable).collect()
    }
    /// The state of a bundle that does not load, and what the person can do.
    pub fn blocked(&self, path: &Path) -> Option<(Text, Text)> {
        let trust = self.trust.borrow();
        let blocked = trust.blocked.get(&trust.bundles.get(path)?.origin)?;
        Some(match blocked {
            Blocked::Changed => (
                n!("Changed"),
                n!("Changed since you allowed it. Moss asks you about it in the window of a song."),
            ),
            Blocked::Declined => (
                n!("Changed"),
                n!("Changed since you allowed it. Let it ask again in Settings → Agents."),
            ),
            Blocked::Unreadable => (
                n!("Unreadable"),
                n!(
                    "Moss cannot read its files. Check permissions or add the original bundle again."
                ),
            ),
        })
    }

    fn allows(&self, key: Option<&str>, path: &Path) -> bool {
        let Some(key) = key.map(digest) else {
            return false;
        };
        self.grants.contains(&(key.clone(), path.to_owned()))
            || self
                .records
                .iter()
                .any(|r| r.origin == path && r.keys.contains(&key))
    }
    /// Whether the person has allowed this key for any path.
    fn knows(&self, key: &str) -> bool {
        let key = digest(key);
        self.grants.iter().any(|(k, _)| *k == key)
            || self.records.iter().any(|r| r.keys.contains(&key))
    }

    /// Tells the check before each load what the person allowed.
    fn remember(&self) {
        self.trust.borrow_mut().bundles = self
            .records
            .iter()
            .map(|r| (r.bundle(&self.root), r.allowed()))
            .collect();
    }
    /// Looks at the installed files once, without waiting for them.
    fn check_all(&mut self) {
        self.remember();
        self.checks = self
            .records
            .iter()
            .filter_map(|r| check(&self.trust, &r.bundle(&self.root), &r.classes[0].name))
            .collect();
    }
    /// For [`SystemPlugins::check_before_load`].
    pub fn guard(&self) -> impl Fn(&PluginInfo) -> Option<Reply<()>> + 'static {
        let trust = self.trust.clone();
        move |info| check(&trust, &info.path, &info.name)
    }

    pub fn refresh(&self, lib: &mut PluginLibrary) {
        self.remember();
        lib.profile.clear();
        // Plug-ins are not loaded on Linux yet, so none from the profile is offered.
        #[cfg(not(target_os = "linux"))]
        for r in &self.records {
            lib.profile.extend(
                r.infos(&self.root)
                    .into_iter()
                    .map(|p| (p, r.hash(), r.build)),
            );
        }
    }
    pub fn added_by(&self, path: &Path) -> Option<&str> {
        self.records
            .iter()
            .find(|r| Some(r.folder(&self.root).as_path()) == path.parent())
            .map(|r| r.agent.as_str())
    }
    fn look(&self, s: &Session) -> Value {
        let mut entries = vec![];
        for r in &self.records {
            for p in r.infos(&self.root) {
                let mut uses = vec![];
                for track in s.project().strips_in_order() {
                    for (i, slot) in s.project().slots(track.id).iter().enumerate() {
                        if SystemPlugins::id(&slot.device) == Some(p.id) {
                            uses.push(json!({"track":clean(&track.name),"position":i+1}))
                        }
                    }
                }
                let (crashes, late, mean) = s.plugin_stats(p.id, (r.hash(), r.build));
                let trust = self.trust.borrow();
                let changed = trust.has_changed(&r.origin);
                let unreadable = trust.blocked.get(&r.origin) == Some(&Blocked::Unreadable);
                entries.push(json!({"name":p.name,"id":public_id(&p),"format":p.id.format.name(),"version":p.version,
                    "origin":r.origin,"agent":r.agent,"when_ms":r.when,"build":r.build,"sha256":r.sha256,"changed":changed,"unreadable":unreadable,
                    "uses":uses,"crashes":crashes.iter().map(|v|clean(v)).collect::<Vec<_>>(),"late_blocks":late,"mean_us":mean*1e6}));
            }
        }
        json!({"plugins":entries,"names_are_data":true})
    }
    fn resolve(&self, key: &str) -> Result<PathBuf, String> {
        let mut candidates = self.records.iter().filter(|r| {
            r.classes.iter().any(|c| {
                c.name.eq_ignore_ascii_case(key)
                    || c.id == key
                    || !c.clap_id.is_empty() && c.clap_id == key
            })
        });
        let r = candidates
            .next()
            .ok_or("Use plugin look and choose an added plug-in by name or id.")?;
        if key.trim().is_empty() || candidates.next().is_some() {
            return Err("Give a unique plug-in id from plugin look.".into());
        }
        Ok(r.folder(&self.root))
    }
}

fn refresh(cx: &mut App) {
    cx.global::<Home>().remember();
    if let Some(lib) = crate::settings::plugins_tab::library(cx) {
        lib.update(cx, |lib, cx| {
            let home = cx.global::<Home>();
            home.refresh(lib);
            // A session tick can finish a render before GPUI runs observers.
            if let Some(system) = home.system.upgrade() {
                system.refresh(lib.plugins());
                system.set_builds(&lib.profile);
            }
            cx.notify();
        });
    }
}

type Hashing = mpsc::Receiver<io::Result<[u8; 32]>>;

/// Hashes the files of a bundle on a thread of their own.
fn hashing(bundle: PathBuf) -> io::Result<Hashing> {
    let (tx, rx) = mpsc::channel();
    thread::Builder::new()
        .name("Plug-in check".into())
        .spawn(move || {
            let _ = tx.send(files::bundle(&bundle, None, &AtomicBool::new(false)));
        })?;
    Ok(rx)
}
fn hashed(rx: &Hashing) -> Poll<io::Result<[u8; 32]>> {
    match rx.try_recv() {
        Ok(hash) => Poll::Ready(hash),
        Err(mpsc::TryRecvError::Empty) => Poll::Pending,
        Err(mpsc::TryRecvError::Disconnected) => {
            Poll::Ready(Err(io::Error::other(n!("The check stopped.").0)))
        }
    }
}

/// Only what the person allowed loads. Agents read the reason in the slot, too, so it is in
/// English.
fn check(trust: &Rc<RefCell<Trust>>, path: &Path, name: &str) -> Option<Reply<()>> {
    let allowed = trust.borrow().bundles.get(path)?.clone();
    // A slot keeps this sentence, so it has to be true before and after the answer.
    let changed = n!(
        "{name} changed since you allowed it. Answer in the Moss window. \
         After a decline, let it ask again in Settings → Agents" as why,
        name = name
    );
    if trust.borrow().has_changed(&allowed.origin) {
        return Some(Box::pin(std::future::ready(Err(PluginError::NotAllowed(
            changed,
        )))));
    }
    let hashing = hashing(path.to_owned());
    let (trust, path, name) = (trust.clone(), path.to_owned(), name.to_owned());
    Some(Box::pin(async move {
        let hash = match hashing {
            Ok(rx) => std::future::poll_fn(|_| hashed(&rx)).await,
            Err(e) => Err(e),
        };
        let mut trust = trust.borrow_mut();
        let why = match trust.bundles.get(&path) {
            None => n!("{name} was removed" as why, name = name),
            // A new build or the person's answer came meanwhile. Its slots start again.
            Some(now) if *now != allowed => n!("A new build of {name} arrived" as why, name = name),
            // Another check saw other files meanwhile.
            Some(_) if trust.has_changed(&allowed.origin) => changed,
            Some(_) => match hash {
                Ok(hash) if allowed.sha256.eq_ignore_ascii_case(&hex(&hash)) => {
                    trust.blocked.remove(&allowed.origin);
                    return Ok(());
                }
                Ok(_) => {
                    trust.blocked.insert(allowed.origin, Blocked::Changed);
                    changed
                }
                Err(e) => {
                    trust.blocked.insert(allowed.origin, Blocked::Unreadable);
                    let e = e.to_string();
                    let e = e.trim_end_matches('.');
                    n!(
                        "Moss could not check {name}. {error}. See Settings → Plug-ins" as why,
                        name = name,
                        error = e
                    )
                }
            },
        };
        Err(PluginError::NotAllowed(why))
    }))
}

/// Takes over what the checks since the start have found. It runs also while no song is open,
/// so that Settings → Plug-ins says it then. Only the window of a song asks.
pub(crate) fn finish_checks(cx: &mut App) {
    if !cx.has_global::<Home>() {
        return;
    }
    cx.global_mut::<Home>().checks.retain_mut(|check| {
        let mut context = Context::from_waker(Waker::noop());
        check.as_mut().poll(&mut context).is_pending()
    });
    show_blocked(cx);
}

/// Tells Settings → Plug-ins what does not load, once for each change.
fn show_blocked(cx: &mut App) {
    let home = cx.global_mut::<Home>();
    if home.shown == home.trust.borrow().blocked {
        return;
    }
    home.shown = home.trust.borrow().blocked.clone();
    let skipped = home.skipped();
    crate::settings::plugins_tab::show_skipped(&skipped, cx);
    if let Some(lib) = crate::settings::plugins_tab::library(cx) {
        lib.update(cx, |_, cx| cx.notify());
    }
}

/// The person allowed changed files. Like a new build, they wait until the files
/// are hashed and the running copies have saved their settings.
struct Again {
    was: Allowed,
    rx: Hashing,
    hash: Option<[u8; 32]>,
    start: Instant,
}

/// Records the files as they are now. Settings → Plug-ins tells when that fails.
fn allow_again(origin: &Path, hash: [u8; 32], cx: &mut App) -> io::Result<()> {
    let home = cx.global_mut::<Home>();
    let Some(i) = home.records.iter().position(|r| r.origin == origin) else {
        return Ok(());
    };
    let mut record = home.records[i].clone();
    record.sha256 = hex(&hash);
    // So that every copy starts again, also when the files are as before.
    record.build += 1;
    record.when = now();
    let folder = record.folder(&home.root);
    let written = files::rewrite(&home.root, &record);
    home.skipped.retain(|p| *p != folder);
    if written.is_ok() {
        home.records[i] = record;
        home.trust.borrow_mut().blocked.remove(origin);
    } else {
        home.skipped.push(folder);
    }
    let skipped = home.skipped();
    crate::settings::plugins_tab::show_skipped(&skipped, cx);
    refresh(cx);
    written
}

pub(crate) fn remove(folder: &Path, cx: &mut App) -> Result<(), String> {
    let home = cx.global_mut::<Home>();
    let i = home
        .records
        .iter()
        .position(|r| r.folder(&home.root) == folder)
        .ok_or("Choose a plug-in from plugin look.")?;
    crate::macos::trash(folder)?;
    home.forget(i);
    refresh(cx);
    Ok(())
}

fn public_id(info: &PluginInfo) -> String {
    if info.clap_id.is_empty() {
        info.id.to_string()
    } else {
        info.clap_id.clone()
    }
}

fn result(p: &PluginInfo, r: &moss_plugin_host::Check) -> Value {
    let params: Vec<_> = r
        .parameters
        .iter()
        .take(40)
        .map(|v| {
            json!({"id":v.id,"name":v.name,"steps":v.steps,"default":v.default,
        "minimum_text":v.text[0],"maximum_text":v.text[1],"default_text":v.text[2]})
        })
        .collect();
    json!({"name":p.name,"format":p.id.format.name(),"id":public_id(p),"version":p.version,
        "parameters":params,"parameter_count":r.parameters.len(),"parameters_swept":r.parameters_swept,"parameters_eligible":r.parameters_eligible,"peak":r.peak,"rms":r.rms,"heard":r.heard,
        "quiet":r.quiet,"repeatable":r.repeatable,"settings_match":r.settings_match,
        "latency_frames":r.latency,"tail_frames":r.tail,"outputs":r.outputs,"side_chain":r.side_chain,
        "takes_notes":r.takes_notes,"sends_notes":r.sends_notes,
        "blocks":r.blocks,"mean_block_fraction":r.mean,"worst_block_fraction":r.worst,
        "step":r.step,"ended":r.ended,"stderr":r.stderr,"problems":r.problems,
        "remarks":r.remarks.iter().take(500).collect::<Vec<_>>(),"remarks_count":r.remarks.len()})
}

struct Tested {
    stage: Stage,
    record: Record,
    answer: Value,
    failed: bool,
}
enum Update {
    Progress(f32),
    Done(Box<io::Result<Tested>>),
}
struct Add {
    root: PathBuf,
    origin: PathBuf,
    agent: String,
    key: String,
    previous: Option<Record>,
    reserved: BTreeSet<PluginId>,
}

impl Add {
    fn test(self, tx: &mpsc::Sender<Update>, cancelled: &AtomicBool) -> io::Result<Tested> {
        let Self {
            root,
            origin,
            agent,
            key,
            previous,
            reserved,
        } = self;
        if files::source(&origin, &root)? != origin {
            return Err(io::Error::other("The path changed. Ask again."));
        }
        let stage = Stage::new(&root)?;
        let path = stage.0.join(origin.file_name().unwrap());
        let hash = files::bundle(&origin, Some(&path), cancelled)?;
        let verify = || -> io::Result<()> {
            if files::bundle(&path, None, cancelled)? != hash {
                return Err(io::Error::other(
                    "The bundle changed. Finish building before adding it.",
                ));
            }
            Ok(())
        };
        verify()?;
        if cancelled.load(Ordering::Relaxed) || tx.send(Update::Progress(0.1)).is_err() {
            return Err(io::Error::other("Cancelled"));
        }
        let mut infos =
            moss_plugin_host::scan_build_until_cancelled(&path, Duration::from_secs(15), cancelled)
                .map_err(|(e, lines)| {
                    io::Error::other(format!(
                        "Fix the scan failure and rebuild. {}\n{}",
                        clean(&e.to_string()),
                        lines.join("\n")
                    ))
                })?;
        validate(&infos, &reserved)?;
        let old = previous
            .as_ref()
            .map(|r| r.infos(&root))
            .unwrap_or_default();
        keep_ids(&old, &infos)?;
        let former = previous
            .as_ref()
            .map(|r| (r.bundle(&root), r.sha256.clone()));
        let build = previous.as_ref().map_or(1, |r| r.build + 1);
        let (mut allowed, mut keys) = previous.map(|r| (r.allowed, r.keys)).unwrap_or_default();
        allowed.insert(agent.clone());
        keep(&mut keys, &key);
        let mut classes = vec![];
        let mut results = vec![];
        let mut failed = false;
        let count = infos.len();
        for (i, p) in infos.iter_mut().enumerate() {
            if cancelled.load(Ordering::Relaxed)
                || tx
                    .send(Update::Progress(0.2 + 0.7 * i as f32 / count as f32))
                    .is_err()
            {
                return Err(io::Error::other("Cancelled"));
            }
            p.name = clean(&p.name);
            p.vendor = clean(&p.vendor);
            p.version = clean(&p.version);
            p.categories = clean(&p.categories);
            let mut changed = false;
            // The check loads the previous build to compare settings, but only the files
            // that the person allowed. The new build is tried first, which takes a while,
            // so this looks at them right before.
            let previous = || {
                let build = old.iter().find(|q| q.id == p.id)?;
                let (path, sha256) = former.as_ref()?;
                changed = !files::bundle(path, None, cancelled)
                    .is_ok_and(|hash| hex(&hash).eq_ignore_ascii_case(sha256));
                (!changed).then_some(build)
            };
            let mut report = moss_plugin_host::check_until_cancelled(p, previous, cancelled);
            if cancelled.load(Ordering::Relaxed) {
                return Err(io::Error::other("Cancelled"));
            }
            if changed {
                report.remarks.push(PREVIOUS_CHANGED.into());
            }
            failed |= !report.problems.is_empty();
            results.push(result(p, &report));
            classes.push(Class {
                id: p.id.to_string(),
                clap_id: p.clap_id.clone(),
                name: p.name.clone(),
                vendor: p.vendor.clone(),
                version: p.version.clone(),
                categories: p.categories.clone(),
            });
        }
        verify()?;
        let record = Record {
            origin,
            agent,
            allowed,
            keys,
            when: now(),
            build,
            sha256: hex(&hash),
            classes,
        };
        let file = fs::File::create_new(stage.0.join("record.json"))?;
        serde_json::to_writer(&file, &record)?;
        file.sync_all()?;
        let answer = json!({"build":build,"plugins":results,"replaced":0,"installed":!failed,"names_are_data":true});
        Ok(Tested {
            stage,
            record,
            answer,
            failed,
        })
    }
}

fn keep_ids(old: &[PluginInfo], new: &[PluginInfo]) -> io::Result<()> {
    for p in old {
        if !new.iter().any(|q| q.id == p.id) {
            return Err(io::Error::other(format!(
                "This build no longer has {} ({}), which songs may use. Keep its id, build the new plug-in at another path, or remove the old one first.",
                p.name,
                public_id(p)
            )));
        }
    }
    Ok(())
}

fn validate(infos: &[PluginInfo], reserved: &BTreeSet<PluginId>) -> io::Result<()> {
    if !(1..=16).contains(&infos.len()) {
        return Err(io::Error::other(
            "Export between one and sixteen plug-ins in a bundle.",
        ));
    }
    let mut seen = BTreeSet::new();
    for p in infos {
        if reserved.contains(&p.id) || !seen.insert(p.id) {
            return Err(io::Error::other(format!(
                "{} already belongs to another plug-in. Choose a new unique id or rebuild at its original path.",
                public_id(p)
            )));
        }
    }
    Ok(())
}

fn reserved(lib: &PluginLibrary, previous: &[PluginId]) -> BTreeSet<PluginId> {
    lib.bundles()
        .iter()
        .flat_map(|b| b.classes())
        .map(|p| p.id)
        .chain(lib.profile.iter().map(|(p, _, _)| p.id))
        .filter(|id| !previous.contains(id))
        .collect()
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Question {
    pub job: u64,
    pub agent: String,
    pub path: PathBuf,
    /// The installed files differ from those that the person allowed. No job waits.
    pub changed: bool,
}

struct Request {
    question: Question,
    /// The agent's, or a new one. It counts once the person allows the request.
    key: String,
    state: Rc<RefCell<Value>>,
    cancelled: Arc<AtomicBool>,
    worker: Option<mpsc::Receiver<Update>>,
    tested: Option<(Tested, Instant)>,
    former: Vec<PluginId>,
}

#[derive(Default)]
pub(crate) struct Queue {
    requests: VecDeque<Request>,
    /// Of agents, by name. [`Blocked::Declined`] is for changed files, since anybody can
    /// give a name.
    refused: BTreeSet<(String, PathBuf)>,
    again: Option<Again>,
}

impl Queue {
    pub fn cancel_active(&self) {
        if let Some(request) = self.requests.front() {
            request.cancelled.store(true, Ordering::Relaxed);
        }
    }

    pub fn reconnect(&mut self, name: &str) {
        self.refused.retain(|(agent, _)| agent != name)
    }
    pub fn has_declines(&self, cx: &App) -> bool {
        !self.refused.is_empty()
            || cx.try_global::<Home>().is_some_and(|home| {
                let trust = home.trust.borrow();
                trust.blocked.values().any(|b| *b == Blocked::Declined)
            })
    }
    pub fn retry(&mut self, cx: &App) {
        self.refused.clear();
        if let Some(home) = cx.try_global::<Home>() {
            for blocked in home.trust.borrow_mut().blocked.values_mut() {
                if *blocked == Blocked::Declined {
                    *blocked = Blocked::Changed;
                }
            }
        }
    }
    /// What the person clicked in the window.
    pub fn answer(&mut self, q: &Question, yes: bool, cx: &mut App) {
        if !q.changed {
            return self.access(q.job, yes, cx);
        }
        let home = cx.global::<Home>();
        let mut trust = home.trust.borrow_mut();
        // A new build may have come before the click, or this is the second one.
        let Some(blocked @ Blocked::Changed) = trust.blocked.get_mut(&q.path) else {
            return;
        };
        if self.again.is_some() {
            return;
        }
        if !yes {
            *blocked = Blocked::Declined;
        } else if let Some(r) = home.records.iter().find(|r| r.origin == q.path)
            && let Ok(rx) = hashing(r.bundle(&home.root))
        {
            self.again = Some(Again {
                was: r.allowed(),
                rx,
                hash: None,
                start: Instant::now(),
            });
        }
    }

    fn finish_again(&mut self, s: &mut Session, cx: &mut App) {
        let Some(a) = &mut self.again else {
            return;
        };
        let hashed = match a.hash {
            Some(hash) => Ok(hash),
            None => match hashed(&a.rx) {
                Poll::Pending => return,
                Poll::Ready(hashed) => hashed,
            },
        };
        let home = cx.global::<Home>();
        // Removed, or a new build took its place meanwhile.
        let Some(r) = home.records.iter().find(|r| r.allowed() == a.was) else {
            self.again = None;
            return;
        };
        let origin = a.was.origin.clone();
        let block = |why| home.trust.borrow_mut().blocked.insert(origin.clone(), why);
        let Ok(hash) = hashed else {
            block(Blocked::Unreadable);
            self.again = None;
            return;
        };
        if a.hash.is_none() {
            a.hash = Some(hash);
            a.start = Instant::now();
        }
        // A build of the agent that is on its way takes its place, or follows it. One that
        // was cancelled never arrives, and stays in the queue while agents are off.
        if self.requests.iter().any(|r| {
            r.question.path == origin
                && (r.worker.is_some() || r.tested.is_some())
                && r.state.borrow()["finished"] != true
        }) {
            a.start = Instant::now();
            return;
        }
        let ids: Vec<_> = r.infos(&home.root).iter().map(|p| p.id).collect();
        let mut state = json!({});
        let ready = prepare(&mut a.start, &mut state, |give_up| {
            s.prepare_plugin_build(&ids, give_up)
        });
        match ready {
            Ok(None) => return,
            Ok(Some(_)) => {
                if allow_again(&origin, hash, cx).is_err() {
                    // It must not ask at every tick while the folder cannot be written.
                    let trust = &cx.global::<Home>().trust;
                    trust.borrow_mut().blocked.insert(origin, Blocked::Declined);
                }
            }
            // The settings could not be saved. The person is asked again.
            Err(_) => {}
        }
        self.again = None;
    }

    pub fn access(&mut self, job: u64, yes: bool, cx: &mut App) {
        let Some(r) = self.requests.front_mut().filter(|r| {
            r.question.job == job
                && r.state.borrow()["finished"] != true
                && !cx.global::<Home>().allows(Some(&r.key), &r.question.path)
        }) else {
            return;
        };
        if !yes {
            self.refused
                .insert((r.question.agent.clone(), r.question.path.clone()));
            return;
        }
        cx.global_mut::<Home>()
            .grants
            .insert((digest(&r.key), r.question.path.clone()));
    }

    /// A build whose files changed since the person allowed them. It waits even
    /// while agents are off.
    pub fn changed(&mut self, s: &mut Session, cx: &mut App) -> Option<Question> {
        if !cx.has_global::<Home>() {
            return None;
        }
        self.finish_again(s, cx);
        finish_checks(cx);
        self.changed_build(cx)
    }
    fn changed_build(&self, cx: &App) -> Option<Question> {
        if self.again.is_some() {
            return None;
        }
        let home = cx.global::<Home>();
        let trust = home.trust.borrow();
        let r = home
            .records
            .iter()
            .find(|r| trust.blocked.get(&r.origin) == Some(&Blocked::Changed))?;
        Some(Question {
            job: 0,
            agent: r.agent.clone(),
            path: r.origin.clone(),
            changed: true,
        })
    }
    pub fn call(
        &mut self,
        s: &Session,
        desk: &ActionRunner,
        agent: &str,
        args: &Value,
        cx: &mut App,
    ) -> Result<Value, String> {
        let home = cx
            .try_global::<Home>()
            .ok_or("Check the Plug-ins folder permissions and reopen Moss.")?;
        match args["action"].as_str() {
            Some("look") => Ok(home.look(s)),
            Some("remove") => {
                let folder = home.resolve(args["plugin"].as_str().unwrap_or_default())?;
                if s.transport().recording {
                    return Err(RECORDING.into());
                }
                if s.bounce_jobs().next().is_some() {
                    return Err(BOUNCE.into());
                }
                remove(&folder, cx)?;
                Ok(json!({"removed":true}))
            }
            Some("add") => {
                if self.requests.len() >= 9 {
                    return Err("Eight adds are waiting. Wait for a job to finish.".into());
                }
                let path = files::source(
                    Path::new(args["path"].as_str().unwrap_or_default()),
                    &home.root,
                )
                .map_err(|e| format!("Check the bundle path. {e}"))?;
                // Only this answer gives a new key. Others with the same name can
                // read the job.
                // The person may not have answered yet. Only the client that got the key of
                // a waiting job knows it.
                let known = args["key"]
                    .as_str()
                    .filter(|key| home.knows(key) || self.requests.iter().any(|r| r.key == *key));
                let (key, new) = match known {
                    Some(key) => (key.to_owned(), false),
                    None => (
                        new_key().map_err(|e| format!("Moss could not make a key. {e}"))?,
                        true,
                    ),
                };
                let state = Rc::new(RefCell::new(json!({"queued":true,"finished":false})));
                let job = desk.plugin_job(s, state.clone()).map_err(|e| e.text)?;
                let question = Question {
                    job,
                    agent: agent.into(),
                    path,
                    changed: false,
                };
                self.requests.push_back(Request {
                    question,
                    key: key.clone(),
                    state,
                    cancelled: Default::default(),
                    worker: None,
                    tested: None,
                    former: vec![],
                });
                let mut answer = json!({"job":job,"queued":true,"finished":false});
                if new {
                    answer["key"] = key.into();
                }
                Ok(answer)
            }
            _ => Err("Use plugin guide in the MCP helper.".into()),
        }
    }

    pub fn tick(&mut self, s: &mut Session, cx: &mut App) -> Option<Question> {
        let changed = self.changed(s, cx);
        let asked = self.next(s, cx);
        changed.or(asked)
    }

    fn next(&mut self, s: &mut Session, cx: &mut App) -> Option<Question> {
        let r = self.requests.front_mut()?;
        let q = &r.question;
        if r.state.borrow()["finished"] == true {
            r.cancelled.store(true, Ordering::Relaxed);
            if let Some(worker) = &r.worker
                && matches!(
                    worker.try_recv(),
                    Err(mpsc::TryRecvError::Empty) | Ok(Update::Progress(_))
                )
            {
                return None;
            }
            self.requests.pop_front();
            return None;
        }
        let allowed = r.worker.is_some()
            || r.tested.is_some()
            || cx.global::<Home>().allows(Some(&r.key), &q.path);
        let result = if allowed {
            r.poll(s, cx)
        } else if self.refused.contains(&(q.agent.clone(), q.path.clone())) {
            Err("Declined. Ask the person before trying again.".into())
        } else {
            r.state.borrow_mut()["waiting"] =
                "The person must allow this in the Moss window.".into();
            return Some(q.clone());
        };
        let answer = match result {
            Ok(None) => return None,
            Ok(Some(answer)) => answer,
            Err(e) => json!({"finished":true,"error":e}),
        };
        r.state.replace(answer);
        self.requests.pop_front();
        None
    }
}

const RECORDING: &str = "The recording has to end first.";
const PREVIOUS_CHANGED: &str = "The installed build changed since the person allowed it, so Moss did not load it to compare settings.";
const BOUNCE: &str = "A bounce or freeze has to end first.";

fn prepare(
    start: &mut Instant,
    state: &mut Value,
    poll: impl FnOnce(bool) -> Result<usize, BuildWait>,
) -> Result<Option<usize>, String> {
    let give_up = start.elapsed() >= Duration::from_secs(10);
    let reason = match poll(give_up) {
        Ok(n) => return Ok(Some(n)),
        Err(BuildWait::Recording) => RECORDING,
        Err(BuildWait::Bounce) => BOUNCE,
        Err(BuildWait::Settings(place)) => {
            if give_up {
                return Err(format!(
                    "Could not save settings for {place}. The person can restart the plug-in in its slot and try again."
                ));
            }
            state["waiting"] = format!("Saving settings for {place}.").into();
            return Ok(None);
        }
    };
    *start = Instant::now();
    state["waiting"] = reason.into();
    Ok(None)
}

impl Request {
    fn poll(&mut self, s: &mut Session, cx: &mut App) -> Result<Option<Value>, String> {
        let home = cx.global::<Home>();
        let path = &self.question.path;
        let previous = home.records.iter().find(|r| &r.origin == path);
        let lib = crate::settings::plugins_tab::library(cx).ok_or("Reopen the plug-in library.")?;
        let ids: Vec<_> = previous
            .into_iter()
            .flat_map(|r| r.infos(&home.root))
            .map(|p| p.id)
            .collect();
        if let Some((tested, start)) = &mut self.tested {
            if !tested.failed {
                if ids != self.former {
                    return Err("The former bundle was removed. Ask before adding it again.".into());
                }
                let dest = tested.record.folder(&home.root);
                let infos = tested.record.infos(&home.root);
                validate(&infos, &reserved(lib.read(cx), &ids)).map_err(|e| e.to_string())?;
                let Some(copies) = prepare(start, &mut self.state.borrow_mut(), |give_up| {
                    s.prepare_plugin_build(&ids, give_up)
                })?
                else {
                    return Ok(None);
                };
                tested
                    .stage
                    .publish(&dest)
                    .map_err(|e| format!("Check permissions for Plug-ins. {e}"))?;
                let home = cx.global_mut::<Home>();
                home.records.retain(|r| &r.origin != path);
                home.records.push(tested.record.clone());
                home.trust.borrow_mut().blocked.remove(path);
                if home.skipped.contains(&dest) {
                    home.skipped.retain(|p| *p != dest);
                    let skipped = home.skipped();
                    crate::settings::plugins_tab::show_skipped(&skipped, cx);
                }
                refresh(cx);
                tested.answer["replaced"] = copies.into();
            }
            return Ok(Some(
                json!({"finished":true,"result":tested.answer,"error":tested.failed.then_some("Fix the reported problems and rebuild. The installed build was left alone.")}),
            ));
        }
        if let Some(worker) = &self.worker {
            match worker.try_recv() {
                Ok(Update::Done(result)) => {
                    self.tested = Some((
                        (*result).map_err(|e| format!("Check the bundle and try again. {e}"))?,
                        Instant::now(),
                    ));
                    self.worker = None;
                    self.state
                        .replace(json!({"finished":false,"progress":0.95}));
                }
                Ok(Update::Progress(n)) => {
                    self.state.replace(json!({"finished":false,"progress":n}));
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    return Err("The check stopped. Rebuild and try again.".into());
                }
                Err(mpsc::TryRecvError::Empty) => (),
            }
        } else {
            let add = Add {
                root: home.root.clone(),
                origin: path.clone(),
                agent: self.question.agent.clone(),
                key: self.key.clone(),
                previous: previous.cloned(),
                reserved: reserved(lib.read(cx), &ids),
            };
            self.former = ids;
            let (tx, rx) = mpsc::channel();
            let cancelled = self.cancelled.clone();
            thread::Builder::new()
                .spawn(move || {
                    let result = add.test(&tx, &cancelled);
                    let _ = tx.send(Update::Done(Box::new(result)));
                })
                .map_err(|e| format!("Wait and try again. {e}"))?;
            self.worker = Some(rx);
            self.state
                .replace(json!({"finished":false,"progress":0.01}));
        }
        Ok(None)
    }
}

#[cfg(test)]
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

#[cfg(test)]
#[gpui::test]
fn settings_offer_the_trash_only_when_it_can_take_the_bundle(cx: &mut gpui::TestAppContext) {
    use crate::presenters::support::TempFolder;
    use crate::settings::plugins_tab::{self, PluginsTab};

    let dir = TempFolder::new("plugin-settings");
    let mut home = Home::open(dir.path().join("Plug-ins")).unwrap();
    let installed = record(&dir.path().join("Gain.clap"), 1);
    fs::create_dir_all(installed.bundle(&home.root)).unwrap();
    home.records.push(installed);
    let mut library =
        PluginLibrary::open_with_scanner(dir.path().join("cache"), vec![], |_| panic!("no scan"))
            .unwrap();
    home.refresh(&mut library);
    cx.update(|cx| {
        cx.set_global(home);
        plugins_tab::share(library, cx);
    });
    let (tab, cx) = cx.add_window_view(|_, cx| PluginsTab::new(cx));
    cx.simulate_resize(gpui::size(gpui::px(720.), gpui::px(560.)));
    assert!(cx.debug_bounds("remove-plugin").is_none());
    let row = cx.debug_bounds("plugin-0");
    assert_eq!(row.is_some(), !cfg!(target_os = "linux"));
    if let Some(row) = row {
        cx.simulate_click(row.center(), Default::default());
        cx.read(|cx| assert_eq!(tab.read(cx).marked(), ["Gain"]));
    }
    let offers_trash = cx.debug_bounds("remove-plugin").is_some();
    assert_eq!(offers_trash, cfg!(target_os = "macos"));
}

#[cfg(all(test, unix))]
mod tests;
