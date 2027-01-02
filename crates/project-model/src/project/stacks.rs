//! Track order belongs to siblings. Resolve parent edges independently of routing.
use std::collections::{BTreeMap, BTreeSet};

use crate::{Document, Field, Project, Track, TrackId, TrackKind, project::value::Birth};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StackKind {
    Folder,
    Summing,
}

impl Project {
    pub(crate) fn refresh_stacks(&mut self, doc: &Document, dirty: &mut BTreeSet<TrackId>) {
        // Keep deleted ancestors in the walk. A child moved in concurrently
        // takes its missing parent's place, including its order among siblings.
        let mut pending: Vec<_> = self.tracks.keys().copied().collect();
        let mut order = BTreeMap::new();
        let mut edges = Vec::new();
        while let Some(id) = pending.pop() {
            if order.contains_key(&id) {
                continue;
            }
            let Some(record) = doc.record(id.0) else {
                continue;
            };
            order.insert(id, record.integer(Field::ORDER).unwrap_or(0));
            if let Some(entry) = record.entry(Field::STACK)
                && let Some(parent) = record.object(Field::STACK)
                && matches!(
                    doc.record(parent).and_then(|r| r.birth()),
                    Some(Birth::Track(TrackKind::Bus | TrackKind::Folder))
                )
            {
                edges.push((entry.origin, id, TrackId(parent)));
                pending.push(TrackId(parent));
            }
        }
        edges.sort_unstable();
        let mut parents = BTreeMap::new();
        for (_, id, parent) in edges {
            if !crate::project::mixing::leads_to(&parents, parent, id) {
                parents.insert(id, vec![parent]);
            }
        }
        let mut tree = BTreeMap::<_, Vec<_>>::new();
        for &id in order.keys() {
            let parent = parents.get(&id).map(|v| v[0]);
            tree.entry(parent).or_default().push(id);
        }
        for ids in tree.values_mut() {
            ids.sort_by_key(|id| (order[id], *id));
        }
        self.children.clear();
        let mut walk = vec![(None, None)];
        while let Some((node, mut live)) = walk.pop() {
            if let Some(id) = node
                && let Some(track) = self.tracks.get_mut(&id)
            {
                if track.stack != live {
                    dirty.insert(id);
                    track.stack = live;
                }
                self.children.entry(live).or_default().push(id);
                live = node;
            }
            if let Some(children) = tree.get(&node) {
                walk.extend(children.iter().rev().map(|&id| (Some(id), live)));
            }
        }
        // Tracks of one change, as in a new project, go by their place.
        let mut births: Vec<_> = self.births.0.iter().map(|(&id, &at)| (at, id)).collect();
        births.sort_unstable();
        for (created, (_, id)) in births.into_iter().enumerate() {
            if let Some(track) = self.tracks.get_mut(&id)
                && track.created != created
            {
                track.created = created;
                dirty.insert(id);
            }
        }
    }

    /// A bus that has left its stack keeps its row as long as regions lie on it.
    pub(crate) fn refresh_rows(&mut self, doc: &Document, dirty: &mut BTreeSet<TrackId>) {
        for t in self.tracks.values_mut() {
            let shown = t.kind != TrackKind::Bus
                || self.placed.contains_key(&t.id)
                || t.stack.is_some()
                || self.children.contains_key(&Some(t.id))
                || doc.record(t.id.0).is_some_and(|r| r.flag(Field::SHOWN));
            if std::mem::replace(&mut t.is_shown, shown) != shown {
                dirty.insert(t.id);
            }
        }
    }

    pub fn stack_kind(&self, id: TrackId) -> Option<StackKind> {
        match self.track(id)?.kind {
            TrackKind::Folder => Some(StackKind::Folder),
            TrackKind::Bus if !self.subtracks(id).is_empty() => Some(StackKind::Summing),
            _ => None,
        }
    }

    pub fn subtracks(&self, id: TrackId) -> &[TrackId] {
        self.siblings(Some(id))
    }

    pub(crate) fn siblings(&self, parent: Option<TrackId>) -> &[TrackId] {
        self.children.get(&parent).map_or(&[], Vec::as_slice)
    }

    pub fn ancestors(&self, id: TrackId) -> impl Iterator<Item = TrackId> + '_ {
        std::iter::successors(self.track(id).and_then(|t| t.stack), |&p| {
            self.track(p)?.stack
        })
    }

    pub fn remote_faders(&self, id: TrackId) -> impl Iterator<Item = TrackId> + '_ {
        self.ancestors(id)
            .take_while(|p| self.tracks[p].kind == TrackKind::Folder)
    }

    /// Apply a folder's gain at the last strip it controls on this path.
    /// Its mute still closes every strip, including pre-fader sends.
    pub fn volume_downstream(&self, mut to: Option<TrackId>, folder: TrackId) -> bool {
        while let Some(id) = to {
            if self.remote_faders(id).any(|p| p == folder) {
                return true;
            }
            to = self.track(id).and_then(|t| t.output);
        }
        false
    }

    pub fn home(&self, id: TrackId) -> TrackId {
        self.ancestors(id)
            .find(|p| self.tracks[p].kind == TrackKind::Bus)
            .unwrap_or(TrackId::OUTPUT)
    }

    pub fn descendants(&self, id: TrackId) -> impl Iterator<Item = TrackId> + '_ {
        let mut pending: Vec<_> = self.subtracks(id).iter().rev().copied().collect();
        std::iter::from_fn(move || {
            let next = pending.pop()?;
            pending.extend(self.subtracks(next).iter().rev());
            Some(next)
        })
    }

    /// First strips with sound, stopping at summing buses.
    pub fn controlled_strips(&self, id: TrackId) -> Vec<TrackId> {
        let mut strips = Vec::new();
        let mut pending = vec![id];
        while let Some(id) = pending.pop() {
            if self.stack_kind(id) == Some(StackKind::Folder) {
                pending.extend(self.subtracks(id).iter().rev());
            } else {
                strips.push(id);
            }
        }
        strips
    }

    pub fn track_roots(&self, ids: &[TrackId]) -> Vec<TrackId> {
        let chosen: BTreeSet<_> = ids.iter().copied().collect();
        self.track_order()
            .into_iter()
            .map(|t| t.id)
            .filter(|&id| chosen.contains(&id) && !self.ancestors(id).any(|p| chosen.contains(&p)))
            .collect()
    }

    pub fn with_subtracks(&self, ids: &[TrackId]) -> Vec<TrackId> {
        self.track_roots(ids)
            .into_iter()
            .flat_map(|id| std::iter::once(id).chain(self.descendants(id)))
            .collect()
    }

    /// Hidden buses follow the rows, Stereo Out stays last.
    pub fn track_order(&self) -> Vec<&Track> {
        let mut tracks = Vec::with_capacity(self.tracks.len() + 1);
        for &id in self.siblings(None) {
            tracks.push(&self.tracks[&id]);
            if !self.subtracks(id).is_empty() {
                tracks.extend(self.descendants(id).map(|t| &self.tracks[&t]));
            }
        }
        tracks.sort_by_key(|t| !t.is_shown);
        tracks.push(&self.main_output.0);
        tracks
    }

    /// The mixer keeps standalone buses together after the last stack.
    pub fn strips_in_order(&self) -> Vec<&Track> {
        let mut tracks = self.track_order();
        tracks.sort_by_key(|t| match t.kind {
            TrackKind::Output => (2, 0, t.id),
            TrackKind::Bus if t.stack.is_none() && self.subtracks(t.id).is_empty() => {
                (1, t.order, t.id)
            }
            _ => (0, 0, TrackId::OUTPUT),
        });
        tracks
    }
}
