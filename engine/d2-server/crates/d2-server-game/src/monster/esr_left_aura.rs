//! ESR's left-click-auras: an aura on the left button runs beside the one on the right, on a timer of its own. Auras of
//! both buttons keep running while items change, and a state that returns at a higher level keeps its bonuses.

use super::*;
use super::aura::{AuraArg, EVENT_PERIODIC_SKILLS};
use crate::monster::states::{Expire, flag as state_flag};

/// The first argument of the left aura's timer. The right one uses -1, cast skills their id.
pub(crate) const LEFT_TIMER: i32 = -2;

/// The level a raised state had before.
pub(super) struct Raised {
    index: usize,
    before: i32,
}

impl Ctx<'_> {
    fn left_aura_rule(&self, key: &str) -> bool {
        self.st.rules.data_profile().settings().plugin("left-click-auras", "").is_some_and(|rules| rules.get(key).and_then(|v| v.as_bool()) == Some(true))
    }

    /// The state of the aura `skill`, which must be one with a valid state.
    fn aura_state(&self, skill: i32) -> Option<u32> {
        let row = self.skill_row(skill);
        let state = u32::try_from(row.aurastate).ok().filter(|_| row.aura())?;
        self.st.rules.states.valid(state).then_some(state)
    }

    /// Whether the aura `skill` runs on the button that did not change and holds `state`.
    fn other_button_holds(&self, unit: UnitId, state: u32, left: bool) -> bool {
        let skill = if left { self.st.combat.left_aura.get(&unit).map(|aura| aura.0) } else { self.st.combat.right_skill.get(&unit).copied() };
        !self.mode_zero_death(unit) && skill.is_some_and(|skill| skill > 0 && self.aura_state(skill) == Some(state))
    }

    /// The left aura needs the state of the right one that ends.
    pub(super) fn left_aura_holds(&self, unit: UnitId, state: u32) -> bool {
        self.other_button_holds(unit, state, true)
    }

    /// Changing items puts Attack on a button for an instant. The aura that comes back never stopped.
    pub(crate) fn right_aura_survived_items(&self, unit: UnitId, previous: Option<i32>) -> bool {
        self.left_aura_rule("item_refresh_keeps_auras")
            && previous.is_some_and(|skill| {
                self.st.combat.right_skill.get(&unit) == Some(&skill) && self.aura_state(skill).is_some_and(|state| self.u(unit).state(state))
            })
    }

    /// Start or stop the left button's aura after a selection. Returns whether one stopped.
    pub(crate) fn select_left_aura(&mut self, unit: UnitId) -> bool {
        if self.u(unit).kind != UNIT_PLAYER || self.combat_rules().is_none() || !self.left_aura_rule("left_slot_auras") {
            return false;
        }
        let skill = self.st.combat.left_skill.get(&unit).copied().unwrap_or(0);
        let running = self.st.combat.left_aura.get(&unit).map(|aura| aura.0);
        let state = self.aura_state(skill).filter(|_| skill > 0);
        if running == Some(skill) && state.is_some_and(|state| self.u(unit).state(state)) {
            return false;
        }
        let stopped = running.filter(|&old| old != skill);
        if let Some(old) = stopped {
            self.stop_left_aura(unit, old);
        }
        if state.is_some() && !self.mode_zero_death(unit) && let Some(level) = self.start_aura(unit, skill) {
            self.st.combat.left_aura.insert(unit, (skill, level));
            self.set_aura_timer(unit, LEFT_TIMER, skill, level);
        }
        stopped.is_some()
    }

    fn stop_left_aura(&mut self, unit: UnitId, skill: i32) {
        self.st.combat.left_aura.remove(&unit);
        self.remove_kind_arg(unit, EVENT_PERIODIC_SKILLS, LEFT_TIMER);
        if let Some(state) = self.aura_state(skill)
            && !self.other_button_holds(unit, state, false)
        {
            self.clear_aura_state(unit, state);
        }
    }

    /// The left aura's tick. It reads its button and level again, like the right one.
    pub(super) fn left_aura_tick(&mut self, unit: UnitId) {
        let Some(&(skill, before)) = self.st.combat.left_aura.get(&unit) else { return };
        if self.st.combat.left_skill.get(&unit) != Some(&skill) || self.aura_state(skill).is_none() || self.mode_zero_death(unit) {
            self.stop_left_aura(unit, skill);
            return;
        }
        let live = if self.left_aura_rule("live_level") { skill_level(self.st, self.u(unit), skill) } else { 0 };
        let level = if live > 0 { live } else { before };
        self.st.combat.left_aura.insert(unit, (skill, level));
        // The same aura on both buttons counts once.
        if !(self.left_aura_rule("single_emanation") && self.st.combat.right_skill.get(&unit) == Some(&skill)) {
            self.spawn_missile_function_at(unit, skill, level);
        }
        self.set_aura_timer(unit, LEFT_TIMER, skill, level);
    }

    /// The same aura at a higher level: raise the state's level, so that it is refreshed instead of built again.
    pub(super) fn raise_aura_in_place(&mut self, caster: UnitId, target: UnitId, arg: &AuraArg) -> Option<Raised> {
        if !arg.in_place {
            return None;
        }
        let state = arg.state as u32;
        let curse = self.st.class_rules(target).states.flag(state, state_flag::CURSE);
        let index = if curse { self.curse_to_replace(caster, target, state) } else { self.u(target).states.by_state(state) }?;
        let list = &self.u(target).states.lists[index];
        let same = (list.owner_type, list.owner_guid) == (self.u(caster).kind, self.u(caster).guid);
        let before = list.skill_level;
        if list.state != state || list.skill != arg.skill as u32 || arg.level <= before
            || !self.left_aura_rule(if same { "level_up_in_place" } else { "takeover_in_place" })
        {
            return None;
        }
        self.um(target).states.lists[index].skill_level = arg.level;
        Some(Raised { index, before })
    }

    /// Finish what a rebuild would have changed besides the values, or undo the raise when the state was refused.
    pub(super) fn finish_raise(&mut self, caster: UnitId, target: UnitId, arg: &AuraArg, raised: Raised, expire: Expire, applied: bool) {
        let index = raised.index;
        if !applied {
            self.um(target).states.lists[index].skill_level = raised.before;
            return;
        }
        let owner = |ctx: &Self, unit| (ctx.u(unit).kind, ctx.u(unit).guid);
        let (new, own) = (owner(self, caster), owner(self, target));
        let list = &self.u(target).states.lists[index];
        let old = (list.owner_type, list.owner_guid);
        // Only the character's own aura writes the passive stats.
        let passives = if old == own && new != own { summon::passive_slots(self.st, arg.skill, &self.skill_row(arg.skill)) } else { [(-1, -1); 14] };
        let list = &mut self.um(target).states.lists[index];
        (list.owner_type, list.owner_guid) = new;
        list.expire = expire;
        for (stat, _) in passives {
            if stat > 0 {
                list.set_stat(stat as u32, 0, 0);
            }
        }
        if !self.u(target).state(arg.state as u32) {
            self.set_state(target, arg.state as u32, true);
        }
    }
}
