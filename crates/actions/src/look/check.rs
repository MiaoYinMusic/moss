//! What a careful arranger looks for before a song is handed over. Agents read a
//! whole song again and again only to find this, and pay for every note of it.
//!
//! Notes are taken as they are played: in every pass of a loop, cut where their
//! region ends, going on over a split, and ended by the next stroke on their key.
//! The sustain pedal and the release of a sound are not considered.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::sync::Arc;

use moss_model::{
    Automated, Clip, ClipId, Device, MIN_VOLUME_DB, Note, Project, SAMPLE_RATE, SourceId, Step,
    TICKS_PER_QUARTER, Tap, Ticks, TrackId, TrackKind,
};
use moss_session::{FileState, Instrument, RegionSound, Session, SlotStatus};
use serde_json::{Value, json};

use crate::Problem;
use crate::names::{Names, Thing};
use crate::numbers::{List, Row, Told};
use crate::words::{Position, length, pitch, position};

/// Entries of one list.
const SHOWN: usize = 50;
/// Leave room for small timing differences at a cut or repeated key.
const SIXTY_FOURTH: Ticks = TICKS_PER_QUARTER / 16;

pub(super) fn read(
    s: &Session,
    names: &mut Names,
    q: &super::Query,
    told: &mut Told,
) -> Result<Value, Problem> {
    let p = s.project();
    let tick = |at: &Option<Position>, other| at.as_ref().map_or(Ok(other), |at| at.read(p.bars()));
    let from = tick(&q.from, 0)?;
    let to = tick(&q.to, p.end().max(from + 1))?;
    if from >= to {
        return Err(Problem::new("Choose a from before to."));
    }
    let mut report = Report {
        s,
        p,
        names,
        told,
        range: from..to,
        answer: json!({}),
        remarks: Vec::new(),
    };
    report.empty_regions();
    report.overlaps();
    report.cut_by_sections();
    report.out_of_step();
    let silent = report.not_heard();
    report.unheard_effects();
    report.notes(&silent);
    Ok(report.finish())
}

/// Use the same rows for a check and for an edit that separates microphones.
pub(crate) fn microphones(
    p: &Project,
    names: &mut Names,
    found: impl Iterator<Item = moss_model::OutOfStep>,
) -> Option<Value> {
    let mut found = found.peekable();
    found.peek()?;
    let rows: Vec<_> = found
        .by_ref()
        .take(SHOWN)
        .map(|o| {
            let what = match o.what {
                Step::Take => "take",
                Step::Markers => "markers",
                Step::FlexMode => "flex",
                Step::Timing => "timing",
                Step::Crossfade => "crossfade",
            };
            let [a, b] = o.clips.map(|id| names.of(Thing::Region(id)));
            let ms = o.ms.map(|ms| (ms * 10.).round() / 10.);
            json!([a, b, what, position(o.at, p.bars()), ms])
        })
        .collect();
    let mut list = json!({"columns":["region", "other", "what", "at", "apart_ms"], "rows":rows});
    let more = found.count();
    if more != 0 {
        list["more"] = json!(more);
    }
    Some(list)
}

/// The answer while it grows, and what every list needs.
struct Report<'a> {
    s: &'a Session,
    p: &'a Project,
    names: &'a mut Names,
    told: &'a mut Told,
    range: Range<Ticks>,
    answer: Value,
    remarks: Vec<String>,
}

impl<'a> Report<'a> {
    fn at(&self, tick: Ticks) -> String {
        position(tick, self.p.bars())
    }

    fn long(&self, ticks: Ticks, from: Ticks) -> String {
        length(ticks, from, self.p.bars())
    }

    fn track(&mut self, id: TrackId) -> String {
        self.names.of(Thing::Track(id))
    }

    fn region(&mut self, id: ClipId) -> String {
        self.names.of(Thing::Region(id))
    }

    /// The number of a note in `read region`. A note that begins in front of its region
    /// has none.
    fn number(&mut self, v: &Voice) -> Option<usize> {
        let shown = v.clip.source_start..v.clip.source_end;
        let first = (self.p.notes(v.clip.source)).partition_point(|n| n.start < shown.start);
        let number = (shown.contains(&v.note.start)).then(|| v.index - first + 1)?;
        let row = Row::Id(v.note.id.into());
        self.told.some(v.clip.id, List::Note, [(number, row)]);
        Some(number)
    }

    fn touches(&self, c: &Clip) -> bool {
        c.start < self.range.end && c.repeats_until > self.range.start
    }

    /// Adds a list in the order of time, so that a later `from` shows the rest. One
    /// that is empty is left out.
    fn list<T>(
        &mut self,
        key: &str,
        columns: &[&str],
        mut found: Vec<(Ticks, T)>,
        mut row: impl FnMut(&mut Self, Ticks, T) -> Value,
    ) {
        if found.is_empty() {
            return;
        }
        found.sort_by_key(|f| f.0);
        let more = found.len().saturating_sub(SHOWN);
        let rows: Vec<_> = (found.into_iter().take(SHOWN))
            .map(|(at, f)| row(self, at, f))
            .collect();
        self.answer[key] = json!({"columns":columns, "rows":rows});
        if more > 0 {
            self.answer[key]["more"] = json!(more);
        }
    }

    fn finish(mut self) -> Value {
        let rows: usize = self
            .answer
            .as_object()
            .into_iter()
            .flat_map(|o| o.values())
            .filter_map(|list| list["rows"].as_array())
            .map(Vec::len)
            .sum();
        if rows <= 5 {
            let nothing = if rows == 0 { "Nothing found. " } else { "" };
            self.remarks.push(format!(
                "{nothing}Clashes under 1/3 beat or 200 ms are omitted."
            ));
        }
        self.answer["range"] = json!([self.at(self.range.start), self.at(self.range.end)]);
        if !self.remarks.is_empty() {
            self.answer["remarks"] = json!(self.remarks);
        }
        self.answer
    }

    // ---- regions ------------------------------------------------------------

    fn empty_regions(&mut self) {
        for (key, muted) in [("empty_regions", false), ("empty_muted_regions", true)] {
            let found = (self.p.clips())
                .filter(|c| c.kind == TrackKind::Instrument && c.muted == muted && self.touches(c))
                .filter(|c| !has_notes(self.p, c))
                .map(|c| (c.start, c))
                .collect();
            let columns = ["region", "at", "controllers"];
            self.list(key, &columns, found, |r, start, c| {
                let shown = c.source_start..c.source_end;
                let controls = r.p.controls(c.source);
                let controls = controls.iter().filter(|c| shown.contains(&c.tick)).count();
                json!([r.region(c.id), r.at(start), controls])
            });
        }
    }

    /// Regions that lie over each other on a track. Of recordings the upper one is
    /// heard. A muted one disturbs nobody.
    fn overlaps(&mut self) {
        let mut clips: Vec<_> = self.p.clips().filter(|c| !c.muted).collect();
        clips.sort_by_key(|c| (c.track, c.start, c.id));
        let mut found = Vec::new();
        let mut open = Vec::<&Clip>::new();
        for c in clips {
            open.retain(|o| o.track == c.track && o.repeats_until > c.start);
            for o in &open {
                let end = o.repeats_until.min(c.repeats_until);
                if c.start < self.range.end && end > self.range.start {
                    let pair = match c.height() > o.height() {
                        true => (c.id, o.id, end),
                        false => (o.id, c.id, end),
                    };
                    found.push((c.start, pair));
                }
            }
            open.push(c);
        }
        let columns = ["region", "over", "from", "to"];
        self.list("overlaps", &columns, found, |r, from, (c, under, end)| {
            json!([r.region(c), r.region(under), r.at(from), r.at(end)])
        });
    }

    fn cut_by_sections(&mut self) {
        let sections = self.p.song_sections();
        let mut found = Vec::new();
        for section in sections {
            let end = section.start + section.length;
            // The next section begins where this one ends, and is told instead.
            let next = sections.iter().any(|s| s.start == end);
            let edges = [Some(section.start), (!next).then_some(end)];
            for edge in edges.into_iter().flatten() {
                if !self.range.contains(&edge) {
                    continue;
                }
                // A loop may begin again there.
                let cut = self.p.clips().filter(|c| {
                    let offset = (edge - c.start).rem_euclid(c.length.max(1));
                    !c.muted
                        && c.start < edge
                        && c.repeats_until - edge >= SIXTY_FOURTH
                        && offset.min(c.length - offset) >= SIXTY_FOURTH
                });
                found.extend(cut.map(|c| (edge, (section.id, c.id))));
            }
        }
        let columns = ["at", "section", "region"];
        self.list("cut_by_sections", &columns, found, |r, edge, (a, c)| {
            json!([r.at(edge), r.names.of(Thing::Section(a)), r.region(c)])
        });
    }

    /// Microphones of one performance that Quantize Locked should keep together, but
    /// that were edited without it.
    fn out_of_step(&mut self) {
        let found = self.s.editor().out_of_step();
        let found = found.into_iter().filter(|o| self.range.contains(&o.at));
        if let Some(rows) = microphones(self.p, self.names, found) {
            self.answer["out_of_step"] = rows;
        }
    }

    // ---- what is silent -------------------------------------------------------

    /// List files separately because a missing layer need not silence a whole instrument.
    fn unavailable_audio(&mut self) -> BTreeMap<ClipId, String> {
        let mut silent = BTreeMap::new();
        let mut files = BTreeMap::new();
        for c in self.p.clips().filter(|c| self.touches(c)) {
            for audio in self.s.unavailable_audio(c, self.range.clone()) {
                if audio.kind != "sample" {
                    let here = match audio.state {
                        FileState::Missing => " here",
                        _ => "",
                    };
                    let why = format!("{} {}{here}", audio.kind, audio.state_name());
                    silent.insert(c.id, why);
                }
                let (_, regions) = files
                    .entry((c.track, audio.file))
                    .or_insert_with(|| (audio, Vec::new()));
                regions.push((c.start, c.id));
            }
        }
        let files = files
            .into_iter()
            .map(|((track, _), (audio, mut regions))| {
                regions.sort();
                (regions[0].0, (track, audio, regions))
            })
            .collect();
        let columns = [
            "track",
            "recording",
            "name",
            "kind",
            "state",
            "percent",
            "regions",
        ];
        self.list(
            "unavailable_audio",
            &columns,
            files,
            |r, _, (track, audio, regions)| {
                let ids: Vec<_> = regions.iter().map(|&(_, id)| r.region(id)).collect();
                json!([
                    r.track(track),
                    super::recording_id(audio.file),
                    audio.name,
                    audio.kind,
                    audio.state_name(),
                    audio.percent(),
                    ids
                ])
            },
        );
        silent
    }

    /// Tracks with regions that nobody hears, and why. Returns those regions.
    fn not_heard(&mut self) -> BTreeSet<ClipId> {
        let mut silent = BTreeSet::new();
        let unavailable = self.unavailable_audio();
        // Told by track, in the order of the mixer.
        let mut found = Vec::new();
        let all = (self.range.start, self.range.end);
        if let Some(why) = shut(self.p, TrackId::OUTPUT, all) {
            found.push((-1, (TrackId::OUTPUT, why.into(), vec![])));
        }
        for (i, track) in self.p.strips_in_order().into_iter().enumerate() {
            let clips = self.p.clips_on(track.id).filter(|c| self.touches(c));
            let (muted, clips): (Vec<_>, Vec<_>) = clips.partition(|c| c.muted);
            let i = i as Ticks;
            if clips.is_empty() && !muted.is_empty() {
                found.push((i, (track.id, "all regions muted".into(), vec![])));
            }
            let mut reasons = BTreeMap::<String, Vec<&Clip>>::new();
            for c in &clips {
                let path =
                    silent_path(self.p, c.track, (c.start, c.repeats_until)).map(|(id, why)| {
                        match id == track.id {
                            true => why.to_owned(),
                            false => format!("{}: {why}", self.track(id)),
                        }
                    });
                let why = unavailable
                    .get(&c.id)
                    .cloned()
                    .or_else(|| no_sound(self.s, c));
                for why in path.into_iter().chain(why) {
                    silent.insert(c.id);
                    reasons.entry(why).or_default().push(c);
                }
            }
            for (why, mut some) in reasons {
                if some.len() == clips.len() {
                    some.clear();
                }
                some.sort_by_key(|c| (c.start, c.id));
                found.push((i, (track.id, why, some)));
            }
        }
        let columns = ["track", "why", "only_regions"];
        self.list("not_heard", &columns, found, |r, _, (track, why, some)| {
            let mut row = vec![json!(r.track(track)), json!(why)];
            if !some.is_empty() {
                let mut ids: Vec<_> = some.iter().take(8).map(|c| r.region(c.id)).collect();
                if some.len() > ids.len() {
                    ids.push(format!("and {} more", some.len() - ids.len()));
                }
                row.push(json!(ids));
            }
            Value::Array(row)
        });
        self.solo();
        silent
    }

    /// What plays without some of its effects.
    fn unheard_effects(&mut self) {
        let mut found = Vec::new();
        for (i, track) in self.p.strips_in_order().into_iter().enumerate() {
            let mut clips = self.p.clips_on(track.id);
            if track.kind.has_clips() && !clips.any(|c| !c.muted && self.touches(c)) {
                continue;
            }
            let effects = self.s.unheard_effects(track.id).into_iter();
            found.extend(effects.map(|(slot, why)| (i as Ticks, (track.id, slot, why))));
        }
        let columns = ["track", "effect", "why"];
        self.list(
            "effects_not_heard",
            &columns,
            found,
            |r, _, (track, slot, why)| json!([r.track(track), r.names.of(Thing::Slot(slot)), why]),
        );
    }

    /// One remark, because a solo silences nearly every track.
    fn solo(&mut self) {
        let state = |id| self.s.track_state(id);
        let plays = |id| self.p.clips_on(id).any(|c| !c.muted && self.touches(c));
        let strips: Vec<_> = self.p.strips_in_order().iter().map(|t| t.id).collect();
        let count = (strips.iter())
            .filter(|&&id| state(id).silenced_by_solo && plays(id))
            .count();
        if count == 0 {
            return;
        }
        let soloed: Vec<_> = (strips.into_iter())
            .filter(|&id| self.s.track_state(id).soloed)
            .collect();
        let soloed: Vec<_> = soloed.into_iter().map(|id| self.track(id)).collect();
        self.remarks.push(format!(
            "Solo on {} silences {count} other track{} with regions. Solo counts on this computer only.",
            soloed.join(", "),
            if count == 1 { "" } else { "s" }
        ));
    }

    // ---- notes ----------------------------------------------------------------

    /// Ask only about instruments whose key mapping is known to Moss.
    fn mapping(&self, from: TrackId) -> Option<impl Fn(u8, u8) -> bool + '_> {
        let id = self.p.instrument(from)?.id;
        let instrument = self.s.instrument(id)?;
        if instrument == Instrument::Synth {
            return None;
        }
        Some(move |key, velocity| match instrument {
            Instrument::Drums => Instrument::drum_pad(key).is_some(),
            Instrument::Sampler => self.p.zones(id).any(|(_, z)| {
                (z.keys.0..=z.keys.1).contains(&key)
                    && (z.velocities.0..=z.velocities.1).contains(&velocity)
            }),
            Instrument::Synth => true,
        })
    }

    fn notes(&mut self, silent: &BTreeSet<ClipId>) {
        let mut cut = Vec::new();
        let mut struck = Vec::new();
        let mut tones = Vec::new();
        let mut drums = Vec::new();
        let mut effects = Vec::new();
        let mut missing = Vec::new();
        for track in self.p.strips_in_order() {
            let mut parts = BTreeMap::<_, Vec<&Clip>>::new();
            for c in self.p.clips_on(track.id) {
                if !c.muted && c.kind == TrackKind::Instrument {
                    parts.entry(c.sound_from).or_default().push(c);
                }
            }
            for (from, clips) in parts {
                let mut part = Part::new(self.p, clips);
                part.strike(|when, a, b, overlap| {
                    let key = (a.source(), a.index, b.source(), b.index);
                    struck.push((when, key, (a, b, overlap)));
                });
                let lost = part.voices.iter().filter(|v| v.cut >= SIXTY_FOURTH);
                cut.extend(lost.map(|v| (v.from, (v.source(), v.index, v.cut), *v)));
                let has_effects = self.p.has_midi_fx(from);
                if has_effects {
                    effects.push(self.track(track.id));
                }
                let percussion = is_drums(self.p, from);
                if percussion {
                    drums.push(self.track(track.id));
                }
                let mapped = self.mapping(from);
                if has_effects || mapped.is_some() {
                    let mut keys = BTreeSet::new();
                    let mut first = None;
                    let mut count = 0;
                    for n in self.p.performance_from(track.id, from).notes {
                        let Some((c, offset)) = part.place(n.start) else {
                            continue;
                        };
                        if c.pinned.is_none()
                            && mapped
                                .as_ref()
                                .is_some_and(|plays| !plays(n.key, n.velocity))
                        {
                            if self.range.contains(&n.start) && !silent.contains(&c.id) {
                                first.get_or_insert(n.start);
                                keys.insert(n.key);
                                count += 1;
                            }
                            continue;
                        }
                        if !percussion {
                            tones.push(Tone::new(track.id, n.start..n.end, (c, offset, n.key)));
                        }
                    }
                    if let Some(at) = first {
                        missing.push((at, (track.id, count, keys)));
                    }
                } else if !percussion {
                    tones.extend((part.voices.iter()).map(|v| {
                        let origin = (v.clip, v.note.start, v.note.key);
                        Tone::new(track.id, v.from..v.to, origin)
                    }));
                }
            }
        }
        self.list(
            "unmapped_notes",
            &["first", "track", "count", "keys"],
            missing,
            |r, at, (track, count, keys)| {
                json!([
                    r.at(at),
                    r.track(track),
                    count,
                    keys.into_iter().map(pitch).collect::<Vec<_>>()
                ])
            },
        );
        // A track can play more than one instrument.
        effects.dedup();
        drums.dedup();
        cut.retain(|f| self.range.contains(&f.0));
        struck.retain(|f| self.range.contains(&f.0));
        if !effects.is_empty() && !(cut.is_empty() && struck.is_empty()) {
            self.remarks.push(format!(
                "cut_notes and struck_again do not consider the MIDI effects on {}.",
                effects.join(", ")
            ));
        }
        self.cut_notes(once(cut));
        self.struck_again(once(struck));
        tones.retain(|t| !silent.contains(&t.clip));
        self.semitones(clashes(self.p, tones, &self.range), &drums.join(", "));
    }

    fn cut_notes(&mut self, found: Vec<(Ticks, (Voice, usize))>) {
        let columns = ["at", "pitch", "region", "note", "lost", "times"];
        self.list("cut_notes", &columns, found, |r, from, (v, times)| {
            let (region, note) = (r.region(v.clip.id), r.number(&v));
            let lost = r.long(v.cut, v.to);
            json!([r.at(from), pitch(v.note.key), region, note, lost, times])
        });
    }

    fn struck_again(&mut self, found: Vec<(Ticks, (Stroke, usize))>) {
        let columns = [
            "at",
            "pitch",
            "region",
            "note",
            "again_in",
            "again_note",
            "overlap",
            "times",
        ];
        self.list("struck_again", &columns, found, |r, when, f| {
            let ((a, b, overlap), times) = f;
            json!([
                r.at(when),
                pitch(a.note.key),
                r.region(a.clip.id),
                r.number(&a),
                r.region(b.clip.id),
                r.number(&b),
                r.long(overlap, when),
                times
            ])
        });
    }

    fn semitones(&mut self, found: Vec<(Ticks, Clash)>, drums: &str) {
        if found.is_empty() {
            return;
        }
        self.remarks.push(
            "semitones is a hint for the ear and no list of mistakes. Listen there, for it may be meant."
                .into(),
        );
        if !drums.is_empty() {
            self.remarks
                .push(format!("semitones leaves out drums: {drums}."));
        }
        let columns = [
            "at",
            "track",
            "pitch",
            "with",
            "with_pitch",
            "longest",
            "times",
        ];
        self.list("semitones", &columns, found, |r, when, c| {
            json!([
                r.at(when),
                r.track(c.tracks[0]),
                pitch(c.keys[0]),
                r.track(c.tracks[1]),
                pitch(c.keys[1]),
                r.long(c.longest, when),
                c.times
            ])
        });
    }
}

/// Merges what comes from the same notes, in loops and aliases. It counts where it
/// is first, with the number of times.
fn once<K: Ord, T>(mut found: Vec<(Ticks, K, T)>) -> Vec<(Ticks, (T, usize))> {
    found.sort_by_key(|f| f.0);
    let mut known = BTreeMap::new();
    let mut merged = Vec::<(Ticks, (T, usize))>::new();
    for (at, key, f) in found {
        let index = *known.entry(key).or_insert(merged.len());
        match merged.get_mut(index) {
            Some((_, (_, times))) => *times += 1,
            None => merged.push((at, (f, 1))),
        }
    }
    merged
}

fn has_notes(p: &Project, c: &Clip) -> bool {
    (p.notes(c.source).iter())
        .take_while(|n| n.start < c.source_end)
        .any(|n| n.start + n.length > c.source_start)
}

// ---- what is silent -------------------------------------------------------------

/// Whether a control stays down during all of this time.
fn stays(p: &Project, of: Automated, fixed: bool, time: (Ticks, Ticks), down: f64) -> bool {
    let is_down = |v: f64| match of {
        Automated::Mute(_) => v >= down,
        _ => v <= down,
    };
    let Some(curve) = p.heard_curve(of) else {
        return fixed;
    };
    let (from, to) = time;
    is_down(curve.at(from as f64))
        && is_down(curve.at((to - 1) as f64))
        && (curve.points().iter())
            .filter(|(t, _)| (from + 1..to).contains(t))
            .all(|(_, v)| is_down(*v))
}

/// Why nothing leaves a strip, not even to a pre-fader send.
fn shut(p: &Project, id: TrackId, time: (Ticks, Ticks)) -> Option<&'static str> {
    let of = Automated::Mute(id);
    let muted = p.track(id).is_some_and(|t| t.muted);
    stays(p, of, muted, time, 0.5).then(|| match p.heard_curve(of) {
        Some(_) => "muted by automation",
        None => "muted",
    })
}

fn is_down(p: &Project, id: TrackId, time: (Ticks, Ticks)) -> bool {
    let down = p.track(id).is_some_and(|t| t.volume_db <= MIN_VOLUME_DB);
    stays(p, Automated::Volume(id), down, time, MIN_VOLUME_DB)
}

type Why = (TrackId, &'static str);

/// Why nothing of a region reaches Stereo Out, and at which strip.
pub(crate) fn silent_path(p: &Project, track: TrackId, time: (Ticks, Ticks)) -> Option<Why> {
    let mut why = None;
    let heard = arrives(p, track, time, &mut BTreeSet::new(), &mut why);
    (!heard).then_some(why).flatten()
}

fn arrives(
    p: &Project,
    id: TrackId,
    time: (Ticks, Ticks),
    seen: &mut BTreeSet<TrackId>,
    why: &mut Option<Why>,
) -> bool {
    // A muted Stereo Out is told once and not for every track.
    if id == TrackId::OUTPUT {
        return true;
    }
    if !seen.insert(id) {
        return false;
    }
    // These take their part of the instrument in front of this strip.
    for (_, bus) in p.output_buses(id) {
        if arrives(p, bus, time, seen, why) {
            return true;
        }
    }
    let strips = || std::iter::once(id).chain(p.remote_faders(id));
    if let Some(found) = strips().find_map(|f| Some((f, shut(p, f, time)?))) {
        why.get_or_insert(found);
        return false;
    }
    let down = strips().find(|&f| is_down(p, f, time));
    if let Some(f) = down {
        why.get_or_insert((f, "fader at −∞"));
    }
    let output = p.track(id).and_then(|t| t.output);
    let sends = p.sends(id).iter().filter(|send| {
        let silent = send.level_db <= MIN_VOLUME_DB;
        !send.bypassed
            && (down.is_none() || send.tap == Tap::PreFader)
            && !stays(p, Automated::Level(send.id), silent, time, MIN_VOLUME_DB)
    });
    for to in (output.filter(|_| down.is_none()).into_iter()).chain(sends.map(|s| s.to)) {
        if arrives(p, to, time, seen, why) {
            return true;
        }
    }
    why.get_or_insert((id, "No Output and no open send"));
    false
}

/// Why a region makes no sound itself.
fn no_sound(s: &Session, c: &Clip) -> Option<String> {
    let p = s.project();
    // A chosen file plays whatever has become of the instrument.
    if c.pinned.is_some() || c.kind == TrackKind::Audio {
        return None;
    }
    let Some(slot) = p.instrument(c.sound_from) else {
        return Some("no instrument".into());
    };
    if slot.bypassed {
        return Some("instrument bypassed".into());
    }
    if s.instrument(slot.id) == Some(Instrument::Sampler) && p.zones(slot.id).next().is_none() {
        return Some("Sampler without samples".into());
    }
    let name = slot.device.name();
    let has_file = || s.region_sound(c.id) != Some(RegionSound::NoSound);
    match s.slot_state(slot.id).status {
        SlotStatus::Crashed(why) => Some(format!("{name} failed. {why}")),
        SlotStatus::NotInstalled | SlotStatus::SomebodyElses(_) if !has_file() => {
            s.why_not_heard(slot.id)
        }
        _ => None,
    }
}

// ---- notes --------------------------------------------------------------------

/// A note as it is played once.
#[derive(Clone, Copy)]
struct Voice<'a> {
    clip: &'a Clip,
    /// In the source, whose first notes may lie in front of the region.
    index: usize,
    note: Note,
    from: Ticks,
    to: Ticks,
    /// What the end of the region takes away.
    cut: Ticks,
}

/// A note, the next one on its key, and for how long both would sound.
type Stroke<'a> = (Voice<'a>, Voice<'a>, Ticks);

impl Voice<'_> {
    fn source(&self) -> SourceId {
        self.clip.source
    }
}

/// Once through a region, and where beat zero of its source lies.
#[derive(Clone, Copy)]
struct Pass<'a> {
    clip: &'a Clip,
    zero: Ticks,
    from: Ticks,
    to: Ticks,
}

/// Regions that play one instrument from one track.
struct Part<'a> {
    /// In the order of time.
    passes: Vec<Pass<'a>>,
    voices: Vec<Voice<'a>>,
}

impl<'a> Part<'a> {
    fn new(p: &Project, clips: Vec<&'a Clip>) -> Self {
        let mut passes: Vec<_> = (clips.into_iter())
            .flat_map(|clip| {
                clip.passes().map(move |(from, to)| Pass {
                    clip,
                    zero: from - clip.source_start,
                    from,
                    to,
                })
            })
            .collect();
        passes.sort_by_key(|w| (w.clip.source, w.zero, w.from, w.to));
        let mut voices = Vec::new();
        let mut notes = Arc::new(Vec::new());
        let mut longest = 0;
        let mut source = None;
        let mut rest = &passes[..];
        while let Some(first) = rest.first() {
            if source != Some(first.clip.source) {
                source = Some(first.clip.source);
                notes = p.notes(first.clip.source);
                longest = notes.iter().map(|n| n.length).max().unwrap_or_default();
            }
            // The same source goes on over a split, and so do its notes.
            let mut to = first.to;
            let mut count = 1;
            while let Some(next) = rest.get(count)
                && (next.clip.source, next.zero) == (first.clip.source, first.zero)
                && next.from <= to
            {
                to = to.max(next.to);
                count += 1;
            }
            let (pieces, others) = rest.split_at(count);
            rest = others;
            let begin = notes.partition_point(|n| first.zero + n.start + longest <= first.from);
            for (index, note) in notes.iter().enumerate().skip(begin) {
                let start = first.zero + note.start;
                if start >= to {
                    break;
                }
                let end = start + note.length;
                if end <= first.from {
                    continue;
                }
                let from = start.max(first.from);
                let piece = (pieces.iter().rev())
                    .find(|w| w.from <= from && from < w.to)
                    .unwrap_or(first);
                voices.push(Voice {
                    clip: piece.clip,
                    index,
                    note: *note,
                    from,
                    to: end.min(to),
                    cut: (end - to).max(0),
                });
            }
        }
        // The longer of two equal strokes is last, and the one that is heard.
        voices.sort_by_key(|v| (v.from, v.note.key, v.to));
        passes.sort_by_key(|w| w.from);
        Self { passes, voices }
    }

    /// An instrument has one of each key, so the second stroke ends the first.
    /// Tells every stroke on a key that still sounds, and for how long both would.
    fn strike(&mut self, mut tell: impl FnMut(Ticks, Voice<'a>, Voice<'a>, Ticks)) {
        let mut last = [None::<usize>; 128];
        for i in 0..self.voices.len() {
            let v = self.voices[i];
            if let Some(j) = last[usize::from(v.note.key & 127)].replace(i)
                && self.voices[j].to > v.from
            {
                let before = &mut self.voices[j];
                let overlap = before.to.min(v.to) - v.from;
                if overlap >= SIXTY_FOURTH {
                    tell(v.from, *before, v, overlap);
                }
                before.to = v.from;
                before.cut = 0;
            }
        }
    }

    /// The region that is played at a time, and the place in its source.
    fn place(&self, tick: Ticks) -> Option<(&'a Clip, Ticks)> {
        let count = self.passes.partition_point(|w| w.from <= tick);
        let pass = self.passes[..count].iter().rfind(|w| tick < w.to)?;
        Some((pass.clip, tick - pass.zero))
    }
}

/// Drums have keys and no pitch. For plug-ins only the names can tell.
pub(crate) fn is_drums(p: &Project, track: TrackId) -> bool {
    let Some(slot) = p.instrument(track) else {
        return false;
    };
    let number = match slot.device {
        Device::Instrument { number, .. } => Instrument::from_number(number),
        _ => None,
    };
    match number {
        Some(Instrument::Drums) => return true,
        Some(Instrument::Sampler) => {
            let slices = Session::knob_in(p, slot.id, SAMPLER_MODE, None) == Some(SLICE);
            let mut zones = p.zones(slot.id).peekable();
            if slices || zones.peek().is_some() && zones.all(|(_, z)| z.keys.0 == z.keys.1) {
                return true;
            }
        }
        _ => {}
    }
    let name = p.track(track).map_or("", |t| &t.name);
    [name, slot.device.name()].iter().any(|name| {
        let name = name.to_lowercase();
        name.contains('鼓')
            || (name.split(|c: char| !c.is_alphanumeric())).any(|word| {
                word.starts_with("drum")
                    || word.starts_with("perc")
                    || DRUMS.contains(&word.trim_end_matches('s'))
            })
    })
}
const SAMPLER_MODE: u16 = 2040;
const SLICE: f64 = 2.;
const DRUMS: [&str; 8] = [
    "kit", "kick", "snare", "hat", "hihat", "clap", "cymbal", "shaker",
];

/// Where a note comes from: the same in every pass and alias.
type Origin = (SourceId, Ticks, u8);

struct Tone {
    track: TrackId,
    clip: ClipId,
    key: u8,
    from: Ticks,
    to: Ticks,
    origin: Origin,
}

impl Tone {
    fn new(track: TrackId, time: Range<Ticks>, (clip, offset, key): (&Clip, Ticks, u8)) -> Self {
        Self {
            track,
            clip: clip.id,
            key,
            from: time.start,
            to: time.end,
            origin: (clip.source, offset, key),
        }
    }
}

struct Clash {
    tracks: [TrackId; 2],
    keys: [u8; 2],
    longest: Ticks,
    times: usize,
}

/// Notes that sound together a semitone apart, or that and some octaves. The sweep
/// keeps the notes that sound by their key, so each note meets only the few that
/// can clash with it.
fn clashes(p: &Project, mut tones: Vec<Tone>, range: &Range<Ticks>) -> Vec<(Ticks, Clash)> {
    tones.sort_by_key(|t| (t.from, t.track, t.key));
    let mut sounding: [Vec<&Tone>; 128] = std::array::from_fn(|_| Vec::new());
    let mut found = Vec::<(Ticks, Clash)>::new();
    let mut known = BTreeMap::<(Origin, TrackId, u8), usize>::new();
    for t in &tones {
        for apart in (1..128).step_by(12) {
            let keys = [t.key.checked_sub(apart), t.key.checked_add(apart)];
            for key in keys.into_iter().flatten().filter(|&key| key < 128) {
                let others = &mut sounding[usize::from(key)];
                others.retain(|o| o.to > t.from);
                for o in others {
                    let both = o.to.min(t.to) - t.from;
                    if !range.contains(&t.from)
                        || 3 * both < p.bars().at(t.from).signature.beat_length()
                        || p.tempo().frames_between(t.from, t.from + both) < 0.2 * SAMPLE_RATE
                    {
                        continue;
                    }
                    // A held note against a figure, and a figure in a loop against
                    // whatever else plays, are told once.
                    let same = [(o.origin, t.track, t.key), (t.origin, o.track, o.key)];
                    let index = match same.iter().find_map(|key| known.get(key)) {
                        Some(&index) => index,
                        None => {
                            let clash = Clash {
                                tracks: [o.track, t.track],
                                keys: [o.key, t.key],
                                longest: 0,
                                times: 0,
                            };
                            found.push((t.from, clash));
                            found.len() - 1
                        }
                    };
                    let clash = &mut found[index].1;
                    clash.longest = clash.longest.max(both);
                    clash.times += 1;
                    known.extend(same.map(|key| (key, index)));
                }
            }
        }
        sounding[usize::from(t.key & 127)].push(t);
    }
    found
}
