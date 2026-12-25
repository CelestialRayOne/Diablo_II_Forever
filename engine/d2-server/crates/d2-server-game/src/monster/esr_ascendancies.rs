//! ESR's ascendancies in the area: the bonuses on a character and what the death of a boss gives.

use super::*;
use crate::monster::hit::StateArgs;
use crate::monster::states::{SHOWN_ONLY, StatList};
use crate::stat_key::StatKey;

/// A boss died with these players alive in its level.
#[derive(Clone, Debug)]
pub(crate) struct BossDeath {
    pub(crate) class: i32,
    pub(crate) life: i32,
    pub(crate) players: Vec<UnitId>,
}

impl State {
    /// Put the bonuses of an ascendancy on a player. They count like those of a worn item, and the state shows
    /// them to the player's client.
    pub(crate) fn set_ascendancy(&mut self, player: UnitId, state: u32, stats: Vec<(StatKey, i32)>) {
        self.show_bonus(player, state, &stats);
        self.units[player as usize].ascendancy = stats;
    }

    /// Show the bonuses to the player's client under `state`.
    pub(super) fn show_bonus(&mut self, player: UnitId, state: u32, stats: &[(StatKey, i32)]) {
        let owner = self.units[player as usize].guid;
        let unit = &mut self.units[player as usize];
        unit.states.lists.retain(|list| list.state != state);
        let on = !stats.is_empty();
        if on {
            let mut list = StatList::new(0x40 | SHOWN_ONLY, 0, UNIT_PLAYER, owner);
            list.state = state;
            list.stats = stats.to_vec();
            unit.states.attach(list);
        }
        unit.states.set(&self.rules.states, state, on);
        // A state that was on already goes out again with its new stats.
        unit.states.toggle_gfx(&self.rules.states, state);
    }
}

impl Ctx<'_> {
    /// The players of the boss's level get the mark of its death, and the character rules hear of it.
    pub(crate) fn ascendancy_boss_death(&mut self, boss: UnitId) {
        if !self.esr_combat() || self.u(boss).kind != UNIT_MONSTER {
            return;
        }
        let Some(rules) = self.st.combat.ascendancies.clone() else { return };
        let class = self.u(boss).class_id;
        let difficulty = self.st.rules.difficulty;
        let credits = rules.credits.iter().filter(|one| one.monsters.contains(&class) && one.difficulty.is_none_or(|d| d == difficulty));
        let credits: Vec<_> = credits.collect();
        if credits.is_empty() && !rules.triggers.iter().any(|one| one.monsters.contains(&class)) {
            return;
        }
        let level = self.unit_level_id(boss);
        let life = self.u(boss).stat(crate::monster::live::stat::MAXHP);
        let players: Vec<UnitId> = self.st.units.iter()
            .filter(|u| u.kind == UNIT_PLAYER && u.client.is_some() && !self.mode_zero_death(u.id) && self.unit_level_id(u.id) == level)
            .map(|u| u.id)
            .collect();
        for &target in &players {
            for credit in &credits {
                let value = credit.above.filter(|&(above, _)| life > above).map_or(credit.value, |(_, value)| value);
                self.set_state_with_expiry_list(
                    StateArgs {
                        unit: boss,
                        target,
                        skill: credit.skill,
                        skill_level: credit.level,
                        duration_frames: rules.credit_frames,
                        stat: rules.credit_stat,
                        skill_calc: value,
                        state: credit.state,
                    },
                    crate::monster::states::Expire::Default,
                );
            }
        }
        self.st.combat.boss_deaths.push(BossDeath { class, life, players });
    }
}
