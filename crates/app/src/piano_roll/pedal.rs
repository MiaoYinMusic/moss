//! The sustain pedal as people play it: pressed for a while and let go. In MIDI
//! these are events with values, and a pedal that knows how far down it is sends
//! many of them.

use std::ops::Range;

use moss_project_model::{Control, ControlKind, TICKS_PER_SHOWN_TICK, Ticks};

/// Times are those of the source.
#[derive(Clone, Debug, PartialEq)]
pub struct Press {
    pub start: Ticks,
    pub end: Ticks,
    /// On the way down, while it is down, and on the way up. Those belong together:
    /// a press that moves without them would leave the pedal half down.
    pub events: Vec<Control>,
    /// Which of them presses it. `None` if it was down before the region began.
    pub down: Option<usize>,
    /// Which of them lets it go. `None` if it stays down until the region ends.
    pub up: Option<usize>,
}

pub fn is_down(amount: f32) -> bool {
    amount >= ControlKind::PEDAL_DOWN
}

/// `events` are those of the region in order, including one right at its end.
/// `before` is where the pedal stands when the region begins.
pub fn presses(events: &[Control], region: Range<Ticks>, before: f32) -> Vec<Press> {
    // The events that press it and let it go, as places in `events`.
    let mut turns: Vec<(Option<usize>, Option<usize>)> = Vec::new();
    let mut now = is_down(before);
    if now {
        turns.push((None, None));
    }
    for (i, event) in events.iter().enumerate() {
        if is_down(event.amount) == now {
            continue;
        }
        now = !now;
        match turns.last_mut() {
            Some((_, up)) if !now => *up = Some(i),
            // Nobody would hear it.
            _ if event.tick >= region.end => {}
            _ => turns.push((Some(i), None)),
        }
    }
    // Where the events of each press begin, and where they end.
    let mut first = Vec::with_capacity(turns.len());
    let mut last = Vec::with_capacity(turns.len());
    let mut from = 0;
    for (i, &(down, up)) in turns.iter().enumerate() {
        first.push(match down {
            Some(down) if i == 0 => at_rest(&events[..down], Some(before)).1,
            Some(down) => from + at_rest(&events[from..down], None).1,
            None => 0,
        });
        from = up.unwrap_or(events.len());
        let next = turns.get(i + 1).and_then(|(down, _)| *down);
        let gap = &events[from..next.unwrap_or(events.len())];
        last.push(from + at_rest(gap, None).0);
    }
    let parts = turns.iter().zip(first.into_iter().zip(last));
    parts
        .map(|(&(down, up), (first, last))| Press {
            start: down.map_or(region.start, |i| events[i].tick),
            end: up.map_or(region.end, |i| events[i].tick),
            events: events[first..last].to_vec(),
            down: down.map(|i| i - first),
            up: up.map(|i| i - first),
        })
        // Let go right where the region begins, it is not heard there.
        .filter(|press| press.down.is_some() || press.end > region.start)
        .collect()
}

/// Between two presses the pedal is up the furthest for a while. Gives how many
/// events lead there, and after how many it leaves again.
fn at_rest(gap: &[Control], before: Option<f32>) -> (usize, usize) {
    let amounts = gap.iter().map(|c| c.amount);
    let lowest = amounts.chain(before).fold(1.0, f32::min);
    let is_lowest = |c: &Control| c.amount <= lowest;
    let arrives = gap.iter().position(is_lowest).map_or(0, |i| i + 1);
    let leaves = gap.iter().rposition(is_lowest).map_or(0, |i| i + 1);
    (arrives, leaves)
}

impl Press {
    /// From its first event to its last one.
    pub fn span(&self) -> Range<Ticks> {
        let first = self.events.first().map_or(self.start, |c| c.tick);
        let last = self.events.last().map_or(self.end, |c| c.tick);
        first.min(self.start)..last.max(self.end)
    }

    /// Its events if it begins or ends at `to`. If nothing lets it go, there is no
    /// event that could do so at another time.
    pub fn resized(&self, edge: Edge, to: Ticks) -> Vec<Control> {
        let (moving, was) = match edge {
            Edge::Start => (self.down.map(|down| 0..down + 1), self.start),
            Edge::End => (self.up.map(|up| up..self.events.len()), self.end),
        };
        let mut moved = self.events[moving.unwrap_or(0..0)].to_vec();
        for event in &mut moved {
            event.tick += to - was;
        }
        if edge == Edge::Start
            && let Some((index, down)) = self.down.zip(moved.last_mut())
        {
            // It passes those that are left of it now, so it takes their value.
            let held = &self.events[index..self.up.unwrap_or(self.events.len())];
            if let Some(last) = held.iter().rfind(|c| c.tick <= to) {
                down.amount = last.amount;
            }
        }
        moved
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Start,
    End,
}

/// How far the chosen presses can move together, to the left and to the right, until
/// one of them meets another press or an end of the region.
pub fn room(
    presses: &[Press],
    region: &Range<Ticks>,
    is_chosen: impl Fn(&Press) -> bool,
) -> (Ticks, Ticks) {
    let (mut left, mut right) = (Ticks::MIN, Ticks::MAX);
    for (i, press) in presses.iter().enumerate() {
        if !is_chosen(press) {
            continue;
        }
        let span = press.span();
        let before = i.checked_sub(1).map(|i| &presses[i]);
        let after = presses.get(i + 1);
        if before.is_none_or(|it| !is_chosen(it)) {
            let free = before.map_or(region.start, |it| it.span().end + TICKS_PER_SHOWN_TICK);
            left = left.max(free - span.start);
        }
        if after.is_none_or(|it| !is_chosen(it)) {
            let free = after.map_or(region.end, |it| it.span().start - TICKS_PER_SHOWN_TICK);
            right = right.min(free - span.end);
        }
    }
    (left.min(0), right.max(0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use moss_project_model::ControlId;

    fn events(list: &[(Ticks, i32)]) -> Vec<Control> {
        let events = list.iter().enumerate();
        events
            .map(|(i, &(tick, number))| Control {
                id: ControlId::from_raw(i as u128 + 1),
                hold: Default::default(),
                tick,
                kind: ControlKind::Controller(64),
                amount: number as f32 / 127.0,
                bend: Default::default(),
            })
            .collect()
    }

    /// `(start, end, ids)`
    fn of(list: &[(Ticks, i32)], before: f32) -> Vec<(Ticks, Ticks, Vec<u128>)> {
        let presses = presses(&events(list), 0..1_000, before);
        let ids = |press: &Press| press.events.iter().map(|c| c.id.raw()).collect();
        (presses.iter())
            .map(|press| (press.start, press.end, ids(press)))
            .collect()
    }

    #[test]
    fn a_press_has_the_two_events_around_it() {
        assert_eq!(of(&[], 0.0), []);
        assert_eq!(
            of(&[(10, 127), (20, 0), (30, 64), (40, 63)], 0.0),
            [(10, 20, vec![1, 2]), (30, 40, vec![3, 4])]
        );
        // It is let go and pressed again at one moment.
        assert_eq!(
            of(&[(10, 127), (20, 0), (20, 127), (40, 0)], 0.0),
            [(10, 20, vec![1, 2]), (20, 40, vec![3, 4])]
        );
        // Events that change nothing belong to nobody.
        assert_eq!(
            of(&[(5, 0), (10, 127), (20, 0), (25, 0), (30, 127)], 0.0),
            [(10, 20, vec![2, 3]), (30, 1_000, vec![5])]
        );
    }

    #[test]
    fn a_press_can_reach_over_both_ends_of_the_region() {
        assert_eq!(of(&[], 1.0), [(0, 1_000, vec![])]);
        assert_eq!(
            of(&[(20, 0), (990, 127)], 1.0),
            [(0, 20, vec![1]), (990, 1_000, vec![2])]
        );
        // One right at the end lets go, but does not press.
        assert_eq!(of(&[(20, 127), (1_000, 0)], 0.0), [(20, 1_000, vec![1, 2])]);
        assert_eq!(of(&[(1_000, 127)], 0.0), []);
    }

    #[test]
    fn the_way_down_and_the_way_up_belong_to_a_press() {
        let list = [
            (10, 20),
            (20, 90),
            (30, 127),
            (40, 70),
            (50, 40),
            (60, 10),
            (70, 30),
            (80, 100),
            (90, 20),
            (100, 0),
            (110, 5),
            (120, 0),
        ];
        assert_eq!(
            of(&list, 0.0),
            [
                (20, 50, vec![1, 2, 3, 4, 5, 6]),
                (80, 90, vec![7, 8, 9, 10])
            ]
        );
    }

    #[test]
    fn an_edge_takes_its_way_along_and_keeps_the_value_there() {
        let list = [(10, 20), (20, 90), (30, 127), (40, 10), (50, 0)];
        let press = presses(&events(&list), 0..1_000, 0.0).remove(0);
        let moved = |edge, to| {
            let moved = press.resized(edge, to).into_iter();
            moved
                .map(|c| (c.id.raw(), c.tick, (c.amount * 127.0).round() as i32))
                .collect::<Vec<_>>()
        };
        assert_eq!(moved(Edge::Start, 15), [(1, 5, 20), (2, 15, 90)]);
        assert_eq!(moved(Edge::Start, 35), [(1, 25, 20), (2, 35, 127)]);
        assert_eq!(moved(Edge::End, 100), [(4, 100, 10), (5, 110, 0)]);
        let open = presses(&events(&list[..3]), 0..1_000, 0.0).remove(0);
        assert_eq!(open.resized(Edge::End, 500), []);
        assert_eq!(press.span(), 10..50);
    }

    #[test]
    fn presses_stop_at_each_other() {
        const T: Ticks = TICKS_PER_SHOWN_TICK;
        let list = [100, 200, 300, 400, 600, 700].map(|t| t * T);
        let list: Vec<_> = (list.into_iter().enumerate())
            .map(|(i, tick)| (tick, if i % 2 == 0 { 127 } else { 0 }))
            .collect();
        let region = 0..1_000 * T;
        let presses = presses(&events(&list), region.clone(), 0.0);
        let room = |chosen: &[Ticks]| {
            let (left, right) = room(&presses, &region, |p| chosen.contains(&(p.start / T)));
            (left / T, right / T)
        };
        assert_eq!(room(&[100]), (-100, 99));
        assert_eq!(room(&[300]), (-99, 199));
        assert_eq!(room(&[300, 600]), (-99, 300));
        assert_eq!(room(&[100, 600]), (-100, 99));
        assert_eq!(room(&[100, 300, 600]), (-100, 300));
    }
}
