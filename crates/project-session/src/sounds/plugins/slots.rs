//! The plugins that run here, made to fit the slots of the project.
//!
//! The project says which plugins there are, and everything in here follows it: an
//! undo, an edit of somebody else and a click on this computer are the same.

use std::cell::{RefCell, RefMut};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

use moss_audio_engine::{Engine, MAX_SLOTS};
use moss_plugin_host::{AudioConfig, Health, Timing};
use moss_project_model::{Automated, EditError, FileHash, PluginFormat, Project, SlotId, TrackId};

use super::built_in_effects::{SlotIndices, table_curves, unknown_in};
use super::live_instance::{Event, Leaving, Live, Phase};
use super::processor_connection::{ProcessorConnection, places};
use super::state_saver::PluginStateSaver;
use crate::effects::knobs_of;
use crate::sounds::held_zones::HeldZones;
use crate::sounds::{SlotState, SlotStatus};
use crate::state::{Core, key_of};
use crate::{SAMPLE_RATE, SessionError};

/// How many plugins start at the same time.
pub(in crate::sounds) const STARTING: usize = 8;
/// Whoever takes longer than this waits for something, such as a licence, and does
/// not keep others from starting any more.
const USUAL_START: Duration = Duration::from_secs(10);
/// How often to look whether a plugin has been found.
const LOOK_AGAIN: Duration = Duration::from_millis(500);
/// Of a track, behind the instrument.
const EFFECTS: usize = MAX_SLOTS - 1;
const _: () = assert!(EFFECTS == moss_project_model::Editor::MAX_AUDIO_EFFECTS);

#[derive(Default)]
pub(in crate::sounds) struct Slots {
    pub revision: u64,
    pub held_zones: HeldZones,
    stats: RefCell<BTreeMap<moss_plugin_host::PluginId, Stats>>,
    late_by_track: BTreeMap<TrackId, Arc<AtomicU64>>,
    pub(in crate::sounds) unset_at_open: BTreeSet<SlotId>,
    /// These tracks play a file, so nothing of them runs here.
    frozen: BTreeSet<TrackId>,
    /// Those of a plug-in that is not installed here, and whether Moss is still looking for it.
    unfound: BTreeMap<SlotId, bool>,
    /// One for each slot whose plugin runs here, in the order of the project.
    pub(in crate::sounds) live: Vec<Live>,
    leaving: Vec<Leaving>,
    /// Deleted tracks whose processors the engine may still have: a recording holds
    /// the plan, and the undo can be faster.
    gone: BTreeSet<TrackId>,
    /// Some plugins are not installed. When to look again, because the search for
    /// them may still go on.
    look_at: Option<Instant>,
    /// Tracks whose instrument plays live.
    pub(in crate::sounds) playing: BTreeSet<TrackId>,
    /// Everything that plays, with its track, and whether the user has it in hand.
    heard: BTreeMap<SlotId, (TrackId, bool)>,
    /// Their windows open as soon as they can.
    to_open: BTreeSet<SlotId>,
    /// What the window was told.
    shown: BTreeMap<SlotId, SlotState>,
    /// What the plan was told.
    places: SlotIndices,
}

/// Who needs the settings of plugins that the project does not have. See
/// [`Live::first_is_due`].
pub(in crate::sounds) struct NeedFirst<'a> {
    /// They are about to be rendered.
    pub tracks: &'a BTreeSet<TrackId>,
    pub bounce: bool,
}

impl Slots {
    /// The plug-ins of these tracks close, and all others are there again.
    pub fn set_frozen(&mut self, tracks: BTreeSet<TrackId>) {
        if self.frozen != tracks {
            self.frozen = tracks;
            self.look_again();
        }
    }

    pub fn look_again(&mut self) {
        self.look_at = Some(Instant::now());
    }

    /// Makes plugins fit the project. Returns the tracks on which one has begun or
    /// ceased to play, or the user has taken one in hand or let go of it.
    pub fn tick(
        &mut self,
        core: &mut Core,
        has_edits: bool,
        is_shared: bool,
        arrived: &[FileHash],
        files: &crate::sounds::Files,
        need: &NeedFirst,
    ) -> Vec<TrackId> {
        let now = Instant::now();
        let look = has_edits || self.look_at.is_some_and(|at| now >= at);
        if look {
            self.look_at = None;
            let unfound = std::mem::take(&mut self.unfound);
            self.follow(core, now);
            // These do not run, so `tell` does not see that the search has ended.
            let turned = self.unfound.iter().filter(|(slot, is_searching)| {
                unfound.get(slot).is_some_and(|it| it != *is_searching)
            });
            core.changed.slots.extend(turned.map(|(slot, _)| *slot));
            self.enter_frozen_builds(core);
        }
        if std::mem::take(&mut self.held_zones.is_new) || look {
            self.follow_zones(core.editor.project(), files);
        }
        self.start_next(core, now);
        self.ask_for_first(core, need);
        for live in &mut self.live {
            if live.place.is_some() {
                live.start_own();
            }
            let build = core.plugins.build(&live.device);
            enter_build(live, build.map(|(hash, _)| hash), core);
            if live.is_mine
                && live.device.is_instrument()
                && let Some(r) = live.running()
            {
                let names = r.plugin.output_names();
                if !names.is_empty()
                    && core.editor.project().slot(live.slot).is_some_and(|s| {
                        (names.len() > 1 || !s.output_names.is_empty()) && s.output_names != names
                    })
                    && let Err(error @ EditError::Disk(_)) =
                        core.editor.set_output_names(live.slot, names)
                {
                    core.notice(SessionError::from(error).to_string());
                }
            }
            let route = requested_route(live, core.editor.project());
            let rebuild = live.build != build;
            let is_other = route_changed(live, route);
            if !is_other {
                live.clear_route_wait();
            }
            let reroute = rebuild || is_other && live.is_saved_for_route(now);
            if reroute {
                if let Phase::Running(running) = &mut live.phase {
                    // The automation that is being written would end with this one.
                    running.parameters.hands.tick(core, live.slot, true);
                }
                if live.running().is_some_and(|r| r.plugin.is_editor_open()) {
                    self.to_open.insert(live.slot);
                }
                live.build = build;
                (live.side_chain, live.outputs) = route;
            }
            if reroute || live.has_to_start_again() {
                self.leaving.extend(live.stop(Phase::Waiting));
            }
            let events = live.tick(&core.store, is_shared, arrived, now);
            if let Some(place) = live.take_curves_to_send() {
                core.engine
                    .send_curves_again(key_of(place.track), place.index);
            }
            if let Some(build) = live.build
                && let Some(id) = crate::sounds::SystemPlugins::id(&live.device)
            {
                let mut stats = stats_of(&self.stats, id, build);
                if let Some(r) = live.running() {
                    let t = r.plugin.timing();
                    let last = live.counted;
                    stats.late += t.late.saturating_sub(last.late);
                    stats.blocks += t.blocks.saturating_sub(last.blocks);
                    stats.seconds += t.plugin.as_secs_f64() * t.blocks as f64
                        - last.plugin.as_secs_f64() * last.blocks as f64;
                    let hangs = r.plugin.health() == Health::NotResponding;
                    if hangs && !live.hang_is_counted {
                        stats.crashes.push("It did not respond.".into());
                    }
                    live.hang_is_counted = hangs;
                    live.counted = t;
                }
                for event in &events {
                    if let Event::Failed {
                        why,
                        is_crash: true,
                        ..
                    } = event
                    {
                        stats.crashes.push(why.clone())
                    }
                }
            }
            for event in events {
                self.leaving.extend(carry_out(event, live, core));
            }
            if self.to_open.contains(&live.slot) && live.open_window() {
                self.to_open.remove(&live.slot);
            }
            if let Some(problem) = live.window_problem() {
                core.notice(problem);
            }
        }
        self.seat(&mut core.engine, now);
        self.turn_knobs(core, look, now);
        let playing = self.live.iter().filter(|live| live.device.is_instrument());
        let playing = playing.filter(|live| !live.is_in_files && live.is_playing());
        let playing: BTreeSet<_> = playing.map(|live| live.track).collect();
        self.playing = playing;
        self.bypass(&mut core.engine);
        self.listen(core);
        self.tell(core);
        let heard = self.live.iter().filter(|live| live.is_playing());
        let heard = heard.map(|live| (live.slot, (live.track, live.is_in_hand())));
        let old = std::mem::replace(&mut self.heard, heard.collect());
        let is_new = |(slot, state): &(&SlotId, &(TrackId, bool))| old.get(slot) != Some(state);
        let new = self.heard.iter().filter(is_new);
        let gone = old
            .iter()
            .filter(|(slot, state)| self.heard.get(slot) != Some(*state));
        let tracks: BTreeSet<_> = new.chain(gone).map(|(_, (track, _))| *track).collect();
        tracks.into_iter().collect()
    }

    /// Looks up which plugins have to run, and where.
    fn follow(&mut self, core: &Core, now: Instant) {
        let (project, me) = (core.editor.project(), core.editor.me());
        let old = self.live.drain(..).map(|live| (live.slot, live));
        let mut old: BTreeMap<_, _> = old.collect();
        self.to_open.retain(|slot| project.slot(*slot).is_some());
        for track in project.strips_in_order() {
            if self.frozen.contains(&track.id) {
                continue;
            }
            let first = self.live.len();
            let segment = project.first_segment(track.id);
            // Use the instrument file when a later insert in it cannot run here.
            let needs_file = segment.iter().any(|slot| slot.device.needs_update());
            let in_files: BTreeSet<_> = (segment.iter())
                .filter(|slot| !slot.device.is_instrument())
                .map(|slot| slot.id)
                .collect();
            for slot in project.slots(track.id) {
                if slot.device.needs_update() {
                    continue;
                }
                let is_mine = slot.owner.is_none_or(|owner| owner == me);
                // The others hear a file of it. So I hear that, too, even if I have
                // the same plugin. There are no files of buses.
                if !is_mine && track.kind.has_clips() {
                    continue;
                }
                let plugin = slot.device.plugin();
                if plugin.is_some() && !core.plugins.is_installed(&slot.device) {
                    self.look_at = Some(now + LOOK_AGAIN);
                    let is_searching = core.plugins.is_searching(&slot.device);
                    self.unfound.insert(slot.id, is_searching);
                    continue;
                }
                let known = old.remove(&slot.id);
                let mut live = known.unwrap_or_else(|| {
                    let mut live = Live::new(slot.id, &slot.device, track.id);
                    live.build = core.plugins.build(&slot.device);
                    live.side_chain = slot.side_chain.is_some();
                    if slot.device.is_instrument() {
                        live.outputs = project.output_mask(track.id);
                    }
                    live
                });
                live.track = track.id;
                live.track_name.clone_from(&track.name);
                if live.is_mine && !is_mine {
                    live.give_away();
                }
                live.is_mine = is_mine;
                live.bypassed = slot.bypassed;
                live.is_in_files =
                    in_files.contains(&slot.id) || needs_file && slot.device.is_instrument();
                live.request_settings(slot.state, core.editor.slot_state_revision(slot.id), now);
                live.first_is_due |= plugin.is_some()
                    && slot.state.is_none()
                    && !self.unset_at_open.contains(&slot.id)
                    && !project.was_rendered_through(slot.id);
                let heard = core.slot_heard(live.slot).unwrap_or(slot);
                live.knobs = knobs_of(heard);
                live.unknown = unknown_in(heard, project);
                live.build_tables(table_curves(heard, project));
                let has_failed = matches!(live.phase, Phase::Failed(_));
                if plugin.is_some() {
                    live.set_curves(curves_of(project, slot.id));
                } else if live.unknown.is_some() != has_failed {
                    // Somebody with a newer Moss has turned a knob, or has taken that back.
                    self.leaving.extend(live.stop(Phase::Waiting));
                }
                // Effects get theirs below.
                live.place = Some(0);
                self.live.push(live);
            }
            let effects = self.live[first..].iter_mut();
            let mut effects: Vec<_> = effects.filter(|l| !l.device.is_instrument()).collect();
            let places_now = effects.iter().map(|live| {
                let place = live.seat.place().filter(|place| place.track == track.id);
                place.map(|place| place.index)
            });
            let places = places(&places_now.collect::<Vec<_>>(), EFFECTS);
            for (live, place) in effects.iter_mut().zip(places) {
                live.place = place;
            }
        }
        for mut live in old.into_values() {
            let leaving = live.stop(Phase::Waiting);
            if project.track(live.track).is_some() {
                self.leaving.extend(leaving);
            } else {
                // The engine lets go of the whole track.
                self.gone.insert(live.track);
            }
        }
    }

    /// The renders for the others go on, and trust what the project says about the builds.
    fn enter_frozen_builds(&self, core: &mut Core) {
        let (project, me) = (core.editor.project(), core.editor.me());
        let slots = self.frozen.iter().flat_map(|&track| project.slots(track));
        let mine = slots.filter(|slot| slot.owner.is_none_or(|owner| owner == me));
        let new = mine.filter_map(|slot| {
            let (build, _) = core.plugins.build(&slot.device)?;
            (slot.plugin_build != Some(build)).then_some((slot.id, build))
        });
        for (slot, build) in new.collect::<Vec<_>>() {
            // The next look tries it again.
            let _ = core.editor.set_plugin_build(slot, Some(build));
        }
    }

    /// The Samplers play the zones of the song, and those in a hand as it has them.
    fn follow_zones(&mut self, project: &Project, files: &crate::sounds::Files) {
        for live in &mut self.live {
            if crate::effects::instrument_of(&live.device) != Some(crate::Instrument::Sampler) {
                continue;
            }
            let held = self.held_zones.of(live.slot);
            let samples = files.samples_for(project.sounds_with(live.slot, held));
            if !(samples.iter().map(|s| s.0)).eq(live.samples.iter().map(|s| s.0)) {
                // Notes of the other zones go on.
                if let Some(own) = &live.own {
                    own.controls.set_samples(samples.clone());
                }
                live.samples = samples;
            }
        }
    }

    /// A copy of a plugin whose settings are not known yet gets those of the original.
    fn ask_for_first(&mut self, core: &Core, need: &NeedFirst) {
        let waiting = self.live.iter().filter(|live| live.waits_for_first());
        let waiting: BTreeMap<_, _> = waiting
            .map(|live| {
                let is_due = live.first_is_due || need.bounce || need.tracks.contains(&live.track);
                (live.slot, is_due)
            })
            .collect();
        if waiting.is_empty() {
            return;
        }
        let original = |slot| {
            let original = core.editor.unset_original(slot);
            original.filter(|slot| waiting.contains_key(slot))
        };
        let due = waiting.iter().filter(|(_, is_due)| **is_due);
        let due: BTreeSet<_> = due
            .map(|(slot, _)| original(*slot).unwrap_or(*slot))
            .collect();
        for live in &mut self.live {
            if waiting.contains_key(&live.slot) {
                live.first_is_due = due.contains(&live.slot);
            }
        }
    }

    /// Starts one plugin at most, because that takes a few milliseconds.
    fn start_next(&mut self, core: &Core, now: Instant) {
        let is_starting = |live: &&Live| match &live.phase {
            Phase::Starting(_, since) => now < *since + USUAL_START,
            _ => false,
        };
        if self.live.iter().filter(is_starting).count() >= STARTING {
            return;
        }
        let waits = |live: &Live| {
            matches!(live.phase, Phase::Waiting)
                && live.place.is_some()
                && live.device.plugin().is_some()
        };
        // What the user wants to play comes first.
        let is_selected = |live: &Live| Some(live.track) == core.mix.selected && waits(live);
        let next = self.live.iter().position(is_selected);
        if let Some(next) = next.or_else(|| self.live.iter().position(waits))
            && let live = &mut self.live[next]
        {
            let reply = core.plugins.load_routed(
                &live.device,
                config(core),
                false,
                live.side_chain,
                live.outputs,
            );
            live.phase = Phase::Starting(reply, now);
        }
    }

    /// Brings processors to where they belong.
    fn seat(&mut self, engine: &mut Engine, now: Instant) {
        self.leaving.retain_mut(|(seat, _)| {
            seat.leave_if_needed(None, engine, now);
            seat.place().is_some()
        });
        for live in &mut self.live {
            live.seat.leave_if_needed(live.wanted_place(), engine, now);
        }
        let leaving = self.leaving.iter().map(|(seat, _)| seat);
        let seats = leaving.chain(self.live.iter().map(|live| &live.seat));
        let mut taken: BTreeSet<_> = seats.filter_map(ProcessorConnection::place).collect();
        for live in &mut self.live {
            if let Some(place) = live.wanted_place()
                && let ProcessorConnection::Waiting(processor) = &mut live.seat
                && taken.insert(place)
            {
                if self.gone.remove(&place.track) {
                    for index in 0..MAX_SLOTS {
                        engine.set_processor(key_of(place.track), index, None);
                    }
                }
                if live.device.plugin().is_some() {
                    let counter = self.late_by_track.entry(place.track).or_default();
                    processor.count_late_blocks_in(Arc::clone(counter));
                }
                live.seat.take(place, engine);
            }
        }
    }

    /// Of Moss's own effects. The plan has the curves of those that move by
    /// themselves.
    fn turn_knobs(&mut self, core: &mut Core, looked: bool, now: Instant) {
        let places = self.live.iter().filter(|live| live.is_playing());
        let places = places.filter_map(|live| Some((live.slot, live.seat.place()?.index)));
        let places: SlotIndices = places.collect();
        let has_moved = places != self.places;
        self.places = places;
        core.mix.is_new |= has_moved;
        let is_due = looked || core.mix.is_new;
        for live in &mut self.live {
            let Some(own) = &mut live.own else {
                continue;
            };
            own.tick(now);
            if let Some(slot) = core.slot_heard(live.slot).filter(|_| is_due) {
                own.follow(core, slot, now);
            }
        }
    }

    fn bypass(&mut self, engine: &mut Engine) {
        for live in &mut self.live {
            let bypassed = is_passed_by(live, &self.playing);
            live.seat.bypass(bypassed, engine);
        }
    }

    /// What the windows of the plugins pass on.
    fn listen(&self, core: &mut Core) {
        for live in &self.live {
            if let Phase::Running(running) = &live.phase {
                core.changed.keys.extend(running.plugin.take_keys());
                core.changed.wants_to_quit |= running.plugin.take_quit_request();
            }
        }
    }

    /// Tells the window which slots to draw again.
    fn tell(&mut self, core: &mut Core) {
        let shown = self.live.iter().map(|live| (live.slot, live.state()));
        let shown: BTreeMap<_, _> = shown.collect();
        let is_new = |(slot, state): &(&SlotId, &SlotState)| self.shown.get(slot) != Some(state);
        let changed = shown.iter().filter(is_new).map(|(slot, _)| *slot);
        core.changed.slots.extend(changed);
        let gone = self.shown.keys().filter(|slot| !shown.contains_key(slot));
        core.changed.slots.extend(gone);
        self.shown = shown;
    }

    // ---- questions ----------------------------------------------------------

    pub fn state(&self, core: &Core, slot: SlotId) -> SlotState {
        if let Some(state) = self.shown.get(&slot) {
            return state.clone();
        }
        let status = match why_not_here(core, slot) {
            Some(WhyNot::SomebodyElses { owner, .. }) => SlotStatus::SomebodyElses(owner),
            Some(WhyNot::Searching { .. }) => SlotStatus::Searching,
            Some(WhyNot::NotInstalled { .. }) => SlotStatus::NotInstalled,
            Some(WhyNot::NeedsUpdate) => SlotStatus::NeedsUpdate,
            None if self.is_frozen(core, slot) => SlotStatus::Frozen,
            Some(WhyNot::Removed) | None => SlotStatus::Loading,
        };
        SlotState {
            status,
            ..SlotState::default()
        }
    }

    fn is_frozen(&self, core: &Core, slot: SlotId) -> bool {
        let slot = core.editor.project().slot(slot);
        slot.is_some_and(|slot| self.frozen.contains(&slot.track))
    }

    pub fn timings(&self) -> impl Iterator<Item = Timing> {
        let running = self.live.iter().filter_map(|live| live.running());
        running.map(|running| running.plugin.timing())
    }

    pub fn plugin_dropouts(&self, project: &Project) -> (u64, Option<TrackId>) {
        let (mut total, mut most, mut track) = (0, 0, None);
        for (&id, blocks) in &self.late_by_track {
            let blocks = blocks.load(Relaxed);
            total += blocks;
            if blocks > most && project.track(id).is_some() {
                most = blocks;
                track = Some(id);
            }
        }
        (total, track)
    }

    pub fn controls(&self, slot: SlotId) -> Option<&moss_effects::Controls> {
        let live = self.live.iter().find(|live| live.slot == slot)?;
        match &live.own.as_ref()?.controls {
            super::built_in_effects::Controls::Effect(c) => Some(c),
            _ => None,
        }
    }

    fn instrument(&self, slot: SlotId) -> Option<&moss_instruments::Controls> {
        let live = self.live.iter().find(|live| live.slot == slot)?;
        match &live.own.as_ref()?.controls {
            super::built_in_effects::Controls::Instrument(c) => Some(c),
            _ => None,
        }
    }

    pub fn instrument_shown(&self, slot: SlotId) -> Option<moss_instruments::wave::View> {
        self.instrument(slot)?.shown()
    }

    pub fn sampler_shown(&self, slot: SlotId) -> Option<moss_instruments::sampler::View> {
        self.instrument(slot)?.sampler_shown()
    }

    pub fn drums_shown(&self, slot: SlotId) -> Option<moss_instruments::drums::View> {
        self.instrument(slot)?.drums_shown()
    }

    pub fn is_in_hand(&self, slot: SlotId) -> bool {
        self.heard
            .get(&slot)
            .is_some_and(|(_, is_in_hand)| *is_in_hand)
    }

    pub fn place_of(&self, slot: SlotId) -> Option<usize> {
        self.places.get(&slot).copied()
    }

    pub fn plays_live(&self, track: TrackId) -> bool {
        self.playing.contains(&track)
    }

    /// See [`Material::has_note_effect`](crate::playback_plan::Material).
    pub fn has_note_effect(&self, track: TrackId) -> bool {
        // Only one that runs tells it.
        self.frozen.contains(&track)
            || self.live.iter().any(|live| {
                live.track == track
                    && !live.device.is_instrument()
                    && !live.bypassed
                    && live.running().is_some_and(|r| r.plugin.takes_notes())
            })
    }

    /// Settings that the project has and the store has not.
    pub fn missing(&self) -> impl Iterator<Item = FileHash> {
        self.live.iter().filter_map(Live::missing)
    }

    /// Whether settings of plugins on this track will soon be others.
    pub fn is_unsaved(&self, track: TrackId) -> bool {
        self.has_unsaved(track, PluginStateSaver::is_unsaved)
    }

    /// Let sharing render the saved settings when a plug-in keeps reporting unchanged ones.
    pub fn is_unsaved_for_sharing(&self, track: TrackId) -> bool {
        self.has_unsaved(track, PluginStateSaver::is_unsaved_for_sharing)
    }

    fn has_unsaved(&self, track: TrackId, is_unsaved: impl Fn(&PluginStateSaver) -> bool) -> bool {
        let mut live = self.live.iter().filter(|live| live.track == track);
        live.any(|live| {
            live.waits_for_first()
                || live.keeper().is_some_and(&is_unsaved)
                || live.running().is_some_and(|r| r.parameters.is_setting())
        })
    }

    /// Somebody is about to change this one, and undo has to find the way back.
    pub fn want_first(&mut self, slot: SlotId) {
        let mut live = self.live.iter_mut();
        if let Some(live) = live.find(|live| live.slot == slot && live.waits_for_first()) {
            live.first_is_due = true;
        }
    }

    /// Whether the project does not say yet how a plugin on this track sounds.
    pub fn waits_for_first(&self, track: TrackId) -> bool {
        let mut live = self.live.iter().filter(|live| live.track == track);
        live.any(Live::waits_for_first)
    }

    /// Whether a bounce can know the settings of all plugins.
    pub fn knows_all(&self) -> bool {
        self.is_saved() && !self.live.iter().any(Live::waits_for_first)
    }

    // ---- settings -------------------------------------------------------------

    pub fn look_in_open_editors(&mut self, core: &Core) {
        for live in &mut self.live {
            if live.request_is_current(&core.editor) {
                live.look_in_open_editor();
            }
        }
    }

    /// Closing can save settings before a normal tick has followed the latest edits.
    pub fn discard_superseded_saves(&mut self, core: &Core) {
        let now = Instant::now();
        for live in &mut self.live {
            if live.is_mine && !live.request_is_current(&core.editor) {
                live.discard_save(now);
            }
        }
    }

    /// Puts changed settings into the project without waiting for a rest. See
    /// [`is_saved`](Self::is_saved).
    pub fn hurry(&mut self) {
        let now = Instant::now();
        self.live.iter_mut().for_each(|live| live.hurry(now));
    }

    /// Like [`Self::hurry`], for the plugins of one track.
    pub fn hurry_on(&mut self, track: TrackId) {
        let now = Instant::now();
        let live = self.live.iter_mut().filter(|live| live.track == track);
        live.for_each(|live| live.hurry(now));
    }

    pub fn store_changed(&mut self) {
        self.live.iter_mut().for_each(Live::store_changed);
    }

    pub fn is_saved(&self) -> bool {
        let mut keepers = self.live.iter().filter_map(Live::keeper);
        // One that has not started yet has nothing to save.
        keepers.all(PluginStateSaver::is_settled)
            && !self.is_setting()
            && !self.live.iter().any(Live::owes_first)
    }

    pub fn is_setting(&self) -> bool {
        self.live
            .iter()
            .any(|l| l.running().is_some_and(|r| r.parameters.is_setting()))
    }

    /// What is missing until [`is_saved`](Self::is_saved): knobs that wait for their turn, knobs
    /// that the plug-ins are turning, and answers with settings. A smaller one is progress.
    pub fn unsaved(&self) -> [usize; 3] {
        let mut left = [0; 3];
        for live in &self.live {
            let knobs = live.running().map(|it| it.parameters.left());
            let [rest, setting] = knobs.unwrap_or_default();
            let is_due = live.owes_first();
            let steps = live.keeper().map(|it| it.steps_left(is_due));
            let more = [rest, setting, steps.unwrap_or_default()];
            left.iter_mut()
                .zip(more)
                .for_each(|(all, more)| *all += more);
        }
        left
    }

    /// Whether the disk is what [`is_saved`](Self::is_saved) waits for.
    pub fn is_writing(&self) -> bool {
        let mut keepers = self.live.iter().filter_map(Live::keeper);
        keepers.any(PluginStateSaver::is_writing)
    }

    /// Whether every plugin plays with the settings of the project, or never will.
    pub fn is_settled(&self) -> bool {
        self.knows_all() && self.live.iter().all(Live::is_settled)
    }

    /// Whether all plugins of this track play or have failed.
    pub fn has_started_on(&self, track: TrackId) -> bool {
        let mut live = self.live.iter().filter(|live| live.track == track);
        live.all(Live::is_settled)
    }

    /// Like [`Self::is_settled`], for the plugins of one track.
    pub fn is_settled_on(&self, track: TrackId) -> bool {
        let mut live = self.live.iter().filter(|live| live.track == track);
        live.all(|live| {
            live.is_settled()
                && !live.waits_for_first()
                && live.keeper().is_none_or(PluginStateSaver::is_settled)
                && !live.running().is_some_and(|r| r.parameters.is_setting())
        })
    }

    /// A plugin on this track that runs here with settings that the project does not have.
    pub fn unknown_on(&self, track: TrackId) -> Option<&str> {
        let mut live = self.live.iter().filter(|live| live.track == track);
        let unknown = live.find(|live| {
            let is_running = live.place.is_some() && !matches!(live.phase, Phase::Failed(_));
            let is_known = live.settings.is_some()
                && live.is_settled()
                && live
                    .keeper()
                    .is_none_or(|keeper| keeper.is_settled() && !keeper.has_failed());
            is_running && live.device.plugin().is_some() && !is_known
        });
        unknown.map(|live| live.device.name())
    }

    /// Report a new snapshot or a save failure. Some plug-ins signal a
    /// change even when the snapshot turns out to be identical.
    pub fn save(&mut self, core: &mut Core) -> bool {
        let now = Instant::now();
        let notices = core.changed.notices.len();
        let mut changed = false;
        for live in &mut self.live {
            if let Some(event) = live.keep(&core.store, now) {
                changed |= !matches!(&event, Event::SaveFailed { .. });
                carry_out(event, live, core);
            }
        }
        changed || core.changed.notices.len() > notices
    }

    /// See [`Sounds::unsaved_plugins`](crate::sounds::Sounds::unsaved_plugins).
    pub fn unsaved_plugins(&self) -> impl Iterator<Item = (SlotId, &str, &str)> {
        let unsaved = self.live.iter().filter(|live| live.owes_settings());
        unsaved.map(|live| (live.slot, live.device.name(), live.track_name.as_str()))
    }

    /// See [`Sounds::song_changed`](crate::sounds::Sounds::song_changed).
    pub fn song_changed(&mut self, project: &Project, moved: &BTreeSet<SlotId>) {
        for live in &mut self.live {
            live.song_changed(&curves_of(project, live.slot), moved.contains(&live.slot));
        }
    }

    // ---- requests of the user ---------------------------------------------------

    /// Also right after the plugin was added: the window then opens once it is
    /// loaded.
    pub fn open_window(&mut self, core: &Core, slot: SlotId) -> Result<(), SessionError> {
        check_is_mine(core, slot)?;
        if let Some(live) = self.live.iter().find(|live| live.slot == slot)
            && let SlotStatus::Crashed(why) = live.state().status
        {
            let name = live.device.name();
            return Err(SessionError::Say(format!(
                "“{name}” has no window now. {why}"
            )));
        }
        self.to_open.insert(slot);
        Ok(())
    }

    pub fn close_window(&mut self, slot: SlotId) {
        self.to_open.remove(&slot);
        if let Some(live) = self.live.iter_mut().find(|live| live.slot == slot) {
            live.close_window();
        }
    }

    /// After a crash or a failed start, or if it does not respond. One that works
    /// goes on.
    pub fn restart(&mut self, core: &Core, slot: SlotId) -> Result<(), SessionError> {
        check_runs_here(core, slot)?;
        let mut live = self.live.iter_mut();
        if let Some(live) = live.find(|live| live.slot == slot)
            && let SlotStatus::Crashed(_) = live.state().status
        {
            self.leaving.extend(live.stop(Phase::Waiting));
        }
        Ok(())
    }
}

/// The parameters of a plug-in that a song moves. A curve that is switched off moves nothing.
fn curves_of(project: &Project, slot: SlotId) -> BTreeSet<u32> {
    let parameter = |of| match of {
        Automated::Parameter(_, id) => Some(id),
        _ => None,
    };
    project
        .automated_knobs(slot)
        .filter(|of| project.heard_curve(*of).is_some())
        .filter_map(parameter)
        .collect()
}

/// Whether the sound goes past it: if the user wants that, and if the instrument
/// comes as files, which have the sound of this effect already.
fn is_passed_by(live: &Live, playing: &BTreeSet<TrackId>) -> bool {
    live.bypassed || (live.is_in_files && !playing.contains(&live.track))
}

fn requested_route(live: &Live, project: &Project) -> (bool, u16) {
    let Some(slot) = project.slot(live.slot) else {
        return (false, 0);
    };
    let outputs = if live.device.is_instrument() {
        project.output_mask(slot.track)
    } else {
        0
    };
    (slot.side_chain.is_some(), outputs)
}

fn route_changed(live: &Live, (connected, outputs): (bool, u16)) -> bool {
    match live.device.plugin().map(|plugin| &plugin.format) {
        Some(PluginFormat::Vst3) => connected != live.side_chain || outputs != live.outputs,
        Some(PluginFormat::Clap) => outputs != live.outputs,
        _ => false,
    }
}

fn notice_settings_error(live: &mut Live, core: &mut Core, mut notice: String, blocks_route: bool) {
    let route_waits =
        blocks_route && route_changed(live, requested_route(live, core.editor.project()));
    if !live
        .keeper_mut()
        .is_some_and(|keeper| keeper.report_failure(route_waits))
    {
        return;
    }
    if route_waits {
        notice.push(' ');
        notice.push_str(
            "The side chain or output change will take effect after Moss saves the plug-in settings.",
        );
    }
    core.notice(notice);
}

/// Does what a plugin has to say. Returns it if it has to close.
fn carry_out(event: Event, live: &mut Live, core: &mut Core) -> Option<Leaving> {
    match event {
        Event::Notice(text) => core.notice(text),
        Event::SaveFailed {
            notice,
            blocks_route,
        } => {
            if live.request_is_current(&core.editor) {
                notice_settings_error(live, core, notice, blocks_route);
            }
        }
        Event::Failed { why, notice, .. } => {
            if let Phase::Running(running) = &mut live.phase {
                // Keep the accepted moves. Unanswered requests die with this instance.
                running.parameters.hands.tick(core, live.slot, true);
            }
            core.notice(notice);
            return live.stop(Phase::Failed(why));
        }
        Event::First(settings) => {
            if !live.request_is_current(&core.editor) {
                return None;
            }
            match core.editor.set_first_state(live.slot, settings) {
                Ok(()) => {
                    // It may have been removed meanwhile.
                    let slot = core.editor.project().slot(live.slot);
                    if slot.is_some_and(|slot| slot.state == Some(settings)) {
                        live.saved(settings, &core.editor);
                        core.profile.plugin_saved(&core.editor, live.slot);
                    }
                }
                Err(error @ EditError::Disk(_)) => {
                    let notice = SessionError::from(error).to_string();
                    // The starting state alone does not hold a route back after a failure.
                    let knob_is_unsaved = live.running().is_some_and(|running| {
                        running
                            .keeper
                            .as_ref()
                            .is_some_and(|keeper| keeper.is_touched(&*running.plugin))
                    });
                    if knob_is_unsaved {
                        notice_settings_error(live, core, notice, true);
                    } else {
                        core.notice(notice);
                    }
                }
                Err(error) => core.notice(SessionError::from(error).to_string()),
            }
        }
        Event::Changed(settings, by) => {
            // Undo or a collaborator can change the slot before the next normal tick.
            if !live.request_is_current(&core.editor) {
                return None;
            }
            let save = |e: &mut moss_project_model::Editor| e.set_slot_state(live.slot, settings);
            let result = if by.is_some() {
                crate::session::job_edit(&mut core.editor, by.as_ref(), "Change Plug-in", save)
            } else {
                save(&mut core.editor)
            };
            match result {
                Ok(()) => {
                    live.saved(settings, &core.editor);
                    core.profile.plugin_saved(&core.editor, live.slot);
                }
                Err(error @ EditError::Disk(_)) => {
                    live.not_saved(Instant::now());
                    notice_settings_error(live, core, SessionError::from(error).to_string(), true);
                }
                // It was removed, or is not mine any more.
                Err(_) => {}
            }
        }
    }
    None
}

pub(in crate::sounds) fn config(core: &Core) -> AudioConfig {
    AudioConfig {
        sample_rate: SAMPLE_RATE,
        buffer_frames: core.engine.output().buffer_frames,
    }
}

/// Why the plugin of a slot does not run on this computer, or must not be changed here.
pub(in crate::sounds) enum WhyNot {
    SomebodyElses { owner: String, plugin: String },
    Searching { plugin: String },
    NotInstalled { plugin: String },
    NeedsUpdate,
    Removed,
}

pub(in crate::sounds) fn why_not_here(core: &Core, slot: SlotId) -> Option<WhyNot> {
    let project = core.editor.project();
    let Some(slot) = project.slot(slot) else {
        return Some(WhyNot::Removed);
    };
    if slot.device.needs_update() {
        return Some(WhyNot::NeedsUpdate);
    }
    let plugin = slot.device.plugin()?;
    let track = project.track(slot.track);
    if track.is_none_or(|track| track.kind.has_clips())
        && let Some(why) = why_not_mine(core, slot.id)
    {
        return Some(why);
    }
    if core.plugins.is_installed(&slot.device) {
        return None;
    }
    let plugin = plugin.name.clone();
    Some(match core.plugins.is_searching(&slot.device) {
        true => WhyNot::Searching { plugin },
        false => WhyNot::NotInstalled { plugin },
    })
}

pub(crate) fn still_looking_for(plugin: &str) -> String {
    format!("Moss is still looking for “{plugin}”. Try again in a moment.")
}

fn why_not_mine(core: &Core, slot: SlotId) -> Option<WhyNot> {
    let project = core.editor.project();
    let slot = project.slot(slot)?;
    if slot.device.needs_update() {
        return Some(WhyNot::NeedsUpdate);
    }
    let plugin = slot.device.plugin()?;
    let owner = slot.owner.filter(|owner| *owner != core.editor.me())?;
    let name = project.person(owner).map(|person| person.name.clone());
    Some(WhyNot::SomebodyElses {
        owner: name.unwrap_or_else(|| "somebody else".to_owned()),
        plugin: plugin.name.clone(),
    })
}

fn check_runs_here(core: &Core, slot: SlotId) -> Result<(), SessionError> {
    let track = core.editor.project().slot(slot).map(|slot| slot.track);
    core.editor.check_not_frozen(track)?;
    why_not_here(core, slot).map_or(Ok(()), |why| Err(why.into()))
}

/// Whether the user may turn its knobs here.
pub(in crate::sounds) fn check_is_mine(core: &Core, slot: SlotId) -> Result<(), SessionError> {
    why_not_mine(core, slot).map_or_else(|| check_runs_here(core, slot), |why| Err(why.into()))
}

impl From<WhyNot> for SessionError {
    fn from(why: WhyNot) -> Self {
        Self::Say(match why {
            WhyNot::NeedsUpdate => "This slot needs a newer Moss.".to_owned(),
            WhyNot::Removed => "This plug-in has been removed.".to_owned(),
            WhyNot::SomebodyElses { owner, plugin } => format!(
                "“{plugin}” belongs to {owner}, who sets it on their computer. Choose Take Over \
                 first if you have it."
            ),
            WhyNot::Searching { plugin } => still_looking_for(&plugin),
            WhyNot::NotInstalled { plugin } => {
                format!(
                    "“{plugin}” is not installed on this {computer}.",
                    computer = crate::computer!()
                )
            }
        })
    }
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
struct Stats {
    build: ([u8; 16], u64),
    crashes: Vec<String>,
    late: u64,
    blocks: u64,
    seconds: f64,
}

/// Of the build that plays now.
fn stats_of(
    stats: &RefCell<BTreeMap<moss_plugin_host::PluginId, Stats>>,
    id: moss_plugin_host::PluginId,
    build: ([u8; 16], u64),
) -> RefMut<'_, Stats> {
    RefMut::map(stats.borrow_mut(), |all| {
        let stats = all.entry(id).or_default();
        if stats.build != build {
            *stats = Stats {
                build,
                ..Default::default()
            };
        }
        stats
    })
}

/// Enters in the project which build plays, once. An ordinary installation has none.
fn enter_build(live: &mut Live, build: Option<[u8; 16]>, core: &mut Core) {
    if !live.is_mine {
        live.told_build = None;
        return;
    }
    let Some(slot) = core.editor.project().slot(live.slot) else {
        return;
    };
    if live.told_build == Some(build) || build.is_none() && live.running().is_none() {
        return;
    }
    live.told_build = Some(build);
    if slot.plugin_build != build
        && let Err(error @ EditError::Disk(_)) = core.editor.set_plugin_build(live.slot, build)
    {
        core.notice(SessionError::from(error).to_string());
    }
}

/// What a new build of a plug-in has to wait for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BuildWait {
    /// Nothing may change what somebody hears while they record.
    Recording,
    /// All of it has to come from one build.
    Bounce,
    /// A running copy has not handed over its settings. Names the plug-in and its track.
    Settings(String),
}

impl Slots {
    /// A copy that renders is not among the live ones.
    pub fn note_crash(&self, core: &Core, device: &moss_project_model::Device, why: String) {
        if let Some(build) = core.plugins.build(device)
            && let Some(id) = crate::sounds::SystemPlugins::id(device)
        {
            stats_of(&self.stats, id, build).crashes.push(why);
        }
    }

    /// Writes down the moves of knobs in copies that make room for another build.
    pub fn finish_rides(&mut self, core: &mut Core) {
        for live in &mut self.live {
            if live.build != core.plugins.build(&live.device)
                && let Phase::Running(running) = &mut live.phase
            {
                running.parameters.hands.tick(core, live.slot, true);
            }
        }
    }

    fn totals(
        &self,
        id: moss_plugin_host::PluginId,
        build: ([u8; 16], u64),
        path: Option<&std::path::Path>,
    ) -> Stats {
        let mut total = path
            .and_then(|path| std::fs::read(path).ok())
            .and_then(|data| postcard::from_bytes::<Stats>(&data).ok())
            .filter(|s| s.build == build)
            .unwrap_or_else(|| Stats {
                build,
                ..Default::default()
            });
        if let Some(now) = self.stats.borrow().get(&id).filter(|s| s.build == build) {
            total.crashes.extend_from_slice(&now.crashes);
            total.late += now.late;
            total.seconds += now.seconds;
            total.blocks += now.blocks;
        }
        total
    }

    pub fn save_stats(&self, core: &Core) {
        for (&id, s) in &*self.stats.borrow() {
            if let Some(path) = core.plugins.stats_path(id, s.build)
                && let Ok(bytes) = postcard::to_stdvec(&self.totals(id, s.build, Some(&path)))
            {
                let temp = path.with_extension("new");
                let _ = std::fs::write(&temp, bytes).and_then(|()| std::fs::rename(temp, path));
            }
        }
    }
}

impl crate::Session {
    pub fn plugin_stats(
        &self,
        id: moss_plugin_host::PluginId,
        build: ([u8; 16], u64),
    ) -> (Vec<String>, u64, f64) {
        let path = self.core.plugins.stats_path(id, build);
        let s = self.sounds.slots.totals(id, build, path.as_deref());
        (s.crashes, s.late, s.seconds / s.blocks.max(1) as f64)
    }

    /// Poll until all the running copies have saved their present settings. Returns how
    /// many there are. With `give_up`, those that do not respond or cannot save go on
    /// with their last saved settings.
    pub fn prepare_plugin_build(
        &mut self,
        ids: &[moss_plugin_host::PluginId],
        give_up: bool,
    ) -> Result<usize, BuildWait> {
        let wait = if self.core.transport.recording {
            Some(BuildWait::Recording)
        } else if !self.sounds.bouncing.is_empty() {
            Some(BuildWait::Bounce)
        } else {
            None
        };
        let now = Instant::now();
        let mut copies = 0;
        let mut late = None;
        for live in &mut self.sounds.slots.live {
            if !crate::sounds::SystemPlugins::id(&live.device).is_some_and(|id| ids.contains(&id)) {
                continue;
            }
            if wait.is_some() {
                // What it has saved can be old when that ends.
                live.saving_build = None;
                continue;
            }
            if live.running().is_none() {
                continue;
            }
            copies += 1;
            if live.is_mine && !live.is_saved_for_build(now, give_up) {
                late = Some(format!("“{}” on “{}”", live.device.name(), live.track_name));
            }
        }
        match wait.or(late.map(BuildWait::Settings)) {
            Some(wait) => Err(wait),
            None => Ok(copies),
        }
    }
}
