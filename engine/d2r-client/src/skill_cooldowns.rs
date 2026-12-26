//! The cooldowns of a mod's skills: one per skill (`localdelay`) and one shared by many (`globaldelay`).
//! Each ends at its own time, as on the server, and all end when the server drops their state.

use std::collections::BTreeMap;
use std::sync::Arc;

/// states.txt `cooldown`: on while any skill of the player has its own cooldown.
pub const STATE_COOLDOWN: u16 = 185;

#[derive(Clone, Copy, Debug)]
struct Timer {
    until: u64,
    /// The server's state must be on by then, else it refused the cast.
    confirm_by: u64,
}

impl Timer {
    fn runs(self, now: u64, state: Option<bool>) -> bool {
        now < self.until && (now < self.confirm_by || state != Some(false))
    }
}

#[derive(Clone, Debug, Default)]
pub struct SkillCooldowns {
    own: BTreeMap<u16, Timer>,
    shared: Option<(Timer, Arc<[u16]>)>,
}

impl SkillCooldowns {
    pub fn start(&mut self, skill: u16, until: u64, confirm_by: u64) {
        self.own.insert(skill, Timer { until, confirm_by });
    }

    /// `skills`: those the shared cooldown holds back.
    pub fn start_shared(&mut self, skills: Arc<[u16]>, until: u64, confirm_by: u64) {
        self.shared = Some((Timer { until, confirm_by }, skills));
    }

    /// Drop what is over. `own` and `shared` are the server's two states, `skills` the ones a shared cooldown would hold back.
    pub fn sync(&mut self, now: u64, own: Option<bool>, shared: Option<bool>, skills: impl FnOnce() -> Arc<[u16]>) {
        self.own.retain(|_, timer| timer.runs(now, own));
        if self.shared.as_ref().is_some_and(|(timer, _)| shared != Some(true) && !timer.runs(now, shared)) {
            self.shared = None;
        }
        if self.shared.is_none() && shared == Some(true) {
            self.start_shared(skills(), now, now);
        }
    }

    pub fn holds(&self, skill: u16) -> bool {
        self.own.contains_key(&skill) || self.shared.as_ref().is_some_and(|(_, skills)| skills.contains(&skill))
    }

    /// When the cooldown of `skill` is due to end.
    pub fn until(&self, skill: u16) -> Option<u64> {
        let shared = self.shared.as_ref().filter(|(_, skills)| skills.contains(&skill)).map(|(timer, _)| timer.until);
        self.own.get(&skill).map(|timer| timer.until).max(shared)
    }

    /// Every skill that waits, for the red icons.
    pub fn waiting(&self) -> Vec<u16> {
        let mut skills: Vec<u16> = self.own.keys().copied().chain(self.shared.iter().flat_map(|(_, skills)| skills.iter().copied())).collect();
        skills.sort_unstable();
        skills.dedup();
        skills
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn none() -> Arc<[u16]> {
        [].into()
    }

    #[test]
    fn each_skill_waits_for_its_own_cooldown() {
        let mut c = SkillCooldowns::default();
        c.start(683, 4000, 900);
        c.start(693, 9000, 900);
        c.sync(3999, Some(true), Some(false), none);
        assert_eq!(c.waiting(), [683, 693]);
        c.sync(4000, Some(true), Some(false), none);
        assert_eq!((c.holds(683), c.holds(693), c.until(693)), (false, true, Some(9000)));
    }

    #[test]
    fn cooldowns_end_with_the_servers_state() {
        let mut c = SkillCooldowns::default();
        c.start(683, 4000, 900);
        c.sync(500, Some(false), None, none);
        assert!(c.holds(683), "the answer may still come");
        c.sync(1000, Some(true), None, none);
        assert!(c.holds(683));
        c.sync(1040, Some(false), None, none);
        assert!(!c.holds(683), "reset or refused");
    }

    #[test]
    fn the_shared_cooldown_holds_only_its_skills() {
        let mut c = SkillCooldowns::default();
        c.start_shared([418, 421].into(), 1000, 900);
        c.sync(950, None, Some(true), none);
        assert!(c.holds(418) && c.holds(421) && !c.holds(463));
        c.sync(1200, None, Some(true), none);
        assert!(c.holds(418), "the server still holds it");
        c.sync(1240, None, Some(false), none);
        assert!(!c.holds(418));
    }
}
