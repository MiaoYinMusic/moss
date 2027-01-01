//! Exercise the render queue through the same requests agents send.
#[path = "../../project-session/tests/support.rs"]
mod support;
use moss_actions::{ActionRunner, Outcome, Pointing, Problem, Request};
use moss_project_model::TICKS_PER_QUARTER as BEAT;
use moss_project_session::{BounceSource, Destination, FilesPerBounce, InPlaceOptions};
use serde_json::{Value, json};
use support::Rig;

struct Song(ActionRunner, Rig);

impl Song {
    fn new() -> Self {
        let mut song = Self(ActionRunner::new("Band"), Rig::new("Anna"));
        song.edit(json!([
            {"do":"add_track","kind":"instrument","instrument":"Synth","name":"Pad"},
            {"do":"add_region","track":"Pad","at":"1","length":"4 bars","notes":[["1","4 bars","C3",96]]}
        ])).unwrap();
        song
    }
    fn edit(&mut self, actions: Value) -> Result<Value, Problem> {
        self.edit_pointing_at(&Pointing::default(), actions)
    }
    fn edit_pointing_at(&mut self, at: &Pointing, actions: Value) -> Result<Value, Problem> {
        let actions = if actions.is_array() {
            actions
        } else {
            json!([actions])
        };
        let request: Request =
            serde_json::from_value(json!({"label":"Print","actions":actions})).unwrap();
        let Outcome::Done(answer) = self.0.perform(&mut self.1, at, &request)? else {
            panic!("unexpected wait")
        };
        Ok(answer)
    }
    fn finish(&mut self, queued: &Value) -> Value {
        for () in support::attempts() {
            self.1.tick();
            let answer = self
                .0
                .job(&mut self.1, queued["job"].as_u64().unwrap())
                .unwrap();
            if answer["finished"] == true {
                return answer;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        panic!("render stalled")
    }
    fn render(&mut self, a: Value) -> Value {
        let queued = self.edit(a).unwrap();
        let answer = self.finish(&queued);
        assert!(answer["error"].is_null(), "{answer}");
        answer["result"].clone()
    }
    fn refuse(&mut self, a: Value, id: &str) {
        let before = self.1.editor().document().clone();
        let error = self.edit(a).unwrap_err();
        assert!(error.text.contains(id), "{}", error.text);
        assert_eq!(self.1.bounce_jobs().count(), 0);
        assert_eq!(self.1.editor().document(), &before);
    }
}

fn samples(result: Value) -> Vec<f32> {
    let mut samples = vec![];
    moss_media_files::read_chunks(
        result["files"][0].as_str().unwrap(),
        moss_project_session::SAMPLE_RATE,
        |s, _| {
            samples.extend_from_slice(s);
            true
        },
    )
    .unwrap();
    samples
}

#[test]
fn an_export_can_choose_its_kind() {
    let mut song = Song::new();
    // The rate and the bits of a sample.
    let facts = |result: &Value| {
        let file = result["files"][0].as_str().unwrap();
        let bytes = std::fs::read(file).unwrap();
        let rate = u32::from_le_bytes(bytes[24..28].try_into().unwrap());
        (file.to_owned(), rate, bytes[34])
    };
    let result = song.render(json!({"do":"export"}));
    let (file, rate, bits) = facts(&result);
    assert!(file.ends_with("Mix.wav"), "{file}");
    assert_eq!((rate, bits), (48_000, 32));
    for from in [
        json!({}),
        json!({"tracks":["Pad"]}),
        json!({"regions":"r1"}),
    ] {
        let mut ask = json!({"do":"export","bits":16,"sample_rate":44100,"normalize":"on"});
        for (key, value) in from.as_object().unwrap() {
            ask[key] = value.clone();
        }
        let result = song.render(ask);
        let (_, rate, bits) = facts(&result);
        assert_eq!((rate, bits), (44_100, 16));
        let peak = result["levels"][0]["true_peak_dbtp"].as_f64().unwrap();
        assert_eq!(peak, 0.0, "{result}");
    }
    let m4a = json!({"do":"export","file":"m4a","normalize":"on"});
    if moss_project_session::WRITES_M4A {
        let result = song.render(m4a);
        let file = result["files"][0].as_str().unwrap();
        assert!(file.ends_with("Mix.m4a"), "{file}");
        assert_eq!(result["levels"][0]["true_peak_dbtp"], -1.0, "{result}");
    } else {
        song.refuse(m4a, "only be written on a Mac");
    }
    song.refuse(json!({"do":"export","bits":12}), "16, 24 or 32");
    song.refuse(json!({"do":"export","sample_rate":96000}), "44100 or 48000");
    song.refuse(json!({"do":"export","file":"m4a","bits":16}), "no bits");
}

#[test]
fn an_agent_names_its_stems() {
    let mut song = Song::new();
    let mut names = |ask| {
        let result = song.render(ask);
        let files = result["files"].as_array().unwrap().clone();
        let name = |file: &Value| {
            let path = std::path::Path::new(file.as_str().unwrap());
            path.file_name().unwrap().to_str().unwrap().to_owned()
        };
        files.iter().map(name).collect::<Vec<_>>()
    };
    let stem = names(json!({"do":"export","tracks":["Pad"],"name":"{number} {name} Night Drive"}));
    assert_eq!(stem, ["01 Pad Night Drive.wav"]);
    let region = names(json!({"do":"export","regions":"r1","name":"Loop {number}/a"}));
    assert_eq!(region, ["Loop 01-a.wav"]);
    song.refuse(
        json!({"do":"export","name":"{number}"}),
        "always called Mix",
    );
    for wrong in ["{date}", "", "{name"] {
        let ask = json!({"do":"export","tracks":["Pad"],"name":wrong});
        song.refuse(ask, "{name} and {number}");
    }
}

#[test]
fn an_agent_can_ask_for_the_tempo() {
    let mut song = Song::new();
    for part in [
        json!({}),
        json!({"tracks":["Pad"]}),
        json!({"regions":"r1"}),
    ] {
        for is_asked in [false, true] {
            let mut ask = json!({"do":"export","include_tempo":is_asked,"bits":24});
            for (key, value) in part.as_object().unwrap() {
                ask[key] = value.clone();
            }
            let result = song.render(ask);
            let bytes = std::fs::read(result["files"][0].as_str().unwrap()).unwrap();
            // Behind the 12 bytes of the file and the 24 of its format.
            assert_eq!(&bytes[36..40] == b"acid", is_asked, "{result}");
        }
    }
    song.refuse(
        json!({"do":"export","file":"m4a","include_tempo":true}),
        "Only a wav file",
    );
}

#[test]
fn stems_include_the_whole_mix_tail_and_report_muted_strips() {
    let mut song = Song::new();
    song.edit(json!([
        {"do":"add_track","kind":"bus","name":"Room"},
        {"do":"add_send","track":"Pad","to":"Room","level_db":0},
        {"do":"add_effect","track":"Room","effect":"Reverb"},
        {"do":"set_strip","track":"Pad","volume_db":-4,"pan":30}
    ]))
    .unwrap();
    for (mut request, bars) in [
        (json!({"do":"export"}), 4),
        (json!({"do":"export","from":"2","to":"3"}), 1),
    ] {
        let mix = samples(song.render(request.clone()));
        request["tracks"] = json!(["Pad", "Room"]);
        let stems = song.render(request);
        let dry = samples(stems.clone());
        let wet = samples(json!({"files":[stems["files"][1]]}));
        assert!(mix.len() > bars * 192000);
        assert_eq!(dry.len(), mix.len());
        assert_eq!(wet.len(), mix.len());
        let error = mix
            .iter()
            .zip(dry)
            .zip(wet)
            .map(|((&m, d), w)| (m - d - w).abs())
            .fold(0_f32, f32::max);
        assert!(error < 0.00004, "maximum difference {error}");
    }
    song.edit(json!({"do":"set_strip","track":"Pad","mute":true}))
        .unwrap();
    let stem = song.render(json!({"do":"export","tracks":["Pad"]}));
    assert!(
        stem["remarks"]
            .to_string()
            .contains("Absent from the mix (t1: muted)"),
        "{stem}"
    );
}

/// Stacks, sends from inside of them, a side chain, curves and a muted track.
#[test]
fn the_stems_of_a_whole_mix_add_up_to_it() {
    let mut song = Song::new();
    song.edit(json!([
        {"do":"add_track","kind":"bus","name":"Room"},
        {"do":"add_effect","track":"Room","effect":"Reverb"},
        {"do":"add_track","kind":"bus","name":"Echo"},
        {"do":"add_effect","track":"Echo","effect":"Delay"},
        {"do":"add_track","kind":"instrument","instrument":"Drums","name":"Kick"},
        {"do":"add_region","track":"Kick","at":"1","length":"4 bars","drums":{"kick":"X...x...x...x...X...x...x...x...X...x...x...x...X...x...x...x..."}},
        {"do":"add_track","kind":"instrument","instrument":"Synth","name":"Hat"},
        {"do":"add_region","track":"Hat","at":"1","length":"4 bars","notes":[["1.2","1 beat","C6",90],["2.2","1 beat","C6",90],["3.4","1 beat","C6",90]]},
        {"do":"create_track_stack","tracks":["Kick","Hat"],"kind":"summing","name":"Beat"},
        {"do":"add_effect","track":"Beat","effect":"Compressor","knobs":{"Threshold":-30,"Ratio":4}},
        {"do":"add_send","track":"Hat","to":"Room","level_db":-3},
        {"do":"set_strip","track":"Beat","volume_db":-2,"pan":-20},
        {"do":"add_send","track":"Beat","to":"Echo","level_db":-10},
        {"do":"add_track","kind":"instrument","instrument":"Synth","name":"Keys"},
        {"do":"add_region","track":"Keys","at":"1","length":"4 bars","notes":[["1","2 bars","E4",80],["3","2 bars","G4",80]]},
        {"do":"add_track","kind":"instrument","instrument":"Synth","name":"Strings"},
        {"do":"add_region","track":"Strings","at":"1","length":"4 bars","notes":[["1","4 bars","C4",80]]},
        {"do":"create_track_stack","tracks":["Keys","Strings"],"kind":"folder","name":"Family"},
        {"do":"set_strip","track":"Family","volume_db":-5},
        {"do":"add_send","track":"Keys","to":"Room","level_db":0},
        {"do":"add_send","track":"Strings","to":"Echo","level_db":-6,"tap":"pre_fader"},
        {"do":"write_automation","target":{"track":"Family","control":"volume"},"from":"2","to":"4","line":[-20,0]},
        {"do":"add_track","kind":"instrument","instrument":"Synth","name":"Bass"},
        {"do":"add_region","track":"Bass","at":"1","length":"4 bars","notes":[["1","4 bars","C2",100]]},
        {"do":"add_effect","track":"Bass","effect":"Compressor","knobs":{"Threshold":-40,"Ratio":8},"as":"c"},
        {"do":"set_effect","slot":"c","side_chain":"Kick"},
        {"do":"write_automation","target":{"track":"Pad","control":"pan"},"from":"1","to":"4","line":[-80,80]},
        {"do":"write_automation","target":{"track":"Pad","control":"mute"},"from":"2.3","to":"3.2","hold":true},
        {"do":"add_track","kind":"instrument","instrument":"Synth","name":"Ghost"},
        {"do":"add_region","track":"Ghost","at":"1","length":"4 bars","notes":[["1","4 bars","C5",127]]},
        {"do":"add_send","track":"Ghost","to":"Room","level_db":0},
        {"do":"set_strip","track":"Ghost","mute":true}
    ]))
    .unwrap();
    for range in [None, Some(("2.2", "4"))] {
        let mut request = json!({"do":"export"});
        if let Some((from, to)) = range {
            request["from"] = json!(from);
            request["to"] = json!(to);
        }
        let mix = samples(song.render(request.clone()));
        request["tracks"] = json!(["Beat", "Family", "Bass", "Pad", "Room", "Echo"]);
        let stems = song.render(request);
        assert_eq!(stems["remarks"], json!([]));
        let mut sum = vec![0.; mix.len()];
        let files = stems["files"].as_array().unwrap();
        // The folder is heard through its two tracks.
        assert_eq!(files.len(), 7);
        for file in files {
            let stem = samples(json!({"files":[file]}));
            assert_eq!(stem.len(), mix.len());
            assert!(stem.iter().any(|s| s.abs() > 0.003), "{file}");
            sum.iter_mut().zip(stem).for_each(|(sum, s)| *sum += s);
        }
        let error = { mix.iter().zip(sum) }.fold(0_f32, |most, (a, b)| most.max((a - b).abs()));
        assert!(error < 0.0002, "maximum difference {error}");
    }
}

#[test]
fn range_matches_the_same_frames_of_the_song() {
    let mut song = Song::new();
    let full = samples(song.render(json!({"do":"export"})));
    for request in [
        json!({"do":"export","from":"3","to":"4"}),
        json!({"do":"export","tracks":["Pad"],"from":"3","to":"4"}),
        json!({"do":"export","regions":"r1","from":"3","to":"4"}),
    ] {
        let part = samples(song.render(request));
        let bar = 96000 * 2;
        assert!(part.len() >= bar);
        let diff = part[..bar]
            .iter()
            .zip(&full[2 * bar..])
            .map(|(a, b)| (a - b).abs())
            .fold(0f32, f32::max);
        assert!(diff < 1e-5, "difference {diff}");
    }
}

#[test]
fn an_export_can_name_its_range() {
    let mut song = Song::new();
    song.edit(json!([
        {"do":"add_region","track":"Pad","at":"7","length":"1 bar","notes":[["7","1 bar","E3",90]]},
        {"do":"add_region","track":"Pad","at":"9","length":"1 bar","notes":[["9","1 bar","G3",90]]}
    ]))
    .unwrap();
    let clips: Vec<_> = song.1.project().clips().cloned().collect();
    let bar = 4 * BEAT;
    let at = |start| clips.iter().find(|c| c.start == start * bar).unwrap().id;
    // The cycle is off, and the later region was selected first.
    let pointing = Pointing {
        cycle: Some((bar, 3 * bar)),
        regions: vec![at(8), at(6)],
        ..Pointing::default()
    };
    let what = [
        json!({}),
        json!({"tracks":["Pad"]}),
        json!({"regions":"all"}),
    ];
    for (name, positions) in [
        ("song", json!({})),
        ("cycle", json!({"from":"2","to":"4"})),
        ("selected", json!({"from":"7","to":"10"})),
    ] {
        for what in &what {
            let files = [json!({"range":name}), positions.clone()].map(|range| {
                let mut ask = json!({"do":"export"});
                for part in [what, &range] {
                    for (key, value) in part.as_object().unwrap() {
                        ask[key] = value.clone();
                    }
                }
                let queued = song.edit_pointing_at(&pointing, ask).unwrap();
                let answer = song.finish(&queued);
                assert!(answer["error"].is_null(), "{answer}");
                std::fs::read(answer["result"]["files"][0].as_str().unwrap()).unwrap()
            });
            let [named, typed] = files;
            assert!(typed.len() > 1000, "{name} {what}");
            assert!(named == typed, "{name} {what}");
        }
    }

    let mut refused = |at: &Pointing, ask, why: &str| {
        let error = song.edit_pointing_at(at, ask).unwrap_err();
        assert!(error.text.contains(why), "{}", error.text);
        assert_eq!(song.1.bounce_jobs().count(), 0);
    };
    let both = json!({"do":"export","range":"song","to":"3"});
    refused(&pointing, both, "either range or from and to.");
    let nothing = Pointing::default();
    let selected = json!({"do":"export","range":"selected"});
    refused(&nothing, selected, "No regions are selected");
    let cycle = json!({"do":"export","range":"cycle"});
    refused(&nothing, cycle, "no cycle range");
    let outside = json!({"do":"export","range":"cycle","regions":["r2"]});
    refused(&pointing, outside, "Choose another range");
}

#[test]
fn a_bus_with_external_inputs_cannot_replace_them() {
    let mut song = Song::new();
    song.edit(json!({"do":"group_into_bus","tracks":["Pad"],"name":"Sum"}))
        .unwrap();
    song.refuse(
        json!({"do":"bounce_in_place","tracks":["Sum"],"original":"mute"}),
        "t2",
    );
}

#[test]
fn a_stack_cannot_replace_a_child_that_only_keys_an_effect_or_sends_a_copy() {
    let mut song = Song::new();
    song.edit(json!([
        {"do":"add_track","kind":"instrument","instrument":"Synth","name":"Bass"},
        {"do":"add_region","track":"Bass","at":"1","length":"1 bar","notes":[["1","1 bar","C2",90]]},
        {"do":"create_track_stack","tracks":["Pad","Bass"],"name":"Sum","kind":"summing"},
        {"do":"set_output","track":"Pad","to":"No Output"},
        {"do":"add_effect","track":"Bass","effect":"Compressor"},
        {"do":"set_effect","slot":"s3","side_chain":"Pad"}
    ])).unwrap();
    let refused = |song: &mut Song, why: &str| {
        for original in ["mute", "delete"] {
            song.refuse(
                json!({"do":"bounce_in_place","tracks":["Sum"],"original":original}),
                why,
            );
        }
    };
    refused(&mut song, "does not play exactly");
    song.edit(json!([
        {"do":"set_output","track":"Pad","to":"Stereo Out"},
        {"do":"add_send","track":"Pad","to":"Sum","level_db":-12}
    ]))
    .unwrap();
    refused(&mut song, "Stereo Out");
    let print = song.render(json!({"do":"bounce_in_place","tracks":["Sum"],"original":"leave"}));
    assert!(
        print["remarks"].to_string().contains("Muted the print"),
        "{print}"
    );
}

#[test]
fn printing_a_fader_cannot_preserve_an_earlier_tap() {
    let mut song = Song::new();
    song.edit(json!([
        {"do":"add_track","kind":"bus","name":"Cue"},
        {"do":"add_send","track":"Pad","to":"Cue","tap":"pre_fader","level_db":0},
        {"do":"set_strip","track":"Pad","volume_db":-24}
    ]))
    .unwrap();
    song.refuse(
        json!({"do":"bounce_in_place","tracks":["Pad"],"include_volume_pan":true}),
        "t1",
    );
    song.render(json!({"do":"bounce_in_place","tracks":["Pad"],"include_volume_pan":false,"include_tail":false}));
}

#[test]
fn empty_named_bus_stops_the_whole_batch() {
    let mut song = Song::new();
    song.edit(json!({"do":"add_track","kind":"bus","name":"Empty"}))
        .unwrap();
    song.refuse(json!({"do":"bounce_in_place","tracks":["Pad","Empty"],"files":"track","original":"delete"}),"t2");
    song.refuse(json!({"do":"export","tracks":["Pad","Empty"]}), "t2");
}

#[test]
fn a_broad_range_skips_only_the_outside_region() {
    let mut song = Song::new();
    song.edit(json!({"do":"add_region","track":"Pad","at":"6","length":"1 bar","notes":[["6","1 beat","E3",90]]})).unwrap();
    let queued = song
        .edit(json!({"do":"export","regions":"all","from":"1","to":"5"}))
        .unwrap();
    assert_eq!(queued["done"][0]["left_out"][0]["region"], "r2");
    assert_eq!(
        song.finish(&queued)["result"]["files"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    song.refuse(
        json!({"do":"export","regions":["r1","r2"],"from":"1","to":"5"}),
        "r2",
    );
}

#[test]
fn printed_mix_and_tempo_must_still_match() {
    for change in [
        json!({"do":"set_strip","track":"Pad","volume_db":-12}),
        json!({"do":"set_strip","track":"Pad","pan":-25}),
        json!({"do":"write_automation","target":{"track":"Pad","control":"volume"},"from":"1","to":"3","line":[-6,0]}),
        json!({"do":"set_tempo","at":"2","bpm":60}),
    ] {
        let mut song = Song::new();
        let queued=song.edit(json!({"do":"bounce_in_place","regions":"r1","include_volume_pan":true,"original":"delete"})).unwrap();
        song.edit(change).unwrap();
        let before = song.1.editor().document().clone();
        let answer = song.finish(&queued);
        assert!(answer["error"].to_string().contains("r1"), "{answer}");
        assert_eq!(&before, song.1.editor().document());
    }
}

#[test]
fn partial_pass_of_a_slice_stops_at_the_loop_end() {
    let mut song = Song::new();
    song.render(json!({"do":"bounce_in_place","tracks":["Pad"],"include_tail":false}));
    song.edit(json!({"do":"set_region","regions":"r2","loop_until":"6"}))
        .unwrap();
    song.render(json!({"do":"slice_region","region":"r2","at":"flex"}));
    let result = song.render(json!({"do":"measure","from":"5","to":"7","each":"1 beat"}));
    // The Sampler lets the end of a slice fade for 5 ms, so there is a little in the fifth beat.
    let is_heard: Vec<_> = (0..8).map(|i| result["rows"][i][3].is_number()).collect();
    assert!(is_heard[0], "{result}");
    assert_eq!(is_heard[4..], [true, false, false, false], "{result}");
}

#[test]
fn changing_an_incoming_send_cancels_the_entire_bounce() {
    let mut song = Song::new();
    song.edit(json!([
        {"do":"add_track","kind":"instrument","instrument":"Synth","name":"Key"},
        {"do":"add_region","track":"Key","at":"1","length":"1 bar","notes":[["1","1 beat","C3",90]]},
        {"do":"add_track","kind":"bus","name":"Detector"},
        {"do":"add_send","track":"Key","to":"Detector","level_db":0},
        {"do":"add_effect","track":"Pad","effect":"Compressor","as":"duck"},
        {"do":"set_effect","slot":"duck","side_chain":"Detector"}
    ])).unwrap();
    let queued = song
        .edit(json!({"do":"bounce_in_place","tracks":["Pad"],"original":"mute"}))
        .unwrap();
    song.edit(json!({"do":"set_send","send":"b1","level_db":-24}))
        .unwrap();
    let before = song.1.editor().document().clone();
    let answer = song.finish(&queued);
    assert!(answer["error"].to_string().contains("t1"), "{answer}");
    assert_eq!(&before, song.1.editor().document());
}

#[test]
fn an_unprinted_fader_can_still_move() {
    let mut song = Song::new();
    let queued=song.edit(json!({"do":"bounce_in_place","regions":"r1","include_volume_pan":false,"original":"mute"})).unwrap();
    song.edit(json!({"do":"set_strip","track":"Pad","volume_db":-12}))
        .unwrap();
    let answer = song.finish(&queued);
    assert!(answer["error"].is_null(), "{answer}");
    assert_eq!(song.1.project().tracks_in_order()[1].volume_db, -12.);
}

#[test]
fn printing_the_right_half_uses_the_original_attack() {
    let mut song = Song::new();
    let before = song.render(json!({"do":"measure","track":"Pad","from":"3","to":"5"}));
    song.edit(json!({"do":"split_regions","regions":"r1","at":["3"]}))
        .unwrap();
    let print = song.render(json!({"do":"bounce_in_place","regions":"r2","include_tail":false}));
    assert!(print["remarks"].to_string().contains("r1"), "{print}");
    let after = song.render(json!({"do":"measure","region":print["regions"][0]}));
    assert_eq!(after["rms_dbfs"], before["rms_dbfs"], "{after}");
    assert_eq!(after["peak_dbfs"], before["peak_dbfs"]);
    let pad = song.1.project().tracks_in_order()[0].id;
    assert!(
        song.1
            .project()
            .clips_on(pad)
            .all(|c| c.muted == (c.start > 0))
    );
}

#[test]
fn printing_the_right_half_leaves_the_tail_of_the_left_half_there() {
    let mut song = Song::new();
    song.edit(json!([
        {"do":"delete_regions","regions":"r1"},
        {"do":"add_region","track":"Pad","at":"1","length":"4 bars","notes":[["2.3","2 beats","C3",96],["4","1 beat","C4",20]]},
        {"do":"add_effect","track":"Pad","effect":"Reverb"},
        {"do":"split_regions","regions":"r2","at":["3"]}
    ]))
    .unwrap();
    let level = json!({"do":"measure","from":"3","to":"4"});
    let before = song.render(level.clone())["rms_dbfs"].as_f64().unwrap();
    song.render(json!({"do":"bounce_in_place","regions":"r3","original":"mute"}));
    let after = song.render(level)["rms_dbfs"].as_f64().unwrap();
    assert!((before - after).abs() < 0.5, "{before} {after}");
}

#[test]
fn a_print_keeps_every_frame_of_a_recording() {
    let mut song = Song::new();
    let path = song.1.folder().join("Ramp.wav");
    let ramp: Vec<f32> = (0..4800).map(|i| 0.1 + i as f32 / 10000.).collect();
    moss_media_files::write_wav(&path, &ramp, 48000., 1, moss_media_files::Format::Float32)
        .unwrap();
    song.render(json!({"do":"import_audio","path":path,"at":"1"}));
    song.edit(json!([
        {"do":"add_effect","track":"Ramp","effect":"Gain"},
        {"do":"move_regions","regions":"r2","by":"18 bars"}
    ]))
    .unwrap();
    // The region starts between two frames, wherever the render begins.
    for step in 0..12 {
        let bpm = 120.4 + f64::from(step) * 1.37;
        song.edit(json!({"do":"set_tempo","at":"1","bpm":bpm}))
            .unwrap();
        let file = samples(song.render(json!({"do":"export","regions":"r2"})));
        assert!((file[0] - 0.1).abs() < 1e-5, "{bpm}: {}", file[0]);
    }
}

#[test]
fn only_what_is_in_the_file_cancels_a_bounce() {
    let mut song = Song::new();
    song.edit(json!([
        {"do":"add_track","kind":"instrument","instrument":"Synth","name":"Key"},
        {"do":"add_region","track":"Key","at":"1","length":"1 bar","notes":[["1","2 beats","C3",96]]},
        {"do":"add_effect","track":"Pad","effect":"Compressor","as":"duck"},
        {"do":"set_effect","slot":"duck","side_chain":"Key"},
        {"do":"create_track_stack","tracks":["Pad"],"kind":"folder","name":"Band"}
    ]))
    .unwrap();
    for (change, is_free) in [
        // The folder stays above the new track, and a side chain listens
        // in front of the fader.
        (
            json!({"do":"set_strip","track":"Band","volume_db":-6}),
            true,
        ),
        (
            json!({"do":"set_strip","track":"Key","volume_db":-12}),
            true,
        ),
        (json!({"do":"set_strip","track":"Key","mute":true}), false),
        (json!({"do":"set_strip","track":"Key","mute":false}), false),
        (
            json!({"do":"transpose","regions":"r2","semitones":2}),
            false,
        ),
    ] {
        let queued = song
            .edit(json!({"do":"bounce_in_place","regions":"r1","original":"mute"}))
            .unwrap();
        song.edit(change.clone()).unwrap();
        let answer = song.finish(&queued);
        assert_eq!(answer["error"].is_null(), is_free, "{change} {answer}");
        song.edit(json!({"do":"set_region","regions":"r1","mute":false}))
            .unwrap();
    }
}

#[test]
fn the_window_replaces_what_nobody_has_edited() {
    for destination in [Destination::NewTrack, Destination::Replace] {
        let mut song = Song::new();
        song.edit(json!([
            {"do":"add_region","track":"Pad","at":"5","length":"1 bar","notes":[["5","2 beats","C3",96]]},
            {"do":"add_track","kind":"instrument","instrument":"Synth","name":"Key"},
            {"do":"add_region","track":"Key","at":"1","length":"1 bar","notes":[["1","2 beats","C3",96]]}
        ]))
        .unwrap();
        let tracks: Vec<_> = (song.1.project().tracks_in_order().iter())
            .map(|t| t.id)
            .collect();
        let options = InPlaceOptions {
            files: FilesPerBounce::Track,
            destination,
            ..Default::default()
        };
        song.1
            .bounce_in_place(BounceSource::Tracks(tracks.clone()), options)
            .unwrap();
        song.edit(json!([
            {"do":"add_notes","region":"r1","notes":[["1.3","1 beat","G3",90]]},
            {"do":"set_strip","track":"Key","volume_db":-3},
            {"do":"add_region","track":"Key","at":"4","length":"1 bar","notes":[["4","2 beats","C3",96]]}
        ]))
        .unwrap();
        song.1
            .until("bounced", |s| s.bounce_jobs().next().is_none());
        let result = song.1.take_finished().pop().unwrap().1.unwrap();
        assert!(result.remarks.join(" ").contains("left in place"));
        let heard = |track| {
            let clips = song.1.project().clips_on(track).filter(|c| !c.muted);
            clips.map(|c| c.start).collect::<Vec<_>>()
        };
        assert_eq!(heard(tracks[0]), [0]);
        assert_eq!(heard(tracks[1]), [12 * BEAT]);
    }
}

#[test]
fn a_slice_does_not_start_late() {
    let mut song = Song::new();
    let path = song.1.folder().join("Loop.wav");
    let wave: Vec<f32> = (0..384000).map(|i| (i as f32 * 0.05).sin() * 0.5).collect();
    moss_media_files::write_wav(&path, &wave, 48000., 1, moss_media_files::Format::Float32)
        .unwrap();
    song.edit(json!({"do":"delete_regions","regions":"r1"}))
        .unwrap();
    song.render(json!({"do":"import_audio","path":path,"at":"1"}));
    song.render(json!({"do":"slice_region","region":"r2","at":"flex"}));
    let mut play = |from| {
        song.1.play_from(from);
        let heard = song.1.play_for(std::time::Duration::from_millis(300));
        song.1.stop();
        // Let the stopped sound fade out.
        song.1.play_for(std::time::Duration::from_millis(100));
        support::peak(&heard)
    };
    for _ in 0..200 {
        if play(0) > 0.1 {
            break;
        }
    }
    assert!(play(0) > 0.1);
    assert!(play(5 * BEAT) < 0.01);
}

#[test]
fn solo_is_reported_only_for_the_mix() {
    let mut song = Song::new();
    song.edit(json!({"do":"solo_tracks","tracks":["Pad"],"on":true}))
        .unwrap();
    for op in ["export", "measure"] {
        let mix = song.render(json!({"do":op,"to":"1.2"}));
        assert!(mix["remarks"].to_string().contains("solo"), "{mix}");
        let single = song.render(json!({"do":op,"tracks":["Pad"],"to":"1.2"}));
        assert!(!single["remarks"].to_string().contains("solo"), "{single}");
    }
}

#[test]
fn bounce_warns_about_the_listener_losing_its_key() {
    let mut song = Song::new();
    song.edit(json!([
        {"do":"add_track","kind":"audio","name":"Bass"},
        {"do":"add_effect","track":"Bass","effect":"Compressor"},
        {"do":"set_effect","slot":"s2","side_chain":"Pad"}
    ]))
    .unwrap();
    let printed = song.render(json!({"do":"bounce_in_place","tracks":["Pad"]}));
    let text = printed["remarks"].to_string();
    assert!(
        text.contains("side chain")
            && text.contains("s2")
            && text.contains("t2")
            && text.contains("t1"),
        "{printed}"
    );
    // A listener that is printed with its key has the ducking in its print.
    let mut song = Song::new();
    song.edit(json!([
        {"do":"add_track","kind":"instrument","instrument":"Synth","name":"Bass"},
        {"do":"add_region","track":"Bass","at":"1","length":"1 bar","notes":[["1","1 bar","C2",90]]},
        {"do":"add_effect","track":"Bass","effect":"Compressor"},
        {"do":"set_effect","slot":"s3","side_chain":"Pad"}
    ]))
    .unwrap();
    let print = json!({"do":"bounce_in_place","tracks":["Pad","Bass"],"files":"track"});
    assert_eq!(song.render(print)["remarks"], json!([]));
}

#[test]
fn split_bounce_warns_only_for_separate_prints() {
    for (regions, files, warn) in [
        (json!("r1"), "one", true),
        (json!(["r1", "r2"]), "region", true),
        (json!(["r1", "r2"]), "one", false),
    ] {
        let mut song = Song::new();
        song.edit(json!({"do":"split_regions","regions":"r1","at":["2"]}))
            .unwrap();
        let r = song.render(json!({"do":"bounce_in_place","regions":regions,"files":files}));
        let text = r["remarks"].to_string();
        assert_eq!(
            text.contains("r1") && text.contains("r2") && text.contains("one"),
            warn,
            "{r}"
        );
    }
}

#[test]
fn many_held_splits_are_one_remark() {
    let mut song = Song::new();
    song.edit(json!({"do":"split_regions","regions":"r1","at":["1.2","1.3","1.4","2","2.2","2.3","2.4","3","3.2","3.3"]}))
        .unwrap();
    let print = json!({"do":"bounce_in_place","regions":{"track":"Pad"},"files":"region"});
    let remarks = song.render(print)["remarks"].clone();
    assert_eq!(remarks.as_array().unwrap().len(), 1, "{remarks}");
    let text = remarks[0].as_str().unwrap();
    assert!(
        text.contains("from r1 into r2, from r2") && text.contains("2 more"),
        "{text}"
    );
}

#[test]
fn measured_alone_reports_a_muted_folder_or_bus() {
    let mut song = Song::new();
    song.edit(json!([
        {"do":"add_track","kind":"bus","name":"Bus"},
        {"do":"set_output","track":"Pad","to":"Bus"},
        {"do":"create_track_stack","tracks":["Pad"],"kind":"folder","name":"Band"}
    ]))
    .unwrap();
    for (track, id) in [("Bus", "t2"), ("Band", "t3")] {
        song.edit(json!({"do":"set_strip","track":track,"mute":true}))
            .unwrap();
        let r = song.render(json!({"do":"measure","track":"Pad","to":"1.2"}));
        let text = r["remarks"].to_string();
        assert!(text.contains("muted") && text.contains(id), "{r}");
        song.edit(json!({"do":"set_strip","track":track,"mute":false}))
            .unwrap();
    }
}

/// What is rendered against [`moss_project_model::Clip::height`], which the window and `read
/// check` ask too. Each file has a level of its own that grows a little from frame to
/// frame, so every sample says which region is heard, and which part of it.
#[test]
fn overlapping_recordings_sound_in_the_order_of_their_height() {
    const LEVEL: f64 = 0.08;
    const SLOPE: f64 = 2e-7;
    let seeds = std::env::var("MOSS_SEEDS").map_or(4, |s| s.parse().unwrap());
    let mut compared = 0;
    for seed in 0..seeds {
        let mut song = Song(ActionRunner::new("Band"), Rig::new("Anna"));
        let mut rng = moss_project_model::demo::SplitMix64(seed);
        let mut pick = |n: usize| rng.below(n as u64) as usize;
        for file in 0..3 {
            let level = |i| (LEVEL * f64::from(file + 1) + f64::from(i) * SLOPE) as f32;
            let samples: Vec<_> = (0..144_000).map(level).collect();
            let path = song.1.folder().join(format!("Level {file}.wav"));
            moss_media_files::write_wav(
                &path,
                &samples,
                48000.,
                1,
                moss_project_session::Format::Float32,
            )
            .unwrap();
            let track = song.1.project().clips().next().map(|c| c.track);
            song.1
                .import_audio(&path, track, i64::from(file) * 2 * BEAT)
                .unwrap();
            song.1.until("import", |s| {
                s.project().clips().len() == file as usize + 1 && s.jobs().is_empty()
            });
        }
        let track = song.1.project().clips().next().unwrap().track;
        for _ in 0..14 {
            let view = song.0.look(&song.1, &Pointing::default());
            let regions = view["tracks"][0]["regions"].as_array().unwrap();
            let region = regions[pick(regions.len())]["id"].clone();
            let mut at = |from: usize| {
                let sixteenth = from + pick(36);
                let (bar, rest) = (sixteenth / 16 + 1, sixteenth % 16);
                format!("{bar}.{}.{}", rest / 4 + 1, rest % 4 + 1)
            };
            let (first, second) = (at(0), at(12));
            let overlap = ["layer", "trim", "crossfade"][pick(3)];
            let edit = match pick(8) {
                0 => json!({"do":"trim_region","region":region,"from":first}),
                1 => json!({"do":"trim_region","region":region,"to":second}),
                2 => json!({"do":"split_regions","regions":"all","at":[second]}),
                3 | 4 => json!({"do":"move_regions","regions":region,"to":first,
                    "overlap":overlap}),
                5 => json!({"do":"copy_regions","regions":region,"to":first,"times":2,
                    "every":"3 beats","overlap":overlap}),
                6 => json!({"do":"set_region","regions":region,"loop_until":second}),
                _ => json!({"do":"set_region","regions":region,
                    "fade_in_ms":pick(2) * 60,"fade_out_ms":pick(2) * 40}),
            };
            // Some places are impossible, such as a trim to nothing.
            let _ = song.edit(edit);
        }
        let heard = samples(song.render(json!({"do":"export","from":"1","to":"6"})));
        let p = song.1.project();
        let clips: Vec<_> = p.clips_on(track).collect();
        let per_tick = 24_000. / BEAT as f64;
        // Both channels have the same.
        for (i, frame) in heard.as_chunks::<2>().0.iter().enumerate().step_by(997) {
            let tick = i as f64 / per_tick;
            let near = |edge: moss_project_model::Ticks, ms: f64| {
                (edge as f64 - tick).abs() * per_tick < (ms + 12.) * 48.
            };
            // Every pass of a loop fades, and any edge does a little.
            let is_fading = clips.iter().any(|c| {
                c.passes()
                    .any(|(from, to)| near(from, c.fade_in_ms) || near(to, c.fade_out_ms))
            });
            if is_fading {
                continue;
            }
            let at = tick as i64;
            let under = clips
                .iter()
                .filter(|c| c.start <= at && at < c.repeats_until);
            let wanted = under.max_by_key(|c| c.height()).map_or(0., |c| {
                let recording = p.recording(c.source).unwrap();
                let pass = c.passes().find(|(from, to)| (*from..*to).contains(&at));
                let frame = c.frame_in_pass(recording, pass.unwrap().0, tick);
                let name = &p.clip(c.id).unwrap().name;
                let file = name.trim_start_matches("Level ")[..1]
                    .parse::<f64>()
                    .unwrap();
                LEVEL * (file + 1.) + frame * SLOPE
            });
            let found = f64::from(frame[0]);
            assert!(
                (found - wanted).abs() < 3. * SLOPE,
                "seed {seed}, frame {i}: {found} instead of {wanted}"
            );
            compared += usize::from(wanted > 0.);
        }
        // The same stack on another track, and after it was moved or copied as a whole.
        let sounds_like_it = |song: &mut Song, from: &str, to: &str| {
            let other = samples(song.render(json!({"do":"export","from":from,"to":to})));
            let differs = heard
                .iter()
                .zip(&other)
                .position(|(a, b)| (a - b).abs() > 1e-6);
            assert_eq!(differs, None, "seed {seed}, from {from}");
        };
        let first = json!({"do":"set_strip","track":"t1","mute":true});
        let double = json!({"do":"duplicate_track","track":"t1","content":true});
        let doubled = song.edit(double).unwrap();
        song.edit(first).unwrap();
        sounds_like_it(&mut song, "1", "6");
        let all = json!({"track":doubled["done"][0]["track"]});
        song.edit(json!({"do":"move_regions","regions":all,"by":"8 bars"}))
            .unwrap();
        sounds_like_it(&mut song, "9", "14");
        song.edit(json!({"do":"copy_regions","regions":all,"every":"8 bars"}))
            .unwrap();
        sounds_like_it(&mut song, "17", "22");
    }
    assert!(compared > 100 * seeds as usize, "only {compared}");
}

/// As somebody found it: the loud one was put on top of a quiet copy again.
#[test]
fn a_stack_of_recordings_keeps_its_order_when_all_of_it_goes_somewhere() {
    let mut song = Song(ActionRunner::new("Band"), Rig::new("Anna"));
    let path = song.1.folder().join("Loop.wav");
    let samples_of_it = vec![0.5_f32; 96_000];
    let format = moss_project_session::Format::Float32;
    moss_media_files::write_wav(&path, &samples_of_it, 48000., 1, format).unwrap();
    song.1.import_audio(&path, None, 0).unwrap();
    song.1.until("import", |s| {
        s.project().clips().len() == 1 && s.jobs().is_empty()
    });
    song.0.look(&song.1, &Pointing::default());
    song.edit(json!([
        {"do":"copy_regions","regions":"r1","to":"1"},
        {"do":"set_region","regions":"r2","gain_db":-20},
        {"do":"move_regions","regions":"r1","to":"3"},
        {"do":"move_regions","regions":"r1","to":"1"}
    ]))
    .unwrap();
    let mut loud = |from: &str, to: &str, edit: Value| {
        song.edit(edit).unwrap();
        let heard = samples(song.render(json!({"do":"export","from":from,"to":to})));
        assert!((heard[48_000] - 0.5).abs() < 1e-4, "{}", heard[48_000]);
    };
    let both = json!(["r1", "r2"]);
    let swapped = json!(["r2", "r1"]);
    loud(
        "1",
        "2",
        json!({"do":"set_strip","track":"t1","volume_db":0}),
    );
    loud(
        "5",
        "6",
        json!({"do":"copy_regions","regions":both,"to":"5"}),
    );
    loud(
        "7",
        "8",
        json!({"do":"copy_regions","regions":swapped,"to":"7"}),
    );
    let part = json!({"do":"duplicate_part","tracks":["t1"],"from":"1","to":"2","at":"9"});
    loud("9", "10", part);
    loud(
        "3",
        "4",
        json!({"do":"move_regions","regions":swapped,"to":"3"}),
    );
    loud(
        "3",
        "4",
        json!([
            {"do":"duplicate_track","track":"t1","content":true},
            {"do":"set_strip","track":"t1","mute":true}
        ]),
    );
}

/// Two takes of different loudness: the seam of the comp is a short slope between them, and
/// the regions that come out of it meet in one as long.
#[test]
fn a_flattened_comp_keeps_its_crossfades() {
    let mut song = Song(ActionRunner::new("Band"), Rig::new("Anna"));
    for (i, level) in [0.2_f32, 0.6].into_iter().enumerate() {
        let path = song.1.folder().join(format!("Take {i}.wav"));
        let format = moss_project_session::Format::Float32;
        moss_media_files::write_wav(&path, &vec![level; 96_000], 48000., 1, format).unwrap();
        let track = song.1.project().clips().next().map(|c| c.track);
        song.1.import_audio(&path, track, 0).unwrap();
        song.1.until("import", |s| {
            s.project().clips().len() == i + 1 && s.jobs().is_empty()
        });
    }
    song.0.look(&song.1, &Pointing::default());
    song.edit(json!([
        {"do":"pack_takes","regions":["r1","r2"],"as":"folder"},
        {"do":"comp","region":"folder","parts":[["1","1.3",1],["1.3","2",2]]}
    ]))
    .unwrap();
    let slope = |song: &mut Song| {
        let heard = samples(song.render(json!({"do":"export","from":"1","to":"2"})));
        let left: Vec<_> = heard
            .as_chunks::<2>()
            .0
            .iter()
            .map(|frame| frame[0])
            .collect();
        assert!((left[40_000] - 0.2).abs() < 1e-4 && (left[56_000] - 0.6).abs() < 1e-4);
        let middle = &left[40_000..56_000];
        assert!(middle.windows(2).all(|pair| pair[0] <= pair[1] + 1e-6));
        middle
            .iter()
            .filter(|s| (0.201..0.599).contains(*s))
            .count()
    };
    let before = slope(&mut song);
    assert!((470..=480).contains(&before), "{before}");
    let region = song.1.project().clips().next().unwrap().id;
    let flat = song.1.edit(|e| e.flatten_takes(&[region])).unwrap();
    assert_eq!(flat.len(), 2);
    assert!(slope(&mut song).abs_diff(before) <= 2);
}

#[test]
fn a_template_is_saved_beside_the_project_and_replaced_only_on_purpose() {
    let mut song = Song::new();
    let templates = |song: &mut Song| {
        let query = json!({"kind":"templates"});
        let answer = song.0.read(&mut song.1, &Pointing::default(), query);
        let answer = answer.unwrap();
        answer["items"].clone()
    };
    assert_eq!(templates(&mut song), json!([]));
    let before = song.1.editor().document().clone();
    let result = song.render(json!({"do":"save_template","name":"Rock"}));
    assert_eq!(result, json!({"template":"Rock"}));
    assert_eq!(templates(&mut song), json!(["Rock"]));
    let saved = song.0.shared().take_saved_templates();
    assert_eq!(
        saved,
        [("Band".to_owned(), "Rock".to_owned(), String::new())]
    );
    assert!(song.0.shared().take_saved_templates().is_empty());
    assert_eq!(song.1.editor().document(), &before);

    let again = json!({"do":"save_template","name":"Rock"});
    song.refuse(again, r#""replace":true"#);
    song.render(json!({"do":"save_template","name":"Rock","replace":true}));
    let path = json!({"do":"save_template","name":"../Rock"});
    song.refuse(path, "without a slash");
    song.refuse(
        json!([
            {"do":"save_template","name":"Jazz"},
            {"do":"set_strip","track":"Pad","mute":true}
        ]),
        "send this action alone",
    );
    assert_eq!(templates(&mut song), json!(["Rock"]));
    let template = song.1.template("Rock").unwrap();
    let new = song.1.folder().join("New.moss");
    let new = template.begin(&new, song.1.profile.me().clone()).unwrap();
    assert_eq!(new.project().clips().len(), 1);
}

/// What an agent reads in the overview. `null` for a track that plays live.
fn freeze_states(song: &mut Song) -> Vec<Value> {
    let read = json!({"kind":"project"});
    let overview = (song.0).read(&mut song.1, &Pointing::default(), read);
    let tracks = overview.unwrap()["tracks"].clone();
    let tracks = tracks.as_array().unwrap().iter();
    tracks.map(|track| track["freeze"].clone()).collect()
}

#[test]
fn an_agent_freezes_the_tracks_of_a_stack() {
    let mut song = Song::new();
    song.edit(json!([
        {"do":"add_track","kind":"instrument","instrument":"Synth","name":"Bass"},
        {"do":"add_region","track":"Bass","at":"1","length":"1 bar","notes":[["1","1 bar","C2",96]]},
        {"do":"add_track","kind":"audio","name":"Voice"},
        {"do":"create_track_stack","kind":"folder","tracks":["Pad","Bass","Voice"],"name":"Band"}
    ]))
    .unwrap();
    let steps = song.1.history().len();
    let queued = song
        .edit(json!({"do":"freeze_track","track":"Band"}))
        .unwrap();
    assert!(queued["job"].is_u64(), "{queued}");
    assert_eq!(
        freeze_states(&mut song)[1..3],
        ["freezing", "freezing"].map(Value::from)
    );
    let answer = song.finish(&queued);
    assert_eq!(answer["result"]["tracks"], json!(["t1", "t2"]), "{answer}");
    let remarks = answer["result"]["remarks"].to_string();
    assert!(remarks.contains("t3 — “Voice” has no regions"), "{remarks}");
    assert_eq!(song.1.history().len(), steps, "the song stays as it is");
}

#[test]
fn an_edit_of_a_frozen_track_tells_an_agent_which_tracks_refuse_it() {
    let mut song = Song::new();
    song.render(json!({"do":"freeze_track","track":"Pad"}));
    assert_eq!(freeze_states(&mut song), ["frozen".into(), Value::Null]);
    let louder = json!({"do":"change_notes","regions":"r1","choose":{},"velocity":120});
    let before = song.1.editor().document().clone();
    let error = song.edit(louder.clone()).unwrap_err();
    assert_eq!(error.text, "“Pad” is frozen. Unfreeze it first.");
    assert_eq!(song.0.ids_of(&error.frozen), ["t1"]);
    // Also what is more than an edit.
    let arm = json!({"do":"arm_tracks","tracks":["Pad"],"on":true});
    let error = song.edit(arm).unwrap_err();
    assert_eq!(song.0.ids_of(&error.frozen), ["t1"], "{error}");
    assert_eq!(song.1.editor().document(), &before);
    song.edit(json!({"do":"set_strip","track":"Pad","volume_db":-6}))
        .unwrap();
    song.refuse(json!({"do":"freeze_track","track":"Pad"}), "frozen already");

    // A request that unfreezes does nothing else, so that nobody reads "done" for an edit
    // that came too early.
    let both = json!([{"do":"unfreeze_track","track":"Pad"}, louder]);
    song.refuse(both, "send this action alone");
    let done = song
        .edit(json!({"do":"unfreeze_track","track":"Pad"}))
        .unwrap();
    assert_eq!(done["done"][0]["tracks"], json!(["t1"]));
    assert_eq!(freeze_states(&mut song), [Value::Null, Value::Null]);
    song.edit(louder).unwrap();
    song.refuse(
        json!({"do":"unfreeze_track","track":"Pad"}),
        "is not frozen",
    );
}

#[test]
fn an_agent_reads_which_tracks_are_still_frozen() {
    let mut song = Song::new();
    song.edit(json!([
        {"do":"add_track","kind":"instrument","instrument":"Synth","name":"Bass"},
        {"do":"add_region","track":"Bass","at":"1","length":"1 bar","notes":[["1","1 bar","C2",96]]}
    ]))
    .unwrap();
    song.render(json!({"do":"freeze_track","track":"Pad"}));
    // Something is in the place of its file that cannot be deleted like one.
    let folder = std::fs::read_dir(song.1.song().join("freeze")).unwrap();
    for file in folder {
        let path = file.unwrap().path();
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(path).unwrap();
    }
    song.render(json!({"do":"freeze_track","track":"Bass"}));
    let both = json!({"do":"unfreeze_track","tracks":["Pad","Bass"]});
    let done = song.edit(both).unwrap()["done"][0].clone();
    assert_eq!(done["tracks"], json!(["t2"]), "{done}");
    let remarks = done["remarks"].to_string();
    assert!(
        remarks.contains("t1 — The file could not be deleted"),
        "{done}"
    );
    let states = freeze_states(&mut song);
    assert_eq!(states[..2], ["frozen".into(), Value::Null]);
}

/// Its parameters are known only while it runs, but that is not what helps.
#[test]
fn an_agent_that_turns_a_knob_of_a_frozen_plug_in_reads_why_it_cannot() {
    let mut song = Song(ActionRunner::new("Band"), Rig::new("Anna"));
    let (_, slot) = song.1.add_instrument("Bass");
    song.edit(
        json!({"do":"add_region","track":"Bass","at":"1","length":"1 bar",
        "notes":[["1","1 bar","C2",96]]}),
    )
    .unwrap();
    song.1.until("the plug-in has settings", |rig| {
        rig.project().slot(slot).unwrap().state.is_some()
    });
    song.0.look(&song.1, &Pointing::default());
    song.render(json!({"do":"freeze_track","track":"Bass"}));
    let plugins = song.1.plugins.clone();
    song.1
        .until("no plug-in runs", |_| plugins.running().is_empty());
    for edit in [
        json!({"do":"set_parameter","slot":"s1","parameter":7,"value":0.8}),
        json!({"do":"write_automation","target":{"slot":"s1","parameter":7},
            "from":"1","to":"2","line":[0.2,0.8]}),
    ] {
        let error = song.edit(edit).unwrap_err();
        assert!(error.text.contains("“Bass” is frozen."), "{error}");
        assert_eq!(song.0.ids_of(&error.frozen), ["t1"], "{error}");
    }
}

#[test]
fn an_agent_reads_that_a_track_has_changed_and_can_cancel_a_freeze() {
    let mut song = Song::new();
    song.render(json!({"do":"freeze_track","track":"Pad"}));
    song.edit(json!({"do":"set_tempo","at":"1","bpm":90}))
        .unwrap();
    song.1.tick();
    assert_eq!(freeze_states(&mut song)[0], "changed");
    let queued = song
        .edit(json!({"do":"freeze_track","track":"Pad"}))
        .unwrap();
    let job = queued["job"].as_u64().unwrap();
    assert!(song.0.cancel(&mut song.1, job));
    let answer = song.finish(&queued);
    assert!(answer["error"].is_string(), "{answer}");
    assert_eq!(freeze_states(&mut song)[0], "changed");
}
