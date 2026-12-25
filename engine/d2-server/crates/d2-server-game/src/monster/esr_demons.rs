//! ESR's demon rules: bound demons with a summon's stats, Consume that lasts while a book is worn, and stances
//! (`d2rloader/config/celestialrayone.{bound-demon-scaling,forever-states,stance-dance}.toml`).

use super::skill_demons::CONSUME;
use super::*;
use crate::monster::live::{EVENT_REMOVE_STATE, Rules, level_scaled};
use summon::montype;

/// The monstats row (`bounddemon`) every bound demon takes its stats from.
const BOUND_ROW: i32 = 1433;
/// Resistances in the order of the class rules.
const RESISTS: [u32; 6] = [36, 37, 39, 41, 43, 45];
/// Consume lasts while its own demon's bonus (second) and the stat of that demon's book (first) are present.
pub(super) const LASTING: [(u32, u32); 3] = [(527, 528), (523, 524), (525, 526)];
/// Frames a lasting state always has left, and between two looks at the pet limit.
const HOLD: i32 = 25;
/// The pet type of the demon eaten, kept on Consume's list.
const EATEN_TYPE: u32 = 84;
const STANCE: u32 = 689;
const STANCES: i32 = 3;

impl Ctx<'_> {
    /// Whether the unit is a bound demon that takes its stats from the shared row.
    pub(crate) fn scaled_demon(&self, unit: UnitId) -> bool {
        if !self.esr_combat() || self.u(unit).kind != UNIT_MONSTER {
            return false;
        }
        let state = self.skill_row(self.fixed(skill_bind::BIND)).aurastate;
        state > 0 && self.u(unit).state(state as u32) && self.bound_rules().is_some()
    }

    fn bound_rules(&self) -> Option<&Rules> {
        let own = &self.st.rules;
        (own.class.id == BOUND_ROW).then_some(own).or_else(|| self.st.classes.iter().find(|r| r.class.id == BOUND_ROW))
    }

    /// The rules a monster's attacks, resistance limits and hit recovery follow.
    pub(crate) fn stat_rules(&self, unit: UnitId) -> &Rules {
        self.bound_rules().filter(|_| self.scaled_demon(unit)).unwrap_or_else(|| self.st.class_rules(unit))
    }

    /// Give a demon about to be bound the shared row's life, defenses and properties. What affixes added on top of its
    /// own row stays, except life, which starts anew.
    pub(super) fn rebase_demon(&mut self, caster: UnitId, target: UnitId, new: bool) {
        if !self.esr_combat() {
            return;
        }
        let level = self.u(target).stat(stat::LEVEL);
        // An elite's level is two or three above the level its row was scaled with.
        let bonus = if self.check_monster_type(target, montype::CHAMPION) {
            2
        } else if self.check_monster_type(target, montype::UNIQUE) || self.check_monster_type(target, montype::MINION)
            || self.check_monster_type(target, montype::SUPERUNIQUE)
        {
            3
        } else {
            0
        };
        // The level the bind will leave it with.
        let lowered = if new { level.min(self.u(caster).stat(stat::LEVEL)) } else { level };
        if !self.ensure_class(BOUND_ROW) {
            return;
        }
        let own = self.st.class_rules(target).clone();
        let Some(shared) = self.bound_rules().cloned() else { return };
        let d = usize::from(own.difficulty.min(2));
        let old = level_scaled(&own, own.multiplayer, level - bonus, 7);
        let new = level_scaled(&shared, shared.multiplayer, lowered, 7);
        let u = self.um(target);
        let life = (u.seed.draw_below(new.max_hp - new.min_hp + 1) as i32).wrapping_add(new.min_hp).clamp(1, 0x7F_FFFF) << 8;
        u.set(stat::MAXHP, life);
        u.set(stat::HITPOINTS, life);
        let base = |u: &Unit, id: u32| u.base_stats().get(&crate::stat_key::StatKey::from(id)).copied().unwrap_or(0);
        let armor = base(u, stat::ARMORCLASS).wrapping_sub(old.ac).wrapping_add(new.ac).max(0);
        u.set(stat::ARMORCLASS, armor);
        let block = base(u, stat::TOBLOCK) - i32::from(own.class.to_block[d]) + i32::from(shared.class.to_block[d]);
        u.set(stat::TOBLOCK, block.max(0));
        for (k, id) in RESISTS.into_iter().enumerate() {
            let value = base(u, id) - i32::from(own.class.resists[k][d]) + i32::from(shared.class.resists[k][d]);
            u.set(id, value);
        }
        if let Some(props) = &shared.class.mon_props {
            crate::monster::monprop::apply(props, d, u.guid, &mut u.seed, &mut u.states, &shared.states);
        }
    }

    /// Remember which kind of pet a Consume ate.
    pub(super) fn note_eaten_type(&mut self, caster: UnitId, pet: UnitId, list: usize) {
        if self.esr_combat() {
            let ty = self.st.combat.summon.owners_pet_type(caster, self.u(pet).guid);
            self.um(caster).states.lists[list].set_stat(EATEN_TYPE, ty, 0);
        }
    }

    /// Consume does not run out while the book of the demon eaten is worn, and ends with it. Without a book, it also
    /// ends once the eaten pet's kind is back at its limit.
    fn keep_consume(&mut self, player: UnitId) {
        let state = self.skill_row(self.fixed(CONSUME)).aurastate;
        let Some(index) = (state > 0).then(|| self.u(player).states.by_state(state as u32)).flatten() else { return };
        let now = self.now() as i32;
        let u = self.u(player);
        let list = &u.states.lists[index];
        let own = || LASTING.iter().filter(|(_, marker)| list.base(*marker) > 0);
        let marked = own().next().is_some();
        if own().any(|&(stat, _)| u.stat(stat) > 0) {
            let until = list.timeout.max(now + HOLD);
            if until != list.timeout {
                self.um(player).states.lists[index].set_timeout(until);
                self.set_event_kind(player, EVENT_REMOVE_STATE, until as u32, 0, 0);
            }
            return;
        }
        let ty = list.base(EATEN_TYPE);
        let full = now % HOLD == 0 && ty > 0
            && self.st.combat.summon.pets.get(&player).and_then(|lists| lists.get(ty as usize))
                .is_some_and(|list| list.max > 0 && list.pets.len() as i32 >= list.max);
        if marked || full {
            self.um(player).states.lists[index].set_timeout(now);
            self.set_event_kind(player, EVENT_REMOVE_STATE, now as u32 + 1, 0, 0);
        }
    }

    /// The part of the stance a player owns, and the part its ascendancy gives.
    fn stance(&self, player: UnitId) -> (i32, i32) {
        let u = self.u(player);
        let own = u.base_stats().get(&crate::stat_key::StatKey::from(STANCE)).copied().unwrap_or(0);
        (own, u.stat(STANCE).wrapping_sub(own))
    }

    /// A stance never outlives its ascendancy.
    fn keep_stance(&mut self, player: UnitId) {
        let (own, given) = self.stance(player);
        let kept = if given > 0 { own.clamp(0, (STANCES - given).max(0)) } else { 0 };
        if kept != own {
            self.um(player).set(STANCE, kept);
        }
    }

    /// Go to the next stance. Returns the new one, or none without the ascendancy.
    pub(crate) fn next_stance(&mut self, player: UnitId) -> Option<i32> {
        let (own, given) = self.stance(player);
        if !self.esr_combat() || given <= 0 {
            return None;
        }
        let next = if own + given >= STANCES { 0 } else { own + 1 };
        self.um(player).set(STANCE, next);
        Some(next + given)
    }

    /// Rules every player follows on every frame.
    pub(crate) fn esr_player_frame(&mut self) {
        if !self.esr_combat() {
            return;
        }
        let players: Vec<UnitId> = self.st.units.iter().filter(|u| u.kind == UNIT_PLAYER && u.client.is_some()).map(|u| u.id).collect();
        for player in players {
            self.keep_consume(player);
            self.keep_stance(player);
        }
    }
}
