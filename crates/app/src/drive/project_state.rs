//! What a script sees of the open project: the same text for the same project,
//! whoever has it open.

use std::fmt::Write;

use gpui::App;
use moss_project_model::{Automated, ChangeId, MIN_VOLUME_DB, Project, Track, TrackId, TrackKind};
use moss_project_session::{AutomationMode, CallStatus, Session, SharingStatus, SlotStatus};

use crate::application;
use crate::project_window::layout::MENUS_HEIGHT;
use crate::project_window::workspace::Workspace;

pub fn read(cx: &mut App) -> String {
    let mut out = String::new();
    // Writing to a string cannot fail.
    let _ = match application::project(cx) {
        Some(workspace) => {
            // run-two-windows.sh reads this line privately, then removes it from the dump.
            let include_invite = std::env::var("MOSS_DRIVE_INCLUDE_INVITE").as_deref() == Ok("1");
            write_all(&mut out, workspace.read(cx), include_invite)
        }
        None => writeln!(out, "no project is open"),
    };
    if let Some(library) = crate::settings::plugins_tab::library(cx) {
        let progress = library.read(cx).progress();
        if progress.done < progress.total && !progress.paused {
            let _ = writeln!(out, "looking for plug-ins");
        }
    }
    // Reading the engine meters again would steal the peaks from the mixer.
    if let Some(window) = cx
        .windows()
        .into_iter()
        .find_map(|w| w.downcast::<crate::project_window::ProjectWindow>())
        && let Ok(shell) = window.read(cx)
    {
        let _ = writeln!(
            out,
            "meter {:.5} {:.5}",
            shell.meters.levels[0], shell.meters.levels[1]
        );
        let _ = writeln!(out, "dropouts {}", shell.meters.underruns);
        for (track, _) in shell.timeline.read(cx).global_rows() {
            let _ = writeln!(out, "global {}", track.name().0);
        }
        if shell.timeline.read(cx).files.is_some() {
            let _ = window.update(cx, |shell, window, cx| {
                shell.timeline.update(cx, |timeline, cx| {
                    if let Some(plan) = timeline.file_preview(window.modifiers(), cx) {
                        for region in plan.regions {
                            if let Some(end) = region.end {
                                let _ = writeln!(
                                    out,
                                    "preview {:?} start {} end {}",
                                    region.file.name, region.start, end
                                );
                            }
                        }
                    }
                });
            });
        }
        // As the command `size` takes it, so without the menus that Linux has in the window.
        let _ = window.update(cx, |_, window, _| {
            let size = window.viewport_size();
            let (width, height) = (size.width.as_f32(), size.height.as_f32() - MENUS_HEIGHT);
            let place = window.window_bounds().get_bounds().origin;
            let (x, y) = (place.x.as_f32(), place.y.as_f32());
            let _ = writeln!(out, "window {width:.0}x{height:.0} at {x:.0},{y:.0}");
        });
    }
    out
}

fn write_all(out: &mut String, w: &Workspace, include_invite: bool) -> std::fmt::Result {
    let (session, project) = (w.session(), w.project());
    writeln!(out, "project {:?}", project.name())?;
    let editor = session.editor();
    if editor.alternatives().len() > 1 {
        writeln!(out, "alternative {}", editor.alternative_name())?;
    }
    let signatures = project.bars().signatures();
    let signatures: Vec<_> = signatures
        .map(|(tick, signature)| format!("{signature}@{tick}"))
        .collect();
    writeln!(
        out,
        "tempo {} signatures {}",
        project.bpm().get(),
        signatures.join(" ")
    )?;
    for (tick, key) in project.keys().iter() {
        writeln!(out, "key {key}@{tick}")?;
    }
    for c in project.chords() {
        writeln!(out, "chord {}+{} \"{}\"", c.start, c.length, c.chord)?;
    }
    let colour = |rgb: Option<u32>| rgb.map(|v| format!(" colour #{v:06x}")).unwrap_or_default();
    for point in project.tempo_points() {
        if point.id.is_none() && point.bend.is_none() {
            continue; // The line above says it.
        }
        let ramp = point.bend.map(|bend| format!(" ramp {bend:.2}"));
        let ramp = ramp.unwrap_or_default();
        writeln!(out, "tempo point {} {}{ramp}", point.tick, point.bpm.get())?;
    }
    for marker in project.markers() {
        writeln!(
            out,
            "marker {} {:?}{}",
            marker.tick,
            marker.name,
            colour(marker.colour)
        )?;
    }
    for section in project.song_sections() {
        writeln!(
            out,
            "section {}+{} {:?}{}",
            section.start,
            section.length,
            section.name,
            colour(section.colour)
        )?;
    }
    for (row, track) in project.strips_in_order().into_iter().enumerate() {
        write_track(out, session, project, row + 1, track)?;
    }
    // From here on it is different on every computer.
    write_transport(out, w)?;
    write_people(out, session, include_invite)?;
    for job in session.jobs() {
        writeln!(out, "job {:?} {:?} {:?}", job.kind, job.name, job.fraction)?;
    }
    for notice in w.notices.newest_first().take(5) {
        writeln!(out, "notice {:?}", notice.text)?;
    }
    Ok(())
}

fn write_track(
    out: &mut String,
    session: &Session,
    project: &Project,
    row: usize,
    track: &Track,
) -> std::fmt::Result {
    let volume = match track.volume_db <= MIN_VOLUME_DB {
        true => "silent".to_owned(),
        false => format!("{:.1} dB", track.volume_db),
    };
    writeln!(
        out,
        "track {row} {:?} {:?} {volume} pan {:.2}{}",
        track.name,
        track.kind,
        track.pan,
        if track.muted { " muted" } else { "" }
    )?;
    let name = |id| project.track(id).map_or("", |track: &Track| &track.name);
    if let Some(parent) = track.stack {
        writeln!(out, "  stack {:?}", name(parent))?;
    }
    if let Some((from, pair)) = track.input {
        writeln!(out, "  input {:?} pair {}", name(from), pair + 1)?;
    }
    if track.output.is_none() && track.id != TrackId::OUTPUT {
        writeln!(out, "  No Output")?;
    }
    if let Some(to) = track.output
        && to != TrackId::OUTPUT
    {
        writeln!(out, "  output {:?}", name(to))?;
    }
    for send in project.sends(track.id) {
        let bypassed = if send.bypassed { " bypassed" } else { "" };
        let level = session.text_of(Automated::Level(send.id), send.level_db);
        let (to, tap) = (name(send.to), send.tap);
        writeln!(out, "  send {to:?} {level} {tap:?}{bypassed}")?;
    }
    for of in project.automated(track.id) {
        let points = project.points(of);
        let points = points.iter();
        let points = points.map(|it| {
            let bend = match it.bend.is_straight() {
                true => String::new(),
                false => format!(" bend {:+.0} %", it.bend.get() * 100.0),
            };
            format!("{} {}{bend}", it.tick, session.text_of(of, it.value))
        });
        let points: Vec<_> = points.collect();
        let name = session.name_of(of).unwrap_or_default();
        writeln!(out, "  curve {name:?} {}", points.join(", "))?;
    }
    if let Some(mode) = track.flex {
        writeln!(out, "  flex {mode:?}")?;
    }
    if track.ignores_automation {
        writeln!(out, "  automation off")?;
    }
    for slot in project
        .midi_slots(track.id)
        .iter()
        .chain(project.slots(track.id))
    {
        let owner = slot.owner.and_then(|id| project.person(id));
        let state = session.slot_state(slot.id);
        writeln!(
            out,
            "  slot {:?} of {:?} settings {}{}",
            slot.device.name(),
            owner.map_or("everybody", |person| &person.name),
            if slot.state.is_some() { "kept" } else { "none" },
            if slot.bypassed { " bypassed" } else { "" },
        )?;
        if let Some([a, b, c, d, ..]) = slot.plugin_build {
            writeln!(out, "    build {a:02x}{b:02x}{c:02x}{d:02x}")?;
        }
        if let Some(id) = slot.side_chain {
            writeln!(out, "    side chain {:?}", name(id))?;
        }
        if !slot.preset.is_empty() {
            writeln!(out, "    preset {:?}", slot.preset)?;
        }
        for (n, name) in (1..).zip(&slot.macro_names) {
            if !name.is_empty() {
                writeln!(out, "    macro {n} {name:?}")?;
            }
        }
        let effect = session.effect(slot.id);
        for (id, value) in &slot.knobs {
            if let Some(knob) = effect
                .and_then(|effect| effect.parameter(*id))
                .or_else(|| session.instrument(slot.id)?.parameter(*id))
                .or_else(|| {
                    moss_project_session::midi_parameters(session.midi_effect(slot.id)?)
                        .iter()
                        .find(|p| p.id == *id)
                })
            {
                let (group, name) = (knob.group, knob.name);
                writeln!(out, "    knob {group:?} {name:?} {}", knob.text(*value))?;
            }
        }
        // The steps of a pattern, or the chords of single keys.
        let fields = Project::midi_fields(slot, None).unwrap_or_default();
        if !fields.is_empty() {
            writeln!(out, "    fields {fields:?}")?;
        }
        for sound in project.sounds(slot.id) {
            let z = sound.zone;
            writeln!(
                out,
                "    zone {} key {} frames {}..{} reverse {}",
                z.file, z.root, z.start, z.end, z.reverse
            )?;
            let ((low, high), (soft, hard)) = (z.keys, z.velocities);
            writeln!(
                out,
                "    on keys {low}..{high} velocities {soft}..{hard} gain {} pan {} cents {} choke {}",
                z.gain_db, z.pan, z.cents, z.choke
            )?;
            if let Some((start, end)) = z.sustain {
                writeln!(out, "    loop {start}..{end} fade {}", z.crossfade)?;
            }
            writeln!(out, "    here sample {:?}", session.file_state(z.file))?;
        }
        let window = if state.window_is_open {
            ", window open"
        } else {
            ""
        };
        // On a busy Mac the sound of a plug-in that is ready can be late. No story waits for that.
        let (status, late) = match state.status {
            SlotStatus::Late => (SlotStatus::Ready, ", late"),
            status => (status, ""),
        };
        writeln!(out, "    here {status:?}{window}{late}")?;
    }
    let mut clips: Vec<_> = project.clips_on(track.id).collect();
    clips.sort_by_key(|clip| (clip.start, clip.id));
    for clip in clips {
        let mut extra = String::new();
        if clip.gain_db != 0. {
            write!(extra, " gain {:.3}", clip.gain_db)?;
        }
        if clip.transpose != 0 || clip.fine_tune != 0 {
            write!(
                extra,
                " transpose {} fine {}",
                clip.transpose, clip.fine_tune
            )?;
        }
        if clip.reverse {
            extra += " reverse";
        }
        if clip.stretch != 1. {
            write!(extra, " stretch {:.3}", clip.stretch)?;
        }
        if clip.fade_in_ms + clip.fade_out_ms > 0. {
            write!(
                extra,
                " fades {:.1}/{} {:?} {:.1}/{}",
                clip.fade_in_ms,
                clip.fade_in_curve,
                clip.fade_type,
                clip.fade_out_ms,
                clip.fade_out_curve
            )?;
        }
        if clip.muted {
            extra += " muted";
        }
        if clip.end() != clip.repeats_until && clip.repeats_until > clip.end() {
            write!(extra, " loops until {}", clip.repeats_until)?;
        }
        writeln!(
            out,
            "  region {:?} start {} length {} source {}..{}{extra}",
            clip.name, clip.start, clip.length, clip.source_start, clip.source_end
        )?;
        if track.flex == Some(moss_project_model::FlexMode::Pitch) {
            for n in project.pitch_notes(clip.source, &[]) {
                writeln!(
                    out,
                    "    pitch {}..{} heard {} shift {} drift {} {} vibrato {} gain {} formant {}",
                    n.from,
                    n.to,
                    n.heard,
                    n.shift,
                    n.drift_in,
                    n.drift_out,
                    n.vibrato,
                    n.gain,
                    n.formant
                )?;
            }
            if let Some(found) = session.pitches_for(clip.source) {
                writeln!(out, "    here pitch notes {}", found.notes.len())?;
            }
        }
        let notes: Vec<_> = project
            .notes(clip.source)
            .iter()
            .map(|note| {
                format!(
                    "{}+{} key {} velocity {}",
                    note.start, note.length, note.key, note.velocity
                )
            })
            .collect();
        for note in notes {
            writeln!(out, "    note {note}")?;
        }
        for control in project.controls(clip.source).iter() {
            let (tick, kind, amount) = (control.tick, control.kind, control.amount);
            writeln!(out, "    control {tick} {kind:?} {amount:.4}")?;
        }
        if let Some((folder, chosen)) = project.takes_of(clip).zip(clip.chosen) {
            writeln!(out, "    plays {:?}", folder.name_of(chosen.choice))?;
            for take in &folder.takes {
                let (name, start, end) = (&take.name, take.start, take.end);
                match folder.kind {
                    TrackKind::Instrument => {
                        let count = project.notes(take.source).len();
                        writeln!(out, "    take {name:?} with {count} notes")?;
                    }
                    _ => writeln!(out, "    take {name:?} {start}..{end}")?,
                }
            }
            for section in project.sections(clip) {
                let take = section.take.and_then(|id| folder.take(id));
                let name = take.map_or("", |take| &take.name);
                writeln!(out, "    part {name:?} {}..{}", section.start, section.end)?;
            }
        }
        if let Some(recording) = project.recording(clip.source) {
            let state = session.file_state(recording.file);
            let [a, b, c, d, ..] = recording.file.0;
            writeln!(out, "    file {a:02x}{b:02x}{c:02x}{d:02x} here {state:?}")?;
        }
        writeln!(out, "    sound here {:?}", session.region_sound(clip.id))?;
    }
    Ok(())
}

fn write_transport(out: &mut String, w: &Workspace) -> std::fmt::Result {
    let (session, project) = (w.session(), w.project());
    let transport = session.transport();
    writeln!(
        out,
        "transport playing {} recording {} cycle {:?} on {} metronome {} master {:.1} dB",
        transport.playing,
        transport.recording,
        transport.cycle,
        transport.cycle_is_on,
        transport.metronome,
        session.master_volume(),
    )?;
    if let Some(range) = transport.punch {
        writeln!(out, "punch {range:?} on {}", transport.punch_is_on)?;
    }
    if let Some(a) = session.auditioned_take()
        && let Some(clip) = project.clip(a.clip)
        && let Some(take) = project.takes_of(clip).and_then(|f| f.take(a.take))
    {
        let state = if a.is_playing { "playing" } else { "preparing" };
        writeln!(out, "audition {:?} {state} at {}", take.name, a.range.0)?;
    }
    let name = |id| project.track(id).map(|track: &Track| track.name.as_str());
    for track in project.strips_in_order() {
        let local = session.track_state(track.id);
        if local.monitoring || local.armed {
            writeln!(
                out,
                "monitor {:?} I {} R {} {:?}",
                track.name, local.monitoring, local.armed, local.input_monitoring
            )?;
        }
        if local.soloed {
            writeln!(out, "solo {:?}", track.name)?;
        }
        let mode = session.automation_mode(track.id);
        if mode != AutomationMode::Read {
            writeln!(out, "mode {:?} {mode:?}", track.name)?;
        }
    }
    let selected: Vec<_> = w
        .selected_regions()
        .map(|clip| clip.name.as_str())
        .collect();
    writeln!(
        out,
        "selected track {:?} regions {selected:?}",
        w.selection().track.and_then(name)
    )?;
    let output = session.output();
    writeln!(
        out,
        "output {:?} problem {:?}",
        output.device,
        session.output_problem()
    )
}

fn write_people(out: &mut String, session: &Session, include_invite: bool) -> std::fmt::Result {
    let sharing = session.sharing();
    let status = match &sharing.status {
        SharingStatus::NotShared => "not shared".to_owned(),
        status => format!("{status:?} host {}", sharing.is_host),
    };
    writeln!(out, "sharing {status} unsent {}", sharing.unsent)?;
    if include_invite && let Some(invite) = &sharing.invite {
        writeln!(out, "invite {invite}")?;
    }
    let follow = session.follow_state();
    writeln!(
        out,
        "listening together {} leader {:?}",
        follow.is_following,
        (follow.leader).and_then(|id| Some(session.project().person(id)?.name.as_str()))
    )?;
    let call = session.call();
    // On one Mac only, there is no call to show.
    if !matches!(call.status, CallStatus::NotShared | CallStatus::OnlyHere) {
        let microphone = if call.microphone { "on" } else { "off" };
        writeln!(out, "call {:?} microphone {microphone}", call.status)?;
    }
    let talking = session.talking();
    for caller in &call.callers {
        let name = session.project().person(caller.person).map(|it| &it.name);
        let microphone = if caller.microphone { "on" } else { "off" };
        let (name, db) = (name.map_or("", |it| it), caller.volume_db);
        let talks = match talking.contains(&caller.person) {
            true => " talking",
            false => "",
        };
        writeln!(
            out,
            "caller {name:?} microphone {microphone} volume {db}{talks}"
        )?;
    }
    let alternatives = session.editor().alternatives();
    for person in session.people() {
        let place = person.alternative.filter(|&it| it != ChangeId::MAIN);
        let place = place.map(|id| alternatives.iter().find(|it| it.id == id));
        let recording = [person.recording, person.also_recording].into_iter();
        let is_recording = recording.clone().any(|track| track.is_some());
        // The same track can have another name there, or be missing here.
        let is_here = (person.alternative).is_none_or(|it| it == session.editor().alternative());
        let recording =
            recording.filter_map(|track| session.project().track(track.filter(|_| is_here)?));
        let recording: Vec<_> = recording.map(|track| track.name.as_str()).collect();
        writeln!(
            out,
            "person {:?}{}{}{}{}{}{}{}",
            person.name,
            if person.is_me { " me" } else { "" },
            if person.is_online { " online" } else { "" },
            if person.is_playing { " playing" } else { "" },
            if person.is_following { " together" } else { "" },
            match recording.is_empty() {
                true if is_recording => " recording".to_owned(),
                true => String::new(),
                false => format!(" recording {recording:?}"),
            },
            match place {
                None => String::new(),
                Some(Some(it)) => format!(" in {:?}", it.name),
                Some(None) => " in another alternative".to_owned(),
            },
            match person.has_to_take_back {
                true => " not-taken-back",
                false => "",
            },
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::presenters::support::Rig;
    use moss_project_model::Device;

    #[test]
    fn diagnostics_omit_the_invitation_secret() {
        let mut rig = Rig::new("private");
        rig.share().unwrap();
        let invite = rig.sharing().invite.as_ref().unwrap();
        let mut out = String::new();
        write_people(&mut out, &rig, false).unwrap();
        assert!(!out.contains(invite.rsplit('/').next().unwrap()));
        write_people(&mut out, &rig, true).unwrap();
        assert_eq!(
            out.lines().find_map(|line| line.strip_prefix("invite ")),
            Some(invite.as_str())
        );
    }

    #[test]
    fn the_state_says_who_is_in_another_alternative() {
        let mut rig = Rig::new("places");
        let me = |rig: &Rig| {
            let mut out = String::new();
            write_people(&mut out, rig, false).unwrap();
            let line = out.lines().find(|line| line.starts_with("person "));
            line.unwrap().to_owned()
        };
        let in_main = me(&rig);
        assert!(in_main.ends_with(" me"), "{in_main}");
        rig.new_alternative("Slow").unwrap();
        assert_eq!(me(&rig), format!("{in_main} in \"Slow\""));
    }

    /// Else two copies that have other names here would look the same.
    #[test]
    fn the_state_has_the_names_in_a_wave_synth() {
        let mut rig = Rig::new("names");
        let add = |e: &mut moss_project_model::Editor| {
            let track = e.add_track(TrackKind::Instrument, "Lead", None)?;
            let name = "Wave Synth".into();
            let slot = e.add_slot(track, Device::Instrument { number: 3, name }, None, None)?;
            e.name_macro(slot, 1, "Bright")?;
            e.name_preset(slot, "Paper Kite")?;
            Ok::<_, moss_project_model::EditError>(track)
        };
        let track = rig.edit(add).unwrap();
        let mut out = String::new();
        let project = rig.project();
        write_track(&mut out, &rig, project, 1, project.track(track).unwrap()).unwrap();
        assert!(
            out.contains("\n    preset \"Paper Kite\"\n    macro 2 \"Bright\"\n"),
            "{out}"
        );
    }

    #[test]
    fn solo_is_visible_only_in_the_local_part_of_the_state() {
        let rig = Rig::without_project("solo");
        let session =
            Session::with_editor(moss_project_model::demo::editor(0, 7), rig.setup()).unwrap();
        let drums = session.project().tracks_in_order()[1].id;
        let mut workspace = Workspace::demo(session);
        let mut before = String::new();
        write_all(&mut before, &workspace, false).unwrap();
        workspace.session_mut().solo_tracks(&[drums], true);
        let mut after = String::new();
        write_all(&mut after, &workspace, false).unwrap();
        let (shared, local) = after.split_once("\ntransport ").unwrap();
        assert_eq!(shared, before.split_once("\ntransport ").unwrap().0);
        assert!(!before.contains("\nsolo "));
        assert!(local.lines().any(|line| line == "solo \"Drums\""));
    }
}
