#[path = "../../session/tests/support.rs"]
mod support;
use moss_actions::{Desk, Outcome, Pointing, Problem, Request, find};
use moss_model::{Automated, TICKS_PER_QUARTER as BEAT, TrackId};
use serde_json::{Value, json};
use support::Rig;

fn run(d: &mut Desk, s: &mut Rig, actions: Value) -> Result<Value, Problem> {
    let request: Request =
        serde_json::from_value(json!({"label":"Mix","actions":actions})).unwrap();
    for _ in 0..2000 {
        match d.perform(s, &Pointing::default(), &request)? {
            Outcome::Done(result) => return Ok(result),
            Outcome::NotYet(_) => s.tick(),
        };
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    panic!("analysis stalled")
}
fn read(d: &mut Desk, s: &Rig, q: Value) -> Value {
    d.read(s, &Pointing::default(), q).unwrap()
}
fn refused(d: &mut Desk, s: &mut Rig, actions: Value) -> String {
    let before = s.editor().document().clone();
    let why = run(d, s, actions).unwrap_err();
    assert_eq!(s.editor().document(), &before);
    why.text
}
fn setup() -> (Desk, Rig) {
    (Desk::new("Band"), Rig::new("Anna"))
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
fn keys() -> (Desk, Rig) {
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
    use moss_model::{ClipTarget, Person, PersonId};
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
        let r = read(&mut d, &s, json!({"kind":"region","region":region}));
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
fn melody() -> (Desk, Rig) {
    let (mut d, mut s) = setup();
    let path = s.folder().join("Melody.wav");
    let samples: Vec<_> = (0..288000)
        .map(|i| {
            let t = i as f64 / 48000. - 4.;
            let envelope = ((t - 0.1).min(1.5 - t) * 80.).clamp(0., 1.);
            (0.4 * envelope * (std::f64::consts::TAU * t * 220.).sin()) as f32
        })
        .collect();
    moss_media::write_wav(&path, &samples, 48000., 1, moss_session::Format::Float32).unwrap();
    s.import_audio(&path, None, 0).unwrap();
    s.until("melody", |s| {
        s.project().clips().len() == 1 && s.jobs().is_empty()
    });
    d.look(&s, &Pointing::default());
    (d, s)
}
fn vocal() -> (Desk, Rig) {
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
fn a_bar_back_uses_the_preceding_meter() {
    let (mut d, mut s) = vocal();
    let q = json!({"kind":"pitches","region":"r1"});
    let before = read(&mut d, &s, q.clone());
    run(
        &mut d,
        &mut s,
        json!([{"do":"move_pitch_notes","region":"r1","numbers":[1],"by":"-1 bar"}]),
    )
    .unwrap();
    let after = read(&mut d, &s, q);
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
fn sampler() -> (Desk, Rig) {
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
    let zones = read(&mut d, &s, json!({"kind":"zones","slot":"s1"}));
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
        for _ in 0..2000 {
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
fn moving_a_plugin_keeps_its_instance_and_refuses_a_change_of_storage() {
    let (mut d, mut s) = setup();
    let a = s
        .edit(|e| e.add_track(moss_model::TrackKind::Instrument, "Keys", None))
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
    let before = read(&mut d, &s, q.clone());
    assert_eq!(before["items"][0]["target"]["slot"], "s1");
    let r = run(
        &mut d,
        &mut s,
        json!([{"do":"move_effect","slot":"s1","position":2}]),
    )
    .unwrap();
    assert_eq!(read(&mut d, &s, q.clone()), before);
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
    assert_eq!(read(&mut d, &s, q), before);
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
    let notes = read(&mut d, &s, json!({"kind":"pitches","region":"r1"}));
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
