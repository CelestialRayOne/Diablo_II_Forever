//! Native weapon skills share the ordinary melee queue, missile collision and
//! damage events. Copies carry their own damage percentage through impact.

use super::*;

const ECHO: i32 = 388;
const WARP: i32 = 390;
pub(super) const CLEAVE: i32 = 391;
const MIRROR: i32 = 392;

pub(super) fn handles(skill: i32, func: i32) -> bool {
    matches!((skill, func), (CLEAVE, 164) | (ECHO | WARP | MIRROR, 166))
}

pub(super) fn sequence(skill: i32, row: &SkillRow) -> bool {
    matches!((skill, row.seqnum), (CLEAVE, 24) | (MIRROR, 25))
}

/// Both swings have a single action. Count elapsed sequence rows, including
/// holds of the same displayed frame, independently of the basic attack.
pub(super) fn sequence_timing(skill: i32, weapon_class: u32) -> AnimRecord {
    let index = crate::monster::sequences::weapon_anim_index(weapon_class).unwrap_or(0);
    let (frames, action) = match (skill, index) {
        (CLEAVE, 1 | 3) => (16, 9),
        (CLEAVE, 2) => (20, 10),
        (CLEAVE, 4) => (18, 10),
        (CLEAVE, 7) => (22, 10),
        (CLEAVE, _) => (19, 12),
        (MIRROR, 1 | 3 | 8..=11) => (16, 10),
        (MIRROR, 2) => (21, 11),
        (MIRROR, 4) => (19, 12),
        (MIRROR, 5 | 6) => (18, 11),
        (MIRROR, 7) => (17, 8),
        (MIRROR, _) => (17, 12),
        _ => unreachable!("only Cleave and Mirrored Blades use weapon sequences"),
    };
    let mut record = AnimRecord::default_record();
    record.frames = frames;
    record.flags[action] = 1;
    record
}

pub(super) fn echo_missile(skill: i32, row: &MissileRow) -> bool {
    skill == ECHO && row.srv_do_func == 44 && row.srv_hit_func == 34
}

#[derive(Clone, Debug)]
pub(super) struct WeaponCopy {
    percent: i32,
    /// Echoes with separate cast IDs must not consume one another's contacts.
    contacts: Option<BTreeSet<UnitId>>,
    returning: bool,
}

impl Flight {
    pub(super) fn separate_contacts(&self) -> bool {
        self.weapon_copy.as_ref().is_some_and(|copy| copy.contacts.is_some())
    }

    pub(super) fn recent_contact(&self, unit: &Unit) -> bool {
        match self.weapon_copy.as_ref().and_then(|copy| copy.contacts.as_ref()) {
            Some(contacts) => contacts.contains(&unit.id),
            None => unit.state(STATE_JUSTHIT),
        }
    }

    pub(super) fn record_echo_contact(&mut self, target: UnitId) -> bool {
        self.weapon_copy.as_mut().and_then(|copy| copy.contacts.as_mut()).is_some_and(|set| set.insert(target))
    }
}

/// Center the permitted fraction of a turn on the cast direction.
pub(super) fn inside_arc(origin: (i32, i32), aim: (i32, i32), point: (i32, i32), slices: i32, total: i32) -> bool {
    if slices <= 0 || total <= 0 || aim == origin {
        return false;
    }
    let delta = |p: (i32, i32)| (f64::from(p.0 - origin.0), f64::from(p.1 - origin.1));
    let ((x, y), (a, b)) = (delta(aim), delta(point));
    let angle = (x * b - y * a).abs().atan2(x * a + y * b);
    angle * f64::from(total) <= std::f64::consts::PI * f64::from(slices)
}

pub(super) fn scale_hit(hit: &mut Damage, percent: i32) {
    for field in [&mut hit.phys, &mut hit.mag, &mut hit.fire, &mut hit.ltng, &mut hit.cold, &mut hit.pois, &mut hit.burn] {
        *field = apply_percent(*field, percent, 100);
    }
}

impl Ctx<'_> {
    pub(in crate::monster::live) fn warlock_melee_skill(&self, skill: i32) -> bool {
        self.st.rules.runs_d2r_added_content() && sequence(self.base_skill(skill), &self.skill_row(skill))
    }

    pub(super) fn has_warlock_weapon(&self, player: UnitId, skill: i32, row: &SkillRow) -> bool {
        let Some(arms) = self.st.combat.arms.get(&player) else { return false };
        let guid = self.weapon_guid_for_skill(player, Some(skill), 0);
        arms.weapon.iter().chain(&arms.other).any(|w| {
            Some(w.guid) == guid && !w.broken && w.profile.is_a(row.itypea1) && !w.profile.is_a(ITYPE_MISSILE_POTION)
        })
    }

    pub(super) fn warlock_weapon_start(&mut self, player: UnitId, skill: i32, row: &SkillRow) -> bool {
        if !self.has_warlock_weapon(player, skill, row) {
            return false;
        }
        if skill == self.fixed(CLEAVE) {
            let aim = self.target_or_cursor(player);
            return aim.0 != 0 && aim.1 != 0 && aim != self.u(player).pos;
        }
        // Coordinate casts may select an enemy occupying the requested cell.
        if self.u(player).target.is_none() {
            let aim = self.target_or_cursor(player);
            let target = self.st.units.iter().rev().find(|u| {
                u.id != player && matches!(u.kind, UNIT_MONSTER | UNIT_PLAYER) && self.targetable(u)
                    && overlaps(aim, u.pos, size_x(self.st, u)) && HitHost::can_attack(self, player, u.id)
            }).map(|u| u.id);
            self.um(player).target = target;
        }
        let Some(target) = self.u(player).target else { return false };
        if !self.check_target_flags(player, target, 0x8583) {
            return false;
        }
        if self.st.combat.arms[&player].drawn_bow().is_some() {
            self.check_throwable_ammo(player)
        } else {
            HitHost::in_melee_range(self, player, target, 1)
        }
    }

    pub(super) fn warlock_weapon_attack(&mut self, player: UnitId, skill: i32, level: i32) -> bool {
        let row = self.skill_row(skill);
        if level <= 0 || self.u(player).kind != UNIT_PLAYER || self.mode_zero_death(player)
            || self.unit_in_town(player) || !self.has_warlock_weapon(player, skill, &row)
        {
            return false;
        }
        let aim = self.target_or_cursor(player);
        if aim.0 == 0 || aim.1 == 0 || aim == self.u(player).pos && matches!(self.base_skill(skill), ECHO | WARP) {
            return false;
        }
        self.st.combat.do_done.insert(player);
        let count = self.skill_calc_value(player, row.calc[4], skill, level);
        let tohit = self.skill_calc(player, |c| c.calc_to_hit(skill, level));
        let bonus = self.skill_calc_value(player, row.calc[0], skill, level);
        if skill == self.fixed(CLEAVE) {
            let origin = self.u(player).pos;
            let total = self.skill_calc_value(player, row.calc[5], skill, level);
            let extra = self.skill_calc_value(player, row.calc[6], skill, level);
            let reach = self.melee_range_plus_four(player) + extra;
            self.apply_area_effect(player, origin, reach, row.aurafilter as u32, false, |ctx, victim| {
                if !inside_arc(origin, aim, ctx.u(victim).pos, count, total) {
                    return false;
                }
                ctx.warlock_swing(player, victim, skill, tohit, bonus, None, 1 + extra)
            });
            return true;
        }
        let percent = if skill == self.fixed(WARP) { 100 } else { self.skill_calc_value(player, row.calc[5], skill, level) };
        let mut missile = row.srvmissile[1];
        if skill == self.fixed(MIRROR) {
            let Some(victim) = self.u(player).target else { return false };
            if !self.check_target_flags(player, victim, 0x8583) {
                return false;
            }
            let arms = &self.st.combat.arms[&player];
            if arms.drawn_bow().is_none() {
                for index in 0..count {
                    let copy = (index > 0 || row.param[10] == 0).then_some((level, percent));
                    self.st.combat.later_blade = index > 0;
                    let swung = self.warlock_swing(player, victim, skill, tohit, bonus, copy, 1);
                    self.st.combat.later_blade = false;
                    if !swung {
                        break;
                    }
                }
                return true;
            }
            missile = (if arms.weapon_anim_class == 7 { missile::BOLT } else { missile::ARROW }) as i32;
        }
        if missile < 0 || self.missile_row(missile as usize).is_none() {
            return false;
        }
        let (warps, echoes) = (skill == self.fixed(WARP), skill == self.fixed(ECHO));
        let mut launched = false;
        for index in 0..count {
            let Some(guid) = self.creating_a_missile(player, missile as usize, skill, level, skill == self.fixed(MIRROR) && index == 0)
                else { break };
            launched = true;
            let Some(flight) = self.st.combat.flights.get_mut(&guid) else { continue };
            flight.tohit = tohit;
            *flight.stats.entry(cstat::DAMAGEPERCENT.into()).or_default() += bonus;
            if warps {
                // End at the cast point even when the final step would overshoot.
                flight.path = Some((vec![aim], 0));
            } else if index > 0 || row.param[10] == 0 {
                flight.weapon_copy = Some(Box::new(WeaponCopy {
                    percent, contacts: (echoes && row.param[11] != 0).then(BTreeSet::new), returning: false,
                }));
            }
        }
        launched
    }

    /// Start 68 for every other unit and skill: calc3 is the attack rate of this swing.
    pub(super) fn fast_swing_start(&mut self, unit: UnitId, skill: i32, level: i32, row: &SkillRow) -> bool {
        self.ensure_sequence_rate(unit, skill, level, row);
        if self.u(unit).kind == UNIT_MONSTER {
            self.update_anim_speed(unit);
        }
        true
    }

    /// Do 164 hits everything in an arc of calc5 out of calc6, calc7 further than a normal swing.
    pub(super) fn cleave(&mut self, unit: UnitId, skill: i32, level: i32) -> bool {
        let row = self.skill_row(skill);
        let (origin, aim) = (self.u(unit).pos, self.target_or_cursor(unit));
        if level <= 0 || aim.0 == 0 || aim.1 == 0 || self.mode_zero_death(unit) || self.unit_in_town(unit) {
            return false;
        }
        self.st.combat.do_done.insert(unit);
        let [slices, total, extra] = [4, 5, 6].map(|k| self.skill_calc_value(unit, row.calc[k], skill, level));
        let reach = self.melee_range_plus_four(unit) + extra;
        self.apply_area_effect(unit, origin, reach, row.aurafilter as u32, false, |ctx, victim| {
            if ctx.mode_zero_death(unit) || !inside_arc(origin, aim, ctx.u(victim).pos, slices, total) {
                return false;
            }
            ctx.skill_melee_swing(unit, victim, skill, level, &row);
            true
        });
        true
    }

    #[expect(clippy::too_many_arguments)]
    fn warlock_swing(&mut self, player: UnitId, victim: UnitId, skill: i32, tohit: i32, bonus: i32, copy: Option<(i32, i32)>, reach: i32) -> bool {
        let row = self.skill_row(skill);
        if self.mode_zero_death(player) || self.mode_zero_death(victim)
            || !self.has_warlock_weapon(player, skill, &row)
            || !HitHost::in_melee_range(self, player, victim, reach)
        {
            return false;
        }
        let expansion = i32::from(self.st.rules.expansion);
        let result_flags = hit::calculate_hit_check(self, player, victim, tohit, 0, expansion);
        let mut hit = Damage { result_flags, en_dmg_pct: bonus, ..Damage::default() };
        if result_flags & 1 != 0 && let Some((level, percent)) = copy {
            damage::calculate_offensive_damage(self, player, victim, &mut hit, 0, row.src_dam as u8);
            // The queue still owns resistance and on-hit events. Skip its second offensive roll.
            hit.hit_flags |= 2;
            scale_hit(&mut hit, percent);
            hit.extra = self.mirror_divisor(player, victim, level, false);
        }
        self.calculate_and_apply_damage(player, victim, &mut hit, row.src_dam as u8);
        self.process_combat_queue_entry(player, victim);
        true
    }

    fn mirror_divisor(&mut self, player: UnitId, victim: UnitId, level: i32, ranged: bool) -> u16 {
        let slot = if self.u(victim).kind == UNIT_PLAYER { 8 } else if ranged { 7 } else { 6 };
        let calc = self.skill_row(self.fixed(MIRROR)).calc[slot];
        u16::try_from(self.skill_calc_value(player, calc, self.fixed(MIRROR), level)).unwrap_or_default()
    }

    pub(super) fn weapon_copy_hit(&mut self, flight: &Flight, target: UnitId, hit: &mut Damage) {
        let Some(copy) = &flight.weapon_copy else { return };
        scale_hit(hit, copy.percent);
        if flight.skill == self.fixed(MIRROR) {
            hit.extra = self.mirror_divisor(flight.owner, target, flight.level, true);
        } else if flight.skill == self.fixed(ECHO) {
            // The special missile suppresses the ordinary missile damage event.
            self.dispatch_sorc_events(15, flight.owner, skill_sor::Other::Unit(target), Some(hit));
        }
    }

    pub(super) fn warlock_weapon_impact(&mut self, guid: u32, flight: &Flight, row: &MissileRow, target: Option<UnitId>) -> Option<u32> {
        let owner = flight.owner;
        if missile_owner(self.st, owner).is_none() {
            return Some(1);
        }
        if echo_missile(self.base_skill(flight.skill), row) {
            if target.is_some() {
                return Some(2);
            }
            // At the end of its range or at a wall it turns once, toward where its owner is now, and lives as long as
            // that way takes. It can hit everything again.
            let home = self.u(owner).pos;
            let far = if self.esr_combat() { 0x7FFF } else { 50 };
            let from = cell(flight.fixed);
            // Between the edges of both, the player's being one cell from its middle.
            let edges = i32::from(row.size) / 2 + 1;
            let (dx, dy) = (((home.0 - from.0).abs() - edges).max(0), ((home.1 - from.1).abs() - edges).max(0));
            let way = ((dx.max(dy) * 2 + dx.min(dy)) / 2).min(far);
            let in_town = flight.room.map_or_else(|| self.in_town_near(owner, from), |room| self.effect_room_in_town(room as u32));
            let stored = self.st.combat.flights.get_mut(&guid)?;
            let step = i64::from(stored.velocity.abs()) << 4;
            let Some(copy) = stored.weapon_copy.as_mut().filter(|copy| !copy.returning && step > 0 && !in_town) else { return Some(1) };
            copy.returning = true;
            if let Some(contacts) = &mut copy.contacts {
                contacts.clear();
            }
            stored.total = ((i64::from(way) << 16) / step).max(1) as i32;
            stored.remaining = stored.total;
            stored.last_contact = Some(owner);
            self.missile_path_toward(guid, home);
            return Some(4);
        }
        // Any skill may name the warp; ESR's Warshrike does.
        if row.srv_hit_func != 42 || flight.skill != self.fixed(WARP) && !self.esr_combat() {
            return None;
        }
        let at = cell(flight.fixed);
        if self.u(owner).kind != UNIT_PLAYER
            || self.mode_zero_death(owner)
            || self.unit_in_town(owner)
            || flight.room.map_or_else(|| self.in_town_near(owner, at), |room| self.effect_room_in_town(room as u32))
        {
            return Some(1);
        }
        let skill = self.skill_row(flight.skill);
        let radius = if row.hit_par1 > 0 { row.hit_par1 } else {
            self.skill_calc_value(owner, skill.aurarangecalc, flight.skill, flight.level)
        };
        let mut hit = self.missile_set_damage(&mut flight.clone(), None);
        hit.result_flags |= row.result_flags as u16;
        hit.hit_flags |= row.hit_flags as i32;
        // The level where the missile ends decides. Rule 0 only keeps the owner in place.
        let rule = self.teleport_rule(flight.room.map(|room| room as u32).or(self.u(owner).room));
        if rule == 2 && self.teleport_blocked(owner, at) {
            return Some(1);
        }
        if rule != 0 {
            self.relocate_player(owner, at);
        }
        self.apply_area_damage(owner, at, radius, &hit);
        Some(1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{RuntimeProfile, monster::live_tests::kill_award_area};

    fn melee(profile: RuntimeProfile, skill: i32, seqnum: i32) -> bool {
        let mut area = kill_award_area();
        area.st.rules.runtime_profile = profile;
        let mut rows = vec![SkillRow::default(); MIRROR as usize + 1];
        rows[skill as usize].seqnum = seqnum;
        area.st.combat.rules = Some(CombatRules { skills: rows.into(), ..Default::default() });
        area.with_ctx(|ctx| ctx.warlock_melee_skill(skill))
    }

    #[test]
    fn warlock_melee_runs_wherever_added_content_runs() {
        for (skill, seqnum) in [(CLEAVE, 24), (MIRROR, 25)] {
            assert!(melee(RuntimeProfile::d2r34_vanilla(), skill, seqnum));
            assert!(melee(RuntimeProfile::d2r34_classic_113c(), skill, seqnum));
            assert!(!melee(RuntimeProfile::legacy_114d(), skill, seqnum));
        }
        assert!(!melee(RuntimeProfile::d2r34_classic_113c(), ECHO, 24));
    }
}
