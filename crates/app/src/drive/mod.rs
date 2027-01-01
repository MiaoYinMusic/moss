//! The script runs on GPUI's foreground executor. Both platforms use the same
//! window construction, input dispatch, layout and readback.
pub(super) mod marks;
pub(super) mod plugins;
pub(super) mod project_state;

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail, ensure};
use gpui::{
    AnyWindowHandle, App, AsyncApp, Global, HeadlessAppContext, InputEvent, KeyDownEvent,
    KeyUpEvent, Keystroke, Modifiers, ModifiersChangedEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, OperatingSystem, OwnedMenu, OwnedMenuItem, Pixels, Point,
    QuitMode, ScrollDelta, ScrollEvent, Task, TouchPhase, Window, point, px,
};

use moss_audio_engine::{host_time, host_time_from_nanos, now_nanos};
use moss_project_session::{OfflineInput, Session};

use crate::application::{self, OpenRequests, Parts};
use crate::drive::plugins::WithoutWindows;
use crate::interface_size::{self, InterfaceSize};
use crate::settings::{self, Settings};
use crate::{Args, widgets};

const FRAME: Duration = Duration::from_millis(16);
/// How long a command waits for a window, for example while a project opens.
const WINDOW_LIMIT: Duration = Duration::from_secs(15);
/// How long it looks for what a command should click.
const TARGET_LIMIT: Duration = Duration::from_secs(3);
/// How long `wait-idle` waits for two looks that show the same.
const IDLE_LIMIT: Duration = Duration::from_secs(5);
type Position = Point<Pixels>;
/// With `--language settings`, Moss starts in the language that its profile names. It takes the
/// computer for an English one.
pub const AS_SET: &str = "settings";

#[derive(Default)]
pub struct Options {
    path: PathBuf,
    hidden: bool,
    strict: bool,
    /// What the settings say then. A hidden Moss gets a screen with room for each size.
    interface_size: Option<u16>,
    virtual_interface: bool,
}

/// What the IDs of its inputs begin with, see scripts/virtual-interface.
const VIRTUAL_INTERFACE: &str = "moss-test:";

pub fn options(
    mut args: impl Iterator<Item = OsString>,
) -> Result<(impl Iterator<Item = OsString>, Option<Options>)> {
    let mut options = Options::default();
    let mut rest = Vec::new();
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--drive") => {
                ensure!(
                    options.path.as_os_str().is_empty(),
                    "Supply only one --drive script."
                );
                options.path = args.next().context("--drive needs a script path.")?.into();
                ensure!(
                    !options.path.as_os_str().is_empty(),
                    "Supply a script path."
                );
            }
            Some("--drive-hidden") => options.hidden = true,
            Some("--drive-strict") => options.strict = true,
            Some("--interface-size") => {
                let percent = args
                    .next()
                    .context("--interface-size needs a percentage.")?;
                let percent = percent.to_str().and_then(|it| it.parse().ok());
                let known = percent.filter(|it| interface_size::SIZES.contains(it));
                options.interface_size = Some(
                    known.with_context(|| format!("Use one of {:?}.", interface_size::SIZES))?,
                );
            }
            _ => rest.push(arg),
        }
    }
    let driving = !options.path.as_os_str().is_empty();
    ensure!(
        driving || !(options.hidden || options.strict || options.interface_size.is_some()),
        "Supply --drive SCRIPT with the drive flags."
    );
    if driving && std::env::var("MOSS_DRIVE_VIRTUAL_INTERFACE").as_deref() == Ok("1") {
        ensure!(
            !options.hidden,
            "MOSS_DRIVE_VIRTUAL_INTERFACE=1 needs a visible window. Leave out --drive-hidden."
        );
        options.virtual_interface = true;
    }
    Ok((rest.into_iter(), driving.then_some(options)))
}

pub struct Script {
    lines: BufReader<File>,
    options: Options,
    outcome: Outcome,
}

impl Global for Script {}

/// What a script says in the panels of macOS, which it can neither see nor click.
#[derive(Clone, Default)]
struct Answers(Rc<RefCell<VecDeque<String>>>);
impl Global for Answers {}

pub struct Hidden;
impl Global for Hidden {}

/// Waits for the next answer of the script. `None` if a person sits here.
pub fn panel_answer(cx: &App) -> Option<Task<String>> {
    panel_answer_if(cx, |_| true)
}

pub fn panel_answer_if(cx: &App, accepts: impl Fn(&str) -> bool + 'static) -> Option<Task<String>> {
    let answers = cx.try_global::<Answers>()?.clone();
    Some(cx.spawn(async move |cx| {
        loop {
            {
                let mut queue = answers.0.borrow_mut();
                if let Some(index) = queue.iter().position(|name| accepts(name)) {
                    return queue.remove(index).unwrap();
                }
            }
            cx.background_executor().timer(FRAME).await;
        }
    }))
}

pub fn choose(name: &str, cx: &mut App) {
    cx.default_global::<Answers>()
        .0
        .borrow_mut()
        .push_back(name.to_owned());
}

/// As many as many audio interfaces have.
const INPUTS: usize = 8;

struct Microphone {
    phase: f32,
    input: OfflineInput,
    /// How far a hidden window has come since the project was opened.
    time: Duration,
}

struct Device {
    /// In Hz. 0 is silence, and without a pitch nothing is delivered at all.
    pitch: Cell<Option<f32>>,
    microphone: RefCell<Option<Microphone>>,
}
impl Global for Device {}

/// Before a project is shown, so that a script hears only what it plays itself.
pub fn without_microphone(mut session: Session, cx: &App) -> Session {
    if let Some(device) = cx.try_global::<Device>() {
        *device.microphone.borrow_mut() = Some(Microphone::new(&mut session));
    }
    session
}

impl Microphone {
    fn new(session: &mut Session) -> Self {
        Self {
            phase: 0.0,
            input: session.use_offline_input(INPUTS as u16),
            time: Duration::ZERO,
        }
    }

    fn feed(&mut self, pitch: Option<f32>, frames: usize, at: u64) {
        let Some(pitch) = pitch else { return };
        let step = pitch / moss_project_session::SAMPLE_RATE as f32;
        let loudness = if step > 0.0 { 0.25 } else { 0.0 };
        let samples: Vec<f32> = (0..frames)
            .flat_map(|_| {
                self.phase = (self.phase + step).fract();
                let sample = (self.phase * std::f32::consts::TAU).sin() * loudness;
                (0..INPUTS).map(move |input| sample * 0.8_f32.powi(input as i32))
            })
            .collect();
        self.input.feed(&samples, at);
    }

    /// Only the offline engine sets timestamps. Renders as many whole blocks as
    /// are due before the next event.
    fn advance(&mut self, session: &mut Session, pitch: Option<f32>, elapsed: Duration) {
        let due = host_time_from_nanos(elapsed.as_nanos() as u64);
        while session.host_time() < due {
            let at = session.host_time();
            let frames = session.advance(Duration::from_millis(5)).len() / 2;
            self.feed(pitch, frames, at);
        }
    }
}

fn advance_audio(step: Duration, cx: &mut App) {
    if let Some(project) = application::project(cx).cloned() {
        project.update(cx, |w, cx| {
            let device = cx.global::<Device>();
            if let Some(mic) = device.microphone.borrow_mut().as_mut() {
                mic.time += step;
                mic.advance(w.session_mut(), device.pitch.get(), mic.time);
            }
        });
    }
}

/// Of each hidden window at the usual size of the interface. TestPlatform says so.
const SCALE: f32 = 2.0;
/// Of a screen on which people want a larger interface.
const SCREEN: gpui::Size<Pixels> = gpui::size(px(3840.0), px(2160.0));

/// Moves a hidden window on after so much real time: its song, its timers and its picture,
/// which was drawn `unseen` ago. TestPlatform has a manual clock and no display link.
///
/// The song and the timers go from frame to frame together. A slow computer drops pictures,
/// but no more than three in a row, and is slow as a whole beyond that. If it caught up, a late
/// turn would have more to do than the one before it, end later still, and so on.
fn turn(cx: &mut HeadlessAppContext, passed: Duration, unseen: &mut Duration) {
    let mut left = passed.min(4 * FRAME);
    while !left.is_zero() {
        let step = left.min(FRAME);
        scale(cx);
        cx.update(|cx| advance_audio(step, cx));
        cx.advance_clock(step);
        left -= step;
        *unseen += step;
    }
    if *unseen >= FRAME {
        *unseen = Duration::ZERO;
        let handles = cx.update(|cx| cx.windows());
        for handle in handles {
            let _ = cx.update_window(handle, |_, window, cx| {
                window.simulate_next_frame(cx);
                window.draw(cx).clear(cx);
            });
        }
        cx.update(|cx| marks::note_names(cx));
    }
}

/// What the wrapper around the window system does in a visible Moss, and what the system does after
/// `Window::resize`, which a hidden window does not notice by itself. Before each step of the clock,
/// so that no command that waits at all sees a window with the scale or the size from before.
fn scale(cx: &mut HeadlessAppContext) {
    let (handles, wanted) = cx.update(|cx| (cx.windows(), wanted_scale(cx)));
    for handle in handles {
        let now = cx.update_window(handle, |_, window, _| window.scale_factor());
        if now.is_ok_and(|now| now != wanted) {
            cx.simulate_window_scale_factor_change(handle, wanted);
        }
        let _ = cx.update_window(handle, |_, window, cx| {
            if window.bounds().size != window.viewport_size() {
                window.bounds_changed(cx);
            }
        });
    }
}

/// Of the pictures of a hidden window.
fn wanted_scale(cx: &App) -> f32 {
    SCALE * interface_size::of(cx).factor()
}

/// Whether [`scale`] has something to do in this window.
fn is_behind(window: &Window, cx: &App) -> bool {
    cx.has_global::<Hidden>()
        && (window.scale_factor() != wanted_scale(cx)
            || window.bounds().size != window.viewport_size())
}

/// A visible script follows the clock of the real output.
async fn feed(cx: &AsyncApp) {
    const RATE: f64 = moss_project_session::SAMPLE_RATE;
    const FRAMES: usize = 480;
    let (start, clock) = (Instant::now(), host_time());
    let mut delivered = 0;
    loop {
        pause(Duration::from_millis(5), cx).await;
        let due = (start.elapsed().as_secs_f64() * RATE) as usize;
        cx.update(|cx| {
            let device = cx.global::<Device>();
            while delivered + FRAMES <= due {
                let nanos = (delivered as f64 / RATE * 1e9) as u64;
                delivered += FRAMES;
                if let Some(mic) = device.microphone.borrow_mut().as_mut() {
                    mic.feed(
                        device.pitch.get(),
                        FRAMES,
                        clock + host_time_from_nanos(nanos),
                    );
                }
            }
        });
    }
}

fn clock(cx: &App) -> Result<String> {
    let workspace = application::project(cx).context("Open a project first.")?;
    let session = workspace.read(cx).session();
    Ok(format!(
        "ns {} playhead {} playing {}\n",
        now_nanos(),
        session.playhead(),
        session.transport().playing
    ))
}

/// Where a driven Moss keeps what it remembers, unless `--profile` says it.
fn settings_folder() -> PathBuf {
    std::env::var_os("MOSS_DRIVE_SETTINGS")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join(format!("moss-drive-{}", std::process::id())))
}

type Outcome = Rc<Cell<Option<ExitCode>>>;

struct Ending(Outcome);
impl Global for Ending {}

/// The user has chosen Quit.
pub fn end(cx: &App) {
    if let Some(ending) = cx.try_global::<Ending>() {
        ending.0.set(Some(ExitCode::SUCCESS));
    }
}

pub fn run(options: Options, args: Args) -> ExitCode {
    #[cfg(feature = "offscreen")]
    if args.bench_offscreen {
        eprintln!("Run --bench-offscreen separately from --drive.");
        return ExitCode::FAILURE;
    }
    if args.bench || args.capture.is_some() || args.show.is_some() {
        eprintln!("Use shot in the script. Remove benchmark, capture and preview flags.");
        return ExitCode::FAILURE;
    }
    let file = match File::open(&options.path) {
        Ok(file) => file,
        Err(error) => {
            eprintln!("Cannot open {}. {error}", options.path.display());
            return ExitCode::FAILURE;
        }
    };
    marks::start(args.language.as_deref());
    let folder = args.profile.clone().unwrap_or_else(settings_folder);
    if args.language.as_deref() == Some(AS_SET) {
        settings::start_language(vec!["en".into()], Some(&folder));
    }
    let (mut parts, notice) = match Parts::open(&args, &folder) {
        Ok(parts) => parts,
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::FAILURE;
        }
    };
    // Not before the profile is ours.
    if let Some(percent) = options.interface_size
        && let Err(error) = Settings::load(&folder).and_then(|(mut settings, _)| {
            settings.interface_size = percent;
            settings.save(&folder)
        })
    {
        eprintln!("Cannot write the settings. {error}");
        return ExitCode::FAILURE;
    }
    // Not among the projects of the user, and not in their Trash.
    parts.store.projects = folder.join("Projects");
    parts.store.trash = Some(folder.join("Trash"));
    let hidden = options.hidden;
    if hidden {
        parts.plugins = Rc::new(WithoutWindows(parts.plugins));
    }
    let outcome = Rc::new(Cell::new(None));
    let script = Script {
        lines: BufReader::new(file),
        options,
        outcome: outcome.clone(),
    };
    let open = move |cx: &mut App| open(script, args, parts, notice, cx);
    if hidden {
        let mut cx = HeadlessAppContext::with_platform(
            Arc::new(marks::Watched(
                gpui_platform::current_platform(true).text_system(),
            )),
            Arc::new(()),
            gpui_platform::current_headless_renderer,
        );
        cx.update(open);
        let mut last = Instant::now();
        let mut unseen = Duration::ZERO;
        loop {
            cx.run_until_parked();
            if let Some(code) = outcome.get() {
                cx.update(|cx| marks::look_around(cx));
                drop(cx);
                return marks::report(&folder, code);
            }
            std::thread::sleep(Duration::from_millis(4));
            let now = Instant::now();
            turn(&mut cx, now - last, &mut unseen);
            last = now;
        }
    }
    let size = InterfaceSize::default();
    interface_size::application(&size)
        .with_quit_mode(QuitMode::Explicit)
        .run(move |cx| {
            cx.set_global(size);
            open(cx);
        });
    outcome.get().unwrap_or(ExitCode::SUCCESS)
}

fn open(script: Script, args: Args, mut parts: Parts, notice: Option<String>, cx: &mut App) {
    cx.set_global(Ending(script.outcome.clone()));
    let Options {
        hidden,
        virtual_interface,
        ..
    } = script.options;
    // Whatever a script chooses in the settings, it never hears a person.
    moss_audio_engine::open_only_inputs(VIRTUAL_INTERFACE);
    if hidden {
        parts.output = moss_project_session::Output::Offline;
        // The name of its audio device.
        marks::never_translated("Offline");
        cx.set_global(Hidden);
    }
    if script.options.hidden && script.options.interface_size.is_some() {
        cx.set_global(interface_size::Screen(SCREEN));
    }
    cx.set_global(widgets::Still);
    cx.set_reduce_motion(true);
    // While this is there, no plugins are looked for that the script has not named.
    cx.set_global(script);
    cx.set_global(Answers::default());
    if !virtual_interface {
        cx.set_global(Device {
            pitch: Cell::new(Some(0.0)),
            microphone: RefCell::default(),
        });
        if !hidden {
            cx.spawn(async move |cx| feed(cx).await).detach();
        }
    }
    observe_fields(cx);
    application::install(args, parts, cx);
    application::start(OpenRequests::default(), notice, cx);
    let mut script = cx.remove_global::<Script>();
    if !script.options.hidden {
        cx.activate(true);
    }
    cx.spawn(async move |cx| {
        let result = script.play(cx).await;
        if let Err(error) = &result {
            eprintln!("Drive stopped. {error:#}");
        }
        script.outcome.set(Some(match result {
            Ok(()) => ExitCode::SUCCESS,
            Err(_) => ExitCode::FAILURE,
        }));
        if !script.options.hidden {
            if result.is_err() {
                // AppKit's terminate: always exits with zero.
                cx.update(|cx| cx.shutdown());
                std::process::exit(1);
            }
            cx.update(application::quit_now);
        }
    })
    .detach();
}

#[derive(Debug)]
enum Target<'a> {
    Point(Position),
    Id(&'a str, Position),
    Text(&'a str, Position),
}

#[derive(Debug)]
enum Action<'a> {
    Windows,
    Window(&'a str),
    Key(&'a str, Keystroke),
    Menu(&'a str),
    Type(&'a str),
    PasteFile(&'a str),
    Mouse(&'a str, Target<'a>, Modifiers),
    DragFile(Target<'a>, &'a str),
    DropFile,
    ExitFile,
    Drag(Target<'a>, Target<'a>, Modifiers, Duration),
    Scroll(Target<'a>, Position, Modifiers),
    Pinch(Target<'a>, f32),
    Wait(Duration),
    Until(Option<&'a str>, &'a str, bool, Duration),
    Recorded,
    State(usize, &'a str, Duration),
    Idle,
    Save(&'a str, &'a str),
    Choose(&'a str),
    Offer(crate::updates::Version, &'a str),
    Microphone(Option<f32>),
    Motion(&'a str),
    NewSampler,
    Midi(u8, u8),
    Size(Position),
    FullScreen,
    Quit,
}

fn number(text: &str) -> Result<Pixels> {
    let n: f32 = text
        .parse()
        .with_context(|| format!("Expected a number, got {text:?}"))?;
    ensure!(n.is_finite(), "Expected a finite coordinate.");
    Ok(px(n))
}

fn pair(text: &str) -> Result<Position> {
    let (x, y) = text.split_once(',').context("Use x,y for coordinates.")?;
    Ok(point(number(x)?, number(y)?))
}

fn seconds(text: &str) -> Result<Duration> {
    let seconds = Duration::try_from_secs_f64(text.parse()?)?;
    ensure!(
        Instant::now().checked_add(seconds).is_some(),
        "Wait is too long."
    );
    Ok(seconds)
}

fn key(text: &str) -> Result<Keystroke> {
    let key = Keystroke::parse_with_os(text, OperatingSystem::Mac)?;
    ensure!(!key.key.is_empty(), "Supply a key.");
    Ok(key)
}

/// Scripts name Mac keys. Find the key held here before Shift folds into a sign.
fn bound_here(mac: &Keystroke) -> Keystroke {
    #[cfg(target_os = "macos")]
    {
        mac.clone()
    }
    #[cfg(not(target_os = "macos"))]
    {
        crate::commands::keys_pc::on_keyboard(mac.clone())
    }
}

fn modifiers(text: &str) -> Result<Modifiers> {
    let stroke = key(&format!("{}-x", text.replace(['+', ','], "-")))?;
    ensure!(
        stroke.key == "x" && stroke.modifiers.modified(),
        "Use cmd, shift, ctrl, alt or fn."
    );
    #[cfg(not(target_os = "macos"))]
    let stroke = Keystroke {
        modifiers: crate::commands::keys_pc::on_mouse(stroke.modifiers),
        ..stroke
    };
    Ok(stroke.modifiers)
}

fn word<'a>(rest: &mut &'a str) -> Result<&'a str> {
    let (word, tail) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
    ensure!(!word.is_empty(), "Missing argument.");
    *rest = tail.trim_start();
    Ok(word)
}

fn quoted<'a>(rest: &mut &'a str) -> Result<&'a str> {
    let (text, tail) = rest
        .strip_prefix('"')
        .and_then(|s| s.split_once('"'))
        .context("Enclose visible text in double quotes.")?;
    ensure!(!text.is_empty(), "Supply visible text.");
    *rest = tail;
    Ok(text)
}

fn target<'a>(rest: &mut &'a str) -> Result<Target<'a>> {
    if rest.starts_with('"') {
        let text = quoted(rest)?;
        let offset = if let Some(tail) = rest.strip_prefix('+') {
            *rest = tail;
            pair(word(rest)?)?
        } else {
            ensure!(
                rest.is_empty() || rest.starts_with(char::is_whitespace),
                "Use +dx,dy after text."
            );
            *rest = rest.trim_start();
            Position::default()
        };
        return Ok(Target::Text(text, offset));
    }
    let token = word(rest)?;
    if let Some(id) = token.strip_prefix('#') {
        let (id, delta) = id
            .split_once('+')
            .map_or((id, None), |(id, delta)| (id, Some(delta)));
        ensure!(!id.is_empty(), "Supply an id after #.");
        return Ok(Target::Id(
            id,
            delta.map(pair).transpose()?.unwrap_or_default(),
        ));
    }
    Ok(Target::Point(pair(token)?))
}

fn parse(mut line: &str) -> Result<Action<'_>> {
    let verb = word(&mut line)?;
    let action = match verb {
        "windows" => Action::Windows,
        "offer" => {
            let version =
                crate::updates::Version::parse(word(&mut line)?).context("Supply a version.")?;
            ensure!(!line.is_empty(), "Supply a release notes file.");
            return Ok(Action::Offer(version, line));
        }
        "drag-file" => {
            let at = target(&mut line)?;
            ensure!(!line.is_empty(), "Supply a path for drag-file.");
            return Ok(Action::DragFile(at, line));
        }
        "drop-file" => Action::DropFile,
        "exit-file" => Action::ExitFile,
        "window" | "menu" | "type" | "paste-file" | "choose" | "shot" | "text" | "state"
        | "project" | "clock" => {
            ensure!(!line.is_empty(), "Supply an argument for {verb}.");
            return Ok(match verb {
                "window" => Action::Window(line),
                "menu" => Action::Menu(line),
                "type" => Action::Type(line),
                "paste-file" => Action::PasteFile(line),
                "choose" => Action::Choose(line),
                _ => Action::Save(verb, line),
            });
        }
        "key" | "keydown" | "keyup" => Action::Key(verb, key(word(&mut line)?)?),
        "click" | "double" | "right" | "move" | "down" | "up" | "drag" | "scroll" => {
            let from = target(&mut line)?;
            let to = (verb == "drag").then(|| target(&mut line)).transpose()?;
            let delta = if verb == "scroll" {
                Some(point(number(word(&mut line)?)?, number(word(&mut line)?)?))
            } else {
                None
            };
            let mods = if !line.is_empty() && !line.starts_with(|c: char| c.is_ascii_digit()) {
                modifiers(word(&mut line)?)?
            } else {
                Modifiers::default()
            };
            if let Some(to) = to {
                let ms = if line.is_empty() {
                    160
                } else {
                    word(&mut line)?.parse::<u32>()?
                };
                Action::Drag(from, to, mods, Duration::from_millis(ms.into()))
            } else if let Some(delta) = delta {
                Action::Scroll(from, delta, mods)
            } else {
                Action::Mouse(verb, from, mods)
            }
        }
        "pinch" => Action::Pinch(target(&mut line)?, number(word(&mut line)?)?.into()),
        "size" => Action::Size(pair(word(&mut line)?)?),
        "full-screen" => Action::FullScreen,
        "microphone" => Action::Microphone(match word(&mut line)? {
            "off" => None,
            pitch => Some(pitch.parse()?),
        }),
        "motion" => {
            let kind = word(&mut line)?;
            let is_known = ["on", "reduced", "off"].contains(&kind);
            ensure!(is_known, "Use motion on, motion reduced or motion off.");
            Action::Motion(kind)
        }
        "new-sampler" => Action::NewSampler,
        "midi" => {
            let (key, velocity): (u8, u8) = (word(&mut line)?.parse()?, word(&mut line)?.parse()?);
            ensure!(
                key < 128 && velocity < 128,
                "Use a key and a velocity from 0 to 127."
            );
            Action::Midi(key, velocity)
        }
        "wait" => Action::Wait(seconds(word(&mut line)?)?),
        "wait-state" => {
            let count = if line.starts_with('"') {
                1
            } else {
                word(&mut line)?.parse()?
            };
            let text = quoted(&mut line)?;
            line = line.trim_start();
            let timeout = if line.is_empty() {
                WINDOW_LIMIT
            } else {
                seconds(word(&mut line)?)?
            };
            Action::State(count, text, timeout)
        }
        "wait-recorded" => Action::Recorded,
        "wait-for" | "wait-gone" => {
            let id = if line.starts_with('#') {
                let id = &word(&mut line)?[1..];
                ensure!(!id.is_empty(), "Supply an id after #.");
                Some(id)
            } else {
                None
            };
            let text = if id.is_some() && !line.starts_with('"') {
                ""
            } else {
                quoted(&mut line)?
            };
            line = line.trim_start();
            let timeout = if line.is_empty() {
                Duration::from_secs(5)
            } else {
                seconds(word(&mut line)?)?
            };
            Action::Until(id, text, verb == "wait-for", timeout)
        }
        "wait-idle" => Action::Idle,
        "quit" => Action::Quit,
        _ => bail!("Unknown command {verb:?}."),
    };
    ensure!(line.is_empty(), "Unexpected argument {line:?}.");
    Ok(action)
}

impl Script {
    async fn play(&mut self, cx: &mut AsyncApp) -> Result<()> {
        let mut driver = Driver {
            script: self.options.path.clone(),
            ..Default::default()
        };
        let mut pending = Vec::new();
        let mut n = 0;
        loop {
            // A writer may append in the middle of a UTF-8 character.
            if self.lines.read_until(b'\n', &mut pending)? == 0 {
                pause(FRAME, cx).await;
                continue;
            }
            if !pending.ends_with(b"\n") {
                continue;
            }
            let bytes = std::mem::take(&mut pending);
            let input = String::from_utf8_lossy(&bytes);
            let line = input.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            n += 1;
            let result = match std::str::from_utf8(&bytes)
                .map_err(anyhow::Error::from)
                .and_then(|_| parse(line))
            {
                Ok(action) => {
                    driver.follow_windows(cx).await?;
                    driver.execute(action, cx).await
                }
                Err(error) => Err(error),
            };
            // Input can be a creation key or an invitation.
            let line = if line.split_whitespace().next() == Some("type") {
                "type [private]"
            } else {
                line
            };
            let reply = match &result {
                Ok(extra) => format!("ok {n} {line}{extra}"),
                Err(error) => format!("failed {n} {line}: {error:#}"),
            };
            {
                let mut out = io::stdout().lock();
                writeln!(out, "{}", reply.replace(['\r', '\n'], " "))?;
                out.flush()?;
            }
            if self.options.strict {
                result?;
            }
            if line == "quit" {
                return Ok(());
            }
        }
    }
}

/// A story asks for at least so many, or with 0 for none at all.
fn is_enough(found: usize, count: usize) -> bool {
    found >= count && (count > 0 || found == 0)
}

async fn pause(duration: Duration, cx: &AsyncApp) {
    cx.background_executor().timer(duration).await;
}

/// `path` names the menus from left to right, as in `File > Open Recent > Song`.
fn menu_action(menus: Vec<OwnedMenu>, path: &str) -> Option<Box<dyn gpui::Action>> {
    let mut rows: Vec<_> = menus.into_iter().map(OwnedMenuItem::Submenu).collect();
    for wanted in path.split(" > ") {
        let row = rows.into_iter().find(|row| match row {
            OwnedMenuItem::Submenu(menu) => marks::clean(&menu.name) == wanted,
            OwnedMenuItem::Action { name, .. } => marks::clean(name) == wanted,
            _ => false,
        });
        rows = match row? {
            OwnedMenuItem::Submenu(menu) => menu.items,
            OwnedMenuItem::Action {
                action, disabled, ..
            } => return (!disabled).then_some(action),
            _ => return None,
        };
    }
    None
}

fn windows(cx: &mut AsyncApp) -> Result<Vec<(AnyWindowHandle, String)>> {
    let mut handles = cx.update(|cx| cx.windows());
    handles.sort_by_key(|w| w.window_id().as_u64());
    handles
        .into_iter()
        .map(|handle| {
            let title = handle.update(cx, |_, w, _| w.window_title())?;
            marks::shown(&title);
            let title = marks::clean(&title);
            let alias = match handle.root_entity_type_name().rsplit("::").next() {
                Some("ProjectWindow") => "main",
                Some("SettingsWindow") => "Settings",
                Some("NotesWindow") => "Notes",
                Some("StartWindow") => "Start",
                _ => "",
            };
            Ok((
                handle,
                if title.is_empty() || alias.contains(&title) {
                    alias.to_owned()
                } else {
                    format!("{alias} {title}").trim().to_owned()
                },
            ))
        })
        .collect()
}

fn draw(window: &mut Window, cx: &mut App) -> Vec<widgets::Control> {
    cx.set_global(widgets::Registry::default());
    window.refresh();
    window.draw(cx).clear(cx);
    let mut controls = cx.remove_global::<widgets::Registry>().0;
    // A popup adds the selected label to its otherwise empty button.
    controls.dedup_by(|a, b| {
        if a.id == b.id && a.bounds == b.bounds {
            b.text = a.text.clone();
            true
        } else {
            false
        }
    });
    note_fields(window, cx, &mut controls);
    marks::clean_controls(&mut controls);
    controls
}

impl Target<'_> {
    fn resolve(&self, controls: &[widgets::Control], top: Pixels) -> Option<Position> {
        let (control, offset) = match self {
            Self::Point(p) => return Some(point(p.x, p.y + top)),
            Self::Id(id, offset) => (controls.iter().rev().find(|c| c.id.as_ref() == *id), offset),
            Self::Text(text, offset) => (
                controls.iter().rev().find(|c| c.text.as_ref() == *text),
                offset,
            ),
        };
        Some(control?.bounds.center() + *offset)
    }
}

fn state(cx: &mut App) -> String {
    marks::clean(&project_state::read(cx))
}

fn dump(controls: &[widgets::Control]) -> String {
    use std::fmt::Write;
    let mut output = String::new();
    for c in controls {
        let b = c.bounds;
        let _ = writeln!(
            output,
            "#{:<16} {:?} {} {} {} {}",
            c.id.as_ref(),
            c.text.as_ref(),
            f32::from(b.left()),
            f32::from(b.top()),
            f32::from(b.size.width),
            f32::from(b.size.height)
        );
    }
    output
}

struct Driver {
    script: PathBuf,
    /// `None` before the first one is there.
    window: Option<AnyWindowHandle>,
    pointer: Position,
    pressed: bool,
}

impl Default for Driver {
    fn default() -> Self {
        Self {
            script: PathBuf::new(),
            window: None,
            pointer: point(px(8.), px(8.)),
            pressed: false,
        }
    }
}

impl Driver {
    /// Goes on in another window if this one has been closed, for example the one
    /// of the project that the start window has opened.
    async fn follow_windows(&mut self, cx: &mut AsyncApp) -> Result<()> {
        let start = Instant::now();
        while !self.find_window(cx)? {
            ensure!(start.elapsed() < WINDOW_LIMIT, "Moss has no open window.");
            pause(FRAME, cx).await;
        }
        Ok(())
    }

    fn find_window(&mut self, cx: &mut AsyncApp) -> Result<bool> {
        let open = windows(cx)?;
        if !open.iter().any(|(window, _)| Some(*window) == self.window) {
            let is_main = |(_, name): &&(AnyWindowHandle, String)| name.starts_with("main");
            let next = open.iter().find(is_main).or(open.first());
            self.window = next.map(|(window, _)| *window);
            self.pressed = false;
        }
        Ok(self.window.is_some())
    }

    fn update<R>(
        &self,
        cx: &mut AsyncApp,
        run: impl FnOnce(&mut Window, &mut App) -> R,
    ) -> Result<R> {
        let window = self.window.context("Moss has no open window.")?;
        window.update(cx, |_, window, cx| run(window, cx))
    }

    /// Where the content of the window begins. Scripts give the places and
    /// sizes of a Mac, where the menu bar is not in the window.
    fn top(&self) -> Pixels {
        #[cfg(not(target_os = "macos"))]
        if let Some(window) = self.window
            && matches!(
                window.root_entity_type_name().rsplit("::").next(),
                Some("ProjectWindow" | "StartWindow")
            )
        {
            return px(crate::app_menu::STRIP_HEIGHT);
        }
        px(0.)
    }

    fn frame(&self, cx: &mut AsyncApp) -> Result<Vec<widgets::Control>> {
        self.update(cx, draw)
    }

    /// The controls as the last command has left them. The window learns only every 10 ms what
    /// has changed. Until then the inspector has the strip of the track before, for example.
    /// No person is that quick, but a script is.
    async fn look(&self, cx: &mut AsyncApp) -> Result<Vec<widgets::Control>> {
        pause(FRAME, cx).await;
        self.frame(cx)
    }

    async fn execute(&mut self, action: Action<'_>, cx: &mut AsyncApp) -> Result<String> {
        // It can close the song before the next picture.
        cx.update(|cx| marks::note_names(cx));
        match action {
            Action::Windows => {
                return Ok(windows(cx)?
                    .iter()
                    .enumerate()
                    .map(|(i, (_, name))| format!(" {}={name:?}", i + 1))
                    .collect());
            }
            Action::Window(name) => self.select_window(name, cx).await?,
            Action::Wait(duration) => pause(duration, cx).await,
            Action::State(count, text, timeout) => {
                let start = Instant::now();
                loop {
                    let now = cx.update(state);
                    let found = now.matches(text).count();
                    if is_enough(found, count) {
                        break;
                    }
                    if start.elapsed() >= timeout {
                        // It stays there, so without the invitation.
                        let public = now.lines().filter(|line| !line.starts_with("invite "));
                        let public = public.collect::<Vec<_>>().join("\n");
                        let _ = fs::write("last-state.txt", public);
                        bail!(
                            "State contains {text:?} {found} times instead of {count}. \
                             See last-state.txt."
                        );
                    }
                    pause(FRAME, cx).await;
                }
            }
            Action::Recorded => {
                let start = Instant::now();
                while cx
                    .update(|cx| {
                        application::project(cx)
                            .map(|w| w.read(cx).session().has_pending_recording())
                    })
                    .context("Open a project first.")?
                {
                    ensure!(
                        start.elapsed() < WINDOW_LIMIT,
                        "Recording has not finished."
                    );
                    pause(FRAME, cx).await;
                }
            }
            Action::Idle => self.wait_idle(cx).await?,
            Action::Until(id, text, visible, timeout) => {
                self.wait_for(id, text, visible, timeout, cx).await?
            }
            Action::Save(kind, path) => match kind {
                "state" => fs::write(path, cx.update(state))?,
                // The human-readable state rounds numbers and omits identities. The
                // ordered maps in Project also let scripts diff the entire shared model.
                "project" => {
                    let project = cx.update(|cx| {
                        let w = application::project(cx).context("Open a project first.")?;
                        Ok::<_, anyhow::Error>(format!("{:#?}\n", w.read(cx).project()))
                    })?;
                    fs::write(path, project)?;
                }
                "clock" => fs::write(path, cx.update(|cx| clock(cx))?)?,
                "text" => {
                    let top = self.top();
                    let mut controls = self.look(cx).await?;
                    for control in &mut controls {
                        control.bounds.origin.y -= top;
                    }
                    fs::write(path, dump(&controls))?
                }
                _ => {
                    if self.update(cx, |w, cx| is_behind(w, cx))? {
                        pause(FRAME, cx).await;
                    }
                    self.update(cx, |w, cx| {
                        draw(w, cx);
                        let mut image = w.render_to_image()?;
                        arrow(&mut image, self.pointer, w.scale_factor());
                        image.save(path)?;
                        Ok::<_, anyhow::Error>(())
                    })??
                }
            },
            Action::Key(verb, stroke) => self.press(verb, stroke, cx).await?,
            Action::Menu(path) => self.choose_in_menu(path, cx).await?,
            Action::Type(text) => {
                marks::never_translated(text);
                self.frame(cx)?;
                self.update(cx, |w, cx| type_text(w, cx, text))??;
            }
            Action::PasteFile(path) => {
                // Only TestPlatform has a private clipboard. Keep the contents
                // out of the command file and the replies, even on failure.
                ensure!(
                    cx.update(|cx| cx.has_global::<Hidden>()),
                    "Use --drive-hidden to paste a file."
                );
                let text = fs::read_to_string(path)?;
                cx.update(|cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(text)));
                self.press("key", key("cmd-v")?, cx).await?;
            }
            Action::Size(size) => {
                let top = self.top();
                self.update(cx, |w, cx| {
                    w.resize(gpui::size(size.x, size.y + top));
                    // Hidden windows do not notice by themselves.
                    w.bounds_changed(cx);
                })?;
            }
            Action::FullScreen => {
                ensure!(
                    !cx.update(|cx| cx.has_global::<Hidden>()),
                    "A hidden window has no full screen."
                );
                self.update(cx, |w, _| w.toggle_fullscreen())?;
            }
            Action::Offer(version, path) => {
                let notes = fs::read_to_string(self.script.with_file_name(path))?;
                marks::never_translated(&notes);
                cx.update(|cx| crate::updates::show_offer(version, &notes, cx));
            }
            Action::Choose(answer) => {
                cx.update(|cx| choose(answer, cx));
            }
            Action::Microphone(pitch) => {
                cx.update(|cx| {
                    let device = cx
                        .try_global::<Device>()
                        .context("The virtual interface has replaced the pretended microphone.")?;
                    device.pitch.set(pitch);
                    Ok::<_, anyhow::Error>(())
                })?;
            }
            Action::Motion(kind) => cx.update(|cx| {
                if kind == "off" {
                    cx.set_global(widgets::Still);
                } else if cx.has_global::<widgets::Still>() {
                    cx.remove_global::<widgets::Still>();
                }
                cx.set_reduce_motion(kind != "on");
            }),
            Action::NewSampler => crate::effect_panel::open_the_new_sampler(),
            Action::Midi(key, velocity) => cx.update(|cx| {
                let workspace = application::project(cx).context("Open a project first.")?;
                let session = workspace.read(cx).session();
                session.keyboards().inject(moss_project_session::MidiEvent {
                    source: 0,
                    host_time: session.host_time(),
                    channel: 0,
                    message: moss_midi_input::Message::NoteOn { key, velocity },
                });
                anyhow::Ok(())
            })?,
            Action::Mouse(verb, target, mods) => self.mouse(verb, target, mods, cx).await?,
            Action::DragFile(at, path) => {
                let [position] = self.positions([at], cx).await?;
                self.pointer = position;
                let paths = gpui::ExternalPaths([path.into()].into_iter().collect());
                self.event(
                    gpui::FileDropEvent::Entered { position, paths },
                    Modifiers::default(),
                    cx,
                )?;
                self.event(
                    gpui::FileDropEvent::Pending { position },
                    Modifiers::default(),
                    cx,
                )?;
            }
            Action::DropFile => {
                let position = self.pointer;
                self.update(cx, |window, cx| {
                    let event = gpui::FileDropEvent::Submit { position };
                    window.dispatch_event(event.to_platform_input(), cx);
                    change_modifiers(window, cx, Modifiers::default());
                })?
            }
            Action::ExitFile => {
                self.event(gpui::FileDropEvent::Exited, Modifiers::default(), cx)?
            }
            Action::Drag(from, to, mods, duration) => {
                self.drag(from, to, mods, duration, cx).await?
            }
            Action::Pinch(target, delta) => {
                let [position] = self.positions([target], cx).await?;
                let modifiers = Modifiers::default();
                self.move_to(position, modifiers, cx)?;
                self.event(
                    gpui::PinchEvent {
                        position,
                        delta,
                        modifiers,
                        phase: TouchPhase::Started,
                    },
                    modifiers,
                    cx,
                )?;
            }
            Action::Scroll(target, delta, modifiers) => {
                let [position] = self.positions([target], cx).await?;
                self.move_to(position, modifiers, cx)?;
                self.event(
                    ScrollEvent {
                        position,
                        delta: ScrollDelta::Pixels(delta),
                        modifiers,
                        touch_phase: TouchPhase::Started,
                        ..Default::default()
                    },
                    modifiers,
                    cx,
                )?;
            }
            Action::Quit => {}
        }
        Ok(String::new())
    }

    async fn select_window(&mut self, name: &str, cx: &mut AsyncApp) -> Result<()> {
        let start = Instant::now();
        let window = loop {
            let list = windows(cx)?;
            let entry = match name.parse::<usize>() {
                Ok(index) => index.checked_sub(1).and_then(|i| list.get(i)),
                Err(_) => list
                    .iter()
                    .find(|(_, title)| title.to_lowercase().contains(&name.to_lowercase())),
            };
            if let Some(entry) = entry {
                break entry.0;
            }
            ensure!(
                start.elapsed() < WINDOW_LIMIT,
                "No window {name:?}. Try windows."
            );
            pause(FRAME, cx).await;
        };
        self.window = Some(window);
        self.pressed = false;
        self.update(cx, |w, _| w.activate_window())
    }

    /// In the menu bar at the top of the screen, which scripts cannot see.
    async fn choose_in_menu(&self, path: &str, cx: &mut AsyncApp) -> Result<()> {
        let start = Instant::now();
        loop {
            self.frame(cx)?;
            let action = cx.update(|cx| menu_action(cx.get_menus()?, path));
            if let Some(action) = action
                && self.update(cx, |w, cx| w.is_action_available(&*action, cx))?
            {
                return self.update(cx, |w, cx| w.dispatch_action(action, cx));
            }
            ensure!(
                start.elapsed() < TARGET_LIMIT,
                "The menu bar has no {path:?}, or it is grey now."
            );
            pause(FRAME, cx).await;
        }
    }

    async fn wait_idle(&self, cx: &mut AsyncApp) -> Result<()> {
        // Meters and the playhead keep animating. Wait for input and
        // the layout of controls to settle, not for all painting to stop.
        let clock = cx.background_executor().clone();
        let (mut previous, mut start) = (None, None);
        loop {
            // Two looks can lie further apart than the limit, and then a single change between
            // them looks like one that goes on. So the last look begins after the limit.
            let is_last = start.is_some_and(|start| clock.now() - start >= IDLE_LIMIT);
            let controls = self.look(cx).await?;
            let pending = self.update(cx, |w, _| w.has_pending_keystrokes())?;
            let current = Some((cx.update(|cx| cx.windows()), controls));
            let same = previous == current;
            if same && !pending {
                return Ok(());
            }
            if is_last {
                ensure!(!same, "A key command still waits for its next key.");
                bail!("Controls are still changing. Wait for a specific label instead.");
            }
            // The first look can take that long, too.
            start.get_or_insert_with(|| clock.now());
            previous = current;
        }
    }

    async fn wait_for(
        &mut self,
        id: Option<&str>,
        text: &str,
        visible: bool,
        timeout: Duration,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        let start = Instant::now();
        loop {
            // The text may be in the window that comes next.
            let controls = match self.find_window(cx)? {
                true => self.frame(cx)?,
                false => Vec::new(),
            };
            let found = controls
                .iter()
                .any(|c| id.is_none_or(|id| c.id.as_ref() == id) && c.text.contains(text));
            if found == visible {
                break;
            }
            ensure!(
                start.elapsed() < timeout,
                "Waited {:.2} s for {}{text:?} to {}.",
                start.elapsed().as_secs_f64(),
                id.map_or_else(String::new, |id| format!("#{id} ")),
                if visible { "appear" } else { "disappear" }
            );
            pause(FRAME.min(timeout.saturating_sub(start.elapsed())), cx).await;
        }
        Ok(())
    }

    async fn press(&self, verb: &str, stroke: Keystroke, cx: &mut AsyncApp) -> Result<()> {
        let stroke = bound_here(&stroke);
        let held = stroke.modifiers;
        let stroke = crate::commands::sent(stroke);
        self.frame(cx)?;
        self.update(cx, |w, cx| {
            change_modifiers(w, cx, held);
            if verb == "key" {
                w.dispatch_keystroke(stroke.clone(), cx);
            } else if verb == "keydown" {
                w.dispatch_event(
                    KeyDownEvent {
                        keystroke: stroke.clone().with_simulated_ime(),
                        is_held: false,
                        prefer_character_input: false,
                    }
                    .to_platform_input(),
                    cx,
                );
            }
            if verb != "keydown" {
                w.dispatch_event(KeyUpEvent { keystroke: stroke }.to_platform_input(), cx);
                change_modifiers(w, cx, Modifiers::default());
            }
        })?;
        // Settings and other secondary windows open asynchronously.
        pause(FRAME, cx).await;
        Ok(())
    }

    async fn positions<const N: usize>(
        &self,
        targets: [Target<'_>; N],
        cx: &mut AsyncApp,
    ) -> Result<[Position; N]> {
        let clock = cx.background_executor().clone();
        let mut start = None;
        loop {
            let controls = self.look(cx).await?;
            // The first look can take longer than the limit.
            let start = *start.get_or_insert_with(|| clock.now());
            let mut positions = [Position::default(); N];
            let mut missing = None;
            for (target, pos) in targets.iter().zip(&mut positions) {
                if let Some(point) = target.resolve(&controls, self.top()) {
                    *pos = point;
                } else {
                    missing = Some(target);
                    break;
                }
            }
            let Some(target) = missing else {
                return Ok(positions);
            };
            let waited = clock.now() - start;
            ensure!(
                waited < TARGET_LIMIT,
                "Target {target:?} still not there {:.2} s after the first look. \
                 Check text output or use x,y.",
                waited.as_secs_f64()
            );
        }
    }

    async fn mouse(
        &mut self,
        verb: &str,
        target: Target<'_>,
        mods: Modifiers,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        let [pos] = self.positions([target], cx).await?;
        let button = if verb == "right" {
            MouseButton::Right
        } else {
            MouseButton::Left
        };
        if verb != "up" {
            self.move_to(pos, mods, cx)?;
        }
        for count in 1..=if verb == "double" { 2 } else { 1 } {
            if !matches!(verb, "move" | "up") {
                self.button(pos, button, true, count, mods, cx)?;
            }
            if !matches!(verb, "move" | "down") {
                self.button(pos, button, false, count, mods, cx)?;
            }
        }
        Ok(())
    }

    async fn drag(
        &mut self,
        from: Target<'_>,
        to: Target<'_>,
        mods: Modifiers,
        duration: Duration,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        let [from, to] = self.positions([from, to], cx).await?;
        self.move_to(from, mods, cx)?;
        self.button(from, MouseButton::Left, true, 1, mods, cx)?;
        // Like the song, by the clock of the window.
        let clock = cx.background_executor().clone();
        let start = clock.now();
        let steps = (duration.as_millis().div_ceil(16) as u32).max(4);
        for i in 1..=steps {
            let t = i as f32 / steps as f32;
            // Also when it is late, the sound goes on between two steps.
            let delay = duration.mul_f32(t).saturating_sub(clock.now() - start);
            pause(delay.max(Duration::from_millis(5)), cx).await;
            self.move_to(from + (to - from) * t, mods, cx)?;
        }
        self.button(to, MouseButton::Left, false, 1, mods, cx)?;
        Ok(())
    }

    fn event(&self, event: impl InputEvent, mods: Modifiers, cx: &mut AsyncApp) -> Result<()> {
        self.update(cx, |window, cx| {
            change_modifiers(window, cx, mods);
            window.dispatch_event(event.to_platform_input(), cx);
        })
    }

    fn move_to(
        &mut self,
        position: Position,
        modifiers: Modifiers,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        self.pointer = position;
        self.event(
            MouseMoveEvent {
                position,
                modifiers,
                pressed_button: self.pressed.then_some(MouseButton::Left),
            },
            modifiers,
            cx,
        )
    }

    fn button(
        &mut self,
        position: Position,
        button: MouseButton,
        down: bool,
        click_count: usize,
        modifiers: Modifiers,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        self.pointer = position;
        self.pressed = down;
        if down {
            self.event(
                MouseDownEvent {
                    position,
                    button,
                    modifiers,
                    click_count,
                    first_mouse: false,
                },
                modifiers,
                cx,
            )?;
            // Drag listeners can be installed by the render following a press.
            self.frame(cx)?;
        } else {
            self.event(
                MouseUpEvent {
                    position,
                    button,
                    modifiers,
                    click_count,
                },
                modifiers,
                cx,
            )?;
            self.update(cx, |w, cx| change_modifiers(w, cx, Modifiers::default()))?;
        }
        Ok(())
    }
}

fn change_modifiers(window: &mut Window, cx: &mut App, modifiers: Modifiers) {
    if window.modifiers() != modifiers {
        window.dispatch_event(
            ModifiersChangedEvent {
                modifiers,
                ..Default::default()
            }
            .to_platform_input(),
            cx,
        );
    }
}

fn arrow(image: &mut image::RgbaImage, position: Position, scale: f32) {
    // White rim stays visible over both the dark editor and colored regions.
    const SHAPE: &[&str] = &[
        "w",
        "ww",
        "wbw",
        "wbbw",
        "wbbbw",
        "wbbbbw",
        "wbbbbbw",
        "wbbbbbbw",
        "wbbbbbbbw",
        "wbbbbbbbbw",
        "wbbbbbwwwww",
        "wbbwwbw",
        "wbw wbbw",
        "ww   wbw",
        "w    wbbw",
        "      ww",
    ];
    for y in 0..(SHAPE.len() as f32 * scale).ceil() as usize {
        let row = SHAPE[(y as f32 / scale) as usize];
        for x in 0..(row.len() as f32 * scale).ceil() as usize {
            let color = match row.as_bytes()[(x as f32 / scale) as usize] {
                b'w' => 255,
                b'b' => 0,
                _ => continue,
            };
            let x = (f32::from(position.x) * scale).round() as i64 + x as i64;
            let y = (f32::from(position.y) * scale).round() as i64 + y as i64;
            if x >= 0
                && y >= 0
                && let Some(pixel) = image.get_pixel_mut_checked(x as u32, y as u32)
            {
                *pixel = image::Rgba([color, color, color, 255]);
            }
        }
    }
}

#[derive(Default)]
struct Fields(Vec<gpui::WeakEntity<crate::widgets::text_field::TextField>>);
impl Global for Fields {}

fn observe_fields(cx: &mut App) {
    cx.set_global(Fields::default());
    cx.observe_new::<crate::widgets::text_field::TextField>(|_, _, cx| {
        let field = cx.weak_entity();
        let fields = &mut cx.global_mut::<Fields>().0;
        fields.retain(|f| f.upgrade().is_some());
        fields.push(field);
    })
    .detach();
}

// Fields paint their own text. Match their painted border to the input
// handler's hit test, without assuming any particular window size or font.
fn note_fields(window: &mut Window, cx: &mut App, controls: &mut Vec<widgets::Control>) {
    use gpui::{EntityInputHandler, Focusable};
    let fields = cx.global::<Fields>().0.clone();
    for field in fields.iter().filter_map(|field| field.upgrade()) {
        if !field.read(cx).focus_handle(cx).is_rendered(window) {
            continue;
        }
        // GPUI masks a rounded border into strips. Only its full bounds
        // have a center inside the field.
        let mut borders: Vec<_> = window
            .painted_quads()
            .iter()
            .filter(|quad| quad.border_widths.top.0 > 0.)
            .map(|quad| quad.bounds.map(|p| px(p.0 / window.scale_factor())))
            .collect();
        borders.dedup();
        let size = interface_size::of(cx);
        field.update(cx, |field, cx| {
            if let Some(bounds) = borders.into_iter().rev().find(|b| {
                let of_system = b.center().map(|v| size.to_system(v));
                field
                    .character_index_for_point(of_system, window, cx)
                    .is_some()
            }) {
                controls.push(widgets::Control {
                    id: "text-field".into(),
                    text: if field.is_sensitive() {
                        "[private]".into()
                    } else {
                        field.text().to_owned().into()
                    },
                    bounds,
                });
            }
        });
    }
}

fn type_text(window: &mut Window, cx: &mut App, text: &str) -> Result<()> {
    use gpui::{EntityInputHandler, Focusable};
    let field = cx
        .global::<Fields>()
        .0
        .iter()
        .filter_map(|field| field.upgrade())
        .find(|field| {
            let focus = field.read(cx).focus_handle(cx);
            focus.is_rendered(window) && focus.is_focused(window)
        })
        .context("Click a text field before typing.")?;
    field.update(cx, |field, cx| {
        field.replace_text_in_range(None, text, window, cx)
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_of_a_script_keeps_fn_and_what_it_types() {
        for (named, mac, pc) in [
            ("fn-r", "fn-r", "fn-r"),
            ("cmd-shift-z", "cmd-shift-z", "ctrl-shift-z"),
            ("shift-'", "\"", "\""),
            ("ctrl-alt-.", "ctrl-alt-.", "alt->"),
            ("alt-shift-r", "alt-shift-r", "f2"),
            ("cmd-shift-a", "cmd-shift-a", "ctrl-shift-j"),
            (
                "ctrl-cmd-shift-backspace",
                "ctrl-cmd-shift-backspace",
                "alt-shift-backspace",
            ),
            ("ctrl-tab", "ctrl-tab", "ctrl-tab"),
            ("ctrl-enter", "ctrl-enter", "shift-f10"),
            ("a->ä", "a->ä", "a->ä"),
        ] {
            let sent = if cfg!(target_os = "macos") { mac } else { pc };
            let stroke = bound_here(&key(named).unwrap());
            assert_eq!(crate::commands::sent(stroke), key(sent).unwrap());
        }
    }

    #[test]
    fn a_click_of_a_script_with_command_is_one_with_ctrl_on_a_pc() {
        let command = if cfg!(target_os = "macos") {
            Modifiers::command()
        } else {
            Modifiers::control()
        };
        assert_eq!(modifiers("cmd").unwrap(), command);
        let both = Modifiers {
            alt: true,
            ..command
        };
        assert_eq!(modifiers("alt-cmd").unwrap(), both);
        assert_eq!(modifiers("shift").unwrap(), Modifiers::shift());
    }

    #[test]
    fn zero_means_that_nothing_is_left() {
        assert!(is_enough(0, 0));
        assert!(!is_enough(1, 0));
        assert!(is_enough(2, 1));
        assert!(!is_enough(1, 2));
    }

    #[test]
    fn late_wakes_keep_every_sample_in_order_and_in_one_region() {
        use crate::presenters::support::Rig;
        use moss_media_files::{Sound, Store};
        use moss_project_session::{Preferences, SAMPLE_RATE};

        let mut rig = Rig::new("late");
        let track = rig
            .edit(|e| e.add_track(moss_project_model::TrackKind::Audio, "Tone", None))
            .unwrap();
        let mut mic = Microphone::new(&mut rig);
        rig.set_preferences(Preferences {
            count_in_bars: 0,
            ..Default::default()
        })
        .unwrap();
        rig.arm_track(track, true);
        rig.record().unwrap();
        // 750 Hz has exactly 64 frames per period.
        for ms in [16_u64, 516, 566, 566, 1024] {
            mic.advance(&mut rig, Some(750.0), Duration::from_millis(ms));
            rig.tick();
            let frames = (48 * ms).next_multiple_of(256);
            let seconds = frames as f64 / SAMPLE_RATE;
            assert_eq!(
                rig.host_time(),
                host_time_from_nanos((seconds * 1e9) as u64)
            );
            assert!((rig.playhead() - seconds * 30720.0).abs() < 0.01);
        }
        rig.stop();
        mic.advance(&mut rig, Some(0.0), Duration::from_millis(1050));
        rig.until("take saved", |s| !s.has_pending_recording());
        let project = rig.project();
        assert_eq!(project.clips().count(), 1);
        let clip = project.clips().next().unwrap();
        assert_eq!(clip.start, 0);
        let recording = project.recording(clip.source).unwrap();
        // The next callback sees Stop and closes the file.
        assert_eq!(recording.frames, 49_152 + 256);
        let store = Store::open(rig.song().join("files")).unwrap();
        let path = store
            .path(&moss_media_files::Hash(recording.file.0))
            .unwrap();
        let sound = Sound::load(path, SAMPLE_RATE, |_| true).unwrap();
        assert_eq!(sound.samples.len() as u64, recording.frames * 2);
        for (i, sample) in sound.samples.iter().step_by(2).take(49_152).enumerate() {
            let phase = ((i + 1) % 64) as f32 / 64.0;
            let expected = (phase * std::f32::consts::TAU).sin() * 0.25;
            assert!((sample - expected).abs() < 1e-5, "frame {i}: {sample}");
        }
    }

    fn start_window(cx: &mut gpui::TestAppContext) -> &mut gpui::VisualTestContext {
        use crate::start_window::{StartData, StartWindow};
        cx.update(observe_fields);
        let (_view, cx) = cx.add_window_view(|window, cx| {
            StartWindow::new(
                StartData::without_recents("Music".into()),
                false,
                window,
                cx,
            )
        });
        cx
    }

    #[gpui::test]
    fn whats_new_leaves_other_panel_answers_in_order(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            for name in ["Mix.wav", "Restart Now", "OK", "Save"] {
                choose(name, cx);
            }
            crate::updates::whats_new(cx);
        });
        cx.run_until_parked();
        assert!(cx.windows().is_empty());
        cx.update(|cx| {
            let answers = cx.global::<Answers>().0.borrow();
            assert_eq!(*answers, ["Mix.wav", "Restart Now", "Save"]);
        });
    }

    #[gpui::test]
    fn the_release_notes_story_finds_and_answers_the_offer(cx: &mut gpui::TestAppContext) {
        let cx = start_window(cx);
        let finished = Rc::new(Cell::new(false));
        let done = finished.clone();
        cx.update(|_, cx| {
            cx.set_global(Answers::default());
            cx.spawn(async move |cx| {
                let mut driver = Driver {
                    script: PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                        .join("../../scripts/ui-tests/release-notes.txt"),
                    ..Default::default()
                };
                let story = fs::read_to_string(&driver.script).unwrap();
                for line in story.lines().filter(|it| !it.starts_with('#')) {
                    driver.follow_windows(cx).await.unwrap();
                    let action = parse(line).unwrap();
                    // TestAppContext has no renderer for pictures.
                    if !matches!(action, Action::Save("shot", _)) {
                        driver.execute(action, cx).await.unwrap();
                    }
                }
                assert_eq!(windows(cx).unwrap().len(), 1);
                done.set(true);
            })
            .detach();
        });
        // The drag alone takes 160 milliseconds.
        for _ in 0..100 {
            cx.run_until_parked();
            cx.executor().advance_clock(FRAME);
        }
        assert!(finished.get());
    }

    /// On a busy Mac all steps would otherwise be at the same moment of the song.
    #[gpui::test]
    fn a_late_drag_still_takes_one_step_after_the_other(cx: &mut gpui::TestAppContext) {
        let cx = start_window(cx);
        let finished = Rc::new(Cell::new(false));
        let done = finished.clone();
        cx.update(|_, cx| {
            cx.spawn(async move |cx| {
                let mut driver = Driver::default();
                driver.follow_windows(cx).await.unwrap();
                let action = parse("drag 300,560 340,560 0").unwrap();
                driver.execute(action, cx).await.unwrap();
                done.set(true);
            })
            .detach();
        });
        cx.run_until_parked();
        cx.executor().advance_clock(FRAME);
        for _ in 0..4 {
            cx.run_until_parked();
            assert!(!finished.get());
            cx.executor().advance_clock(Duration::from_millis(5));
        }
        cx.run_until_parked();
        assert!(finished.get());
    }

    #[gpui::test]
    fn dropping_a_file_releases_the_drag_modifiers(cx: &mut gpui::TestAppContext) {
        let cx = start_window(cx);
        let finished = Rc::new(Cell::new(false));
        let done = finished.clone();
        cx.update(|_, cx| {
            cx.spawn(async move |cx| {
                let mut driver = Driver::default();
                driver.follow_windows(cx).await.unwrap();
                for line in ["drag-file 10,10 loop.wav", "move 10,10 ctrl-shift"] {
                    driver.execute(parse(line).unwrap(), cx).await.unwrap();
                }
                driver
                    .update(cx, |w, _| assert!(w.modifiers().shift))
                    .unwrap();
                driver.execute(Action::DropFile, cx).await.unwrap();
                done.set(true);
            })
            .detach();
        });
        for _ in 0..2 {
            cx.run_until_parked();
            cx.executor().advance_clock(FRAME);
        }
        cx.run_until_parked();
        assert!(finished.get());
        assert_eq!(cx.update(|w, _| w.modifiers()), Modifiers::default());
    }

    /// A real keyboard says so, too. The pointer goes by it.
    #[gpui::test]
    fn shift_is_down_although_its_sign_comes_without_it(cx: &mut gpui::TestAppContext) {
        let cx = start_window(cx);
        for (line, held) in [
            ("keydown alt-shift-'", Modifiers::alt() | Modifiers::shift()),
            ("keyup alt-shift-'", Modifiers::default()),
        ] {
            cx.update(|_, cx| {
                cx.spawn(async move |cx| {
                    let mut driver = Driver::default();
                    driver.follow_windows(cx).await.unwrap();
                    driver.execute(parse(line).unwrap(), cx).await.unwrap();
                })
                .detach();
            });
            cx.run_until_parked();
            assert_eq!(cx.update(|w, _| w.modifiers()), held, "{line}");
        }
    }

    #[gpui::test]
    fn a_missing_target_can_be_checked_at_once_and_found_on_a_later_frame(
        cx: &mut gpui::TestAppContext,
    ) {
        let cx = start_window(cx);
        let step = Rc::new(Cell::new(0));
        let done = step.clone();
        cx.update(|_, cx| {
            cx.spawn(async move |cx| {
                let mut driver = Driver::default();
                driver.follow_windows(cx).await.unwrap();
                for (i, line) in [r#"wait-gone "Continue" 0"#, r#"move "Continue""#]
                    .iter()
                    .enumerate()
                {
                    driver.execute(parse(line).unwrap(), cx).await.unwrap();
                    done.set(i + 1);
                }
            })
            .detach();
        });
        cx.run_until_parked();
        assert_eq!(step.get(), 1);
        let tab = cx.debug_bounds("join-invite").unwrap();
        cx.simulate_click(tab.center(), Modifiers::default());
        cx.executor().advance_clock(FRAME);
        cx.run_until_parked();
        assert_eq!(step.get(), 2);
    }

    /// Runs the lines in the start window and keeps what the last one has said.
    fn spawn_lines(
        lines: &'static [&'static str],
        cx: &mut gpui::VisualTestContext,
    ) -> Rc<RefCell<Option<Result<String, String>>>> {
        let reply = Rc::new(RefCell::new(None));
        let said = reply.clone();
        cx.update(|_, cx| {
            cx.spawn(async move |cx| {
                let mut driver = Driver::default();
                driver.follow_windows(cx).await.unwrap();
                for line in lines {
                    let result = driver.execute(parse(line).unwrap(), cx).await;
                    *said.borrow_mut() = Some(result.map_err(|error| error.to_string()));
                }
            })
            .detach();
        });
        cx.run_until_parked();
        reply
    }

    /// As if nothing had a turn for so long. `advance_clock` gives each timer one on the way.
    fn stand_still(time: Duration, cx: &mut gpui::VisualTestContext) {
        cx.dispatcher.scheduler().clock().advance(time);
        cx.run_until_parked();
    }

    /// In a virtual Mac, the window can wait that long for its screen.
    #[gpui::test]
    fn a_first_look_that_takes_longer_than_the_limit_is_not_the_last(
        cx: &mut gpui::TestAppContext,
    ) {
        let cx = start_window(cx);
        let idle = spawn_lines(&["wait-idle"], cx);
        stand_still(2 * IDLE_LIMIT, cx);
        assert_eq!(*idle.borrow(), None, "there is nothing to compare it with");
        stand_still(2 * IDLE_LIMIT, cx);
        assert_eq!(*idle.borrow(), Some(Ok(String::new())));

        let found = spawn_lines(&[r#"move "Continue""#], cx);
        stand_still(2 * TARGET_LIMIT, cx);
        assert_eq!(*found.borrow(), None, "it can come with the next picture");
        let tab = cx.debug_bounds("join-invite").unwrap();
        cx.simulate_click(tab.center(), Modifiers::default());
        stand_still(2 * TARGET_LIMIT, cx);
        assert_eq!(*found.borrow(), Some(Ok(String::new())));
    }

    #[gpui::test]
    fn a_change_while_the_window_stood_still_is_not_one_that_goes_on(
        cx: &mut gpui::TestAppContext,
    ) {
        let cx = start_window(cx);
        let idle = spawn_lines(&["wait-idle"], cx);
        cx.update(|_, cx| {
            cx.open_window(Default::default(), |_, cx| {
                gpui::AppContext::new(cx, |_| gpui::Empty)
            })
            .detach();
        });
        stand_still(2 * IDLE_LIMIT, cx);
        stand_still(2 * IDLE_LIMIT, cx);
        assert_eq!(*idle.borrow(), Some(Ok(String::new())), "both had it open");

        let idle = spawn_lines(&["wait-idle"], cx);
        stand_still(FRAME, cx);
        cx.simulate_resize(gpui::size(px(900.), px(1100.)));
        stand_still(2 * IDLE_LIMIT, cx);
        assert_eq!(*idle.borrow(), None, "one change, and a long time ago");
        stand_still(FRAME, cx);
        assert_eq!(*idle.borrow(), Some(Ok(String::new())));
    }

    #[gpui::test]
    fn a_wait_for_an_idle_window_ends_and_says_what_it_has_seen(cx: &mut gpui::TestAppContext) {
        let cx = start_window(cx);
        let reply = spawn_lines(&["wait-idle"], cx);
        let (mut looks, mut wide) = (0, false);
        while reply.borrow().is_none() {
            assert!(looks < 1000, "it never ends");
            wide = !wide;
            let side = |is_long| px(if is_long { 1100. } else { 900. });
            cx.simulate_resize(gpui::size(side(wide), side(!wide)));
            stand_still(FRAME, cx);
            looks += 1;
        }
        let waited = FRAME * looks;
        assert!(
            waited >= IDLE_LIMIT && waited < IDLE_LIMIT + 4 * FRAME,
            "{waited:?}"
        );
        let error = reply.take().unwrap().unwrap_err();
        assert!(error.starts_with("Controls are still changing."), "{error}");

        cx.update(|_, cx| {
            cx.bind_keys([gpui::KeyBinding::new(
                "f5 f6",
                crate::commands::WhatsNew,
                None,
            )])
        });
        let reply = spawn_lines(&["key f5", "wait-idle"], cx);
        for time in [FRAME, FRAME, IDLE_LIMIT, FRAME] {
            stand_still(time, cx);
        }
        let error = reply.take().unwrap().unwrap_err();
        assert!(error.starts_with("A key command still waits"), "{error}");
    }

    #[gpui::test]
    fn join_text_dump_keeps_the_invite_private(cx: &mut gpui::TestAppContext) {
        let cx = start_window(cx);
        let tab = cx.debug_bounds("join-invite").unwrap();
        cx.simulate_click(tab.center(), Modifiers::default());
        let secret = "cd".repeat(32);
        let invite = format!(
            "moss+tls://relay.moss.test:8443/{}/{secret}",
            "ab".repeat(16)
        );
        for text in [
            invite,
            format!("moss+server://relay.moss.test:8443/{secret}"),
        ] {
            cx.simulate_keystrokes(&crate::commands::pressed("cmd-a"));
            cx.simulate_input(&text);
            let text = cx.update(|window, cx| dump(&draw(window, cx)));
            assert!(!text.contains(&secret));
            assert!(text.contains("[private]"));
        }
    }

    #[gpui::test]
    async fn a_bounce_filename_uses_the_script_working_directory(cx: &mut gpui::TestAppContext) {
        let path = cx.update(|cx| {
            let answers = Answers::default();
            answers.0.borrow_mut().push_back("Mix.wav".into());
            cx.set_global(answers);
            crate::file_dialogs::save(std::path::Path::new("Music"), "Song.wav", cx)
        });
        assert_eq!(
            path.await.unwrap(),
            Some(std::env::current_dir().unwrap().join("Mix.wav"))
        );
    }

    #[test]
    fn reads_targets_modifiers_and_unicode() {
        let Action::Drag(Target::Id(id, a), Target::Text(text, b), mods, duration) =
            parse(r#"drag #play+-1,2 "New Track"+3,-4 cmd-shift 75"#).unwrap()
        else {
            panic!()
        };
        assert_eq!((id, text), ("play", "New Track"));
        assert_eq!(a, point(px(-1.), px(2.)));
        assert_eq!(b, point(px(3.), px(-4.)));
        assert!(crate::commands::as_mac(mods).platform && mods.shift);
        assert_eq!(duration, Duration::from_millis(75));
        assert!(matches!(
            parse("type 夜曲 #1").unwrap(),
            Action::Type("夜曲 #1")
        ));
        assert!(
            matches!(parse("key cmd-,").unwrap(), Action::Key(_, k) if k.modifiers.platform && k.key == ",")
        );
        assert!(
            matches!(parse("wait 0.5").unwrap(), Action::Wait(t) if t == Duration::from_millis(500))
        );
        assert!(matches!(
            parse("motion reduced").unwrap(),
            Action::Motion("reduced")
        ));
        assert!(parse("motion fast").is_err());
        assert!(
            matches!(parse("scroll 1,2 -3 4 alt").unwrap(), Action::Scroll(_, d, m) if d.x == px(-3.) && m.alt)
        );
    }

    #[test]
    fn finds_a_row_of_the_menu_bar_by_its_path() {
        let menus = crate::commands::app_menus(&[], &[], &[], None, Default::default());
        let menus: Vec<_> = menus.into_iter().map(|menu| menu.owned()).collect();
        let find = |path| menu_action(menus.clone(), path);
        let action = find("File > Save as Template…").unwrap();
        assert!(action.partial_eq(&crate::commands::SaveAsTemplate));
        assert!(find("File > Import > Audio File…").is_some());
        for path in [
            "Save as Template…",
            "File",
            "File > New from Template",
            "File > New from Template > No Templates",
            "Edit > Save as Template…",
        ] {
            assert!(find(path).is_none(), "{path}");
        }
    }

    #[test]
    fn rejects_mistakes_before_dispatch() {
        for line in [
            "wait NaN",
            "wait -1",
            "click 3",
            "click #",
            "click 1,inf",
            "move \"bad",
            "up #play+1",
            "pinch 1,2 NaN",
            "drag 2,3",
            "drag 2,3 4,5 abc 6",
            "click 2,4 bad",
            "key cmd-z more",
            "type",
            "paste-file",
            "menu",
            "window",
            "wait-gone unquoted",
            "quit x",
            "shot",
            "project",
            "midi 60",
            "midi 128 90",
            "bogus",
        ] {
            assert!(parse(line).is_err(), "{line}");
        }
        assert!(options(["--drive-hidden"].into_iter().map(OsString::from)).is_err());
        assert!(options(["--drive"].into_iter().map(OsString::from)).is_err());
    }

    #[test]
    fn arrow_clips_to_the_bitmap_at_retina_scale() {
        let mut image = image::RgbaImage::new(10, 10);
        arrow(&mut image, point(px(3.), px(4.)), 2.);
        assert_eq!(image[(6, 8)].0, [255; 4]);
        assert_eq!(image[(5, 8)].0, [0; 4]);
        arrow(&mut image, point(px(-100.), px(-100.)), 1.);
        assert_eq!(image[(0, 0)].0, [0; 4]);
    }

    fn script_folder(name: &str) -> PathBuf {
        let name = format!("moss-drive-test-{name}-{}", std::process::id());
        let folder = std::env::temp_dir().join(name);
        // An earlier process with the same number may have left one behind.
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir(&folder).unwrap();
        folder
    }

    /// Follows the file `commands` in this folder.
    fn hidden_window(folder: &std::path::Path) -> (HeadlessAppContext, Outcome) {
        // The real Mac text system must be created on the main thread.
        let mut cx = HeadlessAppContext::with_platform(
            Arc::new(gpui::NoopTextSystem::new()),
            Arc::new(()),
            gpui_platform::current_headless_renderer,
        );
        let path = folder.join("commands");
        let outcome = Rc::new(Cell::new(None));
        let script = Script {
            lines: BufReader::new(File::open(&path).unwrap()),
            options: Options {
                path,
                hidden: true,
                strict: true,
                interface_size: None,
                virtual_interface: false,
            },
            outcome: outcome.clone(),
        };
        let args = ["--mute", "--demo", "--clips", "40"].map(OsString::from);
        let args = Args::parse(args.into_iter()).unwrap();
        let (profile, _) = moss_project_session::Profile::open(folder).unwrap();
        let key = "ab".repeat(32);
        profile.set_server("relay.moss.test:8443", &key).unwrap();
        let parts = Parts {
            profile: Rc::new(profile),
            keyboards: Rc::new(moss_project_session::Keyboards::none()),
            plugins: Rc::new(moss_project_session::SystemPlugins::default()),
            system: Rc::default(),
            output: moss_project_session::Output::Offline,
            store: crate::presenters::projects::ProjectStore::new(
                folder.to_owned(),
                folder.join("Projects"),
                None,
            ),
        };
        cx.update(|cx| open(script, args, parts, None, cx));
        (cx, outcome)
    }

    /// Waits a second and drags for another one, while each turn takes so long. Returns the
    /// number of turns and of pictures.
    fn wait_and_drag(name: &str, late: impl Fn(usize) -> Duration) -> (usize, usize) {
        let folder = script_folder(name);
        let dir = folder.display();
        fs::write(
            folder.join("commands"),
            format!(
                "click #play\nclock {dir}/from\nwait 1\nclock {dir}/to\n\
                 drag 500,560 540,560 1000\nclock {dir}/dragged\nquit\n"
            ),
        )
        .unwrap();
        let (mut cx, outcome) = hidden_window(&folder);
        let (pictures, mut turns, mut unseen) = (Rc::new(Cell::new(0)), 0, Duration::ZERO);
        while outcome.get().is_none() {
            assert!(turns < 1000, "The script never ended.");
            let window = cx.update(|cx| cx.windows()).first().copied();
            let _ = window.map(|window| {
                let pictures = pictures.clone();
                cx.update_window(window, |_, window, _| {
                    window.on_next_frame(move |_, _| pictures.set(pictures.get() + 1));
                })
            });
            turn(&mut cx, late(turns), &mut unseen);
            turns += 1;
        }
        let playhead = |name: &str| -> f64 {
            let clock = fs::read_to_string(folder.join(name)).unwrap();
            clock.split(' ').nth(3).unwrap().parse().unwrap()
        };
        for (from, to) in [("from", "to"), ("to", "dragged")] {
            let beats =
                (playhead(to) - playhead(from)) / moss_project_model::TICKS_PER_QUARTER as f64;
            // Two beats are a second at 120 bpm.
            assert!((beats - 2.0).abs() < 0.1, "{beats} beats {from} {to}");
        }
        assert_eq!(outcome.get(), Some(ExitCode::SUCCESS));
        fs::remove_dir_all(folder).unwrap();
        (turns, pictures.get())
    }

    /// Otherwise a slow computer gives the script many waits and the window one picture.
    /// Whatever comes with the next picture, as a menu does, then comes too late.
    #[test]
    fn a_late_hidden_window_waits_for_its_own_song_and_pictures() {
        // Now and then it stands still.
        let late = |turn| match turn % 50 {
            49 => Duration::from_millis(700),
            _ => FRAME,
        };
        let (_, pictures) = wait_and_drag("late", late);
        assert!(pictures >= 100, "{pictures} pictures in two seconds");
    }

    /// Without a graphics card one picture takes longer than a frame.
    #[test]
    fn a_hidden_window_drops_pictures_before_it_plays_slowly() {
        let (turns, _) = wait_and_drag("slow", |_| 3 * FRAME);
        assert!(turns < 60, "{turns} turns of 48 ms for two seconds");
    }

    /// Otherwise `wait-idle` and `shot` after a new size can show the window with the old one.
    #[test]
    fn a_late_hidden_window_has_its_scale_before_a_command_goes_on() {
        let folder = script_folder("scale");
        fs::write(folder.join("commands"), "").unwrap();
        let (mut cx, _) = hidden_window(&folder);
        cx.run_until_parked();
        let seen = Rc::new(Cell::new(0.0));
        let now = seen.clone();
        cx.update(|cx| {
            interface_size::of(cx).set(1.5);
            let window = cx.windows()[0];
            cx.spawn(async move |cx| {
                pause(FRAME, cx).await;
                let scale = window.update(cx, |_, window, _| window.scale_factor());
                now.set(scale.unwrap());
            })
            .detach();
        });
        let mut unseen = Duration::ZERO;
        turn(&mut cx, 4 * FRAME, &mut unseen);
        assert_eq!(seen.get(), 1.5 * SCALE);
        drop(cx);
        fs::remove_dir_all(folder).unwrap();
    }

    /// A click on a size of the interface comes to its end before the scale can follow.
    #[test]
    fn a_picture_right_after_a_new_size_shows_that_size() {
        let folder = script_folder("shot");
        fs::write(folder.join("commands"), "").unwrap();
        let (mut cx, _) = hidden_window(&folder);
        cx.run_until_parked();
        let path = folder.join("larger.png").display().to_string();
        let wanted = cx.update(|cx| {
            interface_size::of(cx).set(1.5);
            let handle = cx.windows()[0];
            let line = format!("shot {path}");
            cx.spawn(async move |cx| {
                let mut driver = Driver::default();
                driver.follow_windows(cx).await.unwrap();
                driver.execute(parse(&line).unwrap(), cx).await.unwrap();
            })
            .detach();
            let size = handle.update(cx, |_, window, _| window.viewport_size());
            size.unwrap().map(|it| (f32::from(it) * 1.5 * SCALE) as u32)
        });
        let mut unseen = Duration::ZERO;
        cx.run_until_parked();
        turn(&mut cx, 4 * FRAME, &mut unseen);
        let size = image::image_dimensions(&path).unwrap();
        assert_eq!(size, (wanted.width, wanted.height));
        let is_behind = cx.update(|cx| {
            let handle = cx.windows()[0];
            handle.update(cx, |_, window, cx| is_behind(window, cx))
        });
        assert!(!is_behind.unwrap(), "the next picture takes no time");
        drop(cx);
        fs::remove_dir_all(folder).unwrap();
    }

    /// Otherwise it lands in the strip of the track before whenever the runner is quick.
    #[test]
    fn a_click_right_after_another_finds_the_strip_of_the_new_track() {
        let folder = script_folder("strip");
        let dir = folder.display();
        // Drums and Bass.
        let script = format!(
            "click 303,272\nwait-idle\nclick 303,356\ntext {dir}/text\n\
             click 303,272\nwait-idle\nclick 303,356\nclick #R\nwait-idle\nstate {dir}/state\nquit\n"
        );
        fs::write(folder.join("commands"), script).unwrap();
        let (mut cx, outcome) = hidden_window(&folder);
        let mut unseen = Duration::ZERO;
        for _ in 0..100 {
            turn(&mut cx, FRAME, &mut unseen);
            if outcome.get().is_some() {
                break;
            }
        }
        assert_eq!(outcome.get(), Some(ExitCode::SUCCESS));
        let read = |name: &str| fs::read_to_string(folder.join(name)).unwrap();
        let state = read("state");
        let armed: Vec<_> = state
            .lines()
            .filter(|line| line.contains(" R true "))
            .collect();
        assert!(
            armed.len() == 1 && armed[0].contains("\"Bass\""),
            "{armed:?}"
        );
        let text = read("text");
        let name = text.lines().find(|line| line.starts_with("#track-name "));
        assert!(name.unwrap().contains("\"Bass\""), "{name:?}");
        fs::remove_dir_all(folder).unwrap();
    }

    /// Otherwise the lower part of a page of the settings stays black if the page before was lower.
    #[test]
    fn a_hidden_window_notices_that_moss_has_resized_it() {
        let folder = script_folder("resized");
        fs::write(folder.join("commands"), "").unwrap();
        let (mut cx, _) = hidden_window(&folder);
        cx.run_until_parked();
        let window = cx.update(|cx| cx.windows()[0]);
        let wanted = gpui::size(gpui::px(1300.0), gpui::px(700.0));
        cx.update_window(window, |_, window, _| window.resize(wanted))
            .unwrap();
        let mut unseen = Duration::ZERO;
        turn(&mut cx, FRAME, &mut unseen);
        let seen = cx.update_window(window, |_, window, _| window.viewport_size());
        assert_eq!(seen.unwrap(), wanted);
        drop(cx);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn hidden_script_plays_moves_undoes_and_types_in_settings() {
        let folder = script_folder("typing");
        let path = folder.join("commands");
        fs::write(&path, "# pause at EOF\nclick #play\nclock ").unwrap();
        let (mut cx, outcome) = hidden_window(&folder);
        let key = "ab".repeat(32);
        for _ in 0..5 {
            cx.advance_clock(FRAME);
            cx.run_until_parked();
        }
        assert!(outcome.get().is_none());
        let is_playing = |cx: &mut HeadlessAppContext| {
            cx.update(|cx| {
                let workspace = application::project(cx).unwrap().read(cx);
                workspace.session().transport().playing
            })
        };
        assert!(is_playing(&mut cx));
        let dir = folder.display();
        fs::write(
            folder.join("link"),
            format!("moss+server://relay.moss.test:8443/{key}"),
        )
        .unwrap();
        let mut append = File::options().append(true).open(&path).unwrap();
        writeln!(
            append,
            r#"{dir}/clock
key space
key cmd-m
state {dir}/before
project {dir}/original
drag 521,278 581,446 0
state {dir}/moved
project {dir}/edited
shot {dir}/main.png
key cmd-z
state {dir}/after
pinch 500,278 0.25
click 634,146
clock {dir}/zoom
key cmd-,
wait-idle
window settings
wait-for "General" 0
wait-gone #missing 0
wait-for #text-field 0
click #text-field
key cmd-a
type 青苔工作室
wait-for #text-field "青苔" 0
shot {dir}/name.png
click #Sharing
click #add-server
paste-file {dir}/link
text {dir}/sharing
window main
wait-gone "General" 0
quit"#
        )
        .unwrap();
        for _ in 0..100 {
            cx.advance_clock(FRAME);
            cx.run_until_parked();
            if outcome.get().is_some() {
                break;
            }
        }
        assert_eq!(outcome.get(), Some(ExitCode::SUCCESS));
        let read = |name: &str| fs::read_to_string(folder.join(name)).unwrap();
        assert!(read("clock").contains("playing true"));
        // The second bar line moves from x=595 to x=618.75 about x=500.
        assert!(read("zoom").contains("playhead 61440 "));
        assert!(!is_playing(&mut cx));
        assert!(read("before").contains("note 0+"));
        assert!(read("before").lines().any(|line| line == "dropouts 0"));
        assert_ne!(read("before"), read("moved"));
        assert!(read("original").contains("colour:"));
        assert!(read("original").contains("SourceId("));
        assert!(!read("original").contains("transport "));
        assert_ne!(read("original"), read("edited"));
        assert!(read("moved").contains(&format!(
            "start {} ",
            2 * moss_project_model::TICKS_PER_QUARTER
        )));
        // What is selected stays as it is, and files go on loading.
        let project = |name: &str| -> Vec<String> {
            let state = read(name);
            let lines = state.lines().take_while(|l| !l.starts_with("transport"));
            lines
                .filter(|l| !l.contains(" here "))
                .map(str::to_owned)
                .collect()
        };
        assert_eq!(project("before"), project("after"));
        let (settings, _) = crate::settings::Settings::load(&folder).unwrap();
        assert_eq!(settings.name, "青苔工作室");
        let sharing = read("sharing");
        // Pasting a link hides the separate key row.
        assert!(sharing.contains("#check-server"));
        assert!(!sharing.contains("#paste-server-key"));
        assert!(sharing.contains("[private]"));
        assert!(!sharing.contains(&key));
        for image in ["main.png", "name.png"] {
            assert!(
                fs::read(folder.join(image))
                    .unwrap()
                    .starts_with(b"\x89PNG\r\n\x1a\n")
            );
        }
        fs::remove_dir_all(folder).unwrap();
    }
}
