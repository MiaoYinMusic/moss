//! Work out cuts and keys from the slice settings.
use super::*;
use moss_project_model::{SliceEdit, SliceMapping, ZoneId, free_slice_keys, slice_mapping};
use moss_project_session::{FileState, SliceBy};

pub(in crate::effect_panel) type Piece = (ZoneId, Zone);

/// What cuts a sample.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::effect_panel) enum Way {
    Manual,
    Hits,
    Beats,
    Equal,
}

/// How a window cuts a sample. The song has only the slices.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::effect_panel) struct Settings {
    pub(in crate::effect_panel) way: Way,
    pub(in crate::effect_panel) sensitivity: u8,
    pub(in crate::effect_panel) count: usize,
    pub(in crate::effect_panel) division: usize,
    /// None for that of the file or of the song.
    pub(in crate::effect_panel) bpm: Option<f64>,
    pub(in crate::effect_panel) first: u8,
    pub(in crate::effect_panel) mapping: SliceMapping,
}

/// What comes of settings: what the song has to do, and what a person reads about it.
#[derive(Clone, Debug, Default, PartialEq)]
pub(in crate::effect_panel) struct Cut {
    pub(in crate::effect_panel) edit: Option<SliceEdit>,
    pub(in crate::effect_panel) notice: String,
    /// The hits of the file are still to come.
    pub(in crate::effect_panel) waits: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            way: Way::Manual,
            sensitivity: 70,
            count: 8,
            division: 2,
            bpm: None,
            first: 36,
            mapping: SliceMapping::Chromatic,
        }
    }
}

impl Settings {
    /// With what the slices say of them by themselves.
    pub(in crate::effect_panel) fn of(mut self, set: &[Piece]) -> Self {
        if set.len() > 1 || set[0].1.keys == (set[0].1.root, set[0].1.root) {
            self.first = set[0].1.root;
            if set.len() > 1
                && let Some(map) = slice_mapping(set, self.mapping)
            {
                self.mapping = map;
            }
        }
        if set.len() > 1 {
            self.count = set.len();
        }
        self
    }

    /// Cuts the sample again, or with `remap` gives other keys to the slices that are there. Next
    /// to other samples the first key can move.
    pub(in crate::effect_panel) fn cut(
        &mut self,
        set: &[Piece],
        view: &ZoneView,
        zones: &[ZoneView],
        remap: bool,
    ) -> Cut {
        let mut cut = Cut::default();
        let is_damaged = view.state == FileState::Damaged;
        if !remap && self.way == Way::Hits && (view.analysis.is_none() || is_damaged) {
            cut.notice = match view.state {
                FileState::Damaged => String::new(),
                FileState::Unsupported(_) => t!("Can't be read yet").into(),
                _ => {
                    cut.waits = true;
                    t!("Waiting for hits…").into()
                }
            };
            return cut;
        }
        match self.cuts(set, view, remap) {
            Ok((frames, limited)) => {
                if limited {
                    cut.notice = t!("Kept strongest hits").into()
                }
                let others = others(zones, set);
                match free_slice_keys(&others, frames.len() + 1, self.first, self.mapping) {
                    // A person who turns First Key may want to layer samples.
                    Some(key) if !remap => self.first = key,
                    Some(key) if key == self.first => {}
                    _ => cut.notice = t!("Shares keys with others").into(),
                }
                cut.edit = Some(SliceEdit::Cut(frames, self.first, self.mapping));
            }
            Err(why) => cut.notice = why,
        }
        cut
    }

    fn cuts(self, set: &[Piece], view: &ZoneView, remap: bool) -> Result<(Vec<u64>, bool), String> {
        let capacity = self.mapping.keys(self.first).len();
        let start = set[0].1.start;
        let end = set.last().unwrap().1.end;
        let existing: Vec<_> = set.iter().skip(1).map(|s| s.1.start).collect();
        let by = if remap {
            SliceBy::Frames(&existing)
        } else {
            match self.way {
                Way::Manual => SliceBy::Frames(&existing),
                Way::Equal => SliceBy::Equal(self.count),
                Way::Beats => SliceBy::Beats(
                    SliceBy::DIVISIONS[self.division],
                    self.bpm.unwrap_or(view.tempo.0),
                ),
                Way::Hits => SliceBy::Transients(
                    view.analysis.as_deref().ok_or(t!("No hits yet"))?,
                    self.sensitivity,
                ),
            }
        };
        by.borders(start, end, capacity).map_err(|e| match e {
            moss_project_model::EditError::SliceLimit(n) => {
                t!("Only {count} fit through G8", count = n)
            }
            _ => widgets::words::say(&e.to_string()),
        })
    }
}

/// The slices that [`SliceEdit::Cut`] makes. All of them have the name of this one, because the
/// song gives them names of their own.
pub(in crate::effect_panel) fn cut_at(
    set: &[Piece],
    id: ZoneId,
    mut frames: Vec<u64>,
    first: u8,
    map: SliceMapping,
) -> Vec<Piece> {
    let mut z = set[0].1;
    frames.push(set[set.len() - 1].1.end);
    let pieces = frames.into_iter().zip(map.keys(first)).map(|(end, key)| {
        z.end = end;
        z.root = key;
        let piece = (id, z);
        z.start = end;
        piece
    });
    pieces.collect()
}

fn others(zones: &[ZoneView], set: &[Piece]) -> Vec<Zone> {
    let others = zones.iter().filter(|s| set.iter().all(|p| p.0 != s.id));
    others.map(|s| s.zone).collect()
}
