//! Where each control of the Wave Synth is on each page, from before it got the face of the family.
//! `places-en.txt` has a line for each control and place: its name, x, y, width and height, and the
//! pages. To write both files again, run this test with `MOSS_WRITE_PLACES` set to their folder.

use super::*;
use crate::presenters::support::TempFolder;
use crate::ui_tests::automation::in_each_language;
use moss_project_session::Profile;
use moss_project_session::wave_synth::LFO_POINTS;
use std::path::Path;

const TEST: &str = "effect_panel::wave::tests::places::the_synth_keeps_every_control_where_it_was";
const EFFECTS: std::ops::Range<u16> = 6000..6700;

#[gpui::test]
fn the_synth_keeps_every_control_where_it_was(cx: &mut TestAppContext) {
    if !in_each_language(TEST, &["en", "zh-Hans"]) {
        return;
    }
    moss_project_session::offer_wave_synth();
    let language = std::env::var("MOSS_TEST_LANGUAGE").unwrap();
    let folder = TempFolder::new("wave-places");
    let (profile, _) = Profile::open(folder.path()).unwrap();
    cx.update(|cx| library::install(&profile, cx));
    let (layer, cx) = setup(cx);
    let rings = rings::rings(&layer, cx);
    let selectors = selectors();
    let mut places: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut record = |cx: &mut VisualTestContext, page: &str| {
        cx.run_until_parked();
        cx.update(|w, cx| {
            w.refresh();
            w.draw(cx).clear(cx);
        });
        let corner = find(cx, format!("effect-{SLOT}")).unwrap().origin;
        let page = page.replace(" + ", "-").replace(' ', "-");
        let mut frame = |control: &str, bounds: Rect| {
            // A preset star's selector contains the preset name.
            let control = control.replace(' ', "%20");
            let at = bounds.origin - corner;
            let [x, y, width, height] = [at.x, at.y, bounds.size.width, bounds.size.height]
                .map(|v| (f32::from(v) * 100.).round() / 100. + 0.);
            let place = format!("{control} {x} {y} {width} {height}");
            places.entry(place).or_default().push(page.clone());
        };
        for (id, bounds) in knobs(cx) {
            frame(&format!("knob-{id}"), bounds);
        }
        for id in &selectors {
            if let Some(bounds) = find(cx, id) {
                frame(id, bounds);
            }
        }
        // The arcs use these bounds, which can be smaller than the knob's hit area.
        rings.read_with(cx, |rings, _| {
            for (id, place) in rings.places.borrow().iter() {
                frame(&format!("ring-{id}"), place.bounds);
            }
        });
    };

    for page in PAGES {
        open(cx, page);
        record(cx, page);
    }
    open(cx, "Effects");
    for id in EFFECTS.step_by(100) {
        click(cx, format!("wave-effect-{id}"));
        record(cx, &format!("Effects-{id}"));
    }
    open(cx, "Osc A");
    for source in ["Env-2", "LFO-2"] {
        click(cx, format!("wave-{source}"));
        record(cx, &format!("Osc-A-{source}"));
        assert!(find(cx, "table-0").is_none());
    }
    show_points(&layer, &lfo::drawing(0), cx);
    open(cx, "LFO 2");
    record(cx, "LFO-2-drawn");
    for id in [4510, 4514, 4518, 4522] {
        assert!(find(cx, format!("point-{id}")).is_some());
    }

    let pairs = [
        rings::moves(rings::ENV_2, 4102, 25.),
        rings::moves(rings::LFO_1, 4202, 40.),
    ];
    rings::set(&layer, rings::assigned(&[], &pairs), cx);
    open(cx, "Matrix");
    record(cx, "Matrix-two-modulations");
    for id in ["matrix-amount-0", "matrix-amount-1", "matrix-last-2"] {
        assert!(find(cx, id).is_some(), "{id}");
    }

    open(cx, "Sound");
    click(cx, "preset-name");
    record(cx, "Presets");
    assert!(find(cx, "preset-0").is_some());
    click(cx, "preset-save-as");
    record(cx, "Presets-Save-As");
    assert!(find(cx, "preset-category").is_some());

    let of = |(place, pages): (&String, &Vec<String>)| format!("{place} {}\n", pages.join(" "));
    let text: String = places.iter().map(of).collect();
    if let Some(folder) = std::env::var_os("MOSS_WRITE_PLACES") {
        let file = Path::new(&folder).join(format!("places-{language}.txt"));
        std::fs::write(file, text).unwrap();
        return;
    }
    let before = match language.as_str() {
        "en" => include_str!("places-en.txt"),
        _ => include_str!("places-zh-Hans.txt"),
    };
    let expected: BTreeSet<_> = before.lines().collect();
    let actual: BTreeSet<_> = text.lines().collect();
    let differences = expected
        .difference(&actual)
        .map(|line| format!("- {line}"))
        .chain(actual.difference(&expected).map(|line| format!("+ {line}")));
    let differences = differences.take(40).collect::<Vec<_>>().join("\n");
    assert!(
        differences.is_empty(),
        "Control frames changed:\n{differences}"
    );
}

fn selectors() -> Vec<String> {
    let mut ids: Vec<_> = [
        "wave-back",
        "wave-stage",
        "wave-modulations",
        "wave-effects",
        "grip-open",
        "table-0",
        "table-1",
        "filter-curve",
        "lfo-picture",
        "lfo-drawings",
        "preset-name",
        "preset-previous",
        "preset-next",
        "preset-save",
        "preset-save-as",
        "preset-revert",
        "preset-ok",
        "preset-cancel",
        "preset-category",
        "search-presets",
        "text-field",
        "shelf-all",
        "shelf-favorites",
        "shelf-own",
        "effect-power",
        "effect-close",
        "side-chain",
        "title-track",
    ]
    .map(str::to_owned)
    .into();
    ids.push(format!("title-{SLOT}"));
    ids.extend(PAGES.map(|page| format!("wave-{}", page.replace(" + ", "-").replace(' ', "-"))));
    ids.extend(EFFECTS.step_by(100).map(|id| format!("wave-effect-{id}")));
    ids.extend((0..11).map(|n| format!("grip-{n}")));
    ids.extend(
        SOURCES[11..]
            .iter()
            .map(|name| format!("grip-{}", name.replace(' ', "-"))),
    );
    ids.extend((0..4).map(|n| format!("macro-name-{n}")));
    for source in 0..sources::ENVELOPES {
        let id = sources::first_id(source);
        for handle in ["attack", "hold", "decay", "sustain", "release"] {
            ids.push(format!("envelope-{id}-{handle}"));
        }
    }
    for source in sources::ENVELOPES..sources::TILES {
        let first = sources::first_id(source);
        for n in 0..LFO_POINTS {
            let id = first + 10 + 4 * n as u16;
            ids.extend([format!("point-{id}"), format!("line-{id}")]);
        }
    }
    for n in 0..3 {
        for column in ["source", "target", "amount", "direction", "via", "last"] {
            ids.push(format!("matrix-{column}-{n}"));
        }
        ids.push(format!("grip-line-{n}"));
    }
    let presets = Face::Instrument(Instrument::WaveSynth);
    ids.extend(
        presets
            .categories()
            .iter()
            .map(|name| format!("shelf-{name}")),
    );
    for (n, preset) in presets.presets().iter().enumerate() {
        ids.extend([format!("preset-{n}"), format!("star-{}", preset.name)]);
    }
    ids
}
