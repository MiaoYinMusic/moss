//! The Wave Synth for agents. It has a file of its own because its switch is for the whole
//! process, and all other tests see Moss without it.

#[path = "../../project-session/tests/support.rs"]
mod support;

use moss_actions::{ActionRunner, Outcome, Pointing, Problem, Request};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use support::Rig;

fn act(d: &mut ActionRunner, s: &mut Rig, action: Value) -> Result<Value, Problem> {
    let request: Request =
        serde_json::from_value(json!({"label":"Test","actions":[action]})).unwrap();
    for () in support::attempts() {
        match d.perform(s, &Pointing::default(), &request)? {
            Outcome::Done(answer) => return Ok(answer["done"][0].clone()),
            Outcome::NotYet(_) => s.tick(),
        };
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    panic!("the request stalled")
}

#[test]
fn an_agent_sets_tables_and_modulations_by_their_names() {
    let (mut d, mut s) = (ActionRunner::new("Band"), Rig::new("Anna"));
    let add = json!({"do":"add_track","kind":"instrument","instrument":"Wave Synth","name":"Lead"});
    let refused = act(&mut d, &mut s, add.clone()).unwrap_err().text;
    assert!(
        refused.contains("Choose Synth, Drums or Sampler."),
        "{refused}"
    );

    moss_project_session::offer_wave_synth();
    let slot = act(&mut d, &mut s, add).unwrap()["slot"].clone();
    let slot = slot.as_str().unwrap();
    let mut set = |knobs: Value| {
        let action = json!({"do":"set_effect","slot":slot,"knobs":knobs});
        act(&mut d, &mut s, action)
    };
    let answer = set(json!({
        "Osc A Table": "Glass",
        "Osc A Fine": "-3.5 ct",
        "LFO 1 to Filter Cutoff": 40,
        "lfo 1 to filter cutoff via": "Mod Wheel",
    }))
    .unwrap();
    // Only these four, and not the thousands of others.
    let knobs = answer["knobs"][slot].as_object().unwrap();
    let texts: BTreeMap<_, _> = (knobs.iter())
        .map(|(name, knob)| (name.as_str(), knob["text"].as_str().unwrap()))
        .collect();
    let wanted = [
        ("Osc A Table", "Glass"),
        ("Osc A Fine", "−3.5 ct"),
        ("LFO 1 to Filter Cutoff", "40 %"),
        ("LFO 1 to Filter Cutoff Via", "Mod Wheel"),
    ];
    assert_eq!(texts, BTreeMap::from(wanted));
    // A list has more positions than items, but only a newer Moss knows what is there.
    for value in [json!("Gravel"), json!(100)] {
        let refused = set(json!({ "Osc A Table": value })).unwrap_err().text;
        assert!(refused.contains("Glass"), "{refused}");
    }
}
