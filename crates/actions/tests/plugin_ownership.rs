//! What Ben's agent is told where Anna's plug-ins play, which Ben does not have.
#[path = "../../project-session/tests/support.rs"]
mod support;

use moss_actions::{ActionRunner, Outcome, Pointing, Problem, Request};
use moss_project_session::{SharingStatus, computer};
use serde_json::{Value, json};
use support::{Rig, effect, instrument, until};

struct Band {
    anna: Rig,
    ben: Rig,
    /// Ben's.
    desk: ActionRunner,
}

impl Band {
    /// Anna has an organ with a bar of notes on it, and a Synth is Ben's.
    fn new() -> Self {
        let mut anna = Rig::new("Anna");
        let mut ben = Rig::without_project("Ben");
        ben.plugins.uninstall(&instrument());
        ben.plugins.uninstall(&effect());
        anna.share().unwrap();
        anna.until("Anna can copy the invitation", |anna| {
            anna.sharing().status == SharingStatus::Connected && anna.sharing().unsent == 0
        });
        ben.join(&anna.sharing().invite.clone().unwrap());
        anna.add_instrument("Organ");
        let mut band = Self {
            anna,
            ben,
            desk: ActionRunner::new("Band"),
        };
        band.agree();
        let mut agent = ActionRunner::new("Anna's");
        let notes = json!([["1", "1 beat", "C3", 100], ["1.2", "1 beat", "E3", 100]]);
        let actions = json!([{"do":"add_region","track":"Organ","at":"1","length":"1 bar",
            "notes":notes,"name":"Verse"}]);
        perform(&mut agent, &mut band.anna, &actions).unwrap();
        band.act(json!([
            {"do":"add_track","kind":"instrument","instrument":"Synth","name":"Lead"},
            {"do":"add_track","kind":"instrument","name":"Empty"}
        ]));
        band.agree();
        band
    }

    fn agree(&mut self) {
        let rigs = [&mut self.anna, &mut self.ben];
        until(rigs, "both hear everything", |[anna, ben]| {
            let is_done = |rig: &Rig| {
                rig.sharing().status == SharingStatus::Connected
                    && rig.sharing().unsent == 0
                    && rig.jobs().is_empty()
                    && rig.files_on_their_way() == 0
            };
            let has_started = |rig: &Rig| {
                let tracks = rig.project().strips_in_order().into_iter();
                let mut slots = tracks.flat_map(|track| rig.project().slots(track.id));
                slots.all(|slot| slot.state.is_some() || slot.device.plugin().is_none())
            };
            let arrived = |rig: &Rig| {
                let mut clips = rig.project().clips();
                clips.all(|clip| {
                    let sound = rig.region_sound(clip.id);
                    sound == Some(moss_project_session::RegionSound::UpToDate)
                })
            };
            is_done(anna)
                && is_done(ben)
                && has_started(anna)
                && arrived(ben)
                && anna.editor().document() == ben.editor().document()
        });
    }

    #[track_caller]
    fn act(&mut self, actions: Value) -> Value {
        perform(&mut self.desk, &mut self.ben, &actions).unwrap()
    }

    /// Why it does not work. Nothing has changed then.
    #[track_caller]
    fn refused(&mut self, action: Value) -> Problem {
        let before = self.ben.editor().document().clone();
        let why = perform(&mut self.desk, &mut self.ben, &json!([action])).unwrap_err();
        assert!(*self.ben.editor().document() == before);
        why
    }

    #[track_caller]
    fn read(&mut self, query: Value) -> Value {
        let found = self.desk.read(&mut self.ben, &Pointing::default(), query);
        found.unwrap()
    }

    /// Anna's region.
    fn verse(&mut self) -> Value {
        self.read(json!({"kind":"strip","track":"Organ"}))["regions"][0]["id"].clone()
    }

    /// Ben measures everything now.
    fn measure(&mut self) -> Value {
        self.job(json!({"do":"measure"}))["result"].clone()
    }

    /// The end of something that takes a while.
    fn job(&mut self, action: Value) -> Value {
        let job = self.act(json!([action]))["job"].clone();
        for () in support::attempts() {
            self.ben.tick();
            let job = self.desk.job(&mut self.ben, job.as_u64().unwrap()).unwrap();
            if job["finished"] == true {
                return job;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        panic!("it is still busy");
    }

    /// Ben bounces Anna's track and exports the mix. Both fail with these words, unless
    /// he allows that something is missing.
    #[track_caller]
    fn render_only_if_allowed(&mut self, words: &[&str]) {
        let place = json!({"do":"bounce_in_place","tracks":["Organ"],"original":"delete"});
        for mut action in [place, json!({"do":"export"})] {
            let before = self.ben.editor().document().clone();
            let error = self.job(action.clone())["error"].clone();
            assert_says(error.as_str().unwrap(), words);
            assert_says(error.as_str().unwrap(), &["\"without_missing\":true"]);
            assert!(*self.ben.editor().document() == before);
            action["without_missing"] = json!(true);
            let done = self.job(action);
            let remarks = done["result"]["remarks"].to_string();
            assert_says(&remarks, &["Bridge"]);
            let mut clips = self.ben.project().clips();
            assert!(clips.any(|c| c.name == "Bridge" && !c.muted), "{done}");
        }
        self.ben
            .undo(moss_project_model::UndoScope::Everything)
            .ok();
    }
}

fn perform(desk: &mut ActionRunner, rig: &mut Rig, actions: &Value) -> Result<Value, Problem> {
    let request = json!({"label":"Test","actions":actions});
    let request: Request = serde_json::from_value(request).unwrap();
    for () in support::attempts() {
        match desk.perform(rig, &Pointing::default(), &request)? {
            Outcome::Done(answer) => return Ok(answer),
            Outcome::NotYet(_) => rig.tick(),
        };
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    panic!("it never got what it waits for");
}

#[track_caller]
fn assert_says(text: &str, words: &[&str]) {
    for word in words {
        assert!(text.contains(word), "“{word}” is not in: {text}");
    }
}

#[test]
fn an_effect_that_only_anna_hears_is_told_wherever_the_mix_is_read() {
    let mut band = Band::new();
    band.act(json!([{"do":"add_track","kind":"bus","name":"Room"}]));
    band.agree();
    let bus = band.anna.project().strips_in_order();
    let bus = bus.iter().find(|track| track.name == "Room").unwrap().id;
    band.anna.insert_plugin(bus, effect(), None).unwrap();
    band.agree();
    let words = [
        concat!("missing here and cannot be heard on this ", computer!()),
        "buses",
    ];

    let check = band.read(json!({"kind":"check"}));
    let rows = check["effects_not_heard"]["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 1, "{check}");
    assert_says(rows[0][2].as_str().unwrap(), &words);
    let strip = band.read(json!({"kind":"strip","track":"Room"}));
    assert_says(&strip["plug_ins"][0]["not_heard"].to_string(), &words);
    assert_says(&band.measure().to_string(), &words);

    // Anna hears it.
    let mut hers = ActionRunner::new("Anna's");
    for query in [
        json!({"kind":"check"}),
        json!({"kind":"strip","track":"Room"}),
    ] {
        let answer = hers
            .read(&mut band.anna, &Pointing::default(), query)
            .unwrap();
        assert!(!answer.to_string().contains("not_heard"), "{answer}");
    }
    // It is in the file of a track.
    let organ = band.anna.project().strips_in_order();
    let organ = organ.iter().find(|t| t.name == "Organ").unwrap().id;
    band.anna.insert_plugin(organ, effect(), None).unwrap();
    band.agree();
    let strip = band.read(json!({"kind":"strip","track":"Organ"}));
    assert!(!strip.to_string().contains("not_heard"), "{strip}");
}

#[test]
fn a_sound_that_is_on_its_way_is_told_apart_from_one_that_never_comes() {
    let mut band = Band::new();
    let region = band.ben.project().clips().next().unwrap().id;
    let notes = json!([["3", "1 beat", "G3", 100]]);
    let mut hers = ActionRunner::new("Anna's");
    let copy = json!([{"do":"add_region","track":"Organ","at":"3","length":"1 bar",
        "notes":notes,"name":"Bridge"}]);
    perform(&mut hers, &mut band.anna, &copy).unwrap();
    // Anna's computer has sent the notes, but no sound of them.
    until([&mut band.anna, &mut band.ben], "the notes", |[_, ben]| {
        ben.project().clips().len() == 2
    });
    let new = band.ben.project().clips().find(|c| c.id != region).unwrap();
    assert_eq!(
        band.ben.region_sound(new.id),
        Some(moss_project_session::RegionSound::NoSound)
    );
    let words = ["is on its way", "in a few seconds"];
    assert_says(&band.read(json!({"kind":"check"})).to_string(), &words);
    assert_says(&band.measure().to_string(), &words);
    band.render_only_if_allowed(&words);

    band.anna.close();
    let ben = &mut band.ben;
    ben.until("Anna is gone", |ben| {
        ben.people().iter().all(|p| p.is_me || !p.is_online)
    });
    let words = ["comes from Anna", "not connected"];
    assert_says(&band.read(json!({"kind":"check"})).to_string(), &words);
    assert_says(&band.measure().to_string(), &words);
    band.render_only_if_allowed(&words);
}

#[test]
fn a_refusal_names_anna_and_what_ben_can_do_instead() {
    let mut band = Band::new();
    let organ = band.read(json!({"kind":"strip","track":"Organ"}));
    let slot = organ["plug_ins"][0]["id"].clone();
    let region = band.verse();

    // Names are data, and stand beside the advice.
    let ways = [
        "Anna",
        "fader",
        "automation",
        "effect of your own",
        "take_over",
    ];
    let set = json!({"do":"set_parameter","slot":slot,"parameter":"Knob","value":1});
    let why = band.refused(set);
    assert_says(&why.text, &ways);
    assert_eq!(why.owner.as_deref(), Some("Anna"));
    let query = json!({"kind":"parameters","slot":slot});
    let why = band.desk.read(&mut band.ben, &Pointing::default(), query);
    let why = why.unwrap_err();
    assert_says(&why.text, &ways);
    assert_eq!(why.owner.as_deref(), Some("Anna"));
    let all = band.read(json!({"kind":"knobs","track":"Organ"}));
    assert_says(&all["items"][0]["unknown"].to_string(), &ways);
    assert_eq!(all["items"][0]["owner"], "Anna");

    let why = band.refused(json!({"do":"add_effect","track":"Organ","effect":"Arpeggiator"}));
    let words = ["instrument of this track", "belongs to Anna", "of your own"];
    assert_says(&why.text, &words);
    assert_eq!(why.owner.as_deref(), Some("Anna"));

    let own = "copy the region to an instrument track of your own";
    let ways = ["Anna", own, "copy_regions", "take_over"];
    for action in [
        json!({"do":"transpose","regions":[region],"semitones":2}),
        json!({"do":"quantize","regions":[region],"grid":"1/16"}),
    ] {
        let why = band.refused(action);
        assert_says(&why.text, &ways);
        assert_eq!(why.owner.as_deref(), Some("Anna"));
    }
    let all = band.act(json!([
        {"do":"copy_regions","regions":[region],"to":"5","track":"Lead"},
        {"do":"transpose","regions":"all","semitones":2}
    ]));
    let left = &all["done"][1]["left_out"][0];
    assert_says(&left["reason"].to_string(), &ways);
    assert_eq!(left["owner"], "Anna");
    let add = json!({"do":"add_notes","region":region,"notes":[["1","1 beat","C4",100]]});
    assert_says(&band.refused(add).text, &["Anna", own, "take_over"]);
}

#[test]
fn a_region_that_annas_instrument_plays_says_so() {
    let mut band = Band::new();
    let verse = band.verse();
    for track in ["Empty", "Organ"] {
        let copy = json!([{"do":"copy_regions","regions":[verse],"to":"5","track":track}]);
        let done = band.act(copy);
        let copied = &done["done"][0];
        let who = json!([{"instrument":"Fake Organ","owner":"Anna"}]);
        assert_eq!(copied["played_by"], who, "{done}");
        let words = ["Anna", "instrument track of your own"];
        assert_says(&copied["sound"].to_string(), &words);
        let step = done["step"].as_u64().unwrap();
        band.desk.undo(&mut band.ben, step).unwrap();
    }
    // Ben's own instrument plays the copy, and Ben may change it.
    let done = band.act(json!([
        {"do":"copy_regions","regions":[verse],"to":"5","track":"Lead","as":"mine"},
        {"do":"transpose","regions":["mine"],"semitones":2}
    ]));
    assert!(done["done"][0]["played_by"].is_null(), "{done}");
    assert!(done["done"][1]["left_out"].is_null(), "{done}");
}

#[test]
fn an_agent_takes_over_a_plug_in_that_is_installed() {
    let mut band = Band::new();
    let verse = band.verse();
    let organ = band.read(json!({"kind":"strip","track":"Organ"}));
    let slot = organ["plug_ins"][0]["id"].clone();
    let take = json!({"do":"take_over","slots":[slot]});
    let why = band.refused(take.clone());
    let not_here = concat!("not installed on this ", computer!());
    assert_says(&why.text, &["Fake Organ", not_here]);

    band.ben.plugins.install(&instrument());
    let done = band.act(json!([take]));
    let id = band.ben.project().clips().next().unwrap().sound_from;
    let slot = band.ben.project().instrument(id).unwrap().id;
    assert_eq!(band.ben.editor().slot_locked_by(slot), None);
    band.act(json!([{"do":"transpose","regions":[verse],"semitones":2}]));
    band.agree();
    let step = done["step"].as_u64().unwrap();
    band.desk.undo(&mut band.ben, step).unwrap();
    assert!(band.ben.editor().slot_locked_by(slot).is_some());
}
