//! The plug-in lineup and project belong to the request. Only file loading
//! follows the live session while a row of exports waits.

use super::offline_plugins::Part;
use super::{Late, Piece, RenderOptions};
use crate::effects::knobs_of;
use crate::playback_plan::{
    Behind, Material, Need, Planner, RegionSound, Samples, Shape, needs_no_file, passes_in,
    region_sound,
};
use crate::sounds::availability::unavailable;
use crate::sounds::freeze::strips_of;
use crate::sounds::plugins::built_in_effects::{table_curves, unknown_in};
use crate::sounds::{FileState, SlotStatus, Sounds, still_looking_for};
use crate::state::{Core, Mix, key_of};
use crate::{SAMPLE_RATE, SessionError};
use moss_audio_engine::{MAX_SLOTS, Plan, PlanTrack, TrackKey};
use moss_project_model::{
    Automated, Clip, ClipId, ControlKind, FileHash, Performance, Project, Slot, SlotId, TempoMap,
    Ticks, TrackId, TrackKind,
};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::sync::Arc;

#[derive(Default)]
pub(in crate::sounds) struct LeadIn {
    pub start: Ticks,
    pub limited: bool,
    /// Earlier halves of a split. Only the notes that they hold over the split
    /// are rendered, and they are never replaced.
    pub clips: BTreeSet<ClipId>,
    /// The song plays on up to here behind the range, because that changes how the last sounds
    /// die away: always for a freeze, else only where an effect holds them.
    pub plays_on_to: Option<Ticks>,
}

impl Piece {
    /// All that something of the song is needed for.
    fn played(&self) -> Range<Ticks> {
        self.lead.start..self.lead.plays_on_to.unwrap_or(self.range.1)
    }

    /// The strips whose effects are in the file, with all that steers them.
    fn sources(&self, p: &Project) -> BTreeSet<TrackId> {
        if self.tracks.is_empty() {
            return p.upstream([TrackId::OUTPUT]);
        }
        let tracks = self.tracks.iter();
        p.upstream(tracks.flat_map(|&id| p.controlled_strips(id)))
    }

    /// Lets the song play on where one of the effects holds a sound behind the end.
    pub fn play_on_while_held(&mut self, p: &Project) {
        let sources = self.sources(p).into_iter();
        let slots = sources.flat_map(|id| p.slots(id)).map(|slot| slot.id);
        self.lead.plays_on_to = p.held_until(slots, self.range.1);
    }

    /// Start early enough for everything that still sounds at the start:
    /// held and pedalled notes from their attack, and `tail` seconds of
    /// releases and effects, including the sound that was there before a hold.
    pub fn prepare_lead(&mut self, p: &Project, options: RenderOptions, tail: f64) {
        let from = self.range.0;
        self.lead.start = from;
        if from == 0 {
            return;
        }
        let sources = self.sources(p);
        let back = |at, seconds: f64| {
            (at + p.tempo().ticks_for_seconds(at, -seconds).floor() as Ticks).max(0)
        };
        let effects = !options.bypass_effects
            && sources.iter().any(|&id| {
                p.slots(id)
                    .iter()
                    .any(|s| !s.bypassed && !s.device.is_instrument())
            });
        let mut lead = back(from, tail);
        if effects {
            // What has been held in this time is older than that, and can come from an earlier
            // hold, such as that of a Delay in front of a Reverb.
            let slots = || {
                let slots = sources.iter().flat_map(|&id| p.slots(id));
                slots.map(|slot| slot.id)
            };
            while let Some(start) = p.hold_begins_after(slots(), lead..from) {
                let earlier = back(start, tail);
                if earlier >= lead {
                    break;
                }
                lead = earlier;
            }
        }
        let tail = lead;
        // Without effects only the filters of the meter need a past.
        let audio = if effects { tail } else { back(from, 2.) };
        for track in sources {
            let selected = self.tracks.contains(&track);
            let clips: Vec<_> = p
                .clips_on(track)
                .filter(|c| !c.muted && (!selected || self.clips.contains(&c.id)))
                .collect();
            let heard = clips
                .iter()
                .filter(|c| c.kind == TrackKind::Audio && c.start < from)
                .filter(|c| c.repeats_until > audio)
                .map(|c| c.start.max(audio));
            self.lead.start = heard.fold(self.lead.start, Ticks::min);
            if clips.iter().all(|c| c.kind == TrackKind::Audio) {
                continue;
            }
            if selected {
                self.lead.clips.extend(self.previous_splits(p, track));
            }
            let mut music = if selected {
                self.performance(p, &clips)
            } else {
                p.performance_of(clips.iter().copied())
            };
            p.process_midi(track, &mut music, clips);
            let since = held_since(&music, tail);
            let first = music.notes.iter().find(|n| n.end > since);
            self.lead.start = first.map_or(from, |n| n.start).min(self.lead.start);
        }
        let limit = back(from, 60.);
        self.lead.limited = self.lead.start < limit;
        self.lead.start = self.lead.start.max(limit);
    }

    /// What the chosen regions of one track play. A note held over a split
    /// comes with its attack. The rest of the earlier half is not part of the
    /// piece, and neither is its tail.
    pub fn performance(&self, p: &Project, clips: &[&Clip]) -> Performance {
        let Some(own) = clips.iter().min_by_key(|c| c.start) else {
            return Performance::default();
        };
        let mut all = clips.to_vec();
        all.extend(
            p.clips_on(own.track)
                .filter(|c| self.lead.clips.contains(&c.id)),
        );
        let mut music = p.performance_alone(&all);
        if all.len() > clips.len() {
            let since = held_since(&music, own.start);
            music
                .notes
                .retain(|n| n.start >= own.start || n.end > since);
        }
        music
    }

    fn previous_splits(&self, p: &Project, track: TrackId) -> BTreeSet<ClipId> {
        let mut edges = BTreeMap::new();
        let key = |c: &Clip| (c.source, c.start - c.source_start, c.sound_from, c.pinned);
        let mut earlier = Vec::new();
        for c in p.clips_on(track).filter(|c| !c.muted) {
            if self.clips.contains(&c.id) && c.start <= self.range.0 {
                edges.insert(key(c), c.start);
            } else if c.end() <= self.range.0 {
                earlier.push(c);
            }
        }
        earlier.sort_by_key(|c| std::cmp::Reverse(c.end()));
        let mut ids = BTreeSet::new();
        for c in earlier {
            if let Some(edge) = edges.get_mut(&key(c))
                && *edge == c.end()
            {
                *edge = c.start;
                ids.insert(c.id);
            }
        }
        ids
    }
}

/// When the pedal that is down at `tick` was pressed, or else `tick`. What ended
/// after that still sounds.
fn held_since(music: &Performance, tick: Ticks) -> Ticks {
    let pedal = music.controls.iter().take_while(|c| c.tick < tick);
    let pedal = pedal.filter(|c| c.kind == ControlKind::Controller(64));
    pedal.fold(tick, |since, c| match c.amount >= 0.5 {
        true => since.min(c.tick),
        false => tick,
    })
}

pub(in crate::sounds) struct Snapshot {
    pub project: Project,
    /// Sources that must survive even a partly audible bounce in place.
    pub missing: BTreeSet<ClipId>,
    /// They are in it, but not as they sound now.
    pub older: BTreeSet<ClipId>,
    /// The files that frozen tracks play. They come with the order, because a track can be
    /// unfrozen before it is its turn.
    pub frozen: BTreeMap<TrackId, Arc<[f32]>>,
    // Measurements have no destination path either, but must include folder
    // faders and use the same region boundaries as exported tracks.
    in_place: bool,
    mix: Mix,
    live: BTreeSet<TrackId>,
    places: BTreeMap<SlotId, usize>,
    /// Their settings are about to be saved, so the bounce takes what the project has then.
    pub pending: BTreeSet<SlotId>,
    /// Why these do not run here.
    silent: BTreeMap<SlotId, String>,
    /// Moss was still looking for these.
    searching: BTreeSet<SlotId>,
    /// Of somebody else, and whether they are connected.
    theirs: BTreeMap<SlotId, bool>,
    in_hand: BTreeSet<SlotId>,
    settings: BTreeMap<SlotId, FileHash>,
}

impl Snapshot {
    pub fn new(core: &Core, sounds: &Sounds, mix: bool, in_place: bool) -> Self {
        let project = core.editor.project().clone();
        let mut live = BTreeSet::new();
        let mut places = BTreeMap::new();
        let mut pending: BTreeSet<_> = sounds
            .slots
            .live
            .iter()
            .filter(|slot| {
                (slot.keeper()).is_some_and(|keeper| keeper.is_unsaved() || !keeper.is_settled())
                    || slot.running().is_some_and(|r| r.parameters.is_setting())
            })
            .map(|slot| slot.slot)
            .collect();
        let (mut silent, mut in_hand) = (BTreeMap::new(), BTreeSet::new());
        let (mut theirs, mut searching) = (BTreeMap::new(), BTreeSet::new());
        for track in project.strips_in_order() {
            let needs_file = project
                .first_segment(track.id)
                .iter()
                .any(|s| s.device.needs_update());
            let mut place = 0;
            for slot in project.slots(track.id) {
                // It is about to be known how it has started, see `PluginStateSaver::first`.
                if slot.state.is_none() && slot.device.plugin().is_some() {
                    pending.insert(slot.id);
                }
                let status = sounds.slot_state(core, slot.id).status;
                if status == SlotStatus::Searching {
                    searching.insert(slot.id);
                }
                if matches!(
                    status,
                    SlotStatus::Crashed(_)
                        | SlotStatus::NeedsUpdate
                        | SlotStatus::Searching
                        | SlotStatus::NotInstalled
                        | SlotStatus::SomebodyElses(_)
                ) {
                    silent.insert(slot.id, sounds.why_not_heard(core, slot));
                    if let Some(owner) = slot.owner.filter(|owner| *owner != core.editor.me()) {
                        theirs.insert(slot.id, sounds.renders.here().contains(&owner));
                    }
                    continue;
                }
                if slot.device.is_instrument() {
                    if needs_file {
                        continue;
                    }
                    live.insert(track.id);
                    places.insert(slot.id, 0);
                } else {
                    place += 1;
                    if place < MAX_SLOTS {
                        places.insert(slot.id, place);
                    }
                }
                if sounds.is_in_hand(slot.id) {
                    in_hand.insert(slot.id);
                }
            }
        }
        // Monitoring volume, held controls and a recording never affect a file.
        let mut mixer = Mix::default();
        if mix {
            mixer.solo = core.mix.solo.clone();
        }
        let mut snapshot = Self {
            project,
            missing: BTreeSet::new(),
            older: BTreeSet::new(),
            frozen: BTreeMap::new(),
            in_place,
            mix: mixer,
            live,
            places,
            pending,
            silent,
            searching,
            theirs,
            in_hand,
            settings: BTreeMap::new(),
        };
        snapshot.take_files(sounds);
        snapshot
    }

    /// Once more when it is its turn, for those that had to be read from the disk. Those that
    /// came with the order stay: another render can be another performance.
    pub fn take_files(&mut self, sounds: &Sounds) {
        let mut files = sounds.frozen.files_for(&self.project);
        files.retain(|&track, _| {
            // Has just been turned, and the project does not know it yet.
            let is_new = |slot: &Slot| {
                self.pending.contains(&slot.id) || self.settings.contains_key(&slot.id)
            };
            !self.project.slots(track).iter().any(is_new)
        });
        for (track, sound) in files {
            self.frozen.entry(track).or_insert(sound);
        }
    }

    /// Whether nothing else begins behind the range. Then what is in it rings on.
    pub fn rings_out(&self, piece: &Piece) -> bool {
        let end = piece.range.1;
        let ends = |&id: &ClipId| {
            let clip = self.project.clip(id);
            clip.is_none_or(|clip| clip.repeats_until <= end)
        };
        end >= self.project.end() || (!piece.tracks.is_empty() && piece.clips.iter().all(ends))
    }

    /// Whether nothing can stand in for this plug-in, neither silence nor the sound without it.
    fn is_needed(&self, slot: &Slot) -> bool {
        slot.device.needs_update() || self.searching.contains(&slot.id)
    }

    fn why_needed(&self, slot: &Slot) -> SessionError {
        let name = slot.device.name();
        SessionError::Say(match self.searching.contains(&slot.id) {
            true => still_looking_for(name),
            false => format!("“{name}” needs a newer Moss."),
        })
    }

    /// Why this has to wait for plug-ins of somebody else, if so.
    fn wait_for(&self, slots: &[SlotId], late: Late) -> Result<(), SessionError> {
        let is_away = |slot: &&SlotId| self.theirs.get(slot) == Some(&false);
        let away = slots.iter().find(is_away);
        let hint = match late {
            Late::Wait if away.is_none() => "",
            Late::Refuse(hint) => hint,
            Late::Wait | Late::GoOn => return Ok(()),
        };
        let theirs = || slots.iter().find(|slot| self.theirs.contains_key(slot));
        let Some(slot) = away.or_else(theirs) else {
            return Ok(());
        };
        let why = self.silent.get(slot).map_or("", String::as_str);
        Err(SessionError::Late(format!("{why} {hint}").trim().into()))
    }

    pub fn settle(&mut self, core: &Core) {
        for id in std::mem::take(&mut self.pending) {
            if let Some(state) = core.editor.project().slot(id).and_then(|s| s.state) {
                self.settings.insert(id, state);
            }
        }
    }

    pub fn skip_unavailable(&mut self, core: &Core, sounds: &Sounds) {
        let current = core.editor.project();
        self.places.retain(|&id, _| {
            // Removed slots report Loading too. A deleted track can still
            // have slots in the model for regions moved to other tracks.
            if current
                .slot(id)
                .is_some_and(|slot| current.track(slot.track).is_some())
                && matches!(
                    sounds.slot_state(core, id).status,
                    SlotStatus::Loading | SlotStatus::Crashed(_)
                )
            {
                if let Some(slot) = self.project.slot(id).filter(|s| s.device.is_instrument()) {
                    self.live.remove(&slot.track);
                }
                return false;
            }
            true
        });
    }

    /// Why a file of this track would not be all of it. A plug-in says more than the remarks.
    pub fn lacks(&self, track: TrackId, remarks: &[String]) -> Option<String> {
        let remark = remarks.first()?;
        let strips = strips_of(&self.project, track).into_iter();
        let slots = strips.flat_map(|id| self.project.slots(id));
        let silent = slots
            .filter(|slot| !slot.bypassed)
            .filter_map(|slot| Some((slot.id, self.silent.get(&slot.id)?)));
        // What somebody else plays is here as a file.
        let why = silent.min_by_key(|(slot, _)| self.theirs.contains_key(slot));
        Some(why.map_or(remark, |(_, why)| why).clone())
    }

    pub fn same_slots(&self, now: &Project, track: TrackId) -> bool {
        let old = self.project.slots(track);
        let current = now.slots(track);
        self.project.midi_slots(track) == now.midi_slots(track)
            && old.len() == current.len()
            && old.iter().zip(current).all(|(slot, other)| {
                let Some(&state) = self.settings.get(&slot.id) else {
                    return slot == other && self.project.sounds(slot.id).eq(now.sounds(slot.id));
                };
                let mut saved = slot.clone();
                saved.state = Some(state);
                // Entered for the build that was rendered already.
                saved.plugin_build = other.plugin_build;
                saved == *other
            })
    }

    /// What goes into the file, and then what only steers effects in it. A track can
    /// be in both: the file has the chosen regions, but an effect hears all of them.
    fn inputs<'a>(
        &'a self,
        sounds: &'a Sounds,
        piece: &'a Piece,
        options: RenderOptions,
    ) -> Vec<Input<'a>> {
        let mix = piece.tracks.is_empty();
        let input = |tracks, role| {
            let mut input = Input {
                sounds,
                snapshot: self,
                tracks,
                role,
                piece,
                keep_mutes: role != Role::File
                    || (piece.combined() && !piece.all_muted(&self.project)),
                bypass: options.bypass_effects,
                files: BTreeMap::new(),
            };
            let files = self.frozen.iter();
            let files = files.filter(|(id, sound)| input.plays_file(**id, sound));
            input.files = files.map(|(id, sound)| (*id, sound.clone())).collect();
            input
        };
        // What steers a track is in the file that this plays.
        let upstream = |roots: Vec<TrackId>, role| {
            let all = input(self.project.upstream(roots.iter().copied()), role);
            let plays_file = |id| all.files.contains_key(&id);
            input(self.project.upstream_of_files(roots, plays_file), role)
        };
        if mix {
            return vec![input(BTreeSet::new(), Role::Mix)];
        }
        if let Some(folder) = piece.measured_folder(&self.project) {
            let strips = self.project.controlled_strips(folder);
            return vec![upstream(strips, Role::Folder)];
        }
        if let [id] = piece.tracks.as_slice()
            && self
                .project
                .track(*id)
                .is_some_and(|t| t.kind == moss_project_model::TrackKind::Bus)
        {
            return vec![upstream(vec![*id], Role::File)];
        }
        let mut inputs = vec![input(piece.tracks.iter().copied().collect(), Role::File)];
        if !options.bypass_effects {
            let tracks = piece.tracks.iter();
            let live = tracks.filter(|id| !inputs[0].files.contains_key(id));
            let slots = live.flat_map(|id| self.project.slots(*id));
            let keys = slots
                .filter(|s| !s.bypassed)
                .filter_map(|s| self.project.heard_side_chain(s));
            let keys: Vec<_> = keys.collect();
            if !keys.is_empty() {
                inputs.push(upstream(keys, Role::Key));
            }
        }
        inputs
    }

    /// What the file of a piece will lack, with the track that lacks it.
    pub(in crate::sounds) fn unavailable_in(
        &self,
        session: &crate::Session,
        piece: &Piece,
        options: RenderOptions,
    ) -> Vec<(TrackId, crate::UnavailableAudio)> {
        let (from, to) = piece.range;
        let mut found = Vec::new();
        for input in self.inputs(&session.sounds, piece, options) {
            // Not what lies under another region.
            let mut played = BTreeMap::new();
            // A chosen track is rendered even if it is muted, but not what feeds a bus.
            let hears = |track| {
                input.hears(&self.mix, track)
                    && !input.files.contains_key(&track)
                    && (piece.tracks.contains(&track) || !input.is_muted(track))
            };
            for clip in self
                .project
                .clips()
                .filter(|c| !c.muted && input.includes_clip(c.id) && hears(c.track))
            {
                if session.planner.behind(clip).is_some_and(|b| b.is_printed) {
                    continue;
                }
                for (file, zone) in unavailable(&self.project, &input, clip, from..to) {
                    let mut plays = |track| {
                        let files = played.entry(track).or_insert_with(|| input.files_in(track));
                        files.contains(&file)
                    };
                    if clip.kind == TrackKind::Audio && !plays(clip.track) {
                        continue;
                    }
                    let audio = (session.sounds).describe(
                        &session.sharing,
                        session.editor(),
                        clip,
                        file,
                        zone,
                    );
                    // The job waits for what is being read from the disk.
                    if !matches!(audio.state, FileState::Loading(_)) || !input.is_here(file) {
                        found.push((clip.track, audio));
                    }
                }
            }
        }
        found
    }

    pub fn needs(&self, sounds: &Sounds, piece: &Piece, options: RenderOptions) -> Vec<Need> {
        let Range { start, end } = piece.played();
        let isolated = Mix::default();
        let mix = if piece.tracks.is_empty() {
            &self.mix
        } else {
            &isolated
        };
        let inputs = self.inputs(sounds, piece, options);
        let needs = inputs.iter().flat_map(|input| {
            let mut planner = Planner::for_bounce();
            planner.plan(&self.project, input, mix, None, false);
            planner.needs(start)
        });
        let mut needs = Need::together(needs);
        needs.retain(|need| need.start < end && need.end > start);
        needs
    }

    pub fn plan(
        &mut self,
        sounds: &Sounds,
        piece: &Piece,
        options: RenderOptions,
        notes: &mut Vec<String>,
        multiple: bool,
        report: Report<'_>,
    ) -> Result<(Plan, Vec<Part>, Ticks), SessionError> {
        let isolated = Mix::default();
        let mix = if piece.tracks.is_empty() {
            &self.mix
        } else {
            &isolated
        };
        let inputs = self.inputs(sounds, piece, options);
        let planned: Vec<_> = (inputs.iter())
            .map(|input| {
                let mut planner = Planner::for_bounce();
                let plan = planner.plan(&self.project, input, mix, None, false);
                (plan, planner)
            })
            .collect();
        let all = inputs
            .iter()
            .zip(planned.iter().map(|(_, planner)| planner));
        let file = multiple.then(|| piece.output_name());
        let (mut missing, mut older) = (BTreeSet::new(), BTreeSet::new());
        notes.extend(remarks(
            self,
            mix,
            all,
            file,
            (&mut missing, &mut older),
            report,
        )?);
        let keys = inputs.iter().find(|input| input.role == Role::Key);
        let is_key =
            |key| keys.is_some_and(|input| input.tracks.iter().any(|&id| key_of(id) == key));
        let is_piece = |key| piece.tracks.iter().any(|&id| key_of(id) == key);
        // A track that is in the file and steers an effect has two strips.
        let key_strip = |key: TrackKey| match is_piece(key) && is_key(key) {
            true => !key,
            false => key,
        };
        let mut plans = planned.into_iter().map(|(plan, _)| plan);
        let mut plan = plans.next().unwrap_or_default();
        if let Some(folder) = piece.measured_folder(&self.project) {
            // Tap the output of each path once. Keep the connections into
            // member buses, including sends, and leave their inputs alone.
            let included = |key| inputs[0].tracks.contains(&TrackId::from_raw(key));
            for track in &mut plan.tracks {
                let id = TrackId::from_raw(track.key);
                let member = self.project.remote_faders(id).any(|p| p == folder);
                if member
                    && !self
                        .project
                        .volume_downstream(track.output.map(TrackId::from_raw), folder)
                {
                    track.output = None;
                } else {
                    track.output_is_off |= !track.output.is_some_and(included);
                }
                for send in Arc::make_mut(&mut track.sends) {
                    send.is_off |= !included(send.to);
                }
            }
        } else if inputs.iter().all(|input| input.role != Role::Mix) {
            let anchor = piece.anchor(&self.project);
            let shared: BTreeSet<_> = self.project.remote_faders(anchor).collect();
            for track in &mut plan.tracks {
                if !is_piece(track.key) {
                    let included = |key| inputs[0].tracks.iter().any(|&id| key_of(id) == key);
                    track.output_is_off |= !track.output.is_some_and(included);
                    for send in Arc::make_mut(&mut track.sends) {
                        send.is_off |= !included(send.to);
                    }
                    continue;
                }
                if self.in_place {
                    // Shared folders remain live on the new track. Print the
                    // other folders, including their mutes and automation.
                    let id = TrackId::from_raw(track.key);
                    track.remotes = self
                        .project
                        .remote_faders(id)
                        .zip(track.remotes.iter())
                        .filter(|(folder, _)| !shared.contains(folder))
                        .map(|(_, remote)| remote.clone())
                        .collect();
                } else if !options.include_volume_pan {
                    track.remotes = Default::default();
                } else {
                    for remote in Arc::make_mut(&mut track.remotes) {
                        remote.muted = false;
                    }
                }
                track.output_is_off = false;
                track.output = None;
                track.sends = Default::default();
                track.muted &= inputs[0].keep_mutes;
                if !piece.combined() && !options.include_volume_pan {
                    track.gain = 1.0;
                    track.pan = 0.0;
                    track.automation.volume = None;
                    track.automation.pan = None;
                    track.automation.mute = None;
                }
            }
        }
        let own = plan.tracks.len();
        for mut track in plans.flat_map(|plan| plan.tracks) {
            track.output_is_off |= !track.output.is_some_and(is_key);
            for send in Arc::make_mut(&mut track.sends) {
                send.is_off |= !is_key(send.to);
            }
            track.key = key_strip(track.key);
            if let Some((from, _)) = &mut track.input {
                *from = key_strip(*from);
            }
            plan.tracks.push(track);
        }
        for track in &mut plan.tracks {
            for source in track.side_chains.iter_mut().flatten() {
                *source = key_strip(*source);
            }
        }
        let from_file = |key: &TrackKey| {
            inputs.iter().any(|input| {
                let mut files = input.files.keys().map(|&id| key_of(id));
                files.any(|file| match input.role {
                    Role::Key => key_strip(file) == *key,
                    _ => file == *key,
                })
            })
        };
        let mut parts = Vec::new();
        for track in self.project.strips_in_order() {
            let key = key_of(track.id);
            let strips = [key, !key].into_iter().filter(|key| {
                !from_file(key)
                    && plan.tracks.iter().any(|t| {
                        (t.key == *key && !t.muted) || t.input.is_some_and(|(from, _)| from == *key)
                    })
            });
            let strips: Vec<_> = strips.collect();
            if strips.is_empty() {
                continue;
            }
            let embedded = if self.live.contains(&track.id) {
                Vec::new()
            } else {
                self.project.first_segment(track.id)
            };
            if options.bypass_effects
                && embedded
                    .iter()
                    .any(|s| !s.device.is_instrument() && !s.bypassed)
            {
                notes.push(format!("The effects already in the instrument recording on “{}” could not be bypassed.",track.name));
            }
            for slot in self.project.slots(track.id) {
                let Some(&place) = self.places.get(&slot.id) else {
                    continue;
                };
                if slot.bypassed
                    || (place != 0
                        && (options.bypass_effects || embedded.iter().any(|s| s.id == slot.id)))
                {
                    continue;
                }
                parts.extend(strips.iter().map(|&track_key| Part {
                    track: track_key,
                    place,
                    device: slot.device.clone(),
                    side_chain: slot.side_chain.is_some(),
                    outputs: if place == 0 {
                        self.project.output_mask(track.id)
                    } else {
                        0
                    },
                    settings: self.settings.get(&slot.id).copied().or(slot.state),
                    knobs: knobs_of(slot),
                    tables: table_curves(slot, &self.project),
                    sounds: self.project.sounds(slot.id).collect(),
                }));
            }
        }
        let mut end = piece.range.1;
        if options.include_tail && self.rings_out(piece) {
            // What only steers an effect can go on for much longer.
            end = with_file_tails(&plan.tracks[..own], self.project.tempo(), end);
        }
        self.missing.extend(missing);
        self.older.extend(older);
        Ok((plan, parts, end))
    }
}

/// A live effect dies away after the range. The engine stops reading files
/// there, so leave room for releases and short fades already in a print.
fn with_file_tails(tracks: &[PlanTrack], tempo: &TempoMap, end: Ticks) -> Ticks {
    let heard = tracks.iter().filter(|t| !t.output_is_off);
    let clips = heard.flat_map(|track| {
        let prints = track.prints.iter().flat_map(|prints| &*prints.clips);
        track.clips.iter().chain(prints)
    });
    clips.fold(end, |end, clip| {
        let available = if clip.reversed {
            clip.first_frame as f64
        } else {
            (clip.samples.len() / 2) as f64 - clip.first_frame as f64
        } - tempo.frames_between(clip.start, clip.end);
        let extra =
            if !clip.fade_out.is_seam && clip.fade_out.cross != moss_project_model::FadeType::Out {
                f64::from(clip.fade_out.beyond).min(available.max(0.))
            } else if available > 1. {
                0.005 * SAMPLE_RATE
            } else {
                // A recording ends on any frame, and its region on a tick before
                // that. Its last frame must not fade as if the song stopped there.
                available.max(0.)
            };
        end.max(clip.end + tempo.after_frames(clip.end, extra).ceil() as Ticks)
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    /// The whole song.
    Mix,
    /// The chosen regions, for the file.
    File,
    /// The sum at a folder's outgoing strips, with their live mutes.
    Folder,
    /// Tracks that steer effects. They are heard by those only.
    Key,
}

struct Input<'a> {
    sounds: &'a Sounds,
    snapshot: &'a Snapshot,
    /// Empty for the whole song.
    tracks: BTreeSet<TrackId>,
    role: Role,
    piece: &'a Piece,
    keep_mutes: bool,
    bypass: bool,
    /// Of the frozen tracks that play them here.
    files: BTreeMap<TrackId, Arc<[f32]>>,
}

impl Material for Input<'_> {
    fn performance(&self, project: &Project, clips: &[&Clip]) -> Performance {
        match self.role {
            Role::File => self.piece.performance(project, clips),
            _ => project.performance_of(clips.iter().copied()),
        }
    }
    fn includes_track(&self, id: TrackId) -> bool {
        self.role == Role::Mix || self.tracks.contains(&id)
    }
    fn includes_clip(&self, id: ClipId) -> bool {
        let clip = || self.snapshot.project.clip(id);
        match self.role {
            Role::Mix => true,
            Role::File => self.piece.clips.contains(&id),
            Role::Folder | Role::Key => {
                clip().is_some_and(|clip| self.tracks.contains(&clip.track))
            }
        }
    }
    fn audio_spans(&self, project: &Project, track: TrackId) -> Vec<moss_project_model::AudioSpan> {
        if self.role != Role::File {
            project.audio_spans(track)
        } else {
            project.render_spans(
                track,
                |clip| self.includes_clip(clip.id),
                self.snapshot.in_place,
            )
        }
    }
    fn range(&self) -> Range<Ticks> {
        self.piece.played()
    }
    fn bypass_effects(&self) -> bool {
        self.bypass
    }
    fn samples(&self, hash: FileHash, shape: &Shape) -> Option<Samples> {
        self.sounds.samples(hash, shape)
    }
    fn file_state(&self, hash: FileHash) -> FileState {
        self.sounds.file_state(hash)
    }
    fn is_here(&self, hash: FileHash) -> bool {
        self.sounds.is_here(hash)
    }
    fn has_note_effect(&self, track: TrackId) -> bool {
        !self.bypass && self.sounds.slots.has_note_effect(track)
    }
    fn plays_live(&self, id: TrackId) -> bool {
        self.snapshot.live.contains(&id)
    }
    fn frozen(&self, id: TrackId) -> Option<Arc<[f32]>> {
        self.files.get(&id).cloned()
    }
    fn place_of(&self, id: SlotId) -> Option<usize> {
        self.snapshot.places.get(&id).copied()
    }
    fn is_in_hand(&self, id: SlotId) -> bool {
        self.snapshot.in_hand.contains(&id) || self.snapshot.settings.contains_key(&id)
    }
}

pub(in crate::sounds) struct Report<'a> {
    pub late: Late,
    /// One that is missing is an error.
    pub needs_files: bool,
    pub measured: Option<&'a mut Vec<(TrackId, String)>>,
    pub editor: &'a moss_project_model::Editor,
    pub sharing: &'a crate::sharing::Sharing,
}

impl Input<'_> {
    /// Whether a frozen track plays its file here. If that would be cut off, the plug-ins are
    /// better, because they let the last sounds ring on. So they are for some of its regions
    /// and for a sound without effects.
    fn plays_file(&self, track: TrackId, sound: &[f32]) -> bool {
        let project = &self.snapshot.project;
        let mut clips = project.clips_on(track).filter(|clip| !clip.muted);
        if self.bypass || !clips.all(|clip| self.includes_clip(clip.id)) {
            return false;
        }
        let frames = (sound.len() / 2) as f64;
        // What only steers an effect gets no time to ring out. A song that plays on needs none.
        let is_whole = project.tempo().after_frames(0, frames) <= self.piece.range.1 as f64
            || self.piece.lead.plays_on_to.is_some()
            || (self.role != Role::Key && self.snapshot.rings_out(self.piece));
        let mut slots = project.slots(track).iter().filter(|slot| !slot.bypassed);
        is_whole || slots.any(|slot| !self.snapshot.places.contains_key(&slot.id))
    }

    fn files_in(&self, track: TrackId) -> BTreeSet<FileHash> {
        let (from, to) = self.piece.range;
        self.audio_spans(&self.snapshot.project, track)
            .into_iter()
            .filter(|s| s.start < to && s.end > from)
            .map(|s| s.file)
            .collect()
    }

    fn hears(&self, mix: &Mix, track: TrackId) -> bool {
        self.includes_track(track)
            && (!self.keep_mutes || !self.is_muted(track))
            && !mix.solo.can_skip(track)
    }

    fn is_muted(&self, track: TrackId) -> bool {
        let project = &self.snapshot.project;
        project.track(track).is_none_or(|t| t.muted)
            && project.heard_curve(Automated::Mute(track)).is_none()
    }
}

/// What is in the project and will be missing in the bounce.
fn remarks<'a>(
    snapshot: &Snapshot,
    mix: &Mix,
    inputs: impl IntoIterator<Item = (&'a Input<'a>, &'a Planner)>,
    // One of several.
    file: Option<&str>,
    (missing_ids, older_ids): (&mut BTreeSet<ClipId>, &mut BTreeSet<ClipId>),
    report: Report<'_>,
) -> Result<Vec<String>, SessionError> {
    let mut measured = report.measured;
    let (project, silent) = (&snapshot.project, &snapshot.silent);
    const NO_INSTRUMENT: &str = "No instrument. Add one to hear the notes.";
    let mut no_instrument = Vec::new();
    let (mut missing, mut older, mut effects) = (Vec::new(), Vec::new(), Vec::new());
    let mut unread = Vec::new();
    for (sounds, planner) in inputs {
        let Range { start, end } = sounds.range();
        if let Some(measured) = measured.as_mut()
            && sounds.role == Role::File
            && let [id] = sounds.piece.tracks.as_slice()
            && project
                .track(*id)
                .is_some_and(|t| t.kind == moss_project_model::TrackKind::Instrument)
            && project.instrument(*id).is_none()
        {
            measured.push((*id, NO_INSTRUMENT.into()));
        }
        let is_heard = |track| sounds.hears(mix, track);
        let is_heard_in_it = |clip: &&Clip| {
            sounds.includes_clip(clip.id)
                && is_heard(clip.track)
                && !sounds.files.contains_key(&clip.track)
                && !clip.muted
                && clip.start < end
                && clip.repeats_until > start
        };
        for clip in project.clips().filter(is_heard_in_it) {
            if clip.pinned.is_none()
                && project
                    .instrument(clip.sound_from)
                    .is_some_and(|slot| slot.bypassed)
            {
                if let Some(measured) = measured.as_mut() {
                    measured.push((clip.track, "Instrument bypassed.".into()));
                }
                missing_ids.insert(clip.id);
                continue;
            }
            let behind = planner.behind(clip);
            if clip.kind == TrackKind::Instrument
                && clip.pinned.is_none()
                && !behind.is_some_and(|b| b.is_printed)
                && let Some(slot) = project
                    .first_segment(clip.sound_from)
                    .into_iter()
                    .filter(|s| snapshot.is_needed(s))
                    .find(|slot| {
                        !passes_in(project, clip, &sounds.range())
                            .into_iter()
                            .all(|pass| {
                                project.version_at(clip, pass).is_some_and(|(v, fit)| {
                                    (fit.is_right() || v.slots.contains(&slot.id))
                                        && v.files()
                                            .all(|f| sounds.file_state(f) == FileState::Ready)
                                })
                            })
                    })
            {
                return Err(snapshot.why_needed(slot));
            }
            let instrument = project.instrument(clip.sound_from);
            if clip.kind == TrackKind::Instrument
                && clip.pinned.is_none()
                && !behind.is_some_and(|behind| behind.is_printed)
                && let Some(why) = instrument.and_then(|slot| unknown_in(slot, project))
            {
                return Err(SessionError::Say(why));
            }
            let slots = late_slots(sounds, clip, behind);
            if !slots.is_empty()
                && (sounds.role != Role::Mix || project.needed_in_mix(clip.track, (start, end)))
            {
                snapshot.wait_for(&slots, report.late)?;
            }
            let unheard = behind.into_iter().flat_map(|behind| &behind.missing);
            let unheard = unheard.filter_map(|slot| project.slot(*slot));
            effects.extend(unheard.map(|slot| (slot.track, slot)));
            let track = project
                .track(clip.track)
                .map_or("Untitled", |t| t.name.as_str());
            let name = if clip.name.trim().is_empty() {
                track
            } else {
                &clip.name
            };
            let state = region_sound(project, sounds, clip, behind);
            let is_printed = behind.is_some_and(|behind| behind.is_printed);
            let mut files = if is_printed {
                BTreeMap::new()
            } else {
                unavailable(project, sounds, clip, start..end)
            };
            let describe = |file, zone| {
                sounds
                    .sounds
                    .describe(report.sharing, report.editor, clip, file, zone)
            };
            if report.needs_files && sounds.role == Role::File && !files.is_empty() {
                if clip.kind == TrackKind::Audio {
                    let played = sounds.files_in(clip.track);
                    files.retain(|file, _| played.contains(file));
                }
                if let Some((&file, &zone)) = files.first_key_value() {
                    let audio = describe(file, zone);
                    return Err(SessionError::Say(audio.message_with_total(files.len())));
                }
            }
            if state == RegionSound::NoSound || !files.is_empty() {
                if let Some(measured) = measured.as_mut() {
                    if files.is_empty() {
                        let why = match project.instrument(clip.sound_from) {
                            // One that runs here renders what lies on other tracks.
                            Some(slot) => silent.get(&slot.id).cloned().unwrap_or_else(|| {
                                format!("“{name}” is not heard yet. Its sound is on its way, try again in a few seconds.")
                            }),
                            None if clip.kind == TrackKind::Audio => {
                                format!("“{name}” has no recording.")
                            }
                            None => NO_INSTRUMENT.to_owned(),
                        };
                        measured.push((clip.track, why));
                    }
                    for (file, zone) in files {
                        let audio = describe(file, zone);
                        measured.push((clip.track, audio.message()));
                    }
                } else if files.is_empty()
                    && clip.kind == TrackKind::Instrument
                    && project.instrument(clip.sound_from).is_none()
                {
                    no_instrument.push(track);
                } else if (files.keys())
                    .any(|&file| matches!(sounds.file_state(file), FileState::Unsupported(_)))
                {
                    unread.push(name);
                } else {
                    missing.push(name);
                }
                missing_ids.insert(clip.id);
            }
            if matches!(state, RegionSound::Older | RegionSound::WithoutEffects) {
                older_ids.insert(clip.id);
            }
            if state == RegionSound::Older {
                if let Some(measured) = measured.as_mut() {
                    measured.push((
                        clip.track,
                        format!("“{name}” was measured as it sounded before the last changes. Measure again when its new sound has arrived."),
                    ));
                } else {
                    older.push(name);
                }
            }
        }
        if !sounds.bypass {
            let silent = silent_effects(project, sounds, is_heard);
            if !silent.is_empty() {
                older_ids.extend(&sounds.piece.clips);
            }
            effects.extend(silent);
        }
    }
    if let Some((_, slot)) = effects.iter().find(|(_, slot)| snapshot.is_needed(slot)) {
        return Err(snapshot.why_needed(slot));
    }
    let effects = if let Some(measured) = measured {
        for (track, slot) in effects {
            let name = slot.device.name();
            let why = silent.get(&slot.id).cloned();
            let why = why.unwrap_or_else(|| format!("“{name}” is unavailable and was skipped."));
            measured.push((track, why));
        }
        Vec::new()
    } else {
        { effects.into_iter() }
            .map(|(_, slot)| slot.device.name())
            .collect()
    };
    let mut notes = Vec::new();
    if !no_instrument.is_empty() {
        notes.push(format!(
            "{}: No instrument. Add one to hear the notes.",
            list(no_instrument)
        ));
    }
    if let Some(file) = file {
        missing.append(&mut unread);
        if !missing.is_empty() {
            notes.push(format!("“{file}” is missing audio for {}.", list(missing)));
        }
        if !older.is_empty() {
            notes.push(format!("“{file}” uses older audio for {}.", list(older)));
        }
        if !effects.is_empty() {
            notes.push(format!("“{file}” was rendered without {}.", list(effects)));
        }
        return Ok(notes);
    }
    if !missing.is_empty() {
        notes.push(format!(
            "Not in it, because the sound is missing here: {}.",
            list(missing)
        ));
    }
    if let Some(reason) = moss_media_files::CANNOT_READ
        && !unread.is_empty()
    {
        notes.push(format!("Not in it: {}. {reason}", list(unread)));
    }
    if !older.is_empty() {
        notes.push(format!(
            "Not with the last edits, because their sound has not arrived: {}.",
            list(older)
        ));
    }
    if !effects.is_empty() {
        notes.push(format!(
            "Without these effects, which do not run here: {}.",
            list(effects)
        ));
    }
    Ok(notes)
}

/// Plug-ins that run elsewhere, and whose sound as it is now is not here.
fn late_slots(sounds: &Input, clip: &Clip, behind: Option<&Behind>) -> Vec<SlotId> {
    let (snapshot, project) = (sounds.snapshot, &sounds.snapshot.project);
    let is_printed = behind.is_some_and(|behind| behind.is_printed);
    let mut slots = Vec::new();
    // Nobody prints what the user plays with in an open window here.
    let is_open = |slot: &Slot| {
        snapshot.in_hand.contains(&slot.id) && !snapshot.settings.contains_key(&slot.id)
    };
    if !project.slots(clip.track).iter().any(is_open) {
        slots.extend(behind.into_iter().flat_map(|behind| &behind.late).copied());
    }
    let is_right = |pass| {
        project
            .version_at(clip, pass)
            .is_some_and(|(version, fit)| {
                let is_here = |file| sounds.file_state(file) == FileState::Ready;
                fit.is_right() && (is_printed || version.files().all(is_here))
            })
    };
    if clip.kind == TrackKind::Instrument
        && !needs_no_file(project, sounds, clip)
        && !passes_in(project, clip, &sounds.range())
            .into_iter()
            .all(is_right)
    {
        slots.extend(project.instrument(clip.sound_from).map(|slot| slot.id));
    }
    slots
}

/// Effects that are switched on, and neither run here nor are in the file of their
/// track. The planner knows about those that other people print.
fn silent_effects<'a>(
    project: &'a Project,
    sounds: &Input,
    is_heard: impl Fn(TrackId) -> bool,
) -> Vec<(TrackId, &'a Slot)> {
    let mut found = Vec::new();
    for track in project.strips_in_order() {
        if !is_heard(track.id) || sounds.files.contains_key(&track.id) {
            continue;
        }
        let in_file = match sounds.plays_live(track.id) {
            true => Vec::new(),
            false => project.first_segment(track.id),
        };
        let segments = project.segments(track.id);
        let printed = segments.last().map_or(&[][..], |last| &last.through);
        let effects = project.slots(track.id).iter().filter(|slot| {
            !slot.bypassed
                && !printed.contains(&slot.id)
                && !slot.device.is_instrument()
                && sounds.place_of(slot.id).is_none()
                && !in_file.iter().any(|other| other.id == slot.id)
        });
        found.extend(effects.map(|slot| (track.id, slot)));
    }
    found
}

/// A few names, each once.
pub(in crate::sounds) fn list(mut names: Vec<&str>) -> String {
    const MOST: usize = 5;
    names.sort_unstable();
    names.dedup();
    let more = names.len().saturating_sub(MOST);
    names.truncate(MOST);
    let names: Vec<_> = names.iter().map(|name| format!("“{name}”")).collect();
    match more {
        0 => names.join(", "),
        _ => format!("{} and {more} more", names.join(", ")),
    }
}
