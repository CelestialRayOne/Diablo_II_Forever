//! ESR's specializations on the server, and the counter on the Alt + click respec.
//! `/perk <stat>` learns the perk of a stat and `/perk -<stat>` gives it back. The client's window sends them.

use super::*;
use crate::monster::ai::UnitId;
use d2_tables::perks::Perks;

impl LiveWorld {
    pub(super) fn own_stat(&self, unit: UnitId, stat: u16) -> i32 {
        self.area.st.units[unit as usize].base_stats().get(&crate::stat_key::StatKey::from(u32::from(stat))).copied().unwrap_or(0)
    }

    pub(super) fn write_own_stats(&mut self, index: usize, unit: UnitId, stats: &[(u16, i32)]) {
        for &(stat, value) in stats {
            self.area.st.units[unit as usize].set(u32::from(stat), value);
        }
        let changed = stats.iter().map(|&(stat, _)| u32::from(stat)).collect();
        self.sync_player_stats_after_change(index, unit, &changed);
    }

    /// Give unlocked characters the points their level has earned, and take away what is above the cap.
    pub(super) fn settle_specialization_points(&mut self) {
        let Some(perks) = self.perks() else { return };
        for index in 0..self.game.clients.len() {
            if !self.slots.get(index).is_some_and(Option::is_some) {
                continue;
            }
            let Some(unit) = self.player_unit_id(index) else { continue };
            let level = i32::from(self.game.clients[index].level);
            let due = perks.points_due(level, &|stat| self.own_stat(unit, stat));
            if due != self.own_stat(unit, perks.points) {
                self.write_own_stats(index, unit, &[(perks.points, due)]);
            }
        }
    }

    /// Whether the text was a perk command. One against the rules does nothing.
    pub(super) fn perk_command(&mut self, index: usize, stat: &str) -> bool {
        let Some(perks) = self.perks() else { return false };
        let Ok(number) = stat.trim().parse::<i32>() else { return false };
        let (Ok(stat), Some(unit)) = (u16::try_from(number.abs()), self.player_unit_id(index)) else { return true };
        let own = |stat| self.own_stat(unit, stat);
        let points = own(perks.points);
        if number > 0 && perks.can_learn(stat, &own) {
            self.write_own_stats(index, unit, &[(stat, perks.value), (perks.points, points - 1)]);
        } else if number < 0 && perks.can_unlearn(stat, &own) {
            let respec = perks.respec.unwrap_or_default();
            let left = own(respec) - perks.cost;
            self.write_own_stats(index, unit, &[(stat, 0), (perks.points, points + 1), (respec, left)]);
        }
        true
    }

    /// Pay for one Alt + click respec. `false` when the character has none left.
    pub(super) fn pay_for_respec(&mut self, index: usize) -> bool {
        let stat = self.area.st.rules.data_profile().settings().plugin_int("respec-counter", "respec_counter", "stat_id");
        let Some(stat) = stat.and_then(|stat| u16::try_from(stat).ok()) else { return true };
        let Some(unit) = self.player_unit_id(index) else { return false };
        let left = self.own_stat(unit, stat);
        if left <= 0 {
            return false;
        }
        self.write_own_stats(index, unit, &[(stat, left - 1)]);
        true
    }

    fn perks(&self) -> Option<std::sync::Arc<Perks>> {
        self.perks.get_or_init(|| Perks::read(self.area.st.rules.data_profile().settings()).map(std::sync::Arc::new)).clone()
    }
}
