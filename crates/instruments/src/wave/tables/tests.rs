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
