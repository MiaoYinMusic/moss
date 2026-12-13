//! One bridge per project. The window supplies its selected regions and
//! forwards events from both panels. The session owns track selection.

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use gpui::{App, Entity, Subscription, prelude::*, rgb};
use moss_model::{
    Author, Clip, ClipId, EditError, Editor, Loop, MIN_VOLUME_DB, NoteId, Slot, SlotId, SourceId,
    TICKS_PER_QUARTER, Track, TrackId, TrackKind, VersionId,
};
use moss_session::{Changed, Meters, RegionSound, Session, SessionError, SlotStatus};

use super::library::{self, Library};
use crate::channel_strip::{SlotData, SlotState, StripData, StripEvent, StripKind};
use crate::inspector::{Inspector, Quantize, RegionData, RegionEvent, RegionVersion};
use crate::mixer::{Levels, Mixer};
use crate::plugin_menu::PluginCatalog;
use crate::theme;

pub struct Mixing {
    pub mixer: Entity<Mixer>,
    pub inspector: Entity<Inspector>,
    _catalog: Subscription,
    strips: Vec<StripData>,
    selection: Vec<ClipId>,
    regions: Vec<RegionData>,
    levels: Vec<Levels>,
    muted_master: Option<f64>,
    opening: BTreeSet<SlotId>,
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
            muted_master: None,
            opening: BTreeSet::new(),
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
        let tracks =
            self.strips.is_empty() || project || changed.tracks || !changed.slots.is_empty();
        let regions = self.selection != selected
            || project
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
        if refresh && let Some(output) = self.strips.last() {
            let selected = self
                .strips
                .iter()
                .find(|s| s.selected)
                .map(|s| self.with_levels(s));
            let output = self.with_levels(output);
            self.inspector.update(cx, |i, cx| {
                i.set_data(self.regions.clone(), selected, output, None, cx)
            });
        }
        self.open_ready(|id| session.open_plugin_window(id))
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
            .tracks_in_order()
            .into_iter()
            .enumerate()
            .map(|(i, track)| strip(session, track, i))
            .collect();
        strips.push(output(session, self.muted_master));
        if strips == self.strips {
            return false;
        }
        let refresh = strips.last() != self.strips.last()
            || strips.iter().find(|s| s.selected) != self.strips.iter().find(|s| s.selected);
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
        self.mixer.update(cx, |m, cx| m.set_data(strips, cx));
        refresh
    }

    /// The processor may not even exist until the tick after insertion.
    fn open_ready(
        &mut self,
        mut open: impl FnMut(SlotId) -> Result<(), SessionError>,
    ) -> Result<(), String> {
        let mut result = Ok(());
        self.opening.retain(|id| {
            let Some(slot) = self
                .strips
                .iter()
                .flat_map(|s| &s.slots)
                .find(|s| s.id == id.raw())
            else {
                return false;
            };
            if slot.window_open || slot.locked_by.is_some() {
                return false;
            }
            match slot.state {
                SlotState::Loading => return true,
                SlotState::Ready | SlotState::Late => {
                    if let Err(error) = open(*id) {
                        result = Err(error.to_string());
                    }
                }
                _ => {}
            }
            false
        });
        result
    }

    /// Meter reads consume peaks. Reuse the returned master reading for the
    /// control bar and the slice from levels() for the track headers.
    pub fn frame(&mut self, session: &Session, cx: &mut App) -> Meters {
        let meters = session.take_meters();
        for (track, levels, peak) in &mut self.levels {
            *levels = track.map_or(meters.levels, |id| {
                session.take_track_levels(TrackId::from_raw(id))
            });
            *peak = peak.max(20. * levels[0].max(levels[1]).log10());
        }
        self.mixer
            .update(cx, |m, cx| m.set_levels(&self.levels, cx));
        self.inspector
            .update(cx, |i, cx| i.set_levels(&self.levels, cx));
        meters
    }

    pub fn levels(&self) -> &[Levels] {
        &self.levels
    }

    fn preview(
        &self,
        session: &Session,
        id: TrackId,
        db: Option<f32>,
        pan: Option<f32>,
        cx: &mut App,
    ) {
        if let Some(track) = session.project().track(id) {
            let db = db.unwrap_or_else(|| volume(track.volume_db));
            let pan = pan.unwrap_or(track.pan as f32);
            self.mixer
                .update(cx, |m, cx| m.preview(id.raw(), db, pan, cx));
            self.inspector
                .update(cx, |i, cx| i.preview(id.raw(), db, pan, cx));
        }
    }

    pub fn strip_event(
        &mut self,
        session: &mut Session,
        event: &StripEvent,
        cx: &mut App,
    ) -> Result<(), String> {
        use StripEvent::*;
        let track_id = TrackId::from_raw;
        let slot_id = SlotId::from_raw;
        match *event {
            Select(track) => session.select_track(track.map(track_id)),
            SetVolume {
                track: Some(track),
                db,
                finished,
            } => {
                let id = track_id(track);
                session.drag_fader(id, (!finished).then_some(f64::from(db)), None);
                if finished {
                    let result = session.edit(|e| e.set_volume(id, db.into()));
                    self.preview(session, id, None, None, cx);
                    result.map_err(sentence)?;
                } else {
                    self.preview(session, id, Some(db), None, cx);
                }
            }
            SetVolume {
                track: None, db, ..
            } => {
                // Muting the master must never undo the launch flag --mute.
                if let Some(saved) = &mut self.muted_master {
                    *saved = f64::from(db).max(MIN_VOLUME_DB);
                    session.set_master_volume(MIN_VOLUME_DB);
                } else {
                    session.set_master_volume(db.into());
                }
            }
            SetPan {
                track: Some(track),
                pan,
                finished,
            } => {
                let id = track_id(track);
                session.drag_fader(id, None, (!finished).then_some(f64::from(pan)));
                if finished {
                    let result = session.edit(|e| e.set_pan(id, pan.into()));
                    self.preview(session, id, None, None, cx);
                    result.map_err(sentence)?;
                } else {
                    self.preview(session, id, None, Some(pan), cx);
                }
            }
            SetPan { track: None, .. } => return Err("Choose a track to adjust its pan.".into()),
            SetMute {
                track: Some(track),
                muted,
            } => session
                .edit(|e| e.mute_tracks(&[track_id(track)], muted))
                .map_err(sentence)?,
            SetMute { track: None, muted } => {
                if muted {
                    self.muted_master.get_or_insert(session.master_volume());
                    session.set_master_volume(MIN_VOLUME_DB);
                } else if let Some(db) = self.muted_master.take() {
                    session.set_master_volume(db);
                }
            }
            SetSolo { track, soloed } => session.solo_tracks(&[track_id(track)], soloed),
            ClearSolo => session.solo_nothing(),
            SetArmed { track, armed } => {
                let id = track_id(track);
                if session
                    .project()
                    .track(id)
                    .is_none_or(|t| t.kind != TrackKind::Audio)
                {
                    return Err("Choose an audio track to record from the microphone.".into());
                }
                if armed || session.track_state(id).armed {
                    session.arm_track(armed.then_some(id));
                }
            }
            Record => session.record().map_err(sentence)?,
            Rename { track, ref name } => session
                .edit(|e| e.rename_track(track_id(track), name))
                .map_err(sentence)?,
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
                session
                    .edit(|e| e.set_follow_tempo(&clips, follow))
                    .map_err(sentence)?;
            }
            AddPlugin {
                track,
                ref choice,
                position,
            } => {
                library::choose(choice, cx, |plugin| {
                    let slot = session.insert_plugin(track_id(track), plugin, Some(position))?;
                    self.opening.insert(slot);
                    Ok(())
                })?;
            }
            ReplacePlugin { slot, ref choice } => {
                library::choose(choice, cx, |plugin| {
                    let slot = session.replace_plugin(slot_id(slot), plugin)?;
                    self.opening.insert(slot);
                    Ok(())
                })?;
            }
            RemovePlugin { slot } => session.remove_plugin(slot_id(slot)).map_err(sentence)?,
            BypassPlugin { slot, bypassed } => session
                .bypass_plugin(slot_id(slot), bypassed)
                .map_err(sentence)?,
            MovePlugin {
                slot,
                track,
                position,
            } => session
                .move_plugin(slot_id(slot), track_id(track), position)
                .map_err(sentence)?,
            OpenPlugin { slot } => {
                session
                    .open_plugin_window(slot_id(slot))
                    .map_err(sentence)?;
                self.opening.remove(&slot_id(slot));
            }
            RestartPlugin { slot } => session.restart_plugin(slot_id(slot)).map_err(sentence)?,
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

    pub fn region_event(
        &mut self,
        session: &mut Session,
        event: &RegionEvent,
    ) -> Result<(), String> {
        session.edit(|e| edit_regions(e, event)).map_err(sentence)
    }
}

fn sentence(e: impl Into<SessionError>) -> String {
    e.into().to_string()
}

fn volume(db: f64) -> f32 {
    if db <= MIN_VOLUME_DB {
        f32::NEG_INFINITY
    } else {
        db as f32
    }
}

fn output(session: &Session, muted: Option<f64>) -> StripData {
    StripData {
        track: None,
        name: "Stereo Out".into(),
        color: theme::text_dim(),
        kind: StripKind::Output,
        slots: vec![],
        volume_db: volume(muted.unwrap_or_else(|| session.master_volume())),
        pan: 0.,
        muted: muted.is_some(),
        soloed: false,
        silenced_by_solo: false,
        armed: None,
        levels: [0.; 2],
        peak_db: f32::NEG_INFINITY,
        selected: false,
    }
}

fn strip(session: &Session, track: &Track, index: usize) -> StripData {
    let state = session.track_state(track.id);
    let audio = track.kind == TrackKind::Audio;
    StripData {
        track: Some(track.id.raw()),
        name: track.name.clone(),
        color: track
            .colour
            .map_or_else(|| theme::track(index).wave, |c| rgb(c).into()),
        kind: if audio {
            StripKind::Audio
        } else {
            StripKind::Instrument
        },
        slots: session
            .project()
            .slots(track.id)
            .iter()
            .map(|slot| slot_data(session, slot))
            .collect(),
        volume_db: volume(track.volume_db),
        pan: track.pan as f32,
        muted: track.muted,
        soloed: state.soloed,
        silenced_by_solo: state.silenced_by_solo,
        armed: audio.then_some(state.armed),
        levels: [0.; 2],
        peak_db: f32::NEG_INFINITY,
        selected: state.selected,
    }
}

fn slot_data(session: &Session, slot: &Slot) -> SlotData {
    let state = session.slot_state(slot.id);
    let locked_by = session.editor().slot_locked_by(slot.id).map(|person| {
        session.editor().author_name(&Author {
            person,
            agent: None,
        })
    });
    let (state, window_open, locked_by) = match state.status {
        SlotStatus::SomebodyElses(name) => (SlotState::Ready, false, Some(name)),
        _ if locked_by.is_some() => (SlotState::Ready, false, locked_by),
        status => (slot_status(status), state.window_is_open, None),
    };
    SlotData {
        id: slot.id.raw(),
        name: slot.device.name().into(),
        instrument: slot.device.is_instrument(),
        bypassed: slot.bypassed,
        state,
        locked_by,
        window_open,
    }
}

fn slot_status(status: SlotStatus) -> SlotState {
    match status {
        SlotStatus::Loading => SlotState::Loading,
        SlotStatus::Ready | SlotStatus::SomebodyElses(_) => SlotState::Ready,
        SlotStatus::Late => SlotState::Late,
        SlotStatus::Crashed(reason) => SlotState::Crashed(reason),
        SlotStatus::NotInstalled => {
            SlotState::Missing("Install the plug-in and rescan it in Settings.".into())
        }
    }
}

fn region(session: &Session, clip: &Clip, single: bool) -> RegionData {
    let audio = clip.kind == TrackKind::Audio;
    let version = (!audio && single).then(|| {
        let mut choices: Vec<_> = session
            .project()
            .versions_of(clip.source)
            .enumerate()
            .map(|(n, v)| {
                (
                    v.id.raw(),
                    if v.name.is_empty() {
                        format!("Version {}", n + 1)
                    } else {
                        v.name.clone()
                    },
                )
            })
            .collect();
        choices.reverse();
        let status = match session.region_sound(clip.id) {
            _ if clip.pinned.is_some() => "Pinned",
            Some(RegionSound::UpToDate) => "Up to date",
            Some(RegionSound::Older) => "Older",
            Some(RegionSound::Pinned) => "Pinned",
            Some(RegionSound::Loading) => "Loading…",
            _ => "No Sound",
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
        quantize: (!audio).then_some(Quantize::Off),
        transpose: (!audio).then_some(0),
        velocity: (!audio).then_some(0),
        gain_db: Some(clip.gain_db as f32),
        colour: clip.colour,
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
        SetFade {
            regions,
            fade_in,
            ms,
        } => e.group("Change Fades", |e| {
            for id in ids(regions) {
                let clip = e.project().clip(id).ok_or(EditError::NoSuchClip(id))?;
                let (a, b) = if *fade_in {
                    (*ms, clip.fade_out_ms)
                } else {
                    (clip.fade_in_ms, *ms)
                };
                e.set_clip_fades(&[id], a, b)?;
            }
            Ok(())
        }),
        PinVersion { region, version } => {
            let id = ClipId::from_raw(*region);
            let version = version.map(VersionId::from_raw);
            let clip = e.project().clip(id).ok_or(EditError::NoSuchClip(id))?;
            if version.is_some_and(|v| {
                e.project()
                    .version(v)
                    .is_none_or(|v| v.source != clip.source)
            }) {
                return Err(EditError::Impossible("choose a version of this region"));
            }
            e.pin_version(id, version)
        }
        SetQuantize {
            quantize: Quantize::Off,
            ..
        } => Ok(()),
        SetQuantize { regions, quantize } => {
            edit_notes(e, regions, "Quantize Notes", |e, source, notes| {
                e.quantize_notes(source, notes, grid(*quantize), 1.)
            })
        }
        SetTranspose { regions, semitones } => {
            edit_notes(e, regions, "Transpose Notes", |e, source, notes| {
                e.move_notes(source, notes, 0, (*semitones).into())
            })
        }
        SetVelocity { regions, offset } => {
            edit_notes(e, regions, "Change Velocity", |e, source, notes| {
                e.change_velocity(source, notes, (*offset).into())
            })
        }
    }
}

fn edit_notes(
    e: &mut Editor,
    regions: &[u128],
    label: &str,
    change: impl Fn(&mut Editor, SourceId, &[NoteId]) -> Result<(), EditError>,
) -> Result<(), EditError> {
    // Aliases can overlap. Change each note once, and leave the other side
    // of a split untouched.
    let mut sources = BTreeMap::new();
    for id in ids(regions) {
        let clip = e.project().clip(id).ok_or(EditError::NoSuchClip(id))?;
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

fn grid(q: Quantize) -> i64 {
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
    use crate::bridge::support::{Rig, instrument};
    use crate::plugins_tab;
    use gpui::{
        Context, Modifiers, MouseButton, TestAppContext, VisualTestContext, Window, point, px, size,
    };
    use moss_model::{Device, FileHash, NewNote, NewRecording, NewVersion, UndoScope};
    use moss_session::{PluginHost, SystemPlugins};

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
                (Some(track.raw()), [0.; 2], f32::NEG_INFINITY)
            );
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
            .add_slot(track, Device::Vst3(instrument()), None, None)
            .unwrap();
        let clip = other
            .add_midi_clip(track, 0, TICKS_PER_QUARTER, "Verse")
            .unwrap();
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
                .unwrap_err();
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
                .unwrap_err();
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
                    start: 5300,
                    length: 960,
                    key: 60,
                    velocity: 100,
                }],
            )
        })
        .unwrap();
        let version = rig
            .edit(|e| {
                e.publish_version(NewVersion {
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
            .unwrap();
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
            assert!(p.mixing.opening.contains(&slot.id));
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
            // Part A is a stub in this worktree. Supply its Ready notification
            // and use the session test host to observe the editor opening.
            let config = moss_session::AudioConfig {
                sample_rate: moss_session::SAMPLE_RATE,
                buffer_frames: 128,
            };
            let mut reply = p
                .session
                .plugins
                .load(&SystemPlugins::describe(&info), config, false);
            let mut context = std::task::Context::from_waker(std::task::Waker::noop());
            let std::task::Poll::Ready(Ok((loaded, _))) = reply.as_mut().poll(&mut context) else {
                panic!("fake load must finish on the first poll");
            };
            let slot = p.session.project().instrument(track).unwrap().id;
            assert!(!loaded.is_editor_open());
            p.mixing.strips[0].slots[0].state = slot_status(SlotStatus::Ready);
            p.mixing
                .open_ready(|id| {
                    assert_eq!(id, slot);
                    drop(loaded.open_editor());
                    Ok(())
                })
                .unwrap();
            assert!(loaded.is_editor_open());
            p.mixing.open_ready(|_| panic!("opened twice")).unwrap();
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
            assert!(result.unwrap_err().contains("Settings"));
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
            .insert_plugin(keys, crate::bridge::support::effect(), None)
            .unwrap();
        let second = rig
            .insert_plugin(voice, crate::bridge::support::effect(), None)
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
                    track: None,
                    muted: true,
                },
                cx,
            );
            assert_eq!(p.session.master_volume(), MIN_VOLUME_DB);
            assert_eq!(p.mixing.strips.last().unwrap().volume_db, -6.);
            p.strip(
                &StripEvent::SetMute {
                    track: None,
                    muted: false,
                },
                cx,
            );
            assert_eq!(p.session.master_volume(), -6.);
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
