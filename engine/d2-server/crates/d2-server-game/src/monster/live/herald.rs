//! Heralds (missile hit function 49). The way through a zone's levels gives every kill a growing chance that a
//! Herald of the victim's kind comes: a spawner missile stands where the victim fell, and at its end the Herald steps
//! out. One that finds no way in waits for a player to change rooms in its level.

use super::*;
use crate::terror_zone::{HeraldMinions, HeraldTier};
use combat::{summon::{montype, uflag}, umod::UmodInit};

const MAX_TIER: usize = 5;
/// The missiles.txt server hit function of the Herald's spawner.
const HIT_SPAWN_HERALD: i32 = 49;
/// The modifiers every unique monster starts with.
const BASE_UMODS: [u8; 4] = [1, 2, 3, 4];
const CHAOS_SANCTUARY: u32 = 0x6C;

/// A Herald on its way, in the class and tier of the kill that called it.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Coming {
    level: u32,
    class: i32,
    tier: usize,
    /// Its spawner; `None` while it waits.
    missile: Option<u32>,
}

#[derive(Default)]
pub(super) struct Encounters {
    coming: Vec<Coming>,
    last_tier: usize,
    /// A group's completion when its last Herald was called.
    before: BTreeMap<String, f64>,
    /// The room every player was in at the last step.
    rooms: BTreeMap<UnitId, u32>,
    /// Levels of the Heralds called since the last frame.
    called: Vec<u32>,
}

impl Encounters {
    /// Another zone starts its groups anew.
    pub(super) fn rotate(&mut self) {
        self.before.clear();
    }

    fn next_tier(&self) -> usize {
        (self.last_tier + 1).min(MAX_TIER)
    }
}

impl State {
    /// How far the players are through a level: its rooms reached times its monsters killed.
    fn completion(&self, level: u32) -> f64 {
        let region = self.quests.as_ref().and_then(|q| q.regions.get(&(level as i32)));
        let part = |done: f64, all: f64| if all > 0.0 { done / all } else { 1.0 };
        region.filter(|r| r.rooms_count > 0).map_or(0.0, |r| {
            part(f64::from(r.rooms_count.min(r.level_rooms)), f64::from(r.level_rooms)) * part(f64::from(r.kill), f64::from(r.spawn))
        })
    }

    fn group_completion(&self, zone: &ActiveZone, group: &str) -> f64 {
        let mut total = 0.0;
        let mut complete = 0.0;
        for level in zone.herald_levels.iter().filter(|l| l.zone_data_id == group) {
            total += level.zone_completion_weight;
            complete += level.zone_completion_weight * self.completion(level.level_id);
        }
        (complete / total * 100.0).max(0.0)
    }

    /// A group's completion, and how much of it came since its last Herald was called.
    fn herald_progress(&self, zone: &ActiveZone, group: &str) -> (f64, f64) {
        let completion = self.group_completion(zone, group);
        (completion, (completion - self.heralds.before.get(group).copied().unwrap_or(0.0)).max(0.0))
    }

    /// The last seal kills the whole Chaos Sanctuary at once. Its Heralds then come to the newest player there.
    fn player_after_the_seals(&self, level: u32) -> Option<(i32, i32)> {
        if level != CHAOS_SANCTUARY || !self.quests.as_ref().is_some_and(|q| crate::quest::a4q2::all_seals_activated(q)) {
            return None;
        }
        let here = |u: &&Unit| u.room.and_then(|room| self.ai.rooms.get(&room)).is_some_and(|r| r.level as u32 == level);
        self.units.iter().rev().filter(|u| u.kind == UNIT_PLAYER && u.client.is_some()).find(here).map(|u| u.pos)
    }

    fn herald_spawner(&self) -> Option<usize> {
        self.combat.rules.as_ref()?.missiles.iter().position(|row| row.srv_hit_func == HIT_SPAWN_HERALD)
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
    pub(super) fn herald_kill(&mut self, victim: UnitId) {
        let Some((zone, _)) = &self.st.terror_zone else { return };
        let zone = zone.clone();
        let rules = self.st.class_rules(victim);
        let unit = self.u(victim);
        if !rules.runs_d2r_added_content() || !rules.expansion || rules.class.cannot_herald
            || unit.kind != UNIT_MONSTER || unit.summoner || unit.terror.is_none_or(|t| t.herald.is_some())
            || self.st.combat.summon.has_flag(victim, uflag::NOXP) || self.st.combat.summon.has_flag(victim, uflag::NOTC)
            || quest_hooks::alignment(self.st, victim) != 0
        {
            return;
        }
        let (class, pos) = (unit.class_id, unit.pos);
        let Some(room) = unit.room else { return };
        let Some(level) = self.st.ai.rooms.get(&room).filter(|r| !r.town && r.level > 0).map(|r| r.level as u32) else { return };
        let Some(group) = zone.herald_level(level).map(|l| l.zone_data_id.clone()) else { return };
        let tier = self.st.heralds.next_tier().min(zone.herald_tiers_at(level).len());
        let (completion, since) = self.st.herald_progress(&zone, &group);
        let Some(chance) = zone.herald_chance_at(level, tier, since) else { return };
        if chance <= 0.0 || f64::from(self.um(victim).seed.draw()) > chance * 4_294_967_296.0 {
            return;
        }
        let at = self.st.player_after_the_seals(level).unwrap_or(pos);
        let missile = self.create_herald_spawner(victim, at, tier);
        let heralds = &mut self.st.heralds;
        heralds.coming.push(Coming { level, class, tier, missile });
        heralds.called.push(level);
        heralds.last_tier = tier;
        heralds.before.insert(group, completion);
    }

    fn create_herald_spawner(&mut self, owner: UnitId, at: (i32, i32), tier: usize) -> Option<u32> {
        let id = self.st.herald_spawner()?;
        // Its level tells the clients the tier.
        let guid = self.creating_missile(owner, &combat::skill_sor::missile_args(id as i32, 0, tier as i32, Some(at), at))?;
        // Only those in sight now are told, as in the original: its row has no ClientSend for newcomers.
        self.show_bolt(guid, at);
        Some(guid)
    }

    /// Hit 49, the end of the spawner `guid`.
    pub(super) fn herald_arrives(&mut self, guid: u32) {
        let Some(index) = self.st.heralds.coming.iter().position(|c| c.missile == Some(guid)) else { return };
        let Some((owner, room, pos)) = self.st.combat.flights.get(&guid).map(|f| (f.owner, f.room, combat::cell(f.fixed))) else { return };
        let coming = self.st.heralds.coming[index];
        let previous = self.st.map.active_act;
        if let Some(room) = room {
            self.st.map.active_act = Some(self.st.map.room_act(room));
        }
        let created = room.and_then(|room| self.spawn_herald(owner, room as u32, pos, coming));
        self.st.map.active_act = previous;
        if created.is_some() {
            self.st.heralds.coming.remove(index);
        } else {
            self.st.heralds.coming[index].missile = None;
        }
    }

    /// A Herald that waits comes to a player who changes rooms in its level.
    fn bring_waiting_heralds(&mut self) {
        let players: Vec<(UnitId, u32, (i32, i32))> = self.st.units.iter().enumerate()
            .filter(|(_, u)| u.kind == UNIT_PLAYER && u.client.is_some())
            .filter_map(|(id, u)| Some((id as UnitId, u.room?, u.pos)))
            .collect();
        for (id, room, pos) in players {
            let Some(from) = self.st.heralds.rooms.insert(id, room).filter(|&from| from != room) else { continue };
            let level = |room| self.st.ai.rooms.get(&room).map(|r| r.level as u32);
            let Some(level) = level(room).filter(|&l| level(from) == Some(l)) else { continue };
            let flights = &self.st.combat.flights;
            let waits = |c: &Coming| c.level == level && c.missile.is_none_or(|guid| !flights.contains_key(&guid));
            let Some(index) = self.st.heralds.coming.iter().position(waits) else { continue };
            let tier = self.st.heralds.coming[index].tier;
            self.st.heralds.coming[index].missile = self.create_herald_spawner(id, pos, tier);
        }
    }

    fn spawn_herald(&mut self, owner: UnitId, room: u32, pos: (i32, i32), coming: Coming) -> Option<UnitId> {
        let Coming { class, tier, level, .. } = coming;
        let (zone, _) = self.st.terror_zone.clone()?;
        let bonus = zone.herald_tiers_at(level).get(tier - 1)?;
        // Flag 8 keeps a bonus encounter out of quest spawn and kill counts.
        let id = self.spawn_monster_at_room_pos(owner, room, pos, class, mode::NEUTRAL, -1, 8)
            .or_else(|| self.spawn_monster_at_room_pos(owner, room, pos, class, mode::NEUTRAL, 3, 8))?;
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
        let tiers = zone.herald_tiers_at(level as u32).len();
        let tier = self.st.heralds.next_tier().min(tiers);
        let since = self.st.herald_progress(zone, &group.zone_data_id).1;
        let chance = zone.herald_chance_at(level as u32, tier, since).unwrap_or(0.0) * 100.0;
        Ok(format!("The next Herald has tier {tier} of {tiers}. {since:.1}% of the zone is cleared since the last one, so a kill calls it with {chance:.3}%."))
    }

    /// Puts a Herald beside the player at once. The tier and the chance of the next one stay as they are.
    pub(crate) fn herald_trial(&mut self, player: UnitId, tier: usize) -> Result<(), String> {
        let unit = &self.st.units[player as usize];
        let (pos, room) = (unit.pos, unit.room.ok_or("the player is in no room")?);
        let level = self.st.ai.rooms.get(&room).filter(|r| !r.town && r.level > 0).ok_or("no Herald comes to a town")?.level;
        let tiers = self.st.terror_zone.as_ref().map_or(0, |(zone, _)| zone.herald_tiers_at(level as u32).len());
        if !(1..=tiers).contains(&tier) {
            return Err(format!("the tiers here are 1 to {tiers}"));
        }
        let fields = self.st.level_regions.get(&level).ok_or("the level has no monsters")?.fields.clone();
        let previous = self.st.map.active_act.replace(self.st.map.room_act(room as usize));
        // The first monster of the level that can be one.
        let made = fields.iter().map(|field| i32::from(field.class_id)).any(|class| self.with_ctx(|ctx| {
            ctx.ensure_class(class) && ctx.spawn_herald(player, room, pos, Coming { level: level as u32, class, tier, missile: None }).is_some()
        }));
        self.st.map.active_act = previous;
        made.then_some(()).ok_or_else(|| "no monster of this level can be a Herald here".to_owned())
    }

    pub(super) fn step_heralds(&mut self) {
        if self.st.heralds.coming.is_empty() && self.st.terror_zone.is_none() {
            return;
        }
        self.with_ctx(|ctx| ctx.bring_waiting_heralds());
    }

    /// The levels of the Heralds called since the last time, for the game's message.
    pub fn take_called_heralds(&mut self) -> Vec<u32> {
        std::mem::take(&mut self.st.heralds.called)
    }
}

#[cfg(test)]
mod tests;
