//! Brings back values that somebody else has replaced at the same moment, see
//! [`super::overwritten`]. That is a new edit like any other, so everybody gets it, and it can be
//! undone.

use super::overwritten::start_at;
use super::*;
use crate::{ClipTarget, TICKS_PER_SHOWN_TICK, TrackId};

/// A value of mine, and the one of somebody else that stands there instead.
#[derive(Clone, Debug, PartialEq)]
pub struct LostValue {
    object: ObjectId,
    field: Field,
    mine: Value,
    theirs: Value,
    /// Whether the region played backwards with each of them. That says what its place means.
    reversed: [bool; 2],
}

/// What to do with one of them.
enum Back {
    Place(ClipTarget),
    Gain(ClipId, f64),
    Volume(TrackId, f64),
    Pan(TrackId, f64),
    Mute(TrackId, bool),
}

impl LostValue {
    pub(super) fn new(
        (object, field): (ObjectId, Field),
        mine: &Value,
        theirs: &Value,
        reversed: [bool; 2],
    ) -> Self {
        Self {
            object,
            field,
            mine: mine.clone(),
            theirs: theirs.clone(),
            reversed,
        }
    }
}

impl Editor {
    /// Nothing if one of them cannot come back, because the message counts all of them.
    pub(super) fn all_that_come_back(&self, lost: Vec<LostValue>) -> Vec<LostValue> {
        match lost.iter().all(|lost| self.back(lost).is_some()) {
            true => lost,
            false => Vec::new(),
        }
    }

    /// Whether the values that have replaced these are all still there, so that
    /// [`Self::use_mine`] does what the message about them says.
    pub fn is_replaced(&self, lost: &[LostValue]) -> bool {
        !lost.is_empty() && lost.iter().all(|lost| self.back(lost).is_some())
    }

    /// Writes them again, in one step.
    pub fn use_mine(&mut self, lost: &[LostValue]) -> Result<(), EditError> {
        let back: Option<Vec<_>> = lost.iter().map(|lost| self.back(lost)).collect();
        // The button was drawn before the last change came.
        let back = back.ok_or(EditError::Impossible(
            "this has changed again since, so look at what is there now",
        ))?;
        let (mut places, mut gains) = (Vec::new(), BTreeMap::new());
        let mut strips = Vec::new();
        for back in back {
            match back {
                Back::Place(target) => places.push(target),
                Back::Gain(clip, db) => drop(gains.insert(clip, db)),
                back => strips.push(back),
            }
        }
        let is_mixer = places.is_empty() && gains.is_empty();
        let steps = strips.len() + usize::from(!places.is_empty()) + usize::from(!gains.is_empty());
        let write = |editor: &mut Self| {
            for back in strips {
                match back {
                    Back::Volume(track, db) => editor.set_volume(track, db)?,
                    Back::Pan(track, pan) => editor.set_pan(track, pan)?,
                    Back::Mute(track, muted) => editor.mute_tracks(&[track], muted)?,
                    Back::Place(_) | Back::Gain(..) => {}
                }
            }
            // Regions that were dragged together keep their order.
            if !places.is_empty() {
                editor.move_clips(&places)?;
            }
            if !gains.is_empty() {
                editor.set_clip_gains(&gains)?;
            }
            Ok(())
        };
        match (steps, is_mixer) {
            // It says in the history what it does, such as “Move Region”.
            (1, _) => write(self),
            (_, true) => self.edit(ChangeKind::Mixer, "Use Mine", write),
            (_, false) => self.edit(ChangeKind::Edit, "Use Mine", write),
        }
    }

    /// None if something else is there by now, if the region or a track is gone, or if there is
    /// no button for such a value.
    fn back(&self, lost: &LostValue) -> Option<Back> {
        let now = self.document.value(lost.object, lost.field);
        // The value that was never written is the one it has at first.
        let number = |value: &Value| match value {
            Value::Number(number) => Some(*number),
            Value::Unset => Some(0.0),
            _ => None,
        };
        if let Some(clip) = self.project.clip(ClipId(lost.object)) {
            return match (lost.field, &lost.mine, &lost.theirs, now) {
                (
                    Field::PLACEMENT,
                    Value::Placement(mine),
                    Value::Placement(theirs),
                    Value::Placement(now),
                ) => {
                    // Whoever has trimmed it since or turned it round has said its place anew,
                    // and it still lies there. Edges are rounded.
                    let [was_mine, was_theirs] = lost.reversed;
                    let by = clip.start - start_at(clip, theirs, was_theirs);
                    let is_there = now.track == theirs.track && by.abs() < TICKS_PER_SHOWN_TICK;
                    let target = ClipTarget {
                        clip: clip.id,
                        track: mine.track,
                        start: start_at(clip, mine, was_mine),
                    };
                    (is_there && self.project.track(mine.track).is_some())
                        .then_some(Back::Place(target))
                }
                (Field::GAIN, mine, theirs, now) if now == theirs => {
                    Some(Back::Gain(clip.id, number(mine)?))
                }
                _ => None,
            };
        }
        let track = TrackId(lost.object);
        self.project.track(track)?;
        if *now != lost.theirs {
            return None;
        }
        match (lost.field, &lost.mine) {
            (Field::VOLUME, mine) => Some(Back::Volume(track, number(mine)?)),
            (Field::PAN, mine) => Some(Back::Pan(track, number(mine)?)),
            (Field::MUTED, Value::Flag(muted)) => Some(Back::Mute(track, *muted)),
            (Field::MUTED, Value::Unset) => Some(Back::Mute(track, false)),
            _ => None,
        }
    }
}
