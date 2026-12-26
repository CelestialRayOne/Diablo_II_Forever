//! ESR's dynamic etype: a formula in a skill's calc column decides the element of each cast.
//!
//! The element is bound while code runs for that cast, and [`Ctx::skill_row`] and [`Ctx::missile_row`] answer with it.
//! Its missiles keep it, and so do the missiles they create.

use super::skill_cast::append_damage;
use super::*;

/// The element of the cast that runs now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CastElement {
    unit: UnitId,
    pub(super) skill: i32,
    /// 0 when the skill keeps its own.
    element: i32,
}

impl CastElement {
    /// The decided element of `skill`, or 0.
    pub(super) fn of(self, skill: i32) -> i32 {
        if self.skill == skill { self.element } else { 0 }
    }
}

/// Elements physical damage can turn into.
fn takes_physical(element: i32) -> bool {
    matches!(element, 1..=5 | 11 | 12)
}

impl SkillRow {
    fn has_physical(&self) -> bool {
        !self.kick() && (self.min_dam != 0 || self.max_dam != 0 || self.min_lev_dam.iter().chain(&self.max_lev_dam).any(|&v| v != 0))
    }
}

impl Ctx<'_> {
    /// Work the element of a cast out. `level` is the level with the skill's own element, unless an item sets it.
    fn decide_element(&mut self, unit: UnitId, skill: i32, level: Option<i32>) -> CastElement {
        let none = CastElement { unit, skill, element: 0 };
        let settings = self.st.rules.data_profile().settings();
        let Some(column) = settings.plugin_int("dynamic-etype", "dynamic_etype", "calc_column").and_then(|c| usize::try_from(c - 1).ok()) else {
            return none;
        };
        let Some(&formula) = self.combat_rules().and_then(|r| r.skills.get(skill as usize)).and_then(|row| row.calc.get(column)) else {
            return none;
        };
        if formula < 0 {
            return none;
        }
        let bound = self.st.combat.cast_element.take();
        let level = level.unwrap_or_else(|| skill_level(self.st, self.u(unit), skill));
        let element = self.skill_calc_value(unit, formula, skill, level);
        self.st.combat.cast_element = bound;
        CastElement { element: if (1..=12).contains(&element) { element } else { 0 }, ..none }
    }

    /// Run `f` as part of a cast. The element is decided at its `start`, or when nothing decided it before.
    pub(super) fn in_cast<R>(&mut self, unit: UnitId, skill: i32, level: Option<i32>, start: bool, f: impl FnOnce(&mut Self) -> R) -> R {
        if !self.esr_combat() {
            return f(self);
        }
        let same = |e: &CastElement| e.unit == unit && e.skill == skill;
        let casting = self.st.combat.current_skill.get(&unit) == Some(&skill);
        let known = self.st.combat.cast_element.filter(same)
            .or_else(|| self.st.combat.cast_elements.get(&unit).copied().filter(|e| casting && same(e)));
        let element = match known {
            Some(known) if !start => known,
            _ => self.decide_element(unit, skill, level),
        };
        if start {
            self.st.combat.cast_elements.insert(unit, element);
        }
        self.with_element(Some(element), f)
    }

    /// Run `f` with the element a missile was cast with.
    pub(super) fn with_element<R>(&mut self, element: Option<CastElement>, f: impl FnOnce(&mut Self) -> R) -> R {
        let outer = std::mem::replace(&mut self.st.combat.cast_element, element);
        let out = f(self);
        self.st.combat.cast_element = outer;
        out
    }

    /// The bound element for the missiles of a cast. A missile without an element stays without one, unless physical
    /// damage turned into it.
    pub(super) fn apply_missile_element(&self, row: &mut MissileRow) {
        let Some(cast) = self.st.combat.cast_element.filter(|cast| cast.element > 0) else { return };
        let physical = match row.damage_skill(cast.skill) {
            Some(skill) => skill == cast.skill && self.combat_rules().and_then(|r| r.skills.get(skill as usize)).is_some_and(SkillRow::has_physical),
            None => row.min_damage != 0 || row.max_damage != 0 || row.min_lev_dam.iter().chain(&row.max_lev_dam).any(|&v| v != 0),
        };
        let turned = physical && takes_physical(cast.element);
        row.physical_to_element = turned;
        if row.etype > 0 || turned {
            row.etype = cast.element;
        }
    }

    /// The element a skill's physical damage becomes, if its cast decided one.
    fn physical_element(&self, skill: i32) -> Option<i32> {
        let element = self.st.combat.cast_element?.of(skill);
        let kicks = self.combat_rules()?.skills.get(skill as usize)?.kick();
        (takes_physical(element) && !kicks).then_some(element)
    }

    fn with_mastery(&self, unit: UnitId, element: i32, value: i32) -> i32 {
        Arith::new(self.esr_combat()).raise(value, mastery_stat(element, true).map_or(0, |id| self.u(unit).stat(id)))
    }

    /// Move the physical damage of the cast to its element.
    pub(super) fn turn_skill_damage(&self, unit: UnitId, skill: i32, damage: &mut SkillDamage) {
        if let Some(element) = self.physical_element(skill) {
            damage.emin = damage.emin.saturating_add(self.with_mastery(unit, element, std::mem::take(&mut damage.min)));
            damage.emax = damage.emax.saturating_add(self.with_mastery(unit, element, std::mem::take(&mut damage.max)));
        }
    }

    /// Add a rolled physical value to a hit, as the element of the cast if it has one.
    pub(super) fn add_skill_roll(&mut self, unit: UnitId, skill: i32, damage: &mut Damage, value: i32) {
        match self.physical_element(skill) {
            None => damage.phys = damage.phys.wrapping_add(value),
            Some(element) => {
                let value = self.with_mastery(unit, element, value);
                append_damage(damage, &mut self.um(unit).seed, element, value, 0);
            }
        }
    }
}
