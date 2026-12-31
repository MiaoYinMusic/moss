use moss_effects::{Effect, Kind, Parameter};
use moss_instruments::Instrument;
use moss_instruments::wave::{Part, SOURCES, TARGETS, pair, pair_parameters};
use moss_project_session::{MidiEffect, midi_parameters};
use std::fmt::Write;

#[test]
fn built_in_parameter_tables_keep_their_order_and_values() {
    let mut table = String::new();
    let mut add = |name: &str, params: &[Parameter]| {
        writeln!(table, "[{name}]").unwrap();
        for p in params {
            write!(table, "{}|{}|{}|", p.id, p.name, p.group).unwrap();
            match p.kind {
                Kind::Range {
                    min,
                    mid,
                    max,
                    unit,
                } => write!(table, "range {min} {mid} {max} {unit:?}"),
                Kind::Switch => write!(table, "switch"),
                Kind::Choice(items) => write!(table, "choice {items:?}"),
                Kind::List { items, room } => write!(table, "list {room} {items:?}"),
            }
            .unwrap();
            if !p.values.is_empty() {
                write!(table, " {:?}", p.values).unwrap();
            }
            write!(table, "|{}", p.default).unwrap();
            if p.first_items > 0 {
                write!(table, "|grown {}", p.first_items).unwrap();
            }
            if !p.positions.is_empty() {
                write!(table, "|at {:?}", p.positions).unwrap();
            }
            if p.fixed {
                write!(table, "|fixed").unwrap();
            }
            writeln!(table).unwrap();
        }
    };
    for i in Instrument::ALL {
        add(i.name(), i.parameters());
    }
    // Each pair of a source and a target has its places in these two lists and the same ranges.
    let ends = [(0, 0), (SOURCES.len() - 1, TARGETS.len() - 1)];
    let ends = ends.map(|(source, target)| pair(source, target, Part::Amount));
    let pairs = pair_parameters().iter().filter(|p| {
        let is_part = |first| (first..first + 3).contains(&p.id);
        ends.into_iter().any(is_part)
    });
    add("Wave Synth pairs", &pairs.copied().collect::<Vec<_>>());
    for e in Effect::ALL {
        add(e.name(), e.parameters());
    }
    for m in MidiEffect::ALL {
        add(m.name(), midi_parameters(m));
    }
    for (n, source) in SOURCES.iter().enumerate() {
        writeln!(table, "source {n} {source}").unwrap();
    }
    for (n, target) in TARGETS.iter().enumerate() {
        writeln!(table, "target {n} {target}").unwrap();
    }
    let hash = table.bytes().fold(0xcbf29ce484222325_u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x100000001b3)
    });
    let expected = include_str!("catalog.txt");
    let mut lines = table.lines();
    let mut device = "";
    for line in expected.lines() {
        assert_eq!(lines.next(), Some(line), "first change in {device}");
        if line.starts_with('[') {
            device = line;
        }
    }
    assert_eq!(lines.next(), None, "extra parameter after {device}");
    assert_eq!(hash, 0xa5ca69aff0b648c9);
}
