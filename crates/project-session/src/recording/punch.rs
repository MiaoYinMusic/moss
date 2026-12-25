use moss_project_model::{MAX_TIME, Ticks};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Punch {
    pub left: Ticks,
    pub right: Ticks,
}

impl Punch {
    pub fn in_cycle(self, (start, end): (Ticks, Ticks)) -> Option<(Ticks, Ticks)> {
        let start = start.max(self.left);
        let end = end.min(self.right);
        (start < end).then_some((start, end))
    }

    /// A gap is time before the next entry. Keep its real length for early keys.
    pub fn place(
        self,
        cycle: Option<(Ticks, Ticks)>,
        first: u32,
        pass: u32,
        tick: Ticks,
    ) -> (usize, Ticks) {
        let Some((start, end)) = cycle else {
            return (pass.saturating_sub(first) as usize, tick.min(self.right));
        };
        if start >= self.right {
            return (0, tick.min(self.right));
        }
        let before = tick - (end - start);
        if pass < first {
            return (0, before);
        }
        let pass = (pass - first) as usize;
        if tick > end {
            // The cycle was made shorter behind the playhead. Playback goes straight on.
            (pass, tick.min(self.right))
        } else if tick >= self.right.min(end) {
            (pass + 1, before)
        } else {
            (pass, tick)
        }
    }

    /// The first pass and tick in the range, counting jumps from `from`.
    pub fn first_entry(self, from: Ticks, cycle: Option<(Ticks, Ticks)>) -> Option<(u32, Ticks)> {
        // At or past the cycle end the engine plays straight on.
        let turn = cycle.filter(|&(_, end)| from < end.min(MAX_TIME));
        let until = turn.map_or(self.right, |(_, end)| end.min(self.right));
        let first = from.max(self.left);
        if first < until {
            return Some((0, first));
        }
        let (start, _) = turn?;
        let next = start.max(self.left);
        (next < until).then_some((1, next))
    }
}

#[test]
fn when_playback_first_reaches_the_punch_range() {
    let punch = Punch {
        left: 100,
        right: 200,
    };
    for (from, cycle, expected) in [
        (50, None, Some((0, 100))),
        (100, None, Some((0, 100))),
        (150, None, Some((0, 150))),
        (200, None, None),
        (250, None, None),
        (50, Some((50, 250)), Some((0, 100))),
        (200, Some((50, 250)), Some((1, 100))),
        (225, Some((150, 250)), Some((1, 150))),
        (50, Some((50, 150)), Some((0, 100))),
        (125, Some((125, 175)), Some((0, 125))),
        (50, Some((50, 100)), None),
        (200, Some((200, 250)), None),
        (0, Some((0, 50)), None),
        (250, Some((250, 300)), None),
        // The first pass can begin outside the cycle, on either side.
        (50, Some((250, 300)), Some((0, 100))),
        (50, Some((0, 50)), Some((0, 100))),
        (75, Some((0, 50)), Some((0, 100))),
        (250, Some((50, 250)), None),
        (275, Some((50, 250)), None),
        (MAX_TIME, Some((50, MAX_TIME + 1)), None),
    ] {
        assert_eq!(
            punch.first_entry(from, cycle),
            expected,
            "{from}, {cycle:?}"
        );
    }
}

#[test]
fn the_gap_belongs_to_the_next_pass_at_its_true_distance() {
    let punch = Punch {
        left: 100,
        right: 200,
    };
    let around = Some((50, 250));
    for (cycle, first, pass, tick, expected) in [
        (None, 0, 0, 75, (0, 75)),
        (None, 0, 0, 100, (0, 100)),
        (None, 0, 0, 225, (0, 200)),
        (around, 0, 0, 199, (0, 199)),
        (around, 0, 0, 200, (1, 0)),
        (around, 0, 1, 50, (1, 50)),
        (around, 0, 1, 100, (1, 100)),
        (around, 1, 0, 240, (0, 40)),
        (around, 1, 1, 99, (0, 99)),
        (around, 1, 2, 130, (1, 130)),
        (Some((125, 175)), 0, 0, 175, (1, 125)),
        (Some((100, 250)), 0, 2, 200, (3, 50)),
        (Some((50, 200)), 0, 2, 200, (3, 50)),
        (Some((100, 200)), 0, 1, 200, (2, 100)),
        (Some((200, 300)), 0, 1, 250, (0, 200)),
        (Some((0, 150)), 0, 1, 175, (1, 175)),
        (Some((0, 150)), 0, 1, 225, (1, 200)),
    ] {
        assert_eq!(
            punch.place(cycle, first, pass, tick),
            expected,
            "{cycle:?}, {first}, {pass}, {tick}"
        );
    }
}
