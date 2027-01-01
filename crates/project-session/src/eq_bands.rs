//! The bands of an EQ, as a hand, an agent and a preset change them.

use moss_effects::{Effect, EqBand, EqChannels, EqCurve, EqType};
use moss_project_model::{Automated, ChangeId, EditError, Editor, Project, Slot, SlotId};

use crate::effects::effect_of;
use crate::match_loudness::Grip;
use crate::session::job_edit;
use crate::{AgentEdit, SAMPLE_RATE, Session, SessionError};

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
            && all.iter().all(|(id, _)| *id != q)
        {
            all.push((q, Some(value)));
        }
    }
    all
}

/// Turns knobs of a slot. A new type of a band and its Q are written together, also the number that
/// is there already: if two people choose a type at the same time, one of the two bands stays, and
/// not a cut with the Q of a notch.
pub fn write_knobs(
    editor: &mut Editor,
    slot: SlotId,
    knobs: &[(u16, Option<f64>)],
) -> Result<(), EditError> {
    let there = editor.project().slot(slot);
    let Some(there) = there.filter(|there| is_eq(there)) else {
        return editor.turn_knobs(slot, knobs);
    };
    let is_new = |id| {
        let mut given = knobs.iter().filter(|knob| knob.0 == id);
        given.any(|knob| there.knobs.get(&id).copied() != knob.1)
    };
    let is_paired = |id| {
        let band = EqBand::number_of(id).map(EqBand::of);
        band.is_some_and(|band| (id == band.kind || id == band.q) && is_new(band.kind))
    };
    let (pairs, others): (Vec<_>, Vec<_>) =
        knobs.iter().copied().partition(|knob| is_paired(knob.0));
    if pairs.is_empty() {
        return editor.turn_knobs(slot, knobs);
    }
    let label = format!("Change {}", there.device.name());
    editor.group_for_plugins(&label, |editor| {
        editor.set_knobs(slot, &pairs)?;
        editor.turn_knobs(slot, &others)
    })
}

/// A band, from 1 to 8, that nobody hears: it is off or does nothing, and no curve moves it.
/// `None` if there is none left. One whose numbers somebody has set comes after the others, and
/// last one that is only off: somebody may have switched it off to compare.
fn free_band(project: &Project, slot: &Slot, kind: EqType, channels: EqChannels) -> Option<u16> {
    let number = |id| number(slot, id);
    let usual = |id| Effect::Eq.parameter(id).map_or(0.0, |knob| knob.default);
    let has_curve = |id| project.heard_curve(Automated::Knob(slot.id, id)).is_some();
    let does_nothing = |ids: EqBand| {
        let is_flat = number(ids.gain) == 0.0 && number(ids.range) == 0.0;
        EqType::of(number(ids.kind)).has_gain() && is_flat
    };
    let is_untouched = |ids: EqBand| {
        let mut others = ids.ids().into_iter().filter(|id| *id != ids.on);
        others.all(|id| number(id) == usual(id))
    };
    // Up to 0.2.13, each band had one role and heard both channels, and that is what somebody
    // with that version still hears: a bell is mild on a shelf, but on one of the two cuts it
    // takes most of the sound away. So does a cut on one channel everywhere but on a bell.
    let has_role = |band: &u16| EqType::of(usual(EqBand::of(*band).kind)) == kind;
    let order = match is_narrow(kind, channels) {
        true => vec![3, 4, 5, 6],
        false => (1..=8)
            .filter(has_role)
            .chain([3, 4, 5, 6, 2, 7, 1, 8])
            .collect(),
    };
    let free = order.into_iter().map(EqBand::of).filter(|ids| {
        let is_heard = number(ids.on) != 0.0 && !does_nothing(*ids);
        !is_heard && !ids.ids().into_iter().any(has_curve)
    });
    let last = |ids: &EqBand| match is_untouched(*ids) {
        true => 0,
        false => 1 + u8::from(!does_nothing(*ids)),
    };
    free.min_by_key(last)
        .and_then(|ids| EqBand::number_of(ids.on))
}

/// A cut on one channel.
fn is_narrow(kind: EqType, channels: EqChannels) -> bool {
    kind.is_cut() && channels != EqChannels::Stereo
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
    let band = band.ok_or(EditError::OutOfRange(match is_narrow(kind, channels) {
        true => "a cut on one channel needs one of the bands 3 to 6; turn one off first",
        false => "all bands are in use; turn one off first",
    }))?;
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

/// Set from Sound: listens to a band while the song plays, and then puts its Threshold where the
/// loudest moment moves it by its whole Range, if that moment is not shorter than the Attack.
/// Call [`Self::poll`] after each tick.
pub struct ThresholdFromSound {
    slot: SlotId,
    band: u16,
    alternative: ChangeId,
    loudest: Option<f32>,
    /// Where the song was at the last call, and what has played since the first one, in frames.
    at: f64,
    seeks: u64,
    played: f64,
    grip: Option<Grip>,
    by: Option<AgentEdit>,
}

/// What a band hears, how far that moves it, and the number that the listening would replace. 2 is
/// Amount.
fn grip(session: &Session, slot: SlotId, band: u16) -> Option<Grip> {
    let ids = EqBand::of(band);
    let ids = [
        ids.on,
        ids.kind,
        ids.frequency,
        ids.q,
        ids.channels,
        ids.range,
        ids.threshold,
        2,
    ];
    let knobs = Effect::Eq.parameters().iter();
    Grip::of(session, slot, knobs.filter(|knob| ids.contains(&knob.id)))
}

impl ThresholdFromSound {
    /// Seconds of the song that it listens to.
    pub const SECONDS: u8 = 3;

    /// `band` is from 1 to 8.
    pub fn start(
        session: &Session,
        slot: SlotId,
        band: u16,
        by: Option<AgentEdit>,
    ) -> Result<Self, SessionError> {
        Self::range(session, slot, band)?;
        if !session.transport().playing {
            return Err(SessionError::say("Play the part first."));
        }
        // What it has heard before does not count.
        session.loudest_in_band(slot, band);
        Ok(Self {
            slot,
            band,
            alternative: session.core.editor.alternative(),
            loudest: None,
            at: place(session),
            seeks: session.core.engine.seeks(),
            played: 0.0,
            grip: grip(session, slot, band),
            by,
        })
    }

    /// How far the sound can move the band, or why not. Somebody can change all of it meanwhile.
    fn range(session: &Session, slot: SlotId, band: u16) -> Result<f64, SessionError> {
        let there = session.project().slot(slot);
        let Some(there) = there.filter(|slot| is_eq(slot) && (1..=8).contains(&band)) else {
            return Err(SessionError::say("Choose a band of an EQ."));
        };
        let ids = EqBand::of(band);
        let threshold = Automated::Knob(slot, ids.threshold);
        let why = if there.bypassed {
            Some("The EQ is off. Turn it on first.")
        } else if session.slot_tried() == Some(slot) {
            // It would listen to the one that is tried and write into the one of the song.
            Some("Finish choosing the preset first.")
        } else if number(there, ids.on) == 0.0 {
            Some("The band is off. Turn the band on first.")
        } else if !EqType::of(number(there, ids.kind)).can_move() {
            Some("This band does not follow the sound. Choose a bell or a shelf.")
        } else if session.project().heard_curve(threshold).is_some() {
            Some("A curve moves this Threshold. Delete the curve first.")
        } else if number(there, ids.range) == 0.0 {
            Some("Give the band a Range first.")
        } else {
            None
        };
        if let Some(why) = why {
            return Err(SessionError::say(why));
        }
        let curve = EqCurve::new(|id| number(there, id), SAMPLE_RATE);
        let range = curve.range(usize::from(band - 1));
        if range == 0.0 {
            return Err(SessionError::say(
                "Amount is 0 %, so no band follows the sound. Turn it up first.",
            ));
        }
        Ok(range)
    }

    /// From 0 to 1.
    pub fn progress(&self) -> f32 {
        (self.played / (f64::from(Self::SECONDS) * SAMPLE_RATE)).min(1.0) as f32
    }

    /// The new Threshold in dB, as soon as it has heard enough or the song stands still.
    pub fn poll(&mut self, session: &mut Session) -> Option<Result<f64, SessionError>> {
        if session.core.editor.alternative() != self.alternative {
            return Some(Err(SessionError::say(
                "You switched alternatives while the EQ was listening. Set the Threshold again in this alternative.",
            )));
        }
        let range = match Self::range(session, self.slot, self.band) {
            Ok(range) => range,
            Err(error) => return Some(Err(error)),
        };
        // What it has heard of other settings would be wrong for these.
        if grip(session, self.slot, self.band) != self.grip {
            return Some(Err(SessionError::say(
                "Somebody changed the band while it listened. Set the Threshold again.",
            )));
        }
        let at = place(session);
        let seeks = session.core.engine.seeks();
        // A seek plays nothing between the two positions. A cycle goes back.
        if seeks == self.seeks {
            self.played += (at - self.at).max(0.0);
        }
        self.at = at;
        self.seeks = seeks;
        if let Some(level) = session.loudest_in_band(self.slot, self.band) {
            self.loudest = Some(self.loudest.map_or(level, |loudest| loudest.max(level)));
        }
        if self.progress() < 1.0 && session.transport().playing {
            return None;
        }
        let Some(loudest) = self.loudest else {
            return Some(Err(SessionError::say(
                "The band has heard nothing. Play a part with sound, while the EQ is on and its track is not frozen.",
            )));
        };
        let ids = EqBand::of(self.band);
        let threshold = threshold_for(loudest, range);
        let editor = &mut session.core.editor;
        let label = "Set Threshold from Sound";
        let done = job_edit(editor, self.by.as_ref(), label, |e| {
            e.turn_knobs(self.slot, &[(ids.threshold, Some(threshold))])
        });
        Some(done.map(|()| threshold).map_err(Into::into))
    }
}

fn place(session: &Session) -> f64 {
    session.project().tempo().frames_at(session.playhead())
}

/// Where a band moves by its whole Range at this level: 3:1 behind a soft knee.
fn threshold_for(loudest: f32, range: f64) -> f64 {
    let threshold = f64::from(loudest) - f64::max(6.0, 1.5 * range.abs());
    // Nobody needs more digits than the knob shows.
    let threshold = (threshold * 10.0).round() / 10.0;
    let knob = Effect::Eq.parameter(EqBand::of(1).threshold);
    knob.map_or(threshold, |knob| knob.clamp(threshold))
}
