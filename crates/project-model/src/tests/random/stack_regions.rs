//! Random sessions that start with shared notes on the main track of a Summing Stack.

use super::*;
use crate::tests::stack_regions::crossings::check_layers;
use crate::{StackKind, offer_stack_regions};

fn session(seed: u64) -> Session {
    let players = 2 + (seed % 2) as usize;
    let mut session = Session::empty(SplitMix64(seed), 3);
    let tracks: Vec<_> = (0..players)
        .map(|who| session.editors[who].synth_track(["Keys", "Pad", "Strings"][who]))
        .collect();
    session.exchange_now();
    let anna = &mut session.editors[0];
    let main = anna
        .create_track_stack(&tracks, StackKind::Summing, "Band")
        .unwrap();
    let first = anna.chords(main, 0, BAR);
    let takes = [68, 72].map(|key| NewMidiTake {
        start: 4 * BAR,
        end: 5 * BAR,
        notes: vec![note(4 * BAR, BEAT, key)],
        ..Default::default()
    });
    let second = anna.record_midi_takes(main, None, &takes, Some(1)).unwrap();
    anna.loop_clips(&[first], Loop::UntilNext).unwrap();
    session.exchange_now();
    for e in &session.editors {
        let p = e.project();
        assert_eq!(p.players(main).count(), players);
        for track in &tracks {
            let played: Vec<_> = p.played_on(*track).map(|clip| clip.id).collect();
            assert_eq!(played, [first, second]);
        }
    }
    session
}

fn run(mut session: Session) {
    for step in 0..60 + session.below(80) {
        let who = session.below(session.editors.len());
        match session.below(12) {
            0 => session.is_online[who] = !session.is_online[who],
            1 | 2 => session.undo(who),
            3 if step % 4 == 0 => {
                let ids: Vec<_> = session.editors[who]
                    .history()
                    .iter()
                    .map(|h| h.id)
                    .collect();
                let id = session.pick(&ids).unwrap();
                session.editors[who].go_back_to(id).unwrap();
            }
            _ => drop(session.act(who)),
        }
        if session.is_online[who] {
            session.send(who);
            session.deliver(who, false);
        }
        if step % 5 == 0 {
            check(&session.editors[who]);
            check_layers(session.editors[who].project());
        }
    }
    session.exchange_now();
    session.check_result();
    let first = &session.editors[0];
    for e in &session.editors {
        assert_eq!(e.document(), first.document());
        assert_eq!(e.project(), first.project());
        check(e);
        check_layers(e.project());
    }
}

#[test]
fn people_end_up_with_the_same_song_after_editing_regions_in_a_stack() {
    offer_stack_regions();
    let seeds = std::env::var("MOSS_SEEDS")
        .ok()
        .and_then(|n| n.parse().ok());
    for seed in seed_range(seeds.unwrap_or(32)) {
        let result = std::panic::catch_unwind(|| run(session(seed)));
        assert!(result.is_ok(), "seed {seed}");
    }
}
