//! ESR's Archaeologist perks (archaeology) on a character: what opened containers and Mass Dig give, and the items
//! that cast a skill.

use super::*;
use crate::item::esr_finds;
use crate::stat_key::StatKey;
use d2_tables::dig_perks::DigPerks;

/// A state no row of ESR uses, to show the bonus of the perks to the client.
const SHOWN_AS: u32 = 164;

/// The cooldown of a skill scroll: the frame it ends.
pub(crate) type ScrollCooldowns = BTreeMap<(UnitId, usize), u32>;

/// Whether a stored item can cast its skill.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ScrollUse {
    /// Not one of these items.
    Other,
    Refused,
    Ready(usize),
}

impl State {
    fn dig_rules(&self) -> Option<&'static DigPerks> {
        self.rules.data_profile().settings().dig_perks.as_ref()
    }

    /// The gold stat of the player a kill counts for.
    pub(crate) fn gold_found(&self, player: UnitId) -> i32 {
        self.dig_rules().and_then(|rules| rules.gold_stat).map_or(0, |stat| self.units[player as usize].stat(u32::from(stat)))
    }

    /// A container opened by this player rolled its loot.
    pub(crate) fn container_opened(&mut self, client: usize) {
        if self.dig_rules().is_none() {
            return;
        }
        let frame = self.frame;
        if let Some(player) = self.units.iter_mut().find(|u| u.kind == UNIT_PLAYER && u.client == Some(client)) {
            player.opened.push(frame);
        }
    }

    /// Bring what the perks give this player up to date. Returns the stats that changed.
    pub(crate) fn settle_finds(&mut self, player: UnitId) -> Option<BTreeSet<u32>> {
        let rules = self.dig_rules()?;
        let (frame, window) = (self.frame, rules.container_seconds * 25);
        let unit = &mut self.units[player as usize];
        let base = unit.base_stats();
        let learned = rules.learned(|stat| base.get(&StatKey::from(u32::from(stat))).copied().unwrap_or(0));
        if d2_tables::dig_perks::Perk::Containers.of(learned) {
            unit.opened.retain(|&at| at <= frame && frame - at < window);
        } else {
            unit.opened.clear();
        }
        let mut stats: Vec<_> = rules.own_stats(learned, unit.opened.len()).into_iter()
            .map(|(stat, layer, value)| (StatKey::new(u32::from(stat), layer), value)).collect();
        stats.sort_by_key(|&(key, _)| key);
        if stats == unit.finds {
            return None;
        }
        let changed = stats.iter().chain(&unit.finds).map(|(key, _)| key.stat()).collect();
        self.show_bonus(player, SHOWN_AS, &stats);
        self.units[player as usize].finds = stats;
        Some(changed)
    }
}

impl Ctx<'_> {
    /// Look at the item before its use. It works anywhere but in town, with a cooldown of its own.
    pub(crate) fn scroll_use(&mut self, player: UnitId, client: usize, guid: u32) -> ScrollUse {
        let Some(rules) = self.st.dig_rules() else { return ScrollUse::Other };
        let Some(loot) = self.st.loot.as_ref() else { return ScrollUse::Other };
        let Some(class) = loot.inventories.get(client).and_then(|inventory| inventory.items.iter().find(|item| item.guid == guid)).map(|item| item.class_id) else {
            return ScrollUse::Other;
        };
        let Some(index) = esr_finds::scroll(&loot.data.tables, class) else { return ScrollUse::Other };
        let cooling = self.st.combat.scroll_cooldowns.get(&(player, index)).is_some_and(|&end| self.now() < end);
        let castable = self.skill_row(rules.scrolls[index].skill as i32).item_effect != 0;
        if cooling || !castable || self.unit_in_town(player) || self.u(player).state(crate::monster::ai::STATE_UNINTERRUPTABLE) {
            return ScrollUse::Refused;
        }
        ScrollUse::Ready(index)
    }

    /// The item is used up: cast at the player's target, or else at the point it aims at.
    pub(crate) fn cast_scroll(&mut self, player: UnitId, index: usize) {
        let Some(rules) = self.st.dig_rules() else { return };
        let scroll = &rules.scrolls[index];
        let skill = scroll.skill as i32;
        self.st.combat.scroll_casting = true;
        let cast = match self.u(player).target {
            Some(target) => self.cast_on_target_unit(player, skill, scroll.level, target, 1),
            None => self.cast_item_effect_at_path_target(player, skill, scroll.level, 1),
        };
        self.st.combat.scroll_casting = false;
        let delay = self.skill_row(skill).delay;
        let frames = if delay == -1 { 0 } else { self.skill_calc_value(player, delay, skill, scroll.level) };
        if cast && frames > 0 {
            let end = self.now() + frames as u32;
            self.st.combat.scroll_cooldowns.insert((player, index), end);
        }
    }
}

#[cfg(test)]
#[path = "esr_finds_tests.rs"]
mod tests;
