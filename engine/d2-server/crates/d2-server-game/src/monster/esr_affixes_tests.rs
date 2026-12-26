use super::*;

fn list() -> Vec<d2_tables::settings::Value> {
    let table: Table = "a = [{ skill = 1608, divisor = 1 }, { skill = 1609, divisor = 2 }, { skill = 9, min_level = 50 }]".parse().unwrap();
    table["a"].as_array().unwrap().clone()
}

#[test]
fn an_aura_comes_from_the_entries_a_level_allows() {
    assert_eq!(pick_aura(&list(), 0, 30, -1), Some((1608, 30)));
    assert_eq!(pick_aura(&list(), 1, 30, -1), Some((1609, 15)));
    assert_eq!(pick_aura(&list(), 2, 30, -1), Some((1608, 30)));
    assert_eq!(pick_aura(&list(), 2, 60, -1), Some((9, 10)));
    assert_eq!(pick_aura(&list(), 0, 150, -1), Some((1608, 99)));
    assert_eq!(pick_aura(&[], 0, 30, -1), None);
}

#[test]
fn a_faster_action_keeps_its_least_frames_and_every_hit() {
    // Ten steps at one a frame take nine frames.
    assert_eq!(shorter_action(2560, 256, 50, 1), 512);
    assert_eq!(shorter_action(2560, 256, 100, 9), 256, "already at the least");
    assert_eq!(shorter_action(0x90 << 8, 0x9000, 50, 0), 0x9000, "already above the usual limit");
    let hits = |steps: &[usize]| (0..16).map(|step| steps.contains(&step)).collect::<Vec<_>>();
    assert_eq!(shorter_sequence(&hits(&[8]), 256, 50, 5), 512);
    let two = shorter_sequence(&hits(&[7, 8]), 256, 75, 1);
    assert!((256..512).contains(&two), "neighbouring hits need a frame each: {two}");
}

#[test]
fn levels_raise_and_lower_a_value() {
    assert_eq!(scaled(100, 5, 10), 150);
    assert_eq!(scaled(50, -5, 10), 25);
    assert_eq!(scaled(50, -5, 30), 0);
}
