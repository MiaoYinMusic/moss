//! Carry out the calls of MCP tools. `mcp.rs` describes the tools, and `plugins`
//! carries out the tool `plugin`.

use super::Client;
use crate::presenters::together::Together;
use crate::project_window::people_panel::QUIETEST_DB;
use moss_actions::{
    ActionRunner, Outcome, Pointing, Position, Problem, Request, Undo, Waiting, position,
};
use moss_project_model::{OverlappingAudio, OverlappingMidi};
use moss_project_session::{
    Audition, CallStatus, FollowState, KEYBOARD_TRANSPOSE, MOST_VOLUME_DB, PersonState,
    PluginFavorites, Session, catalog_key,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::num::NonZeroUsize;

/// Every schema is several hundred words long.
const NAMES: usize = 30;

impl Client {
    #[cfg(test)]
    pub(super) fn execute(
        &mut self,
        s: &mut Session,
        p: &Pointing,
        tool: &str,
        args: &Value,
    ) -> Result<Value, Problem> {
        self.execute_waiting(s, p, tool, args, &mut Waiting::default())
    }

    pub(super) fn execute_waiting(
        &mut self,
        s: &mut Session,
        p: &Pointing,
        tool: &str,
        args: &Value,
        waiting: &mut Waiting,
    ) -> Result<Value, Problem> {
        if tool == "job" && args == &json!({}) {
            return Err(self.desk.choose_job(s));
        }
        super::mcp::check_arguments(tool, args)?;
        match tool {
            "look" => Ok(self.desk.look(s, p)),
            "read" => self.desk.read(s, p, args.clone()),
            "find_actions" => {
                let words = args["words"].as_str().unwrap_or_default();
                if words.trim().is_empty() {
                    let names: Vec<_> = moss_actions::all().iter().map(|a| a.name).collect();
                    return Ok(json!({"actions":names}));
                }
                let separate = || words.split([' ', ',', '\n']).filter(|w| !w.is_empty());
                let count = separate().count();
                if count > NAMES || words.len() > NAMES * 64 {
                    return Err(Problem::new(format!(
                        "Give at most {NAMES} action names at a time, not {count}, or search with a few words."
                    )));
                }
                let mut found = moss_actions::find(words);
                let named = |name| separate().any(|word| word == name);
                let names = found.iter().filter(|a| named(a.name)).count();
                found.sort_by_key(|a| !named(a.name));
                found.truncate(names.max(3));
                let found: Vec<_> = found
                    .into_iter()
                    .map(|a| {
                        let mut example: Value = serde_json::from_str(a.example)
                            .expect("all built-in examples are tested as JSON objects");
                        example["do"] = json!(a.name);
                        json!({"name":a.name,"schema":a.schema(),"example":example})
                    })
                    .collect();
                Ok(json!({"actions":found}))
            }
            "do" | "measure" => {
                let req: Request = if tool == "measure" {
                    let mut action = args.clone();
                    action["do"] = json!("measure");
                    Request {
                        label: "Measure".into(),
                        actions: vec![action],
                        id: None,
                    }
                } else {
                    Request::parse(args.clone())?
                };
                if req.actions.iter().any(|a| {
                    (a["do"] == "arm_tracks" || a["do"] == "monitor_tracks") && a["on"] == true
                }) {
                    use crate::macos::{self, MicrophoneAccess};
                    let denied =
                        !s.has_offline_input() && macos::microphone() == MicrophoneAccess::Denied;
                    self.desk
                        .set_microphone_denied(denied.then_some(macos::MICROPHONE_DENIED));
                }
                match self.desk.perform_waiting(s, p, &req, waiting)? {
                    Outcome::Done(result) => Ok(result),
                    Outcome::NotYet(why) => Err(Problem {
                        is_early: true,
                        ..Problem::new(why)
                    }),
                }
            }
            "undo" => self.desk.undo(s, Undo::parse(args.clone())?),
            "transport" => transport(&mut self.desk, s, args),
            "call" => call(s, args),
            "favorites" => favorites(s, args),
            "job" => {
                let id = args["job"]
                    .as_u64()
                    .ok_or_else(|| self.desk.choose_job(s))?;
                if let Some(job) = self.jobs.get(&id)
                    && args["cancel"] != true
                {
                    return Ok(job.state.clone());
                }
                if args["cancel"] == true {
                    self.desk.cancel(s, id);
                }
                self.desk.job(s, id)
            }
            _ => Err(Problem::new("Choose a tool from tools/list.")),
        }
    }
}
#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Transport {
    Play {
        at: Option<String>,
    },
    Stop {},
    Seek {
        at: String,
    },
    Cycle {
        from: String,
        to: String,
    },
    CycleOff {},
    AuditionTake {
        region: String,
        take: usize,
        from: Option<String>,
        to: Option<String>,
    },
    StopAudition {},
    SetPunchRange {
        from: Option<String>,
        to: Option<String>,
        on: Option<bool>,
    },
    OverlappingAudio {
        mode: Option<String>,
    },
    OverlappingMidi {
        mode: Option<String>,
    },
    KeyboardTranspose {
        semitones: i8,
    },
    PlayTogether {
        on: Option<bool>,
    },
}
fn transport(desk: &mut ActionRunner, s: &mut Session, args: &Value) -> Result<Value, Problem> {
    let pos = |text| Position(text).read(s.project().bars());
    let command = serde_json::from_value(args.clone()).map_err(|e| {
        Problem::new(format!(r#"{e}. Use at for seek or play, from and to for cycle or set_punch_range, region and take for audition_take, mode for overlapping_audio and overlapping_midi, semitones for keyboard_transpose, and on for play_together, for example {{"action":"cycle","from":"1","to":"5"}}."#))
    })?;
    let command = match command {
        Transport::OverlappingAudio { mode } => {
            if let Some(mode) = mode {
                let mode = OverlappingAudio::named(&mode)
                    .ok_or_else(|| Problem::new("Set mode to take_folder or new_region."))?;
                s.set_overlapping_audio(mode);
            }
            return Ok(local_state(desk, s));
        }
        Transport::OverlappingMidi { mode } => {
            if let Some(mode) = mode {
                let mode = OverlappingMidi::named(&mode)
                    .ok_or_else(|| Problem::new("Set mode to take_folder or merge."))?;
                s.set_overlapping_midi(mode);
            }
            return Ok(local_state(desk, s));
        }
        Transport::Play { at } => Audition::Play(at.map(pos).transpose()?),
        Transport::Stop {} => Audition::Stop,
        Transport::Seek { at } => Audition::Seek(pos(at)?),
        Transport::Cycle { from, to } => {
            let range = (pos(from)?, pos(to)?);
            if range.0 >= range.1 {
                return Err(Problem::new("Choose a cycle end after its start."));
            }
            Audition::Cycle(Some(range))
        }
        Transport::CycleOff {} => Audition::Cycle(None),
        Transport::SetPunchRange { from, to, on } => {
            let range = match (from, to) {
                (Some(from), Some(to)) => Some((pos(from)?, pos(to)?)),
                (None, None) => s.transport().punch,
                _ => None,
            }
            .ok_or_else(|| Problem::new("Give both from and to for the punch range."))?;
            Audition::Punch(range, on.unwrap_or(true))
        }
        Transport::AuditionTake {
            region,
            take,
            from,
            to,
        } => {
            let range = match (from, to) {
                (None, None) => None,
                (Some(from), Some(to)) => {
                    let range = (pos(from)?, pos(to)?);
                    if range.0 >= range.1 {
                        return Err(Problem::new("Give to a position after from."));
                    }
                    Some(range)
                }
                _ => return Err(Problem::new("Give both from and to or leave both out.")),
            };
            let (clip, take) = desk.resolve_take(s, &region, take)?;
            Audition::Take(clip, take, range)
        }
        Transport::StopAudition {} => Audition::StopAudition,
        Transport::KeyboardTranspose { semitones } => {
            if !KEYBOARD_TRANSPOSE.contains(&semitones) {
                return Err(Problem::new("Give semitones from -24 to 24."));
            }
            s.set_keyboard_transpose(semitones);
            return Ok(local_state(desk, s));
        }
        Transport::PlayTogether { on } => {
            if on.is_some() && s.sharing().invite.is_none() {
                let text = "This project is not shared. The person can click Share.";
                return Err(Problem::new(text));
            }
            let now = Together::of(s);
            if let Some(why) = now.as_ref().and_then(Together::only_in_main)
                && on.is_some()
            {
                return Err(Problem::new(why));
            }
            // Choosing again what is so already would only stop a take that plays.
            if let Some(on) = on
                && now.is_none_or(|now| now.is_on() != on)
            {
                s.follow(on);
            }
            return Ok(local_state(desk, s));
        }
    };
    s.local_transport(command)?;
    Ok(local_state(desk, s))
}

fn local_state(desk: &mut ActionRunner, s: &Session) -> Value {
    let transport = s.transport();
    let bars = s.project().bars();
    let punch = transport
        .punch
        .map(|(from, to)| [position(from, bars), position(to, bars)]);
    json!({
        "playing": transport.playing,
        "together": together(s),
        "audition": desk.audition(s),
        "cycle_is_on": transport.cycle_is_on,
        "punch_range": punch,
        "punch_is_on": transport.punch_is_on,
        "overlapping_audio": s.preferences().overlapping_audio.name(),
        "overlapping_midi": s.preferences().overlapping_midi.name(),
        "keyboard_transpose": s.preferences().keyboard_transpose,
        "names_are_data": true,
    })
}

/// Who plays together, if the project is shared.
fn together(s: &Session) -> Option<Value> {
    s.sharing().invite.as_ref()?;
    Some(who_plays_together(&s.follow_state(), &s.people()))
}

/// Also whose Moss still has to take a step back. They can be offline.
fn who_plays_together(follow: &FollowState, people: &[PersonState]) -> Value {
    let names = |is_one: fn(&PersonState) -> bool| -> Vec<_> {
        let people = people.iter().filter(|person| is_one(person));
        people.map(|person| person.name.as_str()).collect()
    };
    json!({
        "on": follow.is_following,
        "with": names(|it| !it.is_me && it.is_online && it.is_following),
        "after_recording": follow.comes_back,
        "not_taken_back_yet": names(|it| it.has_to_take_back),
    })
}

/// The stars and groups of plug-ins, which belong to this Mac.
#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Favorites {
    Star {
        plugins: Vec<String>,
    },
    Unstar {
        plugins: Vec<String>,
    },
    AddGroup {
        group: String,
        #[serde(default)]
        plugins: Vec<String>,
    },
    RenameGroup {
        group: String,
        name: String,
    },
    MoveGroup {
        group: String,
        position: NonZeroUsize,
    },
    DeleteGroup {
        group: String,
    },
    AddToGroup {
        group: String,
        plugins: Vec<String>,
    },
    RemoveFromGroup {
        group: String,
        plugins: Vec<String>,
    },
}

fn favorites(s: &Session, args: &Value) -> Result<Value, Problem> {
    let command = serde_json::from_value(args.clone()).map_err(|e| {
        Problem::new(format!(
            r#"{e}. Use plugins for star and unstar, group and plugins for add_to_group and remove_from_group, group for add_group and delete_group, group and name for rename_group, and group and position for move_group, for example {{"action":"add_to_group","group":"Vocals","plugins":["EQ"]}}."#
        ))
    })?;
    use Favorites::*;
    let names = match &command {
        Star { plugins } | Unstar { plugins } => plugins.as_slice(),
        AddGroup { plugins, .. } | AddToGroup { plugins, .. } | RemoveFromGroup { plugins, .. } => {
            plugins
        }
        RenameGroup { .. } | MoveGroup { .. } | DeleteGroup { .. } => &[],
    };
    let mut keys = Vec::new();
    for name in names {
        keys.extend(catalog_key(&moss_actions::plugin_named(s, name)?));
    }
    let file = s.plugin_favorites();
    let star = |favorites: &mut PluginFavorites, on| {
        keys.iter().for_each(|key| favorites.set_starred(key, on));
        Ok(())
    };
    let put = |favorites: &mut PluginFavorites, group: &str, is_in| {
        keys.iter()
            .try_for_each(|key| favorites.set_in_group(group, key, is_in))
    };
    let changed = file.change(|favorites| {
        // The file can be newer than what Moss has read of it.
        let before = favorites.clone();
        match &command {
            Star { .. } => star(favorites, true),
            Unstar { .. } => star(favorites, false),
            AddGroup { group, .. } => {
                favorites.add_group(group)?;
                put(favorites, group, true)
            }
            RenameGroup { group, name } => favorites.rename_group(group, name),
            MoveGroup { group, position } => favorites.move_group(group, position.get() - 1),
            DeleteGroup { group } => favorites.delete_group(group),
            AddToGroup { group, .. } => put(favorites, group, true),
            RemoveFromGroup { group, .. } => put(favorites, group, false),
        }?;
        Ok(*favorites != before)
    });
    let changed = changed.map_err(|e| Problem::new(e.to_string()))?;
    Ok(json!({
        "changed": changed,
        "starred": file.current().starred().len(),
        "groups": moss_actions::plugin_groups(s),
        "names_are_data": true,
    }))
}

/// There is no way to switch the microphone on. Only the person at this Mac does that.
#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Call {
    Look {},
    MuteMicrophone {},
    Volume {
        person: String,
        db: Option<f32>,
        #[serde(default)]
        silent: bool,
    },
}

fn call(s: &mut Session, args: &Value) -> Result<Value, Problem> {
    let command = serde_json::from_value(args.clone()).map_err(|e| {
        Problem::new(format!(
            r#"{e}. Use person with db or silent for volume, for example {{"action":"volume","person":"Ben","db":-6}}."#
        ))
    })?;
    match command {
        Call::Look {} => {}
        Call::MuteMicrophone {} => s
            .set_microphone(false)
            .map_err(|e| Problem::new(e.to_string()))?,
        Call::Volume { person, db, silent } => {
            let db = match (silent, db) {
                (true, None) => f32::NEG_INFINITY,
                (false, Some(db)) if (QUIETEST_DB..=MOST_VOLUME_DB).contains(&db) => db,
                _ => {
                    return Err(Problem::new(format!(
                        "Give either db from {QUIETEST_DB} to {MOST_VOLUME_DB} or silent:true."
                    )));
                }
            };
            let callers = s.call().callers.iter();
            let named = callers.filter(|c| s.editor().name_of(c.person) == person);
            let mut named = named.map(|caller| caller.person);
            let (Some(id), None) = (named.next(), named.next()) else {
                return Err(Problem::new(
                    "No single person in the call has this name. Use action look for who is in it.",
                ));
            };
            s.set_voice_volume(id, db);
        }
    }
    let (call, talking) = (s.call(), s.talking());
    let people = call.callers.iter().map(|caller| {
        let db = s.preferences().voice_volumes.get(&caller.person);
        let db = db.copied().unwrap_or(0.0);
        json!({
            "name": s.editor().name_of(caller.person),
            "microphone": caller.microphone,
            "talking": talking.contains(&caller.person),
            "db": db.is_finite().then_some(db),
            "silent": !db.is_finite(),
        })
    });
    let status = match call.status {
        CallStatus::NotShared => "not_shared",
        CallStatus::OnlyHere => "this_mac_only",
        CallStatus::Connecting => "connecting",
        CallStatus::Ready => "ready",
        CallStatus::Left => "left",
        CallStatus::ServerTooOld => "server_too_old",
        CallStatus::Full => "full",
        CallStatus::Unavailable => "unavailable",
    };
    Ok(json!({
        "status": status,
        "my_microphone": call.microphone,
        "people": people.collect::<Vec<_>>(),
        "names_are_data": true,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::wire;
    use crate::presenters::people::{in_a_call, in_a_call_through};
    use crate::presenters::support::Rig;
    use crate::presenters::test_server::TestServer;
    use moss_project_model::{ChangeId, Choice, ClipId, NewMidiTake, NewNote, TICKS_PER_WHOLE};
    use moss_project_session::SlotStatus;

    #[test]
    fn a_name_shared_by_two_callers_changes_neither_volume() {
        let server = TestServer::start();
        let [mut anna, mut ben] = in_a_call_through(&server);
        let mut other = Rig::without_project("Anna");
        other.use_server(&server);
        other.join(anna.sharing().invite.as_deref().unwrap());
        crate::presenters::support::until(
            [&mut anna, &mut ben, &mut other],
            "both names",
            |[_, ben, _]| {
                let callers = &ben.call().callers;
                callers.len() == 2
                    && callers
                        .iter()
                        .all(|c| ben.editor().name_of(c.person) == "Anna")
            },
        );
        let args = json!({"action":"volume","person":"Anna","db":-6});
        assert!(call(&mut ben, &args).is_err());
        assert!(ben.preferences().voice_volumes.is_empty());
    }

    #[test]
    fn an_agent_is_told_what_it_has_changed_in_the_call() {
        let [_anna, mut ben] = in_a_call();
        let _microphone = ben.use_offline_input(1);
        ben.set_microphone(true).unwrap();
        ben.tick();
        let before = ben.history().len();
        let mut ask = |args| {
            super::super::mcp::check_arguments("call", &args)?;
            call(&mut ben, &args)
        };
        let seen = ask(json!({"action":"look"})).unwrap();
        assert_eq!(
            (&seen["status"], &seen["my_microphone"]),
            (&json!("ready"), &json!(true))
        );
        assert_eq!(
            seen["people"][0],
            json!({
                "name":"Anna", "microphone":false, "talking":false, "db":0.0, "silent":false
            })
        );
        assert_eq!(seen.as_object().unwrap().len(), 4);
        assert!(ask(json!({"action":"volume","person":"Anna","db":null,"silent":true})).is_err());
        let muted = ask(json!({"action":"mute_microphone"})).unwrap();
        assert_eq!(muted["my_microphone"], false);

        let mut volume = |person: &str, db: f64| {
            ask(json!({"action":"volume","person":person,"db":db}))
                .map(|mut it| it["people"][0].take())
        };
        let soft = volume("Anna", -12.0).unwrap();
        assert_eq!(
            (&soft["db"], &soft["silent"]),
            (&json!(-12.0), &json!(false))
        );
        // The panel would show the first as silent, and the others would be something else.
        for db in [-40.0, 12.5, 1e39, -1e39] {
            assert!(volume("Anna", db).is_err(), "{db}");
        }
        assert!(volume("Ben", 0.0).is_err(), "he does not hear himself");
        let silent = ask(json!({"action":"volume","person":"Anna","silent":true})).unwrap();
        assert_eq!(silent["people"][0]["silent"], true);
        assert!(ben.tick().project.is_empty());
        assert_eq!(ben.history().len(), before);
        assert!(!ben.call().microphone);
    }

    #[test]
    fn nobody_but_the_person_switches_the_microphone_on() {
        let mut rig = Rig::new("Anna");
        let calls = json!({"action":"look"});
        let seen = call(&mut rig, &calls).unwrap();
        assert_eq!(seen["status"], "not_shared");
        rig.share().unwrap();
        rig.tick();
        let seen = call(&mut rig, &calls).unwrap();
        // The people sit beside each other.
        assert_eq!(seen["status"], "this_mac_only");
        assert_eq!(seen["my_microphone"], false);
        for action in ["unmute_microphone", "microphone_on", "join", "talk"] {
            assert!(call(&mut rig, &json!({"action":action})).is_err());
        }
        let on = json!({"action":"mute_microphone","on":false});
        assert!(call(&mut rig, &on).is_err());
        assert!(call(&mut rig, &json!({"action":"mute_microphone"})).is_ok());
        assert!(!rig.call().microphone);
        for args in [
            json!({"person":"Ben"}),
            json!({"person":"Ben","db":0,"silent":true}),
        ] {
            let mut args = args;
            args["action"] = json!("volume");
            assert!(call(&mut rig, &args).is_err());
        }
        // No word for it in any action of the song either.
        let names = moss_actions::all().iter().map(|action| action.name);
        assert!(names.clone().count() > 50);
        assert!(
            !names
                .into_iter()
                .any(|name| name.contains("microphone") || name.contains("call"))
        );
    }

    #[test]
    fn reject_bad_arguments_before_running_or_waiting() {
        let mut rig = Rig::new("Anna");
        let (peer, _other) = wire::UnixStream::pair().unwrap();
        let mut client = Client::new(
            1,
            "Codex".into(),
            super::super::Peer::start(peer).unwrap(),
            true,
            Default::default(),
        );
        let p = Pointing::default();
        let seed = client
            .execute(
                &mut rig,
                &p,
                "do",
                &json!({"label":"Cue","actions":[{"do":"add_marker","name":"Cue","at":"1"}]}),
            )
            .unwrap();
        let before = rig.editor().document().clone();
        let mut bad = Vec::new();
        for (tool, args, field) in [
            (
                "undo",
                json!({"step":seed["step"],"dry_run":true}),
                "dry_run",
            ),
            ("undo", json!({"step":true}), "step"),
            ("undo", json!({"step":"Ben 1"}), "steps"),
            ("job", json!({"job":1,"cancell":true}), "cancell"),
            ("job", json!({"job":1,"cancel":"true"}), "cancel"),
            ("find_actions", json!({"word":"rename_song"}), "word"),
            ("find_actions", json!({"words":false}), "words"),
            ("look", json!({"name":"x"}), "name"),
            ("transport", json!({"action":"play","at":null}), "at"),
            ("measure", json!({"do":"export"}), "do"),
            ("measure", json!({"track":false}), "track"),
        ] {
            let result = client.execute(&mut rig, &p, tool, &args);
            if !result.is_err_and(|e| e.text.contains(field)) {
                bad.push(args);
            }
        }
        assert!(bad.is_empty(), "{bad:?}");
        assert_eq!(rig.editor().document(), &before);
    }

    fn with_takes() -> (Rig, Client, ClipId) {
        let mut rig = Rig::new("Local");
        let (track, slot) = rig.add_instrument("Keys");
        let takes = [60, 62, 64].map(|key| NewMidiTake {
            start: 0,
            end: 8 * TICKS_PER_WHOLE,
            notes: vec![NewNote {
                start: 4 * TICKS_PER_WHOLE,
                length: TICKS_PER_WHOLE,
                key,
                velocity: 100,
                hold: Default::default(),
            }],
            ..Default::default()
        });
        let clip = rig
            .edit(|e| e.record_midi_takes(track, None, &takes, Some(2)))
            .unwrap();
        rig.select_track(Some(track));
        rig.until("the instrument is ready", |s| {
            s.slot_state(slot).status == SlotStatus::Ready
                && s.project().slot(slot).unwrap().state.is_some()
        });
        let (peer, _other) = wire::UnixStream::pair().unwrap();
        let peer = super::super::Peer::start(peer).unwrap();
        let mut client = Client::new(1, "Agent".into(), peer, true, Default::default());
        client
            .execute(&mut rig, &Pointing::default(), "look", &json!({}))
            .unwrap();
        (rig, client, clip)
    }

    fn listen(client: &mut Client, rig: &mut Rig, args: Value) -> Result<Value, Problem> {
        client.execute(rig, &Pointing::default(), "transport", &args)
    }

    #[test]
    fn a_take_plays_from_rest_or_in_the_running_song() {
        let (mut rig, mut client, clip) = with_takes();
        let before = rig.editor().document().clone();
        let play = json!({"action":"audition_take","region":"r1","take":2,"from":"5","to":"7"});
        let stop = json!({"action":"stop_audition"});
        for playing in [false, true] {
            if playing {
                listen(&mut client, &mut rig, json!({"action":"play","at":"6"})).unwrap();
            }
            let reply = listen(&mut client, &mut rig, play.clone()).unwrap();
            assert_eq!(reply["playing"], playing);
            assert_eq!(
                reply["audition"],
                json!({"region":"r1","take":2,"from":"5","to":"7","state":"playing"})
            );
            let a = rig.auditioned_take().unwrap();
            assert_eq!(a.clip, clip);
            assert!(a.is_playing && !a.is_held);
            let look = client.desk.look(&rig, &Pointing::default());
            assert_eq!(look["pointing"]["audition"], reply["audition"]);
            for _ in 0..2 {
                let reply = listen(&mut client, &mut rig, stop.clone()).unwrap();
                assert_eq!(reply["playing"], playing);
                assert_eq!(reply.get("audition"), Some(&Value::Null));
                assert!(rig.auditioned_take().is_none());
            }
        }
        assert_eq!(rig.editor().document(), &before);
    }

    #[test]
    fn a_take_must_exist_and_its_range_be_in_order() {
        let (mut rig, mut client, _) = with_takes();
        for (mut args, why) in [
            (json!({"take":4}), "Take 4 is not in r1"),
            (json!({"take":2,"from":"5"}), "from and to"),
            (json!({"take":2,"to":"7"}), "from and to"),
            (json!({"take":2,"from":"7","to":"5"}), "after"),
            (json!({"take":2,"from":"5","to":"5"}), "after"),
        ] {
            args["action"] = json!("audition_take");
            args["region"] = json!("r1");
            let error = listen(&mut client, &mut rig, args).unwrap_err();
            assert!(error.text.contains(why), "{error}");
            assert!(rig.auditioned_take().is_none());
        }
    }

    #[test]
    fn auditions_obey_the_same_limits_as_play() {
        let (mut rig, mut client, _) = with_takes();
        let play = json!({"action":"audition_take","region":"r1","take":2});
        let stop = json!({"action":"stop_audition"});
        let mut refused = |rig: &mut Rig| {
            let error = listen(&mut client, rig, json!({"action":"play"})).unwrap_err();
            for args in [play.clone(), stop.clone()] {
                assert_eq!(listen(&mut client, rig, args).unwrap_err(), error);
                assert!(rig.auditioned_take().is_none());
            }
        };
        rig.follow(true);
        refused(&mut rig);
        assert!(rig.follow_state().is_following);
        rig.follow(false);
        rig.record().unwrap();
        refused(&mut rig);
        assert!(rig.transport().recording);
        rig.cancel_recording();
    }

    #[test]
    fn audition_commands_leave_a_held_take_alone() {
        let (mut rig, mut client, clip) = with_takes();
        let p = rig.project();
        let first = p.takes_of(p.clip(clip).unwrap()).unwrap().takes[0].id;
        rig.audition_take(clip, first, None, true).unwrap();
        let held = rig.auditioned_take().unwrap();
        for args in [
            json!({"action":"audition_take","region":"r1","take":2}),
            json!({"action":"stop_audition"}),
        ] {
            let error = listen(&mut client, &mut rig, args).unwrap_err();
            assert!(error.text.contains("release"), "{error}");
            assert_eq!(rig.auditioned_take(), Some(held));
        }
        let read = listen(&mut client, &mut rig, json!({"action":"overlapping_midi"})).unwrap();
        assert_eq!(read["audition"]["take"], 1);
        let stopped = listen(&mut client, &mut rig, json!({"action":"stop"})).unwrap();
        assert_eq!(stopped.get("audition"), Some(&Value::Null));
    }

    /// Like a click on the half that is lit.
    #[test]
    fn choosing_alone_again_leaves_a_take_playing() {
        let (mut rig, mut client, _) = with_takes();
        rig.use_server(&crate::presenters::test_server::TestServer::start());
        rig.share().unwrap();
        let play = json!({"action":"audition_take","region":"r1","take":2});
        let alone = json!({"action":"play_together","on":false});
        let reply = listen(&mut client, &mut rig, play).unwrap();
        let again = listen(&mut client, &mut rig, alone).unwrap();
        assert_eq!(again["together"]["on"], false);
        assert_eq!(again["audition"], reply["audition"]);
        assert!(rig.auditioned_take().is_some());
    }

    #[test]
    fn audition_keeps_the_take_number_this_connection_read() {
        let (mut rig, mut client, clip) = with_takes();
        let read = json!({"kind":"takes","region":"r1"});
        let pointing = Pointing::default();
        client.execute(&mut rig, &pointing, "read", &read).unwrap();
        let p = rig.project();
        let takes = &p.takes_of(p.clip(clip).unwrap()).unwrap().takes;
        let (first, second) = (takes[0].id, takes[1].id);
        rig.edit(|e| e.delete_take(Choice::Take(first))).unwrap();
        let play = |take| json!({"action":"audition_take","region":"r1","take":take});
        let reply = listen(&mut client, &mut rig, play(2)).unwrap();
        assert_eq!(rig.auditioned_take().unwrap().take, second);
        assert_eq!(reply["audition"]["take"], 2);
        let mut other = ActionRunner::with_shared("Other", client.desk.shared());
        let look = other.look(&rig, &pointing);
        assert_eq!(look["pointing"]["audition"]["take"], 1);
        let error = listen(&mut client, &mut rig, play(1)).unwrap_err();
        assert!(
            error.text.contains("Read the takes of r1 again."),
            "{error}"
        );
        let edit = json!({"do":"edit_take","region":"r1","take":1,"name":"Soft"});
        let args = json!({"label":"Rename","actions":[edit]});
        let refused = client
            .execute(&mut rig, &pointing, "do", &args)
            .unwrap_err();
        assert!(refused.text.contains(&error.text), "{refused}");
    }

    /// The takes count anew in each of them, so the number can mean another one.
    #[test]
    fn a_take_plays_only_in_the_alternative_that_was_read() {
        let (mut rig, mut client, clip) = with_takes();
        let slow = rig.new_alternative("Slow").unwrap();
        let p = rig.project();
        let first = p.takes_of(p.clip(clip).unwrap()).unwrap().takes[0].id;
        rig.edit(|e| e.delete_take(Choice::Take(first))).unwrap();
        let read = json!({"kind":"takes","region":"r1"});
        let play = json!({"action":"audition_take","region":"r1","take":2});
        let pointing = Pointing::default();
        rig.open_alternative(ChangeId::MAIN).unwrap();
        client.execute(&mut rig, &pointing, "read", &read).unwrap();
        rig.open_alternative(slow).unwrap();
        let error = listen(&mut client, &mut rig, play.clone()).unwrap_err();
        assert!(error.text.contains("“Slow”"), "{error}");
        assert!(rig.auditioned_take().is_none());
        client.execute(&mut rig, &pointing, "read", &read).unwrap();
        listen(&mut client, &mut rig, play).unwrap();
        assert!(rig.auditioned_take().is_some());
    }

    #[test]
    fn audition_rejects_recording_and_leaves_the_project_alone() {
        let mut desk = ActionRunner::new("Agent");
        let mut rig = Rig::new("Anna");
        let before = rig.editor().document().clone();
        for command in [
            json!({"action":"record"}),
            json!({"action":"play","record":true}),
            json!({"action":"cycle","from":"2","to":"1"}),
        ] {
            assert!(transport(&mut desk, &mut rig, &command).is_err());
        }
        let cycle = json!({"action":"cycle","from":"2","to":"3"});
        let reply = transport(&mut desk, &mut rig, &cycle).unwrap();
        assert_eq!(reply["cycle_is_on"], true);
        for action in ["seek", "play"] {
            transport(&mut desk, &mut rig, &json!({"action":action,"at":"2"})).unwrap();
        }
        assert!(rig.transport().playing);
        assert!(!rig.transport().recording);
        transport(&mut desk, &mut rig, &json!({"action":"stop"})).unwrap();
        transport(&mut desk, &mut rig, &json!({"action":"cycle_off"})).unwrap();
        assert!(!rig.transport().playing && !rig.transport().recording);
        assert!(!rig.transport().cycle_is_on);
        assert_eq!(rig.editor().document(), &before);
    }

    #[test]
    fn an_agent_sets_and_switches_autopunch_without_playing_or_editing() {
        let mut desk = ActionRunner::new("Agent");
        let mut rig = Rig::new("Keys");
        let before = (rig.editor().document().clone(), rig.history().len());
        let mut ask = |args: Value| {
            super::super::mcp::check_arguments("transport", &args)?;
            transport(&mut desk, &mut rig, &args)
        };
        let empty = ask(json!({"action":"overlapping_audio"})).unwrap();
        assert_eq!(empty.get("punch_range"), Some(&Value::Null));
        assert_eq!(empty["punch_is_on"], false);
        let switch = |on: bool| json!({"action":"set_punch_range","on":on});
        for on in [true, false] {
            assert!(ask(switch(on)).unwrap_err().text.contains("from and to"));
        }
        let set = json!({"action":"set_punch_range","from":"3","to":"5"});
        let range = json!(["3", "5"]);
        let reply = ask(set).unwrap();
        assert_eq!(reply["punch_range"], range);
        assert_eq!(reply["punch_is_on"], true);
        for on in [false, true] {
            let reply = ask(switch(on)).unwrap();
            assert_eq!(reply["punch_is_on"], on);
            assert_eq!(reply["punch_range"], range);
        }
        ask(switch(false)).unwrap();
        let reply = ask(json!({"action":"set_punch_range"})).unwrap();
        assert_eq!(reply["punch_is_on"], true);
        let reply = ask(json!({"action":"cycle","from":"2","to":"6"})).unwrap();
        assert_eq!(reply["punch_range"], range);
        assert_eq!(reply["punch_is_on"], true);
        assert!(!rig.transport().playing && !rig.transport().recording);
        assert_eq!(rig.editor().document(), &before.0);
        assert_eq!(rig.history().len(), before.1);
    }

    #[test]
    fn autopunch_follows_the_same_local_transport_rules_as_cycle() {
        let mut desk = ActionRunner::new("Agent");
        let mut rig = Rig::new("Keys");
        let set = json!({"action":"set_punch_range","from":"3","to":"5","on":false});
        rig.follow(true);
        let error = transport(&mut desk, &mut rig, &set).unwrap_err();
        assert!(error.text.contains("shared playback"));
        assert_eq!(rig.transport().punch, None);
        rig.follow(false);
        let reply = transport(&mut desk, &mut rig, &set).unwrap();
        assert_eq!(reply["punch_range"], json!(["3", "5"]));
        assert_eq!(reply["punch_is_on"], false);
    }

    #[test]
    fn bad_ranges_and_changes_during_recording_leave_autopunch_alone() {
        let mut desk = ActionRunner::new("Agent");
        let mut rig = Rig::new("Keys");
        let (track, _) = rig.add_instrument("Keys");
        rig.select_track(Some(track));
        rig.tick();
        let set = json!({"action":"set_punch_range","from":"1","to":"2","on":true});
        transport(&mut desk, &mut rig, &set).unwrap();
        let range = rig.transport().active_punch();
        for bad in [
            json!({"action":"set_punch_range","from":"3"}),
            json!({"action":"set_punch_range","to":"3"}),
            json!({"action":"set_punch_range","from":"3","to":"2"}),
            json!({"action":"set_punch_range","from":"1","to":"1.1.1.1.5"}),
        ] {
            assert!(transport(&mut desk, &mut rig, &bad).is_err());
            assert_eq!(rig.transport().active_punch(), range);
        }
        rig.record().unwrap();
        let off = json!({"action":"set_punch_range","on":false});
        let error = transport(&mut desk, &mut rig, &off).unwrap_err();
        assert!(error.text.contains("recording"));
        assert!(rig.transport().recording);
        assert_eq!(rig.transport().active_punch(), range);
        rig.cancel_recording();
    }

    #[test]
    fn an_agent_reads_and_sets_what_recordings_do_over_others() {
        let mut desk = ActionRunner::new("Agent");
        let mut rig = Rig::new("Anna");
        let before = rig.editor().document().clone();
        let mut ask = |args: Value| {
            super::super::mcp::check_arguments("transport", &args)?;
            transport(&mut desk, &mut rig, &args)
        };
        let read = json!({"action":"overlapping_audio"});
        let now = |answer: Value| answer["overlapping_audio"].clone();
        assert_eq!(now(ask(read.clone()).unwrap()), "take_folder");
        let set = json!({"action":"overlapping_audio","mode":"new_region"});
        assert_eq!(now(ask(set).unwrap()), "new_region");
        assert_eq!(now(ask(read.clone()).unwrap()), "new_region");
        for wrong in [
            json!({"action":"overlapping_audio","mode":"merge"}),
            json!({"action":"overlapping_audio","at":"2"}),
            json!({"action":"stop","mode":"take_folder"}),
        ] {
            assert!(ask(wrong).is_err());
        }
        let wrong = json!({"action":"overlapping_audio","semitones":2});
        let error = ask(wrong).unwrap_err();
        assert!(
            error
                .text
                .contains("mode for overlapping_audio and overlapping_midi")
        );
        assert_eq!(now(ask(json!({"action":"stop"})).unwrap()), "new_region");
        assert_eq!(rig.editor().document(), &before);
        assert_eq!(
            rig.preferences().overlapping_audio,
            OverlappingAudio::NewRegion
        );
    }

    #[test]
    fn an_agent_reads_and_sets_whether_recorded_notes_become_takes() {
        let mut desk = ActionRunner::new("Agent");
        let mut rig = Rig::new("Anna");
        let mut ask = |args: Value| {
            super::super::mcp::check_arguments("transport", &args)?;
            transport(&mut desk, &mut rig, &args)
        };
        let read = json!({"action":"overlapping_midi"});
        let now = |answer: Value| answer["overlapping_midi"].clone();
        assert_eq!(now(ask(read.clone()).unwrap()), "merge");
        let set = json!({"action":"overlapping_midi","mode":"take_folder"});
        assert_eq!(now(ask(set).unwrap()), "take_folder");
        // The other one is a choice of its own.
        let audio = ask(json!({"action":"overlapping_audio"})).unwrap();
        assert_eq!(audio["overlapping_audio"], "take_folder");
        let wrong = json!({"action":"overlapping_midi","mode":"new_region"});
        assert!(ask(wrong).is_err());
        assert_eq!(now(ask(read).unwrap()), "take_folder");
        assert_eq!(
            rig.preferences().overlapping_midi,
            OverlappingMidi::TakeFolder
        );
    }

    #[test]
    fn an_agent_stars_and_groups_plug_ins_of_this_mac() {
        use crate::presenters::support::{effect, instrument};
        let mut rig = Rig::new("Anna");
        let (track, _) = rig.add_instrument("Organ");
        rig.insert_plugin(track, effect(), None).unwrap();
        let before = (rig.editor().document().clone(), rig.history().len());
        let ask = |args: Value| {
            super::super::mcp::check_arguments("favorites", &args)?;
            favorites(&rig, &args)
        };
        let done = ask(json!({"action":"star","plugins":["eq","Fake Gain (VST3)"]})).unwrap();
        assert_eq!(done["changed"], true);
        assert_eq!((&done["starred"], &done["groups"]), (&json!(2), &json!([])));
        let again = ask(json!({"action":"star","plugins":["EQ"]})).unwrap();
        assert_eq!(again["changed"], false);
        let path = rig.profile.folder().join("plug-in-favorites.txt");
        let with_eq = std::fs::read(&path).unwrap();
        let done = ask(json!({"action":"unstar","plugins":["EQ"]})).unwrap();
        assert_eq!(done["starred"], 1);
        // Somebody puts the older file back.
        std::fs::write(&path, with_eq).unwrap();
        let done = ask(json!({"action":"unstar","plugins":["EQ"]})).unwrap();
        assert_eq!(
            (&done["changed"], &done["starred"]),
            (&json!(true), &json!(1))
        );
        let gain = catalog_key(&effect().into()).unwrap();
        assert!(rig.plugin_favorites().current().is_starred(&gain));

        let new = json!({"action":"add_group","group":"Vocals","plugins":["EQ","Fake Gain"]});
        ask(new.clone()).unwrap();
        ask(json!({"action":"add_group","group":"Drums"})).unwrap();
        ask(json!({"action":"move_group","group":"drums","position":1})).unwrap();
        ask(json!({"action":"rename_group","group":"Vocals","name":"Voice"})).unwrap();
        ask(json!({"action":"add_to_group","group":"Drums","plugins":["Gate"]})).unwrap();
        let out = json!({"action":"remove_from_group","group":"Voice","plugins":["EQ"]});
        assert_eq!(
            ask(out).unwrap()["groups"],
            json!([
                {"name":"Drums","built_in":["Gate"],"installed":0},
                {"name":"Voice","built_in":[],"installed":1}
            ])
        );
        let now = rig.plugin_favorites().current();
        for (args, why) in [
            (json!({"action":"star","plugins":["Echo"]}), "Unknown"),
            // All of them or none.
            (json!({"action":"star","plugins":["EQ","Echo"]}), "Unknown"),
            (json!({"action":"star"}), "Use plugins for star"),
            (json!({"action":"star","plugins":[]}), "plugins"),
            (
                json!({"action":"star","plugins":["EQ"],"group":"Voice"}),
                "group",
            ),
            (
                json!({"action":"move_group","group":"Voice","position":0}),
                "position",
            ),
            (json!({"action":"add_group","group":"voice"}), "already"),
            (json!({"action":"add_group","group":" "}), "Enter a name"),
            (
                json!({"action":"delete_group","group":"Vocals"}),
                "no plug-in group",
            ),
        ] {
            let error = ask(args).unwrap_err().text;
            assert!(error.contains(why), "{error}");
        }
        let organ = catalog_key(&instrument().into()).unwrap();
        assert!(!now.is_starred(&organ));
        assert_eq!(rig.plugin_favorites().current(), now);
        let done = ask(json!({"action":"delete_group","group":"Voice"})).unwrap();
        assert_eq!(done["groups"].as_array().unwrap().len(), 1);
        assert!(rig.plugin_favorites().current().is_starred(&gain));
        // Not in the song, and so not in its history.
        let after = (rig.editor().document().clone(), rig.history().len());
        assert!(before == after);
    }

    #[test]
    fn the_undo_tool_takes_single_actions() {
        let mut rig = Rig::new("Anna");
        let (peer, _other) = wire::UnixStream::pair().unwrap();
        let peer = super::super::Peer::start(peer).unwrap();
        let mut client = Client::new(1, "Codex".into(), peer, true, Default::default());
        let mut call = |tool: &str, args: Value| {
            let answer = client.execute(&mut rig, &Pointing::default(), tool, &args);
            let tracks = rig.project().tracks_in_order();
            let names: Vec<_> = tracks.iter().map(|track| track.name.clone()).collect();
            (answer, names)
        };
        let add = |name: &str| json!({"do":"add_track","name":name,"kind":"audio"});
        let (step, _) = call("do", json!({"label":"Mics","actions":[add("L"), add("R")]}));
        let step = step.unwrap()["step"].take();
        for wrong in [json!([]), json!(1), json!(["1"])] {
            let (answer, names) = call("undo", json!({"step":step,"actions":wrong}));
            assert!(answer.unwrap_err().text.contains("actions"));
            assert_eq!(names, ["L", "R"]);
        }
        let (undone, names) = call("undo", json!({"step":step,"actions":[1]}));
        assert_eq!(names, ["R"]);
        let (_, names) = call("undo", json!({"step":undone.unwrap()["step"]}));
        assert_eq!(names, ["L", "R"]);
    }

    #[test]
    fn an_agent_transposes_the_keyboard_of_the_person_only() {
        use moss_midi_input::Message;
        let mut transport_desk = ActionRunner::new("Agent");
        let mut rig = Rig::new("Anna");
        let before = (rig.editor().document().clone(), rig.history().len());
        let mut set = |rig: &mut Rig, args| {
            super::super::mcp::check_arguments("transport", &args)?;
            transport(&mut transport_desk, rig, &args)
        };
        let args = |semitones: Value| json!({"action":"keyboard_transpose","semitones":semitones});
        let done = set(&mut rig, args(json!(2))).unwrap();
        assert_eq!(done["keyboard_transpose"], 2);
        assert_eq!(done["playing"], false);
        for bad in [json!(25), json!(-25), json!(300), json!(1.5), Value::Null] {
            assert!(set(&mut rig, args(bad)).is_err());
        }
        assert!(set(&mut rig, json!({"action":"keyboard_transpose"})).is_err());
        rig.keyboards.inject(moss_project_session::MidiEvent {
            source: 1,
            host_time: 1,
            channel: 0,
            message: Message::NoteOn {
                key: 60,
                velocity: 90,
            },
        });
        rig.tick();
        let mut desk = moss_actions::ActionRunner::new("Codex");
        let mut read = |rig: &mut Rig| {
            let asked = json!({"kind":"pointing"});
            desk.read(rig, &Pointing::default(), asked).unwrap()
        };
        let seen = read(&mut rig);
        assert_eq!(seen["held_keys"], json!(["D3"]));
        assert_eq!(seen["keyboard_transpose"], 2);
        set(&mut rig, args(json!(0))).unwrap();
        assert!(read(&mut rig).get("keyboard_transpose").is_none());
        let after = (rig.editor().document().clone(), rig.history().len());
        assert_eq!(after, before);
    }

    /// The same choice as Alone or Together in the window, and it calls the others.
    #[test]
    fn an_agent_reads_and_chooses_whether_the_person_plays_together() {
        use crate::presenters::support::{until, wait_for_message};
        let mut desk = ActionRunner::new("Agent");
        let mut ask = |rig: &mut Rig, args: Value| {
            super::super::mcp::check_arguments("transport", &args)?;
            transport(&mut desk, rig, &args)
        };
        let read = json!({"action":"play_together"});
        let set = |on| json!({"action":"play_together","on":on});
        let mut alone = Rig::new("Sam");
        assert_eq!(
            ask(&mut alone, read.clone()).unwrap()["together"],
            Value::Null
        );
        let error = ask(&mut alone, set(true)).unwrap_err();
        assert!(error.text.contains("not shared"), "{error}");
        assert!(!alone.follow_state().is_following);

        let [mut anna, mut ben] = crate::presenters::people::in_a_call();
        let nobody = json!({"on":false,"with":[],"after_recording":false,"not_taken_back_yet":[]});
        assert_eq!(ask(&mut ben, read.clone()).unwrap()["together"], nobody);
        // Asking twice changes nothing.
        for _ in 0..2 {
            assert_eq!(ask(&mut ben, set(true)).unwrap()["together"]["on"], true);
        }
        let is_in = |rig: &Rig| rig.follow_state().is_following;
        until([&mut anna, &mut ben], "Anna comes in", |[anna, ben]| {
            let people = ben.people();
            is_in(anna) && people.len() == 2 && people.iter().all(|person| person.is_following)
        });
        let both =
            json!({"on":true,"with":["Anna"],"after_recording":false,"not_taken_back_yet":[]});
        assert_eq!(ask(&mut ben, read.clone()).unwrap()["together"], both);
        // After a recording he plays on alone. Together is still chosen, and starts nobody.
        let (track, _) = ben.add_instrument("Keys");
        ben.select_track(Some(track));
        ben.record().unwrap();
        ben.record().unwrap();
        let plays_on =
            json!({"on":false,"with":["Anna"],"after_recording":true,"not_taken_back_yet":[]});
        assert_eq!(ask(&mut ben, set(true)).unwrap()["together"], plays_on);
        assert!(ben.transport().playing);
        ben.stop();
        ask(&mut ben, set(false)).unwrap();
        wait_for_message([&mut anna, &mut ben], "Ben is out", |[anna, _]| {
            anna.people().iter().filter(|it| it.is_following).count() == 1
        });
        assert!(is_in(&anna) && !is_in(&ben));
        let without =
            json!({"on":false,"with":["Anna"],"after_recording":false,"not_taken_back_yet":[]});
        assert_eq!(ask(&mut ben, read.clone()).unwrap()["together"], without);

        // In another alternative there is nobody to play with, and it hears why.
        until([&mut anna, &mut ben], "he can make one", |[_, ben]| {
            ben.new_alternative("Slow").is_ok()
        });
        for on in [false, true] {
            let error = ask(&mut ben, set(on)).unwrap_err();
            let why = "Play Together works only in Main. You are in “Slow”.";
            assert_eq!(error.text, why);
        }
        assert!(!is_in(&ben));
        assert_eq!(ask(&mut ben, read).unwrap()["together"]["on"], false);
        let mut people = ben.people();
        for person in &mut people {
            person.is_online = false;
            person.has_to_take_back = !person.is_me;
        }
        let waits =
            json!({"on":false,"with":[],"after_recording":false,"not_taken_back_yet":["Anna"]});
        assert_eq!(who_plays_together(&ben.follow_state(), &people), waits);
    }

    #[test]
    fn missing_arguments_give_examples_and_outstanding_jobs() {
        let mut rig = Rig::new("Anna");
        let (peer, _other) = wire::UnixStream::pair().unwrap();
        let mut client = Client::new(
            1,
            "Codex".into(),
            super::super::Peer::start(peer).unwrap(),
            true,
            Default::default(),
        );
        for (tool, field) in [
            ("job", "Outstanding jobs: none"),
            ("undo", "step"),
            ("read", "kind"),
            ("do", "label"),
        ] {
            let e = client
                .execute(&mut rig, &Pointing::default(), tool, &json!({}))
                .unwrap_err();
            assert!(e.text.contains(field) && e.text.contains("example"), "{e}");
        }
    }

    #[test]
    fn named_actions_all_come_with_their_schemas() {
        let mut rig = Rig::new("Anna");
        let (peer, _other) = wire::UnixStream::pair().unwrap();
        let peer = super::super::Peer::start(peer).unwrap();
        let mut client = Client::new(1, "Codex".into(), peer, true, Default::default());
        let mut find = |words: &str| {
            let args = json!({ "words": words });
            let found = client
                .execute(&mut rig, &Pointing::default(), "find_actions", &args)
                .unwrap();
            let names = found["actions"].as_array().unwrap().iter();
            names
                .map(|a| a["name"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        };
        let mut four = find("add_section, set_signature set_tempo add_track");
        four.sort();
        assert_eq!(
            four,
            ["add_section", "add_track", "set_signature", "set_tempo"]
        );
        assert_eq!(find("set_group")[0], "set_group");
        assert_eq!(find("swing the drums").len(), 3);
        let names: Vec<_> = moss_actions::all().iter().map(|a| a.name).collect();
        assert_eq!(find(&names[..30].join(" ")).len(), 30);
        let args = json!({"words": names[..31].join(", ")});
        let error = client.execute(&mut rig, &Pointing::default(), "find_actions", &args);
        assert!(error.unwrap_err().text.contains("30"));

        let args = json!({"words":"capture_midi"});
        let found = client
            .execute(&mut rig, &Pointing::default(), "find_actions", &args)
            .unwrap();
        let capture = &found["actions"][0];
        assert_eq!(capture["schema"]["properties"], json!({}));
        assert_eq!(capture["example"], json!({"do":"capture_midi"}));
    }
}
