//! The slices of a sample: what cuts it, which key plays each of them, and the border that a hand
//! pulls. The song has the slices, and the window what has cut them.

use super::controls::{NEUTRAL, values};
use super::live::Sounding;
use super::*;
use family::own::Turned;
use instrument::waveform::slices::{Cut, Piece, Settings, Way, cut_at};
use moss_effects::{Kind, Unit};
use moss_project_model::{FileHash, MIN_SLICE, SliceEdit, SliceMapping, slice_mapping, slice_set};
use moss_project_session::{FileState, SAMPLE_RATE as FRAMES, SliceBy};
use parts::notes::key_name;
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;

pub(super) const CUT_BY: u16 = 60109;
pub(super) const SENSITIVITY: u16 = 60110;
pub(super) const DIVISION: u16 = 60111;
pub(super) const TEMPO: u16 = 60112;
pub(super) const PARTS: u16 = 60113;
pub(super) const FIRST_KEY: u16 = 60114;
/// Which keys the slices take from there on.
pub(super) const ORDER: u16 = 60115;
/// The key of the slice that is open.
pub(super) const SLICE_KEY: u16 = 60116;
/// Where it begins, in seconds.
pub(super) const BORDER: u16 = 60117;
/// Those that cut the sample again, or give the slices other keys.
const OF_THE_CUT: [u16; 7] = [
    CUT_BY,
    SENSITIVITY,
    DIVISION,
    TEMPO,
    PARTS,
    FIRST_KEY,
    ORDER,
];

/// As the menu has them.
pub(super) const WAYS: [Way; 4] = [Way::Hits, Way::Beats, Way::Equal, Way::Manual];
const ORDERS: [SliceMapping; 3] = [
    SliceMapping::Chromatic,
    SliceMapping::White,
    SliceMapping::Black,
];
/// The keys of the slices follow none of these. Nobody can choose that.
pub(super) const CUSTOM: f64 = 3.;

const fn range(min: f64, mid: f64, max: f64, unit: Unit) -> Kind {
    Kind::Range {
        min,
        mid,
        max,
        unit,
    }
}

pub(super) const NUMBERS: [Parameter; 9] = [
    Parameter::new(
        CUT_BY,
        n!("Cut By").0,
        Kind::Choice(&[
            n!("Transients").0,
            n!("Beats").0,
            n!("Equal").0,
            n!("By Hand").0,
        ]),
        3.,
    ),
    Parameter::new(
        SENSITIVITY,
        n!("Sensitivity").0,
        range(0., 50., 100., Unit::Count),
        70.,
    ),
    Parameter::new(
        DIVISION,
        n!("Division").0,
        Kind::Choice(&SliceBy::DIVISIONS),
        2.,
    ),
    Parameter::new(
        TEMPO,
        n!("BPM").0,
        range(1., 120., 1000., Unit::Factor),
        120.,
    ),
    Parameter::new(PARTS, n!("Parts").0, range(2., 32., 128., Unit::Count), 8.),
    Parameter::new(
        FIRST_KEY,
        n!("First Key").0,
        range(0., 60., 127., Unit::Key),
        36.,
    ),
    Parameter::new(
        ORDER,
        n!("Keys").0,
        Kind::Choice(&[
            n!("Chromatic").0,
            n!("White" as piano).0,
            n!("Black" as piano).0,
            n!("Custom").0,
        ]),
        0.,
    ),
    Parameter::new(SLICE_KEY, n!("Key").0, range(0., 60., 127., Unit::Key), 36.),
    Parameter::new(
        BORDER,
        n!("Border").0,
        range(0., 600., 86_400., Unit::Seconds),
        0.,
    ),
];

/// What the window keeps of that.
#[derive(Default)]
pub(super) struct Cutting {
    settings: Cell<Settings>,
    /// Why there are no slices, or not those that one could expect.
    notice: RefCell<Option<(FileHash, String)>>,
    /// Cut this one as soon as the hits of this file are known.
    waiting: Cell<Option<(ZoneId, FileHash)>>,
    /// The border in the hand is beyond its neighbour, so letting go of it removes it.
    pub goes: Rc<Cell<bool>>,
}

impl Cutting {
    pub(super) fn forget(&mut self) {
        self.stops_waiting();
        // The other song can use the same file with different slices.
        self.notice.get_mut().take();
    }

    fn keep(&self, settings: Settings, cut: &Cut, view: &ZoneView) {
        self.settings.set(settings);
        let notice = (view.zone.file, cut.notice.clone());
        self.notice
            .replace(Some(notice).filter(|(_, notice)| !notice.is_empty()));
        let waits = cut.waits.then_some((view.id, view.zone.file));
        self.waiting.set(waits);
    }

    /// Somebody has set or removed a border, so nothing else has made these slices.
    fn is_by_hand(&self) {
        let way = Way::Manual;
        self.settings
            .update(|settings| Settings { way, ..settings });
        self.stops_waiting();
        self.notice.take();
    }

    /// As if somebody had chosen this line of the menu a while ago.
    #[cfg(any(test, feature = "capture"))]
    pub fn choose(&self, line: usize) {
        let way = WAYS[line];
        self.settings
            .update(|settings| Settings { way, ..settings });
    }

    pub fn stops_waiting(&self) {
        if self.waiting.take().is_some() {
            self.notice.take();
        }
    }
}

pub(super) fn is_slicing(shown: &Shown) -> bool {
    shown.values.get(&MODE) == Some(&SLICE)
}

pub(super) fn file_zones(data: &PanelData, file: FileHash) -> impl Iterator<Item = Piece> + '_ {
    data.zones
        .iter()
        .filter(move |view| view.turn_of.is_none() && view.zone.file == file)
        .map(|view| (view.id, view.zone))
}

/// The slices of its file in turn, as the song has them. Outside of the mode Slice each sample
/// stands alone.
pub(super) fn set_of(shown: &Shown, view: &ZoneView) -> Vec<Piece> {
    let set = match is_slicing(shown) && view.turn_of.is_none() {
        true => slice_set(view.id, file_zones(shown.data, view.zone.file)),
        false => Vec::new(),
    };
    if set.is_empty() {
        return vec![(view.id, view.zone)];
    }
    set
}

fn place(set: &[Piece], id: ZoneId) -> usize {
    set.iter().position(|piece| piece.0 == id).unwrap_or(0)
}

/// What the window says of the slices, for the sample that is open.
pub(super) fn of_the_set(
    shown: &Shown,
    view: &ZoneView,
    set: &[Piece],
) -> impl Iterator<Item = (u16, f64)> + use<> {
    let settings = settings(shown, set);
    let way = WAYS.iter().position(|way| *way == settings.way);
    let is_custom = set.len() > 1 && slice_mapping(set, settings.mapping).is_none();
    let order = ORDERS.iter().position(|order| *order == settings.mapping);
    let order = order.filter(|_| !is_custom).map_or(CUSTOM, |n| n as f64);
    let numbers = [
        (CUT_BY, way.expect("all ways") as f64),
        (SENSITIVITY, settings.sensitivity.into()),
        (DIVISION, settings.division as f64),
        (TEMPO, settings.bpm.unwrap_or(view.tempo.0)),
        (PARTS, settings.count as f64),
        (FIRST_KEY, settings.first.into()),
        (ORDER, order),
        (SLICE_KEY, view.zone.root.into()),
        (BORDER, view.zone.start as f64 / FRAMES),
    ];
    // As the numbers of the window keep them. Otherwise one that is too high would look turned.
    let clamped = |(id, value)| {
        let known = NUMBERS.iter().find(|known| known.id == id);
        (id, known.expect("one of them").clamp(value))
    };
    numbers.into_iter().map(clamped)
}

fn settings(shown: &Shown, set: &[Piece]) -> Settings {
    shown.own::<Sounding>().cutting.settings.get().of(set)
}

/// What a hand changes at the slices. None if it holds or has turned another number.
pub(super) fn turn(
    numbers: &BTreeMap<u16, f64>,
    before: &BTreeMap<u16, f64>,
    shown: &Shown,
    view: &ZoneView,
    set: &[Piece],
) -> Option<Turned> {
    let is_new = |id| numbers[&id] != before[&id];
    if is_new(SLICE_KEY) {
        let edit = SliceEdit::Key(numbers[&SLICE_KEY].round() as u8);
        return Some(Turned::Once(PanelEvent::Slice(view.id, edit)));
    }
    if is_new(BORDER) {
        return Some(border(numbers[&BORDER], shown, view, set));
    }
    let (_, cut) = cut(numbers, before, shown, view, set)?;
    let edit = cut.edit.map(|edit| PanelEvent::Slice(view.id, edit));
    Some(edit.map_or(NEUTRAL, Turned::Once))
}

/// None if nothing of the cut is new.
fn cut(
    numbers: &BTreeMap<u16, f64>,
    before: &BTreeMap<u16, f64>,
    shown: &Shown,
    view: &ZoneView,
    set: &[Piece],
) -> Option<(Settings, Cut)> {
    let is_new = |id| numbers[&id] != before[&id];
    if !OF_THE_CUT.into_iter().any(is_new) {
        return None;
    }
    let number = |id| numbers[&id].round();
    let old = settings(shown, set);
    let mut next = Settings {
        way: WAYS[number(CUT_BY) as usize],
        sensitivity: number(SENSITIVITY) as u8,
        count: number(PARTS) as usize,
        division: number(DIVISION) as usize,
        first: number(FIRST_KEY) as u8,
        mapping: (ORDERS.get(number(ORDER) as usize).copied()).unwrap_or(old.mapping),
        ..old
    };
    if is_new(TEMPO) {
        // Set back, it follows the file or the song again.
        next.bpm = Some(numbers[&TEMPO]).filter(|bpm| *bpm != view.tempo.0);
    }
    let gives_keys = is_new(FIRST_KEY) || is_new(ORDER);
    let cut = match gives_keys || next.way != Way::Manual {
        true => next.cut(set, view, &shown.data.zones, gives_keys),
        false => Cut::default(),
    };
    Some((next, cut))
}

/// How far the border on the left of this slice can go. None for the first one, and where both are
/// too short.
fn room(set: &[Piece], at: usize) -> Option<(u64, u64)> {
    let left = set.get(at.checked_sub(1)?)?.1.start + MIN_SLICE;
    let right = set[at].1.end.saturating_sub(MIN_SLICE);
    (left <= right).then_some((left, right))
}

fn border(to: f64, shown: &Shown, view: &ZoneView, set: &[Piece]) -> Turned {
    let at = place(set, view.id);
    if at == 0 {
        return NEUTRAL;
    }
    let held = SliceEdit::Move(border_frame(to, set, at));
    let then = match shown.own::<Sounding>().cutting.goes.get() {
        true => SliceEdit::Join,
        false => held.clone(),
    };
    Turned::Slices {
        id: view.id,
        held,
        then,
    }
}

fn border_frame(to: f64, set: &[Piece], at: usize) -> u64 {
    let frame = (to * FRAMES).round() as u64;
    room(set, at).map_or(set[at].1.start, |(low, high)| frame.clamp(low, high))
}

/// A hand has let go of these numbers, and what the song does not keep stays here.
pub(super) fn let_go(own: &Sounding, numbers: &BTreeMap<u16, f64>, shown: &Shown, is_kept: bool) {
    let goes = own.cutting.goes.take();
    let view = sample(shown.data, shown.open)
        .filter(|_| is_kept && shown.open.page == SAMPLE && is_slicing(shown));
    let Some(view) = view else {
        return;
    };
    let set = set_of(shown, view);
    let before = values(shown, view);
    if let Some((settings, cut)) = cut(numbers, &before, shown, view, &set) {
        own.cutting.keep(settings, &cut, view);
    } else if goes
        || (numbers[&BORDER] != before[&BORDER]
            && border_frame(numbers[&BORDER], &set, place(&set, view.id)) != view.zone.start)
    {
        own.cutting.is_by_hand();
    }
}

/// The slices as the hand has them now.
pub(super) struct Slices {
    pub all: Vec<Piece>,
    /// Borders of other sets of this file. They have no grips.
    pub outside: Vec<u64>,
    /// Which of them is open.
    pub chosen: usize,
    /// See [`Cutting::goes`].
    pub goes: bool,
}

impl Slices {
    /// None outside of the mode Slice.
    pub fn in_hand(shown: &Shown, view: &ZoneView, turned: &Turned) -> Option<Self> {
        // The model cuts no sample into slices that takes turns with another one.
        if !is_slicing(shown) || view.turn_of.is_some() {
            return None;
        }
        let mut all = set_of(shown, view);
        let ids: HashSet<_> = all.iter().map(|piece| piece.0).collect();
        let mut outside: Vec<_> = file_zones(shown.data, view.zone.file)
            .filter(|(id, _)| !ids.contains(id))
            .flat_map(|(_, zone)| [zone.start, zone.end])
            .collect();
        outside.sort_unstable();
        outside.dedup();
        let mut chosen = place(&all, view.id);
        match turned {
            Turned::Zone(id, zone) => {
                let at = place(&all, *id);
                all[at].1 = *zone;
            }
            Turned::Slices { held, .. } => slide(&mut all, chosen, held),
            Turned::Once(PanelEvent::Slice(_, SliceEdit::Key(key))) => {
                let old = all[chosen].1.root;
                if let Some(other) = all.iter_mut().find(|piece| piece.1.root == *key) {
                    other.1.root = old;
                }
                all[chosen].1.root = *key;
            }
            Turned::Once(PanelEvent::Slice(_, SliceEdit::Cut(frames, first, map))) => {
                all = cut_at(&all, view.id, frames.clone(), *first, *map);
                let is_after = |piece: &Piece| piece.1.start <= view.zone.start;
                chosen = all.partition_point(is_after).saturating_sub(1);
            }
            _ => {}
        }
        let goes = shown.own::<Sounding>().cutting.goes.get();
        Some(Self {
            all,
            outside,
            chosen,
            goes,
        })
    }

    /// From the beginning of the first one to the end of the last one.
    pub fn ends(&self) -> (u64, u64) {
        (self.all[0].1.start, self.all[self.all.len() - 1].1.end)
    }
}

fn order((id, zone): Piece) -> (u64, u64, ZoneId) {
    (zone.start, zone.end, id)
}

fn contains((_, zone): Piece, frame: u64) -> bool {
    (zone.start..zone.end).contains(&frame)
}

fn slide(all: &mut [Piece], at: usize, edit: &SliceEdit) {
    match edit {
        SliceEdit::Move(frame) if at > 0 => {
            all[at - 1].1.end = *frame;
            all[at].1.start = *frame;
        }
        SliceEdit::Shift(way) => {
            for (_, zone) in all {
                zone.start = zone.start.saturating_add_signed(*way);
                zone.end = zone.end.saturating_add_signed(*way);
            }
        }
        _ => {}
    }
}

/// Steps through the file when a slice is open, stopping at either end.
pub(super) fn open_beside(panel: &mut Panel, way: i8, cx: &mut Context<Panel>) -> bool {
    let Some(view) = sample(&panel.data, panel.open)
        .filter(|view| view.turn_of.is_none() && panel.value(MODE, cx) == SLICE)
    else {
        return false;
    };
    let here = order((view.id, view.zone));
    let all = file_zones(&panel.data, view.zone.file).map(order);
    let next = if way < 0 {
        all.filter(|place| *place < here).max()
    } else {
        all.filter(|place| *place > here).min()
    };
    if let Some((_, _, id)) = next {
        open(panel, id, cx);
    }
    true
}

pub(super) fn open(panel: &mut Panel, id: ZoneId, cx: &mut Context<Panel>) {
    let chosen = Some(id.raw());
    if panel.open.chosen != chosen {
        let open = panel.open;
        panel.show(Open { chosen, ..open }, cx);
    }
}

pub(super) fn slices(panel: &Panel, cx: &App) -> Option<Slices> {
    let shown = panel.family.as_ref()?.1.read(cx).shown();
    let view = sample(shown.data, shown.open)?;
    Slices::in_hand(&shown, view, &NEUTRAL)
}

/// Takes the border on the left of the open slice away. Both halves of the sound stay.
pub(super) fn join(panel: &mut Panel, cx: &mut Context<Panel>) {
    let Some(slices) = slices(panel, cx).filter(|slices| slices.chosen > 0) else {
        return;
    };
    let [left, right] = [slices.chosen - 1, slices.chosen].map(|n| slices.all[n].0);
    open(panel, left, cx);
    panel.tell(cx, |own: &mut Sounding| own.cutting.is_by_hand());
    panel.sync_numbers(cx);
    cx.emit(PanelEvent::Slice(right, SliceEdit::Join));
}

/// Whether other recordings take turns with this sample. The model does not cut it then.
pub(super) fn has_turns(data: &PanelData, id: ZoneId) -> bool {
    data.samples().any(|view| view.turn_of == Some(id))
}

/// A press auditions the slice there. It can cut only the slice that was already open.
pub(super) fn press(panel: &mut Panel, frame: f64, cx: &mut Context<Panel>) {
    let Some(slices) = slices(panel, cx) else {
        return;
    };
    let frame = frame.max(0.).round() as u64;
    let chosen = slices.all[slices.chosen];
    let all = || file_zones(&panel.data, chosen.1.file);
    let piece = slices
        .all
        .iter()
        .copied()
        .find(|piece| contains(*piece, frame));
    let piece = piece.or_else(|| {
        all()
            .filter(|piece| contains(*piece, frame))
            .min_by_key(|piece| order(*piece))
    });
    let Some((id, zone)) = piece else {
        let nearest = all().min_by_key(|piece| {
            let (_, zone) = *piece;
            let distance = frame.abs_diff(frame.clamp(zone.start, zone.end));
            (distance, order(*piece))
        });
        if let Some((id, _)) = nearest {
            open(panel, id, cx);
        }
        return;
    };
    let by_hand = WAYS.get(panel.numbers(cx).value(CUT_BY) as usize) == Some(&Way::Manual);
    let cuts = by_hand && !has_turns(&panel.data, id);
    let room = zone.start + MIN_SLICE..=zone.end.saturating_sub(MIN_SLICE);
    if id == chosen.0 && cuts && room.contains(&frame) {
        open(panel, id, cx);
        let order = panel.numbers(cx).value(ORDER) as usize;
        let map = ORDERS.get(order).copied().unwrap_or_default();
        panel.tell(cx, |own: &mut Sounding| own.cutting.is_by_hand());
        cx.emit(PanelEvent::Slice(id, SliceEdit::Insert(frame, map)));
    } else {
        stage::audition(panel, id, cx);
    }
}

/// The names and the steps of the numbers that depend on the sample.
pub(super) fn notes(shown: &Shown, view: &ZoneView, slices: &Slices) -> Vec<(u16, Note)> {
    let bpm = shown.values.get(&TEMPO).copied().unwrap_or(view.tempo.0);
    let name = match view.tempo.1 {
        _ if bpm != view.tempo.0 => t!("BPM"),
        true => t!("File BPM"),
        false => t!("Project BPM"),
    };
    let tempo = Note {
        name: Some(name),
        says: Some(format!("{bpm:.2}")),
        usual: Some(view.tempo.0),
        ..Note::default()
    };
    let (n, count) = (slices.chosen + 1, slices.all.len());
    let key = key_name(slices.all[slices.chosen].1.root);
    let border = Note {
        // The first slice has none, and the keys reach it all the same.
        whole_name: (n == 1).then(|| t!("Start")),
        tip: Some(t!("Slice {n} of {count}, {key}", n, count, key)),
        ..Note::default()
    };
    vec![(TEMPO, tempo), (BORDER, border)]
}

/// How many there are, or why there are no others.
pub(super) fn says(own: &Sounding, slices: &Slices) -> String {
    let (file, notice) = (slices.all[0].1.file, own.cutting.notice.borrow());
    let notice = notice.as_ref().filter(|(of, _)| *of == file);
    notice.map_or_else(
        || t!(slices.all.len(), "{n} slice" | "{n} slices"),
        |(_, notice)| notice.clone(),
    )
}

impl Panel {
    pub(in crate::effect_panel) fn sampler_family(&self, cx: &App) -> Option<&Entity<Live>> {
        let (_, live) = self.family.as_ref()?;
        let is_sampler = live.read(cx).shown().has_own::<Sounding>();
        is_sampler.then_some(live)
    }

    /// The next key that somebody plays, and the hits that still come, are for the slice that is
    /// open and for no other one.
    pub(in crate::effect_panel) fn check_waiting(&mut self, cx: &mut Context<Self>) {
        let Some(live) = self.sampler_family(cx) else {
            return;
        };
        let is_here = self.open.page == SAMPLE && self.value(MODE, cx) == SLICE;
        let is_here = is_here && !self.is_browsing();
        let open = sample(&self.data, self.open).filter(|_| is_here);
        let id = open.map(|view| view.id);
        let in_use = |set: &Entity<Parameters>| set.read(cx).in_use().iter().any(Option::is_some);
        let is_busy = self.sets().any(in_use);
        let shown = live.read(cx).shown();
        let cutting = &shown.own::<Sounding>().cutting;
        let mut edit = None;
        // The hits of a file that cannot be read never come.
        let readable = open.filter(|view| view.state != FileState::Damaged);
        if cutting.waiting.get() != readable.map(|view| (view.id, view.zone.file)) {
            cutting.stops_waiting();
        } else if let Some(view) = readable
            && cutting.waiting.get().is_some()
            && (view.analysis.is_some() || matches!(view.state, FileState::Unsupported(_)))
            && !is_busy
        {
            let set = set_of(&shown, view);
            let mut settings = settings(&shown, &set);
            let cut = settings.cut(&set, view, &self.data.zones, false);
            cutting.keep(settings, &cut, view);
            edit = cut.edit.map(|edit| PanelEvent::Slice(view.id, edit));
        }
        if self.selection.learn != id {
            self.selection.learn = None;
        }
        if let Some(edit) = edit {
            cx.emit(edit);
        }
    }

    pub(in crate::effect_panel) fn forget_cut(&self, cx: &App) {
        if let Some(live) = self.sampler_family(cx) {
            live.read(cx)
                .shown()
                .own::<Sounding>()
                .cutting
                .stops_waiting();
        }
    }
}
