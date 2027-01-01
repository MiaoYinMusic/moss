//! Match Loudness: a Compressor listens to the song and finds the Makeup Gain with which its track
//! is as loud as without it.

use moss_effects::{Effect, Parameter, Piece, matching_makeup};
use moss_project_model::{Automated, ChangeId, Curve, EditError, SlotId, TrackId};

use crate::effects::effect_of;
use crate::session::job_edit;
use crate::{AgentEdit, SAMPLE_RATE, Session, SessionError};

/// The numbers of the knobs that it reads and writes.
const MAKEUP: u16 = 6;
const AUTO_GAIN: u16 = 7;
const MIX: u16 = 8;
/// These change only what is played of it.
const LISTEN: u16 = 23;
const DELTA: u16 = 28;

/// Listens while the song plays, then sets Makeup Gain and turns Auto Gain off, in one step. Call
/// [`Self::poll`] after each tick.
pub struct MatchLoudness {
    slot: SlotId,
    alternative: ChangeId,
    grip: Option<Grip>,
    pieces: Vec<Piece>,
    seen: u64,
    /// Where the song was at the last call, and what has played since the first one, in frames.
    at: f64,
    seeks: u64,
    played: f64,
    by: Option<AgentEdit>,
}

/// What decides how far an effect moves the sound and which sound it hears.
#[derive(PartialEq)]
pub(crate) struct Grip {
    knobs: Vec<(f64, Option<Curve>)>,
    side_chain: Option<TrackId>,
    track: TrackId,
    bypassed: bool,
}

impl Grip {
    pub(crate) fn of<'a>(
        session: &Session,
        slot: SlotId,
        knobs: impl Iterator<Item = &'a Parameter>,
    ) -> Option<Self> {
        let project = session.project();
        let there = project.slot(slot)?;
        let knobs = knobs.map(|knob| {
            // Also a knob in a hand and a preset that somebody tries.
            let value = session.setting(slot, knob.id).unwrap_or(knob.default);
            let curve = project.heard_curve(Automated::Knob(slot, knob.id));
            (value, curve.cloned())
        });
        Some(Self {
            knobs: knobs.collect(),
            side_chain: there.side_chain,
            track: there.track,
            bypassed: there.bypassed,
        })
    }
}

fn grip(session: &Session, slot: SlotId) -> Option<Grip> {
    let knobs = Effect::Compressor.parameters().iter();
    let knobs = knobs.filter(|k| ![MAKEUP, AUTO_GAIN, MIX, LISTEN, DELTA].contains(&k.id));
    Grip::of(session, slot, knobs)
}

impl MatchLoudness {
    /// Of the song, that it listens to.
    pub const SECONDS: u8 = 5;

    pub fn start(
        session: &Session,
        slot: SlotId,
        by: Option<AgentEdit>,
    ) -> Result<Self, SessionError> {
        check(session, slot)?;
        if !session.transport().playing {
            return Err(SessionError::say("Play the part first."));
        }
        let mut matching = Self {
            slot,
            alternative: session.editor().alternative(),
            grip: grip(session, slot),
            pieces: Vec::new(),
            seen: 0,
            at: place(session),
            seeks: session.core.engine.seeks(),
            played: 0.0,
            by,
        };
        // What it has heard before does not count.
        matching.listen(session);
        matching.pieces.clear();
        Ok(matching)
    }

    fn listen(&mut self, session: &Session) {
        if let Some(controls) = session.sounds.controls(self.slot) {
            self.seen = controls.pieces(self.seen, &mut self.pieces);
        }
    }

    /// From 0 to 1.
    pub fn progress(&self) -> f32 {
        (self.played / (f64::from(Self::SECONDS) * SAMPLE_RATE)).min(1.0) as f32
    }

    /// The new Makeup Gain in dB, as soon as it has heard enough or the song stands still.
    pub fn poll(&mut self, session: &mut Session) -> Option<Result<f64, SessionError>> {
        if session.editor().alternative() != self.alternative {
            return Some(Err(SessionError::say(
                "Another alternative was opened while the Compressor listened. Match the loudness again.",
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
        // A number for the knobs of before and those of now together would be right for neither.
        // Somebody who removes it can take that back.
        let now = grip(session, self.slot);
        if now.is_some() && now != self.grip {
            return Some(Err(SessionError::say(
                "Somebody changed the Compressor while it listened. Match the loudness again.",
            )));
        }
        self.listen(session);
        if self.progress() < 1.0 && session.transport().playing {
            return None;
        }
        // What a hand holds is not in the song yet.
        let knobs = Effect::Compressor.parameters().iter();
        let mut knobs = knobs.map(|knob| Automated::Knob(self.slot, knob.id));
        if knobs.any(|knob| session.is_held(knob)) {
            return None;
        }
        Some(self.finish(session))
    }

    fn finish(&self, session: &mut Session) -> Result<f64, SessionError> {
        // Somebody may have changed the song meanwhile.
        let mix = check(session, self.slot)?;
        let makeup = matching_makeup(&self.pieces, mix * 0.01).ok_or_else(|| {
            SessionError::say(
                "The Compressor has heard nothing. Play a part with sound, while it is on and its track is not frozen.",
            )
        })?;
        // Nobody needs more digits than the knob shows.
        let makeup = (makeup * 10.0).round() / 10.0;
        let knob = Effect::Compressor.parameter(MAKEUP);
        if knob.is_some_and(|knob| knob.clamp(makeup) != makeup) {
            return Err(SessionError::say(
                "Makeup Gain ends at 24 dB, and this takes more. Raise Threshold or lower Ratio.",
            ));
        }
        let knobs = [(MAKEUP, Some(makeup)), (AUTO_GAIN, Some(0.0))];
        let editor = &mut session.core.editor;
        job_edit(editor, self.by.as_ref(), "Match Loudness", |e| {
            e.turn_knobs(self.slot, &knobs)
        })?;
        Ok(makeup)
    }
}

fn place(session: &Session) -> f64 {
    session.project().tempo().frames_at(session.playhead())
}

/// The Mix in percent, if a single Makeup Gain can do it.
fn check(session: &Session, slot: SlotId) -> Result<f64, SessionError> {
    let project = session.project();
    let there = project.slot(slot).ok_or(EditError::NoSuchSlot(slot))?;
    if there.device.built_in().and_then(effect_of) != Some(Effect::Compressor) {
        return Err(SessionError::say("Choose a Compressor."));
    }
    // It would hear nothing.
    if there.bypassed {
        return Err(SessionError::say("Turn the Compressor on first."));
    }
    // The number would be for that one, and go into the song without it.
    if session.slot_tried() == Some(slot) {
        return Err(SessionError::say("Finish choosing the preset first."));
    }
    let moved = |id| {
        let knob = Automated::Knob(slot, id);
        // A hand can have let go already, and its curve still grows until the song stops.
        project.heard_curve(knob).is_some() || session.is_writing(knob)
    };
    if [MAKEUP, AUTO_GAIN, MIX].into_iter().any(moved) {
        return Err(SessionError::say(
            "A curve moves Makeup Gain, Auto Gain or Mix, so no single number can match the loudness.",
        ));
    }
    let mix = there.knobs.get(&MIX).copied().unwrap_or(100.0);
    if mix <= 0.0 {
        return Err(SessionError::say(
            "Raise Mix first. At 0 % the Compressor does nothing.",
        ));
    }
    Ok(mix)
}
