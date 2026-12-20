//! Local bundles supplied by agents. Only the window can release a queued add.
mod files;
use files::Stage;
use gpui::{App, Global};
use moss_actions::ActionRunner;
use moss_plugin_host::{PluginId, PluginInfo, PluginLibrary};
use moss_project_session::{BuildWait, JobKind, Session, SystemPlugins};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    cell::RefCell,
    collections::{BTreeSet, VecDeque},
    fs, io,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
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
    allowed: BTreeSet<String>,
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
    fn infos(&self, home: &Path) -> Vec<PluginInfo> {
        let path = self.folder(home).join(self.origin.file_name().unwrap());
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

pub(crate) struct Home {
    pub(crate) system: std::rc::Weak<SystemPlugins>,
    root: PathBuf,
    records: Vec<Record>,
    grants: BTreeSet<(String, PathBuf)>,
    pub(crate) skipped: Vec<PathBuf>,
}
impl Global for Home {}
impl Home {
    fn forget(&mut self, index: usize) {
        let removed = self.records.remove(index);
        self.grants.retain(|(_, path)| *path != removed.origin);
    }

    fn allows(&self, q: &Question) -> bool {
        self.grants.contains(&(q.agent.clone(), q.path.clone()))
            || self
                .records
                .iter()
                .any(|r| r.origin == q.path && r.allowed.contains(&q.agent))
    }

    pub fn refresh(&self, lib: &mut PluginLibrary) {
        lib.profile.clear();
        // Plug-ins are not loaded on Linux yet, so none from the profile is offered.
        #[cfg(target_os = "macos")]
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
                entries.push(json!({"name":p.name,"id":public_id(&p),"format":p.id.format.name(),"version":p.version,
                    "origin":r.origin,"agent":r.agent,"when_ms":r.when,"build":r.build,"sha256":r.sha256,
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
    previous: Option<Record>,
    reserved: BTreeSet<PluginId>,
}

impl Add {
    fn test(self, tx: &mpsc::Sender<Update>, cancelled: &AtomicBool) -> io::Result<Tested> {
        let Self {
            root,
            origin,
            agent,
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
        let build = previous.as_ref().map_or(1, |r| r.build + 1);
        let mut allowed = previous.map(|r| r.allowed).unwrap_or_default();
        allowed.insert(agent.clone());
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
            let report = moss_plugin_host::check_until_cancelled(
                p,
                old.iter().find(|q| q.id == p.id),
                cancelled,
            );
            if cancelled.load(Ordering::Relaxed) {
                return Err(io::Error::other("Cancelled"));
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
}

struct Request {
    question: Question,
    state: Rc<RefCell<Value>>,
    cancelled: Arc<AtomicBool>,
    worker: Option<mpsc::Receiver<Update>>,
    tested: Option<(Tested, Instant)>,
    former: Vec<PluginId>,
}

#[derive(Default)]
pub(crate) struct Queue {
    requests: VecDeque<Request>,
    refused: BTreeSet<(String, PathBuf)>,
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
    pub fn has_declines(&self) -> bool {
        !self.refused.is_empty()
    }
    pub fn retry(&mut self) {
        self.refused.clear()
    }
    pub fn access(&mut self, job: u64, yes: bool, cx: &mut App) {
        let Some(r) = self.requests.front_mut().filter(|r| {
            r.question.job == job
                && r.state.borrow()["finished"] != true
                && !cx.global::<Home>().allows(&r.question)
        }) else {
            return;
        };
        if yes {
            cx.global_mut::<Home>()
                .grants
                .insert((r.question.agent.clone(), r.question.path.clone()));
        } else {
            self.refused
                .insert((r.question.agent.clone(), r.question.path.clone()));
        }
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
                if s.jobs().iter().any(|job| job.kind == JobKind::Bouncing) {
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
                let state = Rc::new(RefCell::new(json!({"queued":true,"finished":false})));
                let job = desk.plugin_job(s, state.clone()).map_err(|e| e.text)?;
                let question = Question {
                    job,
                    agent: agent.into(),
                    path,
                };
                self.requests.push_back(Request {
                    question,
                    state,
                    cancelled: Default::default(),
                    worker: None,
                    tested: None,
                    former: vec![],
                });
                Ok(json!({"job":job,"queued":true,"finished":false}))
            }
            _ => Err("Use plugin guide in the MCP helper.".into()),
        }
    }

    pub fn tick(&mut self, s: &mut Session, cx: &mut App) -> Option<Question> {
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
        let result = if self.refused.contains(&(q.agent.clone(), q.path.clone())) {
            Err("Declined. Ask the person before trying again.".into())
        } else {
            let home = cx.global::<Home>();
            if r.worker.is_none() && r.tested.is_none() && !home.allows(q) {
                r.state.borrow_mut()["waiting"] =
                    "The person must allow this in the Moss window.".into();
                return Some(q.clone());
            }
            r.poll(s, cx)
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
const BOUNCE: &str = "A bounce has to end first.";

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
                if home.skipped.contains(&dest) {
                    home.skipped.retain(|p| *p != dest);
                    let skipped = home.skipped.clone();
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
mod tests;
