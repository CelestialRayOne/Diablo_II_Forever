//! ESR's crossbows (crossbow-charges) on a player: the bolts, which hits come from a crossbow skill and how long an
//! attack lasts. The rules are `d2_tables::crossbow`.

use super::*;
use d2_tables::crossbow::{Bolts, CrossbowRules};

/// Uses of a skill that are remembered as fired from a crossbow.
const REMEMBERED: usize = 8192;

#[derive(Clone, Debug, Default)]
pub(crate) struct Crossbows {
    pub(crate) bolts: BTreeMap<UnitId, Bolts>,
    casts: BTreeSet<i32>,
    /// The item spell that starts now comes from a crossbow hit.
    proc: bool,
}

impl Ctx<'_> {
    pub(super) fn crossbow_rules(&self) -> Option<&'static CrossbowRules> {
        self.st.crossbow_rules()
    }

    fn holds_crossbow(&self, unit: UnitId) -> bool {
        self.st.holds_crossbow(unit)
    }

    /// The frames a bolt fired by this skill takes to reload. `None`: no crossbow skill for this unit.
    fn bolt_reload(&mut self, unit: UnitId, skill: i32) -> Option<i32> {
        self.crossbow_rules()?;
        if self.u(unit).kind != UNIT_PLAYER || !self.holds_crossbow(unit) {
            return None;
        }
        let row = self.skill_row(skill);
        let level = skill_level(self.st, self.u(unit), skill);
        Some(self.skill_calc_value(unit, row.global_delay, skill, level)).filter(|&frames| frames > 0)
    }

    /// Whether a crossbow skill has a bolt to fire. `None`: the shared cooldown decides.
    pub(super) fn bolt_ready(&mut self, unit: UnitId, skill: i32) -> Option<bool> {
        self.bolt_reload(unit, skill)?;
        Some(self.st.combat.crossbows.bolts.get(&unit).is_none_or(|bolts| bolts.ready > 0))
    }

    /// Fire a bolt instead of starting the shared cooldown of `frames`.
    pub(super) fn fire_bolt(&mut self, unit: UnitId, frames: i32) -> bool {
        let Some(rules) = self.crossbow_rules().filter(|_| self.u(unit).kind == UNIT_PLAYER && self.holds_crossbow(unit)) else { return false };
        let cast = self.cast_id(unit);
        self.st.combat.crossbows.remember(cast);
        let capacity = self.st.bolt_capacity(rules, unit);
        let bolts = self.st.combat.crossbows.bolts.entry(unit).or_insert_with(|| Bolts::full(capacity));
        bolts.resize(capacity);
        bolts.fire(cast, frames);
        true
    }

    /// A new use of `skill` starts.
    pub(in crate::monster::live) fn begin_skill_cast(&mut self, unit: UnitId, skill: i32) {
        self.st.combat.begin_cast(unit);
        if self.bolt_reload(unit, skill).is_some() {
            let cast = self.cast_id(unit);
            self.st.combat.crossbows.remember(cast);
        }
    }

    fn from_crossbow(&self, unit: UnitId) -> bool {
        self.st.combat.crossbows.casts.contains(&self.cast_id(unit))
    }

    /// Cast an item's spell for a hit. It counts as fired from the crossbow when the hit was.
    pub(super) fn with_crossbow_proc<R>(&mut self, unit: UnitId, f: impl FnOnce(&mut Self) -> R) -> R {
        let own = self.from_crossbow(unit);
        let before = std::mem::replace(&mut self.st.combat.crossbows.proc, own);
        let out = f(self);
        self.st.combat.crossbows.proc = before;
        out
    }

    /// Call right after the cast of an item's spell has its number.
    pub(super) fn mark_crossbow_proc(&mut self, unit: UnitId) {
        if std::mem::take(&mut self.st.combat.crossbows.proc) {
            let cast = self.cast_id(unit);
            self.st.combat.crossbows.remember(cast);
        }
    }

    pub(in crate::monster::live) fn raise_crossbow_hit(&self, attacker: UnitId, hit: &mut Damage) {
        let Some(rules) = self.crossbow_rules().filter(|_| self.u(attacker).kind == UNIT_PLAYER && self.from_crossbow(attacker)) else { return };
        let percent = (100 + i64::from(rules.damage) + i64::from(self.u(attacker).stat(u32::from(rules.damage_stat)))).max(0);
        let parts = [&mut hit.phys, &mut hit.fire, &mut hit.burn, &mut hit.ltng, &mut hit.mag, &mut hit.cold, &mut hit.pois, &mut hit.dmg_total];
        for part in parts.into_iter().filter(|part| **part > 0) {
            *part = (i64::from(*part) * percent / 100).min(i64::from(i32::MAX)) as i32;
        }
    }

    /// An attack with a crossbow lasts as long as the rules say, whatever its speed.
    pub(in crate::monster::live) fn crossbow_timing(&self, unit: UnitId, mode: u32, skill: i32, anim: &mut AnimState) {
        let Some(rules) = self.crossbow_rules().filter(|_| self.u(unit).kind == UNIT_PLAYER) else { return };
        let sequence = mode == pmode::SEQUENCE && skill == rules.sequence_skill;
        if !sequence && mode != pmode::ATTACK1 || !self.holds_crossbow(unit) {
            return;
        }
        let more = self.u(unit).stat(u32::from(rules.frames_stat));
        let length = anim.seq.as_ref().map_or(anim.frame_count, |seq| seq.frame_count) >> 8;
        if let Some(speed) = rules.attack_speed(length, more, sequence) {
            anim.speed = speed;
            if let Some(seq) = &mut anim.seq {
                seq.speed = speed;
            }
        }
    }
}

impl Crossbows {
    fn remember(&mut self, cast: i32) {
        if cast >= 0 {
            self.casts.insert(cast);
            if self.casts.len() > REMEMBERED {
                self.casts.pop_first();
            }
        }
    }
}

impl State {
    fn crossbow_rules(&self) -> Option<&'static CrossbowRules> {
        self.rules.data_profile().settings().crossbow.as_ref()
    }

    fn holds_crossbow(&self, unit: UnitId) -> bool {
        self.combat.arms.get(&unit).is_some_and(|arms| arms.weapon.iter().chain(&arms.other).any(|weapon| weapon.profile.is_a(ITYPE_CROSSBOW)))
    }

    fn bolt_capacity(&self, rules: &CrossbowRules, unit: UnitId) -> i32 {
        rules.capacity(self.units[unit as usize].stat(u32::from(rules.max_stat)))
    }

    /// One frame of reloading. The players whose number of bolts is to be sent: client, unit, stat, value.
    pub(crate) fn reload_crossbows(&mut self) -> Vec<(usize, UnitId, u16, i32)> {
        let Some(rules) = self.crossbow_rules() else { return Vec::new() };
        let players: Vec<(UnitId, usize)> = self.units.iter().filter(|u| u.kind == UNIT_PLAYER).filter_map(|u| Some((u.id, u.client?))).collect();
        let mut writes = Vec::new();
        self.combat.crossbows.bolts.retain(|id, _| players.iter().any(|(player, _)| player == id));
        for (id, client) in players {
            let capacity = self.holds_crossbow(id).then(|| self.bolt_capacity(rules, id));
            let bolts = match (self.combat.crossbows.bolts.entry(id), capacity) {
                (std::collections::btree_map::Entry::Vacant(_), None) => continue,
                (entry, capacity) => entry.or_insert_with(|| Bolts::full(capacity.unwrap_or_default())),
            };
            if let Some(capacity) = capacity {
                bolts.resize(capacity);
            }
            let unit = &self.units[id as usize];
            bolts.tick(rules.reload_rate(matches!(unit.mode, pmode::NEUTRAL | pmode::TOWN_NEUTRAL)));
            let shown = unit.base_stats().get(&crate::stat_key::StatKey::from(u32::from(rules.current_stat))).copied().unwrap_or(0);
            if shown != bolts.ready {
                writes.push((client, id, rules.current_stat, bolts.ready));
            }
        }
        writes
    }
}
