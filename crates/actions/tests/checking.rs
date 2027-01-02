//! `read check`: what an arranger looks for before a song is handed over.
#[path = "../../project-session/tests/support.rs"]
mod support;

use moss_actions::{ActionRunner, Outcome, Pointing, Problem, Request};
use moss_project_model::{NewNote, TICKS_PER_QUARTER as BEAT};
use serde_json::{Value, json};
use support::Rig;

struct Band {
    desk: ActionRunner,
    rig: Rig,
}

impl Band {
    fn new() -> Self {
        let (desk, rig) = (ActionRunner::new("Band"), Rig::new("Anna"));
        Self { desk, rig }
    }

    /// With tracks that have a Synth each.
    fn with(tracks: &[&str]) -> Self {
        let mut band = Self::new();
        for name in tracks {
            band.act(
                json!([{"do":"add_track","kind":"instrument","instrument":"Synth","name":name}]),
            );
        }
        band
    }

    fn act(&mut self, actions: Value) -> Value {
        let request: Request =
            serde_json::from_value(json!({"label":"Test","actions":actions})).unwrap();
        for () in support::attempts() {
            let done = self
                .desk
                .perform(&mut self.rig, &Pointing::default(), &request);
            match done.unwrap_or_else(|e| panic!("{}", e.text)) {
                Outcome::Done(answer) => return answer,
                Outcome::NotYet(_) => self.rig.tick(),
            };
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        panic!("the request stalled")
    }

    fn try_read(&mut self, what: Value) -> Result<Value, Problem> {
        self.desk.read(&mut self.rig, &Pointing::default(), what)
    }

    fn check(&mut self) -> Value {
        self.try_read(json!({"kind":"check"})).unwrap()
    }
}

/// Sorted, because the app builds serde_json with an object that keeps its order.
fn keys(answer: &Value) -> Vec<&str> {
    let keys = answer.as_object().unwrap().keys().map(String::as_str);
    let mut keys: Vec<_> = keys
        .filter(|key| !["range", "names_are_data", "remarks"].contains(key))
        .collect();
    keys.sort_unstable();
    keys
}

#[test]
fn a_clean_song_has_no_lists() {
    let mut band = Band::with(&["Pad", "Bass"]);
    band.act(json!([
        {"do":"add_region","track":"Pad","at":"1","length":"2 bars","notes":[["1","2 bars",["C3","E3","G3"],90]]},
        {"do":"add_region","track":"Bass","at":"1","length":"2 bars","notes":[["1","1 bar","C1",90],["2","1 bar","C1",90]]}
    ]));
    let answer = band.check();
    assert_eq!(
        answer,
        json!({"range":["1","3"],"remarks":["Nothing found. Clashes under 1/3 beat or 200 ms are omitted."],"names_are_data":true})
    );
}

#[test]
fn regions_without_notes_and_regions_on_top_of_each_other() {
    let mut band = Band::with(&["Pad", "Bass"]);
    band.act(json!([
        {"do":"add_region","track":"Pad","at":"1","length":"1 bar","notes":[["1","1/4","C3",90]]},
        {"do":"set_region","regions":"r1","loop_until":"4"},
        {"do":"add_region","track":"Pad","at":"3.3","length":"1 bar","notes":[["3.3","1/4","C3",90]]},
        {"do":"add_region","track":"Bass","at":"3","length":"1 bar"},
        {"do":"write_controller","region":"r3","controller":"modulation","from":"3","to":"4","points":[["3",0],["3.3",1]]},
        {"do":"add_region","track":"Bass","at":"5","length":"1 bar"},
        {"do":"add_region","track":"Bass","at":"5.2","length":"1 bar","notes":[["5.2","1/4","C1",90]]},
        {"do":"set_region","regions":"r4","mute":true}
    ]));
    let answer = band.check();
    assert_eq!(
        keys(&answer),
        ["empty_muted_regions", "empty_regions", "overlaps"]
    );
    // The controllers say that there is something to keep.
    let region = json!({"kind":"region","region":"r3"});
    assert_eq!(band.try_read(region).unwrap()["controllers"], 1);
    assert_eq!(answer["empty_regions"]["rows"], json!([["r3", "3", 1]]));
    assert_eq!(
        answer["empty_muted_regions"]["rows"],
        json!([["r4", "5", 0]])
    );
    // The repeats of a loop lie there too, and a muted region disturbs nobody.
    assert_eq!(
        answer["overlaps"],
        json!({"columns":["region","over","from","to"],"rows":[["r2","r1","3.3","4"]]})
    );
    // A trimmed region whose only note lies outside is empty as well.
    band.act(json!([{"do":"trim_region","region":"r2","from":"4","to":"4.3"}]));
    let answer = band.check();
    assert_eq!(
        answer["empty_regions"]["rows"],
        json!([["r3", "3", 1], ["r2", "4", 0]])
    );
}

#[test]
fn sections_that_cut_regions() {
    let mut band = Band::with(&["Pad", "Bass"]);
    band.act(json!([
        {"do":"add_section","name":"A","length":"2 bars"},
        {"do":"add_section","name":"B","length":"2 bars"},
        {"do":"add_region","track":"Pad","at":"1","length":"1 bar","notes":[["1","1/4","C3",90]]},
        {"do":"set_region","regions":"r1","loop_until":"5"},
        {"do":"add_region","track":"Bass","at":"2","length":"2 bars","notes":[["2","1/4","C1",90]]},
        {"do":"add_region","track":"Bass","at":"4","length":"2 bars","notes":[["4","1/4","C1",90]]}
    ]));
    // A loop that begins again at the border is not cut.
    assert_eq!(
        band.check()["cut_by_sections"],
        json!({"columns":["at","section","region"],"rows":[["3","a2","r2"],["5","a2","r3"]]})
    );
}

#[test]
fn notes_that_ring_over_the_end() {
    let mut band = Band::with(&["Pad", "Bass"]);
    band.act(json!([
        {"do":"add_region","track":"Pad","at":"1","length":"1 bar","notes":[
            ["1","1/4","C3",90],["1.4","2 beats","E3",90],["1.2","1 bar","G3",90]]},
        {"do":"copy_regions","regions":"r1","to":"3","times":1,"alias":true},
        {"do":"set_region","regions":"r1","loop_until":"3"}
    ]));
    let answer = band.check();
    assert_eq!(keys(&answer), ["cut_notes"]);
    // In two passes of the loop and in the alias.
    assert_eq!(
        answer["cut_notes"],
        json!({"columns":["at","pitch","region","note","lost","times"],"rows":[
            ["1.2","G3","r1",2,"1 beat",3],
            ["1.4","E3","r1",3,"1 beat",3]
        ]})
    );
    let region = band
        .try_read(json!({"kind":"region","region":"r1"}))
        .unwrap();
    assert_eq!(region["events"][2][2], "E3");

    // A split changes nothing in what is heard. The end of the second part does.
    band.act(json!([
        {"do":"add_region","track":"Bass","at":"1","length":"2 bars","notes":[["1.3","1 bar","C1",90],["2.4","2 beats","D1",90]]},
        {"do":"split_regions","regions":"r3","at":["2"]}
    ]));
    let answer = band.check();
    let rows = answer["cut_notes"]["rows"].as_array().unwrap();
    assert_eq!(rows[2], json!(["2.4", "D1", "r4", 1, "1 beat", 1]));
    assert_eq!(rows.len(), 3, "{answer}");
    // From bar 2 on, the places in the loop and in the alias are told instead.
    let rest = band.try_read(json!({"kind":"check","from":"2"})).unwrap();
    assert_eq!(
        rest["cut_notes"]["rows"][0],
        json!(["2.2", "G3", "r1", 2, "1 beat", 2])
    );

    // A note of which the region shows only the end has no number to read.
    band.act(json!([
        {"do":"delete_regions","regions":["r1","r2","r3","r4"]},
        {"do":"add_region","track":"Bass","at":"1","length":"4 bars","notes":[["1","4 bars","C1",90],["2","1/4","E1",90]]},
        {"do":"trim_region","region":"r5","from":"2","to":"3"}
    ]));
    assert_eq!(
        band.check()["cut_notes"]["rows"],
        json!([["2", "C1", "r5", null, "2 bars", 1]])
    );
}

#[test]
fn a_key_that_goes_on_in_the_next_region_is_not_cut() {
    let mut band = Band::with(&["Pad"]);
    band.act(json!([
        {"do":"add_region","track":"Pad","at":"1","length":"1 bar"},
        {"do":"add_region","track":"Pad","at":"2","length":"1 bar"}
    ]));
    let clips: Vec<_> = band.rig.project().clips().cloned().collect();
    let [left, right] = [0, 4 * BEAT].map(|at| clips.iter().find(|c| c.start == at).unwrap().id);
    // As the recorder writes it: one key goes on for a beat, the other was let go a little late.
    let write = |e: &mut moss_project_model::Editor| {
        for (key, rest, velocity) in [(60, BEAT, 90), (64, BEAT / 4, 0)] {
            let edge = Some(e.new_id());
            for clip in &clips {
                let mut note = NewNote {
                    start: 0,
                    length: 4 * BEAT + rest,
                    key,
                    velocity: 90,
                    hold: Default::default(),
                };
                match clip.id == right {
                    true => {
                        (note.length, note.velocity) = (rest, velocity);
                        note.hold.from = edge;
                    }
                    false => note.hold.to = edge,
                }
                e.add_notes(clip.source, &[note])?;
            }
        }
        e.trim_right(&[(left, 4 * BEAT)])
    };
    band.rig.edit(|e| e.group("Record", write)).unwrap();
    assert!(band.check().get("cut_notes").is_none());
    band.rig.edit(|e| e.mute_clips(&[right], true)).unwrap();
    let rows = band.check()["cut_notes"]["rows"].take();
    assert_eq!(rows.as_array().unwrap().len(), 2, "{rows}");
}

#[test]
fn a_key_that_is_struck_while_it_sounds() {
    let mut band = Band::with(&["Pad", "Bass"]);
    band.act(json!([
        // Number 1 goes on under 2, 3 is there twice, and 5 begins where 2 ends.
        {"do":"add_region","track":"Pad","at":"1","length":"1 bar","notes":[
            ["1","2 beats","C3",90],["1.2","2 beats","C3",90],
            ["1.3","1/4","E3",90],["1.3","1/8","E3",80],["1.4","1/4","C3",90]]},
        {"do":"set_region","regions":"r1","loop_until":"4"}
    ]));
    let answer = band.check();
    assert_eq!(keys(&answer), ["struck_again"]);
    assert_eq!(
        answer["struck_again"],
        json!({"columns":["at","pitch","region","note","again_in","again_note","overlap","times"],"rows":[
            ["1.2","C3","r1",1,"r1",2,"1 beat",3],
            ["1.3","E3","r1",4,"r1",3,"1/8",3]
        ]})
    );
    band.act(json!([
        {"do":"remove_overlaps","regions":"all"},
        {"do":"join_notes","regions":"all","choose":{"numbers":[3,4]}}
    ]));
    assert!(keys(&band.check()).is_empty());
    // Another region on the track plays the same instrument, another track does not.
    // The first note would be cut, but it has already ended there.
    band.act(json!([
        {"do":"delete_regions","regions":"r1"},
        {"do":"add_region","track":"Pad","at":"1","length":"2 bars","notes":[["1.1","3 bars","C3",90]]},
        {"do":"add_region","track":"Pad","at":"2","length":"1 bar","notes":[["2.3","1/4","C3",90]]},
        {"do":"add_region","track":"Bass","at":"2","length":"1 bar","notes":[["2.1","1/4","C3",90]]}
    ]));
    let answer = band.check();
    assert_eq!(keys(&answer), ["overlaps", "struck_again"]);
    assert_eq!(
        answer["struck_again"]["rows"],
        json!([["2.3", "C3", "r2", 1, "r3", 1, "1 beat", 1]])
    );
}

#[test]
fn semitones_are_a_hint() {
    let mut band = Band::with(&["Pad", "Bass", "Lead"]);
    band.act(json!([
        {"do":"add_track","kind":"instrument","instrument":"Drums","name":"Beat"},
        // B2 lies a minor ninth under C4, and over the F of the bass a tritone.
        {"do":"add_region","track":"Pad","at":"1","length":"4 bars","notes":[["1","4 bars",["E3","B2"],90]]},
        {"do":"add_region","track":"Bass","at":"1","length":"1 bar","notes":[["1.3","2 beats","F1",90]]},
        {"do":"set_region","regions":"r2","loop_until":"5"},
        {"do":"add_region","track":"Lead","at":"1","length":"4 bars","notes":[["2","1/16","C4",90],["3","1/8","C4",90],["4","1 beat","C4",90]]},
        {"do":"add_region","track":"Beat","at":"1","length":"4 bars","notes":[["1","4 bars","D#1",90]]}
    ]));
    let answer = band.check();
    assert_eq!(keys(&answer), ["semitones"], "{answer}");
    // E3 and F1 are 23 semitones apart, which is no hint. B2 and C4 are 13.
    assert_eq!(
        answer["semitones"],
        json!({"columns":["at","track","pitch","with","with_pitch","longest","times"],"rows":[
            ["3","t1","B2","t3","C4","1 beat",2]
        ]})
    );
    let remarks = answer["remarks"].to_string();
    assert!(
        remarks.contains("hint") && remarks.contains("t4"),
        "{remarks}"
    );

    // The loop of the bass is one hint, with the pad an octave and a semitone above.
    band.act(json!([
        {"do":"delete_regions","regions":["r1","r3"]},
        {"do":"add_region","track":"Pad","at":"1","length":"4 bars","notes":[["1","4 bars","F#3",90]]}
    ]));
    let answer = band.check();
    assert_eq!(
        answer["semitones"]["rows"],
        json!([["1.3", "t1", "F#3", "t2", "F1", "2 beats", 4]])
    );
    // What nobody hears does not clash.
    band.act(json!([{"do":"set_strip","track":"Bass","mute":true}]));
    assert_eq!(keys(&band.check()), ["not_heard"]);
    let strip = json!({"kind":"strip","track":"Bass"});
    let synth = band.try_read(strip).unwrap()["plug_ins"][0]["id"].clone();
    band.act(json!([
        {"do":"set_strip","track":"Bass","mute":false},
        {"do":"remove_effect","slot":synth}
    ]));
    let answer = band.check();
    assert_eq!(keys(&answer), ["not_heard"]);
    assert_eq!(
        answer["not_heard"]["rows"],
        json!([["t2", "no instrument"]])
    );
}

#[test]
fn midi_effects_are_heard_in_semitones_and_not_elsewhere() {
    let mut band = Band::with(&["Pad", "Bass"]);
    band.act(json!([
        {"do":"add_region","track":"Pad","at":"1","length":"1 bar","notes":[["1","5 beats","C3",90]]},
        {"do":"add_region","track":"Bass","at":"1","length":"1 bar","notes":[["1","1 bar","D#1",90]]}
    ]));
    assert_eq!(band.check()["semitones"]["rows"], Value::Null);
    band.act(json!([
        {"do":"add_effect","track":"Pad","effect":"Chord","preset":"Major"}
    ]));
    let answer = band.check();
    // The third of the chord, which no region has.
    let third = json!([["1", "t1", "E3", "t2", "D#1", "1 bar", 1]]);
    assert_eq!(answer["semitones"]["rows"], third);
    assert_eq!(answer["cut_notes"]["rows"][0][1], "C3");
    assert!(
        answer["remarks"].to_string().contains("MIDI effects on t1"),
        "{answer}"
    );
}

#[test]
fn tracks_that_nobody_hears_say_why() {
    let mut band = Band::with(&["Muted", "Nowhere", "Through", "Ridden", "Quiet", "Heard"]);
    band.act(json!([
        {"do":"add_track","kind":"bus","name":"Room"},
        {"do":"add_track","kind":"instrument","name":"Empty"}
    ]));
    for name in [
        "Muted", "Nowhere", "Through", "Ridden", "Quiet", "Heard", "Empty",
    ] {
        band.act(json!([
            {"do":"add_region","track":name,"at":"1","length":"1 bar","notes":[["1","1/4","C3",90]]},
            {"do":"add_region","track":name,"at":"3","length":"1 bar","notes":[["3","1/4","C3",90]]}
        ]));
    }
    band.act(json!([
        {"do":"set_strip","track":"Muted","mute":true},
        {"do":"set_output","tracks":["Nowhere"],"to":"No Output"},
        {"do":"set_output","tracks":["Through"],"to":"Room"},
        {"do":"set_strip","track":"Room","mute":true},
        {"do":"write_automation","target":{"track":"Ridden","control":"mute"},"from":"3","to":"5","hold":true},
        {"do":"set_strip","track":"Quiet","volume_db":-96}
    ]));
    let rows = |band: &mut Band| band.check()["not_heard"]["rows"].clone();
    let before = rows(&mut band);
    assert_eq!(
        before,
        json!([
            ["t1", "muted"],
            ["t2", "No Output and no open send"],
            ["t3", "t7: muted"],
            ["t4", "muted by automation", ["r8"]],
            ["t5", "fader at −∞"],
            ["t8", "no instrument"]
        ])
    );
    // A send lets it be heard again, in front of the fader only for the quiet one.
    band.act(json!([
        {"do":"set_strip","track":"Room","mute":false},
        {"do":"add_send","track":"Nowhere","to":"Room","level_db":-12},
        {"do":"add_send","track":"Quiet","to":"Room","level_db":-12}
    ]));
    assert_eq!(
        rows(&mut band),
        json!([before[0], before[3], before[4], before[5]])
    );
    band.act(json!([{"do":"set_send","send":"b2","tap":"pre_fader"}]));
    assert_eq!(rows(&mut band), json!([before[0], before[3], before[5]]));

    // A mute that opens on the way lets something be heard.
    let mute = json!({"track":"Heard","control":"mute"});
    band.act(json!([
        {"do":"write_automation","target":mute,"from":"1","to":"3","hold":true},
        {"do":"write_automation","target":mute,"from":"1.2","to":"1.3","hold":false}
    ]));
    assert_eq!(rows(&mut band), json!([before[0], before[3], before[5]]));

    // Once for the main output, and not for every track.
    band.act(json!([
        {"do":"delete_regions","regions":["r1","r2","r8","r13","r14"]},
        {"do":"set_strip","track":"Stereo Out","mute":true}
    ]));
    let muted = rows(&mut band);
    assert_eq!(muted.as_array().unwrap().len(), 1, "{muted}");
    assert_eq!(muted[0][1], "muted");
    band.act(json!([{"do":"set_strip","track":"Stereo Out","mute":false}]));
    assert_eq!(rows(&mut band), Value::Null);

    // The folder around a track closes it as well.
    band.act(json!([
        {"do":"create_track_stack","tracks":["Heard"],"kind":"folder","name":"Keys"},
        {"do":"set_strip","track":"Keys","mute":true},
        {"do":"set_region","regions":["r3","r4"],"mute":true}
    ]));
    assert_eq!(
        rows(&mut band),
        json!([["t2", "all regions muted"], ["t6", "t10: muted"]])
    );
}

#[test]
fn a_check_reports_mute_throughout_the_requested_passage() {
    let mut band = Band::with(&["Pad"]);
    band.act(json!([
        {"do":"add_region","track":"Pad","at":"1","length":"4 bars","notes":[["1","4 bars","C3",90]]},
        {"do":"write_automation","target":{"track":"Pad","control":"mute"},"from":"2","to":"3","hold":true}
    ]));

    let muted = band
        .try_read(json!({"kind":"check","from":"2","to":"3"}))
        .unwrap();
    assert_eq!(
        muted["not_heard"]["rows"],
        json!([["t1", "muted by automation"]])
    );

    for (from, to) in [("1", "5"), ("1", "3"), ("2", "5"), ("3", "5")] {
        let heard = band
            .try_read(json!({"kind":"check","from":from,"to":to}))
            .unwrap();
        assert!(heard.get("not_heard").is_none(), "{heard}");
    }
    assert!(band.check().get("not_heard").is_none());
}

#[test]
fn a_check_follows_a_bus_fader_over_the_part_of_a_loop_in_range() {
    let mut band = Band::with(&["Pad"]);
    band.act(json!([
        {"do":"add_track","kind":"bus","name":"Room"},
        {"do":"set_output","tracks":["Pad"],"to":"Room"},
        {"do":"add_region","track":"Pad","at":"2","length":"1 bar","notes":[["2","1 bar","C3",90]]},
        {"do":"set_region","regions":"r1","loop_until":"5"},
        {"do":"write_automation","target":{"track":"Room","control":"volume"},"from":"2","to":"3","hold":-96},
        {"do":"write_automation","target":{"track":"Room","control":"volume"},"from":"4","to":"5","hold":-96}
    ]));

    for (from, to) in [("1", "3"), ("4", "6")] {
        let silent = band
            .try_read(json!({"kind":"check","from":from,"to":to}))
            .unwrap();
        assert_eq!(
            silent["not_heard"]["rows"],
            json!([["t1", "t2: fader at −∞"]]),
            "{silent}"
        );
    }
    for (from, to) in [("1", "2"), ("3", "4"), ("5", "6")] {
        let clear = band
            .try_read(json!({"kind":"check","from":from,"to":to}))
            .unwrap();
        assert!(clear.get("not_heard").is_none(), "{clear}");
    }
}

#[test]
fn solo_and_plug_ins_that_are_not_here() {
    let mut band = Band::new();
    let (_, organ) = band.rig.add_instrument("Organ");
    band.rig
        .until("organ", |s| s.plugin_parameters(organ).is_some());
    band.act(json!([
        {"do":"add_track","kind":"instrument","instrument":"Synth","name":"Pad"},
        {"do":"add_track","kind":"instrument","instrument":"Sampler","name":"Bells"},
        {"do":"add_region","track":"Organ","at":"1","length":"1 bar","notes":[["1","1/4","C3",90]]},
        {"do":"add_region","track":"Pad","at":"1","length":"1 bar","notes":[["1","1/4","C3",90]]}
    ]));
    assert_eq!(keys(&band.check()), Vec::<&str>::new());
    band.act(json!([{"do":"solo_tracks","tracks":["Pad"],"on":true}]));
    let answer = band.check();
    assert!(
        answer["remarks"][0]
            .as_str()
            .unwrap()
            .starts_with("Solo on t1 silences 1 other track with"),
        "{answer}"
    );
    band.act(json!([{"do":"solo_tracks","tracks":["Pad"],"on":false}]));
    band.act(json!([
        {"do":"add_region","track":"Bells","at":"1","length":"1 bar","notes":[["1","1/4","C3",90]]}
    ]));
    band.rig.plugin().crash();
    band.rig.until("crash", |s| {
        matches!(
            s.slot_state(organ).status,
            moss_project_session::SlotStatus::Crashed(_)
        )
    });
    let answer = band.check();
    let rows = &answer["not_heard"]["rows"];
    assert!(
        rows[0][1].as_str().unwrap().contains("failed. "),
        "{answer}"
    );
    assert_eq!(rows[1], json!(["t2", "Sampler without samples"]));
}

#[test]
fn what_moss_is_still_looking_for_is_named_in_a_check() {
    let mut band = Band::new();
    for plugin in [support::instrument(), support::effect()] {
        band.rig.plugins.uninstall(&plugin);
    }
    band.rig.plugins.is_searching.set(true);
    band.rig.add_instrument("Organ");
    band.act(json!([
        {"do":"add_track","kind":"bus","name":"Room"},
        {"do":"set_output","tracks":["Organ"],"to":"Room"},
        {"do":"add_region","track":"Organ","at":"1","length":"1 bar","notes":[["1","1/4","C3",90]]}
    ]));
    let strips = band.rig.project().strips_in_order();
    let room = strips.iter().find(|strip| strip.name == "Room").unwrap().id;
    let gain = band.rig.insert_plugin(room, support::effect(), None);
    gain.unwrap();
    let answer = band.check();
    let organ = "Moss is still looking for “Fake Organ”. Try again in a moment.";
    assert_eq!(answer["not_heard"]["rows"][0][1], organ, "{answer}");
    let gain = "Moss is still looking for “Fake Gain”. Try again in a moment.";
    assert_eq!(answer["effects_not_heard"]["rows"][0][2], gain, "{answer}");
}

#[test]
fn recordings_that_are_not_here() {
    let mut band = Band::new();
    let path = band.rig.folder().join("Voice.wav");
    let sound = [0.5; 4800];
    moss_media_files::write_wav(
        &path,
        &sound,
        48000.,
        1,
        moss_project_session::Format::Float32,
    )
    .unwrap();
    let job = band.act(json!([{"do":"import_audio","path":path,"at":"1"}]))["job"]
        .as_u64()
        .unwrap();
    let start = std::time::Instant::now();
    while band.desk.job(&mut band.rig, job).unwrap()["finished"] != true {
        assert!(start.elapsed() < support::LIMIT, "import did not finish");
        band.rig.tick();
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    assert_eq!(keys(&band.check()), Vec::<&str>::new());
    let file = moss_project_model::FileHash([73; 32]);
    let lost = moss_project_model::NewRecording {
        file,
        frames: 48000,
        beat_zero: 0,
        bpm: None,
        follow_tempo: false,
    };
    let edit = band.rig.edit(|e| {
        let track = e.project().clips().next().unwrap().track;
        e.add_recording(track, lost, 4 * BEAT, 0, "Lost")
    });
    edit.unwrap();
    band.rig.until("checking the disk", |s| {
        matches!(
            s.file_state(file),
            moss_project_session::FileState::Loading(_)
        )
    });
    let reading = band.check();
    let row = &reading["unavailable_audio"]["rows"][0];
    let details = band
        .try_read(json!({"kind":"details","region":row[6][0]}))
        .unwrap();
    assert_eq!(details["sound"], "Loading");
    assert_eq!(details["percent"], 0);
    assert_eq!(row[5], details["percent"]);
    band.rig.until("missing recording", |s| {
        s.file_state(file) == moss_project_session::FileState::Missing
    });
    let answer = band.check();
    let row = &answer["not_heard"]["rows"][0];
    assert_eq!(row[1], "recording missing here", "{answer}");
    let files = &answer["unavailable_audio"]["rows"];
    assert_eq!(files.as_array().unwrap().len(), 1);
    assert_eq!(files[0][2], "Lost");
    assert_eq!(files[0][4], "missing");
    assert!(files[0][5].is_null());
    assert_eq!(files[0][6], row[2]);
    let details = band
        .try_read(json!({"kind":"details","region":row[2][0]}))
        .unwrap();
    assert!(details.get("percent").is_none());
    assert_eq!(details["recording"], files[0][1]);
    let early = band.try_read(json!({"kind":"check","to":"2"})).unwrap();
    assert!(early.get("unavailable_audio").is_none());
    assert_eq!(row[2].as_array().unwrap().len(), 1, "{answer}");
}

#[test]
fn a_range_and_the_rest_of_a_long_list() {
    let mut band = Band::with(&["Pad"]);
    let track = band.rig.project().track_order()[0].id;
    let edit = band.rig.edit(|e| {
        for i in 0..120 {
            e.add_midi_clip(track, i * 4 * BEAT, 4 * BEAT, "Empty")?;
        }
        Ok(())
    });
    edit.unwrap();
    let all = band.check();
    let rows = all["empty_regions"]["rows"].as_array().unwrap();
    assert_eq!(
        (rows.len(), &all["empty_regions"]["more"]),
        (50, &json!(70))
    );
    let next = band.try_read(json!({"kind":"check","from":"51"})).unwrap();
    assert_eq!(next["empty_regions"]["rows"][0][1], "51");
    assert_eq!(next["empty_regions"]["more"], 20);
    let part = band
        .try_read(json!({"kind":"check","from":"119","to":"120"}))
        .unwrap();
    assert_eq!(part["range"], json!(["119", "120"]));
    assert_eq!(part["empty_regions"]["rows"].as_array().unwrap().len(), 1);
    assert_eq!(part["empty_regions"]["more"], Value::Null);

    for wrong in [
        json!({"kind":"check","from":"3","to":"3"}),
        json!({"kind":"check","from":"x"}),
        json!({"kind":"strip","track":"Pad","from":"3"}),
    ] {
        band.try_read(wrong).unwrap_err();
    }
    let kinds = band.try_read(json!({"kind":"songs"})).unwrap_err().text;
    assert!(kinds.contains("check"), "{kinds}");
}

/// As large as the songs that agents have made, with a slow second opinion.
#[test]
fn a_large_song_is_checked_at_once() {
    let mut band = Band::new();
    let mut names = Vec::new();
    for i in 0..46 {
        names.push(format!("Part {i}"));
    }
    for names in names.chunks(10) {
        let tracks: Vec<_> = names
            .iter()
            .map(|name| json!({"do":"add_track","kind":"instrument","instrument":"Synth","name":name}))
            .collect();
        band.act(json!(tracks));
    }
    let tracks: Vec<_> = (band.rig.project().track_order().iter())
        .filter(|t| t.name.starts_with("Part"))
        .map(|t| t.id)
        .collect();
    let mut seed = 7_u32;
    let mut random = move |n: i64| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        i64::from(seed >> 8) % n
    };
    let mut notes = Vec::new();
    let edit = band.rig.edit(|e| {
        for i in 0..260 {
            let (track, start) = (i % 46, (i / 46) as i64 * 16 * BEAT);
            let clip = e.add_midi_clip(tracks[track], start, 16 * BEAT, "Part")?;
            let mut part = Vec::new();
            for step in 0..20 {
                let from = step * BEAT / 2 + random(4) * BEAT / 8;
                let length = (1 + random(8)) * BEAT / 8;
                // Only E and F are a semitone apart.
                let scale = [0, 2, 4, 5, 7, 9, 0, 2, 7, 9];
                let key = (36 + 12 * random(4)) as u8 + scale[random(10) as usize];
                notes.push((track, start + from, start + from + length, key));
                part.push(NewNote {
                    hold: Default::default(),
                    start: from,
                    length,
                    key,
                    velocity: 90,
                });
            }
            let source = e.project().clip(clip).unwrap().source;
            e.add_notes(source, &part)?;
        }
        Ok(())
    });
    edit.unwrap();
    let began = std::time::Instant::now();
    let answer = band.check();
    let took = began.elapsed();
    println!("{took:?} for {} bytes", answer.to_string().len());
    // Some hundred times more than it needs.
    assert!(took < std::time::Duration::from_secs(5), "{took:?}");

    // The second stroke on a key ends the first.
    notes.sort_unstable();
    let heard: Vec<_> = notes
        .iter()
        .map(|&(track, from, to, key)| {
            let again = notes
                .iter()
                .filter(|n| n.0 == track && n.3 == key && n.1 > from);
            let end = again.map(|n| n.1).min().unwrap_or(to);
            (track, from, to.min(end), key)
        })
        .collect();
    let mut clashes = 0;
    for (i, a) in heard.iter().enumerate() {
        for b in &heard[..i] {
            let both = a.2.min(b.2) - a.1.max(b.1);
            clashes += u64::from(a.3.abs_diff(b.3) % 12 == 1 && both >= BEAT / 2);
        }
    }
    assert_eq!(answer["semitones"]["rows"].as_array().unwrap().len(), 50);
    assert!(clashes > 300, "{clashes}");
    // In steps of an eighth nothing is left out.
    let mut counted = 0;
    for i in 0..192 {
        let place = |i| format!("{}.{}.{}", 1 + i / 8, 1 + i / 2 % 4, 1 + i % 2 * 2);
        let part = json!({"kind":"check","from":place(i),"to":place(i + 1)});
        let list = &band.try_read(part).unwrap()["semitones"];
        assert_eq!(list["more"], Value::Null);
        let rows = list["rows"].as_array().into_iter().flatten();
        counted += rows.map(|row| row[6].as_u64().unwrap()).sum::<u64>();
    }
    assert_eq!(counted, clashes);
}

#[test]
fn missing_pads_count_played_keys_including_loops_but_not_alias_keys() {
    let mut band = Band::new();
    band.act(json!([
        {"do":"add_track","name":"Kit","kind":"instrument","instrument":"Drums"},
        {"do":"add_region","track":"Kit","at":"1","length":"1 bar","notes":[["1","1/16",[35,36],90],["1.2","1/16",[60,62],90]]},
        {"do":"set_region","regions":"r1","loop_until":"3"}
    ]));
    assert_eq!(
        band.check()["unmapped_notes"]["rows"],
        json!([["1.2", "t1", 4, ["C3", "D3"]]])
    );
    // What nobody hears at all is told once.
    for (silence, sound) in [
        (
            json!({"do":"set_strip","track":"Kit","mute":true}),
            json!({"do":"set_strip","track":"Kit","mute":false}),
        ),
        (
            json!({"do":"set_effect","slot":"s1","bypass":true}),
            json!({"do":"set_effect","slot":"s1","bypass":false}),
        ),
    ] {
        band.act(json!([silence]));
        assert_eq!(keys(&band.check()), ["not_heard"]);
        band.act(json!([sound]));
        assert_eq!(keys(&band.check()), ["unmapped_notes"]);
    }
}

#[test]
fn clashes_must_last_a_third_of_a_beat_and_two_hundred_ms() {
    let mut band = Band::with(&["Pad"]);
    band.act(json!([
        {"do":"write_tempo","changes":[{"at":"1","bpm":120},{"at":"2","bpm":60}]},
        {"do":"add_region","track":"Pad","at":"1","length":"2 bars","notes":[
            ["1","0.4 beats",["C3","C#3"],90],["1.2","0.39 beats",["C3","C#3"],90],
            ["2","0.3 beats",["C3","C#3"],90],["2.2","1/8T",["C3","C#3"],90]
        ]}
    ]));
    let r = band.check();
    let rows = r["semitones"]["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 2, "{r}");
    assert_eq!(rows[0][0], "1");
    assert_eq!(rows[1][0], "2.2");
}

#[test]
fn very_short_restrikes_and_cuts_are_ignored() {
    let mut band = Band::with(&["Pad"]);
    band.act(json!([
        {"do":"add_region","track":"Pad","at":"1","length":"1 bar","notes":[
            ["1","1.05 beats","C3",90],["1.2","1 beat","C3",90],["1.4","1.05 beats","C3",90]
        ]}
    ]));
    assert!(keys(&band.check()).is_empty());
}

fn late_release(start: i64, length: i64, edge: moss_project_model::ObjectId) -> NewNote {
    let mut note = NewNote {
        start,
        length,
        key: 60,
        velocity: 0,
        hold: Default::default(),
    };
    note.hold.from = Some(edge);
    note
}

#[test]
fn a_late_release_neither_shortens_an_overlap_nor_ends_a_legato_phrase() {
    let ends = ["remove_overlaps", "legato"].map(|action| {
        let mut b = Band::with(&["Pad"]);
        b.act(
            json!([{"do":"add_region","track":"Pad","at":"1","length":"2 bars",
            "notes":[["1.3","3 beats","C3",96],["2.3","1/4","D3",96]]}]),
        );
        let source = b.rig.project().clips().next().unwrap().source;
        b.rig
            .edit(|e| {
                let tail = late_release(4 * BEAT, BEAT / 8, e.new_id());
                e.add_notes(source, &[tail])
            })
            .unwrap();
        b.act(json!([{"do":action,"regions":"r1"}]));
        let notes = b.rig.project().notes(source);
        (notes[0].end(), notes[1].length)
    });
    assert_eq!(ends, [(5 * BEAT, BEAT / 8), (6 * BEAT, BEAT / 8)]);
}

#[test]
fn a_trim_into_a_late_release_does_not_give_the_groove_a_quiet_downbeat() {
    let mut b = Band::with(&["Pad"]);
    b.act(json!([
        {"do":"add_region","track":"Pad","at":"2","length":"1 bar","notes":[["2.3","1/4","G3",96]]},
        {"do":"add_region","track":"Pad","at":"3","length":"1 bar","notes":[["3","1/4","C3",96]]}
    ]));
    let clip = b
        .rig
        .project()
        .clips()
        .find(|c| c.start == 4 * BEAT)
        .unwrap()
        .clone();
    b.rig
        .edit(|e| {
            let tail = late_release(0, BEAT / 4, e.new_id());
            e.add_notes(clip.source, &[tail])?;
            e.trim_left(&[(clip.id, 4 * BEAT + BEAT / 16)])
        })
        .unwrap();
    b.act(
        json!([{"do":"apply_groove","from":"r1","regions":"r2","grid":"1/4",
        "bars":1,"velocity":100,"timing":0}]),
    );
    let music = b.rig.project().performance(clip.track);
    assert_eq!(music.notes.last().unwrap().velocity, 96);
    let read = b.try_read(json!({"kind":"region","region":"r1"})).unwrap();
    assert!(read.get("rings_in").is_none(), "{read}");
}

#[test]
fn a_key_struck_again_during_a_late_release_is_reported() {
    let mut b = Band::with(&["Pad"]);
    b.act(json!([
        {"do":"add_region","track":"Pad","at":"1","length":"1 bar"},
        {"do":"add_region","track":"Pad","at":"2","length":"1 bar"}
    ]));
    let mut clips: Vec<_> = b.rig.project().clips().cloned().collect();
    clips.sort_by_key(|c| c.start);
    b.rig
        .edit(|e| {
            let edge = e.new_id();
            let mut head = NewNote {
                start: 3 * BEAT,
                length: 5 * BEAT / 4,
                key: 60,
                velocity: 96,
                hold: Default::default(),
            };
            let again = NewNote {
                start: BEAT / 8,
                length: BEAT / 2,
                ..head
            };
            head.hold.to = Some(edge);
            e.add_notes(clips[0].source, &[head])?;
            e.trim_right(&[(clips[0].id, 4 * BEAT)])?;
            e.add_notes(clips[1].source, &[late_release(0, BEAT / 4, edge), again])
        })
        .unwrap();
    let check = b.check();
    assert!(keys(&check).contains(&"struck_again"), "{check}");
}
