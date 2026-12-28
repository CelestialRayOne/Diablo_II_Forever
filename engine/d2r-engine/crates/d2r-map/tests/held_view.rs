//! The debug tools of the view: a held time of day and a held zoom. A program of its own, because both are the same
//! for the whole program.
use d2r_map::environment::{GameClock, TimeOfDay, hold_time};

#[test]
fn a_held_time_is_shown_while_the_clock_goes_on() {
    let mut clock = GameClock::at(TimeOfDay::Day, 0.5);
    let own = clock.cycle();
    hold_time(Some(TimeOfDay::Night));
    let (slot, part) = clock.cycle();
    assert_eq!(slot, TimeOfDay::Night as usize);
    assert!((part - 0.5).abs() < 1e-9);
    clock.advance(1.);
    hold_time(None);
    let mut other = GameClock::at(TimeOfDay::Day, 0.5);
    other.advance(1.);
    assert_eq!((clock.cycle(), own.0), (other.cycle(), TimeOfDay::Day as usize), "the night did not make it faster");
}
