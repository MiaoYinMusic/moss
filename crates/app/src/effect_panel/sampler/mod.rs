//! The window of the Sampler. Its first page has the sample that is open, with its loop, the knobs
//! of its sound and four tiles. The second one has all samples on their keys, and the third one what
//! moves the sound.

use super::*;
use crate::widgets::icons::Icon;
use family::live::Shown;
use family::{Family, Layout, Open, Placed};
use gpui::rgb;
use moss_project_model::ZoneId;
use parts::Frame;
use parts::look::{Ring::*, Slot, knob_row_behind, named_knob_row};
use parts::pages::{Pages, pages};

#[cfg(feature = "capture")]
pub(super) mod captures;
pub(super) mod controls;
#[cfg(all(feature = "offscreen", feature = "capture"))]
pub(super) mod cost;
mod cuts;
#[cfg(test)]
mod cuts_tests;
mod ends;
#[cfg(test)]
mod ends_tests;
#[cfg(any(test, feature = "capture"))]
mod example;
mod files;
mod heard;
#[cfg(test)]
mod heard_tests;
mod live;
pub(super) mod mapping;
mod matrix;
mod modulation;
#[cfg(test)]
mod modulation_tests;
mod stage;
#[cfg(test)]
mod tests;
mod tiles;
mod wave;
#[cfg(test)]
mod wave_tests;
pub(super) mod zone;
#[cfg(test)]
mod zone_tests;
mod zoom;

const LARGE: Layout = Layout::LARGE;
const LOW: Layout = Layout::LOW;
/// Those of the pages Mapping and Modulation.
const LARGE_PAGE: Layout = Layout::LARGE_PLAIN;
const LOW_PAGE: Layout = Layout::LOW_PLAIN;

pub(super) const SAMPLER: Family = Family {
    sizes: |open| match open.page {
        SAMPLE => &[LARGE, LOW],
        _ => &[LARGE_PAGE, LOW_PAGE],
    },
    title,
    aside: |_| None,
    stage: stage::stage,
    cards,
    notes,
    live: || Box::<live::Sounding>::default(),
    sketch: live::sketch,
    own: Some(controls::OF_THE_SAMPLE),
};

/// The pages, as `Open::page`.
pub(super) const SAMPLE: u8 = 0;
pub(super) const MAPPING: u8 = 1;
const MODULATION: u8 = 2;

const FILTER: u16 = 2000;
const CUTOFF: u16 = 2001;
const RESONANCE: u16 = 2002;
const ENV_DEPTH: u16 = 2003;
const KEY_TRACK: u16 = 2004;
const VELOCITY: u16 = 2005;
/// Attack, Decay, Sustain and Release.
const AMP_ENV: [u16; 4] = [2006, 2007, 2008, 2009];
const FILTER_ENV: [u16; 4] = [2010, 2011, 2012, 2013];
const LEVEL: u16 = 2014;
const VOICES: u16 = 2015;
pub(super) const MODE: u16 = 2040;
const PLAY_MODE: u16 = 2041;
const GLIDE: u16 = 2042;
const BEND_RANGE: u16 = 2043;
const TUNE: u16 = 2044;
const FIXED_PITCH: u16 = 2045;
const GATE: u16 = 2046;
const START_OFFSET: u16 = 2047;
const WHEEL_VIBRATO: u16 = 2049;
const SLOPE: u16 = 2050;
const DRIVE: u16 = 2051;
const SAMPLE_RATE: u16 = 2052;
const BITS: u16 = 2053;
const AMP_HOLD: u16 = 2054;

/// The place of Off in the menu Filter.
const FILTER_OFF: f64 = 3.;
/// Those of the menu Mode.
const CLASSIC: f64 = 0.;
#[cfg(test)]
const ONE_SHOT: f64 = 1.;
pub(super) const SLICE: f64 = 2.;

fn parameter(id: u16) -> &'static Parameter {
    let device = Face::Instrument(Instrument::Sampler);
    device.parameter(id).expect("a number of the Sampler")
}

fn is_low(layout: Layout) -> bool {
    layout.height < LARGE.height
}

/// How the device plays just now, which decides on the loop, the slices and Play. A curve can have
/// moved it away from the tabs, and the session hears and writes a sample in this mode, too.
pub(super) fn mode_now(panel: &Panel, cx: &App) -> f64 {
    heard_now(panel, cx)[&MODE]
}

/// The same for all knobs.
fn heard_now<'a>(panel: &Panel, cx: &'a App) -> &'a BTreeMap<u16, f64> {
    let (_, live) = panel.family.as_ref().expect("the window of a Sampler");
    live.read(cx).shown().heard
}

/// Whether the envelopes do something when a key goes up, if these numbers are heard.
fn has_release(values: &BTreeMap<u16, f64>) -> bool {
    values[&MODE] == CLASSIC || values[&GATE] != 0.
}

/// The sample that is open. Until somebody chooses one it is the first.
pub(super) fn sample(data: &PanelData, open: Open) -> Option<&ZoneView> {
    let chosen = open.chosen.map(ZoneId::from_raw);
    let chosen = data.samples().find(|view| Some(view.id) == chosen);
    chosen.or(data.zones.first())
}

fn title(panel: &Panel, _: Layout, cx: &Context<Panel>) -> Placed {
    let row = Pages {
        name: n!("Page"),
        names: [t!("Sample"), t!("Mapping"), t!("Modulation")]
            .map(Into::into)
            .into(),
        signs: &[Icon::Wave, Icon::Mapping, Icon::Sine],
        chosen: panel.open.page.into(),
        dots: &[],
        hands: &[],
    };
    let open = |panel: &mut Panel, page: usize, cx: &mut Context<Panel>| {
        let open = panel.open;
        let page = page as u8;
        panel.show(Open { page, ..open }, cx);
    };
    let places = (282., 5., 336., 24.);
    let row = pages(panel, (0., 0., places.2, places.3), row, open, cx);
    let level = panel.title_level(LEVEL, n!("Level"), 200., (43., 100.), cx);
    vec![(places, div().child(row)), ((641., 5., 200., 24.), level)]
}

fn cards(panel: &Panel, layout: Layout, cx: &Context<Panel>) -> Div {
    match panel.open.page {
        SAMPLE => of_the_sound(panel, layout, cx),
        MAPPING => mapping::cards(panel, layout, cx),
        _ => modulation::cards(panel, layout, cx),
    }
}

fn of_the_sound(panel: &Panel, layout: Layout, cx: &Context<Panel>) -> Div {
    let params = panel.parameters.read(cx);
    let on = !panel.data.bypassed;
    let low = is_low(layout);
    let [sound, amp] = Layout::split(layout.knobs(), Some([530., 338.]));
    let large = |id| match low {
        true => Slot::new(id, Middle).leads(),
        false => Slot::new(id, Large),
    };
    let of_sound = [
        large(TUNE).wide(102.),
        large(CUTOFF).wide(102.),
        Slot::new(RESONANCE, if low { Small } else { Middle }),
        Slot::new(START_OFFSET, Small),
        Slot::new(VELOCITY, Small),
    ];
    let [attack, decay, sustain, release] = AMP_ENV;
    let of_amp = [attack, AMP_HOLD, decay, sustain, release].map(|id| Slot::new(id, Small));
    zoom::keys(div(), cx)
        .child(named_knob_row(sound, n!("Sound"), params, on, of_sound))
        .child(knob_row_behind(48., amp, n!("Amp"), params, on, of_amp))
        .child(tiles::controls(panel, layout, cx))
}

/// What the numbers say besides their values, and which of them do nothing now. All of them can
/// still be turned.
fn notes(shown: &Shown) -> BTreeMap<u16, Note> {
    let values = shown.values;
    let mut notes = controls::notes(shown);
    modulation::notes(shown, &mut notes);
    let names = [
        (AMP_ENV[0], t!("Attack")),
        (AMP_HOLD, t!("Hold")),
        (AMP_ENV[1], t!("Decay")),
        (AMP_ENV[2], t!("Sustain")),
        (AMP_ENV[3], t!("Release")),
        (FILTER_ENV[0], t!("Attack")),
        (FILTER_ENV[1], t!("Decay")),
        (FILTER_ENV[2], t!("Sustain")),
        (FILTER_ENV[3], t!("Release")),
    ];
    for (id, name) in names {
        notes.entry(id).or_default().name = Some(name);
    }
    for (id, off) in [
        (DRIVE, 0.),
        (SAMPLE_RATE, 48_000.),
        (BITS, 16.),
        (GLIDE, 0.),
    ] {
        if values[&id] == off {
            notes.entry(id).or_default().says = Some(t!("Off").into());
        }
    }
    // What is heard decides on that, as in the other windows.
    let values = shown.heard;
    let mut quiet = |ids: &[u16], why| {
        for id in ids {
            notes.entry(*id).or_default().quiet = Some(why);
        }
    };
    if !has_release(values) {
        quiet(&[AMP_ENV[3], FILTER_ENV[3]], t!("Gate Is Off"));
    }
    if values[&ENV_DEPTH] == 0. {
        quiet(&FILTER_ENV, t!("Env Depth Is Zero"));
    }
    if values[&FILTER] == FILTER_OFF {
        let others = [CUTOFF, RESONANCE, SLOPE, ENV_DEPTH, KEY_TRACK];
        quiet(&others, t!("Filter Is Off"));
        quiet(&FILTER_ENV, t!("Filter Is Off"));
    }
    if values[&MODE] == CLASSIC {
        quiet(&[GATE], t!("For One Shot and Slice"));
    }
    notes
}

/// Opens the route named by an arc while leaving the current sample selected.
pub(super) fn press_arc(
    panel: &mut Panel,
    event: &MouseDownEvent,
    w: &mut Window,
    cx: &mut Context<Panel>,
) -> bool {
    if event.button != MouseButton::Left
        || panel.open.page != SAMPLE
        || panel.sampler_family(cx).is_none()
        || panel.menu.is_some()
        || panel.parameters.read(cx).has_menu()
    {
        return false;
    }
    let Some(route) = panel
        .dots
        .as_ref()
        .and_then(|dots| dots.read(cx).arc_at(event.position))
    else {
        return false;
    };
    if panel.is_browsing() {
        panel.reset_browser(cx);
    }
    matrix::choose(panel, route, cx);
    panel.show(
        Open {
            page: MODULATION,
            part: None,
            ..panel.open
        },
        cx,
    );
    matrix::focus(panel, route, w, cx);
    true
}
