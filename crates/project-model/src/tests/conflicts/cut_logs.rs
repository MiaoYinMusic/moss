//! Moss stops while it writes `changes.log`. What the log has then must end as the same song,
//! once everything has arrived again.

use super::nothing_is_lost::{ends_of_records, on_disk};
use super::*;
use crate::Clock;

/// How a story goes on when Moss has stopped. It gets the log and where its last part begins,
/// and says how much of the log is left. If that is `None`, the story ends there.
type Cut<'a> = &'a dyn Fn(&[u8], usize) -> Option<usize>;

fn log_of(scratch: &Scratch) -> Vec<u8> {
    std::fs::read(scratch.project().join("changes.log")).unwrap()
}

/// Anna's Moss stops, and its log is cut.
fn cut_and_open(band: &mut Band, scratch: &Scratch, start: usize, cut: Cut) -> Option<()> {
    band.editors[0] = editor(0);
    let log = log_of(scratch);
    let end = cut(&log, start)?;
    std::fs::write(scratch.project().join("changes.log"), &log[..end]).unwrap();
    let clock = Clock::fixed(1_000_000);
    let opened = Editor::open_with(&scratch.project(), person(0), 1000 << 40, clock);
    band.editors[0] = opened.unwrap().0;
    Some(())
}

/// Until nobody has anything more to say. Returns the regions and what Anna hears, without ids,
/// because those can be others after a crash.
fn everything_arrives(band: &mut Band, way: &Way, track: TrackId) -> (Vec<(Ticks, Ticks)>, String) {
    let is_new = |change: &&Change| band.server.iter().all(|other| other.id != change.id);
    let unsent = band.editors[0].unsent().filter(is_new).cloned();
    let unsent: Vec<_> = unsent.collect();
    band.server.extend(unsent);
    band.editors[0].take_outgoing();
    way.settle(band);
    let anna = &band.editors[0];
    (regions(anna), heard(anna, track))
}

/// The log is as it was, and then it ends after each of the records behind `start`.
fn at_each_record(n: usize) -> impl Fn(&[u8], usize) -> Option<usize> {
    move |log, start| {
        let ends = ends_of_records(log, start);
        [log.len(), start].into_iter().chain(ends).nth(n)
    }
}

/// Ben cuts a region while Anna cuts it at another place and Carla moves it. Anna also writes a
/// note into a region that Ben joins with another one. She is the last whom the server hears, so
/// her Moss takes back her cut, and makes the note and the cut again.
fn made_again(cut: Cut) -> Option<(Vec<(Ticks, Ticks)>, String)> {
    let scratch = Scratch::new("cut-while-settling");
    let mut band = Band::new(3);
    on_disk(&mut band, 0, &scratch);
    let anna = &mut band.editors[0];
    let keys = anna.synth_track("Serum");
    let long = anna.chords(keys, 0, 4 * BAR);
    let pair = [5, 6].map(|bar| anna.chords(keys, bar * BAR, BAR));
    let way = Way {
        order: vec![1, 2, 0],
        late: 0,
    };
    way.part(&mut band);
    let ben = &mut band.editors[1];
    ben.split_clips(&[long], BAR).unwrap();
    ben.join_clips(&pair).unwrap();
    let carla = &mut band.editors[2];
    let target = ClipTarget {
        clip: long,
        track: keys,
        start: 8 * BAR,
    };
    carla.move_clips(&[target]).unwrap();
    let anna = &mut band.editors[0];
    anna.split_clips(&[long], 3 * BAR).unwrap();
    let source = anna.project().clip(pair[1]).unwrap().source;
    anna.add_notes(source, &[note(BEAT, BEAT, 99)]).unwrap();
    for who in [1, 2, 0] {
        band.sync(who);
    }
    let start = log_of(&scratch).len();
    assert_eq!(band.editors[0].settle_crossings().unwrap(), []);
    cut_and_open(&mut band, &scratch, start, cut)?;
    Some(everything_arrives(&mut band, &way, keys))
}

#[test]
#[ignore = "Moss writes the take-back and the new cut one after the other"]
fn a_split_that_is_made_again_survives_a_crash() {
    let whole = made_again(&|log, _| Some(log.len())).unwrap();
    let cuts = whole.0.iter().filter(|(start, _)| *start >= 8 * BAR);
    assert_eq!(cuts.count(), 3, "{whole:?}");
    assert!(whole.1.contains("key: 99"), "{whole:?}");
    let all = (0..).map_while(|n| made_again(&at_each_record(n)));
    let all: Vec<_> = all.collect();
    assert!(all.len() > 4);
    for (n, left) in all.into_iter().enumerate() {
        assert_eq!(left, whole, "{n}");
    }
}

/// Ben joins the first two of three regions, and Anna the last two. She gets his join, and works
/// on before the server sends it once more.
fn joined_by_two(cut: Cut) -> Option<(Vec<(Ticks, Ticks)>, String)> {
    let scratch = Scratch::new("cut-while-receiving");
    let mut band = Band::new(2);
    on_disk(&mut band, 0, &scratch);
    let anna = &mut band.editors[0];
    let keys = anna.synth_track("Serum");
    let clips = [0, 1, 2].map(|bar| anna.chords(keys, bar * BAR, BAR));
    let way = Way {
        order: vec![1, 0],
        late: 0,
    };
    way.part(&mut band);
    band.editors[1].join_clips(&clips[..2]).unwrap();
    band.editors[0].join_clips(&clips[1..]).unwrap();
    band.sync(1);
    let start = log_of(&scratch).len();
    band.sync(0);
    cut_and_open(&mut band, &scratch, start, cut)?;
    band.editors[0].rename_track(keys, "Piano").unwrap();
    Some(everything_arrives(&mut band, &way, keys))
}

#[test]
#[ignore = "Moss writes the change and its number one after the other"]
fn a_change_cut_off_from_its_number_is_received_again() {
    let whole = joined_by_two(&|log, _| Some(log.len())).unwrap();
    assert_eq!(whole.0, [(0, 2 * BAR), (2 * BAR, 3 * BAR)]);
    let all = (0..).map_while(|n| joined_by_two(&at_each_record(n)));
    let all: Vec<_> = all.collect();
    assert!(all.len() > 3);
    for (n, left) in all.into_iter().enumerate() {
        assert_eq!(left, whole, "{n}");
    }
}
