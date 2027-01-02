//! Brings the panels of Moss's own effects and the session together.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

use gpui::{App, AppContext, Entity};
use moss_effects::Loudness;
use moss_project_model::{
    Automated, Bars, KeySignature, MidiChain, MidiLights, SAMPLE_RATE, SlotId, TICKS_PER_QUARTER,
    Ticks,
};
use moss_project_session::eq_bands::ThresholdFromSound;
use moss_project_session::instrument_presets::{InstrumentPreset, Sound};
use moss_project_session::wave_synth::{
    LFO_POINTS, assign, draw_lfo, is_drawn, modulations_of, move_inside, reassign, unassign,
};
use moss_project_session::{
    Changed, EffectSlice, Hand, Instrument, MatchLoudness, Session, SessionError, drums, sampler,
};
use moss_ui_kit::words;

use crate::effect_panel::{
    Ask, Face, Hands, Listening, News, PanelData, PanelEvent, Panels, Song, WaveView, ZoneView,
    shows_settings,
};

/// As many as an effect keeps.
const SLICES: usize = 1023;

/// What the window of this slot can ask.
struct Asked<'a> {
    session: &'a Session,
    slot: SlotId,
}

impl Ask for Asked<'_> {
    fn output(&self, into: &mut [f32]) -> usize {
        self.session.effect_output(self.slot, into)
    }

    fn input(&self, into: &mut [f32]) -> usize {
        self.session.effect_input(self.slot, into)
    }

    fn pair(&self, left: &mut [f32], right: &mut [f32]) -> usize {
        self.session.effect_output_pair(self.slot, left, right)
    }

    fn slices(&self, seen: &mut u64) -> Vec<(Option<f64>, EffectSlice)> {
        let Some(number) = self.session.effect_number(self.slot) else {
            return Vec::new();
        };
        // The number of the device stands above the count, which needs 265 days to get there. One
        // that was made anew counts from 0 again, and can have done more than the one before.
        let first = number << 32;
        let known = if *seen >> 32 == number {
            *seen - first
        } else {
            0
        };
        let known = known.max(self.session.effect_history_begins(self.slot));
        let mut slices = vec![EffectSlice::default(); SLICES];
        let count = self.session.effect_history(self.slot, known, &mut slices);
        slices.truncate((count - known) as usize);
        *seen = first + count;
        let tempo = self.session.project().tempo();
        let quarters = |at: i64| tempo.tick_at(at as f64) / TICKS_PER_QUARTER as f64;
        let placed = |slice: EffectSlice| (slice.at.map(quarters), slice);
        slices.into_iter().map(placed).collect()
    }

    fn bands(&self) -> Option<[(f32, f32); 8]> {
        self.session.eq_bands(self.slot)
    }

    fn loudness(&self) -> Option<Loudness> {
        self.session.effect_loudness(self.slot)
    }

    fn latency(&self) -> u32 {
        self.session.slot_state(self.slot).latency
    }

    fn bars(&self) -> &Bars {
        self.session.project().bars()
    }

    fn drums(&self) -> Option<drums::View> {
        self.session.drums_shown(self.slot)
    }

    fn sampler(&self) -> Option<sampler::View> {
        self.session.sampler_shown(self.slot)
    }

    fn song_key(&self, at: Ticks) -> KeySignature {
        self.session.project().keys().at(at)
    }

    fn chain(&self) -> Option<MidiChain> {
        self.session.midi_chain_of(self.slot)
    }

    fn lights(&self) -> Option<&MidiLights> {
        let slot = self.session.project().slot(self.slot)?;
        self.session.midi_lights(slot.track)
    }

    fn place(&self) -> Option<usize> {
        self.session.project().midi_place(self.slot)
    }
}

pub struct Effects {
    pub panels: Entity<Panels>,
    /// The jobs that listen to the song for a window. Each ends with its window.
    listening: BTreeMap<SlotId, ListeningJob>,
    /// The bands that one hears alone since the last frame, with the slots of their windows.
    solo: BTreeMap<u128, u16>,
    /// What a Sampler does just now for its window. One at a time.
    pub(super) order: Option<super::samples::Order>,
}

enum ListeningJob {
    MatchLoudness(MatchLoudness),
    ThresholdFromSound(ThresholdFromSound),
}

impl ListeningJob {
    /// In whole seconds, so that its window is drawn once in each.
    fn heard(&self) -> Listening {
        let (progress, all) = match self {
            Self::MatchLoudness(job) => (job.progress(), MatchLoudness::SECONDS),
            Self::ThresholdFromSound(job) => (job.progress(), ThresholdFromSound::SECONDS),
        };
        Listening::Heard((progress * f32::from(all)) as u8, all)
    }

    fn poll(&mut self, session: &mut Session) -> Option<Result<(), SessionError>> {
        match self {
            Self::MatchLoudness(job) => job.poll(session).map(|result| result.map(drop)),
            Self::ThresholdFromSound(job) => job.poll(session).map(|result| result.map(drop)),
        }
    }
}

impl Effects {
    pub fn new(cx: &mut App) -> Self {
        Self {
            panels: cx.new(|_| Panels::default()),
            listening: BTreeMap::new(),
            solo: BTreeMap::new(),
            order: None,
        }
    }

    /// Opens the panel of an effect, or brings it to the front.
    pub fn open(&self, session: &Session, slot: SlotId, cx: &mut App) {
        if let Some(data) = panel(session, slot) {
            self.panels.update(cx, |panels, cx| {
                panels.open(data, cx);
                // Its first picture already shows what is heard.
                tell(session, slot, song(session), |news| {
                    panels.hear(slot.raw(), news, cx);
                });
            });
        }
    }

    pub fn close(&self, slot: SlotId, cx: &mut App) {
        (self.panels).update(cx, |panels, cx| panels.close(slot.raw(), cx));
    }

    /// Those that are open, with the one in front at the end.
    pub fn slots(&self, cx: &App) -> Vec<SlotId> {
        let slots = self.panels.read(cx).slots().into_iter();
        slots.map(SlotId::from_raw).collect()
    }

    pub fn changed(&self, session: &Session, changed: &Changed, cx: &mut App) {
        if changed.held_keys {
            self.panels
                .update(cx, |p, cx| p.held_keys(session.held_keys(), cx));
        }
        let slots = self.slots(cx);
        // A preset that somebody tries changes only the slot.
        let is_same = changed.project.is_empty()
            && changed.files.is_empty()
            && !changed.tracks
            && !slots.iter().any(|slot| changed.slots.contains(slot));
        if slots.is_empty() || is_same {
            return;
        }
        let data = slots.iter().filter_map(|slot| panel(session, *slot));
        let data = data.collect();
        self.panels
            .update(cx, |panels, cx| panels.set_data(data, cx));
    }

    /// The song has the preset that somebody has chosen in this slot, or has refused it.
    pub fn answered(&self, data: Option<PanelData>, cx: &mut App) {
        if let Some(data) = data {
            (self.panels).update(cx, |panels, cx| panels.answered(data, cx));
        }
    }

    /// Several times a second: tells the others what the person here holds, and shows what they do.
    pub fn hands(&self, session: &mut Session, cx: &mut App) {
        let held = self.panels.update(cx, |panels, cx| panels.take_held(cx));
        if let Some((slot, numbers)) = held {
            session.show_hand(Hand {
                device: SlotId::from_raw(slot),
                numbers: numbers.map(|id| id.map(u32::from)),
            });
        }
        let mut hands = Hands::new();
        for (Hand { device, numbers }, name) in session.hands() {
            for id in numbers.into_iter().flatten() {
                let Ok(id) = u16::try_from(id) else { continue };
                // Of two at one number, the first one counts.
                let of = hands.entry((device.raw(), id));
                of.or_insert_with(|| name.to_owned().into());
            }
        }
        (self.panels).update(cx, |panels, cx| panels.set_hands(hands, cx));
    }

    /// Several times a second: what moves by itself.
    pub fn frame(&mut self, session: &Session, cx: &mut App) {
        let song = song(session);
        for slot in self.slots(cx) {
            let Some(face) = session
                .project()
                .slot(slot)
                .and_then(|s| Face::of(&s.device))
            else {
                continue;
            };
            let values = panel_values(session, slot, face);
            self.panels.update(cx, |panels, cx| {
                panels.set_values(slot.raw(), &values, cx);
                panels.set_tempo(slot.raw(), song.bpm, cx);
            });
        }
        let listening = self.panels.update(cx, |panels, cx| panels.listening(cx));
        for raw in listening {
            tell(session, SlotId::from_raw(raw), song, |news| {
                self.panels
                    .update(cx, |panels, cx| panels.hear(raw, news, cx));
            });
        }
        let solo = (self.panels).update(cx, |panels, cx| panels.solo_bands(cx));
        for (&slot, &band) in &solo {
            session.listen_to_band(SlotId::from_raw(slot), Some(band));
        }
        for &slot in self.solo.keys().filter(|slot| !solo.contains_key(*slot)) {
            session.listen_to_band(SlotId::from_raw(slot), None);
        }
        self.solo = solo;
        self.panels.update(cx, |panels, cx| {
            panels.set_waves(|slot| session.instrument_shown(SlotId::from_raw(slot)), cx);
        });
    }

    /// Starts Match Loudness for this slot.
    pub fn match_loudness(&mut self, session: &Session, slot: SlotId, cx: &mut App) {
        let job = MatchLoudness::start(session, slot, None).map(ListeningJob::MatchLoudness);
        self.start_listening(slot, job, cx);
    }

    /// Starts Set from Sound for the chosen band.
    pub fn set_threshold(&mut self, session: &Session, slot: SlotId, band: u16, cx: &mut App) {
        let job = ThresholdFromSound::start(session, slot, band, None)
            .map(ListeningJob::ThresholdFromSound);
        self.start_listening(slot, job, cx);
    }

    fn start_listening(
        &mut self,
        slot: SlotId,
        job: Result<ListeningJob, SessionError>,
        cx: &mut App,
    ) {
        let shown = match job {
            Ok(job) => {
                let shown = job.heard();
                self.listening.insert(slot, job);
                shown
            }
            Err(why) => {
                self.listening.remove(&slot);
                failed(&why)
            }
        };
        show(&self.panels, slot, Some(shown), cx);
    }

    /// The job of this slot gives up without a word, and what it has said goes.
    pub fn stop_listening(&mut self, slot: SlotId, cx: &mut App) {
        self.listening.remove(&slot);
        show(&self.panels, slot, None, cx);
    }

    /// After each tick: how far those jobs have come, and their end.
    pub fn poll_listening(&mut self, session: &mut Session, cx: &mut App) {
        let panels = &self.panels;
        self.listening.retain(|&slot, job| {
            if !panels.read(cx).is_open(slot.raw()) {
                return false;
            }
            let result = job.poll(session);
            let shown = match &result {
                None => Some(job.heard()),
                Some(result) => result.as_ref().err().map(failed),
            };
            show(panels, slot, shown, cx);
            result.is_none()
        });
    }

    /// What somebody does in a panel.
    pub fn event(session: &mut Session, event: &PanelEvent) -> Result<(), SessionError> {
        match event {
            PanelEvent::Turn { .. }
            | PanelEvent::Reset { .. }
            | PanelEvent::DrawLfo { .. }
            | PanelEvent::Draw { .. }
            | PanelEvent::Assign { .. }
            | PanelEvent::Unassign { .. }
            | PanelEvent::Reassign { .. }
            | PanelEvent::MoveEffect { .. }
            | PanelEvent::NameMacro { .. }
            | PanelEvent::ChangeKnobs { .. }
            | PanelEvent::ChangeVoice { .. }
            | PanelEvent::LoadPreset { .. }
            | PanelEvent::Preset(..)
            | PanelEvent::Chord(..)
            | PanelEvent::Zone(..)
            | PanelEvent::Slice(..)
            | PanelEvent::Remove(..)
            | PanelEvent::Map(..)
            | PanelEvent::HoldZone(..)
            | PanelEvent::HoldSlices(..)
            | PanelEvent::Loop { .. } => session.keep_tried()?,
            PanelEvent::TryPreset { .. }
            // Keeps it as soon as the file is there.
            | PanelEvent::SavePreset { .. }
            // To rename a file is no choice of its sound, so its trial goes on.
            | PanelEvent::NamePreset { .. }
            | PanelEvent::Complain(..)
            | PanelEvent::KeepTried { .. }
            | PanelEvent::Play(..)
            | PanelEvent::Release(..)
            | PanelEvent::Preview(..)
            | PanelEvent::StopSample(..)
            | PanelEvent::DropSamples(..)
            | PanelEvent::DropFile(..)
            | PanelEvent::DropZones
            // These keep it when they begin, in `Effects::order`.
            | PanelEvent::AddSamples(..)
            | PanelEvent::AddTurns(..)
            | PanelEvent::ReplaceSample(..)
            | PanelEvent::FindLoop(..)
            | PanelEvent::MapByPitch(..)
            | PanelEvent::LetGo { .. }
            | PanelEvent::Undraw
            | PanelEvent::Bypass { .. }
            | PanelEvent::Solo { .. }
            | PanelEvent::RestartLoudness { .. }
            | PanelEvent::MatchLoudness { .. }
            | PanelEvent::SetThreshold { .. }
            | PanelEvent::StopListening { .. }
            | PanelEvent::SideChain { .. }
            | PanelEvent::OpenMenu { .. }
            | PanelEvent::Close { .. } => {}
        }
        match *event {
            PanelEvent::Chord(slot, key, ref notes) => {
                session.set_midi_chord(SlotId::from_raw(slot), key, notes)
            }
            PanelEvent::ChangeVoice { slot, voice } => {
                session.change_chord_voice(SlotId::from_raw(slot), voice)
            }
            PanelEvent::Draw {
                ref steps,
                finished,
            } => session.draw_midi_steps(steps.clone(), finished),
            PanelEvent::Undraw => {
                session.cancel_midi_steps();
                Ok(())
            }
            PanelEvent::Preset(slot, i) => session.load_preset(SlotId::from_raw(slot), i),
            PanelEvent::Play(slot, key, velocity) => {
                session.play_pad(SlotId::from_raw(slot), key, velocity)
            }
            PanelEvent::Release(slot, key) => {
                session.release_pad(SlotId::from_raw(slot), key);
                Ok(())
            }
            PanelEvent::Preview(id, down) => {
                session.preview_zone(id, down);
                Ok(())
            }
            PanelEvent::StopSample(slot) => {
                session.stop_sample(Some(SlotId::from_raw(slot)));
                Ok(())
            }
            PanelEvent::Slice(id, ref edit) => session.edit_slices(id, edit.clone()),
            PanelEvent::Zone(id, z) => session.change_zone(id, z),
            PanelEvent::HoldZone(id, z) => session.hold_zone(id, z),
            PanelEvent::HoldSlices(id, ref edit) => session.hold_slices(id, edit),
            PanelEvent::DropZones => {
                session.let_go_of_zones();
                Ok(())
            }
            PanelEvent::Loop { zone, way, release } => session.set_loop(zone, way, release),
            PanelEvent::Remove(id) => session.remove_zone(id),
            PanelEvent::Map(slot) => session.map_zones(SlotId::from_raw(slot), 36),
            _ => match event {
                PanelEvent::Turn {
                    slot,
                    knobs,
                    finished,
                } => session.turn_by_hand(SlotId::from_raw(*slot), knobs, *finished),
                PanelEvent::Reset { slot, knobs } => {
                    let slot = SlotId::from_raw(*slot);
                    let parameters = knobs.iter().filter_map(|id| {
                        session
                            .effect(slot)
                            .and_then(|e| e.parameter(*id))
                            .or_else(|| session.instrument(slot)?.parameter(*id))
                            .or_else(|| parameters(session, slot).iter().find(|k| k.id == *id))
                    });
                    let knobs: Vec<_> = parameters.map(|it| (it.id, it.default)).collect();
                    session.turn_by_hand(slot, &knobs, true)
                }
                PanelEvent::NameMacro { slot, n, name } => {
                    let slot = SlotId::from_raw(*slot);
                    Ok(session.edit(|e| e.name_macro(slot, *n, name)).map(drop)?)
                }
                PanelEvent::DrawLfo {
                    slot,
                    lfo,
                    points,
                    from_menu,
                } => {
                    let slot = SlotId::from_raw(*slot);
                    // A hand has let go of them, and of the shape if it has bent one of the menu.
                    let shape = 4400 + 100 * *lfo as u16;
                    let rest = (shape + 10..).take(4 * LFO_POINTS);
                    for id in std::iter::once(shape).chain(rest) {
                        session.cancel_hold(Automated::Knob(slot, id));
                    }
                    // Somebody else has drawn it meanwhile, or loaded a sound where it is drawn.
                    // The line that the hand has bent is not in there.
                    if *from_menu && is_drawn(session.project(), slot, *lfo) {
                        return Ok(());
                    }
                    Ok(session
                        .edit(|e| draw_lfo(e, slot, *lfo, points))
                        .map(drop)?)
                }
                PanelEvent::Assign { slot, modulation } => {
                    let slot = SlotId::from_raw(*slot);
                    let m = *modulation;
                    let pair = (m.source, m.target);
                    let assign = |e: &mut _| assign(e, slot, pair, m.amount, Some(m.both), m.via);
                    Ok(session.edit(assign).map(drop)?)
                }
                PanelEvent::Unassign { slot, pair } => {
                    let slot = SlotId::from_raw(*slot);
                    Ok(session.edit(|e| unassign(e, slot, *pair)).map(drop)?)
                }
                PanelEvent::Reassign { slot, old, new } => {
                    let slot = SlotId::from_raw(*slot);
                    Ok(session.edit(|e| reassign(e, slot, *old, *new)).map(drop)?)
                }
                PanelEvent::MoveEffect {
                    slot,
                    effect,
                    place,
                } => {
                    let slot = SlotId::from_raw(*slot);
                    Ok(session
                        .edit(|e| move_inside(e, slot, effect, *place))
                        .map(drop)?)
                }
                PanelEvent::ChangeKnobs { slot, label, knobs } => {
                    session.change_knobs(label, SlotId::from_raw(*slot), knobs)
                }
                PanelEvent::LoadPreset { slot, preset } => {
                    session.load_instrument_preset(SlotId::from_raw(*slot), preset)
                }
                PanelEvent::TryPreset { slot, preset } => {
                    session.try_preset(SlotId::from_raw(*slot), preset.as_deref())
                }
                PanelEvent::KeepTried { slot } => {
                    if session.slot_tried() == Some(SlotId::from_raw(*slot)) {
                        session.keep_tried()?;
                    }
                    Ok(())
                }
                PanelEvent::SavePreset {
                    slot,
                    name,
                    category,
                    replace,
                } => {
                    let slot = SlotId::from_raw(*slot);
                    session
                        .save_heard_preset(slot, name, category, *replace)
                        .map(drop)
                }
                PanelEvent::NamePreset { slot, name } => {
                    let slot = SlotId::from_raw(*slot);
                    session.follow_renamed_preset(slot, name)
                }
                PanelEvent::LetGo { slot, knobs } => {
                    session.drop_hold(SlotId::from_raw(*slot), knobs);
                    Ok(())
                }
                PanelEvent::RestartLoudness { slot } => {
                    session.restart_effect_loudness(SlotId::from_raw(*slot));
                    Ok(())
                }
                PanelEvent::Bypass { slot, bypassed } => {
                    session.bypass_plugin(SlotId::from_raw(*slot), *bypassed)
                }
                _ => Ok(()),
            },
        }
    }
}

fn failed(why: &SessionError) -> Listening {
    Listening::Failed(words::say(&why.to_string()))
}

fn show(panels: &Entity<Panels>, slot: SlotId, listening: Option<Listening>, cx: &mut App) {
    panels.update(cx, |p, cx| p.set_listening(slot.raw(), listening, cx));
}

pub fn song(session: &Session) -> Song {
    let playhead = session.playhead();
    Song {
        beat: playhead / TICKS_PER_QUARTER as f64,
        bpm: session.project().tempo().bpm_at(playhead).get(),
        rate: SAMPLE_RATE,
        is_playing: session.transport().playing,
    }
}

/// What the window of this slot gets now.
pub fn tell(session: &Session, slot: SlotId, song: Song, hear: impl FnOnce(&News)) {
    hear(&News {
        heard: &values(session, slot, Session::knob),
        meters: session.effect_meters(slot).unwrap_or_default(),
        song,
        now: Instant::now(),
        ask: &Asked { session, slot },
    });
}

/// `None` if it is none of Moss's own effects, or has been removed, or its track is frozen.
pub fn panel(session: &Session, slot: SlotId) -> Option<PanelData> {
    let found = session.project().slot(slot)?;
    if session.editor().is_frozen(found.track) {
        return None;
    }
    let heard = session.slot_heard(slot)?;
    let effect = Face::of(&found.device)?;
    let is_sampler = effect == Face::Instrument(Instrument::Sampler);
    let tempos = if is_sampler {
        moss_project_session::recorded_tempos(session.project())
    } else {
        Default::default()
    };
    let here = session.project().tempo().bpm_at(session.playhead()).get();
    let project = session.project();
    let view = |sound: moss_project_model::Sound| ZoneView {
        analysis: session.analysis(sound.zone.file),
        tempo: (tempos.get(&sound.zone.file)).map_or((here, false), |&bpm| (bpm, true)),
        id: sound.id,
        zone: sound.zone,
        bounce: sound.bounce,
        release: sound.release,
        turn_of: sound.turn_of,
        name: session
            .editor()
            .zone_name(sound.id)
            .unwrap_or(t!("Sample"))
            .to_owned(),
        samples: session.frames(sound.zone.file),
        peaks: session.peaks(sound.zone.file),
        state: session.file_state(sound.zone.file),
    };
    let sounds = project.sounds(slot).map(view);
    let (zones, turns) = sounds.partition(|view| view.turn_of.is_none());
    let has_curve = |id: &u16| project.curve(Automated::Knob(slot, *id)).is_some();
    let ids = parameters(session, slot)
        .iter()
        .map(|parameter| parameter.id);
    let mut automated: BTreeSet<_> = ids.filter(has_curve).collect();
    // Also those of pairs.
    automated.extend(project.automated_knobs(slot).filter_map(|of| match of {
        Automated::Knob(_, id) => Some(id),
        _ => None,
    }));
    Some(PanelData {
        slot: slot.raw(),
        effect,
        zones,
        turns,
        track: project.track(found.track)?.name.clone(),
        side_chain: found
            .side_chain
            .and_then(|id| project.track(id))
            .map(|t| t.name.clone()),
        bypassed: found.bypassed,
        values: panel_values(session, slot, effect),
        automated,
        sound: Sound::of(project, heard),
        is_tried: session.slot_tried() == Some(slot),
        fitted: InstrumentPreset::fitted(project, heard),
        wave: WaveView {
            modulations: modulations_of(project, heard),
        },
    })
}

fn parameters(session: &Session, slot: SlotId) -> &'static [moss_project_session::Parameter] {
    session
        .project()
        .slot(slot)
        .and_then(|slot| Face::of(&slot.device))
        .map_or(&[], Face::parameters)
}

fn panel_values(session: &Session, slot: SlotId, face: Face) -> BTreeMap<u16, f64> {
    let read = if shows_settings(face) {
        Session::setting
    } else {
        Session::knob
    };
    values(session, slot, read)
}

fn values(
    session: &Session,
    slot: SlotId,
    read: fn(&Session, SlotId, u16) -> Option<f64>,
) -> BTreeMap<u16, f64> {
    let mut values: BTreeMap<_, _> = parameters(session, slot)
        .iter()
        .filter_map(|it| Some((it.id, read(session, slot, it.id)?)))
        .collect();
    values.extend(session.midi_fields(slot));
    values
}
