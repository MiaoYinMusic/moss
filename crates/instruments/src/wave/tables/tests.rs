use super::*;

#[test]
fn a_cycle_goes_around_at_both_ends() {
    let table = build(0).unwrap();
    for level in 0..LEVELS {
        for frame in [0, FRAMES - 1] {
            let cycle = table.cycle(level, frame);
            let n = size(level);
            assert_eq!(cycle.len(), n + 3);
            assert_eq!(cycle[0], cycle[n], "{level}");
            assert_eq!(cycle[1..3], cycle[n + 1..], "{level}");
        }
    }
}

#[test]
fn a_table_is_built_once_and_an_unknown_one_never() {
    assert!(ready(NAMES.len()).is_none() && build(NAMES.len()).is_none());
    let table = build(NAMES.len() - 1).unwrap();
    assert!(std::ptr::eq(ready(NAMES.len() - 1).unwrap(), table));
}

#[test]
fn a_table_is_made_of_its_harmonics() {
    // From a sine to a saw.
    let table = Table::new(|position| {
        std::array::from_fn(|k| match k {
            0 => [0.; 2],
            1 => [0., 1.],
            _ => [0., position / k as f64],
        })
    });
    let harmonic = |level, frame, k: usize| {
        let cycle = &table.cycle(level, frame)[1..=size(level)];
        let mut wave: Vec<_> = cycle.iter().map(|x| [f64::from(*x), 0.]).collect();
        transform(&mut wave, -1.);
        -2. * wave[k][1] / size(level) as f64
    };
    for level in 0..LEVELS {
        let (first, top) = (harmonic(level, 63, 1), harmonics(level));
        let is_near = |k: usize, wanted: f64| {
            let there = harmonic(level, 63, k) / first;
            assert!((there - wanted).abs() < 1e-6, "{level} {k}: {there}");
        };
        is_near(top, 1. / top as f64);
        is_near(top + 1, 0.);
        assert!((harmonic(level, 0, 1) - 0.5f64.sqrt()).abs() < 1e-6);
        assert!((table.steep(level, 0) - 0.5f32.sqrt()).abs() < 1e-3);
    }
    let cycle = &table.cycle(0, 63)[1..=size(0)];
    let power: f32 = cycle.iter().map(|x| x * x).sum();
    assert!(((power / size(0) as f32).sqrt() - 0.5).abs() < 1e-3);
}
