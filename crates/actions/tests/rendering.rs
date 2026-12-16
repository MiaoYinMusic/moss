//! Exercise the render queue through the same requests agents send.
#[path = "../../session/tests/support.rs"]
mod support;
use moss_actions::{Desk, Outcome, Pointing, Problem, Request};
use moss_model::TICKS_PER_QUARTER as BEAT;
use moss_session::{BounceSource, Destination, FilesPerBounce, InPlaceOptions};
use serde_json::{Value, json};
use support::Rig;

struct Song(Desk, Rig);

impl Song {
    fn new() -> Self {
        let mut song = Self(Desk::new("Band"), Rig::new("Anna"));
        song.edit(json!([
            {"do":"add_track","kind":"instrument","instrument":"Synth","name":"Pad"},
            {"do":"add_region","track":"Pad","at":"1","length":"4 bars","notes":[["1","4 bars","C3",96]]}
        ])).unwrap();
        song
    }
    fn edit(&mut self, actions: Value) -> Result<Value, Problem> {
        let actions = if actions.is_array() {
            actions
        } else {
            json!([actions])
        };
        let request: Request =
            serde_json::from_value(json!({"label":"Print","actions":actions})).unwrap();
        let Outcome::Done(answer) = self
            .0
            .perform(&mut self.1, &Pointing::default(), &request)?
        else {
            panic!("unexpected wait")
        };
        Ok(answer)
    }
    fn finish(&mut self, queued: &Value) -> Value {
        for _ in 0..4000 {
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
    moss_session::Session::read_render(
        std::path::Path::new(result["files"][0].as_str().unwrap()),
        |s, _| {
            samples.extend_from_slice(s);
            true
        },
    )
    .unwrap();
    samples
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
    let result = song.render(json!({"do":"measure","from":"5","to":"7","each":"1 bar"}));
    assert!(result["rows"][0][3].is_number(), "{result}");
    assert!(result["rows"][1][3].is_null(), "{result}");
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
    moss_media::write_wav(&path, &ramp, 48000., 1, moss_media::Format::Float32).unwrap();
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
    moss_media::write_wav(&path, &wave, 48000., 1, moss_media::Format::Float32).unwrap();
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
