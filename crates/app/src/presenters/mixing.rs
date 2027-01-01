//! One presenter per project. The window supplies its selected regions and
//! forwards events from both panels. The session owns track selection.

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use gpui::{App, Entity, Subscription, prelude::*, rgb};
use moss_project_model::{
    Author, Automated, Clip, ClipId, EditError, Editor, Loop, MIN_VOLUME_DB, NoteId, SendId, Slot,
    SlotId, SourceId, TICKS_PER_QUARTER, Track, TrackId, TrackKind, VersionId,
};
use moss_project_session::{Changed, Meters, RegionSound, Session, SessionError, SlotStatus};
use moss_ui_kit::words;

use super::audio;
use super::library::{self, Library};
use crate::mixer::channel_strip::{
    AutomationData, Positions, SendData, SlotData, SlotState, StripData, StripEvent, StripKind,
};
use crate::mixer::plugin_menu::PluginCatalog;
use crate::mixer::{Levels, Mixer};
use crate::project_window::inspector::{
    Inspector, Quantize, RegionData, RegionEvent, RegionVersion,
};
use crate::widgets::theme;

pub struct Mixing {
    pub mixer: Entity<Mixer>,
    pub inspector: Entity<Inspector>,
    _catalog: Subscription,
    strips: Vec<StripData>,
    selection: Vec<ClipId>,
    regions: Vec<RegionData>,
    levels: Vec<Levels>,
    /// Tracks whose faders were in a hand in the last frame.
    held: BTreeSet<TrackId>,
    /// One of Moss's own effects that somebody has just put into a strip.
    pub new_effect: Option<SlotId>,
}

impl Mixing {
    pub fn new(library: &Library, cx: &mut App) -> Self {
        let mixer = cx.new(|_| Mixer::default());
        let inspector = cx.new(Inspector::new);
        let bottom = mixer.clone();
        let side = inspector.clone();
        let update = move |catalog: Entity<Rc<PluginCatalog>>, cx: &mut App| {
            let catalog = catalog.read(cx).clone();
            bottom.update(cx, |m, cx| m.set_catalog(catalog.clone(), cx));
            side.update(cx, |i, cx| i.set_catalog(catalog, cx));
        };
        update(library.catalog.clone(), cx);
        let subscription = cx.observe(&library.catalog, update);
        Self {
            mixer,
            inspector,
            _catalog: subscription,
            strips: Vec::new(),
            selection: Vec::new(),
            regions: Vec::new(),
            levels: Vec::new(),
            held: BTreeSet::new(),
            new_effect: None,
        }
    }

    /// Also call when the window's region selection changes, even on an empty tick.
    pub fn changed(
        &mut self,
        session: &mut Session,
        changed: &Changed,
        selected: &[ClipId],
        cx: &mut App,
    ) -> Result<(), String> {
        let project = !changed.project.is_empty();
        let tracks = self.strips.is_empty()
            || project
            || changed.tracks
            || changed.transport
            || !changed.slots.is_empty();
        let regions = self.selection != selected
            || project
            || changed.region_gains
            || !changed.files.is_empty()
            || !changed.slots.is_empty();
        if !tracks && !regions {
            return Ok(());
        }

        let mut refresh = tracks && self.refresh_strips(session, cx);
        if regions {
            self.selection.clear();
            self.selection.extend_from_slice(selected);
            let regions: Vec<_> = selected
                .iter()
                .filter_map(|id| session.project().clip(*id))
                .map(|clip| region(session, clip, selected.len() == 1))
                .collect();
            if self.regions != regions {
                self.regions = regions;
                refresh = true;
            }
        }
        if refresh && let Some(output) = self.output_strip(session) {
            // One frame around a whole stack needs the strips next to each other.
            let alone = |s: &StripData| StripData {
                stack: None,
                ..self.with_levels(s)
            };
            let selected = self.selected_strip().map(alone);
            let output = alone(output);
            self.inspector.update(cx, |i, cx| {
                i.set_data(self.regions.clone(), selected, output, None, cx)
            });
        }
        Ok(())
    }

    fn selected_strip(&self) -> Option<&StripData> {
        self.strips.iter().find(|strip| strip.selected)
    }

    /// The strip that the sound of the selected one goes to.
    fn output_strip(&self, session: &Session) -> Option<&StripData> {
        let selected = self.selected_strip().map(|s| TrackId::from_raw(s.track));
        let track = selected.and_then(|id| session.project().track(id)?.output);
        let wanted = track.unwrap_or(TrackId::OUTPUT).raw();
        self.strips.iter().find(|strip| strip.track == wanted)
    }

    fn with_levels(&self, strip: &StripData) -> StripData {
        let mut data = strip.clone();
        if let Some((_, levels, peak)) = self.levels.iter().find(|l| l.0 == strip.track) {
            data.levels = *levels;
            data.peak_db = *peak;
        }
        data
    }

    /// Returns whether either of the inspector's two strips changed.
    fn refresh_strips(&mut self, session: &Session, cx: &mut App) -> bool {
        let mut strips: Vec<_> = session
            .project()
            .strips_in_order()
            .into_iter()
            .map(|track| strip(session, track))
            .collect();
        if strips == self.strips {
            return false;
        }
        let shown = [self.selected_strip(), self.output_strip(session)].map(|strip| strip.cloned());
        if self
            .strips
            .iter()
            .map(|s| s.track)
            .ne(strips.iter().map(|s| s.track))
        {
            let old: BTreeMap<_, _> = self
                .levels
                .drain(..)
                .map(|level| (level.0, level))
                .collect();
            self.levels.extend(strips.iter().map(|s| {
                old.get(&s.track)
                    .copied()
                    .unwrap_or((s.track, [0.; 2], f32::NEG_INFINITY))
            }));
        }
        self.strips = strips.clone();
        for (strip, &(_, levels, peak)) in strips.iter_mut().zip(&self.levels) {
            strip.levels = levels;
            strip.peak_db = peak;
        }
        strips.retain(|s| {
            session
                .visible_parent(TrackId::from_raw(s.track), true)
                .raw()
                == s.track
        });
        self.mixer.update(cx, |m, cx| m.set_data(strips, cx));
        shown.each_ref().map(Option::as_ref) != [self.selected_strip(), self.output_strip(session)]
    }

    /// Meter reads consume peaks. Reuse the returned master reading for the
    /// control bar and the slice from levels() for the track headers.
    pub fn frame(&mut self, session: &Session, cx: &mut App) -> Meters {
        let meters = session.take_meters();
        for (track, levels, peak) in &mut self.levels {
            let id = TrackId::from_raw(*track);
            // Keep draining playback peaks while the meter shows the microphone.
            let playback = session.take_track_levels(id);
            *levels = session.take_input_level(id).unwrap_or(playback);
            *peak = peak.max(20. * levels[0].max(levels[1]).log10());
        }
        self.follow(session, cx);
        self.mixer
            .update(cx, |m, cx| m.set_levels(&self.levels, cx));
        self.inspector
            .update(cx, |i, cx| i.set_levels(&self.levels, cx));
        meters
    }

    pub fn levels(&self) -> &[Levels] {
        &self.levels
    }

    /// Faders and switches go to where curves and hands move them.
    fn follow(&mut self, session: &Session, cx: &mut App) {
        let held = session.held_tracks();
        let left = std::mem::replace(&mut self.held, held.clone());
        let moves = |strip: &StripData| {
            let track = TrackId::from_raw(strip.track);
            let has_curves = strip.automation.has_curves && !strip.automation.is_ignored;
            has_curves || held.contains(&track) || left.contains(&track)
        };
        if !self.strips.iter().any(moves) {
            return;
        }
        // The mute of a stack can move, and what is in it has no curve of its own.
        let all = self.strips.iter();
        let shown = all.filter(|strip| {
            moves(strip) || session.silence(TrackId::from_raw(strip.track)) != strip.silence
        });
        let shown: Vec<_> = shown.map(|it| TrackId::from_raw(it.track)).collect();
        for track in shown {
            self.show(session, track, cx);
        }
    }

    /// Puts the faders of one strip where they are heard, in both panels.
    fn show(&mut self, session: &Session, track: TrackId, cx: &mut App) {
        let strip = self.strips.iter_mut().find(|s| s.track == track.raw());
        let (Some(strip), Some(track)) = (strip, session.project().track(track)) else {
            return;
        };
        let positions = positions(session, track);
        strip.set_positions(&positions);
        let id = strip.track;
        self.mixer.update(cx, |m, cx| m.follow(id, &positions, cx));
        self.inspector
            .update(cx, |i, cx| i.follow(id, &positions, cx));
    }

    /// A fader or a knob is moved by hand, until `finished`.
    fn turn(
        &mut self,
        session: &mut Session,
        of: Automated,
        value: f32,
        finished: bool,
        cx: &mut App,
    ) -> Result<(), SessionError> {
        let result = turn(session, of, value, finished);
        // Perhaps it goes back to its curve.
        if let Some(track) = session.project().track_of(of) {
            self.show(session, track, cx);
        }
        result
    }

    pub fn strip_event(
        &mut self,
        session: &mut Session,
        event: &StripEvent,
        cx: &mut App,
    ) -> Result<(), SessionError> {
        use StripEvent::*;
        let track_id = TrackId::from_raw;
        let slot_id = SlotId::from_raw;
        match *event {
            Select(track) => session.select_track(Some(track_id(track))),
            // The window opens it.
            OpenMenu { track, .. } => session.select_track(Some(track_id(track))),
            SetVolume {
                track,
                db,
                finished,
            } => self.turn(
                session,
                Automated::Volume(track_id(track)),
                db,
                finished,
                cx,
            )?,
            SetPan {
                track,
                pan,
                finished,
            } => self.turn(session, Automated::Pan(track_id(track)), pan, finished, cx)?,
            SetSendLevel { send, db, finished } => {
                let of = Automated::Level(SendId::from_raw(send));
                self.turn(session, of, db, finished, cx)?;
            }
            InstrumentOutput { track, add } => session.edit(|e| {
                let track = track_id(track);
                if add {
                    e.add_output_bus(track).map(|_| ())
                } else {
                    e.remove_output_bus(track)
                }
            })?,
            BypassSend { send, bypassed } => {
                session.edit(|e| e.bypass_send(SendId::from_raw(send), bypassed))?
            }
            SetMute { track, muted } => {
                let of = Automated::Mute(track_id(track));
                self.turn(session, of, f32::from(u8::from(muted)), true, cx)?;
            }
            SetSolo { track, soloed } => session.solo_tracks(&[track_id(track)], soloed),
            ClearSolo => session.solo_nothing(),
            SetMonitoring { track, on } => session.set_monitoring(track_id(track), on)?,
            SetArmed {
                track,
                armed,
                exclusive,
            } => {
                if exclusive {
                    session.arm_track_exclusively(track_id(track), armed);
                } else {
                    session.arm_track(track_id(track), armed);
                }
            }
            // The window opens them.
            SideChain { .. }
            | OpenInputs { .. }
            | OpenSends { .. }
            | OpenOutputs { .. }
            | OpenAutomation { .. } => {}
            SetInput { track, input } => session.set_track_input(track_id(track), input)?,
            Rename { track, ref name } => {
                let tracks = session.selected_strips(track_id(track));
                session.rename_tracks(&tracks, name)?
            }
            SetFollowTempo { track, follow } => {
                let clips: Vec<_> = self
                    .selection
                    .iter()
                    .copied()
                    .filter(|id| {
                        session
                            .project()
                            .clip(*id)
                            .is_some_and(|c| c.track == track_id(track))
                    })
                    .collect();
                session.edit(|e| e.set_follow_tempo(&clips, follow))?;
            }
            AddPlugin {
                track,
                ref choice,
                position,
            } if let Some(fx) = choice.midi => {
                self.new_effect =
                    Some(session.insert_midi_effect(track_id(track), fx, Some(position))?);
            }
            ReplacePlugin { slot, ref choice } if let Some(fx) = choice.midi => {
                self.new_effect = Some(session.edit(|e| {
                    e.replace_slot(slot_id(slot), moss_project_model::Device::MidiFx(fx), None)
                })?);
            }
            AddPlugin {
                track, ref choice, ..
            } if let Some(kind) = choice.native => {
                self.new_effect = Some(session.insert_instrument(track_id(track), kind)?);
            }
            ReplacePlugin { slot, ref choice } if let Some(kind) = choice.native => {
                let track = session
                    .project()
                    .slot(slot_id(slot))
                    .ok_or(n!("Select an existing instrument.").0)?
                    .track;
                self.new_effect = Some(session.insert_instrument(track, kind)?);
            }
            AddPlugin {
                track,
                ref choice,
                position,
            } if let Some(effect) = choice.built_in => {
                let slot = session.insert_effect(track_id(track), effect, Some(position));
                self.new_effect = Some(slot?);
            }
            ReplacePlugin { slot, ref choice } if let Some(effect) = choice.built_in => {
                let slot = session.replace_with_effect(slot_id(slot), effect);
                self.new_effect = Some(slot?);
            }
            AddPlugin {
                track,
                ref choice,
                position,
            } => {
                library::choose(choice, cx, |plugin| {
                    let slot = session.insert_plugin(track_id(track), plugin, Some(position))?;
                    // As soon as it is loaded.
                    session.open_plugin_window(slot)
                })?;
            }
            ReplacePlugin { slot, ref choice } => {
                library::choose(choice, cx, |plugin| {
                    let slot = session.replace_plugin(slot_id(slot), plugin)?;
                    session.open_plugin_window(slot)
                })?;
            }
            RemovePlugin { slot } => session.remove_plugin(slot_id(slot))?,
            BypassPlugin { slot, bypassed } => session.bypass_plugin(slot_id(slot), bypassed)?,
            MovePlugin {
                slot,
                track,
                position,
            } => session.move_plugin(slot_id(slot), track_id(track), position)?,
            OpenPlugin { slot } => session.open_plugin_window(slot_id(slot))?,
            TakeOverPlugin { slot } => {
                let mut id = slot_id(slot);
                if let Some(s) = session.project().slot(id)
                    && s.device.midi_effect().is_some()
                    && let Some(owner) = session.project().instrument(s.track)
                {
                    id = owner.id;
                }
                session.take_over_plugins(&[id])?;
            }
            RestartPlugin { slot } => session.restart_plugin(slot_id(slot))?,
            ResetPeak { track } => {
                if let Some(level) = self.levels.iter_mut().find(|l| l.0 == track) {
                    level.2 = f32::NEG_INFINITY;
                    self.mixer
                        .update(cx, |m, cx| m.set_levels(std::slice::from_ref(level), cx));
                    self.inspector
                        .update(cx, |i, cx| i.set_levels(std::slice::from_ref(level), cx));
                }
            }
        }
        Ok(())
    }

    /// Returns what to say if some of the regions stay as they are.
    pub fn region_event(
        &mut self,
        session: &mut Session,
        event: &RegionEvent,
    ) -> Result<Option<String>, SessionError> {
        match event {
            RegionEvent::SetQuantize {
                regions,
                quantize,
                options,
            } if *quantize != Quantize::Off => {
                quantize_with(session, &ids(regions), grid(*quantize), *options)?;
            }
            RegionEvent::SetTranspose { regions, semitones }
                if !regions.first().is_some_and(|id| {
                    let clip = session.project().clip(ClipId::from_raw(*id));
                    clip.is_some_and(|c| c.kind == TrackKind::Audio)
                }) =>
            {
                return transpose(session, &ids(regions), *semitones);
            }
            _ => session.edit(|e| edit_regions(e, event))?,
        }
        Ok(None)
    }
}

/// A fader or a knob is moved by hand, until `finished`. That alone is a click or a
/// typed value.
pub fn turn(
    session: &mut Session,
    of: Automated,
    value: f32,
    finished: bool,
) -> Result<(), SessionError> {
    // At the bottom of a fader it is off.
    let value = match value {
        f32::NEG_INFINITY => MIN_VOLUME_DB,
        value => f64::from(value),
    };
    if finished && !session.is_held(of) {
        // Somebody else can have deleted it while the button was down.
        return match session.value_of(of) {
            Some(_) => session.set_value(of, value),
            None => Ok(()),
        };
    }
    session.hold(of, value);
    match finished {
        true => session.release(of),
        false => Ok(()),
    }
}

/// Moves the notes of MIDI regions. Returns what to say if some of them stay.
fn transpose(
    session: &mut Session,
    regions: &[ClipId],
    semitones: i8,
) -> Result<Option<String>, SessionError> {
    const NAMED: usize = 3;
    let stay = session.edit(|e| e.transpose_regions(regions, semitones.into()))?;
    let project = session.project();
    let mut stay: Vec<_> = stay.iter().filter_map(|id| project.clip(*id)).collect();
    stay.sort_by_key(|clip| clip.start);
    // The halves of a split have the same name.
    let named = stay.iter().take(NAMED).map(|clip| {
        let track = project.track(clip.track).filter(|_| clip.name.is_empty());
        let name = track.map_or(&clip.name, |track| &track.name);
        let bar = project.bars().at(clip.start).index + 1;
        t!("“{name}” at bar {bar}", name, bar)
    });
    let mut named: Vec<_> = named.collect();
    if stay.len() > NAMED {
        let more = stay.len() - NAMED;
        named.push(t!(more, "one more region" | "{n} more regions"));
    }
    Ok((!named.is_empty()).then(|| {
        t!(
            "{regions} did not move, because a note would leave C−2 to G8. Transpose by less.",
            regions = words::listed(&named)
        )
    }))
}

/// Moves notes and hits to the grid, in one step.
pub fn quantize(session: &mut Session, regions: &[ClipId], grid: i64) -> Result<(), SessionError> {
    quantize_with(session, regions, grid, Default::default())
}
fn quantize_with(
    session: &mut Session,
    regions: &[ClipId],
    grid: i64,
    options: moss_project_model::QuantizeOptions,
) -> Result<(), SessionError> {
    let is_midi = |id: &ClipId| {
        let clip = session.project().clip(*id);
        clip.is_none_or(|clip| clip.kind == TrackKind::Instrument)
    };
    let (notes, sounds): (Vec<_>, Vec<_>) = regions.iter().copied().partition(is_midi);
    let audio = match audio::quantizing(session, &sounds, grid, options) {
        Ok(audio) => Some(audio),
        // That the sound is not here is no reason to leave the notes.
        Err(SessionError::Edit(EditError::Impossible(_))) if !notes.is_empty() => None,
        Err(e) => return Err(e),
    };
    let quantize = |e: &mut Editor| {
        if !notes.is_empty() {
            let mut clips = notes
                .iter()
                .map(|&id| e.project().clip(id).ok_or(EditError::NoSuchClip(id)))
                .collect::<Result<Vec<_>, _>>()?;
            clips.sort_by_key(|c| (c.start, c.track, c.id));
            let mut seen = BTreeSet::new();
            let selected = clips
                .into_iter()
                .map(|c| {
                    let range = c.source_start..c.source_end;
                    let ids = e
                        .project()
                        .notes(c.source)
                        .iter()
                        .filter(|n| range.contains(&n.start) && seen.insert(n.id))
                        .map(|n| n.id)
                        .collect::<Vec<_>>();
                    (c.id, ids)
                })
                .collect::<Vec<_>>();
            for (id, ids) in selected {
                e.quantize_notes_in(id, &ids, grid, options)?;
            }
        }
        match audio.as_ref().map_or(Ok(()), |audio| audio(e)) {
            Err(EditError::Impossible(_)) if !notes.is_empty() => Ok(()),
            result => result,
        }
    };
    // What is too large for the others must not change this copy alone.
    session
        .edit(|e| e.group_within(moss_project_session::MAX_CHANGE, n!("Quantize").0, quantize))
        .map_err(Into::into)
}

fn volume(db: f64) -> f32 {
    if db <= MIN_VOLUME_DB {
        f32::NEG_INFINITY
    } else {
        db as f32
    }
}

fn positions(session: &Session, track: &Track) -> Positions {
    let value = |of| session.value_of(of).unwrap_or_default();
    let sends = session.project().sends(track.id).iter();
    Positions {
        volume_db: volume(value(Automated::Volume(track.id))),
        pan: value(Automated::Pan(track.id)) as f32,
        silence: session.silence(track.id),
        sends: sends
            .map(|send| volume(value(Automated::Level(send.id))))
            .collect(),
    }
}

fn strip(session: &Session, track: &Track) -> StripData {
    let project = session.project();
    let state = session.track_state(track.id);
    let audio = track.kind == TrackKind::Audio;
    let recording_notes = track.kind == TrackKind::Instrument
        && session.transport().recording
        && session
            .recording()
            .iter()
            .any(|take| take.track == track.id);
    let name_of = |id| {
        let track = project.track(id);
        track.map_or_else(String::new, |track| track.name.clone())
    };
    let sends = project.sends(track.id).iter().map(|send| SendData {
        id: send.id.raw(),
        to: name_of(send.to),
        level_db: 0.,
        tap: send.tap,
        bypassed: send.bypassed,
    });
    let colour = match track.kind {
        TrackKind::Output => theme::text_dim(),
        _ => theme::track(track.created).wave,
    };
    let mut strip = StripData {
        track: track.id.raw(),
        closed: project
            .stack_kind(track.id)
            .map(|_| session.closed(track.id, true)),
        stack: project
            .ancestors(track.id)
            .last()
            .or_else(|| project.stack_kind(track.id).map(|_| track.id))
            .map(TrackId::raw),
        name: track.name.clone(),
        color: track.colour.map_or(colour, |c| rgb(c).into()),
        kind: match track.kind {
            TrackKind::Instrument => StripKind::Instrument,
            TrackKind::Audio => StripKind::Audio,
            TrackKind::Bus => StripKind::Bus,
            TrackKind::Folder => StripKind::Folder,
            TrackKind::Output => StripKind::Output,
        },
        slots: project
            .midi_slots(track.id)
            .iter()
            .chain(project.slots(track.id))
            .map(|slot| slot_data(session, slot))
            .collect(),
        sends: sends.collect(),
        output: track
            .output
            .map(name_of)
            .or_else(|| (track.id != TrackId::OUTPUT).then(|| t!("No Output").into())),
        automation: AutomationData {
            mode: session.automation_mode(track.id),
            has_curves: !project.automated(track.id).is_empty(),
            is_ignored: track.ignores_automation,
        },
        volume_db: 0.,
        pan: 0.,
        silence: None,
        soloed: state.soloed,
        monitoring: state.monitoring,
        armed: track
            .kind
            .has_clips()
            .then_some(state.armed || recording_notes),
        input: audio.then(|| session.track_input(track.id)),
        levels: [0.; 2],
        peak_db: f32::NEG_INFINITY,
        selected: state.selected,
    };
    strip.set_positions(&positions(session, track));
    strip
}

fn slot_data(session: &Session, slot: &Slot) -> SlotData {
    let state = session.slot_state(slot.id);
    let auxiliary = state.has_side_chain;
    let locked_by = session.editor().slot_locked_by(slot.id).map(|person| {
        session.editor().author_name(&Author {
            person,
            agent: None,
        })
    });
    let project = session.project();
    let taken_with = (project.taken_with(slot.id).first())
        .filter(|first| first.id != slot.id)
        .map(|instrument| instrument.device.name().into());
    let (state, window_open, locked_by) = match state.status {
        SlotStatus::SomebodyElses(name) => {
            let source = session.track_state(slot.track).input_monitoring;
            let state = if !slot.bypassed && source == moss_project_session::InputMonitoring::Input
            {
                let why = t!(
                    "You monitor the input without this plug-in. Recorded regions use its owner’s sound."
                );
                SlotState::Missing(why.into())
            } else {
                SlotState::Ready
            };
            (state, false, Some(name))
        }
        // On a bus, it has to run here to be heard.
        SlotStatus::NotInstalled if locked_by.is_some() => {
            let why = t!(
                "It is not installed on this {computer}, so you hear the bus without it.",
                computer = computer!()
            );
            (SlotState::Missing(why), false, locked_by)
        }
        status if locked_by.is_some() => (slot_status(status), false, locked_by),
        status => (slot_status(status), state.window_is_open, None),
    };
    SlotData {
        id: slot.id.raw(),
        name: if slot.side_chain.is_some() {
            format!("SC · {}", slot.device.name())
        } else {
            slot.device.name().into()
        },
        outputs: slot.output_names.len(),
        connected: if slot.device.is_instrument() {
            session.project().output_buses(slot.track).count()
        } else {
            0
        },
        can_key: !slot.device.is_instrument()
            && (auxiliary
                || slot.side_chain.is_some()
                || matches!(
                    session.effect(slot.id),
                    Some(
                        moss_project_session::Effect::Compressor
                            | moss_project_session::Effect::Gate
                            | moss_project_session::Effect::Eq
                    )
                )),
        midi: slot.device.midi_effect().is_some(),
        instrument: slot.device.is_instrument(),
        bypassed: slot.bypassed,
        state,
        locked_by,
        taken_with,
        window_open,
    }
}

fn slot_status(status: SlotStatus) -> SlotState {
    match status {
        SlotStatus::NeedsUpdate => SlotState::NeedsUpdate,
        SlotStatus::Loading => SlotState::Loading,
        SlotStatus::Ready | SlotStatus::SomebodyElses(_) => SlotState::Ready,
        SlotStatus::Frozen => SlotState::Frozen,
        SlotStatus::Late => SlotState::Late,
        SlotStatus::Crashed(reason) => SlotState::Crashed(words::say(&reason)),
        SlotStatus::Searching => SlotState::Searching,
        SlotStatus::NotInstalled => {
            SlotState::Missing(t!("Install the plug-in and rescan it in Settings.").into())
        }
    }
}

fn region(session: &Session, clip: &Clip, single: bool) -> RegionData {
    let audio = clip.kind == TrackKind::Audio;
    let local = clip.pinned.is_none()
        && session
            .project()
            .instrument(clip.sound_from)
            .is_some_and(|s| s.device.has_knobs());
    let version = (!audio && single && !local).then(|| {
        let mut choices: Vec<_> = session
            .project()
            .versions_of(clip.source)
            .enumerate()
            .map(|(n, v)| {
                (
                    v.id.raw(),
                    if v.name.is_empty() {
                        t!("Version {number}", number = n + 1)
                    } else {
                        v.name.clone()
                    },
                )
            })
            .collect();
        choices.reverse();
        let status = match session.region_sound(clip.id) {
            _ if clip.pinned.is_some() => t!("Pinned"),
            Some(RegionSound::UpToDate) => t!("Up to date"),
            Some(RegionSound::Older) => t!("Older"),
            Some(RegionSound::Pinned) => t!("Pinned"),
            Some(RegionSound::Damaged) => t!("Damaged"),
            // Where Moss reads no audio files, no waiting helps.
            Some(RegionSound::Loading) => match moss_media_files::CANNOT_READ {
                Some(_) => t!("Can't be read yet"),
                None => t!("Loading…"),
            },
            Some(RegionSound::WithoutEffects) => t!("Without Effects"),
            _ => t!("No Sound"),
        };
        RegionVersion {
            status,
            choices,
            pinned: clip.pinned.map(|id| id.raw()),
        }
    });
    RegionData {
        id: clip.id.raw(),
        name: clip.name.clone(),
        muted: clip.muted,
        looped: clip.looped != Loop::Off,
        quantize: Some(Quantize::Off),
        transpose: Some(clip.transpose),
        fine_tune: audio.then_some(clip.fine_tune),
        velocity: (!audio).then_some(0),
        gain_db: Some(session.region_gain(clip) as f32),
        colour: clip.colour,
        reverse: clip.reverse,
        reverse_reason: if clip.chosen.is_some() {
            Some(t!("Flatten the folder to reverse a single recording."))
        } else if session
            .project()
            .track(clip.track)
            .is_some_and(|t| !moss_project_model::FlexMode::allows_reverse(t.flex))
        {
            Some(t!("Turn off Flex to use Reverse."))
        } else {
            None
        },
        stretch: clip.stretch,
        curves: (clip.fade_in_curve, clip.fade_out_curve),
        fade_type: clip.fade_type,
        fades_ms: audio.then_some((clip.fade_in_ms, clip.fade_out_ms)),
        follow_tempo: audio.then_some(clip.follow_tempo),
        version,
    }
}

fn ids(regions: &[u128]) -> Vec<ClipId> {
    regions.iter().copied().map(ClipId::from_raw).collect()
}

fn edit_regions(e: &mut Editor, event: &RegionEvent) -> Result<(), EditError> {
    use RegionEvent::*;
    match event {
        Rename { regions, name } => e.rename_clips(&ids(regions), name),
        SetMute { regions, muted } => e.mute_clips(&ids(regions), *muted),
        SetLoop { regions, looped } => e.loop_clips(
            &ids(regions),
            if *looped { Loop::UntilNext } else { Loop::Off },
        ),
        SetColour { regions, colour } => e.set_clip_colour(&ids(regions), *colour),
        SetGain { regions, db } => e.set_clip_gain(&ids(regions), (*db).into()),
        FollowTempo { regions, follow } => e.set_follow_tempo(&ids(regions), *follow),
        Reverse { regions, reverse } => e.set_region_reverse(&ids(regions), *reverse),
        Stretch { regions, percent } => e.set_region_stretch(&ids(regions), *percent),
        Curve {
            regions,
            incoming,
            curve,
        } => e.set_fade_curve(&ids(regions), *incoming, *curve),
        FadeType { regions, kind } => e.set_fade_type(&ids(regions), *kind),
        SetFade {
            regions,
            fade_in,
            ms,
        } => e.set_fade_length(&ids(regions), *fade_in, *ms),
        PinVersion { region, version } => {
            let id = ClipId::from_raw(*region);
            let version = version.map(VersionId::from_raw);
            let clip = e.project().clip(id).ok_or(EditError::NoSuchClip(id))?;
            if version.is_some_and(|v| {
                e.project()
                    .version(v)
                    .is_none_or(|v| v.source != clip.source)
            }) {
                return Err(EditError::Impossible(
                    n!("choose a version of this region").0,
                ));
            }
            e.pin_version(id, version)
        }
        // It needs to know more than the editor does.
        ApplyMidi(regions) => e.apply_midi_effects(&ids(regions)),
        SetQuantize { .. } => Ok(()),
        FineTune { regions, cents } => e.set_region_fine_tune(&ids(regions), i32::from(*cents)),
        // Of audio. `transpose` moves the notes of MIDI regions.
        SetTranspose { regions, semitones } => {
            e.set_region_transpose(&ids(regions), i32::from(*semitones))
        }
        SetVelocity { regions, offset } => edit_notes(
            e,
            &ids(regions),
            n!("Change Velocity").0,
            |e, source, notes| e.change_velocity(source, notes, (*offset).into()),
        ),
    }
}

fn edit_notes(
    e: &mut Editor,
    regions: &[ClipId],
    label: &str,
    change: impl Fn(&mut Editor, SourceId, &[NoteId]) -> Result<(), EditError>,
) -> Result<(), EditError> {
    // Aliases can overlap. Change each note once, and leave the other side
    // of a split untouched.
    let mut sources = BTreeMap::new();
    for id in regions {
        let clip = e.project().clip(*id).ok_or(EditError::NoSuchClip(*id))?;
        sources
            .entry(clip.source)
            .or_insert_with(Vec::new)
            .push(clip.source_start..clip.source_end);
    }
    e.group(label, |e| {
        for (source, ranges) in sources {
            let notes: Vec<_> = e
                .project()
                .notes(source)
                .iter()
                .filter(|n| ranges.iter().any(|r| r.contains(&n.start)))
                .map(|n| n.id)
                .collect();
            change(e, source, &notes)?;
        }
        Ok(())
    })
}

pub(crate) fn grid(q: Quantize) -> i64 {
    use Quantize::*;
    let quarter = TICKS_PER_QUARTER;
    match q {
        Off => 0,
        Quarter => quarter,
        Eighth => quarter / 2,
        Sixteenth => quarter / 4,
        ThirtySecond => quarter / 8,
        QuarterTriplet => 2 * quarter / 3,
        EighthTriplet => quarter / 3,
        SixteenthTriplet => quarter / 6,
        ThirtySecondTriplet => quarter / 12,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::presenters::support::{Rig, instrument};
    use crate::settings::plugins_tab;
    use gpui::{
        Context, Modifiers, MouseButton, TestAppContext, VisualTestContext, Window, point, px, size,
    };
    use moss_project_model::{
        Device, FileHash, NewNote, NewRecording, NewVersion, StackKind, UndoScope,
    };
    use moss_project_session::{PluginHost, Silence, SystemPlugins};

    struct Panel {
        session: Rig,
        mixing: Mixing,
        library: Library,
        selection: Vec<ClipId>,
        inspector: bool,
    }

    impl Render for Panel {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            if self.inspector {
                self.mixing.inspector.clone().into_any_element()
            } else {
                self.mixing.mixer.clone().into_any_element()
            }
        }
    }

    impl Panel {
        fn new(
            session: Rig,
            selection: Vec<ClipId>,
            inspector: bool,
            cx: &mut Context<Self>,
        ) -> Self {
            let library = Library::new(Rc::default(), cx);
            let mixing = Mixing::new(&library, cx);
            cx.subscribe(&mixing.mixer, |this, _, event, cx| this.strip(event, cx))
                .detach();
            cx.subscribe(&mixing.inspector, |this, _, event: &StripEvent, cx| {
                this.strip(event, cx)
            })
            .detach();
            cx.subscribe(&mixing.inspector, |this, _, event: &RegionEvent, cx| {
                this.mixing.region_event(&mut this.session, event).unwrap();
                this.refresh(cx);
            })
            .detach();
            let mut panel = Self {
                session,
                mixing,
                library,
                selection,
                inspector,
            };
            panel.refresh(cx);
            panel
        }

        fn strip(&mut self, event: &StripEvent, cx: &mut App) {
            self.mixing
                .strip_event(&mut self.session, event, cx)
                .unwrap();
            self.refresh(cx);
        }

        fn refresh(&mut self, cx: &mut App) {
            let changed = self.session.tick();
            self.mixing
                .changed(&mut self.session, &changed, &self.selection, cx)
                .unwrap();
        }
    }

    fn click(cx: &mut VisualTestContext, selector: &'static str) {
        let at = cx
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("missing {selector}"))
            .center();
        cx.simulate_click(at, Modifiers::default());
    }

    #[test]
    fn an_octave_moves_each_set_of_shared_notes_once_or_not_at_all() {
        use moss_project_model::{ClipTarget, TICKS_PER_QUARTER as Q};
        let mut rig = Rig::new("Sam");
        let (low, alias, high) = rig
            .edit(|e| {
                let track = e.add_track(TrackKind::Instrument, "Keys", None)?;
                let mut region = |start, keys: &[u8]| {
                    let clip = e.add_midi_clip(track, start, 4 * Q, "")?;
                    let source = e.project().clip(clip).unwrap().source;
                    let notes = keys.iter().map(|&key| NewNote {
                        hold: Default::default(),
                        start: 0,
                        length: Q,
                        key,
                        velocity: 90,
                    });
                    e.add_notes(source, &notes.collect::<Vec<_>>())?;
                    Ok::<_, EditError>(clip)
                };
                // C3 and E3, and C3 with C8, which has no octave above it.
                let low = region(0, &[60, 64])?;
                let high = region(8 * Q, &[60, 120])?;
                let alias = ClipTarget {
                    clip: low,
                    track,
                    start: 16 * Q,
                };
                let alias = e.copy_clips(&[alias], true)?[0];
                Ok((low, alias, high))
            })
            .unwrap();
        let keys = |rig: &Rig, clip| {
            let source = rig.project().clip(clip).unwrap().source;
            let notes = rig.project().notes(source);
            notes.iter().map(|n| n.key).collect::<Vec<_>>()
        };
        let steps = rig.history().len();
        let stayed = transpose(&mut rig, &[low, alias, high], 12).unwrap();
        assert_eq!(
            stayed.as_deref(),
            Some(
                "“Keys” at bar 3 did not move, because a note would leave C−2 to G8. \
                 Transpose by less."
            )
        );
        // The alias shows the same notes, which move once.
        assert_eq!(keys(&rig, low), [72, 76]);
        assert_eq!(keys(&rig, alias), [72, 76]);
        assert_eq!(keys(&rig, high), [60, 120]);
        assert_eq!(rig.history().len(), steps + 1);
        rig.undo(UndoScope::Edits).unwrap();
        assert_eq!(keys(&rig, low), [60, 64]);
        assert_eq!(transpose(&mut rig, &[low, high], 7).unwrap(), None);
    }

    #[test]
    fn a_few_regions_that_stay_are_named_and_more_are_counted() {
        use moss_project_model::TICKS_PER_WHOLE as BAR;
        let mut rig = Rig::new("Sam");
        let clips: Vec<_> = rig
            .edit(|e| {
                let track = e.add_track(TrackKind::Instrument, "Keys", None)?;
                let clips = ["Bells", "Flute", "", "Harp", "Harp"].into_iter().zip(0..);
                let clips = clips.map(|(name, bar)| {
                    let clip = e.add_midi_clip(track, bar * BAR, BAR, name)?;
                    let source = e.project().clip(clip).unwrap().source;
                    let top = NewNote {
                        hold: Default::default(),
                        start: 0,
                        length: BAR,
                        key: 127,
                        velocity: 90,
                    };
                    e.add_notes(source, &[top])?;
                    Ok(clip)
                });
                clips.collect()
            })
            .unwrap();
        let steps = rig.history().len();
        for (count, named) in [
            (1, "“Bells” at bar 1"),
            (2, "“Bells” at bar 1 and “Flute” at bar 2"),
            (3, "“Bells” at bar 1, “Flute” at bar 2 and “Keys” at bar 3"),
            (
                4,
                "“Bells” at bar 1, “Flute” at bar 2, “Keys” at bar 3 and one more region",
            ),
            (
                5,
                "“Bells” at bar 1, “Flute” at bar 2, “Keys” at bar 3 and 2 more regions",
            ),
        ] {
            let said = transpose(&mut rig, &clips[..count], 1).unwrap().unwrap();
            assert!(
                said.starts_with(&format!("{named} did not move, ")),
                "{said}"
            );
        }
        assert_eq!(rig.history().len(), steps);
    }

    #[gpui::test]
    fn the_instrument_strip_keeps_the_armed_audio_input(cx: &mut TestAppContext) {
        let mut rig = Rig::new("Sam");
        let (keys, _) = rig.add_instrument("Keys");
        let voice = rig
            .edit(|e| e.add_track(TrackKind::Audio, "Voice", None))
            .unwrap();
        let _input = rig.use_offline_input(1);
        rig.arm_track(voice, true);
        rig.select_track(Some(keys));
        let (panel, cx) = cx.add_window_view(|_, cx| Panel::new(rig, vec![], true, cx));
        cx.simulate_resize(size(px(224.), px(450.)));
        click(cx, "R");
        panel.update(cx, |p, cx| {
            assert!(p.session.track_state(keys).armed);
            assert!(p.session.track_state(voice).armed);
            assert_eq!(p.mixing.selected_strip().unwrap().armed, Some(true));
            p.session.select_track(Some(voice));
            assert_eq!(p.session.live_track(), Some(keys));
            p.session.select_track(Some(keys));
            p.refresh(cx);
        });
        let at = cx.debug_bounds("R").unwrap().center();
        cx.simulate_click(
            at,
            Modifiers {
                alt: true,
                ..Default::default()
            },
        );
        cx.read(|cx| {
            let rig = &panel.read(cx).session;
            assert!(!rig.track_state(keys).armed);
            assert!(!rig.track_state(voice).armed);
            assert_eq!(rig.live_track(), Some(keys));
        });
    }

    #[gpui::test]
    fn selection_solo_arm_and_a_single_fader_edit(cx: &mut TestAppContext) {
        let mut rig = Rig::new("Sam");
        let track = rig
            .edit(|e| e.add_track(TrackKind::Audio, "Voice", None))
            .unwrap();
        let (panel, cx) = cx.add_window_view(|_, cx| Panel::new(rig, vec![], false, cx));
        cx.simulate_resize(size(px(224.), px(450.)));
        let none = Modifiers::default();
        cx.simulate_click(point(px(56.), px(431.)), none);
        click(cx, "R");
        click(cx, "S");
        let before = cx.read(|cx| {
            let p = panel.read(cx);
            let state = p.session.track_state(track);
            assert!(state.selected && state.armed && state.soloed);
            assert!(p.mixing.strips[0].selected);
            assert_eq!(p.mixing.strips[1].kind, StripKind::Output);
            p.session.history().len()
        });
        let solo = cx.debug_bounds("S").unwrap().center();
        cx.simulate_click(solo, Modifiers { alt: true, ..none });
        let from = point(px(28.), px(225.));
        let to = from + point(px(0.), px(40.));
        cx.simulate_mouse_down(from, MouseButton::Left, none);
        cx.simulate_mouse_move(to, MouseButton::Left, none);
        cx.read(|cx| {
            let rig = &panel.read(cx).session;
            assert!(!rig.track_state(track).soloed);
            assert_eq!(rig.history().len(), before);
            assert_eq!(rig.project().track(track).unwrap().volume_db, 0.);
        });
        cx.simulate_mouse_up(to, MouseButton::Left, none);
        panel.update(cx, |p, cx| {
            assert_eq!(p.session.history().len(), before + 1);
            assert!(p.session.project().track(track).unwrap().volume_db < 0.);
            p.session.undo(UndoScope::Everything).unwrap();
            p.refresh(cx);
            assert_eq!(p.mixing.strips[0].volume_db, 0.);
            p.mixing.frame(&p.session, cx);
            assert_eq!(
                p.mixing.levels()[0],
                (track.raw(), [0.; 2], f32::NEG_INFINITY)
            );
        });
    }

    #[gpui::test]
    fn a_strip_follows_the_mute_of_the_stack_around_it(cx: &mut TestAppContext) {
        let mut rig = Rig::new("Sam");
        let voice = rig
            .edit(|e| e.add_track(TrackKind::Audio, "Voice", None))
            .unwrap();
        let folder = rig
            .edit(|e| e.create_track_stack(&[voice], StackKind::Folder, ""))
            .unwrap();
        let (panel, cx) = cx.add_window_view(|_, cx| Panel::new(rig, vec![], false, cx));
        panel.update(cx, |p, cx| {
            let silence = |p: &Panel| {
                let mut strips = p.mixing.strips.iter();
                let strip = strips.find(|strip| strip.track == voice.raw());
                strip.unwrap().silence
            };
            assert_eq!(silence(p), None);
            // Nothing in the song changes, and the voice has neither a curve nor a hand on it.
            let of = Automated::Mute(folder);
            p.session.hold(of, 1.);
            p.mixing.frame(&p.session, cx);
            assert_eq!(silence(p), Some(Silence::Stack(folder)));
            p.session.hold(of, 0.);
            p.mixing.frame(&p.session, cx);
            assert_eq!(silence(p), None);
        });
    }

    #[gpui::test]
    fn other_editor_changes_selection_contents_and_owns_notes(cx: &mut TestAppContext) {
        let mut rig = Rig::new("Sam");
        let mut other = Editor::in_memory(Rig::without_project("Mira").profile.me().clone());
        let track = other
            .add_track(TrackKind::Instrument, "Keys", None)
            .unwrap();
        let slot = other
            .add_slot(track, Device::Plugin(instrument()), None, None)
            .unwrap();
        let clip = other
            .add_midi_clip(track, 0, TICKS_PER_QUARTER, "Verse")
            .unwrap();
        let source = other.project().clip(clip).unwrap().source;
        let top = NewNote {
            hold: Default::default(),
            start: 0,
            length: TICKS_PER_QUARTER,
            key: 127,
            velocity: 90,
        };
        other.add_notes(source, &[top]).unwrap();
        rig.edit(|e| e.receive((1..).zip(other.take_outgoing())))
            .unwrap();
        rig.select_track(Some(track));
        let (panel, cx) = cx.add_window_view(|_, cx| Panel::new(rig, vec![clip], true, cx));
        cx.simulate_resize(size(px(224.), px(800.)));
        other.rename_track(track, "Piano").unwrap();
        other.mute_clips(&[clip], true).unwrap();
        panel.update(cx, |p, cx| {
            p.session
                .edit(|e| e.receive((100..).zip(other.take_outgoing())))
                .unwrap();
            p.refresh(cx);
            let strip = &p.mixing.strips[0];
            assert_eq!(strip.name, "Piano");
            assert_eq!(strip.slots[0].locked_by.as_deref(), Some("Mira"));
            let error = p
                .mixing
                .strip_event(
                    &mut p.session,
                    &StripEvent::RemovePlugin { slot: slot.raw() },
                    cx,
                )
                .unwrap_err()
                .to_string();
            assert!(error.contains("Mira") && error.ends_with('.'));
            let error = p
                .mixing
                .region_event(
                    &mut p.session,
                    &RegionEvent::SetTranspose {
                        regions: vec![clip.raw()],
                        semitones: 1,
                    },
                )
                .unwrap_err()
                .to_string();
            assert!(error.contains("Mira") && error.contains("instrument"));
        });
        cx.run_until_parked();
        click(cx, "Mute");
        click(cx, "Loop");
        click(cx, "region-color-2");
        cx.read(|cx| {
            let clip = panel.read(cx).session.project().clip(clip).unwrap();
            assert!(!clip.muted);
            assert_eq!(clip.looped, Loop::UntilNext);
            assert!(clip.colour.is_some());
        });
    }

    /// The file is not here.
    fn publish(rig: &mut Rig, track: TrackId, slot: SlotId, source: SourceId) -> VersionId {
        rig.edit(|e| {
            e.publish_version(NewVersion {
                is_cut: false,
                source,
                slots: vec![slot],
                recipe: e.project().recipe(source, track).unwrap(),
                file: FileHash([12; 32]),
                gain: 1.,
                bpm: e.project().bpm(),
                beat_zero: 0,
                frames: 48000,
                length: TICKS_PER_QUARTER * 2,
            })
        })
        .unwrap()
    }

    #[gpui::test]
    fn the_sound_of_a_region_does_not_load_where_moss_reads_none(cx: &mut TestAppContext) {
        let mut rig = Rig::new("Sam");
        let (track, slot) = rig.add_instrument("Keys");
        let clip = rig
            .edit(|e| e.add_midi_clip(track, 0, TICKS_PER_QUARTER * 2, "Verse"))
            .unwrap();
        let source = rig.project().clip(clip).unwrap().source;
        publish(&mut rig, track, slot, source);
        rig.plugins.uninstall(&instrument());
        rig.open();
        rig.select_track(Some(track));
        let (panel, cx) = cx.add_window_view(|_, cx| Panel::new(rig, vec![clip], true, cx));
        let says = match cfg!(target_os = "macos") {
            true => "Loading…",
            false => "Can't be read yet",
        };
        cx.read(|cx| {
            let region = &panel.read(cx).mixing.regions[0];
            assert_eq!(region.version.as_ref().unwrap().status, says);
        });
    }

    #[gpui::test]
    fn quantize_keys_and_choose_a_version(cx: &mut TestAppContext) {
        let mut rig = Rig::new("Sam");
        let (track, slot) = rig.add_instrument("Keys");
        let clip = rig
            .edit(|e| e.add_midi_clip(track, 0, TICKS_PER_QUARTER * 2, "Verse"))
            .unwrap();
        let source = rig.project().clip(clip).unwrap().source;
        rig.edit(|e| {
            e.add_notes(
                source,
                &[NewNote {
                    hold: Default::default(),
                    start: 5300,
                    length: 960,
                    key: 60,
                    velocity: 100,
                }],
            )
        })
        .unwrap();
        let version = publish(&mut rig, track, slot, source);
        rig.select_track(Some(track));
        let (panel, cx) = cx.add_window_view(|_, cx| Panel::new(rig, vec![clip], true, cx));
        cx.simulate_resize(size(px(224.), px(800.)));
        click(cx, "quantize");
        cx.simulate_keystrokes("down down enter");
        click(cx, "version");
        click(cx, "version-1");
        cx.read(|cx| {
            let p = panel.read(cx);
            assert_eq!(
                p.session.project().notes(source)[0].start,
                TICKS_PER_QUARTER / 2
            );
            assert_eq!(
                p.session.project().clip(clip).unwrap().pinned,
                Some(version)
            );
            assert_eq!(
                p.mixing.regions[0].version.as_ref().unwrap().status,
                "Pinned"
            );
        });
        click(cx, "version");
        click(cx, "version-0");
        cx.read(|cx| {
            assert!(
                panel
                    .read(cx)
                    .session
                    .project()
                    .clip(clip)
                    .unwrap()
                    .pinned
                    .is_none()
            )
        });
    }

    #[gpui::test]
    fn menu_search_inserts_and_remembers_only_available_classes(cx: &mut TestAppContext) {
        let mut rig = Rig::new("Sam");
        let track = rig
            .edit(|e| e.add_track(TrackKind::Instrument, "Keys", None))
            .unwrap();
        let source = plugins_tab::preview::fixture(rig.folder(), false).unwrap();
        let info = source.find(4u128.to_be_bytes()).unwrap().clone();
        let system = Rc::new(SystemPlugins::default());
        let _feed = cx.update(|cx| {
            plugins_tab::share(source, cx);
            Library::new(system.clone(), cx)
        });
        assert!(system.is_installed(&SystemPlugins::describe(&info)));
        let (panel, cx) = cx.add_window_view(|_, cx| Panel::new(rig, vec![], false, cx));
        cx.simulate_resize(size(px(460.), px(480.)));
        click(cx, "Instrument");
        cx.simulate_input("concert grand");
        cx.simulate_keystrokes("enter");
        let choice = cx.read(|cx| {
            let p = panel.read(cx);
            let slot = p.session.project().instrument(track).unwrap();
            assert_eq!(slot.device.name(), "Concert Grand");
            let catalog = p.library.catalog.read(cx);
            let key = &catalog.recent[0];
            catalog
                .choices
                .iter()
                .find(|p| &p.key == key)
                .unwrap()
                .clone()
        });
        panel.update(cx, |p, cx| {
            let slot = p.session.project().instrument(track).unwrap().id;
            // The window opens by itself when the plugin is loaded.
            (p.session).until("the window", |s| s.slot_state(slot).window_is_open);
            let lib = plugins_tab::library(cx).unwrap();
            lib.update(cx, |lib, cx| {
                lib.set_enabled(&info.path, false).unwrap();
                cx.notify();
            });
            let before = p.session.history().len();
            let result = p.mixing.strip_event(
                &mut p.session,
                &StripEvent::AddPlugin {
                    track: track.raw(),
                    choice,
                    position: 0,
                },
                cx,
            );
            assert!(result.unwrap_err().to_string().contains("Settings"));
            assert_eq!(before, p.session.history().len());
        });
        cx.read(|cx| assert!(panel.read(cx).library.catalog.read(cx).recent.is_empty()));
    }

    #[gpui::test]
    fn effects_move_in_signal_order_and_master_mute_preserves_its_fader(cx: &mut TestAppContext) {
        let mut rig = Rig::new("Sam");
        let (keys, instrument) = rig.add_instrument("Keys");
        let voice = rig
            .edit(|e| e.add_track(TrackKind::Audio, "Voice", None))
            .unwrap();
        let first = rig
            .insert_plugin(keys, crate::presenters::support::effect(), None)
            .unwrap();
        let second = rig
            .insert_plugin(voice, crate::presenters::support::effect(), None)
            .unwrap();
        rig.set_master_volume(-6.);
        rig.solo_tracks(&[keys, voice], true);
        let (panel, cx) = cx.add_window_view(|_, cx| Panel::new(rig, vec![], false, cx));
        cx.simulate_resize(size(px(336.), px(450.)));
        let solo = cx.debug_bounds("S").unwrap().center();
        cx.simulate_click(
            solo,
            Modifiers {
                alt: true,
                ..Default::default()
            },
        );
        panel.update(cx, |p, cx| {
            assert!(!p.session.track_state(keys).soloed);
            assert!(!p.session.track_state(voice).soloed);
            p.strip(
                &StripEvent::MovePlugin {
                    slot: second.raw(),
                    track: keys.raw(),
                    position: 0,
                },
                cx,
            );
            p.strip(
                &StripEvent::BypassPlugin {
                    slot: first.raw(),
                    bypassed: true,
                },
                cx,
            );
            let slots = p.session.project().slots(keys);
            assert_eq!(
                slots.iter().map(|slot| slot.id).collect::<Vec<_>>(),
                [instrument, second, first]
            );
            assert!(slots[2].bypassed);
            p.strip(&StripEvent::RemovePlugin { slot: second.raw() }, cx);
            assert!(p.session.project().slot(second).is_none());
            p.strip(
                &StripEvent::SetMute {
                    track: TrackId::OUTPUT.raw(),
                    muted: true,
                },
                cx,
            );
            // For everybody, unlike the volume of this computer in the control bar.
            assert!(p.session.project().track(TrackId::OUTPUT).unwrap().muted);
            assert_eq!(p.session.master_volume(), -6.);
            let output = p.mixing.strips.last().unwrap();
            assert_eq!(output.silence, Some(Silence::Muted));
            p.strip(
                &StripEvent::SetMute {
                    track: TrackId::OUTPUT.raw(),
                    muted: false,
                },
                cx,
            );
            assert!(!p.session.project().track(TrackId::OUTPUT).unwrap().muted);
        });
    }

    #[gpui::test]
    fn fade_changes_keep_each_other_end_and_undo_together(cx: &mut TestAppContext) {
        let mut rig = Rig::new("Sam");
        let track = rig
            .edit(|e| e.add_track(TrackKind::Audio, "Vox", None))
            .unwrap();
        let clips: Vec<_> = (1..=2)
            .map(|i| {
                rig.edit(|e| {
                    let clip = e.add_recording(
                        track,
                        NewRecording {
                            file: FileHash([i; 32]),
                            frames: 48000,
                            beat_zero: 0,
                            bpm: Some(e.project().bpm()),
                            follow_tempo: false,
                        },
                        0,
                        0,
                        "Vox",
                    )?;
                    e.set_clip_fades(&[clip], 0., f64::from(i))?;
                    Ok(clip)
                })
                .unwrap()
            })
            .collect();
        rig.select_track(Some(track));
        let (panel, cx) = cx.add_window_view(|_, cx| Panel::new(rig, clips.clone(), true, cx));
        cx.simulate_resize(size(px(224.), px(800.)));
        click(cx, "follow");
        let position = cx.debug_bounds("Fade In").unwrap().center();
        cx.simulate_event(gpui::MouseDownEvent {
            position,
            button: MouseButton::Left,
            click_count: 2,
            first_mouse: false,
            modifiers: Modifiers::default(),
        });
        cx.simulate_mouse_up(position, MouseButton::Left, Modifiers::default());
        cx.simulate_input("12");
        cx.simulate_keystrokes("enter");
        panel.update(cx, |p, cx| {
            for (i, id) in clips.iter().enumerate() {
                let c = p.session.project().clip(*id).unwrap();
                assert!(c.follow_tempo);
                assert_eq!((c.fade_in_ms, c.fade_out_ms), (12., (i + 1) as f64));
            }
            p.session.undo(UndoScope::Edits).unwrap();
            p.refresh(cx);
            assert!(p.mixing.regions.iter().all(|r| r.fades_ms.unwrap().0 == 0.));
        });
    }
}
