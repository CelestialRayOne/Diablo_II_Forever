//! ESR's combat rules, ported from its D2RLoader plugins. They run under the D2RLoader profile only; the numbers are
//! the mod's own settings (`d2rloader/config/celestialrayone.*.toml`).

use super::*;
use crate::monster::anim;
use crate::monster::hit::StateArgs;
use summon::montype;

/// critical-strike-damage: this stat adds to the 200 percent of a critical hit.
const CRITICAL_DAMAGE: u32 = 434;
const MAX_CRITICAL_PERCENT: i64 = 100_000;
/// crushing-blow: this stat makes Crushing Blow stronger, in percent.
const CRUSHING_EFFECT: u32 = 1045;
/// dodge-avoid-evade-cap.
/// engine-improvements `resistance_floor`.
pub(crate) const RESISTANCE_FLOOR: i32 = -1000;
/// cast-rate-cap: the faster cast rate past which more changes nothing, and the lowest that counts.
const CAST_CAP: i32 = 500;
const CAST_FLOOR: i32 = -300;
/// item-quantity: the percent of picks a killer adds.
const EXTRA_ITEMS: u32 = 426;
/// max-life-one.
pub(crate) const MAX_LIFE_ONE: u32 = 512;
/// max-physical-resist: this stat raises the limit of 50 percent, up to 95.
pub(crate) const MAX_PHYSICAL_RESIST: u32 = 1091;
/// summon-resist-cap: the summon whose resistances have no limit while its owner has the stat.
const UNCAPPED_SUMMON: (i32, u32) = (423, 511);
/// extra-curses: how many more curses of one caster a target keeps.
const EXTRA_CURSES: u32 = 1016;
/// bleed.
const BLEED_MIN: u32 = 435;
const BLEED_MAX: u32 = 436;
pub(crate) const BLEED_LENGTH: u32 = 437;
const STATE_BLEED: u32 = 62;
const STATE_POISON_IMMUNITY: u32 = 25;
const STATE_INVINCIBLE: u32 = 679;
/// death-penalty-safe-levels.
const SAFE_LEVELS: [i32; 19] = [141, 146, 149, 154, 159, 162, 175, 180, 181, 184, 190, 197, 198, 199, 202, 203, 206, 211, 213];
/// trap-owner-credit: Assassin traps and the two ballistas.
const CREDITED_TRAPS: [i32; 10] = [410, 411, 412, 413, 415, 416, 1141, 1142, 1267, 1485];

/// finisher-state-protection: states a finishing move does not end.
const FINISHER_KEEPS: [u32; 4] = [208, 223, 234, 250];
/// ally-ignore-list: monsters no ally picks as a target.
pub(crate) const ALLIES_IGNORE: [i32; 1] = [1110];

/// attack-rating `[curve]`: the chance to hit in percent for a ratio of attack rating to defense.
fn attack_curve(ratio: f64) -> f64 {
    const PIVOT: f64 = 5.0;
    const STEEPNESS: i32 = 5;
    const TAIL: f64 = 3.0;
    const LATE_TAIL: f64 = 1.0;
    const BLEND: (f64, f64) = (30.0, 100.0);
    const SNAP: f64 = 99.5;
    if ratio < PIVOT {
        return 100.0 / (1.0 + (PIVOT / ratio).powi(STEEPNESS));
    }
    let above = ratio - PIVOT;
    let early = 50.0 + 50.0 * above / (above + TAIL);
    let late = 50.0 + 50.0 * above / (above + LATE_TAIL);
    let t = ((ratio - BLEND.0) / (BLEND.1 - BLEND.0)).clamp(0.0, 1.0);
    let value = early + t * t * (3.0 - 2.0 * t) * (late - early);
    if value >= SNAP { 100.0 } else { value }
}

/// attack-rating `[defense_curve]`: a hostile monster against a player, a hireling or a summon.
fn defense_curve(ratio: f64) -> f64 {
    100.0 / (1.0 + (5.0 / ratio).powf(0.75))
}

/// The chance to hit in percent. `rating` and `armor` are not negative.
fn hit_chance(rating: i32, armor: i32, on_player_side: bool) -> i32 {
    if armor <= 0 {
        return 100;
    }
    if rating <= 0 {
        return 0;
    }
    let ratio = f64::from(rating) / f64::from(armor);
    let value = if on_player_side { defense_curve(ratio) } else { attack_curve(ratio) };
    (value + 1e-11).floor().clamp(0.0, 100.0) as i32
}

/// The percent the cast animation runs at.
fn cast_rate(faster: i32) -> i32 {
    let base = anim::DIMINISHED_STATS[2].1;
    let bonus = if faster >= 0 {
        anim::diminished(2, faster)
    } else {
        // The mirror image of the bonus curve. The original's has a pole at -120.
        let faster = faster.max(CAST_FLOOR);
        base * faster / (base - faster)
    };
    (100 + bonus).min(100 + base * CAST_CAP / (base + CAST_CAP))
}

/// The life a bleed takes each frame and how many frames it lasts. `sources` counts the attacker's stat lists with a
/// bleed length: their lengths average, their percents add.
fn bleed(physical: i32, percent: i32, length: i32, sources: i32) -> Option<(i32, i32)> {
    let frames = length / sources.max(1);
    let divisor = frames.wrapping_mul(100);
    if frames <= 0 || divisor <= 0 {
        return None;
    }
    let rate = (i64::from(percent) * i64::from(physical) / i64::from(divisor)).clamp(i32::MIN.into(), i32::MAX.into()) as i32;
    (rate > 0).then_some((rate, frames))
}

/// Physical damage of a critical hit.
pub(crate) fn critical_damage(damage: i32, percent: i32) -> i32 {
    (i64::from(damage) * i64::from(percent) / 100).clamp(i32::MIN.into(), i32::MAX.into()) as i32
}

impl Ctx<'_> {
    pub(crate) fn esr_combat(&self) -> bool {
        self.st.rules.data_profile().is_d2rloader()
    }

    /// The player who owns a hireling, a summon or a summon's summon.
    fn owning_player(&self, unit: UnitId) -> Option<UnitId> {
        let mut current = unit;
        for _ in 0..8 {
            let Some(owner) = crate::monster::ai::AiHost::unit_owner(self, current) else { return None };
            if owner == current {
                return None;
            }
            match self.u(owner).kind {
                UNIT_PLAYER => return Some(owner),
                UNIT_MONSTER => current = owner,
                _ => return None,
            }
        }
        None
    }

    fn is_players_minion(&self, unit: UnitId) -> bool {
        self.owning_player(unit).is_some()
    }

    /// The owner a trap's hits and kills count for.
    pub(crate) fn trap_credit(&self, unit: UnitId) -> Option<UnitId> {
        if !self.esr_combat() || self.u(unit).kind != UNIT_MONSTER || !CREDITED_TRAPS.contains(&self.u(unit).class_id) {
            return None;
        }
        self.owning_player(unit)
    }

    /// The percent of picks a killer, or the player who owns it, adds to a monster's drop.
    pub(crate) fn esr_extra_items(&self, killer: UnitId) -> i32 {
        if !self.esr_combat() {
            return 0;
        }
        let player = if self.u(killer).kind == UNIT_PLAYER { Some(killer) } else { self.owning_player(killer) };
        player.map_or(0, |p| self.u(p).stat(EXTRA_ITEMS).max(0))
    }

    pub(super) fn survives_finisher(&self, state: u32) -> bool {
        self.esr_combat() && FINISHER_KEEPS.contains(&state)
    }

    /// Start the cooldown of a chance to cast skill, or false while the last one still runs (proc-cooldowns).
    pub(super) fn proc_ready(&mut self, unit: UnitId, skill: i32, level: i32) -> bool {
        if !self.esr_combat() {
            return true;
        }
        let row = self.skill_row(skill);
        if row.proc_cooldown == -1 {
            return true;
        }
        let now = self.now();
        if self.st.combat.proc_cooldowns.get(&(unit, skill)).is_some_and(|&end| now < end) {
            return false;
        }
        let frames = self.skill_calc_value(unit, row.proc_cooldown, skill, level);
        if frames > 0 {
            self.st.combat.proc_cooldowns.insert((unit, skill), now + frames as u32);
        }
        true
    }

    /// A proc that did not cast gives its cooldown back.
    pub(super) fn proc_failed(&mut self, unit: UnitId, skill: i32) {
        self.st.combat.proc_cooldowns.remove(&(unit, skill));
    }

    /// The `petmax` formula of a summon skill allows none (petmax-lock).
    pub(super) fn summon_locked(&mut self, unit: UnitId, skill: i32, level: i32, row: &SkillRow) -> bool {
        self.esr_combat() && self.u(unit).kind == UNIT_PLAYER && row.petmax != -1 && self.skill_calc_value(unit, row.petmax, skill, level) <= 0
    }

    pub(crate) fn poison_immune(&self, unit: UnitId) -> bool {
        self.esr_combat() && self.u(unit).state(STATE_POISON_IMMUNITY)
    }

    /// No damage lowers the unit's life. A skill's life cost still does.
    pub(crate) fn invincible(&self, unit: UnitId) -> bool {
        self.esr_combat() && self.u(unit).state(STATE_INVINCIBLE)
    }

    pub(super) fn death_costs_no_experience(&self, victim: UnitId) -> bool {
        self.esr_combat() && SAFE_LEVELS.contains(&self.unit_level_id(victim))
    }

    /// The result flag that hides a hit from kill and damage events. ESR counts holy aura, Iron Maiden and
    /// Attacker Takes Damage kills (soft-hit-removal).
    pub(super) fn soft_hit(&self) -> u16 {
        if self.esr_combat() { 0 } else { 0x20 }
    }

    /// Player monsters have a player's resistance limits, without the difficulty penalty.
    pub(crate) fn caps_summon_resistance(&self, unit: UnitId) -> bool {
        if !self.esr_combat() || self.u(unit).kind != UNIT_MONSTER || self.st.class_rules(unit).class.align != 1 {
            return false;
        }
        let (class, stat) = UNCAPPED_SUMMON;
        !(self.u(unit).class_id == class && self.owning_player(unit).is_some_and(|owner| self.u(owner).stat(stat) != 0))
    }

    /// The curse a new one from `caster` replaces or refreshes.
    pub(crate) fn curse_to_replace(&self, caster: UnitId, target: UnitId, state: u32) -> Option<usize> {
        let states = &self.u(target).states;
        if !self.esr_combat() {
            return states.by_flags(0x20);
        }
        let curses = || states.lists.iter().enumerate().filter(|(_, l)| l.flags & 0x20 != 0);
        if let Some((same, _)) = curses().rfind(|(_, l)| l.state == state) {
            return Some(same);
        }
        let room = 1 + self.u(caster).stat(EXTRA_CURSES).max(0) as usize;
        // Lists are attached in order, so the first is the oldest.
        if curses().count() < room { None } else { curses().next().map(|(index, _)| index) }
    }

    /// Make the target bleed for a share of the physical damage left after resistance.
    pub(crate) fn esr_bleed(&mut self, attacker: UnitId, target: UnitId, physical: i32) {
        if !self.esr_combat() || physical <= 0 || attacker as usize >= self.st.units.len() {
            return;
        }
        let unit = self.u(attacker);
        let (min, max, length) = (unit.stat(BLEED_MIN), unit.stat(BLEED_MAX), unit.stat(BLEED_LENGTH));
        if min <= 0 || length <= 0 {
            return;
        }
        let sources = self.bleed_sources(attacker);
        let percent = if max >= min { min + (self.um(attacker).seed.draw() % (max - min + 1) as u32) as i32 } else { min };
        let Some((rate, frames)) = bleed(physical, percent, length, sources) else { return };
        let args = StateArgs { unit: attacker, target, skill: 0, skill_level: rate, duration_frames: frames, stat: stat::HPREGEN, skill_calc: -rate, state: STATE_BLEED };
        self.set_state_with_expiry_list(args, Expire::Default);
    }

    /// Worn items and states that carry a bleed length of their own.
    fn bleed_sources(&self, unit: UnitId) -> i32 {
        let u = self.u(unit);
        let states = u.states.lists.iter().filter(|list| list.base(BLEED_LENGTH) > 0).count();
        states as i32 + u.bleed_sources
    }

    pub(crate) fn esr_hit_chance(&self, attacker: UnitId, defender: UnitId, rating: i32, armor: i32) -> Option<i32> {
        if !self.esr_combat() {
            return None;
        }
        let hostile = self.u(attacker).kind == UNIT_MONSTER && !self.is_players_minion(attacker);
        let ours = self.u(defender).kind == UNIT_PLAYER || self.u(defender).kind == UNIT_MONSTER && self.is_players_minion(defender);
        Some(hit_chance(rating, armor, hostile && ours))
    }

    /// The percent of physical damage a critical hit of `unit` deals, 200 without ESR's stat.
    pub(crate) fn critical_percent(&self, unit: UnitId) -> i32 {
        if !self.esr_combat() {
            return 200;
        }
        let bonus = missile_owner(self.st, unit).map_or(0, |u| u.stat(CRITICAL_DAMAGE));
        (200 + i64::from(bonus)).clamp(0, MAX_CRITICAL_PERCENT) as i32
    }

    /// The life a Crushing Blow takes. `divisor` is the original's, already doubled for a ranged hit.
    pub(super) fn esr_crushing_blow(&self, attacker: UnitId, target: UnitId, divisor: i32, ranged: bool) -> i32 {
        let share = if self.u(target).kind != UNIT_MONSTER || self.ass_is_hireling(target) {
            50
        } else if self.st.class_rules(target).class.flag(crate::monster::tables::flag::BOSS) || self.check_monster_type(target, montype::SUPERUNIQUE) {
            16
        } else if self.check_monster_type(target, montype::UNIQUE) {
            25
        } else {
            50
        };
        let effect = 100 + self.u(attacker).stat(CRUSHING_EFFECT).max(-100);
        // A ranged hit is as strong as a melee hit.
        let divisor = i64::from(if ranged { (divisor / 2).max(1) } else { divisor });
        let scaled = ((divisor * 100 + share / 2) / share).max(1);
        let mut life = i64::from(self.u(target).stat(stat::HITPOINTS)) / scaled;
        let resist = i64::from(self.u(target).stat(crate::monster::defense::stat::DAMAGERESIST).clamp(0, 100));
        life -= life * resist / 100;
        (life * i64::from(effect) / 100).clamp(0, i32::MAX.into()) as i32
    }

    /// The percent of the cast animation's speed.
    pub(super) fn cast_rate(&self, player: UnitId) -> i32 {
        let faster = self.u(player).stat(anim::DIMINISHED_STATS[2].0);
        if self.esr_combat() { cast_rate(faster) } else { (100 + anim::diminished(2, faster)).min(0xAF) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_attack_curve_matches_the_plugin() {
        // Ratio 5 is the pivot; 1:1 is 100 / (1 + 5^5); defense 0 always hits, attack rating 0 never.
        for (rating, armor, want) in [(5000, 1000, 50), (1000, 1000, 0), (4000, 1000, 24), (8000, 1000, 75), (30_000, 1000, 94), (1000, 0, 100), (0, 10, 0)] {
            assert_eq!(hit_chance(rating, armor, false), want, "{rating}:{armor}");
        }
        // Past the end of the blend only the late tail counts, and 99.5 becomes 100.
        assert_eq!((hit_chance(100_000, 1000, false), hit_chance(106_000, 1000, false)), (99, 100));
        let chances: Vec<_> = (1..2000).map(|r| hit_chance(r * 100, 1000, false)).collect();
        assert!(chances.is_sorted());
    }

    #[test]
    fn the_defense_curve_is_flatter() {
        assert_eq!([1000, 5000, 20_000].map(|r| hit_chance(r, 1000, true)), [23, 50, 73]);
    }

    #[test]
    fn cast_rate_follows_the_raised_cap_and_the_mirrored_penalty() {
        assert_eq!([0, 200, 500, 5000].map(cast_rate), [100, 175, 196, 196]);
        assert_eq!([-50, -120, -300, -9000].map(cast_rate), [65, 40, 15, 15]);
    }

    #[test]
    fn a_bleed_averages_its_lengths_and_adds_its_percents() {
        // One item with 40 percent over 100 frames: 40 percent of the hit in all.
        assert_eq!(bleed(25_600, 40, 100, 1), Some((102, 100)));
        // Two of them bleed twice as hard for the same time.
        assert_eq!(bleed(25_600, 80, 200, 2), Some((204, 100)));
        assert_eq!((bleed(1, 1, 100, 1), bleed(25_600, 40, 1, 2)), (None, None));
    }

    #[test]
    fn critical_damage_does_not_wrap() {
        assert_eq!([critical_damage(1000, 200), critical_damage(1000, 350), critical_damage(i32::MAX, 400)], [2000, 3500, i32::MAX]);
    }
}
