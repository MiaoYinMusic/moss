use moss_effects::{Effect, Kind, Parameter};
use moss_instruments::Instrument;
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
            }
            .unwrap();
            write!(table, "|{}", p.default).unwrap();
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
    for e in Effect::ALL {
        add(e.name(), e.parameters());
    }
    for m in MidiEffect::ALL {
        add(m.name(), midi_parameters(m));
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
    assert_eq!(hash, 0x80632e9ae399d0d2);
}
