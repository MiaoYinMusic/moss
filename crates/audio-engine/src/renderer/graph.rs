//! Connections are compiled once, including closed ones. Opening a send must
//! never change either the order of the processors or the delay of a path.

use crate::engine::playback_plan::{MAX_SENDS, PlanTrack, TrackKey};

#[derive(Debug, Default)]
pub(crate) struct Graph {
    pub order: Vec<usize>,
    pub has_detectors: bool,
    pub nodes: Vec<Node>,
}

#[derive(Debug, Default)]
pub(crate) struct Node {
    pub rank: usize,
    pub edges: Vec<Edge>,
    pub has_input: bool,
    /// (destination, slot), where zero takes an extra instrument pair. Separate from faders and the bounded send list.
    pub detectors: Vec<(usize, usize)>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Edge {
    /// None is the final mix.
    pub to: Option<usize>,
    /// None is the track output.
    pub send: Option<usize>,
    slot: Option<usize>,
}

impl Graph {
    pub fn new(tracks: &[PlanTrack], places: &[(TrackKey, usize)]) -> Self {
        let place = |key| {
            places
                .binary_search_by_key(&key, |p| p.0)
                .ok()
                .map(|i| places[i].1)
        };
        let mut nodes: Vec<_> = tracks
            .iter()
            .map(|track| {
                let mut edges = Vec::with_capacity(1 + track.sends.len().min(MAX_SENDS));
                edges.push(Edge {
                    to: track.output.and_then(place),
                    send: None,
                    slot: None,
                });
                for (i, send) in track.sends.iter().take(MAX_SENDS).enumerate() {
                    if let Some(to) = place(send.to) {
                        edges.push(Edge {
                            to: Some(to),
                            send: Some(i),
                            slot: None,
                        });
                    }
                }
                Node {
                    edges,
                    ..Node::default()
                }
            })
            .collect();

        for (to, track) in tracks.iter().enumerate() {
            if let Some((key, 1..=15)) = track.input
                && let Some(from) = place(key)
            {
                nodes[from].edges.push(Edge {
                    to: Some(to),
                    send: None,
                    slot: Some(0),
                });
            }
            for (slot, key) in track.side_chains.iter().enumerate().skip(1) {
                if let Some(from) = key.and_then(place) {
                    nodes[from].edges.push(Edge {
                        to: Some(to),
                        send: None,
                        slot: Some(slot),
                    });
                }
            }
        }
        for node in &mut nodes {
            node.edges.sort_by_key(|e| e.to.map(|i| tracks[i].key));
        }
        let mut order = Self::order(&mut nodes, places);
        // Prefer sources before independent destinations, so a removed
        // send can usually keep feeding the old bus while it fades out.
        let mut depth = vec![0; tracks.len()];
        for &from in &order {
            for to in nodes[from].edges.iter().filter_map(|edge| edge.to) {
                depth[to] = depth[to].max(depth[from] + 1);
            }
        }
        order.sort_unstable_by_key(|&i| (depth[i], tracks[i].key));
        for (rank, &place) in order.iter().enumerate() {
            let node = &mut nodes[place];
            node.rank = rank;
            node.edges.retain(|edge| {
                if let (Some(to), Some(slot)) = (edge.to, edge.slot) {
                    node.detectors.push((to, slot));
                    return false;
                }
                true
            });
        }
        let has_detectors = nodes.iter().any(|n| !n.detectors.is_empty());
        Self {
            nodes,
            order,
            has_detectors,
        }
    }

    fn order(nodes: &mut [Node], places: &[(TrackKey, usize)]) -> Vec<usize> {
        // Depth first, in key order at both the roots and the branches.
        // Only an edge back into the current path closes a circle.
        let mut visited = vec![false; nodes.len()];
        let mut visiting = visited.clone();
        let mut path = Vec::new();
        let mut order = Vec::new();
        for &(_, root) in places {
            if visited[root] {
                continue;
            }
            path.push((root, 0));
            visiting[root] = true;
            while let Some((from, next)) = path.pop() {
                let Some(edge) = nodes[from].edges.get(next) else {
                    visiting[from] = false;
                    visited[from] = true;
                    order.push(from);
                    continue;
                };
                if let Some(to) = edge.to
                    && visiting[to]
                {
                    nodes[from].edges.remove(next);
                    path.push((from, next));
                    continue;
                }
                path.push((from, next + 1));
                if let Some(to) = edge.to {
                    nodes[to].has_input = true;
                    if !visited[to] {
                        path.push((to, 0));
                        visiting[to] = true;
                    }
                }
            }
        }
        order.reverse();
        order
    }
}
