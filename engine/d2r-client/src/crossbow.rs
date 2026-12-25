//! The bolts of the local player's crossbow (`d2_tables::crossbow`): the server sends how many are ready, and the
//! reload that runs is followed here for the shadow over the skill buttons.

use std::collections::VecDeque;
use std::time::Instant;

use d2_tables::crossbow::CrossbowRules;

/// A frame of the game, in milliseconds.
const FRAME_MS: f64 = 40.;

pub fn rules() -> Option<&'static CrossbowRules> {
    crate::native_profile::data_profile().settings().crossbow.as_ref()
}

/// What a skill button shows.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BoltView {
    pub ready: u32,
    /// The share of the next bolt's reload still to go.
    pub left: Option<f32>,
}

#[derive(Clone, Debug, Default)]
pub struct BoltClock {
    ready: Option<i32>,
    /// Frames each missing bolt takes, the one that reloads now first.
    reloads: VecDeque<i32>,
    /// Milliseconds done of the first.
    done: f64,
    counted: Option<Instant>,
}

impl BoltClock {
    /// `ready` bolts of `capacity` at `now`; a shot takes `frames` to reload.
    pub fn update(&mut self, rules: &CrossbowRules, ready: i32, capacity: i32, frames: i32, standing: bool, now: Instant) -> BoltView {
        if let Some(before) = self.counted.replace(now) {
            self.done += now.saturating_duration_since(before).as_secs_f64() * 1000. * rules.reload_rate(standing) as f64 / 100.;
        }
        for _ in 0..(ready - self.ready.unwrap_or(ready)).max(0) {
            self.reloads.pop_front();
            self.done = 0.;
        }
        self.ready = Some(ready);
        let missing = (capacity - ready).max(0) as usize;
        if self.reloads.is_empty() {
            self.done = 0.;
        }
        self.reloads.resize(missing, frames.max(1));
        let left = self.reloads.front().map(|&frames| (1. - self.done / (f64::from(frames) * FRAME_MS)).clamp(0.001, 1.) as f32);
        BoltView { ready: ready.max(0) as u32, left }
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn the_shadow_follows_the_reload() {
        let file = "[crossbow_charges]\nstanding_reload_bonus = 25".to_owned();
        let (settings, _) = d2_tables::settings::GameSettings::parse([("crossbow-charges".to_owned(), file)].into()).unwrap();
        let rules = d2_tables::crossbow::read(&settings).unwrap();
        let (mut clock, start) = (BoltClock::default(), Instant::now());
        let mut at = |ms: u64, ready: i32, standing: bool| {
            let view = clock.update(&rules, ready, 3, 25, standing, start + Duration::from_millis(ms));
            (view.ready, view.left.map(|left| (left * 100.).round() as i32))
        };
        assert_eq!(at(0, 3, true), (3, None));
        assert_eq!(at(900, 2, false), (2, Some(100)));
        assert_eq!(at(1400, 1, false), (1, Some(50)), "the second shot waits");
        assert_eq!(at(1600, 1, true), (1, Some(25)));
        assert_eq!(at(1800, 2, false), (2, Some(100)), "the next one starts");
        assert_eq!(at(1900, 3, false), (3, None));
    }
}
