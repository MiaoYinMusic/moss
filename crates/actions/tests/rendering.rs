//! Exercise the render queue through the same requests agents send.
#[path = "../../session/tests/support.rs"]
mod support;
use moss_actions::{Desk, Outcome, Pointing, Problem, Request};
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
