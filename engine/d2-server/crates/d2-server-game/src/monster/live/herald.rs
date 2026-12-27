//! Game-wide Herald progression. A warning reserves a location independently
//! of the corpse, which can disappear before placement.

use super::*;
use crate::terror_zone::{HeraldMinions, HeraldTier};
use combat::{summon::{montype, uflag}, umod::UmodInit};

const DELAY: u32 = 5 * 25;
const MAX_TIER: usize = 5;
/// The modifiers every unique monster starts with.
const BASE_UMODS: [u8; 4] = [1, 2, 3, 4];

#[derive(Default)]
struct Progress {
    registered: u32,
    kills: u32,
}

#[derive(Clone, Copy)]
struct Pending {
    start: u32,
    room: u32,
    level: u32,
    pos: (i32, i32),
    class: i32,
    killer: UnitId,
}

#[derive(Default)]
pub(super) struct Encounters {
    levels: BTreeMap<u32, Progress>,
    pending: Option<Pending>,
    last_tier: usize,
}

impl Encounters {
    pub(super) fn rotate(&mut self) {
        self.pending = None;
        for progress in self.levels.values_mut() {
            progress.kills = 0;
        }
    }

    fn next_tier(&self) -> usize {
        (self.last_tier + 1).min(MAX_TIER)
    }
}

impl State {
    /// Count fresh handoffs once, even before a rotation. Live summons and
    /// reloaded records never increase this fallback population.
    pub(super) fn register_herald_population(&mut self, unit: UnitId, spawn: &SpawnSpec) {
        let rules = self.class_rules(unit);
        let class = &rules.class;
        if !rules.expansion || rules.difficulty != 2 || class.align != 0
            || !class.flag(flag::KILLABLE) || class.flag(flag::NEVER_COUNT)
        {
            return;
        }
        let level = spawn.creation_level.map(|origin| origin.id).or_else(|| room_level(self, spawn.room));
        if let Some(level) = level.filter(|&level| level > 0) {
            let progress = self.heralds.levels.entry(level as u32).or_default();
            progress.registered = progress.registered.saturating_add(1);
        }
    }

    fn completion(&self, level: u32) -> f64 {
        let Some(progress) = self.heralds.levels.get(&level) else { return 0.0 };
        // Estimate total population by extrapolating the current density over
        // rooms not yet checked. Partial hosts may only know registered spawns.
        let region = self.quests.as_ref().and_then(|q| q.regions.get(&(level as i32)));
        let mut population = f64::from(progress.registered.max(1));
        if let Some(region) = region.filter(|r| r.spawn > 0) {
            population = f64::from(region.spawn);
            if region.rooms_count > 0 && region.level_rooms > region.rooms_count {
                population *= f64::from(region.level_rooms) / f64::from(region.rooms_count);
            }
        }
        (f64::from(progress.kills) / population).min(1.0)
    }

    fn group_completion(&self, zone: &ActiveZone, group: &str) -> f64 {
        let mut total = 0.0;
        let mut complete = 0.0;
        for level in zone.herald_levels.iter().filter(|l| l.zone_data_id == group) {
            total += level.zone_completion_weight;
            complete += level.zone_completion_weight * self.completion(level.level_id);
        }
        (complete / total * 100.0).clamp(0.0, 100.0)
    }

    fn may_be_herald(&self, class: &MonClass) -> bool {
        class.align == 0 && !class.cannot_desecrate && !class.cannot_herald
            && class.flag(flag::KILLABLE) && !class.flag(flag::NEVER_COUNT)
            && !class.flag(flag::NPC) && !class.flag(flag::BOSS) && !class.flag(flag::PRIME_EVIL)
            && !ai_view::monster_interacts(self, class.id)
    }

    fn herald_kind(&self, id: i32) -> bool {
        let row = &pick_rules(&self.rules, &self.classes, id).class;
        row.id == id && self.may_be_herald(row)
    }

    fn herald_class(&self, victim: UnitId, level: i32) -> Option<i32> {
        let class = &self.class_rules(victim).class;
        let special = self.combat.summon.mon_type.get(&victim).copied().unwrap_or(0) & montype::SUPERUNIQUE != 0
            || self.combat.monskill.boss_no.contains_key(&victim);
        if !special && self.may_be_herald(class) {
            return Some(class.id);
        }
        // A quest actor can contribute a kill. Substitute an ordinary loaded
        // class from this level's random roster without copying any quest data.
        self.level_regions.get(&level)?.fields.iter().find_map(|field| {
            let id = i32::from(field.class_id);
            (field.rarity > 0 && id != class.id && self.herald_kind(id)).then_some(id)
        })
    }
}

/// A group that always comes goes first, up to its number. The others follow by chance.
fn pick_group(seed: &mut Seed, groups: &[HeraldMinions], state: &[(i32, usize)]) -> Option<usize> {
    let open = |&index: &usize| groups[index].max <= 0 || state[index].0 < groups[index].max;
    let open: Vec<usize> = (0..groups.len()).filter(open).collect();
    if let Some(&index) = open.iter().find(|&&index| groups[index].always_include) {
        return Some(index);
    }
    let total: i32 = open.iter().map(|&index| groups[index].chance).sum();
    if total <= 0 {
        return None;
    }
    let mut roll = seed.draw_below(total) as i32;
    open.into_iter().find(|&index| {
        roll -= groups[index].chance;
        roll < 0
    })
}

impl Ctx<'_> {
    pub(super) fn herald_kill(&mut self, victim: UnitId, attacker: UnitId) {
        let Some((zone, _)) = &self.st.terror_zone else { return };
        let rules = self.st.class_rules(victim);
        let unit = self.u(victim);
        if !rules.runs_d2r_added_content() || !rules.expansion || rules.difficulty != 2
            || unit.kind != UNIT_MONSTER || unit.summoner || unit.terror.is_some_and(|t| t.herald.is_some())
            || self.st.combat.summon.summoned.contains(&victim) || self.st.combat.summon.has_flag(victim, uflag::NOXP)
            || quest_hooks::alignment(self.st, victim) != 0
        {
            return;
        }
        let Some(killer) = self.kill_experience_owner(attacker, victim) else { return };
        let Some(room) = unit.room else { return };
        let Some(live) = self.st.ai.rooms.get(&room).filter(|r| r.populated && !r.town && r.level > 0) else { return };
        let level = live.level as u32;
        let Some(group) = zone.herald_level(level).filter(|_| !zone.herald_tiers_at(level).is_empty()) else { return };
        let pos = unit.pos;
        let progress = self.st.heralds.levels.entry(level).or_default();
        progress.kills = progress.kills.saturating_add(1);
        if self.st.heralds.pending.is_some() {
            return;
        }
        let completion = self.st.group_completion(zone, &group.zone_data_id);
        let Some(chance) = zone.herald_chance_at(level, self.st.heralds.next_tier(), completion) else { return };
        if chance <= 0.0 || f64::from(self.st.combat.game_seed.draw()) >= chance * 4_294_967_296.0 {
            return;
        }
        let Some(class) = self.st.herald_class(victim, live.level) else { return };
        self.st.heralds.pending = Some(Pending { start: self.now(), room, level, pos, class, killer });
    }

    fn spawn_herald(&mut self, pending: Pending, tier: usize) -> Option<UnitId> {
        let Pending { room, pos, class, killer, level, .. } = pending;
        let (zone, _) = self.st.terror_zone.clone()?;
        let bonus = zone.herald_tiers_at(level).get(tier - 1)?;
        // Flag 8 keeps a bonus encounter out of quest spawn and kill counts.
        let id = self.spawn_monster_at_room_pos(killer, room, pos, class, mode::NEUTRAL, -1, 8)
            .or_else(|| self.spawn_monster_at_room_pos(killer, room, pos, class, mode::NEUTRAL, 3, 8))?;
        if self.u(id).terror.is_none() || self.st.class_rules(id).class.cannot_herald {
            self.free_server_unit(id);
            return None;
        }
        self.set_monster_data_flags(id, 1 | montype::UNIQUE, true);
        self.assign_minion_owner(id, Some(id), true, false);
        // The rank also decides the auras, so it comes before the modifiers.
        let rank = Herald { tier: tier as i32, follower: false, damage_percent: 0, boost: 0, treasure_level: 0, live_name: None };
        self.um(id).terror.as_mut()?.herald = Some(rank);
        let mut modifiers = [0; 9];
        let mut followers = Vec::new();
        if let Some(tables) = self.st.population_tables.clone() {
            let boosts: Vec<_> = zone.umod_boosts_at(level).iter().chain(&bonus.umod_boosts).copied().collect();
            let (difficulty, expansion) = (self.st.rules.difficulty, self.st.rules.expansion);
            let count = (bonus.min_unique_mods, bonus.max_unique_mods);
            tables.roll_unique_umods(&mut self.um(id).seed, class, difficulty, expansion, &mut modifiers, count, &boosts);
            followers = self.spawn_herald_followers(id, &tables, bonus, &modifiers);
        }
        let modifiers: Vec<u8> = modifiers.into_iter().take_while(|&umod| umod != 0).collect();
        for umod in BASE_UMODS.into_iter().chain(modifiers.iter().copied()) {
            self.umod_init(id, UmodInit { umod, apply: true, ..Default::default() }, false);
            self.dispatch_init_to_minions(id, umod);
        }
        // The assignment carries the name only next to a modifier.
        let modifiers = if modifiers.is_empty() { BASE_UMODS.to_vec() } else { modifiers };
        self.st.combat.summon.umods.insert(id, modifiers);
        self.herald_bonus(id, tier as u32, false, bonus.health_percent, bonus.damage_percent, bonus.treasure_level);
        for follower in followers {
            let (health, damage) = (bonus.minion_health_percent, bonus.minion_damage_percent);
            self.herald_bonus(follower, tier as u32, true, health, damage, bonus.minion_treasure_level);
        }
        let name = self.st.combat.monskill.name_seed.get(&id).copied().unwrap_or_default();
        self.um(id).terror.as_mut()?.herald.as_mut()?.live_name = Some(name);
        Some(id)
    }

    /// The followers of a Herald, which share some of its modifiers.
    fn spawn_herald_followers(&mut self, herald: UnitId, tables: &PopulationTables, tier: &HeraldTier, umods: &[u8]) -> Vec<UnitId> {
        let class = self.u(herald).class_id;
        let Some(room) = self.u(herald).room else { return Vec::new() };
        let own = tables.minions(class);
        let shared = tables.shared_umods(umods);
        // How many of each group came, and which of the Herald's minion classes is next.
        let mut state = vec![(0, 0); tier.minions.len()];
        let mut left = match tier.minion_behavior {
            1 => 1,
            _ => self.draw_between(herald, tier.min_minions, tier.max_minions),
        };
        let mut followers = Vec::new();
        while left > 0 {
            let Some(index) = pick_group(&mut self.um(herald).seed, &tier.minions, &state) else { break };
            let group = tier.minions[index];
            let count = match tier.minion_behavior {
                1 => self.draw_between(herald, group.min, group.max),
                // An empty group still takes a place.
                2 => self.draw_between(herald, group.min, group.max).min(left),
                _ => 1,
            };
            left -= if tier.minion_behavior == 2 { count.max(1) } else { 1 };
            for _ in 0..count {
                let next = &mut state[index].1;
                let class = match group.minion_type {
                    0 => group.monster_id.unwrap_or(-1),
                    1 if !own.is_empty() => {
                        let class = own[*next];
                        *next = (*next + 1) % own.len();
                        class
                    }
                    _ => class,
                };
                let pos = self.u(herald).pos;
                let Some(unit) = self.spawn_monster_at_room_pos(herald, room, pos, class, mode::NEUTRAL, 3, 8 | ELITE) else { continue };
                self.st.combat.summon.umods.insert(unit, shared.clone());
                self.assign_minion_owner(unit, Some(herald), false, false);
                self.add_minion_to_list(herald, Some(unit));
                self.set_monster_data_flags(unit, montype::MINION, true);
                state[index].0 += 1;
                followers.push(unit);
            }
        }
        followers
    }

    fn draw_between(&mut self, unit: UnitId, min: i32, max: i32) -> i32 {
        min + self.um(unit).seed.draw_below(max - min + 1) as i32
    }

    /// Give a returning Herald its modifiers again. Its name keeps the auras the same.
    pub(super) fn init_herald_umods(&mut self, id: UnitId, modifiers: &[u8], name_seed: u16) {
        let base = if modifiers.starts_with(&BASE_UMODS) { &[][..] } else { &BASE_UMODS };
        for &umod in base.iter().chain(modifiers) {
            self.umod_init(id, UmodInit { umod, apply: true, name_seed, boss_no: -1, aura_last_monster: None }, true);
        }
    }
}

impl Area {
    /// Whether the active zone sends Heralds to this level.
    pub(crate) fn heralds_come_to(&self, level: i32) -> bool {
        self.st.terror_zone.as_ref().is_some_and(|(zone, _)| !zone.herald_tiers_at(level as u32).is_empty())
    }

    /// Where the next Herald stands, for a test command.
    pub(crate) fn herald_report(&self, player: UnitId) -> Result<String, String> {
        let level = self.st.units[player as usize].room.and_then(|room| room_level(&self.st, room)).ok_or("the player is in no level")?;
        let none = "no Herald comes to this level";
        let (zone, _) = self.st.terror_zone.as_ref().ok_or(none)?;
        let group = zone.herald_level(level as u32).filter(|_| self.heralds_come_to(level)).ok_or(none)?;
        let tier = self.st.heralds.next_tier();
        let done = self.st.group_completion(zone, &group.zone_data_id);
        let chance = zone.herald_chance_at(level as u32, tier, done).unwrap_or(0.0) * 100.0;
        Ok(format!("The next Herald has tier {tier} of {MAX_TIER}. {done:.1}% of the zone is cleared, so a kill calls it with {chance:.3}%."))
    }

    /// Puts a Herald beside the player. The count of the tiers stays as it is.
    pub(crate) fn herald_trial(&mut self, player: UnitId, tier: usize) -> Result<(), String> {
        let unit = &self.st.units[player as usize];
        let (pos, room) = (unit.pos, unit.room.ok_or("the player is in no room")?);
        // A kill calls none to a room at an entrance, but the player asked for one here.
        let live = self.st.ai.rooms.get(&room).filter(|r| !r.town && r.level > 0).ok_or("no Herald comes to a town")?;
        let level = live.level;
        let tiers = self.st.terror_zone.as_ref().map_or(0, |(zone, _)| zone.herald_tiers_at(level as u32).len());
        if !(1..=tiers).contains(&tier) {
            return Err(format!("the tiers here are 1 to {tiers}"));
        }
        let fields = self.st.level_regions.get(&level).ok_or("the level has no monsters")?.fields.clone();
        let class = fields.iter().map(|field| i32::from(field.class_id)).find(|&id| {
            self.with_ctx(|ctx| ctx.ensure_class(id)) && self.st.herald_kind(id)
        });
        let class = class.ok_or("no monster of this level can be a Herald")?;
        let pending = Pending { start: 0, room, level: level as u32, pos, class, killer: player };
        let previous = self.st.map.active_act.replace(self.st.map.room_act(room as usize));
        let made = self.with_ctx(|ctx| ctx.spawn_herald(pending, tier));
        self.st.map.active_act = previous;
        made.map(|_| ()).ok_or_else(|| "it found no place here".to_owned())
    }

    pub(super) fn deliver_herald(&mut self) {
        let Some(pending) = self.st.heralds.pending else { return };
        if self.st.frame.wrapping_sub(pending.start) < DELAY {
            return;
        }
        self.st.heralds.pending = None;
        let room = pending.room;
        if !self.st.occupied_rooms.contains(&room)
            || !self.st.ai.rooms.get(&room).is_some_and(|r| r.populated && !r.town && r.level == pending.level as i32)
            || !self.st.map.rooms.get(room as usize).is_some_and(|grid| grid.contains(pending.pos.0, pending.pos.1))
        {
            return;
        }
        let tier = self.st.heralds.next_tier();
        let previous = self.st.map.active_act;
        self.st.map.active_act = Some(self.st.map.room_act(room as usize));
        let created = self.with_ctx(|ctx| ctx.spawn_herald(pending, tier));
        self.st.map.active_act = previous;
        if created.is_none() {
            return;
        }
        self.st.heralds.last_tier = tier;
        let Some((zone, _)) = &self.st.terror_zone else { return };
        let Some(group) = zone.herald_level(pending.level) else { return };
        for level in zone.herald_levels.iter().filter(|l| l.zone_data_id == group.zone_data_id) {
            if let Some(progress) = self.st.heralds.levels.get_mut(&level.level_id) {
                progress.kills = 0;
            }
        }
    }
}

#[cfg(test)]
mod tests;
