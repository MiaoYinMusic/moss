//! What the knobs and modulations of a Wave Synth are called in the language of the window.

use moss_project_model::Slot;
use moss_project_session::Instrument;
use moss_project_session::wave_synth::{
    Part, SOURCES, TARGETS, called, is_effect_inside, pair, unpair,
};
use moss_ui_kit::{parameters, t, words};

/// Such as "Filter Cutoff" or "LFO 1 to Filter Cutoff". `None` for what no Wave Synth has. A
/// macro has the name that somebody gave it.
pub fn knob_name(slot: &Slot, id: u16) -> Option<String> {
    let Some((source, target, part)) = unpair(id) else {
        let english = Instrument::WaveSynth.parameter(id)?.name;
        let given = called(slot, english);
        return if given == english {
            knob_title(id)
        } else {
            Some(given.into())
        };
    };
    let name = t!(
        "{source} to {target}",
        source = source_name(slot, source),
        target = knob_title(TARGETS[target])?
    );
    Some(match part {
        Part::Amount => name,
        // As in the menu and in the Matrix.
        Part::BothWays => format!("{name} {}", t!("Both Ways")),
        Part::Via => format!("{name} {}", t!("Via")),
    })
}

/// How far a source moves a knob when somebody brings them together, in percent.
pub const FIRST_AMOUNT: f64 = 25.0;

/// Such as “LFO 1”, or the name that somebody gave a macro. Only a newer Moss can name the others.
pub fn source_name(slot: &Slot, source: usize) -> String {
    let Some(&own) = SOURCES.get(source) else {
        return t!("Unknown").into();
    };
    match called(slot, own) {
        given if given == own => words::text("", own).into(),
        given => given.into(),
    }
}

/// How far a source moves a knob, such as “+25 %”.
pub fn amount_text(amount: f64) -> String {
    let knob = Instrument::WaveSynth.parameter(pair(0, 0, Part::Amount));
    let text = knob.map_or_else(String::new, |knob| knob.text(amount));
    if amount > 0. {
        format!("+{text}")
    } else {
        text
    }
}

/// With its group, such as “Filter Cutoff”.
pub fn knob_title(id: u16) -> Option<String> {
    let knob = Instrument::WaveSynth.parameter(id)?;
    let point = knob.name.strip_prefix("Point ");
    let name = match point.and_then(|it| it.split_once(' ')) {
        Some((n, what)) => {
            let what = match what {
                "Curve" => t!("Curve"),
                what => words::text("", what),
            };
            t!("Point {n} {what}", n, what)
        }
        None => parameters::name_of(knob).into(),
    };
    Some(match knob.group {
        "" => name,
        group => format!("{} {name}", group_name(group)),
    })
}

/// The name of knobs that belong together, such as “Filter”. Those of effects are English in
/// every language.
pub fn group_name(group: &'static str) -> &'static str {
    if is_effect_inside(group) {
        group
    } else {
        words::text("", group)
    }
}

/// What a change is called in the history.
pub fn change_label(english: &str) -> String {
    words::label(&with_pairs(english), "")
}

/// Changes such as “Assign LFO 1 to Filter Cutoff”, also inside of a message, with the name of
/// the modulation in the language of the window. That name consists of several texts.
pub fn with_pairs(english: &str) -> String {
    let said = |text: String, verb: &str| {
        let mut parts = text.split(verb);
        let before = parts.next().unwrap_or_default().to_owned();
        parts.fold(before, |said, part| {
            let (name, rest) = part.split_at(part.find('”').unwrap_or(part.len()));
            let name = of_pair(name).unwrap_or_else(|| name.into());
            said + verb + &name + rest
        })
    };
    ["Assign ", "Remove "]
        .into_iter()
        .fold(english.into(), said)
}

fn of_pair(english: &str) -> Option<String> {
    let (source, target) = english.rsplit_once(" to ")?;
    let is_meant = |id: &&u16| {
        let knob = Instrument::WaveSynth.parameter(**id);
        knob.is_some_and(|it| format!("{} {}", it.group, it.name).trim_start() == target)
    };
    let target = knob_title(*TARGETS.iter().find(is_meant)?)?;
    let own = SOURCES.iter().find(|it| **it == source);
    let source = own.map_or(source, |own| words::text("", own));
    Some(t!("{source} to {target}", source, target))
}
