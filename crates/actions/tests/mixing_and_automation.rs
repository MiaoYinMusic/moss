//! Verify mixer routing and automation edits.

#[path = "../../project-session/tests/support.rs"]
mod support;
use moss_actions::{ActionRunner, Outcome, Pointing, Problem, Request, find};
use moss_effects::{Effect, Kind, Parameter};
use moss_project_model::{Automated, NewMidiTake, NewNote, TICKS_PER_QUARTER as BEAT, TrackId};
use moss_project_session::Instrument;
use serde_json::{Value, json};
use support::Rig;

fn run(d: &mut ActionRunner, s: &mut Rig, actions: Value) -> Result<Value, Problem> {
    let request: Request =
        serde_json::from_value(json!({"label":"Mix","actions":actions})).unwrap();
    for () in support::attempts() {
        match d.perform(s, &Pointing::default(), &request)? {
            Outcome::Done(result) => return Ok(result),
            Outcome::NotYet(_) => s.tick(),
        };
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    panic!("analysis stalled")
}
fn read(d: &mut ActionRunner, s: &mut Rig, q: Value) -> Value {
    d.read(s, &Pointing::default(), q).unwrap()
}
fn refused(d: &mut ActionRunner, s: &mut Rig, actions: Value) -> String {
    let before = s.editor().document().clone();
    let why = run(d, s, actions).unwrap_err();
    assert_eq!(s.editor().document(), &before);
    why.text
}
fn setup() -> (ActionRunner, Rig) {
    (ActionRunner::new("Band"), Rig::new("Anna"))
}

#[test]
fn deleting_before_a_mute_does_not_move_it() {
    let (mut d, mut s) = setup();
    let t = json!({"track":"Stereo Out","control":"mute"});
    let r = run(
        &mut d,
        &mut s,
        json!([
            {"do":"write_automation","target":t,"from":"2","to":"3","hold":true},
            {"do":"delete_automation","target":t,"from":"1","to":"2"}
        ]),
    )
    .unwrap();
    let c = s.project().curve(Automated::Mute(TrackId::OUTPUT)).unwrap();
    assert_eq!(c.at(0.), 0.);
    assert_eq!(c.at((4 * BEAT) as f64), 1.);
    assert_eq!(r["done"][1]["deleted"], 0);
}
#[test]
fn range_delete_preserves_both_slopes() {
    let (mut d, mut s) = setup();
    let t = json!({"track":"Stereo Out","control":"pan"});
    run(&mut d,&mut s,json!([{"do":"write_automation","target":t,"from":"1","to":"6","points":[["1",0],["3",100],["5",0]]}])).unwrap();
    let of = Automated::Pan(TrackId::OUTPUT);
    let before = s.project().curve(of).unwrap().clone();
    let r = run(
        &mut d,
        &mut s,
        json!([{"do":"delete_automation","target":t,"from":"2","to":"4"}]),
    )
    .unwrap();
    let after = s.project().curve(of).unwrap();
    for beat in [0, 2, 3, 12, 13, 15, 16] {
        let at = (beat * BEAT) as f64;
        assert!((after.at(at) - before.at(at)).abs() < 1e-8);
    }
    assert!(after.at((8 * BEAT) as f64) < 0.6);
    assert_eq!(r["done"][0]["deleted"], 1);
}
#[test]
fn a_fade_can_stay_down() {
    let (mut d, mut s) = setup();
    let t = json!({"track":"Stereo Out","control":"volume"});
    run(&mut d,&mut s,json!([
        {"do":"write_automation","target":t,"from":"1","to":"3","hold":-6},
        {"do":"write_automation","target":t,"from":"2","to":"3","line":[-6,-96],"keep_last":true}
    ])).unwrap();
    let c = s
        .project()
        .curve(Automated::Volume(TrackId::OUTPUT))
        .unwrap();
    assert_eq!(c.at(0.), -6.);
    assert_eq!(c.at((12 * BEAT) as f64), -96.);
}
#[test]
fn two_values_at_a_position_are_a_jump() {
    let (mut d, mut s) = setup();
    let t = json!({"track":"Stereo Out","control":"pan"});
    for end in ["3", "2"] {
        run(&mut d,&mut s,json!([{"do":"write_automation","target":t,"from":"1","to":end,"points":[["1",50],["2",50],["2",0]]}])).unwrap();
        let c = s.project().curve(Automated::Pan(TrackId::OUTPUT)).unwrap();
        assert_eq!(c.at((3 * BEAT) as f64), 0.5);
        assert_eq!(c.at((4 * BEAT) as f64), 0.);
    }
}
fn keys() -> (ActionRunner, Rig) {
    let (mut d, mut s) = setup();
    let (_, slot) = s.add_instrument("Keys");
    s.until("fake parameters", |s| s.plugin_parameters(slot).is_some());
    d.look(&s, &Pointing::default());
    (d, s)
}
#[test]
fn a_single_pass_cannot_overwrite_another() {
    let (mut d, mut s) = keys();
    run(
        &mut d,
        &mut s,
        json!([
            {"do":"add_region","track":"Keys","at":"1","length":"1 bar"},
            {"do":"set_region","regions":"r1","loop_until":"3"}
        ]),
    )
    .unwrap();
    let why = refused(
        &mut d,
        &mut s,
        json!([{"do":"write_automation","target":{"slot":"s1","parameter":7},"from":"2.2","to":"2.3","hold":1}]),
    );
    assert!(why.contains("r1") && why.contains("copy_regions"), "{why}");
}
#[test]
fn locked_portion_names_its_owner() {
    use moss_project_model::{ClipTarget, Person, PersonId};
    let (mut d, mut s) = keys();
    run(
        &mut d,
        &mut s,
        json!([
            {"do":"add_region","track":"Keys","at":"1","length":"1 bar"},
            {"do":"add_region","track":"Keys","at":"2","length":"1 bar"}
        ]),
    )
    .unwrap();
    let (other, inst) = s.add_instrument("Other");
    s.edit(|e| {
        let c = e.project().clips().min_by_key(|c| c.start).unwrap();
        let t = c.track;
        let id = c.id;
        let lane = Automated::Parameter(e.project().instrument(t).unwrap().id, 7);
        e.add_points(lane, &[(BEAT, 1.), (5 * BEAT, 0.)])?;
        e.copy_clips(
            &[ClipTarget {
                clip: id,
                track: other,
                start: 0,
            }],
            true,
        )?;
        let ben = Person {
            id: PersonId::from_raw(123),
            name: "Ben".into(),
            colour: None,
        };
        e.introduce(&ben)?;
        e.hand_over_slot(inst, ben.id)
    })
    .unwrap();
    let r = run(
        &mut d,
        &mut s,
        json!([{"do":"delete_automation","target":{"slot":"s1","parameter":7}}]),
    )
    .unwrap();
    let result = &r["done"][0];
    assert_eq!(result["deleted"], 1, "{r}");
    assert_eq!(result["left_out"][0]["region"], "r1", "{r}");
    assert_eq!(result["left_out"][0]["owner"], "Ben");
}
#[test]
fn moving_into_a_full_rack_is_atomic() {
    let (mut d, mut s) = setup();
    let mut a = vec![
        json!({"do":"add_track","kind":"audio","name":"A"}),
        json!({"do":"add_track","kind":"audio","name":"B"}),
        json!({"do":"add_effect","track":"A","effect":"Gain"}),
    ];
    a.extend((0..8).map(|_| json!({"do":"add_effect","track":"B","effect":"Limiter"})));
    run(&mut d, &mut s, json!(a)).unwrap();
    let why = refused(
        &mut d,
        &mut s,
        json!([{"do":"move_effect","slot":"s1","track":"B","position":1}]),
    );
    assert!(why.contains("s1") && why.contains("t2"), "{why}");
    run(
        &mut d,
        &mut s,
        json!([{"do":"move_effect","slot":"s2","position":8}]),
    )
    .unwrap();
}
#[test]
fn midi_effects_keep_muted_and_audible_music_apart() {
    let (mut d, mut s) = setup();
    run(&mut d,&mut s,json!([
        {"do":"add_track","kind":"instrument","name":"K"},
        {"do":"add_effect","track":"K","effect":"Transposer","knobs":{"Transpose":12}},
        {"do":"add_region","track":"K","at":"1","length":"1 bar","notes":[["1","1 beat","C3",90]]},
        {"do":"add_region","track":"K","at":"1","length":"2 bars","notes":[["1","1 beat","D3",80]]},
        {"do":"set_region","regions":"r2","mute":true},
        {"do":"apply_midi_effects","regions":"all"}
    ])).unwrap();
    for (region, key) in [("r1", "C4"), ("r2", "D4")] {
        let r = read(&mut d, &mut s, json!({"kind":"region","region":region}));
        assert_eq!(r["events"][0][2], key, "{r}");
    }
}

#[test]
fn knob_values_report_the_setting_and_the_curve() {
    let (mut d, mut s) = setup();
    let r=run(&mut d,&mut s,json!([
        {"do":"add_effect","track":"Stereo Out","effect":"Gain","knobs":{"gain":"-3 dB"}},
        {"do":"write_automation","target":{"slot":"s1","knob":"Gain"},"from":"1","to":"2","hold":-12},
        {"do":"set_effect","slot":"s1","knobs":{"Gain":6}}
    ])).unwrap();
    assert_eq!(r["done"][0]["knobs"]["s1"]["Gain"]["fixed"], -3.);
    let k = &r["done"][2]["knobs"]["s1"]["Gain"];
    assert_eq!(k["fixed"], 6.);
    assert!((k["heard"].as_f64().unwrap() + 12.).abs() < 1e-6);
}
#[test]
fn numeric_choices_use_labels_for_edits_and_automation() {
    let (mut d, mut s) = setup();
    run(
        &mut d,
        &mut s,
        json!([
            {"do":"add_track","kind":"instrument","name":"Keys","instrument":"Synth"}
        ]),
    )
    .unwrap();
    let set = |name: &str, v: Value| json!({"do":"set_effect","slot":"s1","knobs":{name:v}});
    let write = |name: &str, v: Value| json!({"do":"write_automation","target":{"slot":"s1","knob":name},"from":"1","to":"2","hold":v});
    for (name, input, label) in [
        ("Octave B", "-1", "−1"),
        ("Octave B", "−1", "−1"),
        ("Octave B", "1", "+1"),
        ("Octave B", "+1", "+1"),
        ("Unison", "+1", "1"),
        ("Unison", "1", "1"),
    ] {
        let r = run(&mut d, &mut s, json!([set(name, json!(input))])).unwrap();
        assert_eq!(r["done"][0]["knobs"]["s1"][name]["text"], label);
    }
    for (name, invalid, example) in [("Octave B", "3", "+1"), ("Unison", "0", "1")] {
        refused(&mut d, &mut s, json!([set(name, json!(invalid))]));
        for action in [set(name, json!(1)), write(name, json!(1))] {
            let why = refused(&mut d, &mut s, json!([action]));
            assert!(
                why.contains(&format!("give the choice as text, such as \"{example}\"")),
                "{why}"
            );
        }
    }
    let r = run(&mut d, &mut s, json!([write("Octave B", json!("-1"))])).unwrap();
    let back = &r["done"][0]["returns_to"]["value"];
    assert_eq!(back, "+1");
    let points = read(&mut d, &mut s, json!({"kind":"automation","track":"Keys"}));
    let first = &points["items"][0]["value"];
    assert_eq!(first, "−1");
    run(
        &mut d,
        &mut s,
        json!([
            write("Octave B", back.clone()),
            write("Octave B", first.clone())
        ]),
    )
    .unwrap();
}
#[test]
fn each_knob_has_one_spelling_per_request() {
    let (mut d, mut s) = setup();
    let why = refused(
        &mut d,
        &mut s,
        json!([{"do":"add_effect","track":"Stereo Out","effect":"Gain","knobs":{"gain":-12,"Gain":4}}]),
    );
    assert!(why.contains("gain") && why.contains("Gain"), "{why}");
}
#[test]
fn knob_errors_identify_the_mistake() {
    let (mut d, mut s) = setup();
    run(&mut d,&mut s,json!([{"do":"add_track","kind":"instrument","name":"Keys"},{"do":"add_effect","track":"Keys","effect":"Transposer"}])).unwrap();
    for (name, value, detail) in [
        ("Transpose", json!(1.5), "whole semitones"),
        ("Transpos", json!(1), "Transpose"),
        ("Transpose", json!(30), "24"),
    ] {
        let why = refused(
            &mut d,
            &mut s,
            json!([{"do":"set_effect","slot":"s1","knobs":{(name):value}}]),
        );
        assert!(
            why.contains("s1")
                && why.contains(name)
                && why.contains(detail)
                && !why.contains("Scale"),
            "{why}"
        );
    }
}
#[test]
fn setting_several_slots_returns_every_value() {
    let (mut d, mut s) = setup();
    let r = run(
        &mut d,
        &mut s,
        json!([
            {"do":"add_track","kind":"audio","name":"V"},
            {"do":"add_effect","tracks":["V","Stereo Out"],"effect":"Gain","as":"pair"},
            {"do":"set_effect","slots":["pair","s2"],"knobs":{"Gain":-3}}
        ]),
    )
    .unwrap();
    let a = &r["done"][2];
    assert_eq!(a["slot"], "s1");
    for id in ["s1", "s2"] {
        assert_eq!(a["knobs"][id]["Gain"]["fixed"], -3.);
    }
    refused(
        &mut d,
        &mut s,
        json!([{"do":"set_effect","slots":["s1","s1"],"bypass":true}]),
    );
}
#[test]
fn solo_is_local_and_follows_only_the_requested_groups() {
    let (mut d, mut s) = setup();
    run(
        &mut d,
        &mut s,
        json!([
            {"do":"add_track","kind":"audio","name":"A"},
            {"do":"add_track","kind":"audio","name":"B"},
            {"do":"add_group","name":"Band","tracks":["A","B"],"settings":{"solo":true}}
        ]),
    )
    .unwrap();
    let before = s.history().len();
    s.set_groups_active(false);
    let r = run(
        &mut d,
        &mut s,
        json!([{"do":"solo_tracks","tracks":["A"],"on":true}]),
    )
    .unwrap();
    assert_eq!(r["done"][0]["moved_with"][0]["track"], "t2");
    assert!(!s.groups_active());
    assert!(r["step"].is_null());
    let ids: Vec<_> = s.project().tracks_in_order().iter().map(|t| t.id).collect();
    s.select_strips(&ids);
    run(
        &mut d,
        &mut s,
        json!([{"do":"solo_tracks","tracks":["A"],"on":false,"alone":true}]),
    )
    .unwrap();
    assert!(!s.track_state(ids[0]).soloed && s.track_state(ids[1]).soloed);
    let clear = run(&mut d, &mut s, json!([{"do":"solo_tracks","on":false}])).unwrap();
    assert!(!s.track_state(ids[1]).soloed);
    assert_eq!(clear["done"][0]["tracks"][0]["track"], "t2");
    assert_eq!(s.history().len(), before);
    for action in [
        json!({"do":"solo_tracks","on":true}),
        json!({"do":"solo_tracks","on":true,"tracks":["A"],"take_along":true}),
    ] {
        refused(&mut d, &mut s, json!([action]));
    }
}
#[test]
fn bus_deletion_reports_the_enclosing_stack() {
    let (mut d, mut s) = setup();
    let r = run(
        &mut d,
        &mut s,
        json!([
            {"do":"add_track","kind":"audio","name":"V"},
            {"do":"create_track_stack","tracks":["V"],"kind":"summing","name":"Sum"},
            {"do":"group_into_bus","tracks":["V"],"name":"FX"},
            {"do":"delete_track","track":"FX"}
        ]),
    )
    .unwrap();
    assert_eq!(r["done"][3]["outputs"]["t1"], r["done"][1]["track"], "{r}");
}
#[test]
fn a_section_named_twice_closes_one_gap() {
    let (mut d, mut s) = setup();
    let r=run(&mut d,&mut s,json!([{"do":"add_section","name":"Verse","length":"1 bar"},{"do":"remove_sections","sections":["a1","Verse"]}])).unwrap();
    assert_eq!(r["done"][1]["removed"], 1);
}
#[test]
fn thinning_explains_percent() {
    let (mut d, mut s) = setup();
    let why = refused(
        &mut d,
        &mut s,
        json!([{"do":"thin_automation","target":{"track":"Stereo Out","control":"volume"},"tolerance":101}]),
    );
    assert!(why.contains("100") && why.contains("percent"), "{why}");
}
#[test]
fn ramp_resolution_is_in_the_description() {
    assert!(find("write_tempo")[0].about().contains("sixteenth"));
}
#[test]
fn aliases_describe_which_result_to_use() {
    for action in ["add_effect", "add_send", "duplicate_track"] {
        let schema = find(action)[0].schema();
        assert!(
            schema["properties"]["as"]["description"]
                .as_str()
                .is_some_and(|d| d.contains("first")),
            "{action}"
        );
    }
}
#[test]
fn pitch_numbers_start_at_one() {
    for name in [
        "split_pitch_note",
        "set_pitch",
        "move_pitch_notes",
        "correct_pitch",
        "reset_pitch",
        "join_pitch_notes",
        "notes_from_audio",
    ] {
        let schema = &find(name)[0].schema()["properties"];
        let number = if name == "split_pitch_note" {
            &schema["number"]
        } else {
            &schema["numbers"]["items"]
        };
        assert_eq!(number["minimum"].as_f64(), Some(1.), "{name} {schema}");
    }
}
fn melody() -> (ActionRunner, Rig) {
    let (mut d, mut s) = setup();
    let path = s.folder().join("Melody.wav");
    let samples: Vec<_> = (0..288000)
        .map(|i| {
            let t = i as f64 / 48000. - 4.;
            let envelope = ((t - 0.1).min(1.5 - t) * 80.).clamp(0., 1.);
            (0.4 * envelope * (std::f64::consts::TAU * t * 220.).sin()) as f32
        })
        .collect();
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
        s.project().clips().len() == 1 && s.jobs().is_empty()
    });
    d.look(&s, &Pointing::default());
    (d, s)
}
fn vocal() -> (ActionRunner, Rig) {
    let (mut d, mut s) = melody();
    run(
        &mut d,
        &mut s,
        json!([
            {"do":"set_signature","at":"3","signature":"3/4"},
            {"do":"set_strip","track":"Melody","flex":"pitch"},
            {"do":"set_pitch","region":"r1","numbers":[1],"gain_db":-1}
        ]),
    )
    .unwrap();
    (d, s)
}

#[test]
fn copied_halves_on_a_pitch_track_can_still_join() {
    let (mut d, mut s) = melody();
    let original = s.project().clips().next().unwrap().clone();
    run(
        &mut d,
        &mut s,
        json!([
            {"do":"set_strip","track":"Melody","flex":"pitch"},
            {"do":"split_regions","regions":"r1","at":["2"]},
            {"do":"copy_regions","regions":["r1","r2"],"to":"5"},
            {"do":"join_regions","regions":["r3","r4"]}
        ]),
    )
    .unwrap();
    let joined = s.project().clips().max_by_key(|c| c.start).unwrap();
    assert_eq!(joined.start, 16 * BEAT);
    assert_eq!(joined.length, original.length);
    assert_ne!(joined.source, original.source);
    assert_eq!(s.project().clips().len(), 3);
}

#[test]
fn a_bar_back_uses_the_preceding_meter() {
    let (mut d, mut s) = vocal();
    let q = json!({"kind":"pitches","region":"r1"});
    let before = read(&mut d, &mut s, q.clone());
    run(
        &mut d,
        &mut s,
        json!([{"do":"move_pitch_notes","region":"r1","numbers":[1],"by":"-1 bar"}]),
    )
    .unwrap();
    let after = read(&mut d, &mut s, q);
    let at = before["items"][0]["at"].as_str().unwrap();
    assert_eq!(
        after["items"][0]["at"],
        at.replacen('3', "2", 1),
        "{before} {after}"
    );
}
#[test]
fn reset_reports_when_the_other_half_keeps_a_split() {
    let (mut d, mut s) = vocal();
    let r = run(
        &mut d,
        &mut s,
        json!([
            {"do":"split_pitch_note","region":"r1","number":1,"at":"3.2"},
            {"do":"reset_pitch","region":"r1","numbers":[1]}
        ]),
    )
    .unwrap();
    assert_eq!(r["done"][1]["split_kept"], true);
    let r = run(
        &mut d,
        &mut s,
        json!([{"do":"reset_pitch","region":"r1","numbers":[1,2]}]),
    )
    .unwrap();
    assert_ne!(r["done"][0]["split_kept"], true);
}
fn sampler() -> (ActionRunner, Rig) {
    let (mut d, mut s) = melody();
    run(
        &mut d,
        &mut s,
        json!([
            {"do":"add_track","kind":"instrument","name":"Sampler","instrument":"Sampler"},
            {"do":"add_zone","slot":"s1","region":"r1"},
            {"do":"add_zone","slot":"s1","region":"r1"},
            {"do":"map_zones","slot":"s1","first":"C3"},
            {"do":"set_zone","zone":"z1","end_seconds":1},
            {"do":"set_zone","zone":"z2","start_seconds":1},
            {"do":"set_effect","slot":"s1","knobs":{"Mode":"Slice"}}
        ]),
    )
    .unwrap();
    (d, s)
}
#[test]
fn sampler_uses_the_mode_that_is_heard() {
    let (mut d, mut s) = sampler();
    run(&mut d,&mut s,json!([
        {"do":"write_automation","target":{"slot":"s1","knob":"Mode"},"from":"1","to":"2","hold":"Classic"},
        {"do":"set_zone","zone":"z1","end_seconds":0.75}
    ])).unwrap();
    let zones = read(&mut d, &mut s, json!({"kind":"zones","slot":"s1"}));
    assert_eq!(zones["items"][1]["start_seconds"], 1., "{zones}");
}
#[test]
fn sample_time_errors_use_the_file_length() {
    let (mut d, mut s) = sampler();
    for (field, v) in [
        ("start_seconds", json!(-1)),
        ("end_seconds", json!(7)),
        ("loop_seconds", json!([-1, 1])),
    ] {
        let why = refused(
            &mut d,
            &mut s,
            json!([{"do":"set_zone","zone":"z1",(field):v}]),
        );
        assert!(
            why.contains("z1") && why.contains(field) && why.contains("6"),
            "{why}"
        );
    }
}

#[test]
fn solo_affects_mix_measurement_but_not_track_measurement() {
    let (mut d, mut s) = setup();
    run(&mut d,&mut s,json!([
        {"do":"add_track","kind":"instrument","instrument":"Synth","name":"Loud"},
        {"do":"add_track","kind":"instrument","instrument":"Synth","name":"Soft"},
        {"do":"add_region","track":"Loud","at":"1","length":"1 bar","notes":[["1","2 beats","C3",100]]},
        {"do":"add_region","track":"Soft","at":"1","length":"1 bar","notes":[["1","2 beats","C3",100]]},
        {"do":"set_strip","track":"Soft","volume_db":-30}
    ])).unwrap();
    run(
        &mut d,
        &mut s,
        json!([{"do":"solo_tracks","tracks":["Soft"],"on":true}]),
    )
    .unwrap();
    let mut peak = |track: Option<&str>| {
        let r = run(
            &mut d,
            &mut s,
            json!([{"do":"measure","track":track,"from":"1","to":"1.3"}]),
        )
        .unwrap();
        let id = r["job"].as_u64().unwrap();
        for () in support::attempts() {
            s.tick();
            let answer = d.job(&mut s, id).unwrap();
            if answer["finished"] == true {
                return answer["result"]["peak_dbfs"]
                    .as_f64()
                    .unwrap_or_else(|| panic!("{answer}"));
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        panic!("measurement stalled");
    };
    let mix = peak(None);
    let loud = peak(Some("Loud"));
    assert!(loud - mix > 24., "mix {mix}, individual track {loud}");
}

#[test]
fn deleting_a_whole_ride_removes_its_last_value() {
    let (mut d, mut s) = setup();
    let target = json!({"track":"Stereo Out","control":"pan"});
    run(
        &mut d,
        &mut s,
        json!([
            {"do":"write_automation","target":target,"from":"2","to":"3","hold":100},
            {"do":"delete_automation","target":target,"from":"2","to":"3"}
        ]),
    )
    .unwrap();
    if let Some(c) = s.project().curve(Automated::Pan(TrackId::OUTPUT)) {
        for beat in 0..=12 {
            assert_eq!(c.at((beat * BEAT) as f64), 0.);
        }
    }
}

#[test]
fn region_parameters_can_jump_and_hold_until_a_later_point() {
    let (mut d, mut s) = keys();
    let t = json!({"slot":"s1","parameter":7});
    run(&mut d,&mut s,json!([
        {"do":"add_region","track":"Keys","at":"1","length":"5 bars"},
        {"do":"write_automation","target":t,"from":"1","to":"5","points":[["1",0],["4",0.25]]},
        {"do":"write_automation","target":t,"from":"1","to":"3","points":[["1",1],["2",1],["2",0.5]],"keep_last":true}
    ])).unwrap();
    let track = s.project().clips().next().unwrap().track;
    let of = Automated::Parameter(s.project().instrument(track).unwrap().id, 7);
    let c = s.project().curve(of).unwrap();
    for (beat, expected) in [(3, 1.), (4, 0.5), (9, 0.5), (12, 0.25)] {
        assert_eq!(c.at((beat * BEAT) as f64), expected);
    }
}

#[test]
fn a_bent_line_can_be_read_and_written_back() {
    let (mut d, mut s) = keys();
    run(
        &mut d,
        &mut s,
        json!([
            {"do":"add_region","track":"Keys","at":"1","length":"5 bars"},
            {"do":"add_track","kind":"audio","name":"Voice"},
            {"do":"add_effect","track":"Voice","effect":"Gain"}
        ]),
    )
    .unwrap();
    for (track, target, [a, b, c]) in [
        (
            "Stereo Out",
            json!({"track":"Stereo Out","control":"volume"}),
            [-60., 0., -6.],
        ),
        ("Voice", json!({"slot":"s2","knob":"Gain"}), [-12., 6., 1.3]),
        ("Keys", json!({"slot":"s1","parameter":7}), [0., 1., 0.3]),
    ] {
        let write = |target: &Value, points: Value| json!([{"do":"write_automation","target":target,"from":"1","to":"5","points":points}]);
        let points = json!([["1", a, 0.5], ["2", b, -1], ["3", a], ["4", c, 0]]);
        run(&mut d, &mut s, write(&target, points)).unwrap();
        let curve = |s: &Rig| {
            let project = s.project();
            let mut lanes = (project.strips_in_order().into_iter())
                .filter(|strip| strip.name == track)
                .flat_map(|strip| project.automated(strip.id));
            let curve = project.curve(lanes.next().unwrap()).unwrap();
            assert!(lanes.next().is_none());
            curve.points().to_vec()
        };
        let before = curve(&s);
        let bends: Vec<_> = before.iter().map(|p| p.2.get()).collect();
        assert!(bends.starts_with(&[0.5, -1., 0., 0.]), "{track}: {bends:?}");

        let answer = read(&mut d, &mut s, json!({"kind":"automation","track":track}));
        let items = answer["items"].as_array().unwrap();
        assert!(items[2].get("bend").is_none(), "{items:?}");
        // The point behind them is the return to the old value, which each write makes.
        let points = items[..4].iter().map(|item| {
            let value = item.get("exact").unwrap_or(&item["value"]);
            match item.get("bend") {
                Some(bend) => json!([item["at"], value, bend]),
                None => json!([item["at"], value]),
            }
        });
        let points: Value = points.collect();
        let target = &items[0]["target"];
        run(
            &mut d,
            &mut s,
            json!([{"do":"delete_automation","target":target}]),
        )
        .unwrap();
        run(&mut d, &mut s, write(target, points)).unwrap();
        assert_eq!(curve(&s), before, "{track}");
    }

    let mut why = |control: &str, value: Value, bend: f64| {
        let target = json!({"track":"Voice","control":control});
        let points = json!([["1", value, bend], ["2", value]]);
        refused(
            &mut d,
            &mut s,
            json!([{"do":"write_automation","target":target,"from":"1","to":"5","points":points}]),
        )
    };
    let too_much = why("volume", json!(-6), 1.5);
    assert!(too_much.contains("bend between -1 and 1"), "{too_much}");
    let mute = why("mute", json!("on"), 0.5);
    assert!(mute.contains("Leave out the bend"), "{mute}");
}

fn delay_with_a_newer_character(s: &mut Rig) -> (Automated, f64, f64) {
    let slot = s
        .insert_effect(TrackId::OUTPUT, Effect::Delay, None)
        .unwrap();
    let current = *Effect::Delay.parameter(12).unwrap();
    let Kind::List { items, room } = current.kind else {
        panic!("Delay Character must have room for more choices");
    };
    let newer = Parameter {
        kind: Kind::List {
            items: &["Digital", "Tape", "Analog", "New Character"],
            room,
        },
        ..current
    };
    let last = current.to_unit((items.len() - 1) as f64);
    let next = newer.to_unit(items.len() as f64);
    assert!(newer.knows(newer.from_unit(next)) && !current.knows(current.from_unit(next)));

    let of = Automated::Knob(slot, current.id);
    s.edit(|e| e.add_points(of, &[(0, last), (4 * BEAT, next)]))
        .unwrap();
    (of, last, next)
}

#[test]
fn copying_a_curve_with_a_newer_list_item_is_refused_whole() {
    let (mut d, mut s) = setup();
    let (_, _, next) = delay_with_a_newer_character(&mut s);
    let answer = read(
        &mut d,
        &mut s,
        json!({"kind":"automation","track":"Stereo Out"}),
    );
    let items = answer["items"].as_array().unwrap();
    assert_eq!(items[0]["value"], 2.);
    assert_eq!(items[0]["text"], "Analog");
    assert!(items[0].get("unknown").is_none());
    assert_eq!(items[1]["unknown"], "This item needs a newer Moss.");
    assert_eq!(items[1]["exact"], json!({"raw":next}));
    assert!(items[1].get("value").is_none());

    let points: Vec<_> = items
        .iter()
        .map(|item| json!([item["at"], item.get("exact").unwrap_or(&item["value"])]))
        .collect();
    let target = &items[0]["target"];
    let why = refused(
        &mut d,
        &mut s,
        json!([
            {"do":"set_strip","track":"Stereo Out","volume_db":-6},
            {"do":"write_automation","target":target,"from":"1","to":"3","points":points}
        ]),
    );
    assert!(
        why.contains("points: Character") && why.contains("Use a newer Moss"),
        "{why}"
    );
}

#[test]
fn an_instrument_curve_marks_a_newer_list_item() {
    let (mut d, mut s) = setup();
    run(
        &mut d,
        &mut s,
        json!([{"do":"add_track","kind":"instrument","name":"Samples","instrument":"Sampler"}]),
    )
    .unwrap();
    let track = s.project().tracks_in_order()[0].id;
    let slot = s.project().instrument(track).unwrap().id;
    let knob = Instrument::Sampler.parameter(2041).unwrap();
    let next = knob.to_unit(knob.items().unwrap().len() as f64);
    s.edit(|e| e.add_points(Automated::Knob(slot, knob.id), &[(0, next)]))
        .unwrap();

    let answer = read(
        &mut d,
        &mut s,
        json!({"kind":"automation","track":"Samples"}),
    );
    assert_eq!(answer["items"][0]["target"]["knob"], "Play Mode");
    assert_eq!(
        answer["items"][0]["unknown"],
        "This item needs a newer Moss."
    );
    assert_eq!(answer["items"][0]["exact"], json!({"raw":next}));
}

#[test]
fn a_raw_list_position_past_the_last_known_item_is_refused() {
    let (mut d, mut s) = setup();
    let (of, last, next) = delay_with_a_newer_character(&mut s);
    let past_last = last + (next - last) / 4.;
    s.edit(|e| e.add_points(of, &[(2 * BEAT, past_last)]))
        .unwrap();
    let answer = read(
        &mut d,
        &mut s,
        json!({"kind":"automation","track":"Stereo Out"}),
    );
    let guard = &answer["items"][1];
    assert_eq!(guard["value"], 2.);
    assert!(guard.get("unknown").is_none());
    assert_eq!(guard["exact"], json!({"raw":past_last}));
    let target = &guard["target"];
    let write =
        json!({"do":"write_automation","target":target,"from":"3","to":"4","keep_last":true});
    for (shape, value) in [
        ("line", json!([2, {"raw":next}])),
        ("hold", guard["exact"].clone()),
    ] {
        let mut action = write.clone();
        action[shape] = value;
        let why = refused(&mut d, &mut s, json!([action]));
        assert!(why.contains(&format!("{shape}: Character")), "{why}");
    }

    let just_below = last - (next - last) / 4.;
    let mut action = write;
    action["line"] = json!([{"raw": just_below}, {"raw":last}]);
    run(&mut d, &mut s, json!([action])).unwrap();
    let points = s.project().points(of);
    assert!(
        points
            .iter()
            .any(|p| p.tick == 8 * BEAT && p.value == just_below)
    );
    assert!(
        points
            .iter()
            .any(|p| p.tick == 12 * BEAT - 1 && p.value == last)
    );
}

#[test]
fn a_write_reports_an_unknown_return_as_raw() {
    let (mut d, mut s) = setup();
    let (of, _, next) = delay_with_a_newer_character(&mut s);
    let answer = read(
        &mut d,
        &mut s,
        json!({"kind":"automation","track":"Stereo Out"}),
    );
    let target = &answer["items"][0]["target"];
    let result = run(
        &mut d,
        &mut s,
        json!([{"do":"write_automation","target":target,"from":"1","to":"2","hold":"Tape"}]),
    )
    .unwrap();
    let returns = &result["done"][0]["returns_to"];
    assert_eq!(returns["at"], "2");
    assert_eq!(returns["unknown"], "This item needs a newer Moss.");
    assert_eq!(returns["exact"], json!({"raw":next}));
    assert!(returns.get("value").is_none());
    assert_eq!(s.project().curve(of).unwrap().at((4 * BEAT) as f64), next);
}

#[test]
fn a_write_reports_the_exact_return_between_list_items() {
    let (mut d, mut s) = setup();
    let (of, last, next) = delay_with_a_newer_character(&mut s);
    let at = BEAT as f64;
    let old = s.project().curve(of).unwrap().at(at);
    assert!(old > last && old < last.midpoint(next));
    let answer = read(
        &mut d,
        &mut s,
        json!({"kind":"automation","track":"Stereo Out"}),
    );
    let target = &answer["items"][0]["target"];
    let result = run(
        &mut d,
        &mut s,
        json!([{"do":"write_automation","target":target,"from":"1","to":"1.2","hold":"Tape"}]),
    )
    .unwrap();
    let returns = &result["done"][0]["returns_to"];
    assert_eq!(returns["value"], 2.);
    assert_eq!(returns["exact"], json!({"raw":old}));
    assert!(returns.get("unknown").is_none());
    assert_eq!(s.project().curve(of).unwrap().at(at), old);
}

#[test]
fn a_first_curve_keeps_a_newer_list_setting_outside_the_write() {
    let (mut d, mut s) = setup();
    let added = run(
        &mut d,
        &mut s,
        json!([{"do":"add_effect","track":"Stereo Out","effect":"Delay"}]),
    )
    .unwrap();
    let slot = s.project().slots(TrackId::OUTPUT)[0].id;
    let knob = Effect::Delay.parameter(12).unwrap();
    let next = knob.items().unwrap().len() as f64;
    s.edit(|e| e.turn_knobs(slot, &[(knob.id, Some(next))]))
        .unwrap();
    let result = run(
        &mut d,
        &mut s,
        json!([
            {"do":"write_automation","target":{"slot":added["done"][0]["slot"],"knob":"Character"},
             "from":"2","to":"3","hold":"Tape"}
        ]),
    )
    .unwrap();
    let returns = &result["done"][0]["returns_to"];
    let raw = knob.to_unit(next);
    assert_eq!(returns["unknown"], "This item needs a newer Moss.");
    assert_eq!(returns["exact"], json!({"raw":raw}));
    let curve = s.project().curve(Automated::Knob(slot, knob.id)).unwrap();
    assert_eq!(curve.at(0.), raw);
    assert_eq!(curve.at((4 * BEAT) as f64), knob.to_unit(1.));
    assert_eq!(curve.at((8 * BEAT) as f64), raw);
}

/// In one request with the line or in one of its own.
#[test]
fn joined_and_merged_regions_of_notes_keep_a_bent_line() {
    let mut old = Vec::new();
    for is_together in [false, true] {
        let (mut d, mut s) = keys();
        let target = json!({"slot":"s1","parameter":7});
        let write = json!([
            {"do":"add_region","track":"Keys","at":"1","length":"2 bars","name":"Verse"},
            {"do":"add_region","track":"Keys","at":"3","length":"2 bars"},
            {"do":"write_automation","target":target,"from":"1","to":"5","keep_last":true,
             "points":[["1",0,0.9],["2 3",1,-0.6],["4",0.25,0.4],["4 3",0.75]]}
        ]);
        let join = json!({"do":"join_regions","regions":"all"});
        let course = |s: &Rig| {
            let track = s.project().clips().next().unwrap().track;
            let of = Automated::Parameter(s.project().instrument(track).unwrap().id, 7);
            let curve = s.project().curve(of).unwrap();
            let heights = (0..5 * 32).map(|i| curve.at((i * BEAT / 8) as f64));
            heights.collect::<Vec<_>>()
        };
        let same = |s: &Rig, old: &[f64]| {
            let near = |(a, b): (&f64, &f64)| (a - b).abs() < 1e-6;
            assert!(course(s).iter().zip(old).all(near), "{is_together}");
        };
        if is_together {
            let mut both = write.as_array().unwrap().clone();
            both.push(join);
            run(&mut d, &mut s, json!(both)).unwrap();
        } else {
            run(&mut d, &mut s, write).unwrap();
            old = course(&s);
            // Here the first line would be half way if it were straight.
            assert!((old[24] - 0.5).abs() > 0.1, "{old:?}");
            run(&mut d, &mut s, json!([join])).unwrap();
        }
        assert_eq!(s.project().clips().count(), 1);
        same(&s, &old);

        let (clip, track) = s.project().clips().next().map(|c| (c.id, c.track)).unwrap();
        let takes = [60, 62].map(|key| NewMidiTake {
            start: 0,
            end: 4 * BEAT,
            notes: vec![NewNote {
                start: 0,
                length: BEAT,
                key,
                velocity: 80,
                hold: Default::default(),
            }],
            ..Default::default()
        });
        s.edit(|e| e.record_midi_takes(track, Some(clip), &takes, Some(1)))
            .unwrap();
        d.look(&s, &Pointing::default());
        same(&s, &old);
        let merge = json!([{"do":"flatten_takes","regions":"all","merge":true}]);
        run(&mut d, &mut s, merge).unwrap();
        assert!(s.project().clip(clip).unwrap().chosen.is_none());
        same(&s, &old);
        let answer = read(&mut d, &mut s, json!({"kind":"automation","track":"Keys"}));
        let items = answer["items"].as_array().unwrap();
        let bends = items.iter().filter(|item| item.get("bend").is_some());
        assert!(bends.count() >= 3, "{items:?}");
    }
}

#[test]
fn moving_a_plugin_keeps_its_instance_and_refuses_a_change_of_storage() {
    let (mut d, mut s) = setup();
    let a = s
        .edit(|e| e.add_track(moss_project_model::TrackKind::Instrument, "Keys", None))
        .unwrap();
    let first = s.insert_plugin(a, support::effect(), None).unwrap();
    s.insert_plugin(a, support::effect(), None).unwrap();
    s.until("fake effect", |s| s.plugin_parameters(first).is_some());
    d.look(&s, &Pointing::default());
    let made = run(&mut d,&mut s,json!([
        {"do":"add_track","kind":"audio","name":"Voice"},
        {"do":"add_region","track":"Keys","at":"1","length":"2 bars"},
        {"do":"write_automation","target":{"slot":"s1","parameter":7},"from":"1","to":"2","hold":1}
    ])).unwrap();
    let q = json!({"kind":"automation","track":"Keys"});
    let before = read(&mut d, &mut s, q.clone());
    assert_eq!(before["items"][0]["target"]["slot"], "s1");
    let r = run(
        &mut d,
        &mut s,
        json!([{"do":"move_effect","slot":"s1","position":2}]),
    )
    .unwrap();
    assert_eq!(read(&mut d, &mut s, q.clone()), before);
    let why = refused(
        &mut d,
        &mut s,
        json!([{"do":"move_effect","slot":"s1","track":"Voice","position":1}]),
    );
    assert!(
        why.contains("s1")
            && why.contains(made["done"][0]["track"].as_str().unwrap())
            && why.contains("automation"),
        "{why}"
    );
    d.undo(&mut s, r["step"].as_u64().unwrap()).unwrap();
    assert_eq!(read(&mut d, &mut s, q), before);
    assert_eq!(s.project().slots(a)[0].id, first);
}

#[test]
fn moving_a_trimmed_pitch_note_cannot_stretch_it_instead() {
    let (mut d, mut s) = vocal();
    run(
        &mut d,
        &mut s,
        json!([{"do":"trim_region","region":"r1","from":"3.2"}]),
    )
    .unwrap();
    let why = refused(
        &mut d,
        &mut s,
        json!([{"do":"move_pitch_notes","region":"r1","numbers":[1],"at":"3.2.2"}]),
    );
    assert!(why.contains("r1") && why.contains("trim"), "{why}");
}

#[test]
fn reasserting_a_pitch_start_leaves_no_markers_or_history() {
    let (mut d, mut s) = vocal();
    let notes = read(&mut d, &mut s, json!({"kind":"pitches","region":"r1"}));
    let before = s.editor().document().clone();
    let r = run(
        &mut d,
        &mut s,
        json!([{"do":"move_pitch_notes","region":"r1","numbers":[1],"at":notes["items"][0]["at"]}]),
    )
    .unwrap();
    assert_eq!(&before, s.editor().document());
    assert!(r["step"].is_null());
}

#[test]
fn audio_insert_automation_is_independent_of_recording_loops() {
    let (mut d, mut s) = melody();
    let track = s.project().clips().next().unwrap().track;
    let slot = s.insert_plugin(track, support::effect(), None).unwrap();
    s.until("fake effect", |s| s.plugin_parameters(slot).is_some());
    d.look(&s, &Pointing::default());
    run(&mut d,&mut s,json!([
        {"do":"set_region","regions":"r1","loop_until":"7"},
        {"do":"write_automation","target":{"slot":"s1","parameter":7},"from":"5","to":"6","hold":1}
    ])).unwrap();
    let c = s.project().curve(Automated::Parameter(slot, 7)).unwrap();
    assert_eq!(c.at((16 * BEAT) as f64), 1.);
}

#[test]
fn region_parameter_jump_at_the_excluded_end() {
    let (mut d, mut s) = keys();
    run(
        &mut d,
        &mut s,
        json!([
            {"do":"add_region","track":"Keys","at":"1","length":"1 bar"},
            {"do":"write_automation","target":{"slot":"s1","parameter":7},"from":"1","to":"2",
             "points":[["1",0],["2",0],["2",1]],"keep_last":true}
        ]),
    )
    .unwrap();
    let p = s.project();
    let track = p.clips().next().unwrap().track;
    let curve = p
        .curve(Automated::Parameter(p.instrument(track).unwrap().id, 7))
        .unwrap();
    assert_eq!(curve.at((4 * BEAT - 2) as f64), 0.);
    assert_eq!(curve.at((4 * BEAT - 1) as f64), 1.);
}

#[test]
fn thin_keeps_a_small_bend_but_removes_collinear_pan() {
    let (mut d, mut s) = setup();
    let target = json!({"track":"Stereo Out","control":"pan"});
    for (mid, removed) in [(10., 1), (10.000000001, 0)] {
        let r = run(
            &mut d,
            &mut s,
            json!([
                {"do":"write_automation","target":target,"from":"1","to":"2","keep_last":true,
                 "points":[["1",0],["1.2",mid],["1.3",20]]},
                {"do":"thin_automation","target":target,"tolerance":0}
            ]),
        )
        .unwrap();
        assert_eq!(r["done"][1]["removed"], removed);
    }
}

#[test]
fn thinning_a_reverb_curve_keeps_the_chosen_types() {
    let (mut d, mut s) = setup();
    let added = run(
        &mut d,
        &mut s,
        json!([
            {"do":"add_track","kind":"audio","name":"Voice"},
            {"do":"add_effect","track":"Voice","effect":"Reverb"}
        ]),
    )
    .unwrap();
    let target = json!({"slot":added["done"][1]["slot"],"knob":"Type"});
    let r = run(
        &mut d,
        &mut s,
        json!([
            {"do":"write_automation","target":target,"from":"1","to":"3","keep_last":true,
             "points":[["1","Room"],["1.3","Chamber"],["2","Chamber"],["2.3","Bloom"]]},
            {"do":"thin_automation","target":target,"tolerance":0.05}
        ]),
    )
    .unwrap();
    assert_eq!(r["done"][0]["points_on_curve"], 4);
    assert_eq!(r["done"][1]["removed"], 0);
}

#[test]
fn a_controller_reports_only_an_inserted_return() {
    let (mut d, mut s) = setup();
    let r = run(&mut d,&mut s,json!([
        {"do":"add_track","kind":"instrument","name":"Keys"},
        {"do":"add_region","track":"Keys","at":"1","length":"1 bar"},
        {"do":"write_controller","region":"r1","controller":"pedal","from":"1","to":"1.3","points":[["1",1]]},
        {"do":"write_controller","region":"r1","controller":"pedal","from":"1","to":"1.3","points":[["1",0.9]]},
        {"do":"write_controller","region":"r1","controller":74,"from":"1","to":"2","points":[["1",0.499]]},
        {"do":"write_controller","region":"r1","controller":74,"from":"1.2","to":"1.3","points":[["1.2",1]]}
    ])).unwrap();
    assert_eq!(r["done"][2]["restored"], 0.);
    assert!(r["done"][3].get("restored").is_none());
    assert!(r["done"][4].get("restored").is_none());
    assert_eq!(r["done"][5]["restored"], 0.499);
}

#[test]
fn midi_pitch_errors_have_a_usable_next_step() {
    let (mut d, mut s) = setup();
    run(
        &mut d,
        &mut s,
        json!([
            {"do":"add_track","kind":"instrument","name":"Keys"},
            {"do":"add_region","track":"Keys","at":"1","length":"1 bar"}
        ]),
    )
    .unwrap();
    for reason in [
        refused(&mut d, &mut s, json!([{"do":"reset_pitch","region":"r1"}])),
        d.read(
            &mut s,
            &Pointing::default(),
            json!({"kind":"pitches","region":"r1"}),
        )
        .unwrap_err()
        .text,
    ] {
        assert!(
            reason.contains("r1") && reason.contains("MIDI") && reason.contains("change_notes"),
            "{reason}"
        );
    }
}

#[test]
fn sampler_can_reuse_the_recording_even_without_the_region() {
    let (mut d, mut s) = sampler();
    let z = read(&mut d, &mut s, json!({"kind":"zones","slot":"s1"}));
    let file = z["items"][0]["recording"].as_str().unwrap();
    let p = s.project();
    let hash = p.recording(p.clips().next().unwrap().source).unwrap().file;
    assert!(file.len() == 12 && hash.to_string().starts_with(file));
    let details = read(&mut d, &mut s, json!({"kind":"details","region":"r1"}));
    assert_eq!(details["recording"], file);
    run(
        &mut d,
        &mut s,
        json!([
            {"do":"delete_regions","regions":"r1"},
            {"do":"add_zone","slot":"s1","recording":file}
        ]),
    )
    .unwrap();
    let z = read(&mut d, &mut s, json!({"kind":"zones","slot":"s1"}));
    assert_eq!(z["items"][2]["recording"], file);
    assert_eq!(z["items"][2]["end_seconds"], 6.);
    let msg = refused(
        &mut d,
        &mut s,
        json!([{"do":"add_zone","slot":"s1","recording":"unknown"}]),
    );
    assert!(msg.contains("s1") && msg.contains("zones"), "{msg}");
}

#[test]
fn mixer_schema_limits() {
    for (action, field, min, max) in [
        ("set_track_inputs", "first", 1., Some(65535.)),
        ("add_effect", "position", 1., None),
        ("move_effect", "position", 1., None),
        ("add_output_bus", "pair", 2., None),
        ("set_strip", "volume_db", -96., Some(6.)),
        ("set_strip", "pan", -100., Some(100.)),
        ("add_send", "level_db", -96., Some(6.)),
        ("set_send", "level_db", -96., Some(6.)),
        ("set_parameter", "value", 0., Some(1.)),
        ("thin_automation", "tolerance", 0., Some(100.)),
        ("set_tempo", "bpm", 20., Some(400.)),
        ("set_tempo", "bend", -1., Some(1.)),
        ("set_zone", "cents", -1200., Some(1200.)),
        ("correct_pitch", "strength", 0., Some(100.)),
        ("set_pitch", "gain_db", -60., Some(12.)),
    ] {
        let prop = &find(action)[0].schema()["properties"][field];
        assert_eq!(prop["minimum"].as_f64(), Some(min), "{action} {prop}");
        if let Some(max) = max {
            assert_eq!(prop["maximum"].as_f64(), Some(max), "{action} {prop}");
        }
    }
}

#[test]
fn mixer_descriptions_explain_the_scope_and_shape() {
    let strip = &find("set_strip")[0].schema()["properties"]["automation"]["description"];
    assert!(strip.as_str().unwrap().contains("strip"));
    let write = find("write_automation")[0].about();
    assert!(write.contains("straight") && write.contains("points") && write.contains("curve"));
    for effect in ["add_effect", "set_effect"] {
        let text = find(effect)[0].about();
        assert!(text.contains("preset") && text.contains("knobs"), "{text}");
    }
}

#[test]
fn a_mute_has_only_a_short_fade_and_silent_volume_has_none() {
    let (mut d, mut s) = setup();
    run(&mut d,&mut s,json!([
        {"do":"set_tempo","at":"1","bpm":120},
        {"do":"add_track","kind":"instrument","instrument":"Synth","name":"Tone"},
        {"do":"add_region","track":"Tone","at":"1","length":"3 bars","notes":[["1.4","2 beats","C3",110],["2.4","2 beats","C3",110]]},
        {"do":"write_automation","target":{"track":"Stereo Out","control":"mute"},"from":"2","to":"2.2","hold":"on"},
        {"do":"write_automation","target":{"track":"Stereo Out","control":"volume"},"from":"3","to":"3.2","hold":-96}
    ])).unwrap();
    for (from, to, silent) in [
        ("2", "2.1.1.8", false),
        ("2.1.1.8", "2.1.1.9", false),
        ("2.1.1.9", "2.2", true),
        ("3", "3.1.4.240", true),
        ("3.1.4.240", "3.2", true),
    ] {
        let job = run(
            &mut d,
            &mut s,
            json!([{"do":"measure","from":from,"to":to}]),
        )
        .unwrap()["job"]
            .as_u64()
            .unwrap();
        let mut result = Value::Null;
        for () in support::attempts() {
            s.tick();
            result = d.job(&mut s, job).unwrap();
            if result["finished"] == true {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert!(result["result"].get("peak_dbfs").is_some(), "{result}");
        assert_eq!(
            result["result"]["peak_dbfs"].is_null(),
            silent,
            "{from} to {to} {result}"
        );
    }
    assert!(find("write_automation")[0].about().contains("4 ms"));
}

#[test]
fn follow_more_for_a_controller_only_region_and_lists() {
    let (mut d, mut s) = setup();
    let points: Vec<_> = (0..1501)
        .map(|n| {
            json!([
                format!("1.{}.{}.{}", 1 + n / 960, 1 + n / 240 % 4, 1 + n % 240),
                (n + 1) % 2
            ])
        })
        .collect();
    let changes: Vec<_> = (1..=101)
        .map(|n| json!({"at":n.to_string(),"bpm":n+70}))
        .collect();
    run(&mut d,&mut s,json!([
        {"do":"add_track","kind":"instrument","name":"Keys"},
        {"do":"add_region","track":"Keys","at":"1","length":"1 bar"},
        {"do":"write_controller","region":"r1","controller":"modulation","from":"1","to":"2","points":points},
        {"do":"write_tempo","changes":changes}
    ])).unwrap();
    for (mut q, key, count) in [
        (
            json!({"kind":"region","region":"r1"}),
            "controller_events",
            1501,
        ),
        (json!({"kind":"tempo"}), "items", 101),
    ] {
        let mut rows = vec![];
        loop {
            let answer = read(&mut d, &mut s, q.clone());
            let page = answer[key].as_array().unwrap();
            assert!(!page.is_empty() && rows.len() + page.len() <= count);
            rows.extend_from_slice(page);
            if answer["more"] == 0 {
                break;
            }
            assert_eq!(answer["skip"], rows.len());
            q["skip"] = answer["skip"].clone();
        }
        assert_eq!(rows.len(), count);
        assert!(rows.windows(2).all(|pair| pair[0] != pair[1]));
    }
}

#[test]
fn compact_region_rows_can_be_expanded_back_to_single_reads() {
    let (mut d, mut s) = setup();
    run(&mut d,&mut s,json!([
        {"do":"add_track","kind":"instrument","name":"Keys","instrument":"Synth"},
        {"do":"add_region","track":"Keys","at":"1","length":"1 bar","notes":[["1","1 beat",60,80]]},
        {"do":"add_region","track":"Keys","at":"2","length":"1 bar"},
        {"do":"trim_region","region":"r2","from":"2.2"}
    ])).unwrap();
    let answer = read(&mut d, &mut s, json!({"kind":"region","regions":"all"}));
    let defaults = &answer["defaults"];
    assert_eq!(defaults["details"]["gain_db"], 0.);
    assert_eq!(defaults["controller_events"], json!([]));
    for row in answer["items"].as_array().unwrap() {
        assert!(row.get("names_are_data").is_none());
        assert!(row.get("events_are").is_none());
        for usual in ["gain_db", "sound", "render_owner"] {
            assert!(row["details"].get(usual).is_none(), "{row}");
        }
        let single = read(&mut d, &mut s, json!({"kind":"region","region":row["id"]}));
        let mut expanded = defaults.clone();
        expanded
            .as_object_mut()
            .unwrap()
            .extend(row.as_object().unwrap().clone());
        let mut details = defaults["details"].clone();
        details
            .as_object_mut()
            .unwrap()
            .extend(row["details"].as_object().unwrap().clone());
        expanded["details"] = details;
        expanded["names_are_data"] = json!(true);
        assert_eq!(expanded, single);
    }
}

#[test]
fn a_song_of_short_regions_pages_without_repeating_defaults() {
    for alias in [false, true] {
        let (mut d, mut s) = setup();
        run(&mut d,&mut s,json!([
            {"do":"add_track","kind":"instrument","name":"Keys","instrument":"Synth"},
            {"do":"add_region","track":"Keys","at":"1","length":"1 bar","notes":[["1","1 beat",60,80]]},
            {"do":"copy_regions","regions":"r1","times":259,"alias":alias}
        ])).unwrap();
        let mut request = json!({"kind":"region","regions":"all"});
        let (mut bytes, mut pages) = (0, 0);
        let mut seen = std::collections::BTreeSet::new();
        loop {
            let page = read(&mut d, &mut s, request.clone());
            bytes += page.to_string().len();
            pages += 1;
            assert!(pages <= 260);
            for row in page["items"].as_array().unwrap() {
                assert!(seen.insert(row["id"].as_str().unwrap().to_owned()));
                assert_eq!(row["events"][0][0], row["at"]);
                // All of them would be 260 times 259 names.
                let others = if alias { json!(255) } else { Value::Null };
                assert_eq!(row["more_aliases"], others);
            }
            assert_eq!(page["more"], 260 - seen.len());
            if page["more"] == 0 {
                break;
            }
            request["skip"] = page["skip"].clone();
        }
        assert_eq!((seen.len(), pages), (260, 3));
        let most = if alias { 65_000 } else { 50_000 };
        assert!(bytes < most, "{bytes} bytes");
    }
}

#[test]
fn hidden_events_and_inherited_controllers_are_separate_from_note_numbers() {
    let (mut d, mut s) = setup();
    run(&mut d,&mut s,json!([
        {"do":"add_track","kind":"instrument","name":"Keys"},
        {"do":"add_region","track":"Keys","at":"1","length":"1 bar","notes":[["1","1 beat",60,80],["1.2","1 beat",64,80],["1.4","1 beat",67,80]]},
        {"do":"write_controller","region":"r1","controller":"pitch bend","from":"1","to":"2","points":[["1",0.004],["1.4",0]]},
        {"do":"write_controller","region":"r1","controller":"pedal","from":"1","to":"2","points":[["1",1]]},
        {"do":"trim_region","region":"r1","from":"1.2","to":"1.4"}
    ])).unwrap();
    let details = read(&mut d, &mut s, json!({"kind":"details","region":"r1"}));
    assert_eq!(details["hidden_left"], json!({"notes":1,"controllers":2}));
    assert_eq!(details["hidden_right"], json!({"notes":1,"controllers":1}));
    let r = read(&mut d, &mut s, json!({"kind":"region","region":"r1"}));
    assert_eq!(r["events"].as_array().unwrap().len(), 1);
    assert_eq!(r["controllers"], 0);
    assert_eq!(r["initial_controllers"]["pitch bend, -1 to 1"], 0.004);
    assert_eq!(r["initial_controllers"]["sustain pedal"], 1.);
    let all = read(
        &mut d,
        &mut s,
        json!({"kind":"region","region":"r1","hidden":true}),
    );
    assert_eq!(all["notes"], 1);
    assert_eq!(all["events"][0][4]["hidden"], "left");
    assert_eq!(all["events"][1], r["events"][0]);
    assert_eq!(all["events"][2][4]["hidden"], "right");
    assert_eq!(all["controller_events"][2][3]["hidden"], "right");
}

#[test]
fn overview_pages_signatures_and_strip_pages_regions() {
    let (mut d, mut s) = setup();
    let mut actions = vec![
        json!({"do":"add_track","kind":"instrument","name":"Keys"}),
        json!({"do":"add_region","track":"Keys","at":"1","length":"1 bar"}),
        json!({"do":"copy_regions","regions":"r1","times":101,"alias":true}),
    ];
    actions.extend((2..=102).map(|n|json!({"do":"set_signature","at":n.to_string(),"signature":if n%2==0 {"3/4"} else {"4/4"}})));
    run(&mut d, &mut s, Value::Array(actions)).unwrap();
    let first = d.look(&s, &Pointing::default());
    assert_eq!(first["more"], 2);
    let next = read(
        &mut d,
        &mut s,
        json!({"kind":"project","skip":first["skip"]}),
    );
    assert_eq!(next["time_signatures"].as_array().unwrap().len(), 2);
    assert_eq!(next["more"], 0);
    let track = &first["tracks"][0];
    assert_eq!(track["more"], 2);
    let rest = read(
        &mut d,
        &mut s,
        json!({"kind":"strip","track":track["id"],"skip":track["skip"]}),
    );
    assert_eq!(rest["regions"].as_array().unwrap().len(), 2);
    assert_eq!(rest["more"], 0);
    let single = read(&mut d, &mut s, json!({"kind":"region","region":"r1"}));
    assert_eq!(single["shares_notes_with"].as_array().unwrap().len(), 101);
}

#[test]
fn schema_limits_on_list_entries() {
    let zone = &find("set_zone")[0].schema()["properties"];
    let v = &zone["velocities"]["items"];
    assert_eq!(v["minimum"].as_f64(), Some(1.), "{zone}");
    assert_eq!(v["maximum"].as_f64(), Some(127.));
    assert_eq!(zone["loop_seconds"]["items"]["minimum"].as_f64(), Some(0.));
    for (action, name, min) in [
        ("set_strip", "tracks", 1),
        ("set_effect", "slots", 1),
        ("join_pitch_notes", "numbers", 2),
    ] {
        let property = &find(action)[0].schema()["properties"][name];
        assert_eq!(property["minItems"], min, "{action} {property}");
    }
}

#[test]
fn zone_times_and_pan_are_short_and_write_the_same_frames() {
    let (mut d, mut s) = melody();
    run(&mut d,&mut s,json!([
        {"do":"add_track","kind":"instrument","name":"Samples","instrument":"Sampler"},
        {"do":"add_zone","slot":"s1","region":"r1"},
        {"do":"set_zone","zone":"z1","pan":7.777,"gain_db":-8.23456789,"cents":12.3456,"start_seconds":0.00015,
          "loop_seconds":[0.20002,0.50002],"crossfade_seconds":0.00002}
    ])).unwrap();
    let v = read(&mut d, &mut s, json!({"kind":"zones","slot":"s1"}));
    let z = &v["items"][0];
    assert_eq!(z["pan"], 7.777);
    assert_eq!(z["start_seconds"], 0.00015);
    assert_eq!(z["crossfade_seconds"], 0.00002);
    run(&mut d,&mut s,json!([
        {"do":"add_zone","slot":"s1","recording":z["recording"]},
        {"do":"set_zone","zone":"z2","pan":z["pan"],"gain_db":z["gain_db"],"cents":z["cents"],"start_seconds":z["start_seconds"],
          "end_seconds":z["end_seconds"],"loop_seconds":z["loop_seconds"],"crossfade_seconds":z["crossfade_seconds"]}
    ])).unwrap();
    let p = s.project();
    let slot = p
        .strips_in_order()
        .into_iter()
        .find_map(|t| p.instrument(t.id))
        .unwrap()
        .id;
    let zones: Vec<_> = p.zones(slot).map(|(_, z)| z).collect();
    assert_eq!(zones[0], zones[1]);
}

#[test]
fn writing_over_a_silent_range_replaces_its_incoming_return() {
    let (mut d, mut s) = setup();
    let target = json!({"track":"Stereo Out","control":"volume"});
    let of = Automated::Volume(TrackId::OUTPUT);
    for value in [-96., -18., -96.] {
        run(
            &mut d,
            &mut s,
            json!([
                {"do":"write_automation","target":target,"from":"2","to":"3","hold":value}
            ]),
        )
        .unwrap();
        let curve = s.project().curve(of).unwrap();
        let end = (8 * BEAT) as f64;
        assert_eq!(curve.at(end - 0.25), value);
        assert_eq!(curve.at(end), 0.);
    }
    run(
        &mut d,
        &mut s,
        json!([
            {"do":"delete_automation","target":target,"from":"2","to":"3"}
        ]),
    )
    .unwrap();
    assert!(s.project().curve(of).is_none());
}

#[test]
fn a_silent_range_stays_silent_before_the_next_ride() {
    let target = json!({"track":"Stereo Out","control":"volume"});
    let of = Automated::Volume(TrackId::OUTPUT);
    let mut rides = [("2", "3", -96), ("3", "4", -6)];
    for _ in 0..2 {
        let (mut d, mut s) = setup();
        for (from, to, value) in rides {
            run(
                &mut d,
                &mut s,
                json!([{"do":"write_automation","target":target,"from":from,"to":to,"hold":value}]),
            )
            .unwrap();
        }
        let curve = s.project().curve(of).unwrap();
        let edge = (8 * BEAT) as f64;
        assert_eq!(curve.at(edge - 0.25), -96.);
        assert_eq!(curve.at(edge), -6.);
        // A jump of its own takes the place of the one that is there.
        run(
            &mut d,
            &mut s,
            json!([{"do":"write_automation","target":target,"from":"3","to":"4","points":[["3",-20],["3",-10]]}]),
        )
        .unwrap();
        let points = s.project().points(of);
        let there = points.iter().filter(|p| p.tick == 8 * BEAT);
        assert_eq!(there.map(|p| p.value).collect::<Vec<_>>(), [-20., -10.]);
        rides.reverse();
    }
}

#[test]
fn named_strips_set_values_and_each_group_has_its_own_leader() {
    let (mut d, mut s) = setup();
    let r = run(
        &mut d,
        &mut s,
        json!([
            {"do":"add_track","kind":"audio","name":"A"},
            {"do":"add_track","kind":"audio","name":"B"},
            {"do":"add_track","kind":"audio","name":"C"},
            {"do":"add_track","kind":"audio","name":"D"},
            {"do":"add_track","kind":"audio","name":"E"},
            {"do":"add_track","kind":"bus","name":"Room"},
            {"do":"set_strip","track":"A","volume_db":-20,"pan":-30},
            {"do":"set_strip","track":"B","volume_db":-2,"pan":50},
            {"do":"set_strip","track":"C","volume_db":-14},
            {"do":"add_group","name":"First","tracks":["A","B","C"],"settings":{"pan":true}},
            {"do":"add_group","name":"Second","tracks":["D","E"],"settings":{"pan":true}},
            {"do":"set_strip","tracks":["A","B","D"],"volume_db":-10,"pan":0},
            {"do":"set_output","tracks":["A","B"],"to":"Room"}
        ]),
    )
    .unwrap();
    let a = &r["done"][11];
    assert_eq!(
        read(&mut d, &mut s, json!({"kind":"strip","track":"B"}))["volume_db"],
        -10.
    );
    assert_eq!(
        a["volume_db"],
        json!({"t1":-10.,"t2":-10.,"t3":-4.,"t4":-10.,"t5":-10.})
    );
    assert_eq!(a["pan"], json!({"t1":0.,"t2":0.,"t3":30.,"t4":0.,"t5":0.}));
    assert_eq!(a["moved_with"], json!(["t3", "t5"]));
    assert_eq!(r["done"][12]["to"], "t6");
    let r = run(
        &mut d,
        &mut s,
        json!([
            {"do":"set_strip","tracks":["C","B"],"volume_by_db":12,"pan_by":85,"alone":true}
        ]),
    )
    .unwrap();
    assert_eq!(r["done"][0]["volume_db"], json!({"t3":6.,"t2":2.}));
    assert_eq!(r["done"][0]["pan"], json!({"t3":100.,"t2":85.}));
    for a in [
        json!({"do":"set_strip","track":"A","pan":0,"pan_by":1}),
        json!({"do":"set_strip","track":"A","volume_db":0,"volume_by_db":1}),
    ] {
        refused(&mut d, &mut s, json!([a]));
    }
}

#[test]
fn named_sends_can_be_set_or_nudged_once() {
    let (mut d, mut s) = setup();
    let r = run(
        &mut d,
        &mut s,
        json!([
            {"do":"add_track","kind":"audio","name":"A"},
            {"do":"add_track","kind":"audio","name":"B"},
            {"do":"add_track","kind":"audio","name":"C"},
            {"do":"add_track","kind":"bus","name":"Room"},
            {"do":"add_send","track":"A","to":"Room","level_db":-20},
            {"do":"add_send","tracks":["B","C"],"to":"Room","level_db":-12},
            {"do":"add_group","name":"Kit","tracks":["A","B","C"],"settings":{"send_1":true}},
            {"do":"set_send","sends":["b1","b2"],"level_db":-10},
            {"do":"set_send","sends":["b1","b3"],"level_by_db":10}
        ]),
    )
    .unwrap();
    assert_eq!(r["done"][5]["level_db"], json!({"b2":-12.,"b3":-12.}));
    assert_eq!(
        r["done"][7]["level_db"],
        json!({"b1":-10.,"b2":-10.,"b3":-2.})
    );
    assert_eq!(r["done"][8]["level_db"], json!({"b1":0.,"b2":0.,"b3":6.}));
    refused(
        &mut d,
        &mut s,
        json!([{"do":"set_send","send":"b1","level_db":1,"level_by_db":1}]),
    );
    let why = refused(
        &mut d,
        &mut s,
        json!([{"do":"add_send","track":"Room","to":"Room"}]),
    );
    assert!(why.contains("feedback"), "{why}");
}

#[test]
fn automation_reports_the_return_and_releases_the_last_fader() {
    let (mut d, mut s) = setup();
    let t = json!({"track":"Stereo Out","control":"volume"});
    let r = run(
        &mut d,
        &mut s,
        json!([
            {"do":"write_automation","target":t,"from":"1","to":"2","line":[0,-96]},
            {"do":"delete_automation","target":t,"from":"1","to":"3"},
            {"do":"write_automation","target":t,"from":"1","to":"2","hold":-12,"keep_last":true},
            {"do":"delete_automation","target":t,"from":"1","to":"2"}
        ]),
    )
    .unwrap();
    let rows = &r["done"];
    assert_eq!(rows[0]["returns_to"], json!({"at":"2","value":0.}));
    assert_eq!(rows[1]["points_on_curve"], 0);
    assert!(rows[2].get("returns_to").is_none());
    assert_eq!(rows[3]["points_on_curve"], 0);
    assert_eq!(
        s.project().fixed_value(Automated::Volume(TrackId::OUTPUT)),
        Some(-12.)
    );
    run(
        &mut d,
        &mut s,
        json!([{"do":"set_strip","track":"Stereo Out","volume_db":-4}]),
    )
    .unwrap();
}

#[test]
fn built_in_automation_and_side_chain_are_discoverable() {
    let (mut d, mut s) = setup();
    run(
        &mut d,
        &mut s,
        json!([
            {"do":"add_track","kind":"audio","name":"Key"},
            {"do":"add_track","kind":"audio","name":"Bass"},
            {"do":"add_effect","track":"Bass","effect":"Compressor"},
            {"do":"set_effect","slot":"s1","side_chain":"Key"}
        ]),
    )
    .unwrap();
    for q in [
        json!({"kind":"knobs","track":"Bass"}),
        json!({"kind":"knobs","slots":["s1"]}),
    ] {
        assert_eq!(read(&mut d, &mut s, q)["items"][0]["side_chain"], "t1");
    }
    let why = refused(
        &mut d,
        &mut s,
        json!([{"do":"write_automation","target":{"slot":"s1","parameter":"Threshold"},"from":"1","to":"2","hold":-12}]),
    );
    assert!(why.contains("knob"), "{why}");
}

#[test]
fn checking_uses_the_current_sampler_map() {
    let (mut d, mut s) = sampler();
    run(&mut d,&mut s,json!([
        {"do":"add_region","track":"Sampler","at":"1","length":"1 bar","notes":[["1","1 beat",["C3","D3"],80],["1.2","1 beat","D3",80]]}
    ])).unwrap();
    let track = read(&mut d, &mut s, json!({"kind":"strip","track":"Sampler"}))["id"].clone();
    let check = json!({"kind":"check"});
    let r = read(&mut d, &mut s, check.clone());
    assert_eq!(
        r["unmapped_notes"]["rows"][0],
        json!(["1", track, 2, ["D3"]]),
        "{r}"
    );
    run(
        &mut d,
        &mut s,
        json!([{"do":"map_zones","slot":"s1","first":"D3"}]),
    )
    .unwrap();
    assert_eq!(
        read(&mut d, &mut s, check)["unmapped_notes"]["rows"][0],
        json!(["1", track, 1, ["C3"]])
    );
}

#[test]
fn strip_replies_hide_floating_point_noise() {
    let (mut d, mut s) = setup();
    let r = run(
        &mut d,
        &mut s,
        json!([
            {"do":"set_strip","track":"Stereo Out","pan":70,"volume_db":-0.0},
            {"do":"set_strip","track":"Stereo Out","pan_by":20}
        ]),
    )
    .unwrap();
    assert_eq!(r["done"][1]["pan"], 90.);
    assert_eq!(r["done"][0]["volume_db"].to_string(), "0.0");
    assert_eq!(
        read(&mut d, &mut s, json!({"kind":"strip","track":"Stereo Out"}))["pan"],
        90.
    );
}

#[test]
fn deleting_a_range_keeps_a_musicians_point_at_the_excluded_end() {
    let (mut d, mut s) = setup();
    let of = Automated::Pan(TrackId::OUTPUT);
    s.edit(|e| e.add_points(of, &[(0, 0.5), (4 * BEAT, 0.5)]).map(drop))
        .unwrap();
    let target = json!({"track":"Stereo Out","control":"pan"});
    let r = run(
        &mut d,
        &mut s,
        json!([
            {"do":"delete_automation","target":target,"from":"1","to":"2"},
            {"do":"delete_automation","target":target}
        ]),
    )
    .unwrap();
    assert_eq!(r["done"][0]["points_on_curve"], 1);
    assert_eq!(r["done"][1]["points_on_curve"], 0);
}

#[test]
fn sends_by_position_are_absolute_and_an_open_send_rejects_feedback() {
    let (mut d, mut s) = setup();
    let r = run(
        &mut d,
        &mut s,
        json!([
            {"do":"add_track","kind":"bus","name":"A"},
            {"do":"add_track","kind":"bus","name":"B"},
            {"do":"add_track","kind":"bus","name":"C"},
            {"do":"add_send","track":"A","to":"C","level_db":-9},
            {"do":"add_send","track":"B","to":"C","level_db":-15},
            {"do":"set_send","send":"b1","tracks":["B","A"],"level_db":-6},
            {"do":"set_send","send":"b1","to":"B"}
        ]),
    )
    .unwrap();
    assert_eq!(r["done"][5]["level_db"], json!({"b1":-6.,"b2":-6.}));
    let why = refused(
        &mut d,
        &mut s,
        json!([{"do":"set_send","send":"b2","to":"A"}]),
    );
    assert!(why.contains("feedback"), "{why}");
}

#[test]
fn silence_is_no_distance_for_a_group() {
    let (mut d, mut s) = setup();
    let r = run(
        &mut d,
        &mut s,
        json!([
            {"do":"add_track","kind":"audio","name":"A"},
            {"do":"add_track","kind":"audio","name":"B"},
            {"do":"add_track","kind":"bus","name":"Room"},
            {"do":"set_strip","track":"A","volume_db":-10},
            {"do":"add_send","track":"A","to":"Room"},
            {"do":"add_send","track":"B","to":"Room","level_db":-20},
            {"do":"add_group","name":"Kit","tracks":["A","B"],"settings":{"send_1":true}},
            {"do":"set_strip","track":"A","volume_db":-96},
            {"do":"set_strip","track":"B","volume_db":-20,"alone":true},
            {"do":"set_strip","track":"A","volume_db":-12},
            {"do":"set_send","send":"b1","level_db":-12},
            {"do":"set_strip","track":"A","volume_db":-90,"alone":true},
            {"do":"set_strip","track":"A","volume_by_db":-10}
        ]),
    )
    .unwrap();
    let rows = &r["done"];
    assert_eq!(rows[7]["volume_db"], json!({"t1":-96.,"t2":-96.}));
    // B would be at +6 dB if the way were counted from silence.
    assert_eq!(rows[9]["volume_db"], -12.);
    assert_eq!(rows[9]["moved_with"], json!([]));
    assert_eq!(rows[10]["level_db"], -12.);
    // A nudge into the end takes the others only as far as it went.
    assert_eq!(rows[12]["volume_db"], json!({"t1":-96.,"t2":-26.}));
}

#[test]
fn deleting_all_of_a_curve_releases_every_control() {
    let (mut d, mut s) = setup();
    run(
        &mut d,
        &mut s,
        json!([
            {"do":"add_track","kind":"instrument","instrument":"Synth","name":"A"},
            {"do":"add_track","kind":"bus","name":"Room"},
            {"do":"add_send","track":"A","to":"Room","level_db":-20},
            {"do":"add_effect","track":"A","effect":"Compressor"}
        ]),
    )
    .unwrap();
    for (target, value, shown) in [
        (
            json!({"track":"A","control":"pan"}),
            json!(40),
            r#""pan":40.0"#,
        ),
        (
            json!({"track":"A","control":"mute"}),
            json!(true),
            r#""muted":true"#,
        ),
        (json!({"send":"b1"}), json!(-7), r#""level_db":-7.0"#),
        (
            json!({"slot":"s2","knob":"Threshold"}),
            json!(-31),
            "−31 dB",
        ),
    ] {
        run(&mut d, &mut s, json!([{"do":"write_automation","target":target,"from":"1","to":"2","hold":value,"keep_last":true}])).unwrap();
        let before = s.project().clone();
        let delete = json!([{"do":"delete_automation","target":target,"from":"1","to":"3"}]);
        let r = run(&mut d, &mut s, delete).unwrap();
        assert_eq!(r["done"][0]["points_on_curve"], 0);
        let strip = read(&mut d, &mut s, json!({"kind":"strip","track":"A"})).to_string();
        let knobs = read(&mut d, &mut s, json!({"kind":"knobs","track":"A"})).to_string();
        assert!((strip + &knobs).contains(shown), "{shown}");
        d.undo(&mut s, r["step"].as_u64().unwrap()).unwrap();
        assert_eq!(s.project(), &before);
        run(
            &mut d,
            &mut s,
            json!([{"do":"delete_automation","target":target}]),
        )
        .unwrap();
    }
    // The return at the end of the same range is drawn again by the deletion.
    let target = json!({"track":"A","control":"volume"});
    let r = run(
        &mut d,
        &mut s,
        json!([
            {"do":"write_automation","target":target,"from":"1","to":"2","line":[-3,-96]},
            {"do":"delete_automation","target":target,"from":"1","to":"2"}
        ]),
    )
    .unwrap();
    assert_eq!(r["done"][1]["points_on_curve"], 0);
}

#[test]
fn a_ride_away_from_the_start_can_be_found_and_erased_exactly() {
    let (mut d, mut s) = setup();
    let volume = json!({"track":"V","control":"volume"});
    run(&mut d,&mut s,json!([
        {"do":"add_track","kind":"audio","name":"V"},
        {"do":"set_strip","track":"V","volume_db":-7},
        {"do":"write_automation","target":volume,"from":"2","to":"4","line":[-20,0]},
        {"do":"write_automation","target":{"track":"V","control":"pan"},"from":"3","to":"4","hold":30}
    ])).unwrap();
    for view in [
        d.look(&s, &Pointing::default()),
        read(&mut d, &mut s, json!({"kind":"project"})),
    ] {
        let strip = &view["tracks"][0];
        assert_eq!(strip["automated"], json!(["volume", "pan"]));
        assert!(strip.get("automation").is_none());
        assert!(view["tracks"][1].get("automated").is_none());
    }
    let pages = read(&mut d, &mut s, json!({"kind":"automation"}));
    let lanes = pages["items"].as_array().unwrap();
    assert_eq!(lanes.len(), 2);
    assert_eq!(lanes[0]["track"], "t1");
    assert_eq!(lanes[0]["control"], "volume");
    assert_eq!(lanes[0]["points"], 5);
    assert!(lanes[0]["from"].as_str().unwrap().starts_with("1."));
    assert_eq!(lanes[0]["to"], "4");
    let change = json!([{"do":"set_strip","track":"V","volume_db":-3}]);
    assert!(refused(&mut d, &mut s, change.clone()).contains("delete_automation"));
    let r = run(
        &mut d,
        &mut s,
        json!([{"do":"delete_automation","target":volume,"from":"2","to":"4"}]),
    )
    .unwrap();
    assert_eq!(r["done"][0]["points_on_curve"], 0);
    let v = read(&mut d, &mut s, json!({"kind":"strip","track":"V"}));
    assert_eq!(v["automated"], json!(["pan"]));
    assert_eq!(v["volume_db"], -7.);
    run(&mut d, &mut s, change).unwrap();
    run(
        &mut d,
        &mut s,
        json!([{"do":"set_strip","track":"V","automation":false}]),
    )
    .unwrap();
    let v = read(&mut d, &mut s, json!({"kind":"strip","track":"V"}));
    assert_eq!(v["automation"], false);
    assert!(v.get("automated").is_none());
}

#[test]
fn the_song_pages_curves_instead_of_points() {
    let (mut d, mut s) = setup();
    s.edit(|e| {
        for i in 0..101 {
            let id = e.add_track(moss_project_model::TrackKind::Audio, &i.to_string(), None)?;
            e.add_points(Automated::Volume(id), &[(0, -6.), (BEAT, -3.)])?;
        }
        Ok(())
    })
    .unwrap();
    let page = read(&mut d, &mut s, json!({"kind":"automation"}));
    assert_eq!(page["items"].as_array().unwrap().len(), 100);
    assert_eq!(page["more"], 1);
    let last = read(
        &mut d,
        &mut s,
        json!({"kind":"automation","skip":page["skip"]}),
    );
    assert_eq!(last["items"].as_array().unwrap().len(), 1);
    assert_eq!(last["items"][0]["points"], 2);
}

#[test]
fn built_ins_can_be_looked_up_before_insertion() {
    let (mut d, mut s) = setup();
    let eq = read(&mut d, &mut s, json!({"kind":"knobs","slot":"EQ"}));
    let on = ["Off", "On", "On", "On", "On", "On", "On", "Off"];
    assert_eq!(eq["items"][0], json!(["Band 1–8 On", ["Off", "On"], on]));
    let frequency = json!([30., 100., 250., 600., 1500., 3500., 8000., 18000.]);
    assert_eq!(
        eq["items"][2],
        json!(["Band 1–8 Frequency", [20., 20000.], frequency, "Hz"])
    );
    assert_eq!(
        eq["items"][7],
        json!(["Band 1–8 Range", [-24., 24.], 0., "dB"])
    );
    assert!(eq.to_string().len() < 1700);
    for name in ["Synth", "Arpeggiator"] {
        for kind in ["knobs", "presets"] {
            let r = read(&mut d, &mut s, json!({"kind":kind,"slot":name}));
            assert!(!r["items"].as_array().unwrap().is_empty());
        }
    }
    for (effect, hint, want) in [
        ("EQ", "Low Cut", "Band 1 On"),
        ("EQ", "Highpass", "Band 1 On"),
        ("EQ", "Low Pass", "Band 8 On"),
        ("EQ", "High-Pass Frequency", "Band 1 Frequency"),
        ("EQ", "Lowpass Freq", "Band 8 Frequency"),
        ("EQ", "High Shelf Gain", "Band 7 Gain"),
        ("Compressor", "Makeup", "Makeup Gain"),
        ("Limiter", "Gain", "Input Gain"),
        ("Reverb", "Predelay", "Pre-Delay"),
        ("Compressor", "Treshold", "Threshold"),
    ] {
        let why = refused(
            &mut d,
            &mut s,
            json!([{"do":"add_effect","track":"Stereo Out","effect":effect,"knobs":{(hint):"On"}}]),
        );
        assert!(why.contains(&format!("Try “{want}”")), "{why}");
    }
    run(
        &mut d,
        &mut s,
        json!([{"do":"add_effect","track":"Stereo Out","effect":"Limiter"}]),
    )
    .unwrap();
    for name in ["Limiter", "s1"] {
        let r = read(&mut d, &mut s, json!({"kind":"knobs","slot":name}));
        assert!(r["ceiling"].as_str().unwrap().contains("dB"));
    }
}

#[test]
fn an_agent_reads_the_song_while_somebody_tries_a_preset() {
    use moss_project_session::{Effect, FactoryDevice};
    let (mut d, mut s) = setup();
    let device = FactoryDevice::Fx(Effect::Gain);
    let slot = support::insert_preset_device(&mut s, device);
    s.turn_knobs(slot, &[(0, Some(-24.))]).unwrap();
    s.save_instrument_preset(slot, "Quiet", "", None, false)
        .unwrap();
    let quiet = s.instrument_presets().named(device, "Quiet").unwrap();
    s.turn_knobs(slot, &[(0, Some(-3.))]).unwrap();
    s.try_preset(slot, Some(&quiet)).unwrap();
    assert_eq!(s.knob(slot, 0), Some(-24.));
    let track = read(&mut d, &mut s, json!({"kind":"knobs","track":"Gain"}));
    let slot = &track["items"][0]["slot"];
    let knobs = read(&mut d, &mut s, json!({"kind":"knobs","slot":slot}));
    let gain = &knobs["items"][0];
    assert_eq!((&gain["value"], &gain["fixed"]), (&json!(-3.), &json!(-3.)));
}

#[test]
fn replacing_an_insert_keeps_or_reports_its_key() {
    let (mut d, mut s) = setup();
    run(
        &mut d,
        &mut s,
        json!([
            {"do":"add_track","kind":"audio","name":"Key"},
            {"do":"add_track","kind":"audio","name":"Pad"},
            {"do":"add_effect","track":"Pad","effect":"Compressor"},
            {"do":"set_effect","slot":"s1","side_chain":"Key"},
            {"do":"replace_effect","slot":"s1","effect":"Gate"}
        ]),
    )
    .unwrap();
    let r = read(&mut d, &mut s, json!({"kind":"knobs","track":"Pad"}));
    assert_eq!(r["items"][0]["side_chain"], "t1");
    let r = run(
        &mut d,
        &mut s,
        json!([{"do":"replace_effect","slot":"s2","effect":"Reverb"}]),
    )
    .unwrap();
    assert_eq!(
        r["done"][0]["lost_side_chains"],
        json!([{"track":"t2","slot":"s2","from":"t1"}])
    );
}

#[test]
fn deleting_a_stack_lists_all_its_tracks() {
    for kind in ["folder", "summing"] {
        let (mut d, mut s) = setup();
        let r = run(
            &mut d,
            &mut s,
            json!([
                {"do":"add_track","kind":"audio","name":"A"},
                {"do":"add_track","kind":"audio","name":"B"},
                {"do":"create_track_stack","tracks":["A","B"],"name":"F","kind":kind},
                {"do":"delete_track","track":"F"}
            ]),
        )
        .unwrap();
        assert_eq!(r["done"][3]["tracks"], json!(["t3", "t1", "t2"]));
    }
    assert!(
        find("delete_track")[0]
            .about()
            .contains("flatten_track_stack")
    );
}

#[test]
fn slice_zone_returns_playable_keys_and_rejects_overflow_before_editing() {
    let (mut d, mut s) = sampler();
    let why = refused(
        &mut d,
        &mut s,
        json!([{"do":"slice_zone","zone":"z1","by":"equal","first":"G8","count":3}]),
    );
    assert!(why.contains("1 slice fits"), "{why}");
    for bad in [
        json!({"by":"equal","count":1}),
        json!({"by":"beats","division":"1/3"}),
        json!({"by":"frames","frames":[999999]}),
        json!({"by":"equal","count":3,"mapping":"random"}),
    ] {
        let mut action = bad;
        action["do"] = json!("slice_zone");
        action["zone"] = json!("z1");
        refused(&mut d, &mut s, json!([action]));
    }
    let result = run(
        &mut d,
        &mut s,
        json!([{"do":"slice_zone","zone":"z2","by":"equal","count":3,"mapping":"white"}]),
    )
    .unwrap();
    let slices = &result["done"][0]["slices"];
    assert_eq!(slices[1]["key"], "D1");
    assert_eq!(slices[1]["start"], 96000);
    assert_eq!(slices[1]["end"], 192000);
    let id = &slices[1]["id"];
    let result = run(
        &mut d,
        &mut s,
        json!([
            {"do":"set_zone","zone":id,"key":"C1"},
            {"do":"set_zone","zone":id,"border_frame":97000},
            {"do":"set_zone","zone":id,"join_left":true}
        ]),
    )
    .unwrap();
    assert_eq!(result["done"][0]["slices"][0]["key"], "D1");
    assert_eq!(result["done"][1]["slices"][0]["end"], 97000);
    assert_eq!(result["done"][2]["slices"][0]["end"], 192000);
}

#[test]
fn slice_zone_requires_first_to_share_keys() {
    let (mut d, mut s) = sampler();
    run(
        &mut d,
        &mut s,
        json!([
            {"do":"set_effect","slot":"s1","knobs":{"Mode":"Classic"}},
            {"do":"set_zone","zone":"z1","end_seconds":0.5,"keys":["C1","G8"]}
        ]),
    )
    .unwrap();
    let before = s.editor().document().clone();
    let mut cut = json!([{"do":"slice_zone","zone":"z2","by":"equal","count":2}]);
    let error = format!("{:?}", run(&mut d, &mut s, cut.clone()).unwrap_err());
    for word in ["first", "remap", "remove"] {
        assert!(error.contains(word), "{error}");
    }
    assert_eq!(s.editor().document(), &before);
    cut[0]["first"] = json!("C1");
    let reply = run(&mut d, &mut s, cut).unwrap();
    assert_eq!(reply["done"][0]["shares_keys_with_other_samples"], true);
}

#[test]
fn slice_zone_without_a_first_key_stays_off_other_samples() {
    let (mut d, mut s) = sampler();
    // Apart from each other, so they are not slices of one set.
    let apart = json!([
        {"do":"set_effect","slot":"s1","knobs":{"Mode":"Classic"}},
        {"do":"set_zone","zone":"z1","end_seconds":0.5,"root":"D1","keys":["D1","D1"]},
        {"do":"slice_zone","zone":"z2","by":"equal","count":3}
    ]);
    let reply = run(&mut d, &mut s, apart).unwrap();
    let reply = &reply["done"][2];
    assert_eq!(reply["slices"][0]["key"], "D#1");
    assert!(reply["shares_keys_with_other_samples"].is_null());
    let z2 = &reply["slices"][0]["id"];
    let mut slice = |action: Value| {
        let mut action = action;
        action["do"] = json!("slice_zone");
        action["zone"] = z2.clone();
        run(&mut d, &mut s, json!([action]))
    };
    // What cannot be cut is refused and not left out.
    for (action, why) in [
        (json!({"by":"frames","frames":[60000,60010]}), "1 ms"),
        (json!({"by":"frames","frames":[48001]}), "1 ms"),
    ] {
        let refusal = format!("{:?}", slice(action).unwrap_err());
        assert!(refusal.contains(why), "{refusal}");
    }
    let reply = slice(json!({"by":"equal","count":2,"first":"D1"})).unwrap();
    assert_eq!(reply["done"][0]["shares_keys_with_other_samples"], true);
}

#[test]
fn insert_frame_keeps_the_original_key_when_a_free_pair_starts_elsewhere() {
    let (mut d, mut s) = sampler();
    let reply = run(
        &mut d,
        &mut s,
        json!([
            {"do":"set_effect","slot":"s1","knobs":{"Mode":"Classic"}},
            {"do":"set_zone","zone":"z1","end_seconds":0.5,"root":"D3","keys":["D3","D3"]},
            {"do":"set_zone","zone":"z2","insert_frame":60000}
        ]),
    )
    .unwrap();
    let slices = &reply["done"][2]["slices"];
    assert_eq!(slices[0]["key"], "C#3");
    assert_eq!(slices[1]["key"], "D#3");
}

#[test]
fn duplicate_frames_need_only_one_free_key_per_piece() {
    let (mut d, mut s) = sampler();
    let reply = run(
        &mut d,
        &mut s,
        json!([
            {"do":"set_effect","slot":"s1","knobs":{"Mode":"Classic"}},
            {"do":"set_zone","zone":"z1","end_seconds":0.5,"keys":["D1","G8"]},
            {"do":"slice_zone","zone":"z2","by":"frames","frames":[60000,60000]}
        ]),
    )
    .unwrap();
    let slices = &reply["done"][2]["slices"];
    assert_eq!(slices[0]["key"], "C1");
    assert_eq!(slices[1]["key"], "C#1");
}
