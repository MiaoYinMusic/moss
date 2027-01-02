//! What an agent does with an EQ: bands, presets and a Threshold from the sound.
#[path = "../../project-session/tests/support.rs"]
mod support;

use std::time::Duration;

use moss_actions::{ActionRunner, Outcome, Pointing, Problem, Request};
use moss_project_model::{Automated, ChangeId};
use moss_project_session::{Effect, EqBand, Format};
use serde_json::{Value, json};
use support::Rig;

fn act(d: &mut ActionRunner, s: &mut Rig, actions: Value) -> Result<Value, Problem> {
    let request: Request =
        serde_json::from_value(json!({"label":"Clean the voice","actions":actions})).unwrap();
    for () in support::attempts() {
        match d.perform(s, &Pointing::default(), &request)? {
            Outcome::Done(answer) => return Ok(answer),
            Outcome::NotYet(_) => s.tick(),
        };
        std::thread::sleep(Duration::from_millis(2));
    }
    panic!("the request stalled")
}

fn read(d: &mut ActionRunner, s: &mut Rig, what: Value) -> Value {
    let answer = d.read(s, &Pointing::default(), what);
    answer.unwrap_or_else(|e| panic!("{}", e.text))
}

/// A track with an EQ in slot s1.
fn track_with_eq() -> (ActionRunner, Rig) {
    let (mut d, mut s) = (ActionRunner::new("Band"), Rig::new("Anna"));
    let track = json!([
        {"do":"add_track","kind":"audio","name":"Voice"},
        {"do":"add_effect","track":"Voice","effect":"EQ"}
    ]);
    act(&mut d, &mut s, track).unwrap();
    (d, s)
}

/// A voice of two tones, 282 and 3000 Hz, with an EQ in slot s1.
fn voice() -> (ActionRunner, Rig) {
    let (mut d, mut s) = (ActionRunner::new("Band"), Rig::new("Anna"));
    let samples: Vec<f32> = (0..8 * 48_000)
        .map(|i| {
            let tone = |hz: f32| (std::f32::consts::TAU * hz * (i % 48_000) as f32 / 48_000.).sin();
            0.25 * tone(282.) + 0.1 * tone(3000.)
        })
        .collect();
    let path = s.folder().join("Voice.wav");
    moss_media_files::write_wav(&path, &samples, 48_000., 1, Format::Float32).unwrap();
    let import = json!([{"do":"import_audio","path":path,"at":"1"}]);
    let job = act(&mut d, &mut s, import).unwrap()["job"].as_u64();
    support::wait_for_message([&mut s], "the voice is there", |[s]| {
        d.job(s, job.unwrap()).unwrap()["finished"] == true
    });
    act(
        &mut d,
        &mut s,
        json!([{"do":"add_effect","track":"t1","effect":"EQ"}]),
    )
    .unwrap();
    (d, s)
}

#[test]
fn an_agent_adds_a_band_without_asking_which_one_is_free() {
    let (mut d, mut s) = track_with_eq();
    let slot = s.project().slots(s.project().tracks_in_order()[0].id)[0].id;
    let answer = act(
        &mut d,
        &mut s,
        json!([
            {"do":"add_eq_band","slot":"s1","knobs":{"Type":"Notch","Frequency":"50 Hz","Q":30}},
            {"do":"add_eq_band","slot":"s1","knobs":{"frequency":"3 kHz","Range":-6,"Channels":"Mid"}},
            {"do":"add_eq_band","slot":"s1","knobs":{"Type":"Low Cut","Frequency":90,"Slope":"18 dB/oct"}}
        ]),
    )
    .unwrap();
    let bands: Vec<_> = (0..3).map(|i| answer["done"][i]["band"].clone()).collect();
    assert_eq!(bands, [3, 4, 1]);
    let notch = &answer["done"][0]["knobs"];
    assert_eq!(notch["Band 3 Type"], "Notch");
    assert_eq!(notch["Band 3 Frequency"], "50 Hz");
    let value = |s: &Rig, id| s.project().slot(slot).unwrap().knobs[&id];
    let bell = EqBand::of(4);
    assert_eq!(value(&s, bell.range), -6.);
    assert_eq!(value(&s, bell.q), 1.);
    assert_eq!(value(&s, bell.channels), 3.);
    assert_eq!(answer["done"][2]["knobs"]["Band 1 Slope"], "18 dB/oct");

    let before = s.editor().document().clone();
    let mut refuse = |action: Value, why: &str| {
        let error = act(&mut d, &mut s, json!([action])).unwrap_err().text;
        assert!(error.contains(why) && !error.contains("Band 3"), "{error}");
    };
    refuse(
        json!({"do":"add_eq_band","slot":"s1","knobs":{"Frequence":90}}),
        "“Frequency”",
    );
    refuse(
        json!({"do":"add_eq_band","slot":"s1","knobs":{"Type":"Comb"}}),
        "High Shelf/Low Cut",
    );
    refuse(
        json!({"do":"add_eq_band","slot":"s1","knobs":{}}),
        "Give the knobs",
    );
    refuse(
        json!({"do":"add_eq_band","slot":"s1","knobs":{"Q":1,"q":5,"Gain":3}}),
        "“Q” and “q” are the same knob",
    );
    assert_eq!(s.editor().document(), &before);
}

#[test]
fn an_agent_loads_a_preset_by_what_it_is_good_for() {
    let (mut d, mut s) = track_with_eq();
    for slot in ["EQ", "s1"] {
        let presets = read(&mut d, &mut s, json!({"kind":"presets","slot":slot}));
        let presets = presets["items"].as_array().unwrap();
        assert_eq!(presets.len(), Effect::Eq.presets().len());
        for preset in presets {
            assert!(!preset["good_for"].as_str().unwrap().is_empty(), "{preset}");
        }
    }
    let synth = read(&mut d, &mut s, json!({"kind":"presets","slot":"Synth"}));
    let synth = synth["items"].as_array().unwrap();
    assert!(synth.iter().all(|preset| preset["good_for"].is_null()));

    let answer = act(
        &mut d,
        &mut s,
        json!([{"do":"set_effect","slot":"s1","preset":"vocal clear","knobs":{"Output Gain":-1}}]),
    )
    .unwrap();
    let knobs = &answer["done"][0]["knobs"]["s1"];
    assert_eq!(knobs["Band 1 On"]["text"], "On");
    assert_eq!(knobs["Output Gain"]["fixed"], -1.);
    // The other bands stand where they usually are, and nobody needs to hear that.
    assert_eq!(knobs["Band 5 Gain"], Value::Null);
    let text = answer.to_string();
    assert!(text.len() < 1500, "{} characters: {text}", text.len());

    // The short summary names the preset, and only what differs from it.
    let summary = read(&mut d, &mut s, json!({"kind":"knobs","track":"t1"}));
    let eq = &summary["items"][0];
    assert_eq!(eq["preset"], "Vocal Clear");
    assert_eq!(eq["knobs"], json!({"Output Gain":"−1 dB"}));

    d.undo(&mut s, answer["step"].as_u64().unwrap()).unwrap();
    let summary = read(&mut d, &mut s, json!({"kind":"knobs","track":"t1"}));
    assert_eq!(summary["items"][0]["knobs"], json!({}));
    let none = json!([{"do":"add_effect","track":"t1","effect":"Gain","preset":"Loud"}]);
    let error = act(&mut d, &mut s, none).unwrap_err().text;
    assert!(error.contains("no preset named “Loud”"), "{error}");
    assert!(error.contains("“Headroom”"), "{error}");
}

/// It listened for three seconds, and then the band had heard nothing or did not move.
#[test]
fn a_threshold_that_moves_nothing_is_refused_at_once() {
    for (knobs, also, why) in [
        (json!({"Band 4 On":"Off"}), None, "Turn the band on first."),
        (
            json!({"Band 4 Type":"Notch"}),
            None,
            "Choose a bell or a shelf.",
        ),
        (
            json!({}),
            Some(
                json!({"do":"write_automation","target":{"slot":"s1","knob":"Band 4 Threshold"},
                "from":"1","to":"9","hold":-3,"keep_last":true}),
            ),
            "A curve moves this Threshold.",
        ),
        (
            json!({}),
            Some(json!({"do":"set_effect","slot":"s1","bypass":true})),
            "The EQ is off.",
        ),
        (
            json!({"Amount":0}),
            None,
            "Amount is 0 %, so no band follows the sound. Turn it up first.",
        ),
    ] {
        let (mut d, mut s) = track_with_eq();
        let mut all = json!({"Band 4 Frequency":3000,"Band 4 Range":-8});
        let given = knobs.as_object().unwrap().clone();
        all.as_object_mut().unwrap().extend(given);
        let mut actions = vec![json!({"do":"set_effect","slot":"s1","knobs":all})];
        actions.extend(also);
        act(&mut d, &mut s, Value::Array(actions)).unwrap();
        let listen = json!([{"do":"set_threshold_from_sound","slot":"s1","band":4}]);
        let error = act(&mut d, &mut s, listen).unwrap_err().text;
        assert!(error.contains(why), "{error}");
    }
}

#[test]
fn an_agent_sets_a_threshold_from_the_sound() {
    let (mut d, mut s) = voice();
    let listen = json!([{"do":"set_threshold_from_sound","slot":"s1","band":4}]);
    let error = act(&mut d, &mut s, listen.clone()).unwrap_err().text;
    assert!(error.contains("Give Band 4 a Range first."), "{error}");
    let range = json!({"Band 4 Frequency":3000,"Band 4 Range":-4,"Amount":200});
    act(
        &mut d,
        &mut s,
        json!([{"do":"set_effect","slot":"s1","knobs":range}]),
    )
    .unwrap();
    let error = act(&mut d, &mut s, listen.clone()).unwrap_err().text;
    assert!(error.contains("Play the part first."), "{error}");

    s.play();
    s.play_for(Duration::from_millis(500));
    let job = act(&mut d, &mut s, listen.clone()).unwrap()["job"].as_u64();
    let job = job.unwrap();
    for _ in 0..20 {
        s.play_for(Duration::from_millis(100));
        assert_eq!(d.job(&mut s, job).unwrap()["finished"], false);
    }
    for _ in 0..12 {
        s.play_for(Duration::from_millis(100));
        d.job(&mut s, job).unwrap();
    }
    let answer = d.job(&mut s, job).unwrap();
    assert_eq!(answer["finished"], true, "{answer}");
    // Amount doubles the Range to -8 dB, so the Threshold is 12 dB below the -20 dBFS tone.
    let threshold = answer["result"]["threshold_db"].as_f64().unwrap();
    assert!((threshold + 32.).abs() < 1., "{answer}");
    let last = s.history().pop().unwrap();
    assert_eq!(last.author.agent.unwrap().name, "Band");
    assert_eq!(last.label, "Clean the voice");
    let slot = s.project().slots(s.project().tracks_in_order()[0].id)[0].id;
    assert_eq!(s.knob(slot, EqBand::of(4).threshold), Some(threshold));
    s.play_for(Duration::from_millis(500));
    let moved = s.eq_bands(slot).unwrap()[3].1;
    assert!((moved + 8.).abs() < 0.5, "{moved} dB");

    // Behind the end of the voice there is nothing to hear, and nothing changes.
    s.play_from(20 * 4 * moss_project_model::TICKS_PER_QUARTER);
    s.play_for(Duration::from_millis(1500));
    let job = act(&mut d, &mut s, listen).unwrap()["job"].as_u64();
    let before = s.editor().document().clone();
    for _ in 0..35 {
        s.play_for(Duration::from_millis(100));
        d.job(&mut s, job.unwrap()).unwrap();
    }
    let answer = d.job(&mut s, job.unwrap()).unwrap();
    let error = answer["error"].as_str().unwrap();
    assert!(error.contains("heard nothing"), "{error}");
    assert_eq!(s.editor().document(), &before);
}

#[test]
fn a_threshold_job_ends_when_the_song_switches_alternatives() {
    let (mut d, mut s) = voice();
    let slot = s.project().slots(s.project().tracks_in_order()[0].id)[0].id;
    let band = EqBand::of(4);
    s.turn_knobs(
        slot,
        &[(band.frequency, Some(3000.)), (band.range, Some(-8.))],
    )
    .unwrap();
    let other = s.new_alternative("Quiet").unwrap();
    s.turn_knobs(slot, &[(band.threshold, Some(-48.))]).unwrap();
    s.open_alternative(ChangeId::MAIN).unwrap();
    assert_eq!(d.look(&s, &Pointing::default())["alternative"], "Main");

    s.play();
    let listen = json!([{"do":"set_threshold_from_sound","slot":"s1","band":4}]);
    let job = act(&mut d, &mut s, listen).unwrap()["job"]
        .as_u64()
        .unwrap();
    s.play_for(Duration::from_millis(500));
    assert_eq!(d.job(&mut s, job).unwrap()["finished"], false);
    s.open_alternative(other).unwrap();
    let answer = d.job(&mut s, job).unwrap();
    assert_eq!(answer["finished"], true, "{answer}");
    assert!(
        answer["error"]
            .as_str()
            .unwrap()
            .contains("switched alternatives")
    );
    assert_eq!(s.knob(slot, band.threshold), Some(-48.));
    s.open_alternative(ChangeId::MAIN).unwrap();
    assert_eq!(s.knob(slot, band.threshold), Some(-24.));
}

#[test]
fn a_threshold_curve_added_while_listening_prevents_the_write() {
    let (mut d, mut s) = voice();
    let slot = s.project().slots(s.project().tracks_in_order()[0].id)[0].id;
    let band = EqBand::of(4);
    s.turn_knobs(
        slot,
        &[
            (band.frequency, Some(3000.)),
            (band.range, Some(-8.)),
            (band.threshold, Some(-48.)),
        ],
    )
    .unwrap();
    s.play();
    let listen = json!([{"do":"set_threshold_from_sound","slot":"s1","band":4}]);
    let job = act(&mut d, &mut s, listen).unwrap()["job"]
        .as_u64()
        .unwrap();
    s.play_for(Duration::from_millis(500));
    assert_eq!(d.job(&mut s, job).unwrap()["finished"], false);

    let knob = Effect::Eq.parameter(band.threshold).unwrap();
    let of = Automated::Knob(slot, band.threshold);
    s.edit(|e| e.add_points(of, &[(0, knob.to_unit(-5.))]))
        .unwrap();
    for _ in 0..27 {
        s.play_for(Duration::from_millis(100));
        d.job(&mut s, job).unwrap();
    }
    let answer = d.job(&mut s, job).unwrap();
    assert_eq!(answer["finished"], true, "{answer}");
    assert_eq!(
        answer["error"],
        "A curve moves this Threshold. Delete the curve first."
    );
    assert_eq!(s.project().slot(slot).unwrap().knobs[&band.threshold], -48.);
}
