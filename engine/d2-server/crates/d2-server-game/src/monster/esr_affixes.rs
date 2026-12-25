//! ESR's monster modifiers (monster-affixes): skills cast when struck, when attacking and on a landed hit, other
//! bonuses at spawn, a mana burn for each hit, and the mod's own auras.

use super::summon::montype;
use super::umod::{UmodInit, UmodPhase};
use super::*;
use crate::monster::live::UNIT_PLAYER;
use crate::seed::Seed;
use d2_tables::settings::Table;

mod id {
    pub(super) const EXTRA_STRONG: u8 = 5;
    pub(super) const EXTRA_FAST: u8 = 6;
    pub(super) const CURSED: u8 = 7;
    pub(super) const MAGIC_RESISTANT: u8 = 8;
    pub(super) const FIRE: u8 = 9;
    pub(super) const LIGHTNING: u8 = 17;
    pub(super) const COLD: u8 = 18;
    pub(super) const MANA_BURN: u8 = 25;
    pub(super) const TELEPORT: u8 = 26;
    pub(super) const SPECTRAL: u8 = 27;
    pub(super) const STONE_SKIN: u8 = 28;
    pub(super) const AURA_ENCHANTED: u8 = 30;
}

const LEVEL: u32 = 12;
const MANA: u32 = 8;
const MAXMANA: u32 = 9;
const DAMAGE_PERCENT: u32 = 25;
const ATTACK_RATE: u32 = 68;
/// Damage of fire, lightning, cold, poison, magic and physical spells.
const SPELL_DAMAGE: [u32; 6] = [329, 330, 331, 332, 482, 483];
/// monumod.txt constant with Cursed's chance to work.
const CURSED_CHANCE: i32 = 34;
/// Monster type of a monster that keeps the game's own curse.
const OWN_CURSE: u16 = 0x800;
/// Monster type the game leaves out of modifiers.
const NO_MODIFIERS: u16 = 0x400;
/// A cooldown all skills of a modifier share.
const WHOLE: i32 = -1;

/// Magic Resistant raises a resistance up to 95, and what is over becomes the other stats, at `cost` points each.
const RESIST_LIMIT: i32 = 95;
const RESIST_BONUS: i32 = 50;
const RESIST: [(u32, &[u32], i32); 6] = [
    (39, &[142], 2),
    (43, &[148], 2),
    (41, &[144], 2),
    (37, &[146], 2),
    (36, &[338, 339, 340], 2),
    (45, &[110], 1),
];

const UBER_MEPHISTO: i32 = 704;
const LORD_DE_SEIS: i16 = 37;

fn number(settings: &Table, key: &str) -> i32 {
    settings.get(key).and_then(|v| v.as_integer()).unwrap_or(0) as i32
}

fn skill(settings: &Table, key: &str) -> Option<i32> {
    settings.get(key).and_then(|v| v.as_integer()).filter(|&id| id >= 0).map(|id| id as i32)
}

fn skills(settings: &Table, key: &str) -> Vec<i32> {
    let list = settings.get(key).and_then(|v| v.as_array());
    list.into_iter().flatten().filter_map(|v| v.as_integer()).map(|id| id as i32).collect()
}

/// `value` with `percent` more (or less) of itself for each level.
fn scaled(value: i32, percent: i32, levels: i32) -> i32 {
    let share = (100 + i64::from(percent) * i64::from(levels)).max(0);
    (i64::from(value) * share / 100).min(i64::from(i32::MAX)) as i32
}

/// The skill and level of an aura from a list of `{ skill, divisor, .. }`, for a random value.
fn pick_aura(list: &[d2_tables::settings::Value], roll: u32, level: i32) -> Option<(i32, i32)> {
    let field = |row: &d2_tables::settings::Value, key: &str, default: i64| row.get(key).and_then(|v| v.as_integer()).unwrap_or(default);
    let open = || list.iter().filter(|row| field(row, "min_level", 0) <= i64::from(level) && field(row, "weight", 1) > 0);
    let total: i64 = open().map(|row| field(row, "weight", 1)).sum();
    let mut left = i64::from(roll).checked_rem(total)?;
    let row = open().find(|row| {
        left -= field(row, "weight", 1);
        left < 0
    })?;
    let points = (i64::from(level) + field(row, "level_offset", 0)) * field(row, "multiplier", 1) / field(row, "divisor", 6).max(1);
    Some((field(row, "skill", -1) as i32, points.clamp(1, 99) as i32))
}

impl Ctx<'_> {
    pub(super) fn affix_settings(&self) -> Option<&'static Table> {
        self.st.rules.data_profile().settings().plugin("monster-affixes", "")
    }

    fn rank(&self, unit: UnitId) -> u16 {
        self.st.combat.summon.mon_type.get(&unit).copied().unwrap_or(0)
    }

    fn affixes(&self, unit: UnitId) -> Vec<u8> {
        let list = self.st.combat.summon.umods.get(&unit);
        list.map_or_else(Vec::new, |list| list.iter().copied().take_while(|&umod| umod != 0).collect())
    }

    fn levels_above(&self, unit: UnitId, settings: &Table) -> i32 {
        (self.u(unit).stat(LEVEL) - number(settings, "high_level_start")).max(0)
    }

    fn add_affix_stat(&mut self, unit: UnitId, stat: u32, value: i32) {
        let unit = self.um(unit);
        let base = unit.stats.get(&stat.into()).copied().unwrap_or(0);
        unit.set(stat, base.saturating_add(value));
    }

    /// Whether ESR leaves out what the game does for this modifier at this moment.
    pub(super) fn affix_replaced(&self, unit: UnitId, umod: u8, phase: UmodPhase) -> bool {
        use UmodPhase::*;
        self.affix_settings().is_some()
            && match (umod, phase) {
                (id::FIRE | id::COLD | id::LIGHTNING, Event) | (id::LIGHTNING, Damaged | ModeChange) => true,
                (id::SPECTRAL, ModeStart | Missile) => true,
                (id::CURSED, AttackHit) => self.rank(unit) & OWN_CURSE == 0,
                _ => false,
            }
    }

    /// The spawn bonuses that replace the game's. True when nothing of the game's is left to do.
    pub(super) fn affix_init(&mut self, unit: UnitId, init: &UmodInit) -> bool {
        let Some(settings) = self.affix_settings() else { return false };
        let levels = self.levels_above(unit, settings);
        match init.umod {
            id::EXTRA_STRONG => {
                let percent = number(settings, "strong_percent_per_level");
                let damage = scaled(number(settings, "strong_damage_percent"), percent, levels);
                let spells = scaled(number(settings, "strong_spell_damage_percent"), percent, levels);
                self.add_affix_stat(unit, DAMAGE_PERCENT, damage);
                for stat in SPELL_DAMAGE {
                    self.add_affix_stat(unit, stat, spells);
                }
                true
            }
            id::EXTRA_FAST => {
                let difficulty = ["normal", "nightmare", "hell"][usize::from(self.st.rules.difficulty.min(2))];
                self.add_affix_stat(unit, ATTACK_RATE, number(settings, &format!("fast_attack_rate_{difficulty}")));
                let cast = number(settings, &format!("fast_cast_rate_{difficulty}"));
                self.add_affix_stat(unit, number(settings, "fast_cast_rate_stat") as u32, cast);
                let fewer = (number(settings, "fast_frames_percent_per_level") * levels).min(100);
                if fewer > 0 {
                    self.um(unit).set(number(settings, "fast_frames_stat") as u32, fewer);
                }
                false
            }
            id::MAGIC_RESISTANT => {
                if self.rank(unit) & NO_MODIFIERS == 0 {
                    let bonus = scaled(RESIST_BONUS, number(settings, "magic_resistant_percent_per_level"), levels);
                    self.magic_resistant(unit, bonus);
                }
                true
            }
            id::MANA_BURN | id::SPECTRAL | id::STONE_SKIN => true,
            _ => false,
        }
    }

    fn magic_resistant(&mut self, unit: UnitId, bonus: i32) {
        for (resist, others, cost) in RESIST {
            let gain = (RESIST_LIMIT - self.u(unit).stat(resist)).clamp(0, bonus);
            self.add_affix_stat(unit, resist, gain);
            for &stat in others {
                self.add_affix_stat(unit, stat, (bonus - gain) / cost);
            }
        }
    }

    /// Minions copy modifiers without their spawn bonuses. Magic Resistant is the one that works for them.
    pub(super) fn affix_minion(&mut self, unit: UnitId, given: &[UmodInit]) {
        let copied = !given.iter().any(|init| init.umod == id::MAGIC_RESISTANT) && self.affixes(unit).contains(&id::MAGIC_RESISTANT);
        if copied && self.rank(unit) & montype::MINION != 0 && self.affix_settings().is_some() {
            self.affix_init(unit, &UmodInit { umod: id::MAGIC_RESISTANT, ..Default::default() });
        }
    }

    /// Cast a modifier's skill unless its cooldown still runs. The skill's own delay starts it, or `cooldown` frames.
    fn affix_cast(&mut self, unit: UnitId, umod: u8, skill: i32, target: Option<UnitId>, level: i32, cooldown: Option<i32>, shared: i32) {
        if self.combat_rules().is_none_or(|rules| usize::try_from(skill).map_or(true, |id| id >= rules.skills.len())) {
            return;
        }
        let level = level.max(1);
        let frames = cooldown.unwrap_or_else(|| {
            let row = self.skill_row(skill);
            if row.delay == -1 { 0 } else { self.skill_calc_value(unit, row.delay, skill, level) }
        });
        self.st.combat.affix_casting = true;
        match target.filter(|&target| target != unit) {
            Some(target) => self.cast_on_target_unit(unit, skill, level, target, 0),
            None => self.cast_item_effect_at_path_target(unit, skill, level, 0),
        };
        self.st.combat.affix_casting = false;
        if frames > 0 {
            let end = self.now() + frames as u32;
            self.st.combat.affix_cooldowns.insert((unit, umod, shared), end);
        }
    }

    fn affix_ready(&self, unit: UnitId, umod: u8, shared: i32) -> bool {
        self.st.combat.affix_cooldowns.get(&(unit, umod, shared)).is_none_or(|&end| self.now() >= end)
    }

    /// A unique monster was struck.
    pub(crate) fn affix_struck(&mut self, unit: UnitId, attacker: UnitId) {
        let Some(settings) = self.affix_settings() else { return };
        if self.st.combat.affix_casting || self.rank(unit) & montype::UNIQUE == 0 {
            return;
        }
        for umod in self.affixes(unit) {
            let key = match umod {
                id::FIRE => "fire_enchanted_skill",
                id::COLD => "cold_enchanted_skill",
                id::LIGHTNING => "lightning_enchanted_skill",
                id::STONE_SKIN => "stone_skin_skill",
                id::TELEPORT => "teleport_skill",
                _ => continue,
            };
            let Some(cast) = skill(settings, key).filter(|_| self.affix_ready(unit, umod, WHOLE)) else { continue };
            let mut cooldown = None;
            if umod == id::TELEPORT {
                if self.um(unit).seed.draw() % 100 >= number(settings, "teleport_chance") as u32 {
                    continue;
                }
                // Below 0 the skill's own delay counts.
                cooldown = Some(number(settings, "teleport_cooldown_frames")).filter(|&frames| frames >= 0);
            }
            let level = self.u(unit).stat(LEVEL);
            self.affix_cast(unit, umod, cast, Some(attacker), level, cooldown, WHOLE);
        }
    }

    /// A monster started an attack or a spell: Spectral Hit casts one of its skills that is ready.
    pub(crate) fn affix_action(&mut self, unit: UnitId) {
        let Some(settings) = self.affix_settings() else { return };
        let attacks = matches!(self.u(unit).mode, 4 | 5 | 7..=11);
        if !attacks || self.st.combat.affix_casting || !self.affixes(unit).contains(&id::SPECTRAL) {
            return;
        }
        let rank = self.rank(unit);
        if rank & montype::UNIQUE == 0 && rank & (montype::MINION | NO_MODIFIERS) != 0 {
            return;
        }
        let ready: Vec<i32> = (1..=4)
            .filter_map(|n| skill(settings, &format!("spectral_hit_skill_{n}")))
            .filter(|&cast| self.affix_ready(unit, id::SPECTRAL, cast))
            .collect();
        let pick = if ready.len() > 1 { self.um(unit).seed.draw() as usize % ready.len() } else { 0 };
        let Some(&cast) = ready.get(pick) else { return };
        let (target, level) = (self.u(unit).target, self.u(unit).stat(LEVEL));
        self.affix_cast(unit, id::SPECTRAL, cast, target, level, None, cast);
    }

    /// A monster landed a hit: Cursed casts a random curse, Mana Burn takes mana.
    pub(crate) fn affix_landed(&mut self, unit: UnitId, victim: UnitId) {
        let Some(settings) = self.affix_settings() else { return };
        let affixes = self.affixes(unit);
        if affixes.contains(&id::MANA_BURN) {
            self.affix_mana_burn(unit, victim, settings);
        }
        let curses = skills(settings, "cursed_skills");
        if !affixes.contains(&id::CURSED) || curses.is_empty() || self.st.combat.affix_casting
            || self.rank(unit) & (OWN_CURSE | NO_MODIFIERS) != 0
        {
            return;
        }
        let chance = self.combat_rules().map_or(0, |rules| rules.monskill.umod.constant(CURSED_CHANCE));
        if (self.um(unit).seed.draw() % 100) as i32 >= chance {
            return;
        }
        let pick = if curses.len() > 1 { self.um(unit).seed.draw() as usize % curses.len() } else { 0 };
        if self.affix_ready(unit, id::CURSED, WHOLE) {
            let level = self.u(unit).stat(LEVEL) / 5 + 1;
            self.affix_cast(unit, id::CURSED, curses[pick], Some(victim), level, None, WHOLE);
        }
    }

    /// Burn a share of a player's whole mana. One burn has to end before any monster can start another.
    fn affix_mana_burn(&mut self, monster: UnitId, player: UnitId, settings: &Table) {
        let (mana, max) = (self.u(player).stat(MANA), self.u(player).stat(MAXMANA));
        if self.u(player).kind != UNIT_PLAYER || self.mana_burn_immune(player) || mana <= 0 || max <= 0 || !self.affix_ready(player, id::MANA_BURN, WHOLE) {
            return;
        }
        let burnt = i64::from(max) * i64::from(number(settings, "mana_burn_percent")) / 100;
        self.um(player).set(MANA, (i64::from(mana) - burnt).max(0) as i32);
        let percent = -number(settings, "mana_burn_cooldown_percent_per_level");
        let frames = scaled(number(settings, "mana_burn_cooldown_frames"), percent, self.levels_above(monster, settings));
        let end = self.now() + frames as u32;
        self.st.combat.affix_cooldowns.insert((player, id::MANA_BURN, WHOLE), end);
    }

    /// The aura of an Aura Enchanted monster, with its level.
    pub(super) fn affix_aura(&self, unit: UnitId, level: i32, name_seed: u16, boss_no: i16) -> Option<(i32, i32)> {
        let settings = self.affix_settings()?;
        if self.u(unit).class_id == UBER_MEPHISTO {
            return Some((skill(settings, "uber_mephisto_aura_skill")?, number(settings, "uber_mephisto_aura_level")));
        }
        let level = level.max(1);
        if boss_no == LORD_DE_SEIS {
            let divisor = number(settings, "lord_de_seis_aura_divisor").max(1);
            return Some((skill(settings, "lord_de_seis_aura_skill")?, (level / divisor).clamp(1, 99)));
        }
        pick_aura(settings.get("aura_enchanted_skills")?.as_array()?, self.aura_roll(unit, name_seed), level)
    }

    fn aura_roll(&self, unit: UnitId, name_seed: u16) -> u32 {
        // A monster without a name seed would get the same aura each time.
        let seed = if name_seed != 0 { u32::from(name_seed) } else { self.u(unit).guid.wrapping_mul(0x9E37_79B9) };
        Seed::from_initial(seed).draw()
    }

    /// An Aura Enchanted Herald gets one more aura, the way an item gives one. Both come from the same roll.
    pub(crate) fn herald_aura(&mut self, unit: UnitId) {
        if !self.affixes(unit).contains(&id::AURA_ENCHANTED) || self.u(unit).class_id == UBER_MEPHISTO {
            return;
        }
        let name_seed = self.st.combat.monskill.name_seed.get(&unit).copied().unwrap_or(0);
        let level = self.u(unit).stat(stat::LEVEL).max(1);
        let list = self.affix_settings().and_then(|settings| settings.get("herald_aura_skills")?.as_array());
        let picked = list.and_then(|list| pick_aura(list, self.aura_roll(unit, name_seed), level));
        if let Some((skill, level)) = picked.filter(|&(skill, _)| skill >= 0) {
            self.um(unit).set(StatKey::new(super::aura::STAT_ITEM_AURA, skill as u32), level);
            self.sync_item_auras(unit, &std::collections::BTreeMap::new());
        }
    }

    /// Extra Fast monsters of a high level need fewer frames for an action. Returns the faster animation speed.
    pub(crate) fn affix_action_speed(&self, unit: UnitId, speed: i32) -> i32 {
        let Some(settings) = self.affix_settings() else { return speed };
        let u = self.u(unit);
        let percent = u.stat(number(settings, "fast_frames_stat") as u32).min(100);
        if percent <= 0 || speed <= 0 || !matches!(u.mode, 3..=11 | mon_skill::MODE_SEQUENCE) {
            return speed;
        }
        let least = number(settings, "fast_frames_minimum");
        if u.mode == mon_skill::MODE_SEQUENCE {
            // Only a sequence that has just started, at the speed of an attack or a cast.
            let Some(seq) = u.anim.seq.as_ref().filter(|seq| seq.frame == 0) else { return speed };
            let events: Vec<bool> = seq.rows.iter().map(|row| row.event != 0).collect();
            return shorter_sequence(&events, speed, percent, least);
        }
        let length = i64::from(u.anim.record.frames) << 8;
        shorter_action(length, speed, percent, least)
    }
}

/// The slowest speed that ends an action in `percent` fewer frames, never in fewer than `least`.
fn shorter_action(length: i64, speed: i32, percent: i32, least: i32) -> i32 {
    let rate = i64::from(speed);
    let now = (length + rate - 1) / rate - 1;
    let wanted = (now * i64::from(100 - percent) / 100).max(i64::from(least));
    if wanted >= now { speed } else { ((length + wanted) / (wanted + 1)).clamp(rate, 0x7FFF) as i32 }
}

/// The same for a sequence, which keeps every one of its hits.
fn shorter_sequence(events: &[bool], speed: i32, percent: i32, least: i32) -> i32 {
    let length = (events.len() as i32) << 8;
    let now = (length + speed - 1) / speed;
    let wanted = (now * (100 - percent) / 100).max(least);
    let rate = |frames: i32| ((length + frames - 1) / frames).min(0x7FFF);
    let lands = |rate: i32| {
        let mut hit = vec![false; events.len()];
        hit[0] = events[0];
        let mut at = 0;
        while at + rate < length {
            let steps = (at >> 8) as usize + 1..=((at + rate) >> 8) as usize;
            if let Some(last) = steps.rev().find(|&step| events[step]) {
                hit[last] = true;
            }
            at += rate;
        }
        hit == events
    };
    (wanted.max(1)..now).map(rate).find(|&rate| rate > speed && lands(rate)).unwrap_or(speed)
}

#[cfg(test)]
#[path = "esr_affixes_tests.rs"]
mod tests;
