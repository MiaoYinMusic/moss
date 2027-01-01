//! The per-Mac plug-in index. Used from the UI thread, never the audio thread.

pub(super) mod scan;
pub(super) mod scan_process;

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::Duration;

#[cfg(target_os = "macos")]
use objc2::rc::autoreleasepool;
#[cfg(target_os = "macos")]
use objc2_foundation::{
    NSArray, NSData, NSDictionary, NSJSONReadingOptions, NSJSONSerialization, NSString,
};

use crate::{
    PluginInfo, ScanError, default_plugin_dir, find_bundles, library::scan::class_id_from_hex,
    scan_bundle, vst3::bundle,
};

#[cfg(not(target_os = "macos"))]
use crate::{Format, PluginId};
#[cfg(target_os = "macos")]
use crate::{Format, PluginId, audio_units::registry};

/// Plug-ins are not loaded on Linux and Windows yet, so there are no Audio Units.
#[cfg(not(target_os = "macos"))]
pub(crate) mod registry {
    use crate::PluginInfo;

    pub(crate) fn revision() -> u64 {
        0
    }

    pub fn audio_units() -> Vec<PluginInfo> {
        Vec::new()
    }
}

type Outcome = Result<Vec<PluginInfo>, ScanError>;
type Scanner = dyn Fn(&Path) -> Outcome + Send + Sync;
type Lister = dyn Fn() -> Vec<PluginInfo> + Send + Sync;

const TIMEOUT: Duration = Duration::from_secs(20);
/// macOS names its Audio Units within some 10 ms, unless it is very busy. A song that opens
/// with Moss would ask the person to install them otherwise.
const UNITS_AT_START: Duration = Duration::from_millis(200);
const RECENT: usize = 10;
const PARALLEL: usize = 2;

/// Later folders win when two bundles supply the same class.
#[cfg(target_os = "macos")]
pub fn default_plugin_dirs() -> Vec<PathBuf> {
    let mut folders = vec![default_plugin_dir().to_owned()];
    if let Some(home) = std::env::home_dir() {
        folders.push(home.join("Library/Audio/Plug-Ins/VST3"));
    }
    folders.push("/Library/Audio/Plug-Ins/CLAP".into());
    if let Some(home) = std::env::home_dir() {
        folders.push(home.join("Library/Audio/Plug-Ins/CLAP"));
    }
    if let Some(paths) = std::env::var_os("CLAP_PATH") {
        folders.extend(std::env::split_paths(&paths).filter(|p| p.is_absolute()));
    }
    folders
}

/// None while plug-ins are not loaded on Linux and Windows, so nothing is ever installed.
#[cfg(not(target_os = "macos"))]
pub fn default_plugin_dirs() -> Vec<PathBuf> {
    Vec::new()
}

#[derive(Debug, PartialEq, Eq)]
pub enum BundleState {
    Ready(Vec<PluginInfo>),
    Waiting,
    Scanning,
    NeedsAttention { reason: ScanError },
    SwitchedOff,
}

use BundleState::*;

/// Keep the last result while switched off. Switching back on must never
/// trigger another licence window for an unchanged bundle.
pub struct Bundle {
    pub path: PathBuf,
    stamp: Stamp,
    enabled: bool,
    state: BundleState,
    needs_load: bool,
    requested: bool,
}

impl Bundle {
    fn unit(&self) -> Option<[u8; 16]> {
        let id = self.classes().first()?.id;
        (id.format == Format::AudioUnit).then_some(id.class)
    }

    pub fn state(&self) -> &BundleState {
        if self.enabled {
            &self.state
        } else {
            &SwitchedOff
        }
    }

    /// Includes switched-off classes, for Settings only.
    pub fn classes(&self) -> &[PluginInfo] {
        match &self.state {
            Ready(plugins) => plugins,
            _ => &[],
        }
    }

    fn reset(&mut self, stamp: Stamp, requested: bool) {
        self.stamp = stamp;
        self.state = Waiting;
        self.needs_load = false;
        self.requested = requested;
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ScanProgress {
    pub total: usize,
    pub done: usize,
    pub scanning: usize,
    pub paused: bool,
    pub other_copy: bool,
}

#[derive(Default)]
struct Cache {
    bundles: Vec<Bundle>,
    recent: Vec<PluginId>,
    disabled_units: std::collections::BTreeSet<[u8; 16]>,
    paused: bool,
}

impl Cache {
    fn discover(&mut self, folders: &[PathBuf]) {
        let mut previous: HashMap<_, _> = self
            .bundles
            .drain(..)
            .map(|b| (b.path.clone(), b))
            .collect();
        let mut seen = HashSet::new();
        for path in folders.iter().flat_map(|folder| find_bundles(folder)) {
            if !seen.insert(path.clone()) {
                continue;
            }
            let stamp = fingerprint(&path);
            let mut bundle = previous.remove(&path).unwrap_or(Bundle {
                path,
                stamp,
                enabled: true,
                state: Waiting,
                needs_load: false,
                requested: false,
            });
            if bundle.stamp != stamp {
                bundle.reset(stamp, false);
            }
            self.bundles.push(bundle);
        }
    }
}

/// Call poll regularly, including while Settings is closed. No thread is
/// started on a cache hit. Only scan children ever run third-party code.
pub struct PluginLibrary {
    /// Profile bundles are kept out of the system scanner and its cache.
    pub profile: Vec<(PluginInfo, [u8; 16], u64)>,
    file: PathBuf,
    folders: Vec<PathBuf>,
    cache: Cache,
    scan: Arc<Scanner>,
    jobs: Vec<Job>,
    timeouts: usize,
    continued: bool,
    lock: Option<ScanLock>,
    other_copy: bool,
    error: Option<String>,
    list_units: Arc<Lister>,
    /// macOS asks another program for them, which can take most of a minute on a busy Mac.
    listing: Option<mpsc::Receiver<Vec<PluginInfo>>>,
    registry_revision: Option<u64>,
    apple_only: bool,
}

struct Job {
    indices: Vec<usize>,
    worker: thread::JoinHandle<Vec<Option<Outcome>>>,
}

impl PluginLibrary {
    /// Pass [`default_plugin_dirs`] for the system and user plug-in folders.
    /// The last folder has priority. The cache belongs to this Mac only.
    pub fn open(file: impl Into<PathBuf>, folders: Vec<PathBuf>) -> io::Result<Self> {
        let mut library =
            Self::open_with_scanner(file, folders, |path| scan_bundle(path, TIMEOUT))?;
        library.start_units()?;
        Ok(library)
    }

    /// Scripts opt in to Apple units only. Never offer protected third-party units.
    pub fn open_for_script(
        file: impl Into<PathBuf>,
        folders: Vec<PathBuf>,
        apple_units: bool,
    ) -> io::Result<Self> {
        let mut library =
            Self::open_with_scanner(file, folders, |path| scan_bundle(path, TIMEOUT))?;
        if apple_units {
            library.apple_only = true;
            library.start_units()?;
        }
        Ok(library)
    }

    fn start_units(&mut self) -> io::Result<()> {
        self.refresh_units()?;
        self.follow_units(UNITS_AT_START).map(drop)
    }

    /// Until [`Self::poll`] has the new list, the old one stays.
    fn refresh_units(&mut self) -> io::Result<()> {
        if self.listing.is_none() {
            self.registry_revision = Some(registry::revision());
            let list = self.list_units.clone();
            let (units, listing) = mpsc::channel();
            let thread = thread::Builder::new().name("Moss Audio Units".into());
            thread.spawn(move || units.send(list()))?;
            self.listing = Some(listing);
        }
        Ok(())
    }

    /// Returns whether there is a new list of Audio Units, or macOS has just been asked for one.
    fn follow_units(&mut self, patience: Duration) -> io::Result<bool> {
        if let Some(listing) = &self.listing {
            let units = listing.recv_timeout(patience);
            if units != Err(RecvTimeoutError::Timeout) {
                self.listing = None;
                self.replace_units(units.unwrap_or_default());
                return Ok(true);
            }
        }
        let is_old = (self.registry_revision).is_some_and(|known| known != registry::revision());
        let asks = is_old && self.listing.is_none();
        if asks {
            self.refresh_units()?;
        }
        Ok(asks)
    }

    /// To keep them while the rest is read again.
    fn units(&self) -> Vec<PluginInfo> {
        let units = self.bundles().iter().filter(|b| b.unit().is_some());
        units.flat_map(Bundle::classes).cloned().collect()
    }

    fn replace_units(&mut self, units: Vec<PluginInfo>) {
        // Always a suffix, so indices in running scan jobs stay valid.
        self.cache.bundles.retain(|b| b.unit().is_none());
        let mut seen = HashSet::new();
        for info in units {
            if (self.apple_only && &info.id.class[8..12] != b"appl") || !seen.insert(info.id) {
                continue;
            }
            self.cache.bundles.push(Bundle {
                path: info.path.clone(),
                stamp: [0; 6],
                enabled: !self.cache.disabled_units.contains(&info.id.class),
                state: Ready(vec![info]),
                needs_load: false,
                requested: false,
            });
        }
    }

    pub fn open_with_scanner(
        file: impl Into<PathBuf>,
        folders: Vec<PathBuf>,
        scan: impl Fn(&Path) -> Outcome + Send + Sync + 'static,
    ) -> io::Result<Self> {
        let file = file.into();
        if let Some(parent) = file.parent() {
            fs::create_dir_all(parent)?;
        }
        let lock = try_lock(&file)?;
        let mut cache = Cache::read(&file, lock.is_some())?;
        cache.discover(&folders);
        let mut library = Self {
            profile: vec![],
            file,
            folders,
            cache,
            scan: Arc::new(scan),
            jobs: vec![],
            timeouts: 0,
            continued: false,
            other_copy: lock.is_none(),
            lock,
            error: None,
            list_units: Arc::new(registry::audio_units),
            listing: None,
            registry_revision: None,
            apple_only: false,
        };
        if !library.other_copy {
            library.schedule(false)?;
        }
        Ok(library)
    }

    pub fn bundles(&self) -> &[Bundle] {
        &self.cache.bundles
    }

    pub fn plugins(&self) -> Vec<PluginInfo> {
        let mut ids = HashSet::new();
        let mut plugins: Vec<_> = self
            .available()
            .filter(|p| ids.insert(p.id))
            .cloned()
            .collect();
        plugins.sort_by_cached_key(|p| p.name.to_lowercase());
        plugins
    }

    fn available(&self) -> impl Iterator<Item = &PluginInfo> {
        self.profile.iter().map(|(info, _, _)| info).chain(
            self.bundles()
                .iter()
                .rev()
                .filter(|b| b.enabled)
                .flat_map(Bundle::classes),
        )
    }

    pub fn find(&self, id: impl Into<PluginId>) -> Option<&PluginInfo> {
        let id = id.into();
        self.available().find(|p| p.id == id)
    }

    pub fn recent(&self) -> Vec<PluginInfo> {
        self.cache
            .recent
            .iter()
            .filter_map(|&id| self.find(id))
            .cloned()
            .collect()
    }

    pub fn used(&mut self, id: impl Into<PluginId>) -> io::Result<()> {
        let id = id.into();
        if self.find(id).is_some() {
            self.begin_edit()?;
            self.cache.recent.retain(|&old| old != id);
            self.cache.recent.insert(0, id);
            self.cache.recent.truncate(RECENT);
            self.schedule(true)?;
        }
        Ok(())
    }

    pub fn progress(&self) -> ScanProgress {
        // The list of the Audio Units counts like one bundle.
        let listing = usize::from(self.listing.is_some());
        let mut progress = ScanProgress {
            total: self.bundles().len() + listing,
            scanning: listing,
            paused: self.cache.paused,
            other_copy: self.other_copy,
            ..Default::default()
        };
        for bundle in self.bundles() {
            match bundle.state {
                Waiting if bundle.enabled => {}
                Scanning => progress.scanning += 1,
                _ => progress.done += 1,
            }
        }
        progress
    }

    /// Whether plug-ins of this format can still come up by themselves. None do while the scan
    /// is paused, except those that somebody asked for, nor after an error has ended it.
    pub fn is_searching(&self, format: Format) -> bool {
        if format == Format::AudioUnit {
            return self.listing.is_some();
        }
        let has_ended = self.error.is_some() && self.jobs.is_empty();
        let mut bundles = self.bundles().iter().filter(|bundle| {
            crate::library::scan::is_clap(&bundle.path) == (format == Format::Clap)
        });
        bundles.any(|bundle| match bundle.state() {
            Scanning => true,
            Waiting => !has_ended && (bundle.requested || !self.cache.paused),
            _ => false,
        })
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn set_enabled(&mut self, path: &Path, enabled: bool) -> io::Result<()> {
        self.begin_edit()?;
        if let Some(bundle) = self.cache.bundles.iter_mut().find(|b| b.path == path) {
            bundle.enabled = enabled;
            if let Some(id) = bundle.unit() {
                if enabled {
                    self.cache.disabled_units.remove(&id);
                } else {
                    self.cache.disabled_units.insert(id);
                }
            } else if enabled && bundle.state != Scanning {
                let stamp = fingerprint(path);
                if stamp != bundle.stamp {
                    bundle.reset(stamp, false);
                }
            }
        }
        self.schedule(true)
    }

    /// Explicit retries are allowed even while automatic loading is paused.
    pub fn rescan(&mut self, paths: &[PathBuf]) -> io::Result<()> {
        self.begin_edit()?;
        for bundle in &mut self.cache.bundles {
            if bundle.unit().is_none()
                && bundle.enabled
                && bundle.state != Scanning
                && paths.contains(&bundle.path)
            {
                bundle.reset(fingerprint(&bundle.path), true);
            }
        }
        self.schedule(true)
    }

    /// Re-list the folders as well, so installations made since startup appear.
    pub fn scan_new_and_failed(&mut self) -> io::Result<()> {
        if !self.jobs.is_empty() {
            return Err(io::Error::other("Wait for the current scan to finish."));
        }
        self.begin_edit()?;
        let units = self.units();
        self.cache.discover(&self.folders);
        self.replace_units(units);
        if self.registry_revision.is_some() {
            self.refresh_units()?;
        }
        for bundle in &mut self.cache.bundles {
            if matches!(bundle.state(), Waiting | NeedsAttention { .. }) {
                bundle.reset(bundle.stamp, false);
            }
        }
        self.cache.paused = false;
        self.continued = false;
        self.timeouts = 0;
        self.schedule(true)
    }

    pub fn resume(&mut self) -> io::Result<()> {
        self.begin_edit()?;
        self.cache.paused = false;
        self.continued = true;
        self.schedule(true)
    }

    /// Save completed scans and put unfinished ones back in the queue before exit.
    pub fn stop(&mut self) -> io::Result<()> {
        self.other_copy = false;
        if self.lock.is_none() {
            return Ok(());
        }
        self.collect_finished();
        for index in self.jobs.drain(..).flat_map(|job| job.indices) {
            self.cache.bundles[index].state = Waiting;
        }
        self.cache.write(&self.file)
    }

    fn begin_edit(&mut self) -> io::Result<()> {
        if self.lock.is_none() && !self.other_copy {
            self.lock = try_lock(&self.file)?;
        }
        if self.lock.is_none() {
            return Err(io::Error::other(
                "Wait for the other copy of Moss to finish scanning.",
            ));
        }
        Ok(())
    }

    fn keep(&mut self, error: &io::Error) {
        let file = self.file.display();
        self.error = Some(format!("Check permissions on {file}. {error}"));
    }

    pub fn poll(&mut self) -> bool {
        let has_units = self.follow_units(Duration::ZERO);
        match has_units.and_then(|updated| Ok(self.advance()? || updated)) {
            Ok(changed) => changed,
            Err(error) => {
                self.keep(&error);
                if self.jobs.is_empty() {
                    self.lock = None;
                }
                self.other_copy = false;
                true
            }
        }
    }

    fn advance(&mut self) -> io::Result<bool> {
        if self.other_copy {
            let Some(lock) = try_lock(&self.file)? else {
                return Ok(false);
            };
            self.lock = Some(lock);
            self.other_copy = false;
            let units = self.units();
            self.cache = Cache::read(&self.file, true)?;
            self.cache.discover(&self.folders);
            self.replace_units(units);
            self.schedule(false)?;
            return Ok(true);
        }
        let changed = self.collect_finished();
        if changed {
            self.schedule(true)?;
        }
        Ok(changed)
    }

    fn collect_finished(&mut self) -> bool {
        let mut changed = false;
        while let Some(i) = self.jobs.iter().position(|job| job.worker.is_finished()) {
            let job = self.jobs.remove(i);
            let result = job.worker.join().unwrap_or_default();
            let mut results = result.into_iter();
            for index in job.indices {
                let outcome = results
                    .next()
                    .unwrap_or_else(|| Some(Err(ScanError::Crashed("scan stopped".into()))));
                self.finish(index, outcome);
            }
            changed = true;
        }
        changed
    }

    fn finish(&mut self, index: usize, outcome: Option<Outcome>) {
        let bundle = &mut self.cache.bundles[index];
        let Some(outcome) = outcome else {
            bundle.needs_load = true;
            bundle.state = Waiting;
            return;
        };
        if bundle.needs_load {
            if outcome == Err(ScanError::TimedOut) {
                self.timeouts += 1;
                if self.timeouts >= PARALLEL && !self.continued {
                    self.cache.paused = true;
                }
            } else {
                self.timeouts = 0;
            }
        }
        bundle.state = match outcome {
            Ok(plugins) if !plugins.is_empty() => Ready(plugins),
            Ok(_) => NeedsAttention {
                reason: ScanError::Failed("No audio plug-in found.".into()),
            },
            Err(reason) => NeedsAttention { reason },
        };
    }

    fn schedule(&mut self, save: bool) -> io::Result<()> {
        let result = self.dispatch(save);
        // Whoever asked for this can miss it, and nothing goes on after it.
        match &result {
            Ok(()) => self.error = None,
            Err(error) => self.keep(error),
        }
        if self.jobs.is_empty() {
            self.lock = None;
        }
        result
    }

    // Finish the metadata pass even if loading has paused. Run children in
    // pairs, so two slow licence prompts cannot start a third one.
    fn dispatch(&mut self, save: bool) -> io::Result<()> {
        if !self.jobs.is_empty() {
            return self.cache.write(&self.file);
        }
        for bundle in &mut self.cache.bundles {
            if bundle.state == Waiting && crate::library::scan::is_clap(&bundle.path) {
                bundle.needs_load = true;
            }
        }
        let metadata: Vec<_> = self
            .bundles()
            .iter()
            .enumerate()
            .filter(|(_, b)| b.state() == &Waiting && !b.needs_load)
            .map(|(i, _)| i)
            .collect();
        if !metadata.is_empty() {
            if save {
                self.cache.write(&self.file)?;
            }
            for indices in metadata.chunks(metadata.len().div_ceil(PARALLEL)) {
                self.spawn(indices, false)?;
            }
            return Ok(());
        }
        // Give Scan Again priority over the rest of a long queue.
        let waiting = self
            .bundles()
            .iter()
            .enumerate()
            .filter(|(_, b)| b.state() == &Waiting);
        let requested = waiting.clone().filter(|(_, b)| b.requested);
        let automatic = waiting.filter(|(_, b)| !b.requested && !self.cache.paused);
        let load: Vec<_> = requested
            .chain(automatic)
            .take(PARALLEL)
            .map(|(i, _)| i)
            .collect();
        for &i in &load {
            self.cache.bundles[i].state = Scanning;
        }
        // A killed app cannot report the outcome. Record the attempt before
        // starting a child so next launch waits for an explicit retry.
        if save || !load.is_empty() {
            let saved = self.cache.write(&self.file);
            // Only a successfully started worker may remain Scanning.
            for &i in &load {
                self.cache.bundles[i].state = Waiting;
            }
            saved?;
        }
        for i in load {
            self.spawn(&[i], true)?;
        }
        Ok(())
    }

    fn spawn(&mut self, indices: &[usize], load: bool) -> io::Result<()> {
        let paths: Vec<_> = indices
            .iter()
            .map(|&i| self.bundles()[i].path.clone())
            .collect();
        let scan = self.scan.clone();
        let worker = thread::Builder::new()
            .name("Moss plug-in scan".into())
            .spawn(move || {
                crate::library::scan::background_priority();
                paths
                    .iter()
                    .map(|path| {
                        if load {
                            Some(scan(path))
                        } else if bundle::is_for_another_architecture(path) {
                            Some(Err(ScanError::WrongArchitecture))
                        } else {
                            module_info(path).map(Ok)
                        }
                    })
                    .collect()
            })?;
        for &i in indices {
            self.cache.bundles[i].state = Scanning;
        }
        self.jobs.push(Job {
            indices: indices.to_vec(),
            worker,
        });
        Ok(())
    }
}

struct ScanLock(File);

impl Drop for ScanLock {
    fn drop(&mut self) {
        // A concurrent fork can keep a duplicate descriptor alive until exec.
        // Release explicitly so an immediate reopen sees the scan as finished.
        let _ = self.0.unlock();
    }
}

// Lock a separate file because replacing the cache changes its inode.
// Never wait for the other app (which might be in a licence dialog).
fn try_lock(file: &Path) -> io::Result<Option<ScanLock>> {
    let lock = File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .open(file.with_added_extension("lock"))?;
    match lock.try_lock() {
        Ok(()) => Ok(Some(ScanLock(lock))),
        Err(fs::TryLockError::WouldBlock) => Ok(None),
        Err(fs::TryLockError::Error(error)) => Err(error),
    }
}

// Size and both parts of the modification time for Info.plist and the
// executable. A missing file must compare differently from an empty one.
type Stamp = [u64; 6];

/// The length and the time of the last change.
fn stamp_of(meta: &fs::Metadata) -> [u64; 3] {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        [meta.len(), meta.mtime() as u64, meta.mtime_nsec() as u64]
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        [meta.len(), meta.last_write_time(), 0]
    }
}

fn fingerprint(path: &Path) -> Stamp {
    let plist = path.join("Contents/Info.plist");
    let folder = path.join("Contents/MacOS");
    let binary = executable_name(&plist)
        .map(|name| folder.join(name))
        .unwrap_or_else(|| {
            let usual = folder.join(path.file_stem().unwrap_or_default());
            if usual.is_file() {
                return usual;
            }
            fs::read_dir(folder)
                .ok()
                .into_iter()
                .flatten()
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| path.is_file())
                .min()
                .unwrap_or(usual)
        });
    let mut stamp = [u64::MAX; 6];
    for (part, file) in stamp.chunks_mut(3).zip([plist, binary]) {
        if let Ok(meta) = file.metadata() {
            part.copy_from_slice(&stamp_of(&meta));
        }
    }
    stamp
}

#[cfg(target_os = "macos")]
fn executable_name(plist: &Path) -> Option<String> {
    use objc2_foundation::NSPropertyListSerialization;
    let data = NSData::from_vec(fs::read(plist).ok()?);
    // SAFETY: a null format pointer asks Foundation to discard that output.
    let plist = unsafe {
        NSPropertyListSerialization::propertyListWithData_options_format_error(
            &data,
            objc2_foundation::NSPropertyListMutabilityOptions::Immutable,
            std::ptr::null_mut(),
        )
    }
    .ok()?;
    let name = field(plist.downcast_ref::<NSDictionary>()?, "CFBundleExecutable")?;
    (Path::new(&name).file_name()? == name.as_str()).then_some(name)
}

#[cfg(not(target_os = "macos"))]
fn executable_name(_plist: &Path) -> Option<String> {
    None
}

// Versioned binary records. Lengths precede byte strings, so names can
// contain tabs and newlines, and paths need not be UTF-8.
const HEADER: &[u8] = b"MossVST3\x01";

/// Up to Moss 0.2.8, a CLAP bundle with nothing but note effects failed for this
/// reason. Such a bundle is scanned once more.
const NOTES_ONLY: &str = "only note plug-ins found";

fn put(out: &mut Vec<u8>, bytes: &[u8]) {
    out.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
    out.extend_from_slice(bytes);
}

fn bytes<'a>(input: &mut &'a [u8]) -> Option<&'a [u8]> {
    let len = u64::from_le_bytes(input.split_off(..8)?.try_into().ok()?);
    input.split_off(..len as usize)
}

fn string(input: &mut &[u8]) -> Option<String> {
    String::from_utf8(bytes(input)?.to_vec()).ok()
}

// FNV-1a catches damaged records even when lengths still make sense.
fn checksum(data: &[u8]) -> u64 {
    data.iter().fold(0xcbf29ce484222325, |hash, &byte| {
        (hash ^ byte as u64).wrapping_mul(0x100000001b3)
    })
}

impl Cache {
    fn encode(&self) -> Vec<u8> {
        let mut out = HEADER.to_vec();
        out.push(self.paused as u8);
        // Old caches have only VST3 ids. Store AU preferences, never a
        // snapshot of the system registry.
        let extended = !self.disabled_units.is_empty()
            || self.recent.iter().any(|id| id.format != Format::Vst3);
        out.push(self.recent.len() as u8 | (u8::from(extended) << 7));
        for id in &self.recent {
            if extended {
                // To a Moss without CLAP, 2 is an Audio Unit that is not installed.
                out.push(match id.format {
                    Format::Vst3 => 0,
                    Format::AudioUnit => 1,
                    Format::Clap => 2,
                });
            }
            out.extend_from_slice(&id.class);
        }
        if extended {
            out.extend_from_slice(&(self.disabled_units.len() as u32).to_le_bytes());
            for id in &self.disabled_units {
                out.extend_from_slice(id);
            }
        }
        for b in &self.bundles {
            if b.unit().is_some() {
                continue;
            }
            put(&mut out, b.path.as_os_str().as_encoded_bytes());
            for n in b.stamp {
                out.extend_from_slice(&n.to_le_bytes());
            }
            out.push(b.enabled as u8);
            match &b.state {
                Ready(plugins) => {
                    out.push(b'R');
                    out.extend_from_slice(&(plugins.len() as u64).to_le_bytes());
                    for p in plugins {
                        out.extend_from_slice(&p.id.class);
                        // A Moss without CLAP must be able to read past this. If
                        // it threw the list away, it would load every plug-in
                        // again, and some open a licence window then.
                        let categories = match p.id.format {
                            Format::Clap => &format!("{}\0{}", p.categories, p.clap_id),
                            _ => &p.categories,
                        };
                        for value in [&p.name, &p.vendor, &p.version, categories] {
                            put(&mut out, value.as_bytes());
                        }
                    }
                }
                NeedsAttention { reason } => match reason {
                    ScanError::WrongArchitecture => out.push(b'A'),
                    ScanError::TimedOut => out.push(b'T'),
                    ScanError::Crashed(why) => {
                        out.push(b'C');
                        put(&mut out, why.as_bytes());
                    }
                    ScanError::Failed(why) => {
                        out.push(b'F');
                        put(&mut out, why.as_bytes());
                    }
                },
                Scanning if b.needs_load => out.push(b'I'),
                Waiting if b.needs_load => out.push(b'L'),
                _ => out.push(b'W'),
            }
        }
        out.extend_from_slice(&checksum(&out).to_le_bytes());
        out
    }

    fn decode(data: &[u8]) -> Option<Self> {
        let (data, sum) = data.split_last_chunk()?;
        if checksum(data).to_le_bytes() != *sum {
            return None;
        }
        let mut input = data.strip_prefix(HEADER)?;
        let paused = *input.split_off_first()? != 0;
        let tag = *input.split_off_first()?;
        let extended = tag & 128 != 0;
        let count = (tag & 127) as usize;
        if count > RECENT {
            return None;
        }
        let mut recent = Vec::new();
        for _ in 0..count {
            let format = match extended.then(|| input.split_off_first()).flatten() {
                None if extended => return None,
                None | Some(0) => Format::Vst3,
                Some(1) => Format::AudioUnit,
                Some(_) => Format::Clap,
            };
            let class = input.split_off(..16)?.try_into().ok()?;
            recent.push(PluginId { format, class });
        }
        let mut disabled_units = std::collections::BTreeSet::new();
        if extended {
            let count = u32::from_le_bytes(input.split_off(..4)?.try_into().ok()?);
            for _ in 0..count {
                disabled_units.insert(input.split_off(..16)?.try_into().ok()?);
            }
        }
        let mut bundles = Vec::new();
        while !input.is_empty() {
            let path = crate::plugin_info::path_from(bytes(&mut input)?);
            let mut stamp = [0; 6];
            for part in &mut stamp {
                *part = u64::from_le_bytes(input.split_off(..8)?.try_into().ok()?);
            }
            let enabled = *input.split_off_first()? != 0;
            let tag = *input.split_off_first()?;
            let mut state = match tag {
                b'R' => {
                    let count = u64::from_le_bytes(input.split_off(..8)?.try_into().ok()?);
                    if count == 0 {
                        return None;
                    }
                    let mut plugins = Vec::new();
                    for _ in 0..count {
                        let class: [u8; 16] = input.split_off(..16)?.try_into().ok()?;
                        let mut plugin = PluginInfo {
                            path: path.clone(),
                            id: class.into(),
                            clap_id: String::new(),
                            name: string(&mut input)?,
                            vendor: string(&mut input)?,
                            version: string(&mut input)?,
                            categories: string(&mut input)?,
                        };
                        if let Some((categories, id)) = plugin.categories.split_once('\0') {
                            plugin.id = PluginId::clap(id);
                            plugin.clap_id = id.into();
                            plugin.categories = categories.into();
                        }
                        plugins.push(plugin);
                    }
                    Ready(plugins)
                }
                b'W' | b'L' => Waiting,
                _ => NeedsAttention {
                    reason: match tag {
                        b'A' => ScanError::WrongArchitecture,
                        b'T' => ScanError::TimedOut,
                        b'C' => ScanError::Crashed(string(&mut input)?),
                        b'F' => ScanError::Failed(string(&mut input)?),
                        b'I' => ScanError::Failed(
                            "Scan interrupted. Choose Scan Again to retry.".into(),
                        ),
                        _ => return None,
                    },
                },
            };
            if let NeedsAttention { reason } = &state
                && matches!(reason, ScanError::Failed(why) if why.contains(NOTES_ONLY))
            {
                state = Waiting;
            }
            bundles.push(Bundle {
                path,
                stamp,
                enabled,
                state,
                needs_load: tag == b'L',
                requested: false,
            });
        }
        Some(Self {
            bundles,
            recent,
            disabled_units,
            paused,
        })
    }

    fn read(path: &Path, can_repair: bool) -> io::Result<Self> {
        let data = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e),
        };
        if let Some(cache) = Self::decode(&data) {
            return Ok(cache);
        }
        let cache = Self::default();
        if can_repair {
            let mut backup = path.with_added_extension("damaged");
            while backup.try_exists()? {
                backup = path.with_added_extension(format!("{}.damaged", suffix()));
            }
            fs::rename(path, backup)?;
            cache.write(path)?;
        }
        Ok(cache)
    }

    fn write(&self, path: &Path) -> io::Result<()> {
        let tmp = path.with_added_extension(format!("{}.tmp", suffix()));
        let mut file = File::create_new(&tmp)?;
        file.write_all(&self.encode())
            .and_then(|_| file.sync_all())
            .and_then(|_| fs::rename(&tmp, path))
            .inspect_err(|_| {
                let _ = fs::remove_file(tmp);
            })
    }
}

fn suffix() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    format!(
        "{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

const MODULE_INFO: &str = "Contents/Resources/moduleinfo.json";

#[cfg(target_os = "macos")]
fn field(dict: &NSDictionary, key: &str) -> Option<String> {
    let value = dict.objectForKey(&NSString::from_str(key))?;
    let text = value.downcast_ref::<NSString>()?.to_string();
    (!text.trim().is_empty()).then_some(text)
}

// Accept a shell only if we can list every audio class. Otherwise a broken
// entry could silently hide an instrument in the middle of the list.
#[cfg(target_os = "macos")]
fn module_info(path: &Path) -> Option<Vec<PluginInfo>> {
    let bytes = fs::read(path.join(MODULE_INFO)).ok()?;
    autoreleasepool(|_| {
        let json = NSJSONSerialization::JSONObjectWithData_options_error(
            &NSData::from_vec(bytes),
            NSJSONReadingOptions::JSON5Allowed,
        )
        .ok()?;
        let root = json.downcast_ref::<NSDictionary>()?;
        let factory = root.objectForKey(&NSString::from_str("Factory Info"));
        let classes = root.objectForKey(&NSString::from_str("Classes"))?;
        let mut plugins = Vec::new();
        let mut ids = HashSet::new();
        for class in classes.downcast_ref::<NSArray>()? {
            let class = class.downcast_ref::<NSDictionary>()?;
            if field(class, "Category")? != "Audio Module Class" {
                continue;
            }
            let id = field(class, "CID")?;
            let class_id = class_id_from_hex(&id)?;
            if !id.bytes().all(|c| c.is_ascii_hexdigit()) || !ids.insert(class_id) {
                return None;
            }
            let categories = class.objectForKey(&NSString::from_str("Sub Categories"))?;
            let mut parts = Vec::new();
            for value in categories.downcast_ref::<NSArray>()? {
                let part = value.downcast_ref::<NSString>()?.to_string();
                if part.trim().is_empty() {
                    return None;
                }
                parts.push(part);
            }
            if parts.is_empty() {
                return None;
            }
            plugins.push(PluginInfo {
                path: path.to_owned(),
                id: class_id.into(),
                clap_id: String::new(),
                name: field(class, "Name")?,
                vendor: field(class, "Vendor").or_else(|| {
                    field(factory.as_ref()?.downcast_ref::<NSDictionary>()?, "Vendor")
                })?,
                version: field(class, "Version").or_else(|| field(root, "Version"))?,
                categories: parts.join("|"),
            });
        }
        (!plugins.is_empty()).then_some(plugins)
    })
}

#[cfg(not(target_os = "macos"))]
fn module_info(_path: &Path) -> Option<Vec<PluginInfo>> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::sync::{Mutex, atomic::AtomicUsize};
    use std::time::Instant;

    const JSON: &str = r#"{
        // The factory provides defaults for the audio classes.
        "Factory Info": {"Vendor": "北 // Echo",},
        Version: '2.0',
        Classes: [
          {CID: '00112233445566778899AABBCCDDEEFF', Category: 'Audio Module Class',
           Name: 'zither', "Sub Categories": ['Instrument', 'String',],},
          /* Controllers do not appear in the menu. */
          {Category: 'Component Controller Class'},
          {CID: '01010101010101010101010101010101', Category: 'Audio Module Class',
           Name: 'air', Vendor: 'Cloud', Version: '1', "Sub Categories": ['Fx','Delay']},
        ],
    }"#;

    struct Rig {
        dir: PathBuf,
        file: PathBuf,
        folders: Vec<PathBuf>,
        calls: Arc<AtomicUsize>,
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.dir).unwrap();
        }
    }

    impl Rig {
        fn new() -> Self {
            let dir = std::env::temp_dir().join(format!("moss-library-{}", suffix()));
            // An earlier process with the same number may have left one behind.
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir(&dir).unwrap();
            Self {
                file: dir.join("index"),
                folders: vec![dir.join("system"), dir.join("user")],
                dir,
                calls: Arc::default(),
            }
        }

        fn bundle(&self, folder: usize, name: &str, json: &str) -> PathBuf {
            let path = self.folders[folder].join(format!("{name}.vst3"));
            fs::create_dir_all(path.join("Contents/Resources")).unwrap();
            fs::create_dir_all(path.join("Contents/MacOS")).unwrap();
            if !json.is_empty() {
                fs::write(path.join(MODULE_INFO), json).unwrap();
            }
            path
        }

        fn open(&self) -> PluginLibrary {
            let calls = self.calls.clone();
            PluginLibrary::open_with_scanner(&self.file, self.folders.clone(), move |path| {
                calls.fetch_add(1, Ordering::SeqCst);
                match path.file_stem().unwrap().to_str().unwrap() {
                    "crash" => Err(ScanError::Crashed("signal 9".into())),
                    "intel" => Err(ScanError::WrongArchitecture),
                    "empty" => Ok(vec![]),
                    "multi" => Ok((0..12)
                        .map(|i| PluginInfo {
                            path: path.to_owned(),
                            id: [i; 16].into(),
                            clap_id: String::new(),
                            name: format!("Class {i}"),
                            vendor: "Ab\tc\n音".into(),
                            version: "1".into(),
                            categories: "Fx".into(),
                        })
                        .collect()),
                    _ => Err(ScanError::TimedOut),
                }
            })
            .unwrap()
        }

        fn open_with_waiting_scanner(&self) -> (PluginLibrary, mpsc::Sender<()>) {
            let (release, wait) = mpsc::channel();
            let wait = Mutex::new(wait);
            let library =
                PluginLibrary::open_with_scanner(&self.file, self.folders.clone(), move |_| {
                    let _ = wait.lock().unwrap().recv();
                    Ok(vec![])
                })
                .unwrap();
            (library, release)
        }

        fn calls(&self) -> usize {
            self.calls.load(Ordering::SeqCst)
        }
    }

    fn finish(library: &mut PluginLibrary) {
        let deadline = Instant::now() + Duration::from_secs(30);
        while library.progress().scanning > 0 || library.progress().other_copy {
            assert!(Instant::now() < deadline);
            if !library.poll() {
                thread::sleep(Duration::from_millis(1));
            }
            assert_eq!(library.error(), None);
        }
        assert!(!library.poll());
    }

    #[test]
    fn audio_units_follow_registry_changes_and_remember_disabling_and_recents() {
        let rig = Rig::new();
        rig.bundle(0, "shell", JSON);
        let mut library = rig.open();
        finish(&mut library);
        let vst = library.plugins()[0].clone();
        let unit = PluginInfo {
            path: "au:fixture".into(),
            id: PluginId::audio_unit(vst.id.class),
            ..vst.clone()
        };
        library.replace_units(vec![unit.clone()]);
        assert_eq!(library.plugins().len(), 3);
        library.used(vst.id).unwrap();
        library.used(unit.id).unwrap();
        library.set_enabled(&unit.path, false).unwrap();
        let mut library = rig.open();
        library.replace_units(vec![unit.clone()]);
        assert_eq!(library.recent(), std::slice::from_ref(&vst));
        library.set_enabled(&unit.path, true).unwrap();
        assert_eq!(library.recent(), [unit, vst]);
        let local = PluginInfo {
            path: "Local.component".into(),
            id: PluginId::audio_unit([13; 16]),
            ..library.plugins()[0].clone()
        };
        library.profile.push((local.clone(), [1; 16], 1));
        library.replace_units(vec![]);
        assert_eq!(library.find(local.id), Some(&local));
        assert_eq!(library.plugins().len(), 3);
        assert_eq!(rig.calls(), 0);
    }

    fn unit(number: u8) -> PluginInfo {
        PluginInfo {
            path: format!("au:{number}").into(),
            id: PluginId::audio_unit([number; 16]),
            clap_id: String::new(),
            name: "Unit".into(),
            vendor: "Example".into(),
            version: "1.0.0".into(),
            categories: "Fx|Audio Units".into(),
        }
    }

    /// Its slots would ask the person to install them.
    #[test]
    fn a_song_that_opens_with_moss_finds_the_audio_units() {
        let rig = Rig::new();
        let mut library = rig.open();
        library.list_units = Arc::new(|| vec![unit(1)]);
        library.start_units().unwrap();
        assert_eq!(library.find(unit(1).id), Some(&unit(1)));
    }

    #[test]
    fn the_library_says_which_format_it_is_still_looking_for() {
        let searching = |library: &PluginLibrary| {
            [Format::AudioUnit, Format::Vst3, Format::Clap].map(|it| library.is_searching(it))
        };
        let rig = Rig::new();
        let mut library = rig.open();
        assert_eq!(searching(&library), [false; 3], "nothing is there");

        // macOS does not answer yet.
        let (macos, answers) = std::sync::mpsc::channel();
        let answers = std::sync::Mutex::new(answers);
        library.list_units = Arc::new(move || {
            let answer = answers.lock().unwrap().recv_timeout(TIMEOUT / 10);
            answer.unwrap_or_default()
        });
        library.start_units().unwrap();
        assert_eq!(searching(&library), [true, false, false]);
        macos.send(vec![unit(1)]).unwrap();
        finish(&mut library);
        assert_eq!(searching(&library), [false; 3], "the list has come");

        let clap = rig.folders[0].join("bells.clap");
        fs::create_dir_all(&clap).unwrap();
        library.scan_new_and_failed().unwrap();
        assert_eq!(searching(&library), [true, false, true]);
        macos.send(vec![unit(1)]).unwrap();
        finish(&mut library);
        assert_eq!(searching(&library), [false; 3], "everything is known");

        // Another program has installed an Audio Unit.
        library.registry_revision = Some(registry::revision() + 1);
        assert!(library.poll(), "the window has to hear that it goes on");
        assert_eq!(searching(&library), [true, false, false]);
        macos.send(vec![unit(1)]).unwrap();
        finish(&mut library);

        // Each one is too slow, so the scan pauses with some that wait.
        for name in ["slow1", "slow2", "slow3"] {
            rig.bundle(0, name, "");
        }
        let mut library = rig.open();
        assert_eq!(searching(&library), [false, true, false]);
        finish(&mut library);
        assert!(library.progress().paused);
        let waits = |it: &Bundle| it.state() == &Waiting;
        let waiting = library.bundles().iter().find(|it| waits(it)).unwrap();
        let waiting = waiting.path.clone();
        assert_eq!(
            searching(&library),
            [false; 3],
            "nothing comes while it is paused"
        );
        library.rescan(&[waiting]).unwrap();
        assert_eq!(
            searching(&library),
            [false, true, false],
            "somebody asked for it"
        );
        finish(&mut library);
        assert_eq!(searching(&library), [false; 3]);

        // It is not to look for ever for what cannot come any more.
        let rig = Rig::new();
        rig.bundle(0, "slow", "");
        let mut library = rig.open();
        fs::create_dir(&rig.file).unwrap();
        let deadline = Instant::now() + Duration::from_secs(30);
        while library.error().is_none() {
            assert!(Instant::now() < deadline);
            library.poll();
            thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(library.bundles()[0].state(), &Waiting);
        assert_eq!(
            searching(&library),
            [false; 3],
            "the index cannot be written"
        );
        // Somebody tries again, and it still cannot be written.
        library.scan_new_and_failed().unwrap_err();
        assert!(!library.poll());
        assert_eq!(searching(&library), [false; 3], "nothing goes on");
        assert!(library.error().is_some(), "Settings still says why");
    }

    /// Another program of macOS knows them. On a busy Mac it did not answer for most of a
    /// minute, and until then no window of Moss did anything.
    #[test]
    fn moss_goes_on_while_macos_lists_the_audio_units() {
        let rig = Rig::new();
        let mut library = rig.open();
        let (macos, answers) = std::sync::mpsc::channel();
        let answers = std::sync::Mutex::new(answers);
        library.list_units = Arc::new(move || {
            let answer = answers.lock().unwrap().recv_timeout(TIMEOUT / 10);
            answer.unwrap_or_default()
        });
        let answer = |library: &mut PluginLibrary, units: Vec<PluginInfo>| {
            assert_eq!(library.progress().scanning, 1, "It has waited for macOS.");
            assert!(!library.poll());
            macos.send(units).unwrap();
            finish(library);
        };

        library.start_units().unwrap();
        answer(&mut library, vec![unit(1)]);
        assert_eq!(library.find(unit(1).id), Some(&unit(1)));

        // What was there stays until the new list comes.
        library.scan_new_and_failed().unwrap();
        assert_eq!(library.find(unit(1).id), Some(&unit(1)));
        answer(&mut library, vec![unit(2)]);
        assert_eq!(library.find(unit(1).id), None);
        assert_eq!(library.find(unit(2).id), Some(&unit(2)));
    }

    #[test]
    fn shell_metadata_and_folder_priority_survive_restart() {
        let rig = Rig::new();
        let system = rig.bundle(0, "shell", JSON);
        let user = rig.bundle(1, "mine", &JSON.replace("zither", "Zither II"));
        let mut library = rig.open();
        finish(&mut library);
        let list = library.plugins();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].name, "air");
        assert_eq!(list[0].version, "1");
        assert_eq!(list[1].name, "Zither II");
        assert_eq!(list[1].categories, "Instrument|String");
        assert_eq!(list[1].vendor, "北 // Echo");
        assert_eq!(list[1].version, "2.0");
        let id = 0x00112233445566778899aabbccddeeff_u128.to_be_bytes();
        assert_eq!(library.find(id).unwrap().path, user);
        library.set_enabled(&user, false).unwrap();
        fs::remove_file(user.join(MODULE_INFO)).unwrap();
        let mut library = rig.open();
        assert_eq!(library.progress().done, 2);
        assert_eq!(library.find(id).unwrap().path, system);
        assert_eq!(library.bundles()[1].state(), &SwitchedOff);
        library.set_enabled(&user, true).unwrap();
        assert_eq!(library.plugins(), list);
        assert_eq!(rig.calls(), 0);
    }

    #[test]
    fn profile_build_wins_over_an_installed_copy() {
        let rig = Rig::new();
        rig.bundle(0, "shell", JSON);
        let mut library = rig.open();
        finish(&mut library);
        let mut local = library.plugins()[0].clone();
        local.path = "profile/local.vst3".into();
        library.profile.push((local.clone(), [0; 16], 1));
        assert_eq!(library.find(local.id), Some(&local));
        assert_eq!(library.plugins()[0], local);
    }

    #[test]
    fn incomplete_shell_falls_back_as_a_whole_and_keeps_recent_ids() {
        let rig = Rig::new();
        let path = rig.bundle(
            0,
            "multi",
            &JSON.replace("01010101010101010101010101010101", "abcd"),
        );
        let mut library = rig.open();
        finish(&mut library);
        assert_eq!(library.plugins().len(), 12);
        for id in 0..12 {
            library.used([id; 16]).unwrap();
        }
        library.used([7; 16]).unwrap();
        let mut library = rig.open();
        let recent = library.recent();
        assert_eq!(recent.len(), 10);
        assert_eq!(recent[0].vendor, "Ab\tc\n音");
        assert_eq!(
            recent.iter().map(|p| p.id.class[0]).collect::<Vec<_>>(),
            [7, 11, 10, 9, 8, 6, 5, 4, 3, 2]
        );
        library.set_enabled(&path, false).unwrap();
        assert!(library.recent().is_empty());
        assert_eq!(rig.calls(), 1);
    }

    #[test]
    fn failures_persist_until_requested_or_changed() {
        let rig = Rig::new();
        let crash = rig.bundle(0, "crash", "{");
        rig.bundle(0, "empty", "{}");
        rig.bundle(0, "intel", &JSON.replace("Sub Categories", "Other"));
        let mut library = rig.open();
        finish(&mut library);
        assert_eq!(rig.calls(), 3);
        let mut library = rig.open();
        assert_eq!(library.progress().done, 3);
        let errors: Vec<_> = library
            .bundles()
            .iter()
            .map(|b| match b.state() {
                NeedsAttention { reason } => reason,
                _ => panic!(),
            })
            .collect();
        assert!(
            matches!(errors[..], [ScanError::Crashed(s), ScanError::Failed(_), ScanError::WrongArchitecture] if s == "signal 9")
        );
        library.rescan(std::slice::from_ref(&crash)).unwrap();
        finish(&mut library);
        assert_eq!(rig.calls(), 4);
        let binary = crash.join("Contents/MacOS/Actual");
        fs::write(
            crash.join("Contents/Info.plist"),
            "<plist><dict><key>CFBundleExecutable</key><string>Actual</string></dict></plist>",
        )
        .unwrap();
        fs::write(crash.join("Contents/MacOS/AAA"), "ignore").unwrap();
        fs::write(&binary, "a").unwrap();
        finish(&mut rig.open());
        fs::write(&binary, "ab").unwrap();
        finish(&mut rig.open());
        let file = File::options().write(true).open(binary).unwrap();
        file.set_modified(std::time::UNIX_EPOCH + Duration::from_secs(10))
            .unwrap();
        finish(&mut rig.open());
        fs::write(crash.join("Contents/Info.plist"), "changed").unwrap();
        finish(&mut rig.open());
        assert_eq!(rig.calls(), 8);
    }

    #[test]
    fn pause_survives_restart_and_a_second_copy_shares_the_scan() {
        let rig = Rig::new();
        for i in 0..5 {
            rig.bundle(0, &format!("slow{i}"), "");
        }
        rig.bundle(0, "zither", JSON);
        let mut first = rig.open();
        let mut second = rig.open();
        assert!(second.progress().other_copy);
        finish(&mut first);
        finish(&mut second);
        assert_eq!(rig.calls(), 2);
        assert_eq!(first.plugins().len(), 2);
        assert_eq!(second.plugins(), first.plugins());
        assert!(second.progress().paused);
        let mut library = rig.open();
        assert!(library.jobs.is_empty());
        finish(&mut library);
        assert!(library.progress().paused);
        assert_eq!(library.progress().done, 3);
        assert_eq!(rig.calls(), 2);
        library.resume().unwrap();
        finish(&mut library);
        assert_eq!(rig.calls(), 5);
        assert_eq!(library.progress().done, 6);
        assert!(!library.progress().paused);
        rig.bundle(0, "new", JSON);
        library.scan_new_and_failed().unwrap();
        finish(&mut library);
        assert_eq!(library.progress().total, 7);
        assert_eq!(rig.calls(), 7);
    }

    #[test]
    fn interrupted_load_waits_for_retry_and_damaged_cache_is_preserved() {
        let rig = Rig::new();
        let path = rig.bundle(0, "crash", "");
        let mut library = rig.open();
        let deadline = Instant::now() + Duration::from_secs(30);
        while !library.bundles()[0].needs_load {
            assert!(Instant::now() < deadline);
            library.poll();
            thread::sleep(Duration::from_millis(1));
        }
        // The child has started, but no reply has been processed.
        for job in library.jobs.drain(..) {
            job.worker.join().unwrap();
        }
        drop(library);
        let mut library = rig.open();
        finish(&mut library);
        assert!(
            matches!(library.bundles()[0].state(), NeedsAttention { reason: ScanError::Failed(s) } if s.contains("interrupted"))
        );
        assert_eq!(rig.calls(), 1);
        let mut data = fs::read(&rig.file).unwrap();
        data[14] ^= 1;
        fs::write(&rig.file, &data).unwrap();
        fs::write(path.join(MODULE_INFO), JSON).unwrap();
        finish(&mut rig.open());
        assert_eq!(
            fs::read(rig.file.with_added_extension("damaged")).unwrap(),
            data
        );
        assert_eq!(rig.open().plugins().len(), 2);
        assert_eq!(rig.calls(), 1);
    }

    #[test]
    fn quitting_returns_both_loading_bundles_to_the_scan_queue() {
        let rig = Rig::new();
        let ready = rig.bundle(0, "multi", "");
        finish(&mut rig.open());

        let vst = rig.bundle(1, "multi", "");
        let clap = rig.folders[1].join("multi.clap");
        fs::create_dir(&clap).unwrap();
        let (mut library, _release) = rig.open_with_waiting_scanner();
        let deadline = Instant::now() + Duration::from_secs(30);
        while library
            .bundles()
            .iter()
            .any(|b| b.state() == &Scanning && !b.needs_load)
        {
            assert!(Instant::now() < deadline);
            if !library.poll() {
                thread::sleep(Duration::from_millis(1));
            }
        }
        assert_eq!(library.progress().scanning, 2);
        library.stop().unwrap();
        drop(library);

        let mut library = rig.open();
        finish(&mut library);
        assert_eq!(rig.calls(), 3);
        for path in [ready, vst, clap] {
            let bundle = library.bundles().iter().find(|b| b.path == path).unwrap();
            assert!(matches!(bundle.state(), Ready(_)));
        }
    }

    #[test]
    fn quitting_keeps_scan_results_that_have_not_been_polled() {
        let rig = Rig::new();
        for name in ["crash.clap", "multi.clap"] {
            fs::create_dir_all(rig.folders[0].join(name)).unwrap();
        }
        let mut library = rig.open();
        let deadline = Instant::now() + Duration::from_secs(30);
        while library.jobs.iter().any(|job| !job.worker.is_finished()) {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(library.progress().scanning, 2);
        library.stop().unwrap();
        drop(library);

        let mut library = rig.open();
        finish(&mut library);
        assert_eq!(rig.calls(), 2);
        assert!(matches!(
            library.bundles()[0].state(),
            NeedsAttention {
                reason: ScanError::Crashed(_)
            }
        ));
        assert!(matches!(library.bundles()[1].state(), Ready(_)));
    }

    #[test]
    fn quitting_a_waiting_copy_preserves_the_interrupted_scan() {
        let rig = Rig::new();
        fs::create_dir_all(rig.folders[0].join("crash.clap")).unwrap();
        let mut first = rig.open();
        let mut second = rig.open();
        assert!(second.progress().other_copy);
        second.stop().unwrap();
        for job in first.jobs.drain(..) {
            job.worker.join().unwrap();
        }
        drop(first);

        assert!(!second.poll());
        let mut second = rig.open();
        finish(&mut second);
        assert!(matches!(
            second.bundles()[0].state(),
            NeedsAttention { reason: ScanError::Failed(s) } if s.contains("interrupted")
        ));
        assert_eq!(rig.calls(), 1);
    }

    #[test]
    fn quitting_a_waiting_copy_keeps_what_the_other_one_has_found() {
        let rig = Rig::new();
        rig.bundle(0, "multi", "");
        let mut first = rig.open();
        let mut second = rig.open();
        assert!(second.progress().other_copy);
        finish(&mut first);
        second.stop().unwrap();

        assert_eq!(rig.open().plugins().len(), 12);
        assert_eq!(rig.calls(), 1);
    }

    #[test]
    fn quitting_during_scan_again_keeps_the_scan_paused() {
        let rig = Rig::new();
        for name in ["a.clap", "b.clap", "c.clap"] {
            fs::create_dir_all(rig.folders[0].join(name)).unwrap();
        }
        finish(&mut rig.open());
        let (mut library, _release) = rig.open_with_waiting_scanner();
        assert!(library.progress().paused);
        let path = library.bundles()[2].path.clone();
        library.rescan(&[path]).unwrap();
        assert_eq!(library.bundles()[2].state(), &Scanning);
        library.stop().unwrap();
        drop(library);

        let library = rig.open();
        assert!(library.progress().paused);
        assert_eq!(library.bundles()[2].state(), &Waiting);
    }

    #[test]
    fn a_failed_quit_checkpoint_can_be_retried() {
        let rig = Rig::new();
        fs::create_dir_all(rig.folders[0].join("multi.clap")).unwrap();
        let (mut library, _release) = rig.open_with_waiting_scanner();
        let saved = rig.file.with_added_extension("saved");
        fs::rename(&rig.file, &saved).unwrap();
        fs::create_dir(&rig.file).unwrap();
        assert!(library.stop().is_err());
        fs::remove_dir(&rig.file).unwrap();
        fs::rename(saved, &rig.file).unwrap();

        let cache = Cache::read(&rig.file, false).unwrap();
        assert!(matches!(
            cache.bundles[0].state(),
            NeedsAttention { reason: ScanError::Failed(s) } if s.contains("interrupted")
        ));
        library.stop().unwrap();
        drop(library);
        let mut library = rig.open();
        finish(&mut library);
        assert!(matches!(library.bundles()[0].state(), Ready(_)));
        assert_eq!(rig.calls(), 1);
    }

    #[test]
    fn retry_during_pause_only_loads_the_selected_bundle() {
        let rig = Rig::new();
        for name in ["a", "b", "c", "d"] {
            rig.bundle(0, name, "");
        }
        let mut library = rig.open();
        finish(&mut library);
        let selected = library.bundles()[0].path.clone();
        library.rescan(&[selected]).unwrap();
        finish(&mut library);
        assert_eq!(rig.calls(), 3);
        assert_eq!(library.progress().done, 2);
        assert!(library.progress().paused);
        assert_eq!(library.bundles()[2].state(), &Waiting);
    }

    #[test]
    fn failed_checkpoint_does_not_launch_or_leave_a_stuck_scan() {
        let rig = Rig::new();
        rig.bundle(0, "slow", "");
        let mut library = rig.open();
        // Make atomic replacement fail after discovery but before loading.
        fs::create_dir(&rig.file).unwrap();
        let deadline = Instant::now() + Duration::from_secs(30);
        while !library.poll() {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(1));
        }
        assert!(library.error().is_some());
        assert_eq!(library.bundles()[0].state(), &Waiting);
        assert_eq!(rig.calls(), 0);
        fs::remove_dir(&rig.file).unwrap();
        library.scan_new_and_failed().unwrap();
        finish(&mut library);
        assert_eq!(rig.calls(), 1);
    }

    #[test]
    fn switching_off_a_failure_and_last_writer_wins() {
        let rig = Rig::new();
        let path = rig.bundle(0, "slow", "");
        let mut one = rig.open();
        finish(&mut one);
        let mut two = rig.open();
        one.set_enabled(&path, false).unwrap();
        assert_eq!(rig.open().bundles()[0].state(), &SwitchedOff);
        two.set_enabled(&path, true).unwrap();
        assert_eq!(
            rig.open().bundles()[0].state(),
            &NeedsAttention {
                reason: ScanError::TimedOut
            }
        );
        assert_eq!(rig.calls(), 1);
    }

    fn cached(path: &str, id: PluginId, clap_id: &str) -> Bundle {
        Bundle {
            path: path.into(),
            enabled: true,
            stamp: [0; 6],
            needs_load: false,
            requested: false,
            state: Ready(vec![PluginInfo {
                path: path.into(),
                id,
                clap_id: clap_id.into(),
                name: "A".into(),
                vendor: "B".into(),
                version: "1".into(),
                categories: "Fx".into(),
            }]),
        }
    }

    fn legacy_cache() -> Cache {
        let vst = PluginId::vst3([1; 16]);
        Cache {
            recent: vec![vst, PluginId::audio_unit([2; 16])],
            disabled_units: [[3; 16]].into(),
            paused: false,
            bundles: vec![cached("a.vst3", vst, "")],
        }
    }

    #[test]
    fn vst3_and_audio_unit_cache_bytes_stay_the_same() {
        let expected = "4d6f7373565354330100820001010101010101010101010101010101010202020202020202020202020202020201000000030303030303030303030303030303030600000000000000612e76737433000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000015201000000000000000101010101010101010101010101010101000000000000004101000000000000004201000000000000003102000000000000004678387698dcfa5eef28";
        assert_eq!(
            legacy_cache()
                .encode()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>(),
            expected
        );
    }

    #[test]
    fn a_bundle_of_note_effects_that_an_older_moss_refused_is_scanned_again() {
        let failed = |why: &str| Bundle {
            state: NeedsAttention {
                reason: ScanError::Failed(why.into()),
            },
            ..cached("a.clap", PluginId::clap("a"), "a")
        };
        let old = "only note plug-ins found. Moss needs an instrument or audio effect";
        let mut cache = legacy_cache();
        cache.bundles = vec![failed(old), failed("CLAP descriptors")];
        let read = Cache::decode(&cache.encode()).unwrap();
        assert_eq!(read.bundles[0].state, Waiting);
        assert_eq!(read.bundles[1].state, cache.bundles[1].state);
    }

    #[test]
    fn old_reader_reaches_the_end_after_clap_records() {
        let mut cache = legacy_cache();
        let id = PluginId::clap("test");
        cache.recent.push(id);
        cache.bundles.insert(0, cached("b.clap", id, "test"));
        let data = cache.encode();
        let decoded = Cache::decode(&data).unwrap();
        assert_eq!(decoded.bundles[0].classes(), cache.bundles[0].classes());
        let (body, sum) = data.split_last_chunk().unwrap();
        assert_eq!(checksum(body).to_le_bytes(), *sum);
        let mut input = body.strip_prefix(b"MossVST3\x01").unwrap();
        assert_eq!(input.split_off_first(), Some(&0));
        let tag = *input.split_off_first().unwrap();
        assert_ne!(tag & 128, 0);
        let mut recent = Vec::new();
        for _ in 0..tag & 127 {
            let unit = *input.split_off_first().unwrap() != 0;
            let class = input.split_off(..16).unwrap().try_into().unwrap();
            recent.push(if unit {
                PluginId::audio_unit(class)
            } else {
                PluginId::vst3(class)
            });
        }
        assert_eq!(recent[2], PluginId::audio_unit(id.class));
        let count = u32::from_le_bytes(input.split_off(..4).unwrap().try_into().unwrap());
        input.split_off(..16 * count as usize).unwrap();
        let mut categories = Vec::new();
        while !input.is_empty() {
            bytes(&mut input).unwrap();
            input.split_off(..49).unwrap();
            assert_eq!(input.split_off_first(), Some(&b'R'));
            let count = u64::from_le_bytes(input.split_off(..8).unwrap().try_into().unwrap());
            for _ in 0..count {
                input.split_off(..16).unwrap();
                for _ in 0..3 {
                    string(&mut input).unwrap();
                }
                categories.push(string(&mut input).unwrap());
            }
        }
        assert_eq!(categories, ["Fx\0test", "Fx"]);
    }

    #[test]
    fn clap_goes_directly_to_the_child_even_with_vst_metadata() {
        let rig = Rig::new();
        let path = rig.bundle(0, "multi", JSON);
        fs::rename(&path, path.with_extension("clap")).unwrap();
        let mut library = rig.open();
        assert!(library.bundles()[0].needs_load);
        finish(&mut library);
        assert_eq!(rig.calls(), 1);
    }

    #[test]
    #[ignore = "manual count only, reads just moduleinfo.json"]
    fn count_module_info() {
        let paths = crate::find_bundles(crate::default_plugin_dir());
        let mut present = 0;
        let mut usable = 0;
        for path in &paths {
            if path.join(MODULE_INFO).is_file() {
                present += 1;
                usable += usize::from(module_info(path).is_some());
            }
        }
        println!(
            "{usable} usable of {present} metadata files in {} bundles",
            paths.len()
        );
    }
}
