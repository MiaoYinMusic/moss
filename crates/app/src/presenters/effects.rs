//! Brings the panels of Moss's own effects and the session together.

use std::collections::{BTreeMap, BTreeSet};

use gpui::{App, AppContext, Entity};
use moss_project_model::{Automated, SAMPLE_RATE, SlotId};
use moss_project_session::instrument_presets::{InstrumentPreset, Sound};
use moss_project_session::wave_synth::{
    LFO_POINTS, assign, draw_lfo, is_drawn, modulations, move_inside, reassign, unassign,
};
use moss_project_session::{Changed, Session, SessionError};

use crate::effect_panel::{Face, PanelData, PanelEvent, Panels, WaveView, ZoneView};

/// How much of the sound a spectrum is made of.
const FRAMES: usize = 4096;

pub struct Effects {
    pub panels: Entity<Panels>,
    sound: Vec<f32>,
}

impl Effects {
    pub fn new(cx: &mut App) -> Self {
        Self {
            panels: cx.new(|_| Panels::default()),
            sound: vec![0.0; FRAMES],
        }
    }

    /// Opens the panel of an effect, or brings it to the front.
    pub fn open(&self, session: &Session, slot: SlotId, cx: &mut App) {
        if let Some(data) = panel(session, slot) {
            self.panels.update(cx, |panels, cx| panels.open(data, cx));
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
        let is_same = changed.project.is_empty() && changed.files.is_empty() && !changed.tracks;
        if slots.is_empty() || is_same {
            return;
        }
        let data = slots.iter().filter_map(|slot| panel(session, *slot));
        let data = data.collect();
        self.panels
            .update(cx, |panels, cx| panels.set_data(data, cx));
    }

    /// Several times a second: what moves by itself.
    pub fn frame(&mut self, session: &Session, cx: &mut App) {
        for slot in self.slots(cx) {
            let values = values(session, slot);
            let frames = session.effect_output(slot, &mut self.sound);
            let sound = &self.sound[..frames];
            self.panels.update(cx, |panels, cx| {
                panels.set_values(slot.raw(), &values, cx);
                if session.instrument(slot) == Some(moss_project_session::Instrument::Sampler) {
                    panels.sampler_tempo(
                        slot.raw(),
                        session.project().tempo().bpm_at(session.playhead()).get(),
                        cx,
                    );
                }
                if frames == FRAMES {
                    panels.set_sound(slot.raw(), sound, SAMPLE_RATE, cx);
                }
            });
        }
        self.panels.update(cx, |panels, cx| {
            panels.set_meters(
                |slot| {
                    session
                        .effect_meters(SlotId::from_raw(slot))
                        .unwrap_or_default()
                },
                cx,
            );
            panels.set_waves(|slot| session.instrument_shown(SlotId::from_raw(slot)), cx);
        });
    }

    /// What somebody does in a panel.
    pub fn event(session: &mut Session, event: &PanelEvent) -> Result<(), SessionError> {
        match *event {
            PanelEvent::Chord(slot, key, ref notes) => {
                session.set_midi_chord(SlotId::from_raw(slot), key, notes)
            }
            PanelEvent::Preset(slot, i) => session.load_preset(SlotId::from_raw(slot), i),
            PanelEvent::Play(slot, key, down) => {
                session.play_pad(SlotId::from_raw(slot), key, down)
            }
            PanelEvent::Preview(id, down) => {
                session.preview_zone(id, down);
                Ok(())
            }
            PanelEvent::StopSample(slot) => {
                session.stop_sample(Some(SlotId::from_raw(slot)));
                Ok(())
            }
            PanelEvent::Slice(id, ref edit) => Ok(session
                .edit(|e| e.edit_slices(id, edit.clone()))
                .map(drop)?),
            PanelEvent::Zone(id, z) => session.change_zone(id, z),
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
                PanelEvent::LoadPreset { slot, preset, .. } => {
                    session.load_instrument_preset(SlotId::from_raw(*slot), preset)
                }
                PanelEvent::PutSound {
                    slot,
                    sound,
                    tried,
                    seen,
                } => {
                    let slot = SlotId::from_raw(*slot);
                    let now = session.project().slot(slot).map(Sound::of);
                    if now.is_some_and(|now| now == **tried || now == **seen) {
                        session.put_instrument_sound(slot, sound)?;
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
                        .save_instrument_preset(slot, name, category, None, *replace)
                        .map(drop)
                }
                PanelEvent::NamePreset { slot, name } => {
                    let slot = SlotId::from_raw(*slot);
                    Ok(session.edit(|e| e.name_preset(slot, name)).map(drop)?)
                }
                PanelEvent::LetGo { slot, knob } => {
                    session.cancel_hold(Automated::Knob(SlotId::from_raw(*slot), *knob));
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

/// `None` if it is none of Moss's own effects, or has been removed, or its track is frozen.
fn panel(session: &Session, slot: SlotId) -> Option<PanelData> {
    let found = session.project().slot(slot)?;
    if session.editor().is_frozen(found.track) {
        return None;
    }
    let effect = Face::of(&found.device)?;
    let is_sampler = matches!(
        effect,
        Face::Instrument(moss_project_session::Instrument::Sampler)
    );
    let tempos = if is_sampler {
        moss_project_session::recorded_tempos(session.project())
    } else {
        Default::default()
    };
    let here = session.project().tempo().bpm_at(session.playhead()).get();
    let zones = session
        .zones(slot)
        .map(|(id, &zone)| ZoneView {
            analysis: session.analysis(zone.file),
            tempo: (tempos.get(&zone.file)).map_or((here, false), |&bpm| (bpm, true)),
            id,
            zone,
            name: session
                .editor()
                .zone_name(id)
                .unwrap_or(t!("Sample"))
                .to_owned(),
            samples: session.frames(zone.file),
            peaks: session.peaks(zone.file),
            state: session.file_state(zone.file),
        })
        .collect();
    let project = session.project();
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
        track: project.track(found.track)?.name.clone(),
        side_chain: found
            .side_chain
            .and_then(|id| project.track(id))
            .map(|t| t.name.clone()),
        bypassed: found.bypassed,
        values: values(session, slot),
        automated,
        sound: Sound::of(found),
        fitted: InstrumentPreset::fitted(project, found),
        wave: WaveView {
            modulations: modulations(project, slot),
        },
    })
}

/// Where the knobs are heard now.
fn parameters(session: &Session, slot: SlotId) -> &'static [moss_project_session::Parameter] {
    session
        .project()
        .slot(slot)
        .and_then(|slot| Face::of(&slot.device))
        .map_or(&[], Face::parameters)
}
fn values(session: &Session, slot: SlotId) -> BTreeMap<u16, f64> {
    let parameters = parameters(session, slot);
    let values = parameters.iter();
    let values = values.filter_map(|it| Some((it.id, session.knob(slot, it.id)?)));
    let mut values: BTreeMap<_, _> = values.collect();
    if let Some(s) = session.project().slot(slot)
        && s.device.midi_effect() == Some(moss_project_model::MidiEffect::Chord)
    {
        values.extend(s.knobs.range(3100..).map(|(&k, &v)| (k, v)));
    }
    values
}
