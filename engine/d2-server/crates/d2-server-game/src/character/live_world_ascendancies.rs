//! ESR's ascendancies on the server. `/ascend <number>` chooses one and `/ascend 0` gives it up. The client's
//! window sends them.

use super::*;
use crate::monster::ai::UnitId;
use d2_tables::ascendancies::{Ascendancies, Own};

/// What the server remembers of one player in this game.
#[derive(Default)]
pub(super) struct Ascended {
    guid: u32,
    /// What the bonuses on the character were made from.
    applied: Option<Own>,
    dead: bool,
    /// The frame each boss of a [`Trigger`](d2_tables::ascendancies::Trigger) with a time limit died in.
    deaths: Vec<Vec<Option<i32>>>,
}

impl LiveWorld {
    pub(super) fn ascendancies(&mut self) -> Option<std::sync::Arc<Ascendancies>> {
        let rules = &self.area.st.rules;
        let all = self.ascendancies.get_or_init(|| Ascendancies::read(rules.data_profile().settings()).map(std::sync::Arc::new)).clone();
        if self.area.st.combat.ascendancies.is_none() {
            self.area.st.combat.ascendancies.clone_from(&all);
        }
        all
    }

    fn ascendancy_of(&self, all: &Ascendancies, unit: UnitId) -> Own {
        all.own(&|stat| self.own_stat(unit, stat))
    }

    fn write_ascendancy(&mut self, all: &Ascendancies, index: usize, unit: UnitId, before: Own, now: Own) {
        let stats = [(all.chosen, before.chosen, now.chosen), (all.progress, before.progress, now.progress),
            (all.soulstones, before.soulstones, now.soulstones), (all.orb, before.orb, now.orb)];
        let changed: Vec<_> = stats.into_iter().filter(|(_, old, new)| old != new).map(|(stat, _, new)| (stat, new)).collect();
        if !changed.is_empty() {
            self.write_own_stats(index, unit, &changed);
        }
    }

    /// Whether the text was an ascendancy command. One against the rules does nothing.
    pub(super) fn ascendancy_command(&mut self, index: usize, choice: &str) -> bool {
        let Some(all) = self.ascendancies() else { return false };
        let Ok(choice) = choice.trim().parse::<usize>() else { return false };
        let Some(unit) = self.player_unit_id(index) else { return true };
        let own = self.ascendancy_of(&all, unit);
        let now = match choice.checked_sub(1) {
            Some(at) => all.ascend(own, at),
            None => all.renounce(own),
        };
        if let Some(now) = now {
            self.write_ascendancy(&all, index, unit, own, now);
        }
        true
    }

    /// Hand out the tiers of dead bosses and soulstones, and keep the bonuses of every character current.
    pub(super) fn settle_ascendancies(&mut self) {
        let Some(all) = self.ascendancies() else { return };
        let deaths = std::mem::take(&mut self.area.st.combat.boss_deaths);
        let frame = self.area.st.frame as i32;
        let difficulty = self.area.st.rules.difficulty;
        self.ascended.resize_with(self.game.clients.len(), Default::default);
        for index in 0..self.game.clients.len() {
            if !self.slots.get(index).is_some_and(Option::is_some) {
                continue;
            }
            let Some(unit) = self.player_unit_id(index) else { continue };
            let guid = self.area.st.units[unit as usize].guid;
            let dead = self.area.with_ctx(|ctx| ctx.mode_zero_death(unit));
            let memory = &mut self.ascended[index];
            if memory.guid != guid {
                *memory = Ascended { guid, ..Default::default() };
            }
            if dead && !memory.dead {
                memory.deaths.clear();
            }
            memory.dead = dead;
            memory.deaths.resize(all.triggers.len(), Vec::new());
            let mut earned = 0;
            for death in deaths.iter().filter(|death| death.players.contains(&unit)) {
                for (trigger, times) in all.triggers.iter().zip(&mut memory.deaths) {
                    let Some(boss) = trigger.monsters.iter().position(|&class| class == death.class) else { continue };
                    if trigger.difficulty.is_some_and(|d| d != difficulty) || death.life <= trigger.above_life {
                        continue;
                    }
                    let Some(limit) = trigger.all_within else {
                        earned |= trigger.gives;
                        continue;
                    };
                    times.resize(trigger.monsters.len(), None);
                    times[boss] = Some(frame);
                    if times.iter().all(|at| at.is_some_and(|at| frame - at <= limit)) {
                        earned |= trigger.gives;
                        times.fill(None);
                    }
                }
            }
            let before = self.ascendancy_of(&all, unit);
            let mut own = before;
            if own.chosen > 0 {
                own.progress |= earned;
            }
            // Twice a second is enough to notice a soulstone.
            if frame % 12 == 0 {
                own = self.collect_soulstones(&all, index, own);
            }
            self.write_ascendancy(&all, index, unit, before, own);
            if dead || self.ascended[index].applied == Some(own) && (own.chosen == 0 || self.area.st.units[unit as usize].states.get(all.state)) {
                continue;
            }
            self.ascended[index].applied = Some(own);
            let class = usize::try_from(self.area.st.units[unit as usize].class_id).unwrap_or(usize::MAX);
            let modifiers = all.bonuses(own, class);
            let seed = self.area.st.units[unit as usize].seed.clone();
            let stats = self.area.st.loot.as_ref().map(|loot| crate::item::affix::modifier_stats(&loot.data.tables, &modifiers, seed)).unwrap_or_default();
            if stats.is_empty() && self.area.st.units[unit as usize].ascendancy.is_empty() {
                continue;
            }
            let changed = stats.iter().chain(&self.area.st.units[unit as usize].ascendancy).map(|(key, _)| key.stat()).collect();
            self.area.st.set_ascendancy(unit, all.state, stats);
            self.sync_player_stats_after_change(index, unit, &changed);
        }
    }

    /// The Archaeologist perks: opened containers and the skill of Mass Dig.
    pub(super) fn settle_finds(&mut self) {
        for index in 0..self.game.clients.len() {
            if !self.slots.get(index).is_some_and(Option::is_some) {
                continue;
            }
            let Some(unit) = self.player_unit_id(index) else { continue };
            if let Some(changed) = self.area.st.settle_finds(unit) {
                self.sync_player_stats_after_change(index, unit, &changed);
            }
        }
    }

    /// The unit GUID of a living player whose belt can change.
    fn belt_owner(&self, client: usize) -> Option<u32> {
        self.slots.get(client).filter(|slot| slot.is_some())?;
        let unit = self.player_unit_id(client)?;
        self.area.st.units.get(unit as usize).filter(|u| !u.dead()).map(|u| u.guid)
    }

    /// Potions of the backpack take the empty cells of the belt.
    pub(super) fn refill_belts(&mut self) {
        let Some(mut loot) = self.area.st.loot.take() else { return };
        let packets = loot.refill_belts(|client| self.belt_owner(client));
        self.area.st.loot = Some(loot);
        self.send_belt_packets(packets);
    }

    /// The Refill Belt and Snapshot Belt Columns keys.
    pub(super) fn belt_key(&mut self, client: usize, key: crate::item::belt_refill::BeltKey) {
        let Some(player) = self.belt_owner(client) else { return };
        let Some(loot) = self.area.st.loot.as_mut() else { return };
        let packets = loot.belt_key(client, player, key);
        self.send_belt_packets(packets);
    }

    fn send_belt_packets(&mut self, packets: Vec<(usize, Vec<u8>)>) {
        if !packets.is_empty() {
            self.area.st.combat.direct.extend(packets);
            crate::monster::live::combat::flush_direct(&mut self.area.st, &mut self.game);
        }
    }

    /// The Alchemist perks: running potions, cooldowns and the shrines that potions gave.
    pub(super) fn settle_alchemy(&mut self) -> std::io::Result<()> {
        for (index, unit, stat, seconds) in self.area.alchemy_frame(&mut self.game) {
            self.write_own_stats(index, unit, &[(stat, seconds)]);
        }
        let shrines = std::mem::take(&mut self.area.st.combat.granted_shrines);
        if shrines.is_empty() {
            return Ok(());
        }
        self.with_frame_state(|state, area, game| {
            for (client, code) in shrines {
                let act = state.client_act(client);
                if let Some(slot) = state.acts[usize::from(act)].as_mut() {
                    crate::world::shrines::grant_shrine_effect(&mut slot.world, area, game, client, code);
                }
            }
        })
    }

    /// Soulstones the character holds go into its count.
    fn collect_soulstones(&mut self, all: &Ascendancies, index: usize, own: Own) -> Own {
        let held: Vec<u32> = self.area.st.loot.as_ref().and_then(|loot| {
            let mut code = [b' '; 4];
            code.iter_mut().zip(all.soulstone_item.bytes()).for_each(|(to, from)| *to = from);
            let class = loot.data.tables.class_from_code(u32::from_le_bytes(code))?;
            let inventory = loot.inventories.iter().find(|inventory| inventory.client == index)?;
            Some(inventory.items.iter().filter(|item| item.class_id == class).map(|item| item.guid).collect())
        }).unwrap_or_default();
        let (own, taken) = all.collect(own, held.len() as i32);
        for &guid in held.iter().take(taken as usize) {
            self.area.consume_stored_item(&mut self.game, index, guid);
        }
        own
    }
}
