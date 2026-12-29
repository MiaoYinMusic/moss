//! The bands of an EQ, as a hand, an agent and a preset change them.

use moss_effects::{Effect, EqBand, EqChannels, EqType};
use moss_project_model::{Automated, EditError, Editor, Project, Slot, SlotId};

use crate::effects::effect_of;

fn is_eq(slot: &Slot) -> bool {
    let effect = slot.device.built_in().and_then(effect_of);
    effect == Some(Effect::Eq)
}

fn number(slot: &Slot, id: u16) -> f64 {
    let first = || Effect::Eq.parameter(id).map_or(0.0, |knob| knob.default);
    slot.knobs.get(&id).copied().unwrap_or_else(first)
}

/// The knob of the Q, if `id` is the type of a band, and the Q that goes with this type. A
/// narrow bell that becomes a cut would get a peak of 18 dB, and nobody hears a notch as wide as
/// a bell. Whoever changes the type writes both in one step, but a curve that changes it leaves
/// the Q alone.
pub(crate) fn q_of_type(slot: &Slot, id: u16, value: f64) -> Option<(u16, f64)> {
    let band = EqBand::of(EqBand::number_of(id)?);
    let q = if number(slot, id) == value {
        number(slot, band.q)
    } else {
        EqType::of(value).usual_q()
    };
    (is_eq(slot) && id == band.kind).then_some((band.q, q))
}

/// These knobs with the Q of each new type, except where somebody gives a Q, too.
pub fn with_usual_q(slot: &Slot, knobs: &[(u16, Option<f64>)]) -> Vec<(u16, Option<f64>)> {
    let mut all = knobs.to_vec();
    for &(id, value) in knobs {
        let first = || Effect::Eq.parameter(id).map(|knob| knob.default);
        let q = value
            .or_else(first)
            .and_then(|value| q_of_type(slot, id, value));
        if let Some((q, value)) = q
            && number(slot, q) != value
            && all.iter().all(|(id, _)| *id != q)
        {
            all.push((q, Some(value)));
        }
    }
    all
}

/// A band, from 1 to 8, that nobody hears: it is off or does nothing, and no curve moves it.
/// `None` if there is none left.
pub fn free_band(
    project: &Project,
    slot: &Slot,
    kind: EqType,
    channels: EqChannels,
) -> Option<u16> {
    let is_free = |band: &u16| {
        let ids = EqBand::of(*band);
        let number = |id| number(slot, id);
        let is_flat = number(ids.gain) == 0.0 && number(ids.range) == 0.0;
        let does_nothing = EqType::of(number(ids.kind)).has_gain() && is_flat;
        let has_curve = |id| project.heard_curve(Automated::Knob(slot.id, id)).is_some();
        (number(ids.on) == 0.0 || does_nothing) && !ids.ids().into_iter().any(has_curve)
    };
    // Up to 0.2.13, each band had one role and heard both channels. There, a cut on one channel
    // does nothing on a band that was a bell, but would cut the whole sound on another.
    let is_bell = |band: &u16| (3..=6).contains(band);
    let has_role = |band: &u16| {
        let role = Effect::Eq.parameter(EqBand::of(*band).kind);
        role.is_some_and(|role| EqType::of(role.default) == kind)
    };
    let is_narrow = kind.is_cut() && channels != EqChannels::Stereo;
    let first = (1..=8).find(|band| !is_narrow && has_role(band) && is_free(band));
    let bell = || (3..=6).find(is_free);
    let any = || (1..=8).find(|band| !is_narrow && !is_bell(band) && is_free(band));
    first.or_else(bell).or_else(any)
}

/// Gives a free band these numbers. It writes all of them: if two people take the same band at
/// the same time, one of the two bands stays and not a mixture. Returns which one it is.
pub fn take_band(
    editor: &mut Editor,
    slot: SlotId,
    kind: EqType,
    channels: EqChannels,
    set: impl Fn(EqBand) -> Vec<(u16, f64)>,
) -> Result<u16, EditError> {
    let project = editor.project();
    let there = project.slot(slot).ok_or(EditError::NoSuchSlot(slot))?;
    if !is_eq(there) {
        return Err(EditError::WrongKind("choose an EQ"));
    }
    let band = free_band(project, there, kind, channels);
    let band = band.ok_or(EditError::OutOfRange(
        "all bands are in use; turn one off first",
    ))?;
    let ids = EqBand::of(band);
    let mut wanted = vec![
        (ids.on, 1.0),
        (ids.kind, f64::from(kind as u8)),
        (ids.channels, f64::from(channels as u8)),
        (ids.q, kind.usual_q()),
    ];
    wanted.extend(set(ids));
    let knobs = ids.ids().map(|id| {
        let given = wanted.iter().rfind(|(it, _)| *it == id);
        let parameter = Effect::Eq.parameter(id);
        let value = parameter.map(|it| given.map_or(it.default, |given| it.clamp(given.1)));
        (id, value)
    });
    editor.set_knobs(slot, &knobs)?;
    Ok(band)
}
