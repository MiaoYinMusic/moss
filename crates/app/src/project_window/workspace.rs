//! The open project, with what only its window knows: what is selected, and what
//! the views look up in every frame.

use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use gpui::{App, Context, EventEmitter, Hsla, SharedString, rgb};
use moss_media_files::Peaks;
use moss_project_model::{
    Bpm, ChangeId, Clip, ClipId, EditError, Editor, FileHash, InputChannels, PersonId, Placed,
    PointId, Project, Slot, SlotId, SourceId, Ticks, TimeSignature, TrackId, TrackKind, UndoScope,
};
use moss_project_session::{
    Changed, FileState, FinishedRecording, Notice, Offer, RecordingPreview, RegionSound, Session,
    SessionError,
};

use crate::macos::{self, MicrophoneAccess};
use crate::presenters::people::{call_problem, labels_in};
use crate::project_window::notifications::Notices;
use crate::widgets::theme;

#[derive(Clone, Default, PartialEq, Eq)]
pub struct Selection {
    pub track: Option<TrackId>,
    pub regions: Vec<ClipId>,
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct TrackState {
    pub soloed: bool,
    pub armed: bool,
}

/// What new tracks get on this computer only.
pub struct RecordingSetup {
    /// Of the first track. The next ones follow it.
    pub input: InputChannels,
    /// So many tracks get an input of their own. The others follow the one in Settings.
    pub with_input: usize,
    /// Of the input device.
    pub channels: u16,
    /// So many of the first tracks let their input through.
    pub monitored: usize,
    /// So many are ready to record.
    pub armed: usize,
}

/// Something in the project is different.
pub struct ProjectChanged;

impl EventEmitter<ProjectChanged> for Workspace {}

/// These regions have just got new takes.
pub struct Recorded(pub Vec<ClipId>);

impl EventEmitter<Recorded> for Workspace {}

/// The length of the cycle range before anybody has changed it.
const CYCLE_BARS: i64 = 4;

/// A block in a closed stack: regions without a gap between them.
#[derive(Clone)]
pub(crate) struct Overview {
    pub start: Ticks,
    pub end: Ticks,
    pub clips: Vec<ClipId>,
    pub is_selected: bool,
}

/// What one sees of a closed stack.
pub(crate) struct Overviews {
    /// The tracks in the stack that have regions.
    pub children: Vec<TrackId>,
    pub blocks: Vec<Overview>,
}

pub struct Workspace {
    /// `None` only after [`close`](Self::close), when the window goes as well.
    session: Option<Session>,
    pub(crate) agents: crate::agents::Agents,
    selection: Selection,
    selected: HashSet<ClipId>,
    /// The first click of a double click has already collapsed the selection.
    before_name_click: Option<(TrackId, Vec<TrackId>)>,
    pub notices: Notices,
    pub(crate) saving_as: bool,
    pub(crate) templates_writing: usize,
    /// My step that undo has just refused, and the alternative.
    blocked_undo: Option<(ChangeId, ChangeId)>,
    /// Of closed stacks. Filled when somebody asks. `refresh`, `select` and `with_session`
    /// forget them.
    overviews: RefCell<HashMap<TrackId, Rc<Overviews>>>,
    locked: HashMap<SourceId, PersonId>,
    aliases: HashSet<ClipId>,
    people: HashMap<PersonId, Hsla>,
    /// How regions sound. Filled while they are painted, because an answer reads
    /// all notes of a region.
    sounds: RefCell<HashMap<ClipId, Option<RegionSound>>>,
    // The preview can start on a bar line or wrap around the cycle.
    before_recording: Ticks,
    /// The audio track that the key R has armed, not the user. It is armed for as
    /// long as it is selected.
    armed_by_key: Option<TrackId>,
    /// The recordings of the demo are not on any disk.
    demo_peaks: HashMap<FileHash, Arc<Peaks>>,
    /// For pictures and tests without a microphone.
    #[cfg(any(test, feature = "capture"))]
    pub example_recording: Option<RecordingPreview>,
    /// The state of a file, and whether somebody else may have it.
    #[cfg(any(test, feature = "capture"))]
    pub example_files: HashMap<FileHash, (FileState, bool)>,
}

/// A region that does not sound as it looks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SoundMark {
    /// Nothing is heard until its file is here.
    Waiting,
    /// Nothing is heard, for this reason. Its file may be here.
    Unsupported(&'static str),
    /// A file needed by this region must be restored.
    Damaged,
    /// The sound from before the last changes plays.
    Older,
    /// Effects of somebody else are not in it yet.
    WithoutEffects,
}

impl SoundMark {
    /// Where Moss reads no audio files, no waiting helps.
    const SILENT: Self = match moss_media_files::CANNOT_READ {
        Some(reason) => Self::Unsupported(reason),
        None => Self::Waiting,
    };

    /// In front of the name of the region.
    pub fn label(self) -> &'static str {
        match self {
            Self::Waiting => t!("Waiting for sound · "),
            Self::Unsupported(_) => t!("Can't be read yet · "),
            Self::Damaged => t!("Damaged sound · "),
            Self::Older => t!("Older sound · "),
            Self::WithoutEffects => t!("Without effects · "),
        }
    }
}

/// Commands shared with the LCD and the global tracks.
#[derive(Clone, Debug)]
pub enum Command {
    /// Where the tempo changes, or `None` for the start of the song.
    SetTempo {
        point: Option<PointId>,
        bpm: Bpm,
    },
    SetSignature {
        start: Ticks,
        signature: Option<TimeSignature>,
    },
    MoveSignature {
        from: Ticks,
        to: Ticks,
    },
}

impl Workspace {
    pub fn new(mut session: Session) -> Self {
        // Off, but there to be switched on.
        if session.transport().cycle.is_none() {
            let end = session.project().bars().get(CYCLE_BARS).start;
            session.set_cycle(Some((0, end)), false);
        }
        let mut this = Self {
            session: Some(session),
            agents: Default::default(),
            selection: Selection::default(),
            selected: HashSet::new(),
            before_name_click: None,
            notices: Notices::default(),
            saving_as: false,
            templates_writing: 0,
            blocked_undo: None,
            overviews: RefCell::default(),
            locked: HashMap::new(),
            aliases: HashSet::new(),
            people: HashMap::new(),
            sounds: RefCell::default(),
            before_recording: 0,
            armed_by_key: None,
            demo_peaks: HashMap::new(),
            #[cfg(any(test, feature = "capture"))]
            example_recording: None,
            #[cfg(any(test, feature = "capture"))]
            example_files: HashMap::new(),
        };
        this.refresh();
        this
    }

    pub fn demo(session: Session) -> Self {
        let mut this = Self::new(session);
        let project = this.session().project();
        let recordings = project
            .clips()
            .filter_map(|clip| Some((project.recording(clip.source)?.file, clip.length)));
        let mut peaks = HashMap::new();
        for (file, length) in recordings {
            peaks
                .entry(file)
                .or_insert_with(|| Arc::new(crate::timeline::waveform::synthetic(file, length)));
        }
        this.demo_peaks = peaks;
        this
    }

    pub fn session(&self) -> &Session {
        self.session
            .as_ref()
            .expect("the window goes when its project is closed")
    }

    /// For what is no edit, such as the transport. Edits go through
    /// [`change`](Self::change).
    pub fn session_mut(&mut self) -> &mut Session {
        self.session
            .as_mut()
            .expect("the window goes when its project is closed")
    }

    pub(crate) fn agent_access(&mut self, id: u64, allow: bool) {
        if let Some(s) = self.session.as_mut() {
            self.agents.access(s, id, allow);
        }
    }

    pub fn is_closed(&self) -> bool {
        self.session.is_none()
    }

    /// Ends a recording and keeps it, and closes the plugins. Can take a second.
    /// Nothing else may be asked afterwards. See [`Session::close`].
    pub fn close(&mut self) -> Result<Option<String>, SessionError> {
        if let Some(s) = self.session.as_mut() {
            self.agents.stop(s);
        }
        self.session.take().map_or(Ok(None), Session::close)
    }

    /// Carries on with everything that takes time, about 100 times a second.
    pub fn tick(&mut self, cx: &mut Context<Self>) -> Changed {
        if let Some(session) = self.session.as_mut() {
            self.agents.tick(session, &self.selection, cx);
        }
        let changed = self.session_mut().tick();
        if let Some(session) = self.session.as_mut() {
            self.agents.collect(session);
        }
        for (agent, name, lost) in self.agents.take_saved_templates() {
            let told = n!(
                "{agent} saved the template “{name}”.",
                agent = agent,
                name = name
            );
            self.notices
                .tell(crate::application::with_lost_settings(told, &lost));
            crate::application::look_for_templates(cx);
            cx.notify();
        }
        // Refresh drops the old regions and falls back to the first track after a replacement.
        if changed.jobs {
            // The session reports normalization limits and failures as notices.
            drop(self.session_mut().take_levels());
            for (_, result) in self.session_mut().take_finished() {
                let Ok(result) = result else {
                    continue;
                };
                if !result.joined_from.is_empty() {
                    if self
                        .selection
                        .regions
                        .iter()
                        .any(|id| result.joined_from.contains_key(id))
                    {
                        let regions = self
                            .selection
                            .regions
                            .iter()
                            .map(|id| *result.joined_from.get(id).unwrap_or(id))
                            .collect();
                        self.select(self.selection.track, regions, cx);
                    }
                    continue;
                }
                let Some(selected) = self.selection.track else {
                    continue;
                };
                if self.project().track(selected).is_none()
                    && let Some(&track) = result.tracks.first()
                {
                    self.select(Some(track), result.regions, cx);
                } else if !self.selection.regions.is_empty()
                    && self
                        .selected_regions()
                        .all(|c| result.regions.contains(&c.id))
                    && (result.tracks.iter())
                        .any(|&t| [t, self.session().visible_parent(t, false)].contains(&selected))
                {
                    self.select(Some(selected), result.regions, cx);
                }
            }
        }
        let project = &changed.project;
        if !project.is_empty() {
            self.refresh();
            cx.emit(ProjectChanged);
        } else if !changed.files.is_empty() || !changed.slots.is_empty() {
            self.sounds.get_mut().clear();
        }
        self.select_recorded(&changed.recorded, cx);
        if changed.tracks {
            // The mixer selects tracks too.
            self.selection.track = self.session().selected_track();
        }
        for notice in &changed.notices {
            self.notify(notice.clone(), false);
        }
        let shows = !project.is_empty()
            || !changed.files.is_empty()
            || !changed.slots.is_empty()
            || !changed.notices.is_empty()
            || changed.tracks
            || changed.recording
            || changed.transport;
        if self.notices.expire() || shows {
            cx.notify();
        }
        changed
    }

    /// As in Logic, a take is selected when it is done, so that it can be quantized
    /// or opened at once.
    fn select_recorded(&mut self, recorded: &FinishedRecording, cx: &mut Context<Self>) {
        let project = self.project();
        let clips = (recorded.regions.iter()).filter_map(|id| project.clip(*id));
        let clips: Vec<_> = clips.collect();
        let Some(first) = clips.first() else {
            return;
        };
        let with_takes = clips.iter().filter(|clip| clip.chosen.is_some());
        let with_takes = with_takes.map(|clip| clip.id).collect();
        // Whoever has an instrument selected goes on playing it, also if only the voice was
        // recorded this time.
        let shown = |id| self.session().visible_parent(id, false);
        let took_part = |id: &TrackId| recorded.tracks.iter().any(|t| t == id || shown(*t) == *id);
        let selected = self.selection.track.filter(took_part);
        let track = selected.unwrap_or_else(|| shown(first.track));
        cx.emit(Recorded(with_takes));
        self.select(Some(track), recorded.regions.clone(), cx);
    }

    pub fn project(&self) -> &Project {
        self.session().project()
    }

    pub fn me(&self) -> PersonId {
        self.session().editor().me()
    }

    pub fn selection(&self) -> &Selection {
        &self.selection
    }

    pub fn is_selected(&self, id: ClipId) -> bool {
        self.selected.contains(&id)
    }

    pub fn select(
        &mut self,
        track: Option<TrackId>,
        mut regions: Vec<ClipId>,
        cx: &mut Context<Self>,
    ) {
        let project = self.session().project();
        let track = track.filter(|id| project.track(*id).is_some());
        let mut selected = HashSet::new();
        regions.retain(|id| project.clip(*id).is_some() && selected.insert(*id));
        self.selected = selected;
        self.overviews.get_mut().clear();
        let was_armed = self.armed_by_key.filter(|id| track != Some(*id));
        if let Some(id) = was_armed
            && !self.session().transport().recording
        {
            self.armed_by_key = None;
            self.session_mut().arm_track(id, false);
        }
        // This also makes it the track that is played live.
        self.session_mut().select_track(track);
        let next = Selection { track, regions };
        if self.selection != next {
            self.selection = next;
            cx.notify();
        }
    }

    pub fn select_track(&mut self, id: TrackId, cx: &mut Context<Self>) {
        self.select_tracks(id, &[id], false, cx);
    }

    pub fn select_tracks(
        &mut self,
        focus: TrackId,
        ids: &[TrackId],
        keep_regions: bool,
        cx: &mut Context<Self>,
    ) {
        let regions = if keep_regions {
            self.selection.regions.clone()
        } else {
            let clips = ids
                .iter()
                .flat_map(|&id| self.project().clips_on(id))
                .map(|c| c.id);
            self.with_partners(clips)
        };
        self.session_mut().select_tracks(Some(focus), ids);
        self.select(self.session().selected_track(), regions, cx);
        // Membership alone may have changed on tracks without regions.
        cx.notify();
    }

    /// Header and strip names differ only in the order of the rows.
    pub fn pick_track(
        &mut self,
        id: TrackId,
        m: gpui::Modifiers,
        mixer: bool,
        cx: &mut Context<Self>,
    ) {
        let focus = self.session().selected_track().unwrap_or(id);
        // The other view can have this stack open when ours is closed.
        let anchor = self.session().visible_parent(focus, mixer);
        let order = self.session().visible_tracks(mixer);
        let index = |id| order.iter().position(|t| t.id == id);
        if m.shift
            && let (Some(a), Some(b)) = (index(anchor), index(id))
        {
            let range: Vec<_> = order[a.min(b)..=a.max(b)].iter().map(|t| t.id).collect();
            self.select_tracks(anchor, &range, m.alt, cx);
        } else if m.secondary(cx) {
            let mut ids = self.session().selected_tracks();
            if ids.contains(&id) {
                if ids.len() == 1 {
                    return;
                }
                ids.retain(|&t| t != id);
            } else {
                ids.push(id);
            }
            let next = if ids.contains(&focus) {
                focus
            } else {
                let start = index(id).map_or(0, |i| i + 1);
                order[start..]
                    .iter()
                    .chain(&order[..start])
                    .find(|t| ids.contains(&t.id))
                    .map_or(ids[0], |t| t.id)
            };
            ids.sort_by_key(|&t| index(t).unwrap_or(usize::MAX));
            self.select_tracks(next, &ids, m.alt, cx);
        } else {
            self.select_tracks(id, &[id], m.alt, cx);
        }
    }

    pub fn name_click(&mut self, id: TrackId, double: bool, cx: &mut Context<Self>) {
        if !double {
            let ids = self.session().selected_strips(id);
            self.before_name_click = (ids.len() > 1).then_some((id, ids));
        } else if let Some((first, mut ids)) = self.before_name_click.take()
            && id == first
        {
            ids.retain(|&id| self.project().track(id).is_some());
            self.select_tracks(id, &ids, false, cx);
        }
    }

    pub fn select_for_menu(&mut self, id: TrackId, cx: &mut Context<Self>) {
        if !self.session().strip_selected(id) {
            self.select_track(id, cx);
        } else if self.session().selected_track() != Some(id) {
            // Menu switches follow the state of the row under the pointer.
            let ids = self.session().selected_tracks();
            self.select_tracks(id, &ids, true, cx);
        }
    }

    /// Regions that somebody picks, with those that other tracks of their groups
    /// have at the same time. Only for what is new in a selection: the partner can
    /// also be in another group, which nobody has clicked.
    pub fn with_partners(&self, ids: impl IntoIterator<Item = ClipId>) -> Vec<ClipId> {
        let mut seen = HashSet::new();
        let ids = ids.into_iter();
        let all = ids.flat_map(|id| self.session().grouped_regions(id));
        all.filter(|id| seen.insert(*id)).collect()
    }

    /// Adds a region and its partners to the selection, or takes them out.
    pub fn toggled(&self, id: ClipId) -> Vec<ClipId> {
        let partners = self.with_partners([id]);
        let mut regions = self.selection.regions.clone();
        if self.is_selected(id) {
            regions.retain(|id| !partners.contains(id));
        } else {
            regions.extend(partners);
        }
        regions
    }

    /// Explicit regions take priority over a whole stack, including an overview block.
    pub fn midi_selection(&self) -> impl Iterator<Item = ClipId> + '_ {
        let project = self.project();
        let mains = self
            .selection
            .regions
            .is_empty()
            .then(|| self.session().selected_tracks());
        self.selected_regions()
            .chain(
                mains
                    .into_iter()
                    .flatten()
                    .filter(|&id| project.stack_kind(id).is_some())
                    .flat_map(|id| project.descendants(id))
                    .flat_map(|id| project.clips_on(id)),
            )
            .filter(|c| c.kind == TrackKind::Instrument)
            .map(|c| c.id)
    }

    pub fn selected_regions(&self) -> impl Iterator<Item = &Clip> {
        self.selection
            .regions
            .iter()
            .filter_map(|id| self.project().clip(*id))
    }

    pub fn peaks(&self, file: FileHash) -> Option<Arc<Peaks>> {
        let demo = || self.demo_peaks.get(&file).cloned();
        self.session().peaks(file).or_else(demo)
    }

    pub fn all_peaks(&self) -> HashMap<FileHash, Arc<Peaks>> {
        let demo = self.demo_peaks.iter();
        let demo = demo.map(|(file, peaks)| (*file, peaks.clone()));
        demo.chain(self.session().all_peaks()).collect()
    }

    /// The recordings of the demo are never missing.
    pub fn file_state(&self, file: FileHash) -> FileState {
        #[cfg(any(test, feature = "capture"))]
        if let Some(&(state, _)) = self.example_files.get(&file) {
            return state;
        }
        match self.demo_peaks.contains_key(&file) {
            true => FileState::Ready,
            false => self.session().file_state(file),
        }
    }

    pub fn is_with_others(&self, file: FileHash) -> bool {
        #[cfg(any(test, feature = "capture"))]
        if let Some(&(_, with_others)) = self.example_files.get(&file) {
            return with_others;
        }
        self.session().is_with_others(file)
    }

    /// The audible position, in ticks.
    pub fn playhead(&self) -> f64 {
        self.session().playhead()
    }

    /// For the transport and other things that are no edits.
    pub fn with_session<R>(
        &mut self,
        cx: &mut Context<Self>,
        run: impl FnOnce(&mut Session) -> R,
    ) -> R {
        // The end of a recording adds regions, and the window can be drawn before the next tick.
        self.overviews.get_mut().clear();
        cx.notify();
        run(self.session_mut())
    }

    /// One for each track that records.
    pub fn recording(&self) -> &[RecordingPreview] {
        #[cfg(any(test, feature = "capture"))]
        if let Some(example) = &self.example_recording {
            return std::slice::from_ref(example);
        }
        self.session().recording()
    }

    /// The same connected intervals are painted and hit-tested, even
    /// when the first or last region is off screen.
    pub(crate) fn overview(&self, main: TrackId) -> Rc<Overviews> {
        self.overviews
            .borrow_mut()
            .entry(main)
            .or_insert_with(|| Rc::new(self.find_overview(main)))
            .clone()
    }

    fn find_overview(&self, main: TrackId) -> Overviews {
        let project = self.project();
        let children: Vec<_> = project
            .descendants(main)
            .filter(|&id| !project.placed_on(id).is_empty())
            .collect();
        let mut clips: Vec<_> = children
            .iter()
            .flat_map(|&id| project.placed_on(id))
            .collect();
        clips.sort_unstable_by_key(|c| (c.start, c.id));
        let mut blocks: Vec<Overview> = Vec::new();
        for clip in clips {
            if let Some(last) = blocks.last_mut()
                && last.end >= clip.start
            {
                last.end = last.end.max(clip.end);
                last.clips.push(clip.id);
                last.is_selected |= self.is_selected(clip.id);
            } else {
                blocks.push(Overview {
                    start: clip.start,
                    end: clip.end,
                    clips: vec![clip.id],
                    is_selected: self.is_selected(clip.id),
                });
            }
        }
        Overviews { children, blocks }
    }

    pub fn stack_target(&self) -> Option<TrackId> {
        let id = self.selection.track?;
        self.project()
            .stack_kind(id)
            .map(|_| id)
            .or(self.project().track(id)?.stack)
    }

    pub fn toggle_stack(&mut self, id: TrackId, mixer: bool, all: bool, cx: &mut Context<Self>) {
        self.session_mut().toggle_stack(id, mixer, all);
        self.selection.track = self.session().selected_track();
        let selected: Vec<_> = self
            .selected_regions()
            .filter(|c| self.session().visible_parent(c.track, mixer) == c.track)
            .map(|c| c.id)
            .collect();
        self.select(self.selection.track, selected, cx);
        cx.notify();
    }

    pub fn track_state(&self, track: TrackId) -> TrackState {
        let state = self.session().track_state(track);
        TrackState {
            soloed: state.soloed,
            armed: state.armed,
        }
    }

    fn has_armed_track(&self) -> bool {
        let tracks = self.project().strips_in_order();
        (tracks.iter()).any(|track| self.session().track_state(track.id).armed)
    }

    /// The record button and the key R.
    pub fn record(&mut self, cx: &mut Context<Self>) {
        if self.session().transport().recording {
            // Whatever is selected by now. This needs no microphone.
            self.change(cx, Session::record);
            return;
        }
        self.session_mut().end_audition();
        self.before_recording = self.playhead() as Ticks;
        let selected = (self.selection.track).and_then(|id| self.project().track(id));
        if !self.has_armed_track()
            && selected.is_some_and(|track| {
                !track.kind.has_clips()
                    && self.project().stack_kind(track.id)
                        != Some(moss_project_model::StackKind::Summing)
            })
        {
            self.complain(
                n!("Select an audio or software instrument track to record.").0,
                cx,
            );
            return;
        }
        // As in Logic, an audio track need not be armed if it is selected.
        let selected = selected.filter(|track| track.kind == TrackKind::Audio);
        let selected = selected.map(|track| track.id);
        let Some(selected) = selected.filter(|_| !self.has_armed_track()) else {
            self.change(cx, Session::record);
            return;
        };
        self.with_microphone(cx, self.when_allowed_to_record(selected));
    }

    fn when_allowed_to_record(
        &self,
        track: TrackId,
    ) -> impl FnOnce(&mut Self, &mut Context<Self>) + use<> {
        move |this, cx| {
            // One can click again while macOS asks, and Record is a switch. Without the track, it
            // would record whatever is selected by now.
            if this.session().transport().recording || this.project().track(track).is_none() {
                return;
            }
            this.session_mut().arm_track(track, true);
            this.armed_by_key = Some(track);
            this.change(cx, Session::record);
        }
    }

    pub fn discard_recording(&mut self, cx: &mut Context<Self>) {
        // Once stopped, the last file may still be finishing. Keep it.
        if self.session().transport().recording {
            let at = self.before_recording;
            self.with_session(cx, |session| {
                session.cancel_recording();
                session.seek(at);
            });
        }
    }

    /// Opening the input is not enough: macOS then records silence until the user
    /// has answered its question, and that is the first take.
    fn with_microphone(
        &mut self,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, &mut Context<Self>) + 'static,
    ) {
        if self.session().has_offline_input() {
            return then(self, cx);
        }
        if macos::microphone() == MicrophoneAccess::Denied {
            return self.complain(macos::MICROPHONE_DENIED, cx);
        }
        if !macos::must_ask_for_microphone() {
            return then(self, cx);
        }
        let answer = macos::ask_for_microphone(cx);
        cx.spawn(async move |this, cx| {
            let access = answer.await;
            let _ = this.update(cx, |this, cx| match access {
                _ if this.is_closed() => {}
                MicrophoneAccess::Granted => then(this, cx),
                _ => this.complain(macos::MICROPHONE_DENIED, cx),
            });
        })
        .detach();
    }

    /// Whether the others in the project hear this person. Only a click or a key press may
    /// lead here.
    pub fn toggle_call_microphone(&mut self, cx: &mut Context<Self>) {
        if self.session().call().microphone {
            let _ = self.with_session(cx, |session| session.set_microphone(false));
            return;
        }
        // Before macOS asks for something that would be of no use.
        if let Some(problem) = call_problem(self.session()) {
            return self.complain(problem, cx);
        }
        self.with_microphone(cx, self.when_allowed_to_talk());
    }

    fn when_allowed_to_talk(&self) -> impl FnOnce(&mut Self, &mut Context<Self>) + use<> {
        let invite = self.session().sharing().invite.clone();
        let heard = self.session().preferences().hears_call;
        move |this, cx| {
            // The person might have left the call or changed projects while macOS asked.
            let Some(session) = &this.session else { return };
            if session.sharing().invite != invite
                || session.preferences().hears_call != heard
                || call_problem(session).is_some()
            {
                return;
            }
            let result = this.with_session(cx, |session| session.set_microphone(true));
            if let Err(error) = result {
                this.complain(error, cx);
            }
        }
    }

    pub fn toggle_monitor(&mut self, track: TrackId, cx: &mut Context<Self>) {
        let tracks = self
            .session()
            .audio_tracks(&self.session().selected_strips(track));
        let Some(lead) = tracks.iter().find(|&&t| t == track).or(tracks.first()) else {
            return self.complain(n!("Select an audio track to monitor its input.").0, cx);
        };
        let on = !self.session().track_state(*lead).monitoring;
        let toggle = move |this: &mut Self, cx: &mut Context<Self>| {
            if let Err(error) = this.with_session(cx, |s| s.monitor_tracks(&tracks, on)) {
                this.complain(error, cx);
            }
        };
        if on {
            self.with_microphone(cx, toggle);
        } else {
            toggle(self, cx);
        }
    }

    pub fn toggle_solo(&mut self, track: TrackId, clear_all: bool, cx: &mut Context<Self>) {
        if self.project().track(track).is_none() {
            return;
        }
        let on = !self.track_state(track).soloed;
        match clear_all {
            true => self.session_mut().solo_nothing(),
            false => self.session_mut().solo_tracks(&[track], on),
        }
        cx.notify();
    }

    /// Without an armed instrument, the selected instrument records.
    pub fn toggle_arm(&mut self, track: TrackId, exclusive: bool, cx: &mut Context<Self>) {
        let mut tracks = if exclusive {
            vec![track]
        } else {
            self.session().selected_strips(track)
        };
        tracks = self.project().with_subtracks(&tracks);
        tracks.retain(|&id| {
            self.project().track(id).is_some_and(|t| t.kind.has_clips()) && !self.is_foreign(id)
        });
        let Some(&lead) = tracks.iter().find(|&&t| t == track).or(tracks.first()) else {
            return self.complain(
                n!("Choose an audio track or an instrument of your own to record, or use Take Over.").0,
                cx,
            );
        };
        let on = !self
            .session()
            .track_state(if self.project().stack_kind(track).is_some() {
                track
            } else {
                lead
            })
            .armed;
        let audio = !self.session().audio_tracks(&tracks).is_empty();
        let lead = if self.project().stack_kind(track).is_some() {
            track
        } else {
            lead
        };
        let arm = move |this: &mut Self, cx: &mut Context<Self>| {
            if let Err(error) = this
                .session_mut()
                .arm_for_recording(&tracks, lead, on, exclusive)
            {
                return this.complain(error, cx);
            }
            // Now it is the choice of the user, also to record both together.
            this.armed_by_key = this
                .armed_by_key
                .filter(|id| !on && *id != track && !exclusive);
            cx.notify();
        };
        match on && audio {
            true => self.with_microphone(cx, arm),
            false => arm(self, cx),
        }
    }

    /// The new tracks stay if something of this fails.
    pub fn set_up_tracks(
        &mut self,
        tracks: Vec<TrackId>,
        setup: RecordingSetup,
        cx: &mut Context<Self>,
    ) {
        let RecordingSetup {
            input,
            with_input,
            channels,
            monitored,
            armed,
        } = setup;
        if with_input > 0 {
            let own = &tracks[..with_input];
            let result = self.with_session(cx, |s| s.set_track_inputs_of(channels, own, input));
            if let Err(error) = result {
                // On the input in Settings they would take it from another track.
                return self.complain(error, cx);
            }
        }
        if monitored == 0 && armed == 0 {
            return;
        }
        let needs_microphone = !self.session().audio_tracks(&tracks).is_empty();
        let listen = move |this: &mut Self, cx: &mut Context<Self>| {
            let result = this.with_session(cx, |s| {
                if monitored > 0 {
                    s.monitor_tracks(&tracks[..monitored], true)?;
                }
                if armed > 0 {
                    s.arm_for_recording(&tracks[..armed], tracks[0], true, false)?;
                }
                Ok::<_, SessionError>(())
            });
            if let Err(error) = result {
                this.complain(error, cx);
            }
        };
        match needs_microphone {
            true => self.with_microphone(cx, listen),
            false => listen(self, cx),
        }
    }

    pub fn dismiss_notice(&mut self, cx: &mut Context<Self>) {
        if self.notices.dismiss() {
            cx.notify();
        }
    }

    pub fn perform(&mut self, command: Command, cx: &mut Context<Self>) {
        self.edit(cx, |editor| match command {
            Command::SetTempo { point, bpm } => editor.set_tempo_of(point, bpm),
            Command::SetSignature { start, signature } => editor.set_signature(start, signature),
            Command::MoveSignature { from, to } => editor.move_signature(from, to),
        });
    }

    /// A step that somebody else has built on says so once. Asked again, it stays as it is
    /// and the one before it is undone.
    pub fn undo(&mut self, cx: &mut Context<Self>) {
        if let Some(slot) = self.session().slot_tried() {
            self.change(cx, |session| session.try_preset(slot, None));
            return;
        }
        const SCOPE: UndoScope = UndoScope::Edits;
        let refused = self.blocked_undo.take();
        let mut blocked = None;
        self.change(cx, |session| {
            let next = |session: &Session| {
                let editor = session.editor();
                Some((editor.alternative(), editor.next_undo(SCOPE)?))
            };
            let is_blocked =
                |result: &Result<_, _>| matches!(result, Err(EditError::UndoBlocked { .. }));
            let mut result = session.undo(SCOPE);
            if is_blocked(&result) && refused.is_some() && refused == next(session) {
                session
                    .edit(|e| e.skip_undo(SCOPE))
                    .inspect_err(|_| blocked = refused)?;
                result = session.undo(SCOPE);
            }
            if is_blocked(&result) {
                blocked = next(session);
            }
            result.map_err(|error| match blocked {
                Some(_) => SessionError::Say(format!(
                    "{} {}",
                    SessionError::from(error),
                    n!("Undo again to leave it as it is and undo your step before it.").0
                )),
                None => error.into(),
            })
        });
        self.blocked_undo = blocked;
    }

    pub fn redo(&mut self, cx: &mut Context<Self>) {
        self.change(cx, |session| session.redo(UndoScope::Edits));
    }

    /// One gesture. Returns `None` if it was refused, and then says why.
    pub fn edit<R>(
        &mut self,
        cx: &mut Context<Self>,
        gesture: impl FnOnce(&mut Editor) -> Result<R, EditError>,
    ) -> Option<R> {
        self.change(cx, |session| session.edit(gesture))
    }

    /// Like [`change`](Self::change), for what also needs the views.
    pub fn bridge<R, E: Into<SessionError>>(
        &mut self,
        cx: &mut Context<Self>,
        gesture: impl FnOnce(&mut Session, &mut App) -> Result<R, E>,
    ) -> Option<R> {
        let result = gesture(self.session_mut(), cx);
        self.change(cx, |_| result)
    }

    /// Whether there is still something to do about it.
    pub fn is_open(&self, offer: &Offer) -> bool {
        let session = self.session();
        match offer {
            Offer::MonitorAnyway => session.monitoring_blocked(),
            Offer::Unfreeze(tracks) => tracks.iter().any(|id| session.editor().is_frozen(*id)),
            Offer::FreezeAgain => !session.changed_since_freeze().is_empty(),
            Offer::RestoreAlternative(id) => session.editor().alternative_deleted_by(*id).is_some(),
            Offer::UseMine(lost) => session.editor().is_replaced(lost),
        }
    }

    /// The button takes all that have changed, not only those of the newest message.
    pub fn offer_label(&self, offer: &Offer) -> SharedString {
        match offer {
            Offer::MonitorAnyway => t!("Monitor Anyway").into(),
            Offer::Unfreeze(_) => t!("Unfreeze").into(),
            Offer::FreezeAgain => freeze_again(self.session().changed_since_freeze().len()),
            Offer::RestoreAlternative(_) => t!("Restore").into(),
            Offer::UseMine(_) => t!("Use Mine").into(),
        }
    }

    pub fn accept(&mut self, offer: &Offer, cx: &mut Context<Self>) {
        self.dismiss_notice(cx);
        match offer {
            Offer::MonitorAnyway => self.session_mut().monitor_anyway(),
            Offer::Unfreeze(tracks) => {
                self.change(cx, |session| session.unfreeze_tracks(tracks));
            }
            Offer::FreezeAgain => self.freeze_changed(cx),
            Offer::RestoreAlternative(id) => {
                self.change(cx, |session| session.restore_alternative(*id));
            }
            Offer::UseMine(lost) => {
                self.edit(cx, |editor| editor.use_mine(lost));
            }
        }
    }

    pub fn freeze_selected(&mut self, cx: &mut Context<Self>) {
        self.change(cx, |session| {
            session.keep_tried()?;
            session.freeze_tracks(&session.selected_tracks())
        });
    }

    pub fn unfreeze_selected(&mut self, cx: &mut Context<Self>) {
        self.change(cx, |session| {
            session.unfreeze_tracks(&session.selected_tracks())
        });
    }

    pub fn freeze_changed(&mut self, cx: &mut Context<Self>) {
        self.change(cx, |session| {
            session.keep_tried()?;
            session.freeze_tracks(&session.changed_since_freeze())
        });
    }

    /// Why something did not work.
    pub fn complain(&mut self, problem: impl Into<Notice>, cx: &mut Context<Self>) {
        self.notify(problem.into(), true);
        cx.notify();
    }

    fn notify(&mut self, notice: Notice, is_problem: bool) {
        let session = self.session.as_ref();
        let labels = session.map(|session| labels_in(session, &notice.text));
        self.notices
            .add(notice, is_problem, &labels.unwrap_or_default());
    }

    /// Anything that may change the project or fail. The error is shown.
    pub fn change<R, E: Into<SessionError>>(
        &mut self,
        cx: &mut Context<Self>,
        gesture: impl FnOnce(&mut Session) -> Result<R, E>,
    ) -> Option<R> {
        self.attempt(cx, gesture)
            .map_err(|error| self.notify(Notice::from(error.into()), true))
            .ok()
    }

    /// Like [`change`](Self::change), for a dialog that shows the error itself.
    pub fn attempt<R, E>(
        &mut self,
        cx: &mut Context<Self>,
        gesture: impl FnOnce(&mut Session) -> Result<R, E>,
    ) -> Result<R, E> {
        self.notices.dismiss();
        let result = gesture(self.session_mut());
        // The next tick reports the same change, but the views may be drawn before.
        self.refresh();
        cx.emit(ProjectChanged);
        cx.notify();
        result
    }

    /// Computes again what is looked up in every frame.
    fn refresh(&mut self) {
        let session = self
            .session
            .as_mut()
            .expect("the window goes when its project is closed");
        session.reconcile_tracks();
        if session.selected_track().is_none() {
            let first = session.visible_tracks(false).first().map(|t| t.id);
            session.select_tracks(first, &[]);
        }
        self.selection.track = session.selected_track();
        let (project, editor) = (session.project(), session.editor());
        self.selection
            .regions
            .retain(|id| project.clip(*id).is_some());
        self.selected.retain(|id| project.clip(*id).is_some());
        self.overviews.get_mut().clear();
        self.sounds.get_mut().clear();
        self.locked.clear();
        self.aliases.clear();
        self.people = (project.people())
            .map(|p| (p.id, person_colour(project, p.id, p.colour)))
            .collect();
        let mut shared = HashMap::<_, Vec<_>>::new();
        for c in project.clips() {
            if let Some(owner) = project
                .instrument(c.sound_from)
                .and_then(|slot| editor.slot_locked_by(slot.id))
            {
                self.locked.insert(c.source, owner);
            }
            // Recordings cannot be edited, so it does not matter who else uses them.
            if c.kind != TrackKind::Instrument {
                continue;
            }
            // Split halves share a source too, but show disjoint windows. Takes are shared
            // even if each region plays another one.
            let range = (c.source_start, c.source_end, c.id);
            let folder = c.chosen.map(|chosen| chosen.folder.raw());
            for of in [Some(c.source.raw()), folder].into_iter().flatten() {
                shared.entry(of).or_default().push(range);
            }
        }
        for ranges in shared.values_mut() {
            mark_overlapping_ranges(ranges, &mut self.aliases, Ticks::cmp);
        }
    }

    /// Why a region is not heard as it is drawn, if so.
    pub fn sound_mark(&self, clip: &Clip) -> Option<SoundMark> {
        let project = self.project();
        let recording = project.recording(clip.source);
        if recording.is_some_and(|recording| self.demo_peaks.contains_key(&recording.file)) {
            return None;
        }
        let ask = || self.session().region_sound(clip.id);
        let sound = *self.sounds.borrow_mut().entry(clip.id).or_insert_with(ask);
        match sound? {
            RegionSound::UpToDate | RegionSound::Pinned => None,
            RegionSound::Older => Some(SoundMark::Older),
            RegionSound::Damaged => Some(SoundMark::Damaged),
            RegionSound::Loading => Some(SoundMark::SILENT),
            // My own track without an instrument is silent, as in Logic.
            RegionSound::NoSound => self
                .locked
                .contains_key(&clip.source)
                .then_some(SoundMark::SILENT),
            RegionSound::WithoutEffects => Some(SoundMark::WithoutEffects),
        }
    }

    /// What the mark means, in a sentence.
    pub fn sound_hint(&self, clip: &Clip) -> Option<String> {
        Some(match self.sound_mark(clip)? {
            SoundMark::Waiting => t!(
                "Its sound file is not on this {computer} yet. It arrives by itself.",
                computer = computer!()
            ),
            SoundMark::Unsupported(reason) => moss_ui_kit::words::text("", reason).to_owned(),
            SoundMark::Damaged => {
                t!("The audio file is damaged. Restore a complete copy.").to_owned()
            }
            SoundMark::Older => {
                t!("You hear it as it was before the last changes. The new sound follows.")
                    .to_owned()
            }
            SoundMark::WithoutEffects => {
                let project = self.project();
                let missing = self.session().missing_effects(clip.id).iter();
                let missing = missing.filter_map(|slot| project.slot(*slot));
                let names = missing.map(|slot| format!("“{}”", slot.device.name()));
                t!(
                    "You hear it without {names} until its owner’s Mac has sent the sound.",
                    names = names.collect::<Vec<_>>().join(t!(" and " as list))
                )
            }
        })
    }

    pub fn notes_locked_by(&self, source: SourceId) -> Option<PersonId> {
        self.locked.get(&source).copied()
    }

    /// Other people's instruments that play the selected regions, or that are on the
    /// selected track. Take Over makes them mine.
    pub fn instruments_of_others(&self) -> Vec<SlotId> {
        let editor = self.session().editor();
        let sources: BTreeSet<_> = (self.selected_regions())
            .filter(|clip| self.notes_locked_by(clip.source).is_some())
            .map(|clip| clip.source)
            .collect();
        let sources = sources.into_iter();
        let mut slots: BTreeSet<_> = sources
            .flat_map(|source| editor.instruments_locking(source))
            .collect();
        slots.extend(self.foreign_instrument().map(|slot| slot.id));
        slots.into_iter().collect()
    }

    /// The same question without the answer, for every frame.
    pub fn can_take_over(&self) -> bool {
        let is_locked = |clip: &Clip| self.notes_locked_by(clip.source).is_some();
        self.selected_regions().any(is_locked) || self.foreign_instrument().is_some()
    }

    /// Somebody else owns the instrument.
    fn is_foreign(&self, track: TrackId) -> bool {
        let slot = self.project().instrument(track);
        let editor = self.session().editor();
        slot.is_some_and(|slot| editor.slot_locked_by(slot.id).is_some())
    }

    /// The instrument of the selected track, if it is somebody else's.
    fn foreign_instrument(&self) -> Option<&Slot> {
        let track = self
            .selection
            .track
            .filter(|track| self.is_foreign(*track))?;
        self.project().instrument(track)
    }

    pub fn colour_of(&self, id: PersonId) -> Option<Hsla> {
        self.people.get(&id).copied()
    }

    /// Whether a change of its notes changes another region as well.
    /// Whether a selected take folder can have comps. Takes of notes play as a whole.
    pub fn has_audio_takes(&self) -> bool {
        let mut folders = self.selected_regions().filter(|clip| clip.chosen.is_some());
        folders.any(|clip| clip.kind == TrackKind::Audio)
    }

    pub fn is_alias(&self, id: ClipId) -> bool {
        self.aliases.contains(&id)
    }

    pub fn can_split(&self) -> bool {
        let at = self.playhead() as Ticks;
        // Without a selection, Split works across all tracks.
        self.project().tracks_with_clips().any(|track| {
            self.between(track, at, at + 1).any(|clip| {
                clip.can_split_at(at) && (self.selected.is_empty() || self.is_selected(clip.id))
            })
        })
    }

    /// The regions there, the lowest first. So of recordings the one that is heard is
    /// painted last.
    pub fn between(
        &self,
        track: TrackId,
        from: Ticks,
        to: Ticks,
    ) -> impl DoubleEndedIterator<Item = &Clip> {
        let project = self.project();
        let lane = Placed::between(project.placed_on(track), from, to);
        let mut clips: Vec<_> = lane.filter_map(|placed| project.clip(placed.id)).collect();
        clips.sort_by_key(|c| c.height());
        clips.into_iter()
    }
}

fn mark_overlapping_ranges(
    ranges: &mut [(Ticks, Ticks, ClipId)],
    aliases: &mut HashSet<ClipId>,
    mut compare: impl FnMut(&Ticks, &Ticks) -> Ordering,
) {
    if ranges.len() < 2 {
        return;
    }
    ranges.sort_unstable_by(|left, right| compare(&left.0, &right.0));
    // An earlier range can reach past several shorter neighbours.
    let mut furthest_end = Ticks::MIN;
    for (i, &(start, end, id)) in ranges.iter().enumerate() {
        if compare(&furthest_end, &start).is_gt()
            || ranges
                .get(i + 1)
                .is_some_and(|(next_start, _, _)| compare(next_start, &end).is_lt())
        {
            aliases.insert(id);
        }
        if compare(&end, &furthest_end).is_gt() {
            furthest_end = end;
        }
    }
}

/// What a menu and a button call it for so many tracks.
pub fn freeze_again(tracks: usize) -> SharedString {
    match tracks {
        0 | 1 => t!("Freeze Again").into(),
        n => t!(n, "Freeze {n} Track Again" | "Freeze {n} Tracks Again").into(),
    }
}

/// The colour a person has chosen, or else one that nobody else has. It is the
/// same on every computer.
pub fn person_colour(project: &Project, id: PersonId, chosen: Option<u32>) -> Hsla {
    if let Some(colour) = chosen {
        return rgb(colour).into();
    }
    let people: Vec<_> = project.people().map(|p| (p.id, p.colour)).collect();
    free_colour(&people, id)
}

/// Of one of the `people` who has chosen none. They are in the order of their ids.
pub fn free_colour(people: &[(PersonId, Option<u32>)], id: PersonId) -> Hsla {
    const COLOURS: usize = theme::TRACK_COLOURS;
    let wish = |id: PersonId| id.raw() as usize % COLOURS;
    let is_chosen = |i| people.iter().any(|p| p.1 == Some(theme::person(i)));
    let mut taken: [bool; COLOURS] = std::array::from_fn(is_chosen);
    for (person, _) in people.iter().filter(|p| p.1.is_none()) {
        let wish = wish(*person);
        let free = (wish..wish + COLOURS).find(|i| !taken[i % COLOURS]);
        let index = free.unwrap_or(wish) % COLOURS;
        if *person == id {
            return theme::track(index).wave;
        }
        taken[index] = true;
    }
    theme::track(wish(id)).wave
}

#[test]
fn a_thousand_equal_source_ranges_need_only_a_few_thousand_comparisons() {
    let mut ranges: Vec<_> = (0..1_000)
        .map(|id| (0, 480, ClipId::from_raw(id)))
        .collect();
    let mut aliases = HashSet::new();
    let mut comparisons = 0;
    mark_overlapping_ranges(&mut ranges, &mut aliases, |left, right| {
        comparisons += 1;
        left.cmp(right)
    });
    assert!(ranges.iter().all(|(_, _, id)| aliases.contains(id)));
    assert!(comparisons <= 5_000, "{comparisons} comparisons");
}

#[test]
fn random_source_ranges_mark_the_same_aliases_as_all_pairs() {
    let mut noise = 1_u32;
    let mut random = || {
        noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        Ticks::from(noise >> 16)
    };
    for count in 0..64 {
        let mut ranges: Vec<_> = (0..count)
            .map(|id| {
                let start = random() % 128 - 64;
                (start, start + 1 + random() % 12, ClipId::from_raw(id))
            })
            .collect();
        let mut expected = HashSet::new();
        for (i, &(start, end, id)) in ranges.iter().enumerate() {
            for &(other_start, other_end, other_id) in &ranges[..i] {
                if other_start < end && other_end > start {
                    expected.extend([id, other_id]);
                }
            }
        }
        let mut aliases = HashSet::new();
        mark_overlapping_ranges(&mut ranges, &mut aliases, Ticks::cmp);
        assert_eq!(aliases, expected, "{count} source ranges");
    }
}

#[test]
fn source_ranges_that_only_touch_are_not_aliases() {
    let [a, b, c] = [1, 2, 3].map(ClipId::from_raw);
    let mut ranges = [(5, 10, a), (-5, 0, b), (0, 5, c)];
    let mut aliases = HashSet::new();
    mark_overlapping_ranges(&mut ranges, &mut aliases, Ticks::cmp);
    assert!(aliases.is_empty());
}

#[test]
fn a_source_range_can_overlap_past_its_neighbours() {
    let [outer, first, second, separate] = [1, 2, 3, 4].map(ClipId::from_raw);
    let mut ranges = [
        (2, 3, first),
        (4, 5, second),
        (0, 8, outer),
        (9, 10, separate),
    ];
    let mut aliases = HashSet::new();
    mark_overlapping_ranges(&mut ranges, &mut aliases, Ticks::cmp);
    assert_eq!(aliases, HashSet::from([outer, first, second]));
}

#[gpui::test]
fn sampler_banner_names_the_missing_recording(cx: &mut gpui::TestAppContext) {
    use crate::presenters::support::{Rig, attempts};
    use gpui::AppContext;
    use moss_project_model::{FileHash, NewRecording};
    let mut rig = Rig::new("Anna");
    let clip = rig
        .edit(|e| {
            let track = e.add_track(TrackKind::Audio, "Voice", None)?;
            let recording = NewRecording {
                file: FileHash([73; 32]),
                frames: 48_000,
                beat_zero: 0,
                bpm: None,
                follow_tempo: false,
            };
            e.add_recording(track, recording, 0, 0, "Verse")
        })
        .unwrap();
    rig.close();
    let (session, _) = Session::open(&rig.song(), rig.setup()).unwrap();
    let doc = cx.new(|_| Workspace::new(session));
    doc.update(cx, |w, cx| {
        w.change(cx, |s| {
            s.slice_region(clip, moss_project_session::SliceAt::Hits)
        });
        for () in attempts() {
            w.tick(cx);
            if w.session().bounce_jobs().next().is_none() {
                let text = &w.notices.banner().unwrap().text;
                assert!(
                    text.contains("Recording “Verse” is missing")
                        && text.contains("put the file back"),
                    "{text}"
                );
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        panic!("Sampler conversion did not finish");
    });
}

#[gpui::test]
fn late_permission_does_not_rejoin_a_call(cx: &mut gpui::TestAppContext) {
    use gpui::AppContext;
    let [_anna, mut ben] = crate::presenters::people::in_a_call();
    ben.close();
    let (mut session, _) = Session::open(&ben.song(), ben.setup()).unwrap();
    let _input = session.use_offline_input(1);
    let document = cx.new(|_| Workspace::new(session));
    document.update(cx, |w, cx| {
        w.session_mut().tick();
        let allowed = w.when_allowed_to_talk();
        w.session_mut().set_hears_call(false);
        allowed(w, cx);
        assert!(!w.session().preferences().hears_call);
        assert!(!w.session().call().microphone);

        let allowed = w.when_allowed_to_talk();
        w.session_mut().stop_sharing().unwrap();
        allowed(w, cx);
        assert!(!w.session().preferences().hears_call);
        let allowed = w.when_allowed_to_talk();
        w.close().unwrap();
        allowed(w, cx);
    });
}

/// Nothing in the window has changed while macOS asks, so one clicks again.
#[gpui::test]
fn late_permission_does_not_end_a_recording(cx: &mut gpui::TestAppContext) {
    use crate::presenters::support::Rig;
    use gpui::AppContext;
    let rig = Rig::without_project("late-permission");
    let mut e = Editor::in_memory(rig.profile.me().clone());
    let voice = e.add_track(TrackKind::Audio, "Voice", None).unwrap();
    let mut session = Session::with_editor(e, rig.setup()).unwrap();
    let _input = session.use_offline_input(1);
    let document = cx.new(|_| Workspace::new(session));
    document.update(cx, |w, cx| {
        w.select_track(voice, cx);
        let [first, second] = [(); 2].map(|()| w.when_allowed_to_record(voice));
        first(w, cx);
        assert!(w.session().transport().recording);
        second(w, cx);
        assert!(w.session().transport().recording);
        // Once it records, a click ends it.
        w.record(cx);
        assert!(!w.session().transport().recording);
    });
}

/// A collaborator can delete the track while macOS asks, and then something else is selected.
#[gpui::test]
fn late_permission_records_nothing_for_a_deleted_track(cx: &mut gpui::TestAppContext) {
    use crate::presenters::support::{Rig, instrument};
    use gpui::AppContext;
    let rig = Rig::without_project("late-permission-deleted");
    let mut e = Editor::in_memory(rig.profile.me().clone());
    let [voice, keys] = [(TrackKind::Audio, "Voice"), (TrackKind::Instrument, "Keys")]
        .map(|(kind, name)| e.add_track(kind, name, None).unwrap());
    let mut session = Session::with_editor(e, rig.setup()).unwrap();
    session.insert_plugin(keys, instrument(), None).unwrap();
    let _input = session.use_offline_input(1);
    let document = cx.new(|_| Workspace::new(session));
    document.update(cx, |w, cx| {
        w.select_track(voice, cx);
        let allowed = w.when_allowed_to_record(voice);
        w.session_mut().edit(|e| e.delete_tracks(&[voice])).unwrap();
        w.select_track(keys, cx);
        allowed(w, cx);
        assert!(!w.session().transport().recording);
        assert_eq!(w.armed_by_key, None);
    });
}

/// Another track can be selected by then. To end a recording needs no microphone either.
#[gpui::test]
fn the_click_that_ends_a_recording_arms_no_track(cx: &mut gpui::TestAppContext) {
    use crate::presenters::support::{Rig, instrument};
    use gpui::AppContext;
    let rig = Rig::without_project("ends-a-recording");
    let mut e = Editor::in_memory(rig.profile.me().clone());
    let [voice, keys] = [(TrackKind::Audio, "Voice"), (TrackKind::Instrument, "Keys")]
        .map(|(kind, name)| e.add_track(kind, name, None).unwrap());
    let mut session = Session::with_editor(e, rig.setup()).unwrap();
    session.insert_plugin(keys, instrument(), None).unwrap();
    let _input = session.use_offline_input(1);
    let document = cx.new(|_| Workspace::new(session));
    document.update(cx, |w, cx| {
        w.select_track(keys, cx);
        w.record(cx);
        assert!(w.session().transport().recording);
        w.select_track(voice, cx);
        w.record(cx);
        assert!(!w.session().transport().recording);
        assert!(!w.session().track_state(voice).armed);
    });
}

#[gpui::test]
fn a_click_does_not_relay_through_a_shared_group_member(cx: &mut gpui::TestAppContext) {
    use crate::presenters::support::Rig;
    use gpui::AppContext;
    let rig = Rig::without_project("groups");
    let mut e = Editor::in_memory(rig.profile.me().clone());
    let tracks =
        ["A", "B", "C"].map(|name| e.add_track(TrackKind::Instrument, name, None).unwrap());
    let [a, b, c] = tracks.map(|track| e.add_midi_clip(track, 0, 15360, "").unwrap());
    for pair in tracks.windows(2) {
        e.add_group("Pair", 1, pair).unwrap();
    }
    let doc = cx.new(|_| Workspace::new(Session::with_editor(e, rig.setup()).unwrap()));
    doc.update(cx, |w, cx| {
        w.select_track(tracks[0], cx);
        assert_eq!(w.selection().regions, [a, b]);
        assert!(w.toggled(a).is_empty());
        assert_eq!(w.with_partners([a, c]), [a, b, c]);
        w.select(Some(tracks[2]), w.toggled(c), cx);
        assert_eq!(w.selection().regions, [a, b, c]);
        assert_eq!(w.toggled(c), [a]);
        w.session_mut().set_groups_active(false);
        assert_eq!(w.toggled(a), [b, c]);
    });
}

/// Who is painted last and found by a click is who is heard.
#[gpui::test]
fn the_window_stacks_recordings_as_they_sound(cx: &mut gpui::TestAppContext) {
    use crate::presenters::support::Rig;
    use gpui::AppContext;
    use moss_project_model::{ClipTarget, FileHash, NewRecording};
    let rig = Rig::without_project("stack");
    let mut e = Editor::in_memory(rig.profile.me().clone());
    let track = e.add_track(TrackKind::Audio, "Voice", None).unwrap();
    let [a, b] = [1, 2].map(|file| {
        let recording = NewRecording {
            file: FileHash([file; 32]),
            frames: 96_000,
            beat_zero: 0,
            bpm: None,
            follow_tempo: false,
        };
        e.add_recording(track, recording, 0, 0, "").unwrap()
    });
    // The older one is put on top.
    let at = |start| {
        [ClipTarget {
            clip: a,
            track,
            start,
        }]
    };
    e.move_clips(&at(100_000)).unwrap();
    e.move_clips(&at(0)).unwrap();
    assert_eq!(e.project().audio_spans(track)[0].clip, a);
    let doc = cx.new(|_| Workspace::new(Session::with_editor(e, rig.setup()).unwrap()));
    doc.update(cx, |w, _| {
        let found: Vec<_> = w.between(track, 10, 11).map(|c| c.id).collect();
        assert_eq!(found, [b, a]);
    });
}

#[cfg(test)]
#[gpui::test]
fn a_blocked_step_is_in_the_way_of_undo_only_once(cx: &mut gpui::TestAppContext) {
    use crate::presenters::support::Rig;
    use gpui::AppContext;
    let rig = Rig::without_project("Anna");
    let mut anna = Editor::in_memory(rig.profile.me().clone());
    let mut ben = Editor::in_memory(Rig::without_project("Ben").profile.me().clone());
    let [keys, lead] =
        ["Keys", "Lead"].map(|name| anna.add_track(TrackKind::Instrument, name, None).unwrap());
    anna.rename_track(lead, "Solo").unwrap();
    anna.rename_track(keys, "Piano").unwrap();
    ben.receive((1..).zip(anna.take_outgoing())).unwrap();
    ben.rename_track(keys, "Organ").unwrap();
    anna.receive((100..).zip(ben.take_outgoing())).unwrap();

    let document = cx.new(|_| Workspace::new(Session::with_editor(anna, rig.setup()).unwrap()));
    let names = |w: &Workspace| [keys, lead].map(|id| w.project().track(id).unwrap().name.clone());
    document.update(cx, |w, cx| {
        w.undo(cx);
        let said = w.notices.banner().unwrap().text.clone();
        assert!(
            said.contains("Ben") && said.contains("Undo again"),
            "{said}"
        );
        assert_eq!(names(w), ["Organ", "Solo"]);
        w.undo(cx);
        assert_eq!(names(w), ["Organ", "Lead"]);
        w.redo(cx);
        assert_eq!(names(w), ["Organ", "Solo"]);
    });
}

/// Somebody was told about the step in one alternative. Undo in another one asks again.
#[cfg(test)]
#[gpui::test]
fn a_blocked_step_is_in_the_way_of_undo_in_each_alternative(cx: &mut gpui::TestAppContext) {
    use crate::presenters::support::Rig;
    use gpui::AppContext;
    let rig = Rig::without_project("Anna");
    let session = Session::create(&rig.song(), rig.setup()).unwrap();
    let document = cx.new(|_| Workspace::new(session));
    document.update(cx, |w, cx| {
        w.edit(cx, |e| {
            let keys = e.add_track(TrackKind::Instrument, "Keys", None)?;
            e.add_track(TrackKind::Instrument, "Lead", None)?;
            e.rename_track(keys, "Piano")?;
            e.set_agent(Some(moss_project_model::Agent {
                task: 1,
                name: "Helper".into(),
            }));
            e.rename_track(keys, "Organ")?;
            e.set_agent(None);
            Ok(())
        })
        .unwrap();
        w.undo(cx);
        w.session_mut().new_alternative("Slow").unwrap();
        w.undo(cx);
        assert_eq!(w.project().tracks_in_order().len(), 2);
        w.undo(cx);
        assert_eq!(w.project().tracks_in_order().len(), 1);
    });
}
