//! Check that random sequences of agent requests leave a readable project.
//!
//! Set MOSS_SEEDS to the last seed (default 5), MOSS_TRACE to print requests and refusals.
//! Run with --nocapture for counts. Replays don't inflate them.
#[path = "../../project-session/tests/support.rs"]
mod support;

// Length isn't re-exported. Exercise the actual reader, including its own examples.
#[allow(dead_code)]
#[path = "../src/musical_input.rs"]
mod musical_input;

use moss_actions::{ActionRunner, Outcome, Pointing, Problem, Request, all};
use moss_project_model::{Bars, Clock, Editor, Person, PersonId, Project, Ticks, TrackKind};
use moss_project_session::{FactoryDevice, Instrument, Session};
use musical_input::{Length, Pitch, Position};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use support::Rig;

struct Random(u64);

impl Random {
    fn next(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 as usize % n
    }

    fn pick<'a, T>(&mut self, list: &'a [T]) -> &'a T {
        &list[self.next(list.len())]
    }

    fn shuffle<T>(&mut self, list: &mut [T]) {
        for i in (1..list.len()).rev() {
            list.swap(i, self.next(i + 1));
        }
    }
}

fn session(i: u64, rig: &Rig) -> Session {
    let person = Person {
        id: PersonId::from_raw(i.into()),
        name: format!("Member {i}"),
        colour: None,
    };
    let editor = Editor::with_session(person, i, Clock::fixed(1000));
    Session::with_editor(editor, rig.setup()).unwrap()
}

fn list(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}

fn by<'a>(rows: &'a Value, key: &str, value: &Value) -> &'a Value {
    list(rows)
        .iter()
        .find(|r| &r[key] == value)
        .unwrap_or_else(|| panic!("no {key}={value} in {rows}"))
}

fn string(v: &Value) -> &str {
    v.as_str().unwrap()
}

fn tick(v: &Value, bars: &Bars) -> Ticks {
    Position(string(v).into()).read(bars).unwrap()
}

fn span(at: &Value, length: &Value, start: Ticks, duration: Ticks, p: &Project) {
    let t = tick(at, p.bars());
    assert_eq!(t, start, "{at}");
    let n = Length(string(length).into()).read(t, p).unwrap();
    assert_eq!(n, duration, "{at} for {length}, raw {start} + {duration}");
}

fn read(d: &mut ActionRunner, s: &mut Session, query: &Value, skip: usize) -> Value {
    let mut q = query.clone();
    q["skip"] = json!(skip);
    let answer = d
        .read(s, &Pointing::default(), q)
        .unwrap_or_else(|e| panic!("{query}: {e}"));
    assert_eq!(answer["names_are_data"], true);
    answer
}

// Also start inside a page. A broken skip can otherwise go unnoticed in small songs.
fn pages(d: &mut ActionRunner, s: &mut Session, q: Value) -> Value {
    let fields: &[(&str, &str)] = match string(&q["kind"]) {
        "project" => &[("tracks", "more")],
        "strip" => &[("regions", "more"), ("plug_ins", "more_slots")],
        "region" => &[
            ("events", "more"),
            ("controller_events", "more_controllers"),
        ],
        _ => &[("items", "more")],
    };
    let limit = match string(&q["kind"]) {
        "region" => 500,
        "history" => 20,
        _ => 100,
    };
    let mut result = read(d, s, &q, 0);
    for &(key, more) in fields {
        assert!(result[key].is_null() || result[key].is_array(), "{q}");
        let rows = list(&result[key]);
        let count = rows.len() + result[more].as_u64().unwrap_or(0) as usize;
        assert_eq!(rows.len(), count.min(limit));
        if key == "items" || key == "tracks" || key == "events" {
            assert!(result[key].is_array() && result[more].is_u64(), "{q}");
        }
        if count == 0 {
            continue;
        }
        let mut combined = rows.to_vec();
        let mut skip = 1;
        loop {
            let next = read(d, s, &q, skip);
            let page = list(&next[key]);
            assert_eq!(page.len(), limit.min(count - skip), "{q} at {skip}");
            assert_eq!(
                next[more].as_u64().unwrap_or(0) as usize,
                count - skip - page.len(),
                "{q}"
            );
            if key == "events" && next["notes"].is_number() {
                assert_eq!(next["first_note_number"], skip + 1);
            }
            let overlap = combined.len() - skip;
            for (before, now) in combined[skip..].iter().zip(page) {
                let (mut before, mut now) = (before.clone(), now.clone());
                // Left out where there was no time to try it, as on a busy computer.
                if before["undoable"].is_null() || now["undoable"].is_null() {
                    for row in [&mut before, &mut now] {
                        row.as_object_mut().map(|row| row.remove("undoable"));
                    }
                }
                assert_eq!(before, now, "{q}");
            }
            combined.extend_from_slice(&page[overlap..]);
            if combined.len() == count {
                break;
            }
            skip = combined.len();
        }
        result[key] = Value::Array(combined);
    }
    result
}

fn region(
    d: &mut ActionRunner,
    s: &mut Session,
    p: &Project,
    c: &moss_project_model::Clip,
    id: &Value,
) -> Value {
    let bars = p.bars();
    let mut r = pages(d, s, json!({"kind":"region","region":id}));
    let mut details = read(d, s, &json!({"kind":"details","region":id}), 0);
    details.as_object_mut().unwrap().remove("names_are_data");
    assert_eq!(details, r["details"]);
    assert_eq!(r["id"], *id);
    assert_eq!(r["name"], c.name);
    assert!(c.start >= 0 && c.length > 0 && c.repeats_until >= c.end());
    span(&r["at"], &r["length"], c.start, c.length, p);
    assert_eq!(tick(&details["end"], bars), c.end());
    assert_eq!(r["loops_until"].is_string(), c.repeats_until > c.end());
    if c.repeats_until > c.end() {
        assert_eq!(tick(&r["loops_until"], bars), c.repeats_until);
    }
    if c.kind == TrackKind::Audio {
        r["flex"] = pages(d, s, json!({"kind":"flex","region":id}))["items"].take();
        if c.chosen.is_some() {
            r["choices"] = pages(d, s, json!({"kind":"takes","region":id}))["items"].take();
        }
        if p.track(c.track).unwrap().flex == Some(moss_project_model::FlexMode::Pitch) {
            r["pitches"] = pages(d, s, json!({"kind":"pitches","region":id}))["items"].take();
            if let Some(folder) = p.takes_of(c) {
                let mut heard = list(&r["pitches"]).iter();
                for part in p.sections(c) {
                    let index = folder
                        .takes
                        .iter()
                        .position(|t| Some(t.id) == part.take)
                        .unwrap();
                    let take = pages(d, s, json!({"kind":"pitches","region":id,"take":index+1}));
                    for row in list(&take["items"]) {
                        let at = tick(&row["at"], bars);
                        let end = at + Length(string(&row["length"]).into()).read(at, p).unwrap();
                        let from = at.max(c.to_timeline(part.start));
                        let to = end.min(c.to_timeline(part.end));
                        if from < to {
                            let played = heard.next().unwrap();
                            assert_eq!(played["take"], index + 1);
                            assert_eq!(played["number"], row["number"]);
                            assert_eq!(played["pitch"], row["pitch"]);
                            span(&played["at"], &played["length"], from, to - from, p);
                        }
                    }
                }
                assert_eq!(heard.next(), None);
                return r;
            }
            let recording = p.recording(c.source).unwrap();
            let map = p.flex(c.source);
            let edge = |frame: u64| {
                (c.tick_of_frame(recording, map.heard_at(frame as f64))
                    .round() as Ticks)
                    .clamp(c.start, c.end())
            };
            let (left, right) = p.flex_edges(c).unwrap();
            let mut rows = list(&r["pitches"]).iter();
            for note in s.pitches_for(c.source).unwrap().notes {
                if note.to > left.frame as u64 && note.from < right.frame as u64 {
                    let row = rows.next().unwrap();
                    let (a, b) = (edge(note.from), edge(note.to));
                    span(&row["at"], &row["length"], a.min(b), (a - b).abs(), p);
                }
            }
            assert_eq!(rows.next(), None);
        }
        return r;
    }
    let visible = c.source_start..c.source_end;
    let notes = p.notes(c.source);
    let mut events = list(&r["events"]).iter();
    for note in notes.iter() {
        assert!((1..=127).contains(&note.velocity) && note.key <= 127 && note.length > 0);
        if visible.contains(&note.start) {
            let e = events.next().unwrap();
            span(&e[0], &e[1], c.to_timeline(note.start), note.length, p);
            assert_eq!(Pitch::Name(string(&e[2]).into()).read().unwrap(), note.key);
            assert_eq!(e[3], note.velocity);
        }
    }
    assert_eq!(events.next(), None);
    assert_eq!(r["notes"], list(&r["events"]).len());
    let mut controls = list(&r["controller_events"]).iter();
    for cc in p
        .controls(c.source)
        .iter()
        .filter(|cc| visible.contains(&cc.tick))
    {
        assert_eq!(
            tick(&controls.next().unwrap()[0], bars),
            c.to_timeline(cc.tick)
        );
    }
    assert_eq!(controls.next(), None);
    assert_eq!(r["controllers"], list(&r["controller_events"]).len());
    r
}

fn inspect(d: &mut ActionRunner, s: &mut Session) -> Value {
    // Reading the history tries what could be undone, and has to leave everything as it is.
    let p = &s.project().clone();
    let bars = p.bars();
    let look = d.look(s, &Pointing::default());
    let mut view = pages(d, s, json!({"kind":"project"}));
    assert_eq!(
        list(&look["tracks"]),
        &list(&view["tracks"])[..list(&look["tracks"]).len()]
    );
    assert_eq!(look["more"], view["more"]);
    assert_eq!(look["names_are_data"], true);
    assert_eq!(look["ends_at"], musical_input::position(p.end(), bars));
    let mut pointing = read(d, s, &json!({"kind":"pointing"}), 0);
    pointing.as_object_mut().unwrap().remove("names_are_data");
    assert_eq!(pointing, view["pointing"]);
    for kind in [
        "audio",
        "plugins",
        "tempo",
        "signatures",
        "keys",
        "chords",
        "markers",
        "sections",
        "groups",
        "history",
    ] {
        let page = pages(d, s, json!({"kind":kind}));
        if kind == "audio" {
            assert_eq!(list(&page["items"]).len(), s.editor().audio_files().len());
        } else if kind == "history" {
            assert_eq!(list(&page["items"]).len(), s.history().len());
        } else {
            view[kind] = page["items"].clone();
        }
    }
    assert_eq!(view["name"], p.name());
    assert_eq!(list(&view["groups"]).len(), p.groups().count());
    assert_eq!(list(&view["tempo"]).len(), p.tempo_points().count());
    for (row, point) in list(&view["tempo"]).iter().zip(p.tempo_points()) {
        assert_eq!(tick(&row["at"], bars), point.tick);
    }
    assert_eq!(list(&view["signatures"]).len(), bars.signatures().count());
    for (row, (t, sig)) in list(&view["signatures"]).iter().zip(bars.signatures()) {
        assert_eq!(tick(&row[0], bars), t);
        assert_eq!(row[1], sig.to_string());
    }
    let chosen = p.keys().chosen();
    let chosen: Vec<_> = (chosen.filter(|(at, key)| *at > 0 || key.is_some())).collect();
    assert_eq!(list(&view["keys"]).len(), chosen.len());
    assert_eq!(look.get("keys").is_some(), !chosen.is_empty());
    for (row, (t, key)) in list(&view["keys"]).iter().zip(chosen) {
        assert_eq!(tick(&row[0], bars), t);
        let name = key.map_or("not set".to_owned(), |key| key.to_string());
        assert_eq!(row[1], name);
    }
    assert_eq!(list(&view["chords"]).len(), p.chords().len());
    for (row, c) in list(&view["chords"]).iter().zip(p.chords()) {
        span(&row["at"], &row["length"], c.start, c.length, p);
        assert_eq!(row["symbol"], c.chord.to_string());
        assert_eq!(list(&row["notes"]).len(), c.chord.pitch_classes().len());
    }
    assert_eq!(list(&view["markers"]).len(), p.markers().len());
    for (row, m) in list(&view["markers"]).iter().zip(p.markers()) {
        assert_eq!(tick(&row["at"], bars), m.tick);
        assert_eq!(row["name"], m.name);
    }
    let mut end = 0;
    assert_eq!(list(&view["sections"]).len(), p.song_sections().len());
    for (row, a) in list(&view["sections"]).iter().zip(p.song_sections()) {
        assert_eq!(end, a.start);
        assert!(a.length > 0);
        span(&row["at"], &row["length"], a.start, a.length, p);
        assert_eq!(row["name"], a.name);
        end += a.length;
    }
    let tracks = p.strips_in_order();
    assert_eq!(list(&view["tracks"]).len(), tracks.len());
    for (row, t) in view["tracks"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .zip(tracks)
    {
        *row = inspect_strip(d, s, p, t, &row["id"]);
    }
    inspect_summaries(d, s, &view);
    assert_eq!(s.project(), p);
    view
}

// What one answer says about many things is the same as reading each of them.
fn inspect_summaries(d: &mut ActionRunner, s: &mut Session, view: &Value) {
    let found = read(d, s, &json!({"kind":"check"}), 0);
    assert!(list(&found["remarks"]).iter().all(Value::is_string));
    let all = read(d, s, &json!({"kind":"region","regions":"all"}), 0);
    assert!(all["more"] != 0 || list(&all["items"]).len() == regions(view).count());
    for row in list(&all["items"]) {
        let single = regions(view).find(|r| r["id"] == row["id"]).unwrap();
        let same = |single: &Value, row: &Value, defaults: &Value| {
            let given = row.as_object().unwrap();
            for (key, value) in given {
                // Only the first few aliases are listed in a summary, and pages differ.
                if !["details", "shares_notes_with", "more_aliases", "more"].contains(&&**key) {
                    assert_eq!(&single[key], value, "{key} of {}", row["id"]);
                }
            }
            for (key, value) in defaults.as_object().unwrap() {
                // A recording has no notes or controllers to speak of.
                let is_left_out = !given.contains_key(key) && !single[key].is_null();
                if is_left_out && !["details", "more"].contains(&&**key) {
                    assert_eq!(&single[key], value, "{key} of {}", row["id"]);
                }
            }
        };
        same(single, row, &all["defaults"]);
        same(
            &single["details"],
            &row["details"],
            &all["defaults"]["details"],
        );
    }
    for t in tracks(view).iter().filter(|t| slots(t).next().is_some()) {
        let turned = read(d, s, &json!({"kind":"knobs","track":t["id"]}), 0);
        for row in list(&turned["items"]) {
            let slot = slots(t).find(|s| s["id"] == row["slot"]).unwrap();
            let knobs = row["knobs"].as_object().into_iter().flatten();
            for (name, text) in knobs {
                assert_eq!(&by(&slot["knobs"], "name", &json!(name))["text"], text);
            }
        }
    }
}

fn inspect_strip(
    d: &mut ActionRunner,
    s: &mut Session,
    p: &Project,
    t: &moss_project_model::Track,
    id: &Value,
) -> Value {
    let bars = p.bars();
    let mut strip = pages(d, s, json!({"kind":"strip","track":id}));
    assert_eq!(strip["id"], *id);
    assert_eq!(strip["name"], t.name);
    assert_eq!(strip["volume_db"], t.volume_db);
    if t.kind != TrackKind::Folder {
        assert_eq!(strip["pan"].as_f64().unwrap() / 100., t.pan)
    }
    let points = pages(d, s, json!({"kind":"automation","track":id}));
    let mut items = list(&points["items"]).iter();
    for lane in p.automated(t.id) {
        for pt in p.points(lane).iter() {
            let item = items.next().unwrap();
            assert_eq!(tick(&item["at"], bars), pt.tick);
            assert!(item["target"].is_object());
            let number = || item["value"].as_f64().unwrap();
            let raw = item["exact"]["raw"].as_f64();
            match lane {
                moss_project_model::Automated::Pan(_) => {
                    assert_eq!(raw.unwrap_or_else(|| number() / 100.), pt.value)
                }
                moss_project_model::Automated::Knob(slot, k) => {
                    let knob =
                        moss_project_session::built_in_parameter(p.slot(slot).unwrap(), k).unwrap();
                    let choice = item["value"].as_str();
                    let value = choice.map_or_else(number, |text| knob.parse(text).unwrap());
                    assert_eq!(raw.unwrap_or_else(|| knob.to_unit(value)), pt.value);
                    if raw.is_some() {
                        assert_eq!(value, knob.from_unit(pt.value));
                    }
                }
                _ => assert_eq!(number(), pt.value),
            }
        }
    }
    assert_eq!(items.next(), None);
    strip["points"] = points["items"].clone();
    for rack in ["plug_ins", "midi_effects"] {
        for slot in strip[rack].as_array_mut().into_iter().flatten() {
            let id = &slot["id"];
            let knobs = pages(d, s, json!({"kind":"knobs","slot":id}));
            assert_eq!(knobs, pages(d, s, json!({"kind":"parameters","slot":id})));
            let presets = pages(d, s, json!({"kind":"presets","slot":id}));
            let names: Vec<_> = list(&presets["items"])
                .iter()
                .map(|row| &row["name"])
                .collect();
            assert_eq!(knobs["presets"], json!(names));
            if slot["name"] == "Sampler" {
                slot["zones"] = pages(d, s, json!({"kind":"zones","slot":id}))["items"].take();
            }
            slot["knobs"] = knobs["items"].clone();
            slot["chords"] = knobs["chords"].clone();
        }
    }
    let mut clips = p.clips_on(t.id).collect::<Vec<_>>();
    clips.sort_by_key(|c| (c.start, c.id));
    assert_eq!(list(&strip["regions"]).len(), clips.len());
    for (i, c) in clips.into_iter().enumerate() {
        let r = region(d, s, p, c, &strip["regions"][i]["id"]);
        assert_eq!(r["details"]["track"], *id);
        strip["regions"][i] = r;
    }
    strip
}

// The editor deliberately keeps unused sources and take membership for
// aliases and redo (as in requests.rs). Only permit that for source creators.
fn restored(before: &Project, after: &Project, request: &Request) {
    if before == after {
        return;
    }
    assert!(
        request.actions.iter().any(|a| matches!(
            string(&a["do"]),
            "add_region"
                | "add_audio"
                | "copy_regions"
                | "duplicate_track"
                | "make_independent"
                | "duplicate_part"
                | "copy_sections"
                | "join_regions"
                | "split_regions"
                | "pack_takes"
                | "unpack_takes"
                | "stretch_midi"
                | "flex_marker"
                | "reset_flex"
                | "flatten_takes"
                | "comp"
                | "notes_from_audio"
                | "apply_midi_effects"
                | "move_sections"
                | "clear_sections"
                | "remove_sections"
        )),
        "undo changed project: {:?}",
        request.actions
    );
    assert_eq!(before.name(), after.name());
    assert_eq!(before.end(), after.end());
    assert_eq!(before.bars(), after.bars());
    assert_eq!(before.tempo(), after.tempo());
    assert!(before.tempo_points().eq(after.tempo_points()));
    assert_eq!(before.keys(), after.keys());
    assert_eq!(before.chords(), after.chords());
    assert_eq!(before.markers(), after.markers());
    assert_eq!(before.song_sections(), after.song_sections());
    assert!(before.groups().eq(after.groups()));
    assert_eq!(before.strips_in_order(), after.strips_in_order());
    for t in before.strips_in_order() {
        assert!(before.groups_of(t.id).eq(after.groups_of(t.id)));
        assert_eq!(before.slots(t.id), after.slots(t.id));
        assert_eq!(before.midi_slots(t.id), after.midi_slots(t.id));
        for slot in before.slots(t.id) {
            assert!(before.sounds(slot.id).eq(after.sounds(slot.id)));
        }
        assert_eq!(before.sends(t.id), after.sends(t.id));
        assert_eq!(before.automated(t.id), after.automated(t.id));
        for lane in before.automated(t.id) {
            assert_eq!(before.points(lane), after.points(lane));
        }
    }
    assert!(before.clips().eq(after.clips()));
    for c in before.clips() {
        assert_eq!(before.source(c.source), after.source(c.source));
        assert_eq!(before.notes(c.source), after.notes(c.source));
        assert_eq!(before.controls(c.source), after.controls(c.source));
        assert_eq!(
            before.pitch_notes(c.source, &[]),
            after.pitch_notes(c.source, &[])
        );
        assert_eq!(before.flex(c.source), after.flex(c.source));
        assert_eq!(before.takes_of(c), after.takes_of(c));
    }
}

fn tracks(view: &Value) -> &[Value] {
    list(&view["tracks"])
}

fn regions(view: &Value) -> impl Iterator<Item = &Value> {
    tracks(view).iter().flat_map(|t| list(&t["regions"]))
}

fn slots(t: &Value) -> impl Iterator<Item = &Value> {
    list(&t["plug_ins"]).iter().chain(list(&t["midi_effects"]))
}

fn check_values(bars: &Bars, before: &Value, after: &Value, a: &Value, result: &Value) {
    let same = |row: &Value, keys: &[&str]| {
        for &k in keys {
            if let Some(wanted) = a.get(k) {
                if let Some(n) = wanted.as_f64() {
                    assert_eq!(row[k].as_f64(), Some(n), "{k} in {a}");
                } else {
                    assert_eq!(&row[k], wanted, "{k} in {a}");
                }
            }
        }
    };
    match string(&a["do"]) {
        "rename_song" => same(after, &["name"]),
        "add_track" | "set_strip" => same(
            by(&after["tracks"], "id", &result["track"]),
            &["name", "colour", "volume_db", "pan"],
        ),
        "set_marker" | "add_marker" => {
            same(by(&after["markers"], "id", &result["marker"]), &["name"])
        }
        "set_section" | "add_section" => {
            same(by(&after["sections"], "id", &result["section"]), &["name"])
        }
        "set_chord" => {
            let row = by(&after["chords"], "id", &result["chord"]);
            same(row, &["symbol"]);
        }
        "set_key" => {
            let mut rows = list(&after["keys"]).iter();
            assert!(rows.any(|row| row[0] == result["at"] && row[1] == result["key"]));
        }
        "add_group" | "set_group" => same(
            by(&after["groups"], "group", &result["group"]),
            &["name", "colour"],
        ),
        "set_region" => {
            let row = regions(after).find(|r| r["id"] == a["regions"]).unwrap();
            same(row, &["name", "colour"]);
            same(
                &row["details"],
                &[
                    "gain_db",
                    "fade_in_ms",
                    "fade_out_ms",
                    "transpose",
                    "fine_tune",
                ],
            );
        }
        "transpose" | "change_notes" => {
            let events = |view: &Value| {
                regions(view).find(|r| r["id"] == a["regions"]).unwrap()["events"].clone()
            };
            let old = events(before);
            let new = events(after);
            assert_eq!(list(&old).len(), list(&new).len());
            for (x, y) in list(&old).iter().zip(list(&new)) {
                if let Some(v) = a.get("velocity") {
                    assert_eq!(&y[3], v)
                }
                if let Some(n) = a["semitones"].as_i64() {
                    let key =
                        |e: &Value| i64::from(Pitch::Name(string(&e[2]).into()).read().unwrap());
                    assert_eq!(key(y), key(x) + n);
                }
            }
        }
        "add_send" | "set_send" => same(
            tracks(after)
                .iter()
                .flat_map(|t| list(&t["sends"]))
                .find(|s| s["id"] == result["send"])
                .unwrap(),
            &["level_db", "tap", "to"],
        ),
        "set_output" => assert_eq!(by(&after["tracks"], "id", &a["track"])["output"], a["to"]),
        "set_track_inputs" => same(
            &by(&after["tracks"], "id", &a["tracks"][0])["input"],
            &["first", "stereo"],
        ),
        "arm_tracks" => assert_eq!(
            by(&after["tracks"], "id", &a["tracks"][0])["armed"],
            a["on"]
        ),
        "monitor_tracks" => assert_eq!(
            by(&after["tracks"], "id", &a["tracks"][0])["monitoring"],
            a["on"]
        ),
        "set_zone" => {
            let zone = tracks(after)
                .iter()
                .flat_map(slots)
                .flat_map(|s| list(&s["zones"]))
                .find(|z| z["id"] == a["zone"])
                .unwrap();
            same(zone, &["pan", "gain_db"]);
            assert_eq!(
                Pitch::Name(string(&zone["root"]).into()).read().unwrap(),
                a["root"].as_u64().unwrap() as u8
            );
        }
        "add_round_robin" => {
            let mut zones = tracks(after)
                .iter()
                .flat_map(slots)
                .flat_map(|s| list(&s["zones"]));
            let turn = zones.find(|z| z["id"] == result["zone"]).unwrap();
            assert_eq!(turn["round_robin_of"], a["zone"]);
        }
        "set_pitch" => {
            let c = regions(after).find(|c| c["id"] == a["region"]).unwrap();
            same(&c["pitches"][0], &["gain_db", "shift_cents"]);
        }
        "write_automation" => {
            let first = tracks(after)
                .iter()
                .flat_map(|t| list(&t["points"]))
                .rfind(|p| {
                    p["target"] == a["target"] && tick(&p["at"], bars) == tick(&a["from"], bars)
                })
                .unwrap_or_else(|| panic!("missing automation for {a}"));
            let expected = if let Some(v) = a["hold"].as_bool() {
                f64::from(v)
            } else if a["line"][0].is_string() {
                // A choice of a knob, as in "Low Cut".
                assert_eq!(first["text"], a["line"][0], "{a}");
                return;
            } else {
                a["line"][0]
                    .as_f64()
                    .or_else(|| a["points"][0][1].as_f64())
                    .unwrap()
            };
            assert_eq!(first["value"], expected, "{a}");
        }
        "set_effect" => {
            let slot = tracks(after)
                .iter()
                .flat_map(slots)
                .find(|s| s["id"] == a["slot"])
                .unwrap();
            for (key, value) in a["knobs"].as_object().unwrap() {
                let knob = by(&slot["knobs"], "name", &json!(key));
                assert_eq!(knob["fixed"].as_f64(), value.as_f64(), "{a}");
            }
        }
        "set_pad" => {
            let pad = string(&a["pad"]);
            let sounds = &by(&after["tracks"], "name", &json!("Beat"))["pad_sounds"];
            let told = &result["knobs"][format!("{pad} Sound")]["text"];
            assert_eq!(&sounds[pad.to_lowercase()], told, "{a}");
        }
        _ => {}
    }
}

// New objects get fresh numbers on replay. Check that references still
// agree everywhere, including the report, without renumbering existing IDs.
fn compare_replay(a: &Value, b: &Value, ids: &mut BTreeMap<String, String>) {
    if a == b {
        return;
    }
    match (a, b) {
        (Value::Array(x), Value::Array(y)) => {
            assert_eq!(x.len(), y.len());
            for (l, r) in x.iter().zip(y) {
                compare_replay(l, r, ids)
            }
        }
        (Value::Object(x), Value::Object(y)) => {
            assert_eq!(x.len(), y.len());
            // Multi-strip replies also use IDs as keys. Establish their
            // correspondence from the ordered lists before comparing maps.
            for key in ["sends", "tracks"] {
                if let Some(Value::Array(old)) = x.get(key)
                    && old.iter().all(Value::is_string)
                {
                    compare_replay(&x[key], &y[key], ids);
                }
            }
            for (k, v) in x {
                let key = ids.get(k).unwrap_or(k);
                let replay = y
                    .get(key)
                    .unwrap_or_else(|| panic!("Missing {key} in {b}, replay of {a}"));
                compare_replay(v, replay, ids)
            }
        }
        // Deleted comps keep their letters, like short IDs (project-model/src/project/takes.rs).
        (Value::String(x), Value::String(y)) if x == "Comp A" && y == "Comp B" => {}
        (Value::String(x), Value::String(y))
            if x.starts_with(['t', 's', 'g', 'b', 'r', 'a', 'm', 'z', 'h'])
                && x[1..].parse::<usize>().is_ok()
                && x.get(..1) == y.get(..1)
                && y[1..].parse::<usize>().is_ok() =>
        {
            assert_eq!(ids.entry(x.clone()).or_insert_with(|| y.clone()), y);
        }
        _ => panic!("replay changed {a} to {b}"),
    }
}

#[derive(Default)]
struct Counts {
    ok: BTreeMap<String, usize>,
    failed: usize,
    requests: usize,
}

impl Counts {
    /// One action that nothing refuses.
    fn send(&mut self, desk: &mut ActionRunner, rig: &mut Rig, action: Value) -> Value {
        let name = string(&action["do"]).to_owned();
        let request = Request {
            label: name.clone(),
            actions: vec![action],
            id: None,
        };
        let answer = perform(desk, rig, &request).unwrap();
        self.requests += 1;
        *self.ok.entry(name).or_default() += 1;
        answer
    }
}

fn perform(d: &mut ActionRunner, s: &mut Session, req: &Request) -> Result<Value, Problem> {
    match d.perform(s, &Pointing::default(), req)? {
        Outcome::Done(v) => Ok(v),
        Outcome::NotYet(reason) => panic!("unexpected wait: {reason}"),
    }
}

fn plan(s: &mut Session) {
    let changes = s.tick();
    // Two who edit at the same moment are told what has become of it.
    let is_shared = s.project().people().count() > 1;
    let mut notices = changes.notices.iter();
    let is_expected = notices.all(|notice| is_shared && notice.text.starts_with("For Band: "));
    assert!(is_expected, "{:?}", changes.notices);
    assert!(
        s.project() == &Project::of(s.editor().document()),
        "incremental project differs from rebuild"
    );
}

struct Player {
    desk: ActionRunner,
    view: Value,
    counts: Counts,
}

impl Player {
    fn new(s: &mut Session) -> Self {
        let mut desk = ActionRunner::new("Band");
        let view = inspect(&mut desk, s);
        Self {
            desk,
            view,
            counts: Counts::default(),
        }
    }

    fn send(&mut self, s: &mut Session, actions: Value) -> Option<u64> {
        let request = Request {
            label: "Edit".into(),
            actions: actions.as_array().unwrap().clone(),
            id: None,
        };
        if std::env::var_os("MOSS_TRACE").is_some() {
            eprintln!("{actions}");
        }
        self.counts.requests += 1;
        let before = s.project().clone();
        let history = s.history();
        let result = perform(&mut self.desk, s, &request);
        let mut answer = match result {
            Err(e) => {
                assert_eq!(s.project(), &before, "failed {actions}");
                assert_eq!(s.history(), history);
                let (prefix, reason) = e.text.split_once(": ").unwrap();
                let index: usize = prefix.strip_prefix("action ").unwrap().parse().unwrap();
                if request.actions.len() > 1 {
                    assert_eq!(index, request.actions.len(), "{actions}: {e}");
                }
                let (action, reason) = reason.split_once(": ").unwrap();
                assert_eq!(request.actions[index - 1]["do"], action);
                assert!(
                    reason.split_whitespace().count() >= 2 && reason.contains(char::is_alphabetic),
                    "{actions}: {e}"
                );
                if std::env::var_os("MOSS_TRACE").is_some() {
                    eprintln!("refused: {e}");
                }
                self.counts.failed += 1;
                plan(s);
                self.view = inspect(&mut self.desk, s);
                return None;
            }
            Ok(answer) => answer,
        };
        assert!(answer["job"].is_null() && answer["pending_step"].is_null());
        let mut step = answer["step"].as_u64();
        let after;
        if let Some(number) = step {
            let next = s.history();
            assert_eq!(next.len(), history.len() + 1);
            assert!(next.iter().any(|h| {
                h.author.person == s.editor().me()
                    && h.author
                        .agent
                        .as_ref()
                        .is_some_and(|agent| agent.task == number)
            }));
            plan(s);
            let first = inspect(&mut self.desk, s);
            let edited = s.project().clone();
            let undo = self
                .desk
                .undo(s, number)
                .unwrap_or_else(|e| panic!("undo {actions}: {e}"));
            restored(&before, s.project(), &request);
            let redo = self
                .desk
                .undo(s, undo["step"].as_u64().unwrap())
                .unwrap_or_else(|e| panic!("redo {actions}: {e}"));
            assert!(s.project() == &edited, "redo {actions}");
            self.desk
                .undo(s, redo["step"].as_u64().unwrap())
                .unwrap_or_else(|e| panic!("undo redo {actions}: {e}"));
            restored(&before, s.project(), &request);
            assert!(
                s.project() == &Project::of(s.editor().document()),
                "undo differs from rebuild"
            );
            // What it was told after the edit is not what the request meant.
            inspect(&mut self.desk, s);
            let again = perform(&mut self.desk, s, &request).unwrap();
            step = Some(again["step"].as_u64().expect("replay lost step"));
            let mut ids = BTreeMap::new();
            for row in tracks(&self.view)
                .iter()
                .chain(regions(&self.view))
                .chain(tracks(&self.view).iter().flat_map(slots))
                .chain(tracks(&self.view).iter().flat_map(|t| list(&t["sends"])))
                .chain(list(&self.view["markers"]))
                .chain(list(&self.view["chords"]))
                .chain(list(&self.view["sections"]))
            {
                let id = string(&row["id"]);
                ids.insert(id.to_owned(), id.to_owned());
            }
            compare_replay(&answer["done"], &again["done"], &mut ids);
            answer = again;
            plan(s);
            let second = inspect(&mut self.desk, s);
            compare_replay(&first, &second, &mut ids);
            let mapped = ids.values().collect::<std::collections::BTreeSet<_>>();
            assert_eq!(mapped.len(), ids.len());
            after = second;
        } else {
            assert_eq!(s.project(), &before);
            assert_eq!(s.history(), history);
            plan(s);
            after = inspect(&mut self.desk, s);
        }
        if let Some(step) = step {
            let changed = read(&mut self.desk, s, &json!({"kind":"history","step":step}), 0);
            assert!(
                changed
                    .as_object()
                    .unwrap()
                    .values()
                    .any(|v| !list(v).is_empty())
            );
        }
        assert_eq!(list(&answer["done"]).len(), request.actions.len());
        for (a, r) in request.actions.iter().zip(list(&answer["done"])) {
            assert_eq!(a["do"], r["do"]);
            *self.counts.ok.entry(string(&a["do"]).into()).or_default() += 1;
            if request.actions.len() == 1
                || matches!(string(&a["do"]), "add_track" | "add_section" | "add_marker")
            {
                check_values(s.project().bars(), &self.view, &after, a, r)
            }
        }
        self.view = after;
        step
    }
}

// Shuffle independent edits, preserving only prerequisites such as creating
// a send before moving it. Resolve the targets again after each gesture.
fn order(r: &mut Random) -> Vec<&'static str> {
    let mut chains = vec![
        vec![
            "set_strip",
            "set_output",
            "add_group",
            "set_group",
            "remove_group",
        ],
        vec!["add_send", "set_send", "send_curve", "remove_send"],
        vec![
            "duplicate_track",
            "move_tracks",
            "create_track_stack",
            "convert_folder_stack",
            "flatten_track_stack",
            "group_into_bus",
            "delete_track",
        ],
        vec!["set_track_inputs", "monitor_tracks", "arm_tracks"],
        vec!["add_output_bus", "remove_output_bus"],
        vec![
            "add_effect",
            "set_effect",
            "move_effect",
            "effect_curve",
            "replace_effect",
            "remove_effect",
        ],
        vec![
            "set_midi_chord",
            "set_midi_pattern",
            "midi_curve",
            "apply_midi_effects",
        ],
        vec![
            "instrument_curve",
            "volume",
            "pan",
            "mute",
            "thin_automation",
            "delete_automation",
        ],
        vec![
            "add_region",
            "copy_regions",
            "set_region",
            "make_independent",
            "duplicate_part",
            "delete_regions",
        ],
        vec![
            "add_notes",
            "change_notes",
            "split_notes",
            "nudge_notes",
            "transpose",
            "legato",
            "remove_overlaps",
            "join_notes",
            "change_speed",
            "delete_notes",
        ],
        vec![
            "write_controller",
            "delete_controller",
            "trim_region",
            "move_regions",
            "split_regions",
            "join_regions",
            "stretch_midi",
        ],
        vec!["add_marker", "set_marker", "delete_marker"],
        vec![
            "add_section",
            "set_section",
            "split_section",
            "move_sections",
            "copy_sections",
            "clear_sections",
            "remove_sections",
        ],
        vec!["set_signature", "write_tempo", "set_tempo", "rename_song"],
        vec![
            "write_chords",
            "set_key",
            "set_chord",
            "transpose_key",
            "copy_chords",
            "delete_chords",
            "add_chord",
            "remove_key",
        ],
        vec!["wrong", "ambiguous", "wrong", "wrong"],
    ];
    let mut timing = vec!["quantize", "align", "swing", "apply_groove", "humanize"];
    r.shuffle(&mut timing);
    chains.push(timing);
    let mut order = vec![];
    while !chains.is_empty() {
        let i = r.next(chains.len());
        order.push(chains[i].remove(0));
        if chains[i].is_empty() {
            chains.swap_remove(i);
        }
    }
    // It touches only the Drums. As the last one it leaves the numbers of all others as they were.
    order.push("set_pad");
    order
}

fn named<'a>(v: &'a Value, name: &str) -> &'a Value {
    by(&v["tracks"], "name", &json!(name))
}

fn phrase(track: &Value, at: &str, r: &mut Random) -> Value {
    let length = r.pick(&["1/8T", "1/16", "1/4.", "1.5 bars"]);
    json!({"do":"add_region","track":track,"at":at,"length":"1 bar","relative":true,
        "notes":[["1","1/8T",["C3","Eb3"],1+r.next(127)],["1.1.2.31",length,"G3",127],["1.1.3","1/16",55,1]]})
}

fn setup(r: &mut Random) -> Value {
    json!([
        {"do":"add_track","kind":"instrument","name":"Keys","as":"keys","instrument":"Synth"},
        {"do":"add_track","kind":"instrument","name":"Bass","as":"bass"},
        {"do":"add_track","kind":"audio","name":"Mic"},
        {"do":"add_track","kind":"bus","name":"Room"},
        {"do":"add_track","kind":"instrument","name":"Beat","instrument":"Drums"},
        {"do":"add_effect","track":"keys","effect":"Chord"},
        {"do":"add_effect","track":"keys","effect":"Arpeggiator"},
        {"do":"add_effect","track":"bass","effect":"Gain"},
        {"do":"add_effect","track":"Room","effect":"EQ"},
        phrase(&json!("keys"),"1",r), phrase(&json!("bass"),"1.1.1.20",r),
        phrase(&json!("keys"),"2",r),
        {"do":"add_section","name":"A","length":"2 bars"},
        {"do":"add_section","name":"B","length":"3 bars"}
    ])
}

fn automate(target: Value, lo: Value, hi: Value) -> Value {
    json!({"do":"write_automation","target":target,"from":"1","to":"2","line":[lo,hi]})
}

fn generate(op: &str, v: &Value, r: &mut Random, p: &Project) -> Value {
    let bars = p.bars();
    let keys = named(v, "Keys");
    let bass = named(v, "Bass");
    let mic = &named(v, "Mic")["id"];
    let bus = &named(v, "Room")["id"];
    let t = &r.pick(&[keys, bass])["id"];
    let db = r.next(38) as i32 - 32;
    let pan = r.next(201) as i32 - 100;
    let colour = format!("#{:06X}", r.next(1 << 24));
    let name = r.pick(&["η", "Bridge", "🎵", "Take 2"]);
    let grid = r.pick(&["1/16", "1/8T", "1/4.", "1/32T"]);
    let length = r.pick(&["1/16", "1/8T", "1/4.", "30 ms", "400 ms"]);
    let at = r.pick(&["1.2", "1.1.3.21", "2", "3.2", "4.1.2", "5"]);
    let clips: Vec<_> = regions(v)
        .filter(|c| c["notes"].as_u64().unwrap_or(0) > 0)
        .collect();
    let clip = if clips.is_empty() {
        &Value::Null
    } else {
        r.pick(&clips)
    };
    let section = r.pick(list(&v["sections"]));
    let a = &section["id"];
    let group = &v["groups"][0]["group"];
    let send = &bass["sends"][0]["id"];
    let chord = &keys["midi_effects"][0]["id"];
    let arp = &keys["midi_effects"][1]["id"];
    let effect = slots(bass)
        .find(|s| s["name"] == "Compressor")
        .unwrap_or(&Value::Null);
    let target = json!({"track":t,"control":op});
    let action = match op {
        "set_strip" => json!({"do":op,"track":mic,"pan":pan,"volume_db":db,"colour":colour}),
        "rename" => json!({"do":"set_strip","track":mic,"name":name}),
        "set_output" => json!({"do":op,"track":t,"to":bus}),
        "set_track_inputs" => json!({"do":op,"tracks":[mic],"first":1+r.next(3),"stereo":true}),
        "monitor_tracks" | "arm_tracks" => json!({"do":op,"tracks":[mic],"on":true}),
        "duplicate_track" => json!({"do":op,"track":t,"content":r.next(2)==1,"name":"Copy"}),
        "delete_track" => json!({"do":op,"track":named(v,"Copy")["id"]}),
        "move_tracks" => json!({"do":op,"tracks":[named(v,"Copy")["id"]],"before":t,"stack":null}),
        "create_track_stack" => {
            json!({"do":op,"tracks":[mic,named(v,"Copy")["id"]],"name":"Layers","kind":"folder","colour":colour})
        }
        "flatten_track_stack" | "convert_folder_stack" => {
            json!({"do":op,"track":named(v,"Layers")["id"]})
        }
        "group_into_bus" => json!({"do":op,"tracks":[mic,named(v,"Copy")["id"]],"name":name}),
        "add_output_bus" | "remove_output_bus" => json!({"do":op,"track":keys["id"],"all":true}),
        "add_send" => json!({"do":op,"track":bass["id"],"to":bus,"level_db":db}),
        "set_send" => json!({"do":op,"send":send,"level_db":db,"tap":"pre_fader"}),
        "remove_send" => json!({"do":op,"send":send}),
        "add_group" => {
            json!({"do":op,"name":name,"tracks":[keys["id"],bass["id"]],"settings":{"pan":true,"send_1":true}})
        }
        "set_group" => json!({"do":op,"group":group,"name":name,"colour":colour,"tracks":[mic,t]}),
        "remove_group" => json!({"do":op,"group":group}),
        "add_effect" => json!({"do":op,"track":bass["id"],"effect":"Compressor"}),
        "add_eq_band" => {
            let eq = by(&named(v, "Room")["plug_ins"], "name", &json!("EQ"));
            let kind = r.pick(&["Bell", "Notch", "Low Cut", "High Shelf"]);
            let hertz = 50 + r.next(9000);
            json!({"do":op,"slot":eq["id"],"knobs":{"Type":kind,"Frequency":hertz}})
        }
        "set_effect" => {
            json!({"do":op,"slot":effect["id"],"knobs":{"Threshold":-1-r.next(44) as i32}})
        }
        "move_effect" => json!({"do":op,"slot":effect["id"],"position":1}),
        "replace_effect" => json!({"do":op,"slot":effect["id"],"effect":"Gate"}),
        "remove_effect" => {
            json!({"do":op,"slot":by(&bass["plug_ins"],"name",&json!("Gate"))["id"]})
        }
        "set_pad" => {
            let slot = &named(v, "Beat")["plug_ins"][0]["id"];
            let [pad, from] = [(); 2].map(|()| r.pick(&moss_project_session::PADS).1);
            let kit = r
                .pick(&moss_project_session::Instrument::Drums.presets())
                .to_owned();
            json!({"do":op,"slot":slot,"pad":pad,"from":from,"kit":kit})
        }
        "set_midi_chord" => json!({"do":op,"slot":chord,"key":"C3","notes":["C3",62+r.next(6),72]}),
        "set_midi_pattern" => {
            let steps = r.pick(&["x.xx", "xC-.LH", "x--x..x.", "C.......C......."]);
            json!({"do":op,"slot":arp,"steps":steps,"velocity":[100,40+r.next(80)],"hits":[1,1+r.next(4)]})
        }
        "apply_midi_effects" => json!({"do":op,"regions":{"track":keys["id"]}}),
        "volume" => automate(target, json!(db), json!(-10)),
        "pan" => {
            json!({"do":"write_automation","target":target,"from":"1","to":"3","points":[["1",pan],["1.1.2",0],["2",50]]})
        }
        "mute" => {
            json!({"do":"write_automation","target":target,"from":"1.1.2","to":"2","hold":true})
        }
        "send_curve" => automate(json!({"send":send}), json!(db), json!(-6)),
        "effect_curve" | "midi_curve" | "instrument_curve" => {
            let slot = match op {
                "effect_curve" => effect,
                "midi_curve" => &keys["midi_effects"][0],
                _ => &keys["plug_ins"][0],
            };
            let knobs = list(&slot["knobs"]);
            assert!(!knobs.is_empty(), "{op}: {slot}");
            let knob = r.pick(knobs);
            let ends = knob["choices"].as_array().map_or_else(
                || [knob["range"][0].clone(), knob["range"][1].clone()],
                |items| [0, items.len() - 1].map(|i| items[i].clone()),
            );
            let [first, last] = ends;
            automate(json!({"slot":slot["id"],"knob":knob["name"]}), first, last)
        }
        "thin_automation" | "delete_automation" => {
            let points: Vec<_> = tracks(v).iter().flat_map(|t| list(&t["points"])).collect();
            let mut q = json!({"do":op,"target":r.pick(&points)["target"]});
            if op == "thin_automation" {
                q["tolerance"] = json!(1 + r.next(10))
            }
            q
        }
        "rename_song" => json!({"do":op,"name":name}),
        "set_tempo" => json!({"do":op,"at":at,"bpm":20+r.next(381)}),
        "write_tempo" => {
            json!({"do":op,"changes":[{"at":"1","bpm":60+r.next(60),"bend":pan as f64/100.},{"at":"4","bpm":130+r.next(50)}]})
        }
        "set_signature" => {
            json!({"do":op,"at":at,"signature":r.pick(&["5/4","7/8","9/16","11/32"])})
        }
        "set_key" => json!({"do":op,"at":"1","key":r.pick(&["Am","Bb","F#m","C"])}),
        // Whatever holds there now, if sections have moved since.
        "transpose_key" => {
            let at = if v["keys"][0][0] == "1" { at } else { "1" };
            let tick = Position(at.into()).read(bars);
            let has_key = tick.is_ok_and(|tick| p.keys().chosen_at(tick).is_some());
            json!({"do":"set_key","at":at,"key":r.pick(&["Dm","Eb","E"]),"transpose_chords":has_key})
        }
        "remove_key" => match list(&v["keys"]).iter().find(|row| row[0] != "1") {
            Some(row) => json!({"do":"edit_change","kind":"key","at":row[0],"delete":true}),
            None => json!({"do":"set_key","at":at,"key":"G"}),
        },
        "write_chords" => {
            json!({"do":op,"from":"1","to":"5","chords":[["1","Am7"],["2.3",r.pick(&["D7/F#","Ebmaj9"])],["3","N.C."],["4","Gsus4","2 beats"]]})
        }
        "set_chord" | "delete_chords" if list(&v["chords"]).is_empty() => {
            json!({"do":"add_chord","at":at,"chord":"Bdim"})
        }
        "set_chord" => {
            let id = &r.pick(list(&v["chords"]))["id"];
            json!({"do":op,"chord":id,"symbol":r.pick(&["Cmaj7","Bbm6","F#7#9"]),"at":at,"length":length})
        }
        "delete_chords" => match r.next(2) {
            0 => json!({"do":op,"chords":[r.pick(list(&v["chords"]))["id"]]}),
            _ => json!({"do":op,"from":"1.3","to":"3"}),
        },
        "copy_chords" => json!({"do":op,"from":"1","to":"2","at":at,"times":1+r.next(3)}),
        "add_chord" => json!({"do":op,"at":at,"chord":"E7b9"}),
        "add_marker" => json!({"do":op,"name":name,"at":at}),
        "set_marker" => json!({"do":op,"marker":v["markers"][0]["id"],"name":name,"at":at}),
        "delete_marker" => json!({"do":op,"marker":v["markers"][0]["id"]}),
        "add_section" => json!({"do":op,"name":name,"length":"1.5 bars"}),
        "set_section" => json!({"do":op,"section":a,"name":name,"length":"1 bar"}),
        "split_section" => {
            let t = tick(&section["at"], bars);
            let n = Length(string(&section["length"]).into())
                .read(t, p)
                .unwrap();
            json!({"do":op,"section":a,"at":musical_input::position(t+n/2,bars)})
        }
        "move_sections" => {
            json!({"do":op,"sections":[v["sections"][1]["id"]],"before":v["sections"][0]["id"]})
        }
        "copy_sections" | "remove_sections" | "clear_sections" => json!({"do":op,"sections":[a]}),
        "wrong" => {
            return json!([{"do":"add_track","kind":"instrument","name":name,"as":"x"},
            json!({"do":"add_region","track":"x","at":"1","length":"1 bar","notes":[["1","1 tick",60,90]]}), r.pick(&[
                json!({"do":"set_strip","track":"x","pan":101}),
                json!({"do":"add_region","track":"x","at":"0","length":"1/0"}),
                json!({"do":"change_notes","regions":"all","velocity":0}),
                json!({"do":"quantize","regions":"all","grid":"30 ms"}),
                json!({"do":"add_track","kind":"bus","name":"Room","as":"x"})])]);
        }
        "ambiguous" => {
            return json!([{"do":"add_track","kind":"audio","name":"Bass"},{"do":"set_strip","track":"Bass","pan":0}]);
        }
        "add_region" => phrase(t, at, r),
        _ if clips.is_empty() => phrase(t, "1", r),
        "set_region" => {
            json!({"do":op,"regions":clip["id"],"name":name,"colour":colour,"gain_db":-4,"loop_until":r.pick(&["next","off","8"])})
        }
        _ => region_action(op, v, clip, r, bars, at, [grid, length]),
    };
    json!([action])
}

fn region_action(
    op: &str,
    v: &Value,
    clip: &Value,
    r: &mut Random,
    bars: &Bars,
    at: &str,
    [grid, length]: [&str; 2],
) -> Value {
    let keys = named(v, "Keys");
    let id = &clip["id"];
    let start = &clip["at"];
    let end = &clip["details"]["end"];
    let between =
        |a: &Value, b: &Value| musical_input::position((tick(a, bars) + tick(b, bars)) / 2, bars);
    let other = &keys["regions"][0]["id"];
    let overlap = r.pick(&["layer", "trim", "crossfade"]);
    match op {
        "add_notes" => {
            json!({"do":op,"region":id,"notes":[[start,length,r.next(128),1+r.next(127)]]})
        }
        "change_notes" => json!({"do":op,"regions":id,"velocity":1+r.next(127),"length":length}),
        "nudge_notes" => {
            json!({"do":"change_notes","regions":id,"by":r.pick(&["1/64","30 ms","-30 ms","-1 tick"])})
        }
        // Aliases and the halves of a split are edited once with their original.
        "split_notes" => {
            let regions = [id.clone(), json!({"track":clip["details"]["track"]})];
            let regions = r.pick(&regions);
            match r.next(2) {
                0 => json!({"do":op,"regions":regions,"parts":2+r.next(3)}),
                _ => json!({"do":op,"regions":regions,"at":[between(start,end),at]}),
            }
        }
        "join_notes" | "remove_overlaps" => {
            json!({"do":op,"regions":r.pick(&[id.clone(), json!("all")])})
        }
        "stretch_midi" => json!({"do":op,"regions":id,"ratio":r.pick(&[0.5,1.25])}),
        "delete_notes" => {
            json!({"do":op,"regions":id,"choose":{"numbers":[1+r.next(list(&clip["events"]).len())]}})
        }
        "transpose" => json!({"do":op,"regions":id,"semitones":r.next(25) as i32-12}),
        "legato" => json!({"do":op,"regions":id}),
        "change_speed" => json!({"do":op,"regions":id,"speed":r.pick(&["double","double","half"])}),
        "write_controller" => {
            json!({"do":op,"region":id,"controller":"pedal","from":start,"to":end,"points":[[start,1]]})
        }
        "delete_controller" => {
            let c = regions(v).find(|c| c["controllers"] != 0).unwrap_or(clip);
            json!({"do":op,"region":c["id"],"controller":"pedal","from":c["at"],"to":c["details"]["end"]})
        }
        "move_regions" => {
            json!({"do":op,"regions":id,"overlap":overlap,"by":r.pick(&["-1 bar","1/8T","1.5 bars","-1 tick","-30 ms","400 ms"])})
        }
        "copy_regions" => {
            json!({"do":op,"regions":id,"alias":true,"times":2,"to":at,"every":length,"overlap":overlap})
        }
        "make_independent" | "delete_regions" => json!({"do":op,"regions":id}),
        "duplicate_part" => {
            json!({"do":op,"tracks":[clip["details"]["track"]],"from":start,"to":end,"at":at})
        }
        "split_regions" => json!({"do":op,"regions":id,"at":[between(start,end)]}),
        "join_regions" => json!({"do":op,"regions":{"track":clip["details"]["track"]}}),
        "trim_region" => json!({"do":op,"region":id,"to":between(start,end)}),
        "quantize" => {
            json!({"do":op,"regions":"all","grid":grid,"strength":r.next(101),"swing":30+r.next(40)})
        }
        "swing" => {
            json!({"do":op,"regions":{"from":"1","to":"5"},"grid":grid,"amount":30+r.next(41)})
        }
        "align" => json!({"do":op,"regions":id,"to":other,"within":length}),
        "apply_groove" => json!({"do":op,"regions":"all","from":{"track":keys["id"]},"grid":grid}),
        "humanize" => {
            json!({"do":op,"regions":"all","timing_ms":r.next(50),"velocity":r.next(60),"seed":r.0})
        }
        _ => panic!("unknown {op}"),
    }
}

impl Counts {
    fn add(&mut self, c: Self) {
        for (k, n) in c.ok {
            *self.ok.entry(k).or_default() += n
        }
        self.failed += c.failed;
        self.requests += c.requests;
    }
}

fn round(seed: u64) -> Counts {
    if std::env::var_os("MOSS_TRACE").is_some() {
        eprintln!("seed {seed}");
    }
    let mut r = Random(seed);
    let rig = Rig::without_project("Band");
    let mut s = session(1, &rig);
    let _input = s.use_offline_input(4);
    let mut p = Player::new(&mut s);
    p.send(&mut s, setup(&mut r)).unwrap();
    // Give a built-in instrument two extra pairs without loading a plug-in.
    let slot = s
        .project()
        .strips_in_order()
        .iter()
        .find_map(|t| s.project().instrument(t.id))
        .unwrap()
        .id;
    s.edit(|e| e.set_output_names(slot, &["Main".into(), "Pair 2".into(), "Pair 3".into()]))
        .unwrap();
    p.view = inspect(&mut p.desk, &mut s);
    for op in order(&mut r) {
        let actions = generate(op, &p.view, &mut r, s.project());
        let failed = p.counts.failed;
        p.send(&mut s, actions);
        if matches!(op, "wrong" | "ambiguous") {
            assert_eq!(p.counts.failed, failed + 1)
        }
    }
    let mic = &named(&p.view, "Mic")["id"];
    p.send(
        &mut s,
        json!([{"do":"solo_tracks","tracks":[mic],"on":true}]),
    );
    for op in ["add_eq_band", "rename"] {
        let action = generate(op, &p.view, &mut r, s.project());
        p.send(&mut s, action);
    }
    p.counts
}

// These requests need a running plug-in. The parameter snapshots arrive on later ticks.
fn plugin_requests(seed: u64, counts: &mut Counts) {
    use moss_project_session::LiveEvent;

    let mut r = Random(seed);
    let mut rig = Rig::new("Band");
    let (track, slot) = rig.add_instrument("Keys");
    rig.edit(|e| e.hand_over_slot(slot, PersonId::from_raw(123)))
        .unwrap();
    let mut desk = ActionRunner::new("Band");
    desk.look(&rig, &Pointing::default());
    counts.send(
        &mut desk,
        &mut rig,
        json!({"do":"take_over","slots":["s1"]}),
    );
    assert_eq!(rig.editor().slot_locked_by(slot), None);
    rig.until("first settings", |s| {
        s.plugin_parameters(slot).is_some() && s.project().slot(slot).unwrap().state.is_some()
    });
    rig.select_track(Some(track));
    rig.play_from(0);
    rig.play_for(5 * support::TICK);
    let key = 48 + (seed % 24) as u8;
    rig.play_live(LiveEvent::NoteOn { key, velocity: 90 });
    rig.play_for(10 * support::TICK);
    rig.play_live(LiveEvent::NoteOff { key });
    let capture = counts.send(&mut desk, &mut rig, json!({"do":"capture_midi"}));
    rig.stop();
    let step = capture["step"].as_u64().unwrap();
    desk.undo(&mut rig, step).unwrap();
    let before = rig.project().slot(slot).unwrap().state;
    let plugin = rig.plugin();
    let first = rig.plugin_parameters(slot).unwrap()[0].clone();
    let second = moss_project_session::ParameterInfo {
        id: 8,
        title: "Second".into(),
        ..first.clone()
    };
    plugin.catalog.replace(Some(vec![first, second]));
    plugin.revision.set(plugin.revision.get() + 1);
    rig.until("two knobs", |s| {
        s.plugin_parameters(slot)
            .is_some_and(|list| list.len() == 2)
    });
    plugin.slow.set(r.next(2) == 1);
    let [a, b] = [(); 2].map(|_| (1 + r.next(255)) as u8);
    let values = json!({"7": a as f64 / 255., "Second": b as f64 / 255.});
    let answer = counts.send(
        &mut desk,
        &mut rig,
        json!({"do":"set_parameter","slot":"s1","parameters":values}),
    );
    let step = answer["pending_step"].as_u64().unwrap();
    rig.until("both settings", |s| !s.parameter_edit_pending(slot, step));
    assert_eq!((plugin.knob(), plugin.other()), (a, b));
    desk.undo(&mut rig, step).unwrap();
    assert_eq!(rig.project().slot(slot).unwrap().state, before);
}

/// What only a Wave Synth has.
fn wave_synth_requests(seed: u64, counts: &mut Counts) {
    use moss_project_session::instrument_presets::Sound;
    use moss_project_session::wave_synth::{self, Part, SOURCES, TARGETS, pair};

    let mut r = Random(seed);
    let mut rig = Rig::new("Band");
    let mut desk = ActionRunner::new("Band");
    let add = json!({"do":"add_track","kind":"instrument","instrument":"Wave Synth","name":"Lead"});
    let slot = counts.send(&mut desk, &mut rig, add)["done"][0]["slot"].clone();
    let id = {
        let lead = rig.project().strips_in_order();
        let lead = lead.iter().find_map(|t| rig.project().instrument(t.id));
        lead.unwrap().id
    };
    let sound = |rig: &Rig| Sound::of(rig.project(), rig.project().slot(id).unwrap());
    let is_undone = |desk: &mut ActionRunner, rig: &mut Rig, answer: &Value, before: &Sound| {
        let changed = sound(rig);
        desk.undo(rig, answer["step"].as_u64().unwrap()).unwrap();
        *before == sound(rig) && changed != *before
    };

    let to = (r.next(SOURCES.len()), r.next(TARGETS.len()));
    let knob = Instrument::WaveSynth.parameter(pair(to.0, to.1, Part::Amount));
    let (source, target) = knob.unwrap().name.split_once(" to ").unwrap();
    let amount = 1 + r.next(100) as i32;
    let before = sound(&rig);
    let action = json!({"do":"modulate","slot":slot,"source":source,"target":target,
        "amount":amount,"both":r.next(2) == 1});
    let answer = counts.send(&mut desk, &mut rig, action);
    let all = wave_synth::modulations(rig.project(), id);
    let is_it = |it: &&wave_synth::Modulation| (it.source, it.target) == to;
    assert_eq!(all.iter().find(is_it).unwrap().amount, amount as f64);
    assert!(is_undone(&mut desk, &mut rig, &answer, &before));

    let count = 1 + r.next(16);
    let points: Vec<_> = (0..count)
        .map(|n| json!({"time":n * 6,"level":r.next(101),"curve":r.next(201) as i32 - 100}))
        .collect();
    let lfo = r.next(4);
    let action = json!({"do":"draw_lfo","slot":slot,"lfo":lfo + 1,"points":points});
    let answer = counts.send(&mut desk, &mut rig, action);
    let drawn = wave_synth::lfo_points(rig.project(), id, lfo).len();
    assert_eq!(drawn, count);
    assert!(is_undone(&mut desk, &mut rig, &answer, &before));

    // All but the last place, so it is another one.
    let place = 1 + r.next(6);
    let action = json!({"do":"move_effect_inside","slot":slot,"effect":"Reverb","position":place});
    let answer = counts.send(&mut desk, &mut rig, action);
    assert_eq!(answer["done"][0]["effects"][place - 1], "Reverb");
    assert!(is_undone(&mut desk, &mut rig, &answer, &before));

    let save = json!({"do":"save_preset","slot":slot,"name":"Mine","category":"Pad"});
    counts.send(&mut desk, &mut rig, save);
    let star = json!({"do":"edit_preset","device":"Wave Synth","preset":"Mine","starred":true});
    counts.send(&mut desk, &mut rig, star);
    let mine = rig
        .instrument_presets()
        .named(FactoryDevice::Instrument(Instrument::WaveSynth), "Mine")
        .unwrap();
    assert!(mine.is_starred && mine.category() == "Pad");
}

#[test]
fn random_requests() {
    let n = seeds();
    assert!(n > 0);
    let mut counts = Counts::default();
    for seed in seed_range(n) {
        counts.add(round(seed));
    }
    for seed in seed_range(n) {
        counts.add(recordings(seed));
        plugin_requests(seed, &mut counts);
        wave_synth_requests(seed, &mut counts);
    }
    println!("{} requests, {} refused", counts.requests, counts.failed);
    for action in all() {
        if matches!(
            action.name,
            "slice_region"
                | "find_loop"
                | "map_by_pitch"
                | "normalize_regions"
                | "import_audio"
                | "import_midi"
                | "bounce_in_place"
                | "freeze_track"
                | "unfreeze_track"
                | "export"
                | "measure"
                | "save_template"
                | "set_threshold_from_sound"
                | "match_loudness"
        ) {
            continue;
        }
        let total = counts.ok.get(action.name).copied().unwrap_or_default();
        println!("{:24} {total}", action.name);
        let minimum = if n >= 5 { 3 } else { 0 };
        assert!(total >= minimum, "too few successes for {}", action.name);
    }
}

// Interleave each author's FIFO stream into a single server log. Each member
// may be behind by a different number of changes, including during undo.
#[derive(Default)]
struct Server(Vec<moss_project_model::Change>);

impl Server {
    fn accept(&mut self, sessions: &mut [Session; 2], r: &mut Random, drain: bool) {
        loop {
            let i = r.next(2);
            let Some((i, change)) = [i, 1 - i].into_iter().find_map(|i| {
                sessions[i]
                    .editor()
                    .unsent()
                    .next()
                    .cloned()
                    .map(|c| (i, c))
            }) else {
                break;
            };
            self.0.push(change.clone());
            sessions[i]
                .edit_with_hits(|e, _| e.acknowledged(change.id, self.0.len() as u64))
                .unwrap();
            if !drain && r.next(3) == 0 {
                break;
            }
        }
    }

    fn deliver(&self, s: &mut Session, p: &mut Player, n: usize) {
        let first = s.editor().seen() as usize;
        let batch = self
            .0
            .iter()
            .enumerate()
            .skip(first)
            .take(n)
            .map(|(i, c)| ((i + 1) as u64, c.clone()));
        s.edit_with_hits(|e, _| e.receive(batch)).unwrap();
        plan(s);
        p.view = inspect(&mut p.desk, s);
    }

    fn sync(&mut self, s: &mut [Session; 2], p: &mut [Player; 2], r: &mut Random) {
        // What somebody receives can make their Moss take an edit back, or make it again.
        for round in 0.. {
            assert!(round < 10, "they answer each other for ever");
            self.accept(s, r, true);
            for i in 0..2 {
                self.deliver(&mut s[i], &mut p[i], usize::MAX);
            }
            if s.iter().all(|s| s.editor().unsent().next().is_none()) {
                break;
            }
        }
        for s in &*s {
            assert_eq!(s.editor().seen(), self.0.len() as u64);
        }
        assert_eq!(s[0].editor().document(), s[1].editor().document());
        assert_eq!(s[0].project(), s[1].project());
    }
}

#[test]
fn the_author_hears_once_about_a_hidden_region() {
    let rig = Rig::without_project("Undo track");
    for seed in 1..=4 {
        let mut r = Random(seed);
        let mut s = [session(1, &rig), session(2, &rig)];
        let mut p = [Player::new(&mut s[0]), Player::new(&mut s[1])];
        let mut server = Server::default();
        let request = |action| Request {
            label: "Write".into(),
            actions: vec![action],
            id: None,
        };
        let track = request(json!({"do":"add_track","kind":"instrument","name":"Lead"}));
        let made = perform(&mut p[0].desk, &mut s[0], &track).unwrap();
        server.sync(&mut s, &mut p, &mut r);
        let undo = p[0]
            .desk
            .undo(&mut s[0], made["step"].as_u64().unwrap())
            .unwrap();
        let add = request(
            json!({"do":"add_region","track":"Lead","at":"1","length":"1 bar","name":"Solo","notes":[["1","1 beat",60,90]]}),
        );
        let solo = perform(&mut p[1].desk, &mut s[1], &add).unwrap();
        server.sync(&mut s, &mut p, &mut r);
        let news = p[1].desk.others(&mut s[1]).unwrap();
        assert_eq!(news["yours"][0]["step"], solo["step"], "{news}");
        assert_eq!(news["yours"][0]["outcome"], "not_in_the_song");
        assert!(p[1].desk.others(&mut s[1]).is_none());
        p[0].desk
            .undo(&mut s[0], undo["step"].as_u64().unwrap())
            .unwrap();
        server.sync(&mut s, &mut p, &mut r);
        for person in &s {
            let c = person.project().clips().next().unwrap();
            assert_eq!(person.project().notes(c.source)[0].key, 60);
        }
    }
}

#[test]
fn partners() {
    let rig = Rig::without_project("Partners");
    let mut undone = 0;
    for seed in seed_range(seeds()) {
        if std::env::var_os("MOSS_TRACE").is_some() {
            eprintln!("seed {seed}");
        }
        let mut r = Random(seed);
        let mut s = [session(1, &rig), session(2, &rig)];
        let mut p = [Player::new(&mut s[0]), Player::new(&mut s[1])];
        let mut server = Server::default();
        p[0].send(&mut s[0], setup(&mut r)).unwrap();
        server.sync(&mut s, &mut p, &mut r);
        let ops = [
            "add_region",
            "add_notes",
            "transpose",
            "copy_regions",
            "set_region",
            "set_signature",
            "set_tempo",
            "set_strip",
            "set_output",
            "write_tempo",
            "add_marker",
            "move_regions",
            "add_section",
            "add_group",
            "quantize",
            "humanize",
            "swing",
            "delete_notes",
            "nudge_notes",
            "split_notes",
            "join_notes",
            "remove_overlaps",
            "split_regions",
            "stretch_midi",
            "pan",
            "wrong",
        ];
        let mut made = [vec![], vec![]];
        for j in 0..30 {
            let i = if j < 2 { j } else { r.next(2) };
            if j < 20 {
                let op = *r.pick(&ops);
                let actions = generate(op, &p[i].view, &mut r, s[i].project());
                made[i].extend(p[i].send(&mut s[i], actions));
            } else if !made[i].is_empty() {
                // Both take back what the other may be working on.
                let step = *r.pick(&made[i]);
                undone += usize::from(p[i].desk.undo(&mut s[i], step).is_ok());
                plan(&mut s[i]);
            }
            if r.next(3) != 0 {
                server.accept(&mut s, &mut r, false)
            }
            if r.next(2) == 0 {
                let other = r.next(2);
                server.deliver(&mut s[other], &mut p[other], 1 + r.next(7));
            }
        }
        // Independent last steps can be undone even if earlier edits conflict.
        let steps = [0, 1].map(|i| {
            p[i].send(
                &mut s[i],
                json!([{"do":"add_marker","name":"End","at":format!("{}",8+r.next(8))}]),
            )
            .unwrap()
        });
        server.sync(&mut s, &mut p, &mut r);
        let n = s[0].project().markers().len();
        for i in 0..2 {
            p[i].desk.undo(&mut s[i], steps[i]).unwrap();
            plan(&mut s[i]);
        }
        server.sync(&mut s, &mut p, &mut r);
        assert_eq!(s[0].project().markers().len() + 2, n);
    }
    assert!(seeds() < 5 || undone as u64 >= seeds(), "{undone}");
}

fn seed_range(n: u64) -> std::ops::Range<u64> {
    let first = std::env::var("MOSS_SEEDS_FROM").map_or(1, |s| s.parse().unwrap());
    first..first + n
}

fn seeds() -> u64 {
    std::env::var("MOSS_SEEDS").map_or(5, |s| s.parse().unwrap())
}

fn example(actions: Value) -> (ActionRunner, Session, Rig) {
    let rig = Rig::without_project("Example");
    let mut s = session(1, &rig);
    let mut d = ActionRunner::new("Band");
    let request = Request {
        label: "Example".into(),
        actions: actions.as_array().unwrap().clone(),
        id: None,
    };
    perform(&mut d, &mut s, &request).unwrap();
    (d, s, rig)
}

#[test]
fn rounding_across_a_signature_preserves_the_note_duration() {
    let (mut d, s, _rig) = example(json!([
        {"do":"set_signature","at":"2","signature":"3/4"},
        {"do":"add_track","kind":"instrument","name":"K"},
        {"do":"add_region","track":"K","at":"1.4.4.240","length":"3 bars","notes":[["2","2/1",60,80]]},
        {"do":"change_speed","regions":"r1","speed":"double"}
    ]));
    let row = &d.read_region(&s, "r1", 0).unwrap()["events"][0];
    let c = s.project().clips().next().unwrap();
    let n = s.project().notes(c.source)[0];
    span(
        &row[0],
        &row[1],
        c.to_timeline(n.start),
        n.length,
        s.project(),
    );
}

#[test]
fn automation_positions_can_be_reused() {
    let (mut d, mut s, _rig) = example(json!([
        {"do":"write_automation","target":{"track":"Stereo Out","control":"pan"},"from":"1","to":"2","line":[0,50]}
    ]));
    let page = read(
        &mut d,
        &mut s,
        &json!({"kind":"automation","track":"Stereo Out"}),
        0,
    );
    let points: Vec<_> = list(&page["items"])
        .iter()
        .map(|p| json!([p["at"], p["value"]]))
        .collect();
    let request = Request {
        label: "Reuse curve".into(),
        actions: vec![
            json!({"do":"write_automation","target":page["items"][0]["target"],"from":"1","to":"3","points":points}),
        ],
        id: None,
    };
    perform(&mut d, &mut s, &request).unwrap_or_else(|e| panic!("{page}: {e}"));
}

// A synthetic fixture, like requests.rs. The only import is setup. No generated
// request needs a path, an analysis retry or a running plug-in.
fn audio_fixture() -> Rig {
    let mut s = Rig::new("Audio");
    let path = s.folder().join("Melody.wav");
    let samples = (0..96000)
        .map(|i| {
            let t = (i % 48000) as f64 / 48000.;
            let phase = std::f64::consts::TAU * t * if i < 48000 { 282. } else { 220. };
            let env = ((t - 0.1).min(0.9 - t) * 80.).clamp(0., 1.);
            (env * (0.3 * phase.sin() + 0.15 * (2. * phase).sin())) as f32
        })
        .collect::<Vec<_>>();
    moss_media_files::write_wav(
        &path,
        &samples,
        48000.,
        1,
        moss_project_session::Format::Float32,
    )
    .unwrap();
    s.import_audio(&path, None, 0).unwrap();
    s.until("melody", |s| {
        s.jobs().is_empty() && s.project().clips().len() == 1
    });
    let source = s.project().clips().next().unwrap().source;
    let file = s.project().recording(source).unwrap().file;
    s.pitches(file);
    s.until("pitch and hits", |s| {
        s.pitches_for(source).is_some() && s.analysis(file).is_some()
    });
    s.edit(|e| {
        let track = e.add_track(TrackKind::Audio, "Takes", None)?;
        let pass = |frame| moss_project_model::NewTake {
            start: 0,
            end: 2 * moss_project_model::TICKS_PER_QUARTER,
            frame,
        };
        e.record_takes(
            track,
            &moss_project_model::NewTakes {
                file,
                frames: 96000,
                bpm: Default::default(),
                takes: vec![pass(0.), pass(48000.)],
            },
            "Vocal",
        )
    })
    .unwrap();
    s
}

#[test]
fn fractional_recording_edges_can_be_sent_back_unchanged() {
    let mut r = Random(9937);
    let mut s = audio_fixture();
    let mut d = ActionRunner::new("Trim");
    let view = d.look(&s, &Pointing::default());
    let id = named(&view, "Melody")["regions"][0]["id"].clone();
    let request = |actions| Request {
        actions,
        id: None,
        label: "Edges".into(),
    };
    for _ in 0..12 {
        let at = format!("1.1.1.{}.0625", 1 + r.next(200));
        let edit = request(vec![
            json!({"do":"move_regions","regions":id,"to":at}),
            json!({"do":"set_region","regions":id,"follow_tempo":false,"stretch_percent":25.+r.next(3000) as f64/10.}),
            json!({"do":"write_tempo","changes":[{"at":"1","bpm":123.45,"bend":0.6},{"at":"1.2","bpm":91.23}]}),
        ]);
        let step = perform(&mut d, &mut s, &edit).unwrap()["step"]
            .as_u64()
            .unwrap();
        let row = read(&mut d, &mut s, &json!({"kind":"region","region":id}), 0);
        assert_eq!(row["at"], at);
        let end = &row["details"]["end"];
        let before = s.project().clone();
        let trim = request(vec![
            json!({"do":"trim_region","region":id,"from":at,"to":end}),
        ]);
        let answer = perform(&mut d, &mut s, &trim).unwrap();
        assert_eq!(&answer["done"][0]["to"], end);
        assert_eq!(&before, s.project());
        d.undo(&mut s, step).unwrap();
    }
}

fn recordings(seed: u64) -> Counts {
    let mut r = Random(seed);
    let mut s = audio_fixture();
    let mut p = Player::new(&mut s);
    let melody = named(&p.view, "Melody");
    let track = melody["id"].clone();
    let region = melody["regions"][0]["id"].clone();
    let take = named(&p.view, "Takes")["regions"][0]["id"].clone();
    p.send(
        &mut s,
        json!([
            {"do":"add_track","kind":"instrument","instrument":"Sampler","name":"Sampler"},
            {"do":"set_strip","track":track,"flex":"pitch"},
            {"do":"duplicate_track","track":track,"content":true,"name":"Far"},
            {"do":"add_group","name":"Mics","tracks":[track,"Far"],"settings":{"quantize_locked":true}}
        ]),
    )
    .unwrap();
    p.send(
        &mut s,
        json!([
            {"do":"add_track","kind":"instrument","name":"Hands"},
            {"do":"add_region","track":"Hands","at":"1","length":"2 bars",
             "notes":[["1","2 beats",[60,64],90],["1.2","1 beat",60,70]]}
        ]),
    );
    let keys = named(&p.view, "Hands")["regions"][0]["id"].clone();
    for action in [
        json!({"do":"change_notes","regions":keys,"by":r.pick(&["1 beat","1/8"])}),
        json!({"do":"remove_overlaps","regions":keys}),
        json!({"do":"split_notes","regions":keys,"parts":2+r.next(5)}),
        json!({"do":"join_notes","regions":keys}),
        json!({"do":"stretch_midi","regions":keys,"ratio":r.pick(&[0.5,1.25,2.0])}),
        json!({"do":"set_tempo","at":"8","bpm":90+r.next(60)}),
        json!({"do":"edit_change","kind":"tempo","at":"8","to":r.pick(&["7","9"])}),
        json!({"do":"edit_take","region":take,"take":1+r.next(2),"name":"Guide"}),
        json!({"do":"flex_marker","region":region,"frame":24000+r.next(1000)}),
        json!({"do":"flex_marker","region":region,"hit":1+r.next(3),"by":r.pick(&["-60 ticks","1/64","-30 ms"])}),
        json!({"do":"quantize","regions":region,"grid":"1/8","strength":r.next(101)}),
        json!({"do":"swing","regions":"all","grid":"1/8","amount":55+r.next(10)}),
        // The lock has switched both to Slicing.
        json!({"do":"set_strip","track":track,"flex":"pitch"}),
        json!({"do":"set_signature","at":"9","signature":"3/4"}),
        json!({"do":"edit_change","kind":"signature","at":"9","to":r.pick(&["7","12"])}),
        json!({"do":"move_regions","regions":keys,"by":"1 bar","overlap":"trim"}),
        json!({"do":"copy_regions","regions":region,"to":"5","times":2}),
        json!({"do":"pack_takes","regions":{"track":track,"from":"5"}}),
        json!({"do":"unpack_takes","regions":{"track":track,"from":"5"},"new_tracks":r.next(2)==0}),
    ] {
        p.send(&mut s, json!([action]));
        in_phase(&s);
    }
    let sampler = named(&p.view, "Sampler")["plug_ins"][0]["id"].clone();
    p.send(
        &mut s,
        json!([{"do":"add_zone","slot":sampler,"region":region}]),
    )
    .unwrap();
    let zone = named(&p.view, "Sampler")["plug_ins"][0]["zones"][0]["id"].clone();
    p.send(
        &mut s,
        json!([{"do":"slice_zone","zone":zone,"by":"equal","count":2+r.next(6)}]),
    )
    .unwrap();
    let zone = named(&p.view, "Sampler")["plug_ins"][0]["zones"][0]["id"].clone();
    let mut edits = vec![
        json!({"do":"set_zone","zone":zone,"root":40+r.next(36),"gain_db":-4,"pan":-25}),
        json!({"do":"map_zones","slot":sampler,"first":30+r.next(20)}),
        json!({"do":"add_round_robin","zone":zone,"region":region}),
        json!({"do":"choose_take","region":take,"take":1+r.next(2)}),
        json!({"do":"set_region","regions":region,"gain_db":-3,"fade_in_ms":r.next(60),"fade_out_ms":r.next(70),
            "transpose":r.next(49) as i32-24,"fine_tune":r.next(201) as i32-100}),
        json!({"do":"correct_pitch","region":region,"scale":"A minor","strength":r.next(101)}),
        json!({"do":"set_pitch","region":region,"numbers":[1],"shift_cents":r.next(100),"gain_db":-1}),
        json!({"do":"move_pitch_notes","region":region,"numbers":[1],"by":r.pick(&["1 tick","-1 tick"])}),
    ];
    r.shuffle(&mut edits);
    edits.extend([
        json!({"do":"comp","region":take,"parts":[["1","1.2",1],["1.2","1.3",2]]}),
        json!({"do":"flatten_takes","regions":take}),
        json!({"do":"remove_zone","zone":zone}),
        json!({"do":"split_pitch_note","region":region,"number":1,"at":"1.2"}),
        json!({"do":"join_pitch_notes","region":region,"numbers":[1,2]}),
        json!({"do":"notes_from_audio","region":region}),
        json!({"do":"reset_pitch","region":region}),
        json!({"do":"reset_flex","regions":region}),
        json!({"do":"slice_at_hits","regions":region}),
    ]);
    for a in edits {
        p.send(&mut s, json!([a]));
        in_phase(&s);
    }
    let audio = pages(&mut p.desk, &mut s, json!({"kind":"audio"}));
    let file = &audio["items"][0]["recording"];
    p.send(
        &mut s,
        json!([{"do":"add_audio","recording":file,"track":track,"at":"1"}]),
    )
    .unwrap();
    p.counts
}

// Whatever moved the hits of one microphone has moved those of the other.
fn in_phase(s: &Session) {
    let p = s.project();
    for c in p.clips() {
        for other in s.editor().quantize_partners(c.id).unwrap_or_default() {
            let other = p.clip(other).unwrap();
            assert_eq!(p.flex(c.source), p.flex(other.source));
        }
    }
}

#[test]
fn fractional_pan_survives_read() {
    let (mut d, mut s, _rig) = example(json!([
        {"do":"set_strip","track":"Stereo Out","pan":76.25}
    ]));
    let strip = read(
        &mut d,
        &mut s,
        &json!({"kind":"strip","track":"Stereo Out"}),
        0,
    );
    assert_eq!(strip["pan"], 76.25);
}

#[test]
fn past_the_first_page() {
    let rig = Rig::without_project("Pages");
    let mut s = session(1, &rig);
    let mut player = Player::new(&mut s);
    let notes: Vec<_> = (1..=501)
        .map(|i| {
            json!([
                format!("1.1.{}.{}", 1 + (i - 1) / 240, 1 + (i - 1) % 240),
                "1 tick",
                60,
                1 + i % 127
            ])
        })
        .collect();
    let mut actions = vec![
        json!({"do":"add_track","name":"Kit","kind":"instrument","instrument":"Drums","as":"kit"}),
        json!({"do":"add_region","track":"kit","at":"1","length":"1 bar","notes":notes}),
    ];
    for i in 1..=101 {
        actions.push(json!({"do":"add_marker","at":i.to_string(),"name":"Entry"}));
    }
    player.send(&mut s, Value::Array(actions)).unwrap();
    assert_eq!(list(&player.view["markers"]).len(), 101);
    assert_eq!(
        list(&named(&player.view, "Kit")["regions"][0]["events"]).len(),
        501
    );
}
