//! Native Warlock enchantments, Psychic Ward and Eldritch Blast.
//! Levitation Mastery uses the ordinary passive skill and weapon type layers.

use super::skill_sor::{Other, UnitEvent};
use super::*;
use crate::monster::ai::AiHost;
use crate::monster::damage::calculate_physical_damage;
use crate::monster::hit::StateArgs;

pub(crate) const LEVITATE: i32 = 383;
pub(super) const ELDRITCH_BLAST: i32 = 384;
const BANE: i32 = 385;
pub(in crate::monster::live) const SIPHON: i32 = 386;
const PSYCHIC_WARD: i32 = 387;
const PURGE: i32 = 389;
const PURGE_MARK: u32 = 217;

pub(super) fn is_hex(skill: i32) -> bool {
    matches!(skill, BANE | SIPHON | PURGE)
}

pub(in crate::monster::live) fn siphon_state(st: &State) -> Option<u32> {
    st.combat.rules.as_ref().and_then(|r| r.skills.get(r.fixed.skill(SIPHON) as usize))
        .filter(|row| row.aurastate > 0).map(|row| row.aurastate as u32)
}

impl Ctx<'_> {
    pub(super) fn hex_event(&mut self, unit: UnitId, other: Other, damage: Option<&mut Damage>, event: UnitEvent) -> i32 {
        if event.queue != 1 || !self.u(unit).state(event.owner as u32) {
            return 0;
        }
        if event.func == 40 && self.esr_combat() {
            return i32::from(damage.is_some_and(|d| self.absorb_every_type(unit, d, event)));
        }
        if event.func == 33 && let Other::Unit(attacker) = other {
            return i32::from(self.cast_subskill(unit, attacker, event));
        }
        let applied = match (event.func, self.base_skill(event.skill_id()), other) {
            (36, BANE | SIPHON | PURGE, Other::Unit(target)) => {
                // Melee attack events also fire for a miss. Explicit hex triggers can
                // arrive independently of a damage record.
                (event.kind == 15 || damage.is_some_and(|d| d.result_flags & 1 != 0))
                    && self.apply_hex(unit, target, event.skill_id(), event.level)
            }
            (39, _, Other::Unit(attacker)) => self.purge_explosion(unit, attacker, event),
            (40, PSYCHIC_WARD, _) => damage.is_some_and(|d| self.absorb_ward(unit, d, event)),
            (37, PSYCHIC_WARD, Other::Unit(attacker)) if !self.mode_zero_death(attacker) => {
                let row = self.skill_row(self.fixed(PSYCHIC_WARD));
                let frames = self.skill_calc_value(unit, row.calc[0], self.fixed(PSYCHIC_WARD), event.level);
                self.apply_stun(unit, frames, attacker);
                true
            }
            _ => false,
        };
        i32::from(applied)
    }

    /// Event 32 (0x14042eea0 in the 3.4 program): the skill's damage to everybody around its bearer, `aurarangecalc`
    /// wide. An event of his own melee hit takes the damage of the weapon, each other event the skill's own.
    pub(super) fn explode_on_event(&mut self, kind: u8, unit: UnitId, other: Other, by: Option<&Damage>, event: UnitEvent) -> i32 {
        const MELEE_HIT: u8 = 5;
        let Other::Unit(other) = other else { return 0 };
        if !matches!(self.u(other).kind, UNIT_PLAYER | UNIT_MONSTER) || by.is_some_and(|by| by.phys <= 0) {
            return 0;
        }
        let (skill, level) = (event.skill_id(), if event.level < 0 { 1 } else { event.level });
        if skill <= 0 || skill >= self.skill_count() {
            return 0;
        }
        let row = self.skill_row(skill);
        let mut damage = Damage {
            result_flags: 1 | row.result_flags as u16, hit_flags: row.hit_flags, hit_class: row.hit_class, ..Damage::default()
        };
        if kind == MELEE_HIT {
            self.apply_progressive_damage(unit, &mut damage);
            damage.phys = calculate_physical_damage(self, unit, true, None, 0, 0, damage.en_dmg_pct, 0, row.src_dam as u8) as i32;
            self.dispatch_charge_up_damage(unit, &mut damage);
        } else {
            damage.hit_flags |= 1;
            let (min, max) = self.skill_calc(unit, |c| (c.calc_min_damage(skill, level), c.calc_max_damage(skill, level)));
            damage.phys = min.wrapping_add(self.um(unit).seed.draw_below(max.wrapping_sub(min)) as i32);
            self.set_damage_on_event(unit, &mut damage, skill, level, &row);
        }
        let radius = self.skill_calc_value(unit, row.aurarangecalc, skill, level);
        let at = self.u(unit).pos;
        i32::from(self.apply_area_damage(unit, at, radius, &damage))
    }

    /// The ward holds fixed-point life. Only immediate damage consumes the
    /// pool. Poison and burning fields are rates, not damage for this hit.
    fn absorb_ward(&mut self, unit: UnitId, damage: &mut Damage, event: UnitEvent) -> bool {
        let state = event.owner as u32;
        let Some(index) = self.u(unit).states.by_state(state) else { return false };
        let stat = self.skill_row(self.fixed(PSYCHIC_WARD)).aurastat[0] as u32;
        let pool = self.u(unit).states.lists[index].base(stat);
        let mut left = pool;
        for field in [&mut damage.phys, &mut damage.fire, &mut damage.cold, &mut damage.ltng, &mut damage.mag] {
            if left <= 0 {
                break;
            }
            if *field > 0 {
                left = skill_druid::absorb_field(field, left);
            }
        }
        if left == pool {
            return false;
        }
        if left == 0 {
            self.remove_stat_list(unit, index);
        } else {
            self.um(unit).states.lists[index].set_stat(stat, left, 0);
            self.toggle_gfx(unit, state);
        }
        true
    }

    /// Caster bonuses and target penalties occupy separate, exclusive groups.
    fn apply_hex(&mut self, unit: UnitId, target: UnitId, skill: i32, level: i32) -> bool {
        if self.mode_zero_death(target) || self.unit_in_town(target) || !self.can_attack_target(unit, target) {
            return false;
        }
        let row = self.skill_row(skill);
        let state = row.auratargetstate as u32;
        let duration = self.skill_calc_value(unit, row.calc[0], skill, level);
        if duration <= 0 || !self.st.rules.states.valid(state) {
            return false;
        }
        self.update_state_group(target, row.auratargetstate, false);
        let args = StateArgs {
            unit, target, skill: skill as u32, skill_level: level, duration_frames: duration,
            stat: u32::MAX, skill_calc: 0, state,
        };
        let Some(index) = self.set_state_with_expiry_list(args, Expire::Default) else { return false };
        for (&stat, &calc) in row.aurastat.iter().zip(&row.aurastatcalc) {
            if stat >= 0 {
                let value = self.skill_calc_value(unit, calc, skill, level);
                self.um(target).states.lists[index].set_stat(stat as u32, value, 0);
            }
        }
        // Each hex of the same kind also gives the mark its explosions back.
        let charges = self.skill_calc_value(unit, row.calc[2], skill, level);
        if charges > 0 {
            self.um(target).states.lists[index].set_stat(skill_druid::STAT_UNSENTPARAM1, charges, 0);
        }
        // The mark listens with the function Param1 names. The game does this for Purge's mark only,
        // ESR for each of its hexes (hex-debuff-installer).
        if (state == PURGE_MARK || self.esr_combat()) && row.param[0] > 0 {
            let owner = i64::from(row.auratargetstate);
            if let Some(events) = self.st.combat.sorc.unit_events.get_mut(&target) {
                events.retain(|event| (event.queue, event.owner) != (1, owner));
            }
            for kind in [2, 1, 15] {
                self.st.combat.sorc.add_event(target, UnitEvent { kind, skill: i64::from(skill), level, func: row.param[0], queue: 1, owner });
            }
        }
        true
    }

    /// Event function 33: a chance to cast `sumskill1`. The four `aurastatcalc` columns are the chance, whether the
    /// caster needs the passive's weapon, whether the other unit casts, and whether whoever set the state casts.
    fn cast_subskill(&mut self, unit: UnitId, other: UnitId, event: UnitEvent) -> bool {
        let (skill, level) = (event.skill_id(), event.level);
        let row = self.skill_row(skill);
        let (mut caster, mut target) = (unit, other);
        if self.skill_calc_value(unit, row.aurastatcalc[2], skill, level) != 0 {
            std::mem::swap(&mut caster, &mut target);
        }
        if !matches!(self.u(target).kind, UNIT_PLAYER | UNIT_MONSTER) {
            return false;
        }
        if row.aurastatcalc[3] > 0 {
            let owner = self.u(unit).states.by_state(event.owner as u32).map(|index| {
                let list = &self.u(unit).states.lists[index];
                (list.owner_type, list.owner_guid)
            });
            let Some(owner) = owner.and_then(|(kind, guid)| self.find_unit(kind, guid)).filter(|&u| !self.mode_zero_death(u)) else {
                return false;
            };
            caster = owner;
        }
        let subskill = row.sumskill[0];
        let known = self.combat_rules().is_some_and(|rules| usize::try_from(subskill).is_ok_and(|id| id < rules.skills.len()));
        if !known || !matches!(self.u(caster).kind, UNIT_PLAYER | UNIT_MONSTER)
            || !mon_skill::has_skill(self.st, caster, skill)
            || self.st.combat.subskills.contains(&(caster, skill))
        {
            return false;
        }
        let level = if level < 0 { 1 } else { level };
        let chance = self.skill_calc_value(caster, row.aurastatcalc[0], skill, level);
        if chance < (self.um(caster).seed.draw() % 100) as i32 {
            return false;
        }
        if self.skill_calc_value(caster, row.aurastatcalc[1], skill, level) > 0 && row.passiveitype > 0
            && !self.st.combat.arms.get(&caster).is_some_and(|arms| {
                arms.weapon.iter().chain(arms.other.iter()).any(|weapon| weapon.profile.is_a(row.passiveitype))
            })
        {
            return false;
        }
        // The cast can hit the same unit and raise this event again.
        self.st.combat.subskills.insert((caster, skill));
        let sublevel = self.skill_calc_value(caster, row.sumskcalc[0], skill, level);
        self.cast_on_target_unit(caster, subskill, sublevel, target, 0);
        self.st.combat.subskills.remove(&(caster, skill));
        true
    }

    /// The explosion is a helper. Its damage, chance and radius all belong
    /// to the Purge that marked the target. A zero charge count is unlimited.
    /// Event function 39: whoever hits the marked unit may set the mark off, with its own numbers but the marked unit's roll.
    fn purge_explosion(&mut self, target: UnitId, attacker: UnitId, event: UnitEvent) -> bool {
        if self.mode_zero_death(target) || !matches!(self.u(attacker).kind, UNIT_PLAYER | UNIT_MONSTER) {
            return false;
        }
        let (skill, level) = (event.skill_id(), event.level);
        let row = self.skill_row(skill);
        let chance = self.skill_calc_value(attacker, row.calc[1], skill, level);
        if (self.um(target).seed.draw() % 100) as i32 > chance {
            return false;
        }
        let at = self.u(target).pos;
        let radius = self.skill_calc_value(attacker, row.aurarangecalc, skill, level);
        // Purge's result flags suppress on-hit callbacks for the explosion itself.
        let mut damage = Damage { result_flags: 1 | row.result_flags as u16, hit_flags: 1 | row.hit_flags, ..Damage::default() };
        self.set_damage_on_event(attacker, &mut damage, skill, level, &row);
        self.apply_filtered_area_damage(attacker, at, radius, &damage, row.aurafilter as u32);
        if row.srvoverlay > 0 {
            self.set_unit_overlay(target, row.srvoverlay);
        }
        if self.skill_calc_value(attacker, row.calc[2], skill, level) > 0
            && let Some(index) = self.u(target).states.by_state(event.owner as u32)
        {
            let left = self.u(target).states.lists[index].base(skill_druid::STAT_UNSENTPARAM1) - 1;
            if left > 0 {
                self.um(target).states.lists[index].set_stat(skill_druid::STAT_UNSENTPARAM1, left, 0);
            } else {
                self.remove_stat_list(target, index);
            }
        }
        true
    }

    /// The periodic start handler owns the timed list. A pulse only acts on
    /// enemies already carrying a hex, even after the caster changes weapons.
    pub(super) fn eldritch_blast(&mut self, caster: UnitId, level: i32) -> bool {
        let row = self.skill_row(self.fixed(ELDRITCH_BLAST));
        if !self.u(caster).state(row.aurastate as u32) || self.mode_zero_death(caster) || self.unit_in_town(caster) {
            return false;
        }
        let radius = self.skill_calc_value(caster, row.aurarangecalc, self.fixed(ELDRITCH_BLAST), level);
        // Every unit takes the same roll. The two shares are leech, so difficulty, the target's drain and the
        // life it has left limit them. Flag 0x40 of the skill lets the elements leech.
        let life = self.skill_calc_value(caster, row.calc[0], self.fixed(ELDRITCH_BLAST), level);
        let mana = self.skill_calc_value(caster, row.calc[1], self.fixed(ELDRITCH_BLAST), level);
        let mut hit = Damage {
            result_flags: 1 | row.result_flags as u16, hit_flags: 0x20 | row.hit_flags, life_leech: life, mana_leech: mana, ..Damage::default()
        };
        self.set_damage_on_event(caster, &mut hit, self.fixed(ELDRITCH_BLAST), level, &row);
        let groups = self.combat_rules().map(|r| r.sorc.state_groups.clone()).unwrap_or_default();
        let group = |state: i32| usize::try_from(state).ok().and_then(|s| groups.get(s).copied()).unwrap_or(0);
        let hexes = group(row.auratargetstate);
        self.apply_area_effect(caster, (0, 0), radius, 0x8583, false, |ctx, target| {
            let marks: Vec<_> = ctx.u(target).states.lists.iter().enumerate()
                .filter(|(_, l)| l.state as i32 == row.auratargetstate || hexes != 0 && group(l.state as i32) == hexes)
                .map(|(index, l)| (index, l.skill as i32, l.skill_level)).collect();
            if marks.is_empty() {
                return false;
            }
            for (index, skill, hex_level) in marks {
                if skill > 0 {
                    // A hex only gets its time back, as long as the blast's caster would make it.
                    let frames = ctx.skill_calc_value(caster, ctx.skill_row(skill).calc[0], skill, hex_level);
                    let expiry = (ctx.now() as i32).wrapping_add(frames);
                    ctx.um(target).states.lists[index].set_timeout(expiry);
                    ctx.set_event_kind(target, EVENT_REMOVE_STATE, expiry as u32, 0, 0);
                }
            }
            ctx.apply_unblocked_damage(caster, target, &mut hit.clone(), true);
            if row.srvoverlay > 0 {
                ctx.set_unit_overlay(target, row.srvoverlay);
            }
            true
        });
        true
    }
}

#[cfg(test)]
#[path = "skill_hex_tests.rs"]
mod tests;
