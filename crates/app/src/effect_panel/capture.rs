//! Save pictures of example panels of Moss's own effects.

use super::*;
use crate::offline_session::TempProfile;
use crate::presenters::effects;
use family::{example as examples, preview as families};
use gpui::{FocusHandle, HeadlessAppContext, Keystroke};
use moss_project_model::{BuiltIn, Device, EditError, Editor, Person, PersonId, SlotId, TrackKind};
use moss_project_session::instrument_presets::{InstrumentPresets, load};
use moss_project_session::{Profile, Session};
use std::process::ExitCode;

/// A picture of a window. `browse` opens its presets, `prepare` gives it other numbers and sound,
/// and `input` uses it with the mouse and the keys.
#[derive(Clone, Copy)]
pub(super) struct FamilyCapture {
    pub device: Face,
    pub layout: Layout,
    pub family: &'static Family,
    pub browse: bool,
    pub prepare: Option<Prepare>,
    pub input: Option<Input>,
    /// How the knobs of a MIDI effect are turned. Without `prepare` it stands in a silent song, and
    /// its pictures come from the player there.
    pub knobs: &'static [(u16, Option<f64>)],
}

pub(super) type Prepare = fn(&mut Panels, PanelData, &mut Context<Panels>);
pub(super) type Input = fn(&Entity<Panels>, &mut Window, &mut App);

impl FamilyCapture {
    pub const fn new(device: Face, layout: Layout, family: &'static Family) -> Self {
        Self {
            device,
            layout,
            family,
            browse: false,
            prepare: None,
            input: None,
            knobs: &[],
        }
    }
}

/// Each window has its rows in its own file.
const FAMILIES: [&[(&str, FamilyCapture)]; 15] = [
    drums::captures::ROWS,
    dynamics::compressor::captures::ROWS,
    examples::captures::ROWS,
    examples::dynamics::captures::ROWS,
    examples::notes::captures::ROWS,
    examples::random::captures::ROWS,
    examples::tiles::captures::ROWS,
    families::captures::ROWS,
    family::arpeggiator::captures::ROWS,
    family::chord::captures::ROWS,
    family::delay::captures::ROWS,
    family::reverb::captures::ROWS,
    family::transposer::captures::ROWS,
    family::velocity::captures::ROWS,
    sampler::captures::ROWS,
];

fn families() -> impl Iterator<Item = &'static (&'static str, FamilyCapture)> {
    FAMILIES.into_iter().flatten()
}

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
    let family = families().find_map(|&(name, family)| (name == show).then_some(family));
    let named = |effect: &Effect| show == format!("effect-{}", effect.name().to_lowercase());
    // A new window has the name of the old one that it will replace.
    let effect = (Effect::ALL.iter().copied()).find(|effect| family.is_none() && named(effect));
    let extent = family
        .map(|family| family.layout.extent())
        .or_else(|| effect.map(|effect| dimensions(Face::Fx(effect))))
        .ok_or_else(|| {
            let names = families().map(|&(name, _)| name);
            let names = names.collect::<Vec<_>>().join(", ");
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
    let in_song = family.filter(|family| family.prepare.is_none());
    let midi = match in_song.map(|family| (family.device, family.knobs)) {
        Some((Face::Midi(effect), knobs)) => Some(midi_song(effect, knobs)?),
        _ => None,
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
                        if let Some((session, slot, _)) = &midi {
                            let data = effects::panel(session, *slot).expect("its window");
                            panels.open_as(data, Some(family.family), cx);
                            effects::tell(session, *slot, effects::song(session), |news| {
                                panels.hear(slot.raw(), news, cx);
                            });
                            return panels;
                        }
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
        // What is made behind the window begins with a picture, and the next with that of the last.
        for _ in 0..3 {
            cx.update_window(window.into(), |_, w, cx| w.draw(cx).clear(cx))
                .map_err(|e| e.to_string())?;
            cx.run_until_parked();
        }
    }
    cx.advance_clock(*delay);
    // A display that is no Retina display has one pixel for a point.
    if std::env::var_os("MOSS_CAPTURE_SCALE").is_some_and(|scale| scale == "1") {
        cx.simulate_window_scale_factor_change(window.into(), 1.);
    }
    cx.update_window(window.into(), |_, w, cx| w.draw(cx).clear(cx))
        .map_err(|e| e.to_string())?;
    cx.capture_screenshot(window.into())
        .map_err(|e| e.to_string())?
        .save(path)
        .map_err(|e| e.to_string())
}

pub(super) fn press_tab(w: &mut Window, cx: &mut App) {
    let tab = Keystroke::parse("tab").expect("Tab is a keystroke");
    w.dispatch_keystroke(tab, cx);
    w.draw(cx).clear(cx);
}

pub(super) fn parameters(panels: &Entity<Panels>, cx: &App) -> Entity<Parameters> {
    let floating = panels.read(cx).get(1).expect("the window");
    floating.panel.read(cx).parameters.clone()
}

/// The list of a choice.
pub(super) fn open_list(panels: &Entity<Panels>, id: u16, w: &mut Window, cx: &mut App) {
    // The list opens where its field has been drawn.
    w.draw(cx).clear(cx);
    let click = crate::widgets::parameters::Press::Click;
    parameters(panels, cx).update(cx, |params, cx| {
        params.apply(id, click, Pos::default(), w, cx)
    });
}

/// A silent song with this effect in front of an instrument. The folder goes last.
fn midi_song(
    effect: MidiEffect,
    knobs: &[(u16, Option<f64>)],
) -> Result<(Session, SlotId, TempProfile), String> {
    let mut editor = Editor::in_memory(Person {
        id: PersonId::from_raw(1),
        name: "Anna".into(),
        colour: None,
    });
    let make = |editor: &mut Editor| {
        let track = editor.add_track(TrackKind::Instrument, "Vocals", None)?;
        let slot = editor.insert_midi_effect(track, effect, None)?;
        editor.turn_knobs(slot, knobs)?;
        Ok(slot)
    };
    let slot = make(&mut editor).map_err(|error: EditError| error.to_string())?;
    let profile = TempProfile::new()?;
    Ok((profile.session(editor)?, slot, profile))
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
    let Face::Fx(effect) = device else {
        let first = files.all(device).into_iter().next();
        let first = first.expect("one of our presets");
        return first.to_sound().map_err(|error| error.to_string());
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
        _ => BTreeMap::new(),
    };
    let automated = BTreeSet::from([if effect == Effect::Eq { 502 } else { 2 }]);
    panels.open(
        PanelData {
            slot: 1,
            effect: Face::Fx(effect),
            zones: vec![],
            turns: vec![],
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

pub(super) const EXAMPLE_METERS: Meters = Meters {
    input: [0.93, 0.75],
    output: [0.63, 0.58],
    level: 0.9,
    reduction: 6.8,
    held: false,
};

pub(super) fn readings(panels: &mut Panels, cx: &mut App) {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_picture_of_a_window_has_its_own_name() {
        let names: BTreeSet<_> = families().map(|(name, _)| name).collect();
        assert_eq!(names.len(), families().count());
    }
}
