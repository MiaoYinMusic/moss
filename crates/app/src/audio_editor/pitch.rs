//! Note gestures hold their own snapshot until mouse-up. Only the field
//! being dragged is sent, so a remote change to another control survives.
use super::*;
use moss_project_model::{EditError, Editor, PitchEdit, PitchNote, PitchScale};
use moss_ui_kit::words::Text;
use std::collections::BTreeSet;

#[derive(Clone, Debug, PartialEq)]
pub enum PitchAction {
    Tune(PitchEdit),
    Shift(i32),
    Move(i64, i64, Vec<PitchNote>),
    Correct(PitchScale, u8),
    Split(u64),
    Join,
    Perfect,
    Original,
    Straight,
    Reset,
    Midi,
}
impl PitchAction {
    pub fn apply(&self, e: &mut Editor, c: ClipId, notes: &[PitchNote]) -> Result<(), EditError> {
        match self {
            Self::Tune(edit) => e.tune_notes(c, notes, *edit),
            Self::Shift(delta) => e.shift_pitch(c, notes, *delta),
            Self::Move(a, b, all) => e.move_pitch_notes(c, notes, all, *a, *b),
            Self::Correct(scale, strength) => {
                e.correct_pitch(c, notes, *scale, f64::from(*strength) / 100.)
            }
            Self::Split(at) => e.split_pitch_note(
                c,
                *notes
                    .first()
                    .ok_or(EditError::Impossible(n!("select a note to split").0))?,
                *at,
            ),
            Self::Join => e.join_pitch_notes(c, notes),
            Self::Perfect => e.correct_pitch(c, notes, PitchScale::CHROMATIC, 1.),
            Self::Original => e.tune_notes(
                c,
                notes,
                PitchEdit {
                    shift: Some(0),
                    ..Default::default()
                },
            ),
            Self::Straight => e.tune_notes(
                c,
                notes,
                PitchEdit {
                    vibrato: Some(0),
                    ..Default::default()
                },
            ),
            Self::Reset => e.reset_pitch(c, notes),
            Self::Midi => e.notes_from_audio(c, notes, None).map(|_| ()),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Handle {
    In,
    Fine,
    Out,
    Gain,
    Vibrato,
    Formant,
    Body,
    Left,
    Right,
}

impl Handle {
    fn edit(self, n: PitchNote, delta: i32, reset: bool) -> PitchEdit {
        let mut edit = PitchEdit::default();
        let value = |base, default, step, lo, hi| {
            Some(if reset {
                default
            } else {
                i32::clamp(base + delta * step, lo, hi)
            })
        };
        match self {
            Self::In => edit.drift_in = value(n.drift_in, 0, 2, -1200, 1200),
            Self::Out => edit.drift_out = value(n.drift_out, 0, 2, -1200, 1200),
            Self::Fine => edit.shift = value(n.shift, 0, 1, -2400, 2400),
            Self::Gain => edit.gain = value(n.gain, 0, 2, -600, 120),
            Self::Vibrato => edit.vibrato = value(n.vibrato, 100, 2, 0, 400),
            Self::Formant => edit.formant = value(n.formant, 0, 5, -1200, 1200),
            _ => {}
        }
        edit
    }
}

pub(super) struct PitchState {
    pub centre: f32,
    pub span: f32,
    pub clip: Option<ClipId>,
    pub selected: BTreeSet<u64>,
    pub drag: Option<PitchDrag>,
    pub scissors: bool,
    pub scale: PitchScale,
    pub strength: u8,
}

impl Default for PitchState {
    fn default() -> Self {
        Self {
            centre: 60.,
            span: 0.,
            clip: None,
            selected: BTreeSet::new(),
            drag: None,
            scissors: false,
            scale: PitchScale::CHROMATIC,
            strength: 100,
        }
    }
}
pub(super) struct PitchDrag {
    pub start: Pt,
    pub now: Pt,
    pub handle: Option<Handle>,
    pub notes: Vec<PitchNote>,
    primary: PitchNote,
    /// See [`Grid::goes_aside`](crate::timeline::grid::Grid::goes_aside).
    was_aside: bool,
    pub action: Option<PitchAction>,
    pub label: String,
}

impl AudioRegion {
    pub(super) fn notes(&self) -> impl DoubleEndedIterator<Item = PitchNote> + '_ {
        let (first, last) = self.edges;
        self.pitches
            .iter()
            .flat_map(|p| p.notes.iter().copied())
            .filter(move |n| n.to > first.frame as u64 && n.from < last.frame as u64)
    }
}

pub(super) fn handles(b: Rect) -> [(Handle, Pt); 6] {
    use Handle::*;
    let dx = px(5.).min(b.size.width * 0.15);
    let (l, c, r) = (b.left() + dx, b.center().x, b.right() - dx);
    let (a, z) = (b.top() - px(1.), b.bottom() + px(1.));
    [
        (In, point(l, a)),
        (Fine, point(c, a)),
        (Out, point(r, a)),
        (Gain, point(l, z)),
        (Vibrato, point(c, z)),
        (Formant, point(r, z)),
    ]
}

impl AudioEditor {
    pub(super) fn pitch_mode(&self) -> bool {
        self.content
            .as_ref()
            .is_some_and(|c| c.mode == Some(FlexMode::Pitch))
    }

    pub(super) fn refresh_pitch(&mut self, reset: bool) {
        if reset || !self.pitch_mode() {
            self.pitch = PitchState::default();
        }
        if !self.pitch_mode() {
            return;
        }
        if self.pitch.drag.is_none() {
            // Of several, the one whose notes were pressed, and not the first one after each edit.
            let is_open = |r: &&AudioRegion| Some(r.clip.id) == self.pitch.clip;
            let clip = (self.selected_regions().find(is_open))
                .or_else(|| self.selected_regions().next())
                .or_else(|| self.regions().first())
                .map(|r| r.clip.id);
            if clip != self.pitch.clip {
                self.pitch.selected.clear();
                self.pitch.clip = clip;
                self.pitch.span = 0.;
            }
            let valid: BTreeSet<_> = self
                .pitch_region()
                .into_iter()
                .flat_map(AudioRegion::notes)
                .map(|n| n.from)
                .collect();
            self.pitch.selected.retain(|k| valid.contains(k));
        }
        if self.pitch.span == 0. {
            let mut keys = self
                .pitch_region()
                .into_iter()
                .flat_map(AudioRegion::notes)
                .map(|n| n.cents() as f32 / 100.);
            if let Some(first) = keys.next() {
                let (lo, hi) = keys.fold((first, first), |(a, b), key| (a.min(key), b.max(key)));
                self.pitch.centre = ((lo + hi) * 0.5).round();
                self.pitch.span = (hi - lo + 5.).max(10.);
            }
        }
    }

    pub(super) fn pitch_region(&self) -> Option<&AudioRegion> {
        self.region(self.pitch.clip?)
    }
    pub(super) fn pitch_height(&self) -> f32 {
        let h = f32::from(self.waves().size.height);
        (h / self.pitch.span.max(10.) * self.wave_zoom.sqrt()).clamp(7., 36.)
    }

    pub(super) fn pitch_y(&self, key: f32) -> Pixels {
        self.waves().center().y + px((self.pitch.centre - key) * self.pitch_height())
    }

    pub(super) fn bar(&self, r: &AudioRegion, n: PitchNote, pass: Ticks) -> Rect {
        let x = |frame: u64| self.x(r.tick_of(&r.flex, frame as i64) + pass as f64);
        let (first, last) = r.edges;
        let (a, b) = (
            x(n.from.max(first.frame as u64)),
            x(n.to.min(last.frame as u64)),
        );
        let h = px((self.pitch_height() - 2.).clamp(6., 24.));
        let y = self.pitch_y(n.cents() as f32 / 100.);
        Rect::new(
            point(a.min(b), y - h / 2.),
            size(((a - b).abs() - px(1.)).max(px(2.)), h),
        )
    }

    fn hit_note(&self, r: &AudioRegion, p: Pt) -> Option<(PitchNote, Handle)> {
        for n in r.notes().rev() {
            let b = self.bar(r, n, 0);
            if !b.dilate(px(6.)).contains(&p) {
                continue;
            }
            if let Some((handle, _)) = handles(b)
                .into_iter()
                .filter(|(_, at)| (*at - p).magnitude() <= 5.)
                .min_by(|(_, a), (_, b)| (*a - p).magnitude().total_cmp(&(*b - p).magnitude()))
            {
                return Some((n, handle));
            }
            if b.contains(&p) {
                let edge = px(5.).min(b.size.width * 0.2);
                let h = if p.x < b.left() + edge {
                    Handle::Left
                } else if p.x > b.right() - edge {
                    Handle::Right
                } else {
                    Handle::Body
                };
                return Some((n, h));
            }
        }
        None
    }

    pub(super) fn pitch_press(
        &mut self,
        p: Pt,
        m: Modifiers,
        menu: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(r) = self.region_at(p) else {
            return false;
        };
        let clip = r.clip.id;
        let hit = self.hit_note(r, p);
        let frame = r.flex.frame_at(r.heard_at(self.tick(p.x))).round() as u64;
        self.focus.focus(window, cx);
        if self.pitch.clip != Some(clip) {
            self.pitch.clip = Some(clip);
            self.pitch.selected.clear();
        }
        if !self.is_selected(clip) {
            cx.emit(AudioEvent::Select {
                clip,
                extend: false,
            });
        }
        cx.notify();
        if let Some((n, h)) = hit {
            if self.pitch.scissors && !menu {
                cx.emit(AudioEvent::Pitch {
                    clip,
                    notes: vec![n],
                    action: PitchAction::Split(frame),
                });
                return true;
            }
            if m.alt && !m.shift && !matches!(h, Handle::Body | Handle::Left | Handle::Right) {
                cx.emit(AudioEvent::Pitch {
                    clip,
                    notes: vec![n],
                    action: PitchAction::Tune(h.edit(n, 0, true)),
                });
                return true;
            }
            if widgets::adds_to_selection(m) && !m.alt && !menu {
                if !self.pitch.selected.insert(n.from) {
                    self.pitch.selected.remove(&n.from);
                }
                return true;
            }
            if !self.pitch.selected.contains(&n.from) {
                self.pitch.selected = BTreeSet::from([n.from]);
            }
        } else if !widgets::adds_to_selection(m) && !menu {
            self.pitch.selected.clear();
        }
        if menu {
            cx.emit(OpenMenu {
                popup: Popup::Pitch,
                at: p,
            });
            return true;
        }
        self.pitch.drag = Some(PitchDrag {
            start: p,
            now: p,
            handle: hit.map(|(_, h)| h),
            primary: hit.map_or(PitchNote::new(0, 1, 0), |(n, _)| n),
            notes: self.chosen_notes(false),
            was_aside: false,
            action: None,
            label: String::new(),
        });
        true
    }

    fn chosen_notes(&self, all: bool) -> Vec<PitchNote> {
        self.pitch_region()
            .into_iter()
            .flat_map(AudioRegion::notes)
            .filter(|n| all || self.pitch.selected.contains(&n.from))
            .collect()
    }

    pub(super) fn pitch_move(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let Some(mut drag) = self.pitch.drag.take() else {
            return;
        };
        let Some(r) = self.pitch_region() else { return };
        let p = event.position;
        let m = event.modifiers;
        drag.now = p;
        if let Some(handle) = drag.handle {
            let n = drag.primary;
            let dy = f32::from(drag.start.y - p.y);
            let dx = f32::from(p.x - drag.start.x);
            let h = if handle == Handle::Body && m.alt && m.shift {
                Handle::Fine
            } else {
                handle
            };
            let is_aside = self.grid.goes_aside(dx, m, &mut drag.was_aside);
            let moves = matches!(h, Handle::Left | Handle::Right)
                || (h == Handle::Body && dx.abs() > dy.abs());
            if dx.abs().max(dy.abs()) < 2. || moves && !is_aside {
                drag.action = None;
            } else if moves {
                let reverse = r.clip.reversed;
                let end = if reverse {
                    h != Handle::Right
                } else {
                    h == Handle::Right
                };
                // Snap a partially visible note by its movable edge.
                let end = if h == Handle::Body && n.from < r.edges.0.frame as u64 {
                    true
                } else if h == Handle::Body && n.to > r.edges.1.frame as u64 {
                    false
                } else {
                    end
                };
                let edge = if end { n.to } else { n.from };
                let at = r.tick_of(&r.flex, edge as i64);
                let wanted = at + self.tick(p.x) - self.tick(drag.start.x);
                let tick = self.content.as_ref().map_or(wanted, |c| {
                    self.grid
                        .snap(wanted, &c.bars, self.viewport.ticks_per_px(), m)
                        as f64
                });
                let delta = (r.heard_at(tick) - r.heard_at(at)).round() as i64;
                let (a, b) = if h == Handle::Body {
                    (delta, delta)
                } else if end {
                    (0, delta)
                } else {
                    (delta, 0)
                };
                drag.label = format!("{:+.1} ms", delta as f64 / 48.);
                drag.action = Some(PitchAction::Move(a, b, r.notes().collect()));
            } else if h == Handle::Fine {
                let mut shift = dy.round() as i32;
                for note in &drag.notes {
                    shift = shift.clamp(-2400 - note.shift, 2400 - note.shift);
                }
                drag.label = cents_tag(n!("Fine Pitch"), n.shift + shift);
                drag.action = Some(PitchAction::Shift(shift));
            } else if h == Handle::Body {
                let shift = (dy / self.pitch_height()).round() as i32 * 100;
                drag.label = format!("{:+} st", shift / 100);
                drag.action = Some(PitchAction::Shift(shift));
            } else {
                let edit = h.edit(n, dy.round() as i32, false);
                drag.label = match h {
                    Handle::Gain => {
                        let db = edit.gain.unwrap_or(0) as f32 / 10.;
                        t!("Gain  {db} dB", db = format_args!("{db:+.1}"))
                    }
                    Handle::Vibrato => {
                        t!("Vibrato  {percent}%", percent = edit.vibrato.unwrap_or(100))
                    }
                    Handle::Formant => cents_tag(n!("Formant"), edit.formant.unwrap_or(0)),
                    Handle::In => cents_tag(n!("Drift In"), edit.drift_in.unwrap_or(0)),
                    Handle::Out => cents_tag(n!("Drift Out"), edit.drift_out.unwrap_or(0)),
                    _ => cents_tag(n!("Fine Pitch"), edit.shift.unwrap_or(0)),
                };
                drag.action = Some(PitchAction::Tune(edit));
            }
        } else {
            let b = widgets::area_between(drag.start, p);
            let selected = r
                .notes()
                .filter(|n| self.bar(r, *n, 0).intersects(&b))
                .map(|n| n.from);
            self.pitch.selected = drag.notes.iter().map(|n| n.from).chain(selected).collect();
        }
        self.pitch.drag = Some(drag);
        cx.notify();
    }

    pub(super) fn pitch_release(&mut self, cx: &mut Context<Self>) {
        if let Some(d) = self.pitch.drag.take()
            && let Some(action) = d.action
            && let Some(clip) = self.pitch.clip
        {
            cx.emit(AudioEvent::Pitch {
                clip,
                notes: d.notes,
                action,
            });
        }
        cx.notify();
    }

    pub fn pitch_command(&mut self, action: PitchAction, cx: &mut Context<Self>) {
        let Some(clip) = self.pitch.clip else { return };
        let all = matches!(action, PitchAction::Midi)
            || (self.pitch.selected.is_empty()
                && matches!(
                    action,
                    PitchAction::Correct(..)
                        | PitchAction::Perfect
                        | PitchAction::Original
                        | PitchAction::Straight
                ));
        let notes = self.chosen_notes(all);
        if !notes.is_empty() {
            cx.emit(AudioEvent::Pitch {
                clip,
                notes,
                action,
            });
        }
        cx.notify();
    }

    pub(super) fn pitch_key(&mut self, key: &str, m: Modifiers, cx: &mut Context<Self>) -> bool {
        let Some(r) = self.pitch_region() else {
            return false;
        };
        let all: Vec<_> = r.notes().collect();
        match (m.platform, m.alt, key) {
            (true, false, "a") => self.pitch.selected = all.iter().map(|n| n.from).collect(),
            (true, false, "j") => self.pitch_command(PitchAction::Join, cx),
            (false, false, "delete" | "backspace") => self.pitch_command(PitchAction::Reset, cx),
            (false, false, "escape") => {
                self.pitch.scissors = false;
                self.cancel(cx)
            }
            // On a PC, Shift+I is Input Monitoring.
            (false, false, "i") if cfg!(target_os = "macos") || !m.shift => {
                self.pitch.scissors = !self.pitch.scissors;
            }
            (false, true, "up" | "down") => self.pitch_command(
                PitchAction::Shift(
                    if key == "up" { 1 } else { -1 } * if m.shift { 1200 } else { 100 },
                ),
                cx,
            ),
            (false, true, "left" | "right") => {
                if let Some(n) = self.chosen_notes(false).first() {
                    let at = r.tick_of(&r.flex, n.from as i64);
                    let signature =
                        (self.content.as_ref()).map(|c| c.bars.at(at as Ticks).signature);
                    let division = self.grid.division_in(signature.unwrap_or_default());
                    let dt = division as f64 * if key == "right" { 1. } else { -1. };
                    let d = (r.heard_at(at + dt) - r.heard_at(at)).round() as i64;
                    self.pitch_command(PitchAction::Move(d, d, all), cx);
                }
            }
            (false, false, "left" | "right") => {
                // The notes are in the order of the recording.
                let is_later = (key == "right") != r.clip.reversed;
                let chosen = &self.pitch.selected;
                let from = if is_later {
                    chosen.last()
                } else {
                    chosen.first()
                };
                let Some(&from) = from else {
                    return false;
                };
                let next = match is_later {
                    true => all.iter().find(|n| n.from > from),
                    false => all.iter().rev().find(|n| n.from < from),
                };
                if let Some(n) = next
                    && self.pitch.drag.is_none()
                {
                    self.pitch.selected = BTreeSet::from([n.from]);
                }
            }
            _ => return false,
        }
        cx.notify();
        true
    }
}

/// Next to the pointer.
fn cents_tag(what: Text, cents: i32) -> String {
    format!("{}  {cents:+} ¢", what.look_up())
}
