//! Save pictures of example panels of Moss's own effects.

use super::*;
use crate::offline_session::TempProfile;
use family::{example as examples, preview as families};
use gpui::{FocusHandle, HeadlessAppContext, Keystroke, MouseMoveEvent, PlatformInput};
use moss_project_model::{BuiltIn, Device, Editor, TrackKind};
use moss_project_session::Profile;
use moss_project_session::instrument_presets::{InstrumentPresets, load};
use std::process::ExitCode;

#[derive(Clone, Copy)]
struct FamilyCapture {
    device: Face,
    layout: Layout,
    family: &'static Family,
    browse: bool,
    prepare: Option<Prepare>,
    input: Option<Input>,
}

type Prepare = fn(&mut Panels, PanelData, &mut Context<Panels>);
type Input = fn(&Entity<Panels>, &mut Window, &mut App);

impl FamilyCapture {
    const fn new(device: Face, layout: Layout, family: &'static Family) -> Self {
        Self {
            device,
            layout,
            family,
            browse: false,
            prepare: None,
            input: None,
        }
    }
}

const REVERB: FamilyCapture =
    FamilyCapture::new(Face::Fx(Effect::Reverb), Layout::EFFECT, &examples::REVERB);

const TILES: FamilyCapture = FamilyCapture {
    prepare: Some(strike),
    ..FamilyCapture::new(
        Face::Instrument(Instrument::Drums),
        Layout::LARGE,
        &examples::tiles::TILES,
    )
};
const LOW_TILES: FamilyCapture = FamilyCapture {
    layout: Layout::LOW,
    ..TILES
};

const FAMILIES: &[(&str, FamilyCapture)] = &[
    ("effect-family", REVERB),
    (
        "effect-family-presets",
        FamilyCapture {
            browse: true,
            ..REVERB
        },
    ),
    (
        "effect-family-drums",
        FamilyCapture {
            browse: true,
            ..FamilyCapture::new(
                Face::Instrument(Instrument::Drums),
                Layout::LOW,
                &families::DRUMS,
            )
        },
    ),
    (
        "effect-family-narrow",
        FamilyCapture {
            browse: true,
            ..FamilyCapture::new(Face::Fx(Effect::Gain), Layout::NARROW, &families::NARROW)
        },
    ),
    (
        "effect-family-dynamics",
        FamilyCapture {
            prepare: Some(swell),
            ..FamilyCapture::new(
                Face::Fx(Effect::Compressor),
                Layout::EFFECT,
                &examples::dynamics::DYNAMICS,
            )
        },
    ),
    (
        "effect-family-notes",
        FamilyCapture {
            prepare: Some(velocity),
            ..FamilyCapture::new(
                Face::Midi(MidiEffect::Velocity),
                Layout::NARROW,
                &examples::notes::NOTES,
            )
        },
    ),
    ("effect-family-tiles", TILES),
    ("effect-family-tiles-low", LOW_TILES),
    (
        "effect-family-tile",
        FamilyCapture {
            prepare: Some(|panels, _, cx| tile_open(panels, 0, cx)),
            ..TILES
        },
    ),
    (
        "effect-family-tile-low",
        FamilyCapture {
            prepare: Some(|panels, _, cx| tile_open(panels, 0, cx)),
            ..LOW_TILES
        },
    ),
    (
        "effect-family-tile-room-low",
        FamilyCapture {
            prepare: Some(|panels, _, cx| tile_open(panels, 2, cx)),
            ..LOW_TILES
        },
    ),
    (
        "effect-family-card",
        FamilyCapture {
            input: Some(open_card),
            ..TILES
        },
    ),
    (
        "effect-family-card-low",
        FamilyCapture {
            input: Some(open_card),
            ..LOW_TILES
        },
    ),
    (
        "effect-family-thing",
        FamilyCapture {
            input: Some(open_menu),
            ..TILES
        },
    ),
    (
        "effect-family-keyboard",
        FamilyCapture {
            prepare: Some(keyboard),
            ..TILES
        },
    ),
    (
        "effect-family-keyboard-low",
        FamilyCapture {
            prepare: Some(keyboard),
            ..LOW_TILES
        },
    ),
    (
        "effect-family-focus",
        FamilyCapture {
            input: Some(tab),
            ..REVERB
        },
    ),
    (
        "effect-family-hand",
        FamilyCapture {
            input: Some(pull_tail),
            ..REVERB
        },
    ),
    (
        "effect-family-list",
        FamilyCapture {
            input: Some(|panels, w, cx| open_list(panels, 0, w, cx)),
            ..REVERB
        },
    ),
    (
        "effect-family-list-above",
        FamilyCapture {
            input: Some(|panels, w, cx| open_list(panels, 21, w, cx)),
            ..FamilyCapture::new(
                Face::Fx(Effect::Compressor),
                Layout::EFFECT,
                &examples::dynamics::DYNAMICS,
            )
        },
    ),
    (
        "effect-family-typed",
        FamilyCapture {
            browse: true,
            input: Some(type_at_tail),
            ..REVERB
        },
    ),
    (
        "effect-family-form",
        FamilyCapture {
            browse: true,
            input: Some(save_as),
            ..REVERB
        },
    ),
    (
        "effect-family-level",
        FamilyCapture {
            input: Some(tab_to_level),
            ..FamilyCapture::new(
                Face::Instrument(Instrument::Drums),
                Layout::LARGE,
                &families::DRUMS,
            )
        },
    ),
    (
        "effect-family-others",
        FamilyCapture {
            family: &examples::OTHERS,
            ..REVERB
        },
    ),
    (
        "effect-family-automation",
        FamilyCapture {
            prepare: Some(automation),
            ..REVERB
        },
    ),
    (
        "effect-family-quiet",
        FamilyCapture {
            prepare: Some(quiet),
            ..REVERB
        },
    ),
    (
        "effect-family-bus",
        FamilyCapture {
            prepare: Some(bus),
            ..REVERB
        },
    ),
    (
        "effect-family-off",
        FamilyCapture {
            prepare: Some(off),
            ..REVERB
        },
    ),
];

struct Preview {
    panels: Entity<Panels>,
    focus: FocusHandle,
}

impl Render for Preview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .track_focus(&self.focus)
            .child(self.panels.clone())
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, w, cx| {
                let typing = w
                    .context_stack()
                    .into_iter()
                    .any(|it| it.contains("TextField"));
                let handled = this
                    .panels
                    .update(cx, |panels, cx| panels.page_key(event, typing, w, cx));
                if handled {
                    cx.stop_propagation();
                }
            }))
    }
}

pub(crate) fn capture(show: &str, args: &crate::args::Args) -> ExitCode {
    match preview(show, args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Capture failed. {error}");
            ExitCode::FAILURE
        }
    }
}

fn preview(show: &str, args: &crate::args::Args) -> Result<(), String> {
    let Some((path, delay)) = args.capture.as_ref().filter(|_| args.mute) else {
        return Err("Use --mute --capture PATH 0 with --show.".into());
    };
    let effect = Effect::ALL
        .iter()
        .copied()
        .find(|e| show == format!("effect-{}", e.name().to_lowercase()));
    let family = FAMILIES
        .iter()
        .find_map(|&(name, family)| (name == show).then_some(family));
    let extent = family
        .map(|family| family.layout.extent())
        .or_else(|| effect.map(|effect| dimensions(Face::Fx(effect))))
        .ok_or_else(|| {
            let names = FAMILIES
                .iter()
                .map(|&(name, _)| name)
                .collect::<Vec<_>>()
                .join(", ");
            format!("Choose {names} or an effect name such as effect-reverb.")
        })?;
    let temp = family.map(|_| TempProfile::new()).transpose()?;
    let profile = temp
        .as_ref()
        .map(|temp| Profile::open(temp.folder()))
        .transpose()
        .map_err(|error| error.to_string())?;
    let sound = match (family, &profile) {
        (Some(family), Some((profile, _))) => picture_sound(family.device, family.browse, profile)?,
        _ => Sound::default(),
    };
    let mut cx = HeadlessAppContext::with_platform(
        gpui_platform::current_platform(true).text_system(),
        std::sync::Arc::new(()),
        gpui_platform::current_headless_renderer,
    );
    if let Some((profile, _)) = &profile {
        cx.update(|cx| library::install(profile, cx));
    }
    let overhead = if family.is_some() {
        BELOW_TITLE_ROW + 24.
    } else {
        32.
    };
    let window = cx
        .open_window(
            size(extent.width + px(32.), extent.height + px(overhead)),
            |w, cx| {
                let focus = cx.focus_handle();
                focus.focus(w, cx);
                let panels = cx.new(|cx| match effect {
                    Some(effect) => example(effect, cx),
                    None => {
                        let family = family.expect("a family capture");
                        let mut panels = Panels::default();
                        let mut data = families::data(family.device, 1, sound);
                        if !family.browse {
                            data.automated.clear();
                        }
                        panels.open_as(data.clone(), Some(family.family), cx);
                        if let Some(prepare) = family.prepare {
                            prepare(&mut panels, data, cx);
                        } else {
                            readings(&mut panels, cx);
                        }
                        panels
                    }
                });
                cx.new(|_| Preview { panels, focus })
            },
        )
        .map_err(|e| e.to_string())?;
    if let Some(family) = family {
        cx.update_window(window.into(), |view, w, cx| {
            let preview = view.downcast::<Preview>().expect("the capture window");
            let panels = preview.read(cx).panels.clone();
            if family.browse {
                panels.update(cx, |panels, cx| panels.search(w, cx));
            }
            if let Some(input) = family.input {
                w.draw(cx).clear(cx);
                input(&panels, w, cx);
            }
        })
        .map_err(|e| e.to_string())?;
        cx.run_until_parked();
    }
    cx.advance_clock(*delay);
    cx.update_window(window.into(), |_, w, cx| w.draw(cx).clear(cx))
        .map_err(|e| e.to_string())?;
    cx.capture_screenshot(window.into())
        .map_err(|e| e.to_string())?
        .save(path)
        .map_err(|e| e.to_string())
}

fn swell(panels: &mut Panels, data: PanelData, cx: &mut Context<Panels>) {
    let heard = BTreeMap::new();
    for n in 0..=160 {
        let t = n as f32 / 160.;
        let rise = (std::f32::consts::PI * t * 0.85).sin();
        let pulse = (t * 29.).sin().abs();
        let input = 0.008 + (0.08 + 0.7 * pulse) * rise;
        let reduction = (20. * input.log10() + 18.).max(0.) * 0.75;
        let output = input * 10_f32.powf(-reduction / 20.);
        let news = News {
            meters: Meters {
                input: [input; 2],
                output: [output; 2],
                level: input,
                reduction,
                held: false,
            },
            song: Song {
                // Stop before wrapping so the whole picture is still in the same pass.
                beat: f64::from(n) / 160. * 7.999,
                bpm: 120.,
                rate: 48000.,
                is_playing: true,
            },
            ..News::quiet(&heard)
        };
        panels.hear(data.slot, &news, cx);
    }
}

/// Three pads light up, each struck a little later than the one before.
fn strike(panels: &mut Panels, data: PanelData, cx: &mut Context<Panels>) {
    struct Struck(u32);
    impl family::live::Ask for Struck {
        fn drums(&self) -> Option<moss_project_session::drums::View> {
            let mut view = moss_project_session::drums::View::default();
            for (pad, age) in [(1, 0.2), (4, 0.1), (13, 0.)] {
                view.hits[pad] = self.0;
                view.velocities[pad] = 127;
                view.ages[pad] = age;
            }
            Some(view)
        }
    }
    let heard = BTreeMap::new();
    for hits in 0..2 {
        let ask = &Struck(hits);
        let news = News {
            ask,
            ..News::quiet(&heard)
        };
        panels.hear(data.slot, &news, cx);
    }
}

fn tile_open(panels: &mut Panels, part: u8, cx: &mut Context<Panels>) {
    let open = family::Open {
        part: Some(part),
        ..family::Open::default()
    };
    examples::tiles::show(panels, open, cx);
}

fn keyboard(panels: &mut Panels, _: PanelData, cx: &mut Context<Panels>) {
    let open = family::Open {
        page: 1,
        ..family::Open::default()
    };
    examples::tiles::show(panels, open, cx);
}

fn open_card(panels: &Entity<Panels>, w: &mut Window, cx: &mut App) {
    let panel = panels.read(cx).get(1).expect("the window").panel.clone();
    panel.update(cx, |panel, cx| examples::tiles::open_card(panel, w, cx));
}

fn open_menu(panels: &Entity<Panels>, _: &mut Window, cx: &mut App) {
    let panel = panels.read(cx).get(1).expect("the window").panel.clone();
    panel.update(cx, |panel, cx| examples::tiles::open_menu(panel, cx));
}

fn velocity(panels: &mut Panels, mut data: PanelData, cx: &mut Context<Panels>) {
    examples::notes::set_limits(&mut data);
    panels.set_data(vec![data], cx);
}

/// To the first knob, behind the title and the preset.
fn tab(panels: &Entity<Panels>, w: &mut Window, cx: &mut App) {
    let params = parameters(panels, cx);
    while params.read(cx).focused(w).is_none() {
        press_tab(w, cx);
    }
}

fn press_tab(w: &mut Window, cx: &mut App) {
    let tab = Keystroke::parse("tab").expect("Tab is a keystroke");
    w.dispatch_keystroke(tab, cx);
    w.draw(cx).clear(cx);
}

fn tab_to_level(_: &Entity<Panels>, w: &mut Window, cx: &mut App) {
    press_tab(w, cx);
    press_tab(w, cx);
}

fn parameters(panels: &Entity<Panels>, cx: &App) -> Entity<Parameters> {
    let floating = panels.read(cx).get(1).expect("the window");
    floating.panel.read(cx).parameters.clone()
}

fn open_list(panels: &Entity<Panels>, id: u16, w: &mut Window, cx: &mut App) {
    // The list opens where its field has been drawn.
    w.draw(cx).clear(cx);
    let click = crate::widgets::parameters::Press::Click;
    parameters(panels, cx).update(cx, |params, cx| {
        params.apply(id, click, Pos::default(), w, cx)
    });
}

fn save_as(panels: &Entity<Panels>, w: &mut Window, cx: &mut App) {
    let panel = panels.read(cx).get(1).expect("the window").panel.clone();
    panel.update(cx, |panel, cx| panel.open_form(None, w, cx));
    w.draw(cx).clear(cx);
    press_tab(w, cx);
}

fn type_at_tail(panels: &Entity<Panels>, w: &mut Window, cx: &mut App) {
    press_tail(panels, 2, w, cx);
}

fn press_tail(panels: &Entity<Panels>, click_count: usize, w: &mut Window, cx: &mut App) -> Pos {
    let at = {
        let floating = panels.read(cx).get(1).expect("the Reverb window");
        let panel = floating.panel.read(cx);
        let layout = panel.layout(w).expect("the family layout");
        floating.origin.expect("the window has been placed")
            + examples::tail_at(panel.parameters.read(cx), layout)
    };
    w.dispatch_event(
        PlatformInput::MouseDown(MouseDownEvent {
            position: at,
            button: MouseButton::Left,
            click_count,
            ..MouseDownEvent::default()
        }),
        cx,
    );
    at
}

fn pull_tail(panels: &Entity<Panels>, w: &mut Window, cx: &mut App) {
    let at = press_tail(panels, 1, w, cx);
    w.refresh();
    w.draw(cx).clear(cx);
    w.dispatch_event(
        PlatformInput::MouseMove(MouseMoveEvent {
            position: at + point(px(-40.), px(-20.)),
            pressed_button: Some(MouseButton::Left),
            ..MouseMoveEvent::default()
        }),
        cx,
    );
}

fn automation(panels: &mut Panels, mut data: PanelData, cx: &mut Context<Panels>) {
    let heard = BTreeMap::from([(1, 142.), (2, 4.9), (3, 86.)]);
    data.automated.extend(heard.keys().copied());
    let slot = data.slot;
    panels.set_data(vec![data], cx);
    panels.hear(
        slot,
        &News {
            meters: EXAMPLE_METERS,
            ..News::quiet(&heard)
        },
        cx,
    );
}

fn quiet(panels: &mut Panels, mut data: PanelData, cx: &mut Context<Panels>) {
    data.values.insert(11, 0.);
    panels.set_data(vec![data], cx);
    readings(panels, cx);
}

/// On a strip that only gets sends, where the song asks for no Dry.
fn bus(panels: &mut Panels, mut data: PanelData, cx: &mut Context<Panels>) {
    let fitted = [(10, 0.), (11, 100.)];
    data.values.extend(fitted);
    data.sound.knobs.extend(fitted);
    data.fitted = fitted.map(|(id, value)| (id, Some(value))).to_vec();
    panels.set_data(vec![data], cx);
    readings(panels, cx);
}

fn off(panels: &mut Panels, mut data: PanelData, cx: &mut Context<Panels>) {
    data.bypassed = true;
    panels.set_data(vec![data], cx);
    readings(panels, cx);
}

/// Fake song and preset files for the picture. The sound never reaches an audio engine.
fn picture_sound(device: Face, browse: bool, profile: &Profile) -> Result<Sound, String> {
    let mut sound = Sound {
        device: Some(device),
        ..Sound::default()
    };
    if !browse {
        return Ok(sound);
    }
    let files = InstrumentPresets::of(profile.folder());
    if device == Face::Instrument(Instrument::Drums) {
        let first = files
            .all(device)
            .into_iter()
            .next()
            .expect("Drums has factory presets");
        return first.to_sound().map_err(|error| error.to_string());
    }
    let Face::Fx(effect) = device else {
        unreachable!("only the effect previews need preset files");
    };
    let mut person = profile.me().clone();
    person.name = "Anna".into();
    let mut editor = Editor::in_memory(person);
    let track = editor
        .add_track(TrackKind::Audio, "Vocals", None)
        .map_err(|error| error.to_string())?;
    let device_in_song = Device::BuiltIn(BuiltIn {
        effect: effect.number(),
        name: effect.name().into(),
    });
    let slot = editor
        .add_slot(track, device_in_song, None, None)
        .map_err(|error| error.to_string())?;
    let (knob, name, presets) = if effect == Effect::Gain {
        (
            0,
            "Clear Center",
            [
                ("Airy Sides", 1.5, None),
                (
                    "Bass Notes That Stay in the Middle When the Guitars Spread Across the Room",
                    -1.,
                    Some("Bass beside wide guitars"),
                ),
                (
                    "Clear Center",
                    -2.,
                    Some(
                        "Bring a spoken voice forward when the mix has quiet parts on either side",
                    ),
                ),
                ("Dry Take", -3., None),
                (
                    "Extra Room",
                    -5.,
                    Some("Leave space for the rest of the mix"),
                ),
                ("Gentle Lift", 1., Some("A quiet part")),
                ("Low Lantern", -2.5, Some("Keep the chorus in balance")),
                ("Soft Edges", -4., Some("Take the edge off a loud layer")),
                ("Under the Keys", -6., Some("An answer just under the keys")),
                ("Verse Level", -1.5, Some("Give the verse a little room")),
            ],
        )
    } else {
        (
            2,
            "Slow Lantern",
            [
                ("Amber Corner", 1.4, None),
                (
                    "Blue Windows at the Far End of the Hall After Everyone Has Gone Home",
                    3.,
                    Some("A wide tail under a quiet verse"),
                ),
                (
                    "Close Booth",
                    0.4,
                    Some(
                        "Spoken lines that need a close center with a little space behind every phrase",
                    ),
                ),
                ("Far Balcony", 5.1, None),
                ("Halo Verse", 3.2, Some("Sustained keys")),
                ("Quiet Cedar", 0.8, Some("Acoustic chords")),
                ("Slow Lantern", 2.4, Some("Soft vocal tails")),
                ("Tile Stairs", 1.2, Some("Short reflections")),
                ("Warm Floor", 1.7, Some("A little space around the kit")),
                ("Winter Hall", 4.2, Some("Long tails")),
            ],
        )
    };
    for (name, value, good_for) in presets {
        editor
            .turn_knobs(slot, &[(knob, Some(value))])
            .map_err(|error| error.to_string())?;
        files
            .save(&mut editor, slot, name, "", good_for, false)
            .map_err(|error| error.to_string())?;
    }
    files
        .star(device, name, true)
        .map_err(|error| error.to_string())?;
    let preset = files
        .named(device, name)
        .map_err(|error| error.to_string())?;
    load(&mut editor, slot, &preset).map_err(|error| error.to_string())?;
    if effect == Effect::Gain {
        editor
            .turn_knobs(slot, &[(0, Some(-1.1))])
            .map_err(|error| error.to_string())?;
    }
    let project = editor.project();
    sound = Sound::of(project, project.slot(slot).expect("the example's slot"));
    Ok(sound)
}

pub(super) fn example(effect: Effect, cx: &mut Context<Panels>) -> Panels {
    let mut panels = Panels::default();
    let values = match effect {
        Effect::Eq => BTreeMap::from([
            (100, 1.),
            (101, 57.),
            (202, 5.),
            (302, -5.),
            (403, 2.),
            (502, 7.),
            (602, -4.),
            (702, 4.),
            (800, 1.),
        ]),
        Effect::Delay => BTreeMap::from([(3, 66.), (4, 1.), (5, 20.), (11, 65.)]),
        Effect::Reverb => BTreeMap::from([(2, 3.6), (3, 80.), (11, 80.)]),
        _ => BTreeMap::new(),
    };
    let automated = BTreeSet::from([if effect == Effect::Eq { 502 } else { 2 }]);
    panels.open(
        PanelData {
            slot: 1,
            effect: Face::Fx(effect),
            zones: vec![],
            track: "Glass Piano".into(),
            side_chain: None,
            bypassed: false,
            values,
            automated,
            sound: Sound::default(),
            is_tried: false,
            fitted: Vec::new(),
            wave: WaveView::default(),
        },
        cx,
    );
    readings(&mut panels, cx);
    if effect == Effect::Eq {
        panels.set_sound(1, &example_sound(), 48000., cx);
    }
    panels
}

const EXAMPLE_METERS: Meters = Meters {
    input: [0.93, 0.75],
    output: [0.63, 0.58],
    level: 0.9,
    reduction: 6.8,
    held: false,
};

fn readings(panels: &mut Panels, cx: &mut App) {
    panels.set_meters(|_| EXAMPLE_METERS, cx);
    let heard = BTreeMap::new();
    let news = News {
        meters: EXAMPLE_METERS,
        ..News::quiet(&heard)
    };
    for slot in panels.listening(cx) {
        panels.hear(slot, &news, cx);
    }
}

fn example_sound() -> Vec<f32> {
    (0..4096)
        .map(|i| {
            (1..=48)
                .map(|k| {
                    (std::f32::consts::TAU * 110. * k as f32 * i as f32 / 48000.).sin() * 0.32
                        / k as f32
                })
                .sum()
        })
        .collect()
}
