//! Finds the largest number of tracks that play.

/// Where a search begins, and which part of the tracks it adds each time.
pub struct Start {
    pub first: usize,
    pub part: usize,
}

impl Start {
    /// Close to the `last` result, if there is one.
    pub fn after(last: Option<usize>, first: usize) -> Self {
        match last {
            Some(tracks) => Self {
                first: tracks - tracks / 8,
                part: 16,
            },
            None => Self { first, part: 3 },
        }
    }
}

/// Adds tracks until it does not play, and then halves the distance until it is about 6 %.
/// Never asks for more than `highest`.
///
/// Doubling would be quicker. But macOS gives a busy program better cores, so 64 tracks can
/// play where 32 and 48 do not, and such a gap must not be skipped.
pub fn most(
    start: &Start,
    highest: usize,
    mut plays: impl FnMut(usize) -> Result<bool, String>,
) -> Result<usize, String> {
    let (mut good, mut bad) = (0, highest + 1);
    let mut next = start.first.clamp(1, highest);
    loop {
        if plays(next)? {
            good = next;
        } else {
            bad = next;
        }
        if bad - good <= precision(good) {
            return Ok(good);
        }
        next = if bad > highest && good < highest {
            (good + (good / start.part).max(1)).min(highest)
        } else {
            good + (bad - good) / 2
        };
    }
}

/// The rounds of a search differ by more than this.
pub fn precision(tracks: usize) -> usize {
    (tracks / 16).max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_finds_every_limit_within_six_percent_and_asks_seldom() {
        for limit in (0..200).chain([500, 777, 1000]) {
            for last in [None, Some(limit.max(8))] {
                let mut asked = 0;
                let found = most(&Start::after(last, 8), 1000, |tracks| {
                    asked += 1;
                    Ok(tracks <= limit)
                });
                let found = found.unwrap();
                assert!(found <= limit, "{found} > {limit}");
                assert!(limit - found < precision(found), "{found} for {limit}");
                assert!(asked <= 22, "{asked} for {limit}");
            }
        }
    }

    #[test]
    fn a_gap_counts() {
        let found = most(&Start::after(None, 8), 1000, |tracks| {
            Ok(tracks < 32 || (64..80).contains(&tracks))
        });
        assert_eq!(found.unwrap(), 31);
    }
}
