//! What a person sees in the window, for those who cannot see. Short, because agents
//! pay for every word.

use moss_model::{Choice, Clip, ControlKind, Track, TrackId, TrackKind};
use moss_session::Session;
use serde_json::{Value, json};

use crate::names::{Names, Thing};
use crate::stage::Pointing;
use crate::words::{length, pitch, position};
use crate::{Desk, Problem};

/// Notes, hits or other events that are told at once.
const MOST: usize = 1000;

impl Desk {
    /// The whole project in short: its time, tracks, regions, and what the person
    /// points at. Names and texts in it can come from other people.
    pub fn look(&mut self, session: &Session, pointing: &Pointing) -> Value {
        let (project, names) = (session.project(), self.names());
        let bars = project.bars();
        let place = |tick| position(tick, bars);
        let tracks: Vec<Value> = (project.strips_in_order().into_iter())
            .map(|track| strip(session, names, track))
            .collect();
        let signatures = bars.signatures();
        let cycle = pointing.cycle.map(|(from, to)| [place(from), place(to)]);
        let mut of = |thing| names.of(thing);
        json!({
            "name": project.name(),
            "bpm": project.bpm().get(),
            "time_signatures": signatures
                .map(|(at, signature)| json!([place(at), signature.to_string()]))
                .collect::<Value>(),
            "ends_at": place(project.end()),
            "tracks": tracks,
            "pointing": {
                "regions": pointing.regions.iter().map(|id| of(Thing::Region(*id))).collect::<Value>(),
                "tracks": pointing.tracks.iter().map(|id| of(Thing::Track(*id))).collect::<Value>(),
                "playhead": place(pointing.playhead),
                "cycle": cycle,
            },
        })
    }

    /// What is in one region: notes and controllers, or the hits of a recording, from
    /// the event with the number `skip` on. Positions are those of the song.
    pub fn read_region(
        &mut self,
        session: &Session,
        region: &str,
        skip: usize,
    ) -> Result<Value, Problem> {
        let project = session.project();
        let clip = match self.names().find(region) {
            Some(Thing::Region(id)) => project.clip(id),
            _ => None,
        };
        let clip = clip.ok_or_else(|| {
            Problem::new(format!(
                "there is no region “{region}”. Look at the project again"
            ))
        })?;
        let bars = project.bars();
        let mut about = self::region(session, self.names(), clip);
        let shown = clip.source_start..clip.source_end;
        let page = |events: Vec<Value>| -> (Value, usize) {
            let left = events.len().saturating_sub(skip.saturating_add(MOST));
            (events.into_iter().skip(skip).take(MOST).collect(), left)
        };
        let (events, left) = if clip.kind == TrackKind::Instrument {
            let at = |tick| clip.to_timeline(tick);
            let notes = project.notes(clip.source);
            let notes = notes
                .iter()
                .filter(|note| shown.contains(&note.start))
                .map(|note| {
                    let start = at(note.start);
                    let long = length(note.length, start, bars);
                    json!([position(start, bars), long, pitch(note.key), note.velocity])
                });
            let notes: Vec<_> = notes.collect();
            let controls = project.controls(clip.source);
            let controls = controls
                .iter()
                .filter(|c| shown.contains(&c.tick))
                .map(|control| {
                    json!([
                        position(at(control.tick), bars),
                        controller(control.kind),
                        rounded(f64::from(control.amount))
                    ])
                });
            let controls: Vec<_> = controls.collect();
            about["controllers"] = json!(controls.len());
            if skip == 0 {
                about["first_controllers"] = controls.into_iter().take(MOST).collect();
            }
            about["events_are"] = json!(["position", "length", "pitch", "velocity"]);
            page(notes)
        } else {
            let recording = project.recording(clip.source);
            let found = recording.and_then(|recording| session.analysis(recording.file));
            let Some(found) = found else {
                return Err(Problem::early(
                    "Moss is still looking for the hits in this recording",
                ));
            };
            let hits = found.transients.iter();
            let hits: Vec<_> = hits
                .map(|hit| (hit.frame as i64, f64::from(hit.strength)))
                .collect();
            about["events_are"] = json!(["position", "how clear, from 0 to 1"]);
            let onsets = project.onsets(clip, &hits).into_iter();
            page(
                onsets
                    .map(|hit| {
                        json!([position(hit.at.round() as i64, bars), rounded(hit.strength)])
                    })
                    .collect(),
            )
        };
        about["events"] = events;
        if left > 0 {
            about["more"] = json!(format!("{left} more from number {}", skip + MOST));
        }
        Ok(about)
    }
}

fn strip(session: &Session, names: &mut Names, track: &Track) -> Value {
    let project = session.project();
    let mut about = json!({
        "id": names.of(Thing::Track(track.id)),
        "name": track.name,
        "kind": match track.kind {
            TrackKind::Instrument => "instrument",
            TrackKind::Audio => "audio",
            TrackKind::Bus => "bus",
            TrackKind::Output => "main output",
        },
        "volume_db": rounded(track.volume_db),
        "pan": (track.pan * 100.0).round(),
    });
    if track.muted {
        about["muted"] = json!(true);
    }
    if let Some(output) = track.output.filter(|bus| *bus != TrackId::OUTPUT) {
        about["output"] = json!(names.of(Thing::Track(output)));
    }
    let slots: Vec<Value> = (project.slots(track.id).iter())
        .map(|slot| {
            let mut about = json!({
                "id": names.of(Thing::Slot(slot.id)),
                "name": slot.device.name(),
            });
            if let Some(owner) = session.editor().slot_locked_by(slot.id)
                && let Some(owner) = project.person(owner)
            {
                about["belongs_to"] = json!(owner.name);
            }
            if slot.bypassed {
                about["bypassed"] = json!(true);
            }
            about
        })
        .collect();
    if !slots.is_empty() {
        about["plug_ins"] = json!(slots);
    }
    let sends: Vec<Value> = (project.sends(track.id).iter())
        .map(|send| {
            json!({
                "id": names.of(Thing::Send(send.id)),
                "to": names.of(Thing::Track(send.to)),
                "level_db": rounded(send.level_db),
            })
        })
        .collect();
    if !sends.is_empty() {
        about["sends"] = json!(sends);
    }
    let mut clips: Vec<&Clip> = project.clips_on(track.id).collect();
    clips.sort_by_key(|clip| (clip.start, clip.id));
    if !clips.is_empty() {
        about["regions"] = clips
            .into_iter()
            .map(|clip| region(session, names, clip))
            .collect();
    }
    about
}

fn region(session: &Session, names: &mut Names, clip: &Clip) -> Value {
    let project = session.project();
    let bars = project.bars();
    let mut about = json!({
        "id": names.of(Thing::Region(clip.id)),
        "name": clip.name,
        "at": position(clip.start, bars),
        "length": length(clip.length, clip.start, bars),
    });
    if clip.repeats_until > clip.end() {
        about["loops_until"] = json!(position(clip.repeats_until, bars));
    }
    if clip.muted {
        about["muted"] = json!(true);
    }
    if clip.kind == TrackKind::Audio && clip.gain_db != 0.0 {
        about["gain_db"] = json!(rounded(clip.gain_db));
    }
    if clip.kind == TrackKind::Instrument {
        about["notes"] = json!(project.notes(clip.source).len());
        if let Some(owner) = session.editor().notes_locked_by(clip.source)
            && let Some(owner) = project.person(owner)
        {
            about["belongs_to"] = json!(owner.name);
        }
    }
    if let Some((folder, chosen)) = project.takes_of(clip).zip(clip.chosen) {
        about["takes"] = json!(folder.takes.len());
        about["plays"] = json!(match chosen.choice {
            Choice::Take(_) => folder.name_of(chosen.choice).to_owned(),
            Choice::Comp(_) => format!("{} (a comp)", folder.name_of(chosen.choice)),
        });
    }
    about
}

fn controller(kind: ControlKind) -> String {
    match kind {
        ControlKind::PitchBend => "pitch bend, -1 to 1".into(),
        ControlKind::Pressure => "pressure".into(),
        ControlKind::Controller(1) => "modulation".into(),
        ControlKind::Controller(64) => "sustain pedal".into(),
        ControlKind::Controller(number) => format!("controller {number}"),
        ControlKind::Parameter { parameter, .. } => format!("plug-in parameter {parameter}"),
    }
}

fn rounded(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}
