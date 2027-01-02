//! Effects that do not run here: which regions play a file that has their sound, and
//! what has to be played to make such a file.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ops::Range;

use moss_audio_engine::{Fade, Plan, PlanAutomation, PlanClip, PlanParameter, PlanTrack, Tail};
use moss_project_model::{
    AudioSpan, Automated, Bars, ClipId, Curve, Fit, Passage, PassageSound, PrintJob, PrintUntil,
    Printed, Project, Segment, SlotId, Ticks, TrackId, TrackKind,
};

use super::{
    FileWindow, Group, Material, Need, RegionSound, Shape, audio_clip, fade_frames, need_of,
};
use crate::state::key_of;

/// How a region is heard behind effects of which some do not run here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Behind {
    pub state: RegionSound,
    /// Effects that are not heard.
    pub missing: Vec<SlotId>,
    /// Those whose sound is not in it as it is now.
    pub late: Vec<SlotId>,
    /// Whether it plays a file that has the sound of effects.
    pub is_printed: bool,
}

/// What is known about the regions of a track with effects that do not run here.
pub(super) struct Prints {
    passages: Vec<(Passage, Choice)>,
    pub groups: Vec<Group>,
    pub needs: Vec<Need>,
    pub behind: HashMap<ClipId, Behind>,
}

/// What is played for a passage.
struct Choice {
    /// The slots whose sound is in the files, and the files. `None`: what goes into the
    /// first effect.
    print: Option<(Vec<SlotId>, Vec<Printed>)>,
    /// Whether `print` is made from what goes in now, with the settings of now.
    is_exact: bool,
    /// Of `print`, or of what is missing in it.
    state: RegionSound,
}

impl Prints {
    /// `None` if all effects of the track run here.
    pub fn new(project: &Project, material: &impl Material, track: TrackId) -> Option<Self> {
        if material.bypass_effects() {
            return None;
        }
        let segments = project.segments(track);
        if segments.iter().all(|segment| runs(segment, material)) {
            return None;
        }
        let in_files: Vec<_> = (project.first_segment(track).iter())
            .map(|slot| slot.id)
            .collect();
        // What the user plays with now has to be heard.
        let is_live = material.plays_live(track);
        let is_in_hand = is_live && in_files.iter().any(|slot| material.is_in_hand(*slot));
        let mut needs = Vec::new();
        let passages = if project
            .track(track)
            .is_some_and(|t| t.kind == TrackKind::Audio)
        {
            Project::audio_passages(track, material.audio_spans(project, track))
        } else {
            project.passages_of(track, |clip| material.includes_clip(clip.id))
        };
        let passages = passages.into_iter().map(|passage| {
            let fit = match passage.sound {
                PassageSound::Notes { fit, .. } => fit,
                PassageSound::Live { .. } | PassageSound::Audio(_) => Fit::Exact,
            };
            let mut choice = match is_live && (is_in_hand || !fit.is_right()) {
                // The file would be of older notes or settings.
                true => Choice::nothing(),
                false => Choice::new(project, material, &passage, &segments, &mut needs),
            };
            if !matches!(fit, Fit::Exact | Fit::Pinned) && choice.state == RegionSound::UpToDate {
                choice.state = RegionSound::Older;
            }
            (passage, choice)
        });
        let mut passages: Vec<_> = passages.collect();
        if passages.iter().any(|(passage, _)| !is_audio(passage)) {
            all_or_none(&mut passages);
        }

        let own = segments.iter().flat_map(|it| &it.through[it.before..]);
        let is_silent = |slot: &SlotId| material.place_of(*slot).is_none();
        let silent: Vec<_> = own.copied().filter(is_silent).collect();
        let mut groups: BTreeMap<Vec<SlotId>, Vec<PlanClip>> = BTreeMap::new();
        // Notes without any file have no passage.
        let notes = project.clips_on(track).filter(|clip| {
            clip.kind == TrackKind::Instrument
                && !clip.muted
                && project.version_for(clip).is_none()
                && !project
                    .instrument(track)
                    .is_some_and(|s| s.device.has_knobs())
        });
        let nothing = Behind {
            state: RegionSound::WithoutEffects,
            missing: silent.clone(),
            late: silent.clone(),
            is_printed: false,
        };
        let mut behind: HashMap<_, _> = notes.map(|clip| (clip.id, nothing.clone())).collect();
        for (passage, choice) in &passages {
            for clip in &passage.clips {
                let all = behind.entry(*clip).or_insert_with(|| Behind {
                    state: choice.state,
                    missing: Vec::new(),
                    late: Vec::new(),
                    is_printed: true,
                });
                all.is_printed &= choice.print.is_some();
                if badness(choice.state) > badness(all.state) {
                    all.state = choice.state;
                }
                let print = choice.print.as_ref();
                let heard = print.map_or(&[][..], |(through, _)| through);
                let missing = silent.iter().filter(|slot| !heard.contains(slot));
                all.missing.extend(missing.clone());
                match choice.is_exact {
                    true => all.late.extend(missing),
                    false => all.late.extend(&silent),
                }
                for slots in [&mut all.missing, &mut all.late] {
                    slots.sort_unstable();
                    slots.dedup();
                }
            }
            if let Some((through, parts)) = &choice.print {
                let through = in_files.iter().chain(through).copied().collect();
                let clips = parts
                    .iter()
                    .filter_map(|part| clip_of(project, material, part));
                groups.entry(through).or_default().extend(clips);
            }
        }
        let groups = groups.into_iter().map(|(through, mut clips)| {
            clips.sort_by_key(|clip| clip.start);
            (through, clips.into())
        });
        Some(Self {
            groups: groups.collect(),
            passages,
            needs,
            behind,
        })
    }

    /// Whether this region of notes comes from prints.
    pub fn have(&self, clip: ClipId) -> bool {
        self.behind.get(&clip).is_some_and(|found| found.is_printed)
    }

    /// What has to go through the effects that run here.
    pub fn unprinted_spans(&self) -> Vec<AudioSpan> {
        let passages = self.passages.iter();
        let passages = passages.filter(|(_, choice)| choice.print.is_none());
        let spans = passages.flat_map(|(passage, _)| match &passage.sound {
            PassageSound::Audio(spans) => spans.as_slice(),
            PassageSound::Notes { .. } | PassageSound::Live { .. } => &[],
        });
        spans.cloned().collect()
    }
}

impl Choice {
    fn nothing() -> Self {
        Self {
            print: None,
            is_exact: false,
            state: RegionSound::WithoutEffects,
        }
    }

    /// The file with the most of the effects that do not run here. Effects that do
    /// run here may be in it only if they are set as they are now.
    fn new(
        project: &Project,
        material: &impl Material,
        passage: &Passage,
        segments: &[Segment],
        needs: &mut Vec<Need>,
    ) -> Self {
        let is_loaded = |file| material.samples(file, &Shape::faster(1.0)).is_some();
        let missing = segments.iter().enumerate().rev();
        let mut missing = missing.filter(|(_, segment)| !runs(segment, material));
        let last = missing.clone().next().map(|(index, _)| index);
        let mut is_coming = false;
        let mut prints = project.prints_for(passage);
        let found = missing.find_map(|(index, segment)| {
            if (segment.through.iter()).any(|slot| material.is_in_hand(*slot)) {
                return None;
            }
            let is_complete = Some(index) == last;
            let exact = prints.exact(segment);
            if let Some(print) = exact {
                let placed = project.placed(passage, print);
                needs.push(need_for(&placed));
                is_coming = true;
                if is_loaded(print.file) {
                    let state = match is_complete {
                        true => RegionSound::UpToDate,
                        false => RegionSound::WithoutEffects,
                    };
                    return Some((segment, vec![placed], true, state));
                }
            }
            let must_fit = |slot| material.place_of(slot).is_some();
            // An owner with another Moss may never make an exact one. So also load the best of
            // the others while an older one plays: the newest with the settings of now, which
            // need not be the newest of all.
            let best = match exact {
                Some(_) => None,
                None => (prints.older(segment, |_| true, |_| true))
                    .or_else(|| prints.older(segment, must_fit, |_| !is_coming)),
            };
            needs.extend(best.iter().flatten().map(need_for));
            let is_ready = |parts: &Vec<Printed>| parts.iter().all(|part| is_loaded(part.file));
            // The next setting can be here before the print of the last one. That is still
            // better than nothing, until there is a newer one.
            let parts = (best.clone().filter(is_ready))
                .or_else(|| prints.older(segment, must_fit, is_loaded))
                .or_else(|| prints.older(segment, must_fit, |file| material.is_here(file)))
                .or(best)?;
            needs.extend(parts.iter().map(need_for));
            is_coming = true;
            let state = match is_complete {
                true => RegionSound::Older,
                false => RegionSound::WithoutEffects,
            };
            is_ready(&parts).then_some((segment, parts, false, state))
        });
        match found {
            Some((segment, parts, is_exact, state)) => Self {
                print: Some((segment.through.clone(), parts)),
                is_exact,
                state,
            },
            None => Self::nothing(),
        }
    }
}

/// Whether this computer plays what its owner has put there.
fn runs(segment: &Segment, material: &impl Material) -> bool {
    let own = &segment.through[segment.before..];
    own.iter().all(|slot| material.place_of(*slot).is_some())
}

fn is_audio(passage: &Passage) -> bool {
    matches!(passage.sound, PassageSound::Audio(_))
}

fn badness(state: RegionSound) -> u8 {
    match state {
        RegionSound::UpToDate | RegionSound::Pinned => 0,
        RegionSound::Older => 1,
        _ => 2,
    }
}

/// An instrument plays a region in all of its passes or not at all, and so do the
/// regions that go on in each other.
fn all_or_none(passages: &mut [(Passage, Choice)]) {
    let mut open = BTreeSet::new();
    loop {
        let before = open.len();
        for (passage, choice) in passages.iter_mut() {
            if choice.print.is_none() || passage.clips.iter().any(|clip| open.contains(clip)) {
                open.extend(passage.clips.iter().copied());
                *choice = Choice::nothing();
            }
        }
        if open.len() == before {
            return;
        }
    }
}

fn need_for(part: &Printed) -> Need {
    Need {
        file: part.file,
        shape: Shape::faster(1.0),
        start: part.start,
        end: part.end,
    }
}

fn clip_of(project: &Project, material: &impl Material, part: &Printed) -> Option<PlanClip> {
    let samples = material.samples(part.file, &Shape::faster(1.0))?;
    // Behind the passage, the effects die away.
    let tail = part.last_frame.filter(|_| part.fade_out_ms == 0.0);
    let tail = tail.map(|last| {
        project
            .tempo()
            .after_frames(part.start, last.saturating_sub(part.first_frame) as f64)
    });
    let end = tail.map_or(part.end, |tail| part.start + tail.ceil() as Ticks);
    let fade = |ms, beyond| Fade {
        frames: fade_frames(ms),
        // One line can go on over several parts.
        beyond: if ms > 0.0 { fade_frames(beyond) } else { 0 },
        ..Fade::default()
    };
    Some(PlanClip {
        reversed: false,
        start: part.start,
        end: part.end.max(end),
        first_frame: part.first_frame.min(samples.data.len() as u64 / 2),
        samples: samples.data,
        gain: part.gain as f32,
        fade_in: fade(part.fade_in_ms, part.fade_in_before_ms),
        fade_out: fade(part.fade_out_ms, part.fade_out_after_ms),
    })
}

/// What has to be played to print a passage.
pub(crate) struct PrintPlan {
    pub plan: Plan,
    /// From the beginning of the passage until the files that go in have died away.
    pub range: Range<Ticks>,
    /// Plays on where an effect holds a sound behind the end, see [`Project::print_until`].
    pub tail: Tail,
}

impl PrintPlan {
    fn passage_clips(
        project: &Project,
        material: &impl Material,
        passage: &Passage,
        input: Option<moss_project_model::PrintId>,
    ) -> Option<Vec<PlanClip>> {
        let clips: Vec<_> = if let Some(input) = input {
            let placed = project.placed(passage, project.print(input)?);
            vec![clip_of(project, material, &placed)?]
        } else {
            match &passage.sound {
                PassageSound::Live { .. } => vec![],
                PassageSound::Audio(spans) => {
                    let clips = spans
                        .iter()
                        .map(|span| audio_clip(project, material, span, &need_of(project, span)));
                    clips.collect::<Option<_>>()?
                }
                PassageSound::Notes { .. } => {
                    vec![window_of(project, passage)?.clip(material)?]
                }
            }
        };
        Some(clips)
    }

    /// The first place of these slots in the engine. The instrument has place 0.
    pub fn first_place(project: &Project, slots: &[SlotId]) -> usize {
        let first = slots.first().and_then(|slot| project.slot(*slot));
        usize::from(!first.is_some_and(|slot| slot.device.is_instrument()))
    }

    /// What an instrument of Moss plays in these passages.
    fn play<'a>(
        project: &Project,
        passages: impl IntoIterator<Item = &'a Passage>,
        track: &mut PlanTrack,
    ) {
        let mut music = moss_project_model::Performance::default();
        for passage in passages {
            if let Some(part) = project.live_performance(passage) {
                music.notes.extend(part.notes);
                music.controls.extend(part.controls);
            }
        }
        music.controls.sort_by_key(|control| control.tick);
        track.notes = super::plan_notes(&music);
        track.controls = super::plan_controls(&music);
    }

    fn inserts(project: &Project, id: TrackId, own: &[SlotId], track: &mut PlanTrack) {
        let first = Self::first_place(project, own);
        track.is_instrument = first == 0;
        track.side_chains.fill(None);
        for (place, slot) in track.side_chains.iter_mut().skip(first).zip(own) {
            *place = project.slot(*slot).and_then(|s| s.side_chain).map(key_of);
        }
        let mut parameters: Vec<_> = project
            .automated(id)
            .into_iter()
            .filter_map(|of| {
                let (slot, parameter) = match of {
                    Automated::Knob(slot, k) => (slot, u32::from(k)),
                    Automated::Parameter(slot, p) => (slot, p),
                    _ => return None,
                };
                Some(PlanParameter {
                    slot: own.iter().position(|s| *s == slot)? + first,
                    parameter,
                    curve: project.heard_curve(of)?.clone(),
                })
            })
            .collect();
        parameters.sort_by_key(|p| (p.slot, p.parameter));
        track.automation.parameters = parameters.into();
    }

    fn until(project: &Project, job: &PrintJob) -> PrintUntil {
        let input = job.input.and_then(|id| project.print(id));
        project.print_until(&job.passage, &job.segment, input)
    }

    /// The files that go in.
    pub fn needs(project: &Project, job: &PrintJob) -> Vec<Need> {
        let mut needs = Self::passage_needs(project, &job.passage, job.input);
        let end = Self::until(project, job).begins;
        for id in project.detector_tracks(&job.segment) {
            if let Some(inputs) = project.detector_passages(id, job.passage.start, end) {
                for (p, print) in inputs {
                    needs.extend(Self::passage_needs(project, &p, print.map(|p| p.print)));
                }
            }
        }
        needs
    }

    fn passage_needs(
        project: &Project,
        passage: &Passage,
        input: Option<moss_project_model::PrintId>,
    ) -> Vec<Need> {
        if let Some(print) = input.and_then(|input| project.print(input)) {
            return vec![need_for(&project.placed(passage, print))];
        }
        match &passage.sound {
            PassageSound::Live { .. } => super::sample_needs(project, passage.track),
            PassageSound::Audio(spans) => spans.iter().map(|span| need_of(project, span)).collect(),
            PassageSound::Notes { .. } => {
                let window = window_of(project, passage);
                window.into_iter().map(|window| window.need).collect()
            }
        }
    }

    /// `None` if something is not there any more. The needs must be in memory.
    pub fn new(project: &Project, material: &impl Material, job: &PrintJob) -> Option<Self> {
        let passage = &job.passage;
        let sources = project.detector_tracks(&job.segment);
        let mut clips = Self::passage_clips(project, material, passage, job.input)?;
        let own = &job.segment.through[job.segment.before..];
        let notes_of_file = project.notes_of_file(job);
        let until = Self::until(project, job);
        let tail = match until.is_held() {
            true => Tail::Playing { may_return: true },
            false => Tail::Stopped,
        };
        if !sources.is_empty() {
            // Keep the original clock for all strips, including bus automation.
            let mixer = crate::state::Mix::default();
            let mut tracks = Vec::new();
            for &id in &sources {
                let mut track = mixer.strip(project, material, id, &[]);
                let mut audio = Vec::new();
                let inputs = project.detector_passages(id, passage.start, until.begins)?;
                let live = inputs.iter().filter(|(_, print)| print.is_none());
                Self::play(project, live.map(|(passage, _)| passage), &mut track);
                for (p, print) in inputs {
                    audio.extend(Self::passage_clips(
                        project,
                        material,
                        &p,
                        print.map(|p| p.print),
                    )?);
                }
                audio.sort_by_key(|clip| clip.start);
                track.clips = audio.into();
                let needed = |key| sources.iter().any(|&id| key_of(id) == key);
                track.output_is_off |= !track.output.is_some_and(needed);
                for send in std::sync::Arc::make_mut(&mut track.sends) {
                    send.is_off |= !needed(send.to);
                }
                let effects: Vec<_> = project.detector_effects(id).iter().map(|s| s.id).collect();
                Self::inserts(project, id, &effects, &mut track);
                tracks.push(track);
            }
            let mut main = PlanTrack {
                key: key_of(passage.track),
                clips: clips.into(),
                ..Default::default()
            };
            if job.plays_instrument() {
                Self::play(project, [passage], &mut main);
            }
            Self::inserts(project, passage.track, own, &mut main);
            if let Some(music) = &notes_of_file {
                // The place of the instrument stays empty.
                main.is_instrument = true;
                main.notes = super::plan_notes(music);
                main.controls = super::plan_controls(music);
            }
            tracks.push(main);
            return Some(Self {
                plan: Plan {
                    tracks,
                    tempo: project.tempo().before(until.clock),
                    bars: project.bars().before(until.clock),
                    master_gain: 1.,
                },
                range: passage.start..until.range,
                tail,
            });
        }
        // It begins in the first bar, wherever it is, so that a copy sounds the same. What goes
        // with the song stays where it is.
        let is_there = project.goes_with_the_song(passage);
        let first = (project.bars()).at(if is_there { 0 } else { passage.start });
        let tempo = project.tempo().from(first.start, until.clock);
        for clip in &mut clips {
            clip.start -= first.start;
            // Releases keep their seconds. The print clock has no changes
            // at or after the end of the music, or of what the song holds behind it.
            if clip.end > passage.end && project.tempo().constant().is_none() {
                let frames = project.tempo().frames_between(passage.end, clip.end);
                let end = passage.end - first.start;
                clip.end = end + tempo.after_frames(end, frames).ceil() as Ticks;
            } else {
                clip.end -= first.start;
            }
        }
        let mut bars = Bars::default();
        bars.set(0, Some(first.signature));
        for (start, signature) in project.bars().signatures() {
            if (first.start + 1..until.clock).contains(&start) {
                bars.set(start - first.start, Some(signature));
            }
        }
        let first_place = Self::first_place(project, own);
        let parameters = project
            .automated(passage.track)
            .into_iter()
            .filter_map(|of| {
                let (slot, parameter) = match of {
                    Automated::Knob(slot, knob) => (slot, u32::from(knob)),
                    Automated::Parameter(slot, id) => (slot, id),
                    _ => return None,
                };
                let index = own.iter().position(|own| *own == slot)?;
                let curve = project.heard_curve(of)?;
                let points = curve.points().iter();
                let points = points.map(|(tick, value, bend)| (tick - first.start, *value, *bend));
                Some(PlanParameter {
                    slot: index + first_place,
                    parameter,
                    curve: Curve::bent(curve.motion(), points)?,
                })
            });
        let mut parameters: Vec<_> = parameters.collect();
        parameters.sort_by_key(|it| (it.slot, it.parameter));
        let start = passage.start - first.start;
        let has_notes = first_place == 0 || notes_of_file.is_some();
        let mut music = if job.plays_instrument() {
            project.live_performance(passage)?
        } else {
            // The place of the instrument stays empty.
            notes_of_file.unwrap_or_default()
        };
        for n in &mut music.notes {
            n.start -= first.start;
            n.end -= first.start;
        }
        for c in &mut music.controls {
            c.tick -= first.start;
        }
        Some(Self {
            plan: Plan {
                tracks: vec![PlanTrack {
                    key: key_of(passage.track),
                    is_instrument: has_notes,
                    notes: super::plan_notes(&music),
                    controls: super::plan_controls(&music),
                    gain: 1.0,
                    clips: clips.into(),
                    automation: PlanAutomation {
                        parameters: parameters.into(),
                        ..PlanAutomation::default()
                    },
                    ..PlanTrack::default()
                }],
                tempo,
                bars,
                master_gain: 1.0,
            },
            range: start..until.range - first.start,
            tail,
        })
    }
}

fn window_of(project: &Project, passage: &Passage) -> Option<FileWindow> {
    let PassageSound::Notes {
        version,
        zero,
        gain_db,
        rings,
        ..
    } = passage.sound
    else {
        return None;
    };
    let version = project.version(version)?;
    let place = (passage.start, passage.end);
    let mut window = FileWindow::new(project, version, zero, place, gain_db, rings);
    if let Some((_, pair)) = project.track(passage.track)?.input {
        window.need.file = *version.outputs.get(&pair)?;
    }
    Some(window)
}
