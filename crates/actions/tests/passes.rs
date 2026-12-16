//! Several microphones of one performance on tracks with Quantize Locked: whatever an agent
//! does to one of them, they stay together, or nothing changes.
#[path = "../../session/tests/support.rs"]
mod support;

use moss_actions::{Desk, Outcome, Pointing, Problem, Request};
use moss_model::{Choice, Clip, FlexMap};
use serde_json::{Value, json};
use support::Rig;

const HITS: [usize; 8] = [
    360, 24_700, 47_300, 73_000, 97_100, 119_000, 145_200, 167_400,
];
/// How loud the same hits are in each microphone.
const LOUDNESS: [f32; 3] = [0.8, 0.4, 0.2];

struct Kit(Desk, Rig);

impl Kit {
    /// Two bars on tracks t1 to t3, which are locked. `late` says by how many frames a
    /// microphone hears everything later.
    fn new(late: [usize; 3]) -> Self {
        let mut kit = Self(Desk::new("Agent"), Rig::new("Anna"));
        kit.record("Mic", late, &["1", "1", "1"], None);
        kit.act(
            json!([{"do":"add_group","name":"Kit","tracks":["t1","t2","t3"],
            "settings":{"quantize_locked":true}}]),
        );
        kit
    }

    /// One more pass, at the same place on the same tracks, packed with the first one.
    fn with_takes() -> Self {
        let mut kit = Self::new([0; 3]);
        kit.record("Other", [90; 3], &["1", "1", "1"], Some(["t1", "t2", "t3"]));
        for pair in [["r1", "r4"], ["r2", "r5"], ["r3", "r6"]] {
            kit.act(json!([{"do":"pack_takes","regions":pair}]));
        }
        kit
    }

    /// As an import of several files, or of one after the other if they go to tracks.
    fn record(&mut self, name: &str, late: [usize; 3], at: &[&str; 3], on: Option<[&str; 3]>) {
        let paths: Vec<_> = (0..3)
            .map(|mic| {
                let mut samples = vec![0f32; 192_000];
                for hit in HITS {
                    for (i, sample) in samples[hit + late[mic]..].iter_mut().take(4800).enumerate()
                    {
                        let i = i as f32;
                        *sample = (i * 0.3).sin() * (-i / 900.).exp() * LOUDNESS[mic];
                    }
                }
                let path = self.1.folder().join(format!("{name} {mic}.wav"));
                let format = moss_session::Format::Float32;
                moss_media::write_wav(&path, &samples, 48000., 1, format).unwrap();
                path
            })
            .collect();
        let requests = match on {
            None => vec![json!({"do":"import_audio","paths":paths,"at":at[0]})],
            Some(tracks) => (0..3)
                .map(|i| json!({"do":"import_audio","path":paths[i],"track":tracks[i],"at":at[i]}))
                .collect(),
        };
        for request in requests {
            let started = self.try_act(json!([request])).unwrap();
            let job = started["job"].as_u64().unwrap();
            let Self(desk, rig) = self;
            support::until([rig], "import", |[r]| {
                desk.job(r, job).unwrap()["finished"] == true
            });
        }
        self.1.until("analysis", |s| {
            s.project().clips().all(|c| {
                let file = s.project().recording(c.source).unwrap().file;
                s.analysis(file).is_some()
            })
        });
        self.0.look(&self.1, &Pointing::default());
    }

    fn try_act(&mut self, actions: Value) -> Result<Value, Problem> {
        let request: Request =
            serde_json::from_value(json!({"label":"Edit","actions":actions})).unwrap();
        for _ in 0..2000 {
            match self
                .0
                .perform(&mut self.1, &Pointing::default(), &request)?
            {
                Outcome::Done(answer) => return Ok(answer),
                Outcome::NotYet(_) => self.1.tick(),
            };
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("the request stalled")
    }

    fn act(&mut self, actions: Value) -> Value {
        let answer = self.try_act(actions.clone());
        answer.unwrap_or_else(|e| panic!("{actions}: {}", e.text))["done"].clone()
    }

    fn refused(&mut self, action: Value, words: &[&str]) {
        let before = self.1.project().clone();
        let error = self.try_act(json!([action])).unwrap_err().text;
        assert_eq!(self.1.project(), &before);
        for word in words {
            assert!(error.contains(word), "“{error}” lacks “{word}”");
        }
    }

    fn check(&mut self) -> Value {
        let check = self
            .0
            .read(&mut self.1, &Pointing::default(), json!({"kind":"check"}));
        check.unwrap()["out_of_step"]["rows"].clone()
    }

    fn maps(&self) -> Vec<FlexMap> {
        let p = self.1.project();
        p.clips().map(|c| p.flex(c.source)).collect()
    }

    /// The left channel of a track alone, as loud as the first microphone.
    fn sound(&mut self, mic: usize, until: &str) -> Vec<f32> {
        let track = format!("t{}", mic + 1);
        let queued = self
            .try_act(json!([{"do":"export","tracks":[track],"from":"1","to":until}]))
            .unwrap();
        let job = queued["job"].as_u64().unwrap();
        let mut file = None;
        let Self(desk, rig) = self;
        support::until([rig], "export", |[r]| {
            let answer = desk.job(r, job).unwrap();
            assert!(answer["error"].is_null(), "{answer}");
            file = answer["result"]["files"][0].as_str().map(str::to_owned);
            answer["finished"] == true
        });
        let mut left = Vec::new();
        moss_session::Session::read_render(std::path::Path::new(&file.unwrap()), |samples, _| {
            left.extend(
                samples
                    .chunks(2)
                    .map(|s| s[0] / LOUDNESS[mic] * LOUDNESS[0]),
            );
            true
        })
        .unwrap();
        left
    }

    /// Whether each microphone sounds as the first one, `late` frames later, all the time.
    fn in_phase(&mut self, until: &str, late: [usize; 3]) -> Result<(), String> {
        let first = self.sound(0, until);
        assert!(first.iter().any(|s| s.abs() > 0.1));
        for (mic, &late) in late.iter().enumerate().skip(1) {
            let other = self.sound(mic, until);
            for (i, (a, b)) in first.iter().zip(&other[late..]).enumerate() {
                if (a - b).abs() > 2e-3 {
                    return Err(format!("microphone {mic}, frame {i}: {a} and {b}"));
                }
            }
        }
        Ok(())
    }
}

/// The first microphone repeats a bar, of which the others have copies.
fn looped() -> Kit {
    let mut kit = Kit::new([0; 3]);
    kit.act(json!([
        {"do":"trim_region","region":"r1","to":"2"},
        {"do":"trim_region","region":"r2","to":"2"},
        {"do":"trim_region","region":"r3","to":"2"},
        {"do":"set_region","regions":"r1","loop_until":"3"},
        {"do":"copy_regions","regions":["r2","r3"],"to":"2"}
    ]));
    kit
}

#[test]
fn the_passes_of_a_loop_belong_to_the_performance() {
    for (action, name) in [
        (json!({"do":"quantize","grid":"1/8"}), "regions"),
        (json!({"do":"swing","grid":"1/8","amount":66}), "regions"),
        (
            json!({"do":"flex_marker","hit":2,"by":"100 ticks"}),
            "region",
        ),
    ] {
        // A copy, the loop itself, and the first bar of another microphone.
        for region in ["r4", "r1", "r3"] {
            let mut kit = looped();
            kit.in_phase("3", [0; 3]).unwrap();
            let mut action = action.clone();
            action[name] = json!(region);
            let answer = kit.act(json!([action]));
            assert_eq!(
                answer[0]["moved_with"].as_array().unwrap().len(),
                4,
                "{answer}"
            );
            let maps = kit.maps();
            assert!(!maps[0].is_empty());
            assert!(maps.iter().all(|map| *map == maps[0]), "{action}: {maps:?}");
            kit.in_phase("3", [0; 3]).unwrap();
            assert_eq!(kit.check(), Value::Null);
        }
    }
}

#[test]
fn a_loop_that_meets_another_moment_of_the_performance_stays_as_it_is() {
    let mut kit = looped();
    kit.act(json!([{"do":"move_regions","regions":["r4"],"to":"2.2"}]));
    for region in ["r1", "r2", "r4"] {
        let words = ["r1", "r4", "loops", "Quantize Locked"];
        kit.refused(
            json!({"do":"quantize","regions":region,"grid":"1/8"}),
            &words,
        );
        kit.refused(
            json!({"do":"flex_marker","region":region,"hit":2,"by":"9 ms"}),
            &words,
        );
    }
}

#[test]
fn aligned_microphones_keep_their_distance() {
    for action in [
        json!({"do":"quantize","regions":"r2","grid":"1/8"}),
        json!({"do":"swing","regions":"r1","grid":"1/8","amount":62}),
        json!({"do":"flex_marker","region":"r3","hit":3,"by":"-90 ticks"}),
    ] {
        // 240 and 1440 frames, and five times as much as is recorded together.
        let mut kit = Kit::new([0; 3]);
        kit.act(json!([
            {"do":"move_regions","regions":"r2","by":"5 ms"},
            {"do":"move_regions","regions":"r3","by":"30 ms"}
        ]));
        kit.in_phase("3", [0, 240, 1440]).unwrap();
        let answer = kit.act(json!([action]));
        assert_eq!(
            answer[0]["moved_with"].as_array().unwrap().len(),
            2,
            "{answer}"
        );
        let maps = kit.maps();
        assert!(!maps[0].is_empty() && maps.iter().all(|map| *map == maps[0]));
        kit.in_phase("3", [0, 240, 1440]).unwrap();
        assert_eq!(kit.check(), Value::Null);
    }
    let mut kit = Kit::new([0; 3]);
    kit.act(json!([{"do":"move_regions","regions":"r2","by":"120 ms"}]));
    let quantize = |region| json!({"do":"quantize","regions":region,"grid":"1/8"});
    kit.refused(quantize("r1"), &["r1", "r2", "120 ms later"]);
    kit.refused(quantize("r2"), &["r1", "r2", "120 ms earlier"]);
}

#[test]
fn a_held_marker_gives_way_to_the_same_hit_of_another_microphone() {
    let late = [0, 189, 96];
    let mut kit = Kit::new(late);
    // The neighbours of the second hit are held where the first microphone has them.
    let answer = kit.act(json!([
        {"do":"flex_marker","region":"r1","hit":2,"by":"-20 ticks"},
        {"do":"flex_marker","region":"r2","frame":HITS[2] + late[1],"by":"-40 ticks"},
        {"do":"flex_marker","region":"r3","frame":HITS[3] + late[2],"by":"15 ticks"},
        {"do":"flex_marker","region":"r1","hit":4,"by":"15 ticks"}
    ]));
    let maps = kit.maps();
    assert!(maps.iter().all(|map| *map == maps[0]), "{answer}");
    // 20 ticks are 500 frames.
    let heard = |hit: usize| maps[0].heard_at(hit as f64).round() as i64 - hit as i64;
    assert!((heard(HITS[1]) + 500).abs() <= 1);
    assert!((heard(HITS[2] + late[1]) + 1000).abs() <= 1);
    // The fourth hit of the first microphone is the one that the third has moved already.
    // It had been pulled along a little, until it got its own marker.
    assert!((heard(HITS[3] + late[2]) - 750).abs() <= 5);
    assert_eq!(heard(HITS[4] + late[2]), 0);
    // The number still means that hit in a later request. Here 5 ticks are 125 frames.
    kit.act(json!([{"do":"flex_marker","region":"r1","hit":4,"by":"5 ticks"}]));
    let maps = kit.maps();
    assert!(maps.iter().all(|map| *map == maps[0]));
    let heard = |hit: usize| maps[0].heard_at(hit as f64).round() as i64 - hit as i64;
    assert!((heard(HITS[3] + late[2]) - 875).abs() <= 5);
    assert!((heard(HITS[2] + late[1]) + 1000).abs() <= 1);
    // A marker that somebody has moved stays, however near it is.
    kit.refused(
        json!({"do":"flex_marker","region":"r3","frame":HITS[1] + late[2],"by":"-60 ticks"}),
        &["further inside"],
    );
}

/// Which take or comp each microphone plays, such as "take 2", and in how many parts.
fn takes(kit: &Kit) -> Vec<(String, usize)> {
    let p = kit.1.project();
    let chosen = p.clips().map(|c: &Clip| {
        let (folder, choice) = (p.takes_of(c).unwrap(), c.chosen.unwrap().choice);
        let take = folder
            .takes
            .iter()
            .position(|t| Choice::Take(t.id) == choice);
        let name = take.map(|i| format!("take {}", i + 1));
        let name = name.unwrap_or_else(|| folder.name_of(choice).to_owned());
        (name, p.sections(c).len())
    });
    chosen.collect()
}

#[test]
fn a_take_is_chosen_for_all_microphones() {
    let mut kit = Kit::with_takes();
    let same = |kit: &Kit, take: &str, parts: usize| {
        assert_eq!(takes(kit), vec![(take.to_owned(), parts); 3]);
    };
    same(&kit, "take 2", 1);
    let answer = kit.act(json!([
        {"do":"quantize","regions":"r1","grid":"1/8"},
        {"do":"choose_take","region":"r2","take":1}
    ]));
    assert_eq!(answer[1]["moved_with"], json!(["r1", "r3"]), "{answer}");
    same(&kit, "take 1", 1);
    kit.in_phase("3", [0; 3]).unwrap();
    // The new take is quantized with the others too.
    kit.act(json!([{"do":"quantize","regions":"r3","grid":"1/8"}]));
    kit.in_phase("3", [0; 3]).unwrap();

    let answer = kit.act(json!([{"do":"comp","region":"r3","parts":[["1.3","2.2",2]]}]));
    assert_eq!(answer[0]["moved_with"], json!(["r1", "r2"]), "{answer}");
    same(&kit, "Comp A", 3);
    kit.in_phase("3", [0; 3]).unwrap();
    // The same comp goes on.
    kit.act(json!([
        {"do":"comp","region":"r1","parts":[["2.3","3",2]]},
        {"do":"comp","region":"r2","parts":[["1","1.2",2]],"new":true}
    ]));
    same(&kit, "Comp B", 5);
    kit.act(json!([{"do":"choose_take","region":"r1","comp":1}]));
    same(&kit, "Comp A", 4);
    kit.in_phase("3", [0; 3]).unwrap();
    assert_eq!(kit.check(), Value::Null);

    // Without the lock each one is free, and the check says so when it is on again.
    kit.act(json!([
        lock(false),
        {"do":"choose_take","region":"r2","take":1},
        lock(true)
    ]));
    assert_eq!(kit.check(), json!([["r1", "r2", "take", "1.3", null]]));
}

fn lock(on: bool) -> Value {
    json!({"do":"set_group","group":"g1","settings":{"quantize_locked":on}})
}

/// The other take got its markers on one microphone alone, and nobody plays it.
#[test]
fn a_comp_brings_the_markers_of_its_takes_together() {
    let mut kit = Kit::with_takes();
    kit.act(json!([
        lock(false),
        {"do":"choose_take","region":"r1","take":1},
        {"do":"quantize","regions":"r1","grid":"1/8"},
        {"do":"choose_take","region":"r1","take":2},
        {"do":"set_strip","track":"t2","flex":"slicing"},
        {"do":"set_strip","track":"t3","flex":"slicing"},
        lock(true)
    ]));
    assert_eq!(kit.check(), Value::Null);
    kit.act(json!([{"do":"comp","region":"r2","parts":[["1.3","2.2",1]]}]));
    assert_eq!(kit.check(), Value::Null);
    kit.in_phase("3", [0; 3]).unwrap();
}

#[test]
fn a_take_that_only_one_microphone_has_is_refused() {
    let mut kit = Kit::with_takes();
    kit.act(json!([{"do":"flatten_takes","regions":"r2"}]));
    kit.refused(
        json!({"do":"choose_take","region":"r1","take":1}),
        &["r1", "r2", "Mic 0", "Quantize Locked"],
    );
    kit.refused(
        json!({"do":"comp","region":"r3","parts":[["1","2",1]]}),
        &["r3", "r2", "Mic 2", "Quantize Locked"],
    );
}

#[test]
fn the_flex_mode_is_one_for_all_locked_tracks() {
    let mut kit = Kit::new([0; 3]);
    kit.act(json!([{"do":"quantize","regions":"r1","grid":"1/8"}]));
    let modes = |kit: &Kit| -> Vec<_> {
        let p = kit.1.project();
        p.clips().map(|c| p.track(c.track).unwrap().flex).collect()
    };
    for mode in ["off", "polyphonic", "slicing"] {
        let answer = kit.act(json!([{"do":"set_strip","track":"t2","flex":mode}]));
        assert!(
            answer[0]["moved_with"].to_string().contains("t1"),
            "{answer}"
        );
        let now = modes(&kit);
        assert!(now.iter().all(|mode| *mode == now[0]), "{mode}: {now:?}");
        assert_eq!(kit.check(), Value::Null);
    }
}

#[test]
fn the_check_finds_what_the_lock_came_too_late_for() {
    let mut kit = Kit::new([0; 3]);
    let lock = |on| json!({"do":"set_group","group":"g1","settings":{"quantize_locked":on}});
    kit.act(json!([
        lock(false),
        {"do":"flex_marker","region":"r2","hit":3,"by":"-40 ticks"},
        lock(true)
    ]));
    // 47300 frames are 1.97 beats, and 40 ticks are 20.8 ms.
    assert_eq!(
        kit.check(),
        json!([["r1", "r2", "markers", "1.2.4.213.0625", 20.8]])
    );
    kit.act(json!([{"do":"reset_flex","regions":"r1"}]));
    assert_eq!(kit.check(), Value::Null);
    kit.act(json!([
        {"do":"quantize","regions":"r1","grid":"1/8"},
        lock(false),
        {"do":"set_strip","track":"t3","flex":"off"},
        lock(true)
    ]));
    let rows = kit.check();
    let row = |i: usize| rows[0][i].as_str().unwrap();
    assert_eq!((row(0), row(1), row(2)), ("r1", "r3", "flex"), "{rows}");
    assert_eq!(rows.as_array().unwrap().len(), 1, "{rows}");
}

#[test]
fn a_hit_number_follows_the_other_microphone_between_requests() {
    let mut kit = Kit::new([0, 189, 96]);
    let before = kit
        .0
        .read(
            &mut kit.1,
            &Pointing::default(),
            json!({"kind":"flex","region":"r1"}),
        )
        .unwrap();
    let earlier = before["hits"][1]["frame"].as_i64().unwrap();
    let other = kit.act(json!([{"do":"flex_marker","region":"r2","hit":2,"by":"-20 ticks"}]));
    let frame = other[0]["frame"].as_i64().unwrap();
    assert_ne!(earlier, frame);
    let moved = kit.act(json!([{"do":"flex_marker","region":"r1","hit":2,"by":"5 ticks"}]));
    assert_eq!(moved[0]["frame"], frame);
    assert_eq!(moved[0]["hit"], 2);
}

#[test]
fn held_hits_keep_their_frames_on_the_locked_pass_and_undo() {
    let mut kit = Kit::new([0, 26, 95]);
    let before = kit.maps();
    let hits = kit
        .0
        .read(
            &mut kit.1,
            &Pointing::default(),
            json!({"kind":"flex","region":"r1"}),
        )
        .unwrap();
    let answer=kit.try_act(json!([{"do":"quantize","regions":"r1","grid":"1/4","strength":80,"choose":{"except":[3,7]}}])).unwrap();
    assert_eq!(answer["done"][0]["moved_with"].as_array().unwrap().len(), 2);
    let maps = kit.maps();
    assert!(maps.iter().all(|m| *m == maps[0]));
    for i in [2, 6] {
        let frame = hits["hits"][i]["frame"].as_f64().unwrap();
        assert_eq!(maps[0].heard_at(frame), frame);
    }
    assert_ne!(maps, before);
    kit.0
        .undo(&mut kit.1, answer["step"].as_u64().unwrap())
        .unwrap();
    assert_eq!(kit.maps(), before);
}
