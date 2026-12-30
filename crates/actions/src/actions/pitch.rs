//! Flex Pitch uses file frames for identity and heard time for the handles.
use super::{Act, Action, action};
use crate::{
    Problem,
    action_context::ActionContext,
    list_numbers::List,
    musical_input::{Length, Pitch, Position, check, length, pitch, position},
    short_ids::Thing,
};
use moss_project_model::{
    Choice, Clip, ClipId, FlexMode, PitchEdit, PitchNote, PitchScale, PitchTarget, Project,
    Recording, Ticks,
};
use moss_project_session::{FileState, Pitches};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};
use std::num::NonZeroUsize;

const GROUP: &str = "Flex Pitch";
pub(super) const ACTIONS: &[Action] = &[
    action::<Correct>(
        "correct_pitch",
        GROUP,
        r#"{"region":"r5","scale":"A minor","strength":85}"#,
    ),
    action::<Set>(
        "set_pitch",
        GROUP,
        r#"{"region":"r5","numbers":[1],"pitch":"D3","vibrato":80}"#,
    ),
    action::<Move>(
        "move_pitch_notes",
        GROUP,
        r#"{"region":"r5","numbers":[1],"by":"12 ticks"}"#,
    ),
    action::<Split>(
        "split_pitch_note",
        GROUP,
        r#"{"region":"r5","number":1,"at":"1.2"}"#,
    ),
    action::<Join>(
        "join_pitch_notes",
        GROUP,
        r#"{"region":"r5","numbers":[1,2]}"#,
    ),
    action::<Reset>("reset_pitch", GROUP, r#"{"region":"r5"}"#),
    action::<Midi>("notes_from_audio", GROUP, r#"{"region":"r5"}"#),
];

pub(crate) fn recording<'a>(
    p: &'a Project,
    c: &Clip,
    region: &str,
) -> Result<&'a Recording, Problem> {
    if c.kind == moss_project_model::TrackKind::Instrument {
        return Err(Problem::new(format!(
            "{region} is MIDI. Use change_notes or transpose, or choose an audio recording for Flex Pitch."
        )));
    }
    if p.track(c.track).and_then(|t| t.flex) != Some(FlexMode::Pitch) {
        return Err(Problem::new(format!(
            "{region}: Use set_strip with flex set to pitch on the recording's track first."
        )));
    }
    if matches!(
        c.chosen.map(|x| x.choice),
        Some(moss_project_model::Choice::Comp(_))
    ) {
        return Err(Problem::new(
            "Give take from read takes to edit a comp, or choose a single take first.",
        ));
    }
    p.recording(c.source)
        .ok_or_else(|| Problem::new("Choose an audio region."))
}

pub(crate) fn waiting(state: FileState) -> Problem {
    match state {
        FileState::Missing | FileState::Downloading(_) => {
            Problem::new("Wait for the recording to arrive or choose another region.")
        }
        FileState::Damaged => Problem::new("Replace the damaged recording."),
        FileState::Unsupported(reason) => Problem::new(reason),
        _ => Problem::early("Moss is still looking for pitch notes in the recording."),
    }
}

pub(crate) fn visible(
    p: &Project,
    c: &Clip,
    mut pitches: Pitches,
) -> Result<Vec<PitchNote>, Problem> {
    let (a, b) = p
        .flex_edges(c)
        .ok_or_else(|| Problem::new("Choose an audio region."))?;
    pitches
        .notes
        .retain(|n| n.to > a.frame as u64 && n.from < b.frame as u64);
    Ok(pitches.notes)
}

pub(crate) fn span(p: &Project, c: &Clip, r: &Recording, n: PitchNote) -> (Ticks, Ticks) {
    let map = p.flex(c.source);
    let tick = |frame| {
        (c.tick_of_frame(r, map.heard_at(frame as f64)).round() as Ticks).clamp(c.start, c.end())
    };
    let (a, b) = (tick(n.from), tick(n.to));
    (a.min(b), a.max(b))
}

pub(crate) fn describe(p: &Project, (a, b): (Ticks, Ticks), i: usize, n: PitchNote) -> Value {
    let key = ((n.cents() + 50).div_euclid(100)).clamp(0, 127);
    let db = |v| f64::from(v) / 10.;
    json!({"number":i+1,"pitch":pitch(key as u8),"cents":n.cents()-100*key,
        "at":position(a,p.bars()),"length":length(b-a,a,p.bars()),"level_db":db(n.level),
        "shift_cents":n.shift,"drift_in":n.drift_in,"drift_out":n.drift_out,
        "vibrato":n.vibrato,"gain_db":db(n.gain),"formant":n.formant})
}

pub(super) struct Selection {
    pub target: PitchTarget,
    pub clip: Clip,
    pub all: Vec<PitchNote>,
    notes: Vec<PitchNote>,
    /// In `all`.
    places: Vec<usize>,
}
pub(super) fn choose(
    s: &mut ActionContext,
    region: &str,
    take: Option<usize>,
    numbers: Option<&[usize]>,
) -> Result<Selection, Problem> {
    let clip = s.region(region)?;
    let choice = if take.is_some() {
        Some(super::takes::choice(s, &clip, take, None)?)
    } else {
        clip.chosen.map(|v| v.choice)
    };
    let take = match choice {
        Some(Choice::Take(id)) => Some(id),
        _ => None,
    };
    let target = PitchTarget(clip.id, take);
    let clip = if let Some(id) = take {
        s.project()
            .take_clip(&clip, id)
            .ok_or_else(|| Problem::new("Choose a visible take or extend the region."))?
    } else {
        clip
    };
    let id = s.name_of(Thing::Region(clip.id));
    let file = recording(s.project(), &clip, &id)?.file;
    let Some(pitches) = (s.pitches)(s.project(), clip.source) else {
        let error = waiting((s.hits)(file).err().unwrap_or(FileState::Ready));
        if error.is_early {
            *s.request_pitch = Some(file);
        }
        return Err(error);
    };
    let all = visible(s.project(), &clip, pitches)?;
    if all.is_empty() {
        return Err(Problem::new(
            "Choose a recording with a clear single-note melody.",
        ));
    }
    let mut notes = vec![];
    let mut places: Vec<_> = (0..all.len()).collect();
    if let Some(numbers) = numbers {
        if numbers.first() == Some(&0) || !numbers.is_sorted_by(|a, b| a < b) {
            return Err(Problem::new(
                "Read pitches again and give increasing note numbers starting at 1.",
            ));
        }
        places = s.numbered(&clip, List::Pitch(take), numbers.iter().copied())?;
        notes.extend(places.iter().map(|&i| all[i]));
        if notes.is_empty() {
            return Err(Problem::new(
                "Choose at least one number from read pitches.",
            ));
        }
    } else {
        notes.clone_from(&all);
    }
    Ok(Selection {
        target,
        clip,
        all,
        notes,
        places,
    })
}

/// Other regions that play this take. They are copies of one folder and change with it.
pub(super) fn copies(s: &ActionContext, target: PitchTarget) -> Vec<ClipId> {
    let p = s.project();
    let folder = p.clip(target.0).and_then(|c| p.takes_of(c));
    let Some((folder, take)) = folder.zip(target.1) else {
        return Vec::new();
    };
    let plays = |c: &&Clip| {
        c.id != target.0
            && c.chosen.is_some_and(|v| v.folder == folder.id)
            && p.sections(c).iter().any(|part| part.take == Some(take))
    };
    p.clips().filter(plays).map(|c| c.id).collect()
}

fn with_copies(s: &mut ActionContext, target: PitchTarget, mut answer: Value) -> Value {
    let copies = copies(s, target);
    if !copies.is_empty() {
        answer["linked_regions"] = json!(s.region_names(&copies));
    }
    answer
}

pub(super) fn scale(name: &str) -> Result<PitchScale, Problem> {
    if let Some(key) = moss_project_model::KeySignature::parse(name) {
        return Ok(key.scale());
    }
    let name = name.trim().to_lowercase();
    if name == "chromatic" {
        return Ok(PitchScale::CHROMATIC);
    }
    let wrong = || Problem::new("Use chromatic or a root and scale such as A minor or Bb major.");
    let (key, mode) = name.split_once(' ').ok_or_else(wrong)?;
    if key.contains(|c: char| c.is_ascii_digit()) {
        return Err(wrong());
    }
    let root = Pitch::Name(format!("{key}3")).read().map_err(|_| wrong())? % 12;
    let intervals = match mode.trim() {
        "major" => PitchScale::MAJOR,
        "minor" => PitchScale::MINOR,
        _ => return Err(wrong()),
    };
    Ok(PitchScale { root, intervals })
}

/// The scale that holds at this time, because somebody has set the key of the song there,
/// and its name as [`scale`] reads it.
pub(super) fn scale_at(p: &Project, at: Ticks) -> Option<(PitchScale, String)> {
    let key = p.keys().chosen_at(at)?;
    let mode = if key.is_minor() { "minor" } else { "major" };
    Some((key.scale(), format!("{} {mode}", key.tonic())))
}

/// The one key of the song in which all of these regions play.
pub(super) fn key_over(p: &Project, clips: &[Clip]) -> Result<(PitchScale, String), Problem> {
    let from = clips.iter().map(|c| c.start).min().unwrap_or_default();
    let to = clips.iter().map(|c| c.repeats_until).max();
    let (scale, name) = scale_at(p, from).ok_or_else(|| {
        Problem::new("Give a scale such as C major. Nobody has set the key of the song there.")
    })?;
    let mut later = p.keys().chosen().filter(|&(at, _)| Some(at) < to);
    if let Some((at, _)) =
        later.find(|&(at, _)| at > from && scale_at(p, at).is_none_or(|(_, n)| n != name))
    {
        return Err(Problem::new(format!(
            "The key changes at {}. Give a scale, or transpose the regions of each key by themselves.",
            position(at, p.bars())
        )));
    }
    Ok((scale, name))
}

/// Notes are kept as they were sung, and heard as their region transposes them.
pub(super) fn as_sung(scale: PitchScale, c: &Clip) -> PitchScale {
    let root = i32::from(scale.root) - i32::from(c.transpose);
    PitchScale {
        root: root.rem_euclid(12) as u8,
        ..scale
    }
}

/// Correct a recording to a scale in Flex Pitch. First use set_strip with flex pitch.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Correct {
    region: String,
    /// Take number from read takes. Leaves the playing choice unchanged.
    #[schemars(range(min = 1))]
    take: Option<usize>,
    /// Increasing numbers from read pitches, or omit for all visible notes.
    #[schemars(with = "Option<Vec<NonZeroUsize>>")]
    #[schemars(length(min = 1))]
    numbers: Option<Vec<usize>>,
    /// Chromatic, A minor, D major, Bb minor, etc. Defaults to the key of the song there.
    scale: Option<String>,
    /// Percent towards the nearest note of the scale. Defaults to 100.
    #[schemars(range(min = 0, max = 100))]
    strength: Option<f64>,
}
impl Act for Correct {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let wanted = self.scale.as_deref().map(scale).transpose()?;
        let strength = check(self.strength.unwrap_or(100.), 0., 100., "strength")? / 100.;
        let unknown = |at: &str| {
            Problem::new(format!(
                "Give a scale such as A minor, or chromatic. Nobody has set the key of the song{at}."
            ))
        };
        // Before the recording is looked through.
        if wanted.is_none() && s.project().keys().chosen().all(|(_, key)| key.is_none()) {
            return Err(unknown(""));
        }
        let q = choose(s, &self.region, self.take, self.numbers.as_deref())?;
        let mut answer = json!({"notes":q.notes.len(),"strength":strength*100.});
        let mut parts: Vec<(PitchScale, String, Vec<PitchNote>)> = Vec::new();
        if let (Some(scale), Some(name)) = (wanted, self.scale) {
            parts.push((scale, name, q.notes));
        } else {
            // Each note by the key in its middle, because singers are early and late.
            let p = s.project();
            let r = recording(p, &q.clip, &self.region)?;
            for &note in &q.notes {
                let (a, b) = span(p, &q.clip, r, note);
                let at = a + (b - a) / 2;
                let (scale, name) = scale_at(p, at)
                    .ok_or_else(|| unknown(&format!(" at {}", position(at, p.bars()))))?;
                match parts.iter_mut().find(|(_, other, _)| *other == name) {
                    Some((.., notes)) => notes.push(note),
                    None => parts.push((scale, name, vec![note])),
                }
            }
            answer["scale_from"] = json!("key of the song");
        }
        for (scale, _, notes) in &parts {
            let scale = as_sung(*scale, &q.clip);
            s.editor.correct_pitch(q.target, notes, scale, strength)?;
        }
        let names = parts.into_iter().map(|(_, name, _)| name);
        answer["scale"] = json!(names.collect::<Vec<_>>().join(", "));
        Ok(with_copies(s, q.target, answer))
    }
}

/// Tune selected Flex Pitch notes. Pitch edits are before region transposition. Drift and formant use cents (-1200 to 1200).
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Set {
    region: String,
    /// Take number from read takes. Leaves the playing choice unchanged.
    #[schemars(range(min = 1))]
    take: Option<usize>,
    /// Increasing note numbers from read pitches.
    #[schemars(with = "Vec<NonZeroUsize>")]
    #[schemars(length(min = 1))]
    numbers: Vec<usize>,
    /// Absolute target pitch, e.g. F#3. Omit when giving shift_cents.
    pitch: Option<Pitch>,
    /// Absolute shift from the recording, -2400 to 2400 cents.
    #[schemars(range(min = -2400, max = 2400))]
    shift_cents: Option<i32>,
    #[schemars(range(min = -1200, max = 1200))]
    drift_in: Option<i32>,
    #[schemars(range(min = -1200, max = 1200))]
    drift_out: Option<i32>,
    /// Percent, 0 to 400. Original is 100.
    #[schemars(range(min = 0, max = 400))]
    vibrato: Option<i32>,
    /// -60 to 12 dB in tenths.
    #[schemars(range(min = -60, max = 12))]
    gain_db: Option<f64>,
    #[schemars(range(min = -1200, max = 1200))]
    formant: Option<i32>,
}
impl Act for Set {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let key = self.pitch.map(|v| v.read()).transpose()?;
        if key.is_some() && self.shift_cents.is_some() {
            return Err(Problem::new("Choose pitch or shift_cents."));
        }
        let mut edit = PitchEdit {
            shift: self.shift_cents,
            drift_in: self.drift_in,
            drift_out: self.drift_out,
            vibrato: self.vibrato,
            gain: self
                .gain_db
                .map(|db| check(db, -60., 12., "gain_db").map(|v| (v * 10.).round() as i32))
                .transpose()?,
            formant: self.formant,
        };
        if key.is_none() && edit == PitchEdit::default() {
            return Err(Problem::new(
                "Give a pitch, shift_cents, drift_in, drift_out, vibrato, gain_db or formant.",
            ));
        }
        let q = choose(s, &self.region, self.take, Some(&self.numbers))?;
        if let Some(key) = key {
            for &note in &q.notes {
                edit.shift = Some(i32::from(key) * 100 - note.heard);
                s.editor.tune_notes(q.target, &[note], edit)?;
            }
        } else {
            s.editor.tune_notes(q.target, &q.notes, edit)?;
        }
        Ok(with_copies(s, q.target, json!({"notes":q.notes.len()})))
    }
}

/// Move Flex Pitch notes by a signed length or set the position and duration of one note.
/// Extend a trimmed region before moving a hidden note edge.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Move {
    region: String,
    /// Take number from read takes. Leaves the playing choice unchanged.
    #[schemars(range(min = 1))]
    take: Option<usize>,
    /// Increasing note numbers from read pitches.
    #[schemars(with = "Vec<NonZeroUsize>")]
    #[schemars(length(min = 1))]
    numbers: Vec<usize>,
    /// Signed length such as "-12 ticks". Omit when giving at.
    by: Option<Length>,
    at: Option<Position>,
    length: Option<Length>,
}
impl Act for Move {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let q = choose(s, &self.region, self.take, Some(&self.numbers))?;
        let c = &q.clip;
        let r = recording(s.project(), c, &self.region)?;
        let (a, b) = span(s.project(), c, r, q.notes[0]);
        let start = match (self.by, self.at) {
            (Some(l), None) => a + l.read_signed(a, s.project())?,
            (None, Some(at)) if q.notes.len() == 1 => at.read(s.bars())?,
            (None, None) if self.length.is_some() => a,
            _ => {
                return Err(Problem::new(
                    "Give by for several notes, or at and/or length for one.",
                ));
            }
        };
        if start < c.start || start >= c.end() || self.length.is_some() && q.notes.len() != 1 {
            return Err(Problem::new(
                "Move within the region. Stretch one note at a time.",
            ));
        }
        let frame = |t| super::flex_markers::frame_at(c, r, t);
        let left = frame(start) - frame(a);
        let right = if let Some(l) = self.length {
            let end = start + l.read(start, s.project())?;
            if end > c.end() {
                return Err(Problem::new("End the note inside the region."));
            }
            frame(end) - frame(b)
        } else {
            left
        };
        let (left, right) = if c.reversed {
            (right, left)
        } else {
            (left, right)
        };
        let region = s.name_of(Thing::Region(c.id));
        let (first, last) = s.project().flex_edges(c).ok_or_else(|| {
            Problem::new(format!(
                "{region}: choose an audio region with Flex Pitch notes."
            ))
        })?;
        // A window drag can hold a hidden edge still. A requested move must move both ends.
        if let Some(i) = q.notes.iter().position(|n| {
            (left != 0 && (n.from as i64) < first.frame) || (right != 0 && n.to as i64 > last.frame)
        }) {
            return Err(Problem::new(format!(
                "{region} note {} has an edge hidden by the trim. Extend the region to show the whole note before moving it.",
                self.numbers[i]
            )));
        }
        if q.target.1.is_none() {
            s.partners(c.id)?;
        }
        let before = super::timing::FlexChanges::pitch(s, c);
        s.editor
            .move_pitch_notes(q.target, &q.notes, &q.all, left, right)
            .map_err(|e| Problem::new(format!("{region} notes {:?}: {e}", self.numbers)))?;
        let mut answer = json!({"notes":if left==0 && right==0 {0} else {q.notes.len()}});
        before.report(s, &mut answer);
        Ok(answer)
    }
}

/// Cut a Flex Pitch note into two at a song position inside it.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Split {
    region: String,
    /// Take number from read takes. Leaves the playing choice unchanged.
    #[schemars(range(min = 1))]
    take: Option<usize>,
    #[schemars(with = "NonZeroUsize")]
    number: usize,
    at: Position,
}
impl Act for Split {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let q = choose(s, &self.region, self.take, Some(&[self.number]))?;
        let c = &q.clip;
        let at = self.at.read(s.bars())?;
        let r = recording(s.project(), c, &self.region)?;
        let (from, to) = span(s.project(), c, r, q.notes[0]);
        if at <= from || at >= to {
            let [from, to] = [from, to].map(|at| position(at, s.bars()));
            return Err(Problem::new(format!(
                "Cut inside the note, between {from} and {to}."
            )));
        }
        let heard = c.frame_of_tick(r, at as f64);
        let frame = s.project().flex(c.source).frame_at(heard).round() as u64;
        s.editor.split_pitch_note(q.target, q.notes[0], frame)?;
        let halves = s.tell(
            c.id,
            List::Pitch(q.target.1),
            &[q.places[0], q.places[0] + 1],
        )?;
        Ok(with_copies(s, q.target, json!({"notes":halves})))
    }
}

/// Join adjacent Flex Pitch notes. Keep the pitch and settings of the first.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Join {
    region: String,
    /// Take number from read takes. Leaves the playing choice unchanged.
    #[schemars(range(min = 1))]
    take: Option<usize>,
    #[schemars(with = "Vec<NonZeroUsize>")]
    #[schemars(length(min = 2))]
    numbers: Vec<usize>,
}
impl Act for Join {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let q = choose(s, &self.region, self.take, Some(&self.numbers))?;
        if q.places.windows(2).any(|w| w[1] != w[0] + 1) {
            return Err(Problem::new(
                "Choose consecutive numbers from read pitches.",
            ));
        }
        s.editor.join_pitch_notes(q.target, &q.notes)?;
        let joined = s.tell(q.clip.id, List::Pitch(q.target.1), &q.places[..1])?;
        Ok(with_copies(s, q.target, json!({"number":joined.first()})))
    }
}

/// Restore recorded pitches. Select both halves to undo a split. A remaining split is reported as split_kept.
/// Use reset_flex separately for timing.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Reset {
    region: String,
    /// Take number from read takes. Leaves the playing choice unchanged.
    #[schemars(range(min = 1))]
    take: Option<usize>,
    /// Increasing numbers from read pitches. Omit for all visible notes.
    #[schemars(with = "Option<Vec<NonZeroUsize>>")]
    #[schemars(length(min = 1))]
    numbers: Option<Vec<usize>>,
}
impl Act for Reset {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let q = choose(s, &self.region, self.take, self.numbers.as_deref())?;
        s.editor.reset_pitch(q.target, &q.notes)?;
        // A saved half still divides the original analysis at its edge.
        let p = s.project();
        let c = p
            .clip(q.clip.id)
            .ok_or_else(|| Problem::new("Read pitches again."))?;
        let source = q
            .target
            .1
            .and_then(|id| p.takes_of(c)?.take(id))
            .map_or(c.source, |t| t.source);
        let kept = s.editor.pitch_split_remains(source, &q.notes);
        let answer = json!({"notes":q.notes.len(),"split_kept":kept});
        Ok(with_copies(s, q.target, answer))
    }
}

/// Convert a Flex Pitch melody into an editable MIDI region, keeping the audio.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Midi {
    region: String,
    /// Take number from read takes. Leaves the playing choice unchanged.
    #[schemars(range(min = 1))]
    take: Option<usize>,
    /// Increasing numbers from read pitches. Omit for all visible notes.
    #[schemars(with = "Option<Vec<NonZeroUsize>>")]
    #[schemars(length(min = 1))]
    numbers: Option<Vec<usize>>,
    /// Existing instrument track. Omit for a new Synth track.
    track: Option<crate::action_context::TrackRef>,
    r#as: Option<String>,
}
impl Act for Midi {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let q = choose(s, &self.region, self.take, self.numbers.as_deref())?;
        let track = self.track.map(|t| s.track(&t).map(|t| t.id)).transpose()?;
        let id = s.editor.notes_from_audio(q.target, &q.notes, track)?;
        let track = s
            .project()
            .clip(id)
            .ok_or_else(|| Problem::new("Choose another recording."))?
            .track;
        Ok(
            json!({"track":s.name_of(Thing::Track(track)),"region":s.made(Thing::Region(id),self.r#as.as_deref())?,"notes":q.notes.len()}),
        )
    }
}
