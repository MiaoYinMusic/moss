use super::*;
use crate::wave::tables;

fn aim(increment: u32) -> Aim {
    let table = tables::build(0).unwrap();
    Aim {
        table,
        warp: Warp::Off,
        position: 0.,
        amount: 0.,
        increment: [increment; UNISON],
        left: [1.; UNISON],
        right: [0.5; UNISON],
        other_table: table,
        other_position: 0.,
        other_increment: [increment; UNISON],
    }
}

#[test]
fn a_step_in_pieces_has_the_same_samples() {
    let render = |pieces: &[usize]| {
        let mut osc = Oscillator::new(&[0, 1 << 30], aim(44739243));
        let (mut left, mut right) = (vec![], vec![]);
        for _ in 0..3 {
            osc.next(aim(48000000));
            let mut done = 0;
            for &n in pieces {
                let (mut l, mut r) = ([0.; STEP], [0.; STEP]);
                osc.render(done, n, &mut Room, &mut l, &mut r);
                left.extend_from_slice(&l[..n]);
                right.extend_from_slice(&r[..n]);
                done += n;
            }
        }
        (left, right)
    };
    let whole = render(&[STEP]);
    assert_eq!(whole.0.len(), 3 * STEP);
    assert!(whole.0.iter().any(|x| x.abs() > 0.5));
    assert_eq!(whole, render(&[2, 40, 22]));
}
