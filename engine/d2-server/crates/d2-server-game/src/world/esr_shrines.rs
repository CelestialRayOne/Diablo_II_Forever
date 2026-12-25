//! ESR's shrines (shrine-rework): other effects, shared with everyone near the shrine. The room generator leaves
//! the removed shrines out.

use super::{shrine_state, shrine_stat, *};
use crate::monster::live::Ctx;
use d2_tables::settings::GameSettings;

const HPREGEN: u32 = 74;
const MANARECOVERY: u32 = 26;
const ALL_SKILLS: u32 = 127;
/// The bonus of the Skill Shrine's state in the base game.
const STATE_SKILL_BONUS: i64 = 2;
const EFFECTS: (&str, &str) = ("shrine-rework", "effects");

fn number(settings: &GameSettings, key: &str) -> i64 {
    settings.plugin_int(EFFECTS.0, EFFECTS.1, key).unwrap_or(0)
}

fn numbers(settings: &GameSettings, key: &str) -> Vec<i64> {
    let list = settings.plugin(EFFECTS.0, EFFECTS.1).and_then(|t| t.get(key)?.as_array());
    list.map_or_else(Vec::new, |list| list.iter().filter_map(|v| v.as_integer()).collect())
}

/// A percent of `max` each second, for each of its 25 frames.
fn per_frame(max: i32, percent: i64) -> i32 {
    (i64::from(max) * percent / 2500) as i32
}

/// Give `unit` the shrine's ESR effect. False when the shrine works as in the base game.
pub(crate) fn apply(area: &mut Area, unit: UnitId, owner: (u32, u32), row: ShrineRow) -> bool {
    let settings = area.st.rules.data_profile().settings();
    if settings.plugin(EFFECTS.0, EFFECTS.1).is_none() {
        return false;
    }
    let u = &area.st.units[unit as usize];
    let (state, stats): (u32, Vec<(u32, i32)>) = match shrine_handler(row.code) {
        ShrineHandler::StatBoost { state: shrine_state::ARMOR, .. } if number(settings, "armor_damage_reduction") > 0 => {
            (shrine_state::ARMOR, Vec::new())
        }
        ShrineHandler::StatBoost {
            stat: stat @ (shrine_stat::FIRERESIST | shrine_stat::LIGHTRESIST | shrine_stat::COLDRESIST | shrine_stat::POISONRESIST),
            state,
        } => match number(settings, "resist_max_bonus") {
            0 => return false,
            // The highest possible resistance is the stat after the resistance.
            most => (state, vec![(stat, row.arg0), (stat + 1, most as i32)]),
        },
        ShrineHandler::StatBoost { state: shrine_state::MANA_REGEN, .. } => match number(settings, "mana_recharge_regen_percent") {
            0 => return false,
            percent => {
                let life = per_frame(u.stat(shrine_stat::MAXHP), percent);
                (shrine_state::MANA_REGEN, vec![(HPREGEN, life), (MANARECOVERY, per_frame(u.stat(shrine_stat::MAXMANA), percent))])
            }
        },
        ShrineHandler::CombatBoost { state } => {
            let value = number(settings, "combat_value") as i32;
            let stats: Vec<_> = numbers(settings, "combat_stats").into_iter().map(|stat| (stat as u32, value)).collect();
            if stats.is_empty() {
                return false;
            }
            (state, stats)
        }
        ShrineHandler::SkillBoost { state } => {
            let bonuses = numbers(settings, "skill_bonus");
            let bonus = bonuses.get(usize::from(area.st.rules.difficulty.min(2))).copied().unwrap_or(STATE_SKILL_BONUS);
            (state, vec![(ALL_SKILLS, (bonus - STATE_SKILL_BONUS) as i32)])
        }
        _ => return false,
    };
    area.with_ctx(|ctx| {
        let args = StateArgs {
            unit,
            target: unit,
            skill: skill::ATTACK as u32,
            skill_level: 0,
            duration_frames: row.duration,
            stat: shrine_stat::NONE,
            skill_calc: 0,
            state,
        };
        if let Some(index) = ctx.set_state_with_expiry_owner(args, owner, Expire::Default) {
            for (stat, value) in stats {
                ctx.um(unit).states.lists[index].set_stat(stat, value, 0);
            }
        }
        if state == shrine_state::SKILL && ctx.u(unit).kind == UNIT_PLAYER {
            ctx.update_passives_and_pets(unit);
        }
    });
    true
}

/// Who besides the player that used it a shrine reaches.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Reach {
    Nobody,
    Players,
    Everyone,
}

fn reach(code: u8) -> Reach {
    match shrine_handler(code) {
        // These act on the ground around the shrine.
        ShrineHandler::Portal | ShrineHandler::Storm | ShrineHandler::Warping | ShrineHandler::Exploding | ShrineHandler::Poison => {
            Reach::Nobody
        }
        ShrineHandler::HealthExchange | ShrineHandler::ManaExchange | ShrineHandler::StaminaBoost { .. } | ShrineHandler::Enirhs
        | ShrineHandler::Gem => Reach::Players,
        _ => Reach::Everyone,
    }
}

impl Ctx<'_> {
    /// The other living units near the shrine at `center` that get its effect too, each with the player it belongs to.
    pub(crate) fn shares_shrine(&self, center: [i32; 2], user: UnitId, code: u8) -> Vec<(UnitId, usize)> {
        let settings = self.st.rules.data_profile().settings();
        let Some(yards) = settings.plugin_int("shrine-rework", "sharing", "radius_yards") else { return Vec::new() };
        let reach = reach(code);
        if reach == Reach::Nobody {
            return Vec::new();
        }
        let act = |unit: UnitId| death_tail::act_of_level(self.unit_level_id(unit));
        let here = act(user);
        let near = |unit: &Unit| {
            let [dx, dy] = [unit.pos.0 - center[0], unit.pos.1 - center[1]].map(i64::from);
            // A yard is a subtile and a half.
            unit.id != user && 4 * (dx * dx + dy * dy) <= 9 * yards * yards && unit.stat(stat::HITPOINTS) > 0 && act(unit.id) == here
        };
        let units = &self.st.units;
        let players: Vec<_> = units.iter().filter(|u| u.kind == UNIT_PLAYER).filter_map(|u| Some((u, u.client?))).collect();
        let mut found: Vec<_> = players.iter().filter(|(unit, _)| near(unit)).map(|&(unit, client)| (unit.id, client)).collect();
        if reach == Reach::Everyone {
            for &(owner, client) in &players {
                let lists = self.st.combat.summon.pets.get(&owner.id);
                let guids = lists.into_iter().flatten().flat_map(|list| list.pets.iter());
                for unit in guids.filter_map(|&guid| units.iter().find(|u| u.kind == UNIT_MONSTER && u.guid == guid)) {
                    if near(unit) && !found.iter().any(|&(id, _)| id == unit.id) {
                        found.push((unit.id, client));
                    }
                }
            }
        }
        found
    }

    /// Percents of a hit a unit takes one after the other: the Armor Shrine's, and the damage reduction stat's.
    pub(crate) fn esr_incoming_shares(&self, unit: UnitId) -> [i32; 3] {
        let settings = self.st.rules.data_profile().settings();
        if settings.plugin(EFFECTS.0, EFFECTS.1).is_none() {
            return [100; 3];
        }
        let armor = if self.u(unit).state(shrine_state::ARMOR) { number(settings, "armor_damage_reduction") as i32 } else { 0 };
        let stat = match number(settings, "damage_reduction_stat") {
            id @ 1.. => self.u(unit).stat(id as u32),
            _ => 0,
        };
        [100 - armor.clamp(0, 100), 100 - stat.clamp(0, 100), self.blessed_share(unit)]
    }
}
