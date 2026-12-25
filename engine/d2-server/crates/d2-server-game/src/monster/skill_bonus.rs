//! Damage bonuses that missiles get when a skill creates them (creation callback 4: `damagepercent` += bonus).
//!
//! D2R gives one to the missiles of Multiple Shot (do function 8, `calc5`), Guided Arrow (10, `calc1`) and Strafe
//! (12, `calc2`). ESR's engine-improvements plugin extends this under the D2RLoader profile:
//! - do functions 10, 17, 43 and 48 take the bonus from `calc5`;
//! - do functions 173, 174 and 175 are 11, 28 and 26 with a `calc5` bonus, and the swing that starts a 173 skill takes
//!   its damage percent from `calc5`, because `calc1` is the number of missiles;
//! - `srvmissile` of a skill on any of these functions, or on 8, gets the same bonus;
//! - a missile hands its bonus to every missile it spawns.

use super::*;

/// The bonuses in effect while missiles are created.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct CreationBonus {
    /// Owner, skill and percent of the innermost do function that gives one.
    cast: Option<(UnitId, i32, i32)>,
    /// An item effect's cast is running: its missiles are not the children of the missile that triggered it.
    item_effect: bool,
}

/// The game's function behind a do function number ESR adds.
const fn base_function(func: i32) -> i32 {
    match func {
        173 => 11,
        174 => 28,
        175 => 26,
        _ => func,
    }
}

impl Ctx<'_> {
    /// Whether ESR's engine-improvements switches `rule` on.
    pub(in crate::monster) fn improves(&self, rule: &str) -> bool {
        let file = self.st.rules.data_profile().settings().plugin("engine-improvements", "");
        file.and_then(|file| file.get(rule)).and_then(|on| on.as_bool()).unwrap_or(false)
    }

    fn esr_bonuses(&self) -> bool {
        self.st.rules.data_profile().is_d2rloader()
    }

    /// Run the skill's effect by function index.
    pub(super) fn dispatch_srvdofunc(&mut self, player: UnitId, skill_id: i32, level: i32, func: i32) -> bool {
        self.in_cast(player, skill_id, Some(level), false, |ctx| ctx.dispatch_bonus_srvdofunc(player, skill_id, level, func))
    }

    fn dispatch_bonus_srvdofunc(&mut self, player: UnitId, skill_id: i32, level: i32, func: i32) -> bool {
        self.set_weapon_share(player, skill_id, level);
        if !self.esr_bonuses() || !matches!(func, 17 | 43 | 173..=175) {
            return self.dispatch_game_srvdofunc(player, skill_id, level, func);
        }
        let pct = self.calc5_bonus(player, skill_id, level);
        self.with_cast_bonus(player, skill_id, pct, |ctx| ctx.dispatch_game_srvdofunc(player, skill_id, level, base_function(func)))
    }

    /// ESR's calc10: the share of the weapon damage in 128ths, in place of `SrcDam`. Bind Demon uses the column
    /// for something else.
    pub(super) fn weapon_share(&mut self, unit: UnitId, skill_id: i32, level: i32, row: &SkillRow) -> Option<i32> {
        const BIND_DEMON: i32 = 158;
        if row.calc[9] < 0 || row.srvdofunc == BIND_DEMON || !self.esr_combat() {
            return None;
        }
        Some(self.skill_calc_value(unit, row.calc[9], skill_id, level).min(255)).filter(|&share| share > 0)
    }

    /// Work the share out for the unit that acts now. [`Ctx::skill_row`] returns it as the skill's `SrcDam`.
    pub(super) fn set_weapon_share(&mut self, unit: UnitId, skill_id: i32, level: i32) {
        self.st.combat.weapon_share = None;
        let row = self.skill_row(skill_id);
        self.st.combat.weapon_share = self.weapon_share(unit, skill_id, level, &row).map(|share| (skill_id, share));
    }

    fn calc5_bonus(&mut self, player: UnitId, skill_id: i32, level: i32) -> i32 {
        let row = self.skill_row(skill_id);
        self.skill_calc_value(player, row.calc[4], skill_id, level)
    }

    /// Every missile `player` creates for `skill_id` during `f` gets the bonus.
    fn with_cast_bonus<R>(&mut self, player: UnitId, skill_id: i32, pct: i32, f: impl FnOnce(&mut Self) -> R) -> R {
        let outer = self.st.combat.creation_bonus.cast.replace((player, skill_id, pct));
        let out = f(self);
        self.st.combat.creation_bonus.cast = outer;
        out
    }

    /// Missiles created during `f` inherit nothing from the missile whose function is running.
    pub(super) fn without_parent_bonus<R>(&mut self, f: impl FnOnce(&mut Self) -> R) -> R {
        let outer = std::mem::replace(&mut self.st.combat.creation_bonus.item_effect, true);
        let out = f(self);
        self.st.combat.creation_bonus.item_effect = outer;
        out
    }

    /// Blade Fury also fires from its start function, so the bonus is taken here and not in the dispatch.
    pub(super) fn blade_fury_missile(&mut self, player: UnitId, skill_id: i32, level: i32, args: &MissileArgs) -> Option<u32> {
        if !self.esr_bonuses() {
            return self.creating_missile(player, args);
        }
        let pct = self.calc5_bonus(player, skill_id, level);
        self.with_cast_bonus(player, skill_id, pct, |ctx| ctx.creating_missile(player, args))
    }

    /// Create the skill's `srvmissile`. `func` is the do function that ran, unless an item effect replaced it.
    pub(super) fn create_srvmissile(&mut self, player: UnitId, skill_id: i32, level: i32, func: i32, replaced: bool, args: &MissileArgs) -> Option<u32> {
        let gives = matches!(func, 8 | 10 | 17 | 43 | 48) || !replaced && matches!(func, 173..=175);
        if !self.esr_bonuses() || !gives {
            return self.creating_missile(player, args);
        }
        let pct = self.calc5_bonus(player, skill_id, level);
        self.with_cast_bonus(player, skill_id, pct, |ctx| ctx.creating_missile(player, args))
    }

    /// The formula of the damage percent for the swing of a start function.
    pub(super) fn swing_bonus_calc(&self, row: &SkillRow) -> i32 {
        let calc5 = self.esr_bonuses() && row.srvdofunc == 173 && matches!(row.srvstfunc, 6 | 39);
        row.calc[if calc5 { 4 } else { 0 }]
    }

    /// The formula of Guided Arrow's bonus.
    pub(super) fn guided_arrow_bonus_calc(&self, row: &SkillRow) -> i32 {
        row.calc[if self.esr_bonuses() { 4 } else { 0 }]
    }

    /// The bonus of a new missile: what to add to its damage percent, and what it hands on.
    ///
    /// A missile whose damage comes from its parent (`SrcMissDmg`) already has the parent's bonus in that damage.
    pub(super) fn new_missile_bonus(&self, owner: UnitId, skill_id: i32, row: &MissileRow) -> (i32, i32) {
        if !self.esr_bonuses() {
            return (0, 0);
        }
        let bonus = self.st.combat.creation_bonus;
        let own = bonus.cast.filter(|&(unit, skill, _)| unit == owner && skill == skill_id).map_or(0, |(_, _, pct)| pct);
        let inherited = self.st.combat.source_missile
            .filter(|_| !bonus.item_effect)
            .and_then(|guid| self.st.combat.flights.get(&guid))
            .filter(|parent| parent.owner == owner && parent.skill == skill_id)
            .map_or(0, |parent| parent.bonus);
        let through_parent = row.damage_skill(skill_id).is_none() && row.src_damage == 0 && row.src_miss_dmg != 0;
        (own + if through_parent { 0 } else { inherited }, own + inherited)
    }

    /// Creation callback 4.
    pub(super) fn add_damage_percent(&mut self, guid: u32, pct: i32) {
        if pct == 0 {
            return;
        }
        if let Some(flight) = self.st.combat.flights.get_mut(&guid) {
            *flight.stats.entry(cstat::DAMAGEPERCENT.into()).or_default() += pct;
            flight.bonus += pct;
        }
    }
}
