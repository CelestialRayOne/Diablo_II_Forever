//! What a mod can do to one unit of the live area (`crate::character::live_world::services`).

use std::collections::BTreeMap;

use serde_json::{Value, json};

use super::combat::MissileArgs;
use super::{Area, Ctx, UNIT_MONSTER, UNIT_PLAYER, Unit, UnitId, combat, stat};
use crate::monster::{
    damage::Damage,
    hit::StateArgs,
    states::Expire,
};
use crate::stat_key::StatKey;

/// One operation on a unit.
#[derive(Debug)]
pub(crate) enum UnitOp {
    /// Gives a state for `frames` (0: until it is ended), with one stat when `stat` is 0 or more.
    State { state: u32, frames: i32, stat: i32, value: i32 },
    EndState(u32),
    /// Uses a skill at the target, or at itself, without mana or delay.
    Cast { skill: i32, level: i32 },
    /// Launches a missile at a point.
    Missile { missile: usize, skill: i32, level: i32, aim: (i32, i32) },
    /// Hits the target; its resistances count.
    Damage { kind: String, amount: i32 },
    Heal(i32),
    Kill,
    /// The learned skills with their own and their total levels.
    Skills,
}

/// What a mod is told of a unit.
pub(crate) fn unit_facts(unit: &Unit) -> Value {
    let points = |id| unit.stat(id) >> 8;
    json!({
        "unit": [unit.kind, unit.guid], "class": unit.class_id, "mode": unit.mode, "x": unit.pos.0, "y": unit.pos.1,
        "level": unit.stat(stat::LEVEL), "life": points(stat::HITPOINTS), "max_life": points(stat::MAXHP),
        "mana": points(combat::cstat::MANA), "max_mana": points(combat::cstat::MAXMANA),
        "states": unit.states.active_mask().iter().collect::<Vec<_>>(),
    })
}

impl Unit {
    /// The total of every stat the unit has, by key.
    pub(crate) fn stat_totals(&self) -> BTreeMap<StatKey, i32> {
        let lists = self.states.lists.iter().flat_map(|list| &list.stats).map(|&(key, _)| key);
        let keys = [&self.stats, &self.combat, &self.item_stats].into_iter().flat_map(|stats| stats.keys().copied()).chain(lists);
        keys.map(|key| (key, self.stat(key))).filter(|&(_, value)| value != 0).collect()
    }
}

impl Area {
    pub(crate) fn unit_of(&self, (kind, guid): (u32, u32)) -> Option<&Unit> {
        self.st.units.iter().find(|unit| unit.kind == kind && unit.guid == guid && unit.room.is_some())
    }

    pub(crate) fn unit_place(&self, who: (u32, u32)) -> Option<(i32, i32)> {
        self.unit_of(who).map(|unit| unit.pos)
    }
}

impl Ctx<'_> {
    fn mod_unit(&self, (kind, guid): (u32, u32)) -> Result<UnitId, String> {
        let found = match kind {
            UNIT_MONSTER => self.find_monster(guid),
            UNIT_PLAYER => self.st.units.iter().find(|unit| unit.kind == kind && unit.guid == guid).map(|unit| unit.id),
            _ => None,
        };
        found.filter(|&unit| self.u(unit).room.is_some()).ok_or_else(|| format!("no unit [{kind}, {guid}]"))
    }

    pub(crate) fn mod_unit_op(&mut self, who: (u32, u32), target: Option<(u32, u32)>, op: UnitOp) -> Result<Value, String> {
        let unit = self.mod_unit(who)?;
        let target = target.map(|target| self.mod_unit(target)).transpose()?;
        match op {
            UnitOp::State { state, frames, stat, value } => {
                // The unit named is the one that gets the state; `target` is who gave it.
                let args = StateArgs {
                    unit: target.unwrap_or(unit),
                    target: unit,
                    skill: 0,
                    skill_level: 0,
                    duration_frames: frames.max(0),
                    stat: u32::try_from(stat).unwrap_or(u32::MAX),
                    skill_calc: value,
                    state,
                };
                let owner = (self.u(args.unit).kind, self.u(args.unit).guid);
                self.set_state_with_expiry_owner(args, owner, Expire::Default)
                    .map(|_| Value::Null)
                    .ok_or_else(|| format!("state {state} does not take"))
            }
            UnitOp::EndState(state) => {
                let mut ended = false;
                while let Some(index) = self.u(unit).states.by_state(state) {
                    self.remove_stat_list(unit, index);
                    ended = true;
                }
                if self.u(unit).state(state) {
                    self.set_state(unit, state, false);
                    ended = true;
                }
                Ok(Value::from(ended))
            }
            UnitOp::Cast { skill, level } => Ok(Value::from(self.cast_on_target_unit(unit, skill, level.max(1), target.unwrap_or(unit), 0))),
            UnitOp::Missile { missile, skill, level, aim } => {
                let args = MissileArgs {
                    id: missile, skill, level: level.max(1), origin: None, aim, activate: None, flag2: false,
                    quantity: 0, velocity: None, frames: None, sub_loop: None,
                };
                self.creating_missile(unit, &args).map(Value::from).ok_or_else(|| format!("missile {missile} was not launched"))
            }
            UnitOp::Damage { kind, amount } => {
                let target = target.ok_or("target is missing")?;
                let mut damage = Damage { result_flags: 0x4021, ..Damage::default() };
                let part = match kind.as_str() {
                    "physical" => &mut damage.phys,
                    "fire" => &mut damage.fire,
                    "lightning" => &mut damage.ltng,
                    "cold" => &mut damage.cold,
                    "magic" => &mut damage.mag,
                    _ => return Err(format!("no damage type {kind:?}")),
                };
                *part = amount.clamp(0, i32::MAX >> 8) << 8;
                let before = self.u(target).stat(stat::HITPOINTS);
                self.apply_damage_to_unit(unit, target, &mut damage, true);
                self.get_hit_calculation(unit, target, &mut damage);
                Ok(Value::from((before - self.u(target).stat(stat::HITPOINTS)) >> 8))
            }
            UnitOp::Heal(amount) => Ok(Value::from(self.apply_healing(unit, amount.clamp(0, i32::MAX >> 8) << 8) >> 8)),
            UnitOp::Kill => {
                if self.u(unit).kind != UNIT_MONSTER {
                    return Err("only monsters can be killed".into());
                }
                self.um(unit).set(stat::HITPOINTS, 0);
                self.kill_monster_by(unit, target, true);
                Ok(Value::Null)
            }
            UnitOp::Skills => {
                let learned: Vec<i32> = self.st.combat.skill_levels.get(&unit).into_iter().flat_map(|skills| skills.keys().copied()).collect();
                let row = |skill| {
                    let own = self.st.combat.skill_levels[&unit][&skill];
                    json!([skill, own, combat::skill_level(self.st, self.u(unit), skill)])
                };
                Ok(learned.into_iter().map(row).collect())
            }
        }
    }
}
