//! ESR's crossbows (crossbow-charges): skills fire from a pool of bolts instead of sharing a cooldown, hits of
//! those skills deal more damage and an attack lasts a fixed number of frames.

use std::collections::VecDeque;

use crate::settings::GameSettings;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CrossbowRules {
    pub max_bolts: i32,
    /// Percent the reload is faster while the player stands still.
    pub standing_bonus: i32,
    /// Frames of an attack.
    pub attack_frames: i32,
    /// The skill whose whole sequence lasts [`Self::attack_frames`] too.
    pub sequence_skill: i32,
    /// Percent more damage of every crossbow hit, before the stat.
    pub damage: i32,
    pub max_stat: u16,
    pub current_stat: u16,
    pub damage_stat: u16,
    pub frames_stat: u16,
    /// Percent the reload shadow covers on a skill button.
    pub shadow: i32,
}

pub fn read(settings: &GameSettings) -> Option<CrossbowRules> {
    let table = settings.plugin("crossbow-charges", "crossbow_charges")?;
    if table.get("enabled").and_then(|on| on.as_bool()) == Some(false) {
        return None;
    }
    let number = |key: &str, default: i64| table.get(key).and_then(|v| v.as_integer()).unwrap_or(default);
    let small = |key: &str, default: i64| number(key, default).clamp(0, i64::from(i16::MAX)) as i32;
    let stat = |key: &str, default: i64| number(key, default).clamp(0, i64::from(u16::MAX)) as u16;
    Some(CrossbowRules {
        max_bolts: small("default_max_bolts", 3),
        standing_bonus: small("standing_reload_bonus", 25),
        attack_frames: small("default_attack_frames", 5),
        sequence_skill: number("mirrored_blades_skill_id", 693).clamp(-1, i64::from(i32::MAX)) as i32,
        damage: small("damage_base", 100),
        max_stat: stat("max_bolts_stat_id", 513),
        current_stat: stat("current_bolts_stat_id", 514),
        damage_stat: stat("damage_stat_id", 515),
        frames_stat: stat("attack_frames_stat_id", 517),
        shadow: small("shadow_opacity", 45).min(100),
    })
}

impl CrossbowRules {
    /// The most bolts of a player with `more` of the stat.
    pub fn capacity(&self, more: i32) -> i32 {
        self.max_bolts.saturating_add(more).max(1)
    }

    /// How far one frame brings a reload, in hundredths of a frame.
    pub fn reload_rate(&self, standing: bool) -> i64 {
        100 + if standing { i64::from(self.standing_bonus) } else { 0 }
    }

    /// The lowest animation speed that ends an attack of `length` animation frames in time. `more`: the stat.
    pub fn attack_speed(&self, length: i32, more: i32, sequence: bool) -> Option<i32> {
        let frames = i64::from(self.attack_frames) + i64::from(more);
        if frames <= 0 || length <= 0 {
            return None;
        }
        // A sequence takes a frame longer than an animation at the same speed.
        let frames = if sequence { frames } else { frames + 1 };
        Some(((256 * i64::from(length) + frames - 1) / frames).clamp(1, 0x7FFF) as i32)
    }
}

/// The bolts of one player.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bolts {
    pub ready: i32,
    max: i32,
    /// Frames each missing bolt takes, the one that reloads now first.
    reloads: VecDeque<i32>,
    /// What is done of the first, in hundredths of a frame.
    progress: i64,
    fired: bool,
    last_frames: i32,
    last_cast: i32,
}

impl Bolts {
    pub fn full(max: i32) -> Self {
        Self { ready: max, max, reloads: VecDeque::new(), progress: 0, fired: false, last_frames: 1, last_cast: -1 }
    }

    /// Follow a new maximum. More bolts have to be reloaded once the player has fired.
    pub fn resize(&mut self, max: i32) {
        self.max = max;
        while self.ready + self.reloads.len() as i32 > max && self.reloads.pop_back().is_some() {}
        self.ready = self.ready.min(max);
        let missing = max - self.ready - self.reloads.len() as i32;
        if missing <= 0 {
            return;
        }
        if self.fired {
            self.reloads.extend(std::iter::repeat_n(self.last_frames, missing as usize));
        } else {
            self.ready += missing;
        }
    }

    /// One frame of reloading.
    pub fn tick(&mut self, rate: i64) {
        if self.reloads.is_empty() {
            return;
        }
        self.progress += rate;
        while let Some(&frames) = self.reloads.front() && self.progress >= i64::from(frames) * 100 {
            self.progress -= i64::from(frames) * 100;
            self.reloads.pop_front();
            self.ready += 1;
        }
        if self.reloads.is_empty() {
            self.progress = 0;
        }
    }

    /// Fire a bolt that takes `frames` to reload. All shots of one use of a skill cost one.
    pub fn fire(&mut self, cast: i32, frames: i32) {
        if cast >= 0 && cast == self.last_cast {
            return;
        }
        self.last_cast = cast;
        if self.ready <= 0 {
            return;
        }
        self.ready -= 1;
        self.last_frames = frames.max(1);
        self.reloads.push_back(self.last_frames);
        self.fired = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bolts_reload_one_after_another() {
        let mut bolts = Bolts::full(3);
        bolts.resize(4);
        assert_eq!(bolts.ready, 4, "nothing fired yet");
        bolts.fire(7, 10);
        bolts.fire(7, 10);
        bolts.fire(8, 20);
        assert_eq!(bolts.ready, 2, "one bolt for each use");
        for _ in 0..8 {
            bolts.tick(125);
        }
        assert_eq!(bolts.ready, 3);
        for _ in 0..19 {
            bolts.tick(100);
        }
        assert_eq!(bolts.ready, 3);
        bolts.tick(100);
        assert_eq!((bolts.ready, bolts.reloads.len(), bolts.progress), (4, 0, 0));
        bolts.resize(5);
        assert_eq!((bolts.ready, bolts.reloads.len()), (4, 1), "the new one is loaded first");
        bolts.resize(2);
        assert_eq!((bolts.ready, bolts.reloads.len()), (2, 0));
    }

    #[test]
    fn attacks_last_the_frames_they_should() {
        let file = "[crossbow_charges]\ndefault_attack_frames = 5".to_owned();
        let (settings, _) = GameSettings::parse([("crossbow-charges".to_owned(), file)].into()).unwrap();
        let rules = read(&settings).unwrap();
        let lasts = |length: i32, speed: i32| (256 * length + speed - 1) / speed;
        for length in 9..30 {
            let speed = rules.attack_speed(length, 1, false).unwrap();
            assert_eq!((lasts(length, speed) - 1, lasts(length, rules.attack_speed(length, 1, true).unwrap())), (6, 6));
        }
        assert_eq!((rules.attack_speed(10, -5, false), rules.capacity(-9), rules.reload_rate(true)), (None, 1, 125));
        assert_eq!(read(&GameSettings::VANILLA), None);
    }
}
