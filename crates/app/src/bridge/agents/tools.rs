use super::Client;
use moss_actions::{Outcome, Pointing, Position, Problem, Request};
use moss_session::{Audition, Session};
use serde::Deserialize;
use serde_json::{Value, json};

/// Every schema is several hundred words long.
const NAMES: usize = 30;

impl Client {
    pub(super) fn execute(
        &mut self,
        s: &mut Session,
        p: &Pointing,
        tool: &str,
        args: &Value,
    ) -> Result<Value, Problem> {
        if tool == "job" && args == &json!({}) {
            return Err(self.desk.choose_job());
        }
        super::mcp::check_arguments(tool, args)?;
        match tool {
            "look" => Ok(self.desk.look(s, p)),
            "read" => self.desk.read(s, p, args.clone()),
            "find_actions" => {
                let words = args["words"].as_str().unwrap_or_default();
                if words.trim().is_empty() {
                    return Ok(json!(
                        moss_actions::all()
                            .iter()
                            .map(|a| a.name)
                            .collect::<Vec<_>>()
                    ));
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
                Ok(found
                    .into_iter()
                    .map(|a| {
                        let mut example: Value = serde_json::from_str(a.example)
                            .expect("all built-in examples are tested as JSON objects");
                        example["do"] = json!(a.name);
                        json!({"name":a.name,"schema":a.schema(),"example":example})
                    })
                    .collect())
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
                if self.jobs.len() >= 32 {
                    return Err(Problem::new(
                        "Collect completed jobs before starting more work.",
                    ));
                }
                if req
                    .actions
                    .iter()
                    .any(|a| a["do"] == "arm_tracks" && a["on"] == true)
                {
                    use crate::macos::{self, MicrophoneAccess};
                    let denied =
                        !s.has_offline_input() && macos::microphone() == MicrophoneAccess::Denied;
                    self.desk
                        .set_microphone_denied(denied.then_some(macos::MICROPHONE_DENIED));
                }
                match self.desk.perform(s, p, &req)? {
                    Outcome::Done(result) => Ok(result),
                    Outcome::NotYet(why) => Err(Problem {
                        text: why,
                        owner: None,
                        is_early: true,
                    }),
                }
            }
            "undo" => {
                let step = args["step"].as_u64().filter(|n| *n > 0).ok_or_else(|| {
                    Problem::new(
                        r#"Give a positive step number from read history, for example {"step":2}."#,
                    )
                })?;
                self.desk.undo(s, step)?;
                Ok(json!({"undone":step}))
            }
            "transport" => transport(s, args),
            "job" => {
                let id = args["job"].as_u64().ok_or_else(|| self.desk.choose_job())?;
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
    Play { at: Option<String> },
    Stop {},
    Seek { at: String },
    Cycle { from: String, to: String },
    CycleOff {},
}
fn transport(s: &mut Session, args: &Value) -> Result<Value, Problem> {
    let pos = |text| Position(text).read(s.project().bars());
    let command = serde_json::from_value(args.clone()).map_err(|e| {
        Problem::new(format!(r#"{e}. Use at for seek or play and from and to for cycle, for example {{"action":"cycle","from":"1","to":"5"}}."#))
    })?;
    let command = match command {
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
    };
    s.local_transport(command)
        .map_err(|e| Problem::new(e.to_string()))?;
    Ok(json!({"playing":s.transport().playing,"cycle_is_on":s.transport().cycle_is_on}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridge::support::Rig;

    #[test]
    fn reject_bad_arguments_before_running_or_waiting() {
        let mut rig = Rig::new("Anna");
        let (peer, _other) = std::os::unix::net::UnixStream::pair().unwrap();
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
            ("undo", json!({"step":"1"}), "step"),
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

    #[test]
    fn audition_rejects_recording_and_leaves_the_project_alone() {
        let mut rig = Rig::new("Anna");
        let before = rig.editor().document().clone();
        for command in [
            json!({"action":"record"}),
            json!({"action":"play","record":true}),
            json!({"action":"cycle","from":"2","to":"1"}),
        ] {
            assert!(transport(&mut rig, &command).is_err());
        }
        let cycle = json!({"action":"cycle","from":"2","to":"3"});
        assert_eq!(transport(&mut rig, &cycle).unwrap()["cycle_is_on"], true);
        for action in ["seek", "play"] {
            transport(&mut rig, &json!({"action":action,"at":"2"})).unwrap();
        }
        assert!(rig.transport().playing);
        assert!(!rig.transport().recording);
        transport(&mut rig, &json!({"action":"stop"})).unwrap();
        transport(&mut rig, &json!({"action":"cycle_off"})).unwrap();
        assert!(!rig.transport().playing && !rig.transport().recording);
        assert!(!rig.transport().cycle_is_on);
        assert_eq!(rig.editor().document(), &before);
    }

    #[test]
    fn missing_arguments_give_examples_and_outstanding_jobs() {
        let mut rig = Rig::new("Anna");
        let (peer, _other) = std::os::unix::net::UnixStream::pair().unwrap();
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
        let (peer, _other) = std::os::unix::net::UnixStream::pair().unwrap();
        let peer = super::super::Peer::start(peer).unwrap();
        let mut client = Client::new(1, "Codex".into(), peer, true, Default::default());
        let mut find = |words: &str| {
            let args = json!({ "words": words });
            let found = client
                .execute(&mut rig, &Pointing::default(), "find_actions", &args)
                .unwrap();
            let names = found.as_array().unwrap().iter();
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
    }
}
