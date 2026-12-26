//! ESR's Alchemist perks and life-saving states (alchemy). The perks that only change a formula of misc.txt or
//! treasureclassex.txt need nothing here.

use super::*;
use crate::egress::vitals::{GFX_HEALTHPOT, GFX_MANAPOT, PlayerVitals, STATE_HEALTHPOT, STATE_MANAPOT};
use crate::egress::frame::Game;
use crate::item::belt_use::AreaUse;
use crate::monster::live::Area;
use std::sync::Arc;

const SETTINGS: &str = "alchemy";
/// Potion effects are scaled again this often.
const SCALE_FRAMES: u32 = 5;
const FRAMES_PER_SECOND: u32 = 25;
const HPREGEN: u32 = 74;
const MANARECOVERY: u32 = 26;

/// What a potion counts as for the perks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Group {
    HealingMana,
    Utility,
    Rejuvenation,
}

/// A state that saves its player from a deadly hit.
#[derive(Clone, Debug)]
struct Reincarnation {
    state: u32,
    /// Holds the seconds left while the next save is not ready.
    cooldown_stat: Option<u16>,
    cooldown_seconds: u32,
    invulnerable_frames: u32,
}

#[derive(Clone, Debug, Default)]
struct Perks {
    blessed_vials: u32,
    compounded_synergy: u32,
    savvy_elixirs: u32,
    endless_vials: u32,
    bottomless_vials: u32,
    serendipity: u32,
}

#[derive(Clone, Debug)]
pub(crate) struct Alchemy {
    perks: Perks,
    blessed_reduction: i32,
    synergy_percent: i32,
    savvy_chance: u32,
    serendipity_chance: u32,
    shrines: Vec<u8>,
    groups: BTreeMap<i32, Group>,
    /// Each potion state with the stats a potion gives it.
    effects: Vec<(u32, Vec<u32>)>,
    reincarnation: Vec<Reincarnation>,
    /// The treasure class each potion of Find Potion drops through.
    finds: Vec<(i32, usize)>,
}

/// One stat of a running potion effect.
#[derive(Clone, Copy, Debug)]
struct Scaled {
    stat: u32,
    base: i32,
    written: i32,
}

/// What the perks remember of one player.
#[derive(Clone, Debug, Default)]
pub(crate) struct Potions {
    invulnerable_until: u32,
    /// Percent less damage taken, and whether mana cannot be burnt.
    reduction: i32,
    burn_immune: bool,
    /// The frame each cooldown stat runs out.
    cooldowns: Vec<(u16, u32)>,
    /// A cooldown began in this frame.
    fresh: bool,
    scaled: Vec<(u32, Vec<Scaled>)>,
}

/// Life and mana before a potion, for the share the synergy adds to a rejuvenation potion.
pub(crate) struct Before {
    group: Group,
    unit: UnitId,
    life: i32,
    mana: i32,
    percent: i32,
}

impl Alchemy {
    fn read(settings: &d2_tables::settings::GameSettings, loot: &crate::item::ground::Loot) -> Option<Self> {
        let whole = settings.plugin(SETTINGS, "")?;
        if whole.get("enabled").and_then(|on| on.as_bool()) == Some(false) {
            return None;
        }
        let number = |section, key| settings.plugin_int(SETTINGS, section, key).unwrap_or(0);
        let perk = |key| number("perks", key) as u32;
        let percent = |key| number("values", key).clamp(0, 100) as i32;
        let tables = &loot.data.tables;
        let class = |code: &str| {
            let mut name = [b' '; 4];
            name.iter_mut().zip(code.bytes()).for_each(|(to, from)| *to = from);
            tables.class_from_code(u32::from_le_bytes(name))
        };
        let list = |section, key: &str| {
            settings.plugin(SETTINGS, section).and_then(|table| table.get(key)?.as_array()).into_iter().flatten()
        };
        let mut groups = BTreeMap::new();
        let mut effects: Vec<(u32, Vec<u32>)> = Vec::new();
        for (key, group) in [("healing_mana", Group::HealingMana), ("utility", Group::Utility), ("rejuvenation", Group::Rejuvenation)] {
            for class in list("items", key).filter_map(|code| class(code.as_str()?)) {
                groups.insert(class, group);
                let Some(row) = tables.item(class).filter(|row| group != Group::Rejuvenation && row.state() > 0) else { continue };
                let state = row.state() as u32;
                let at = effects.iter().position(|&(known, _)| known == state).unwrap_or_else(|| {
                    effects.push((state, Vec::new()));
                    effects.len() - 1
                });
                for stat in (0..row.spell_slots()).map(|i| row.spell_stat(i)).filter(|&stat| stat >= 0) {
                    if !effects[at].1.contains(&(stat as u32)) {
                        effects[at].1.push(stat as u32);
                    }
                }
            }
        }
        let reincarnation = whole.get("reincarnation").and_then(|all| all.as_array()).into_iter().flatten().filter_map(|one| {
            let number = |key| one.get(key).and_then(|value| value.as_integer()).unwrap_or(0);
            Some(Reincarnation {
                state: u32::try_from(number("state")).ok().filter(|&state| state > 0)?,
                cooldown_stat: u16::try_from(number("cooldown_stat")).ok().filter(|&stat| stat > 0),
                cooldown_seconds: number("cooldown_seconds").max(0) as u32,
                invulnerable_frames: number("invulnerable_frames").max(0) as u32,
            })
        });
        let find = settings.plugin(SETTINGS, "find_potion").filter(|find| find.get("enabled").and_then(|on| on.as_bool()) != Some(false));
        let finds = find.into_iter().flatten().filter_map(|(code, name)| Some((class(code)?, loot.data.tcs.find(name.as_str()?)?)));
        Some(Self {
            perks: Perks {
                blessed_vials: perk("blessed_vials"),
                compounded_synergy: perk("compounded_synergy"),
                savvy_elixirs: perk("savvy_elixirs"),
                endless_vials: perk("endless_vials"),
                bottomless_vials: perk("bottomless_vials"),
                serendipity: perk("serendipity"),
            },
            blessed_reduction: percent("blessed_vials_reduction"),
            synergy_percent: percent("compounded_synergy_percent"),
            savvy_chance: percent("savvy_elixirs_chance") as u32,
            serendipity_chance: percent("serendipity_chance") as u32,
            shrines: list("serendipity", "shrine_codes").filter_map(|code| u8::try_from(code.as_integer()?).ok()).collect(),
            groups,
            effects,
            reincarnation: reincarnation.collect(),
            finds: finds.collect(),
        })
    }
}

fn learned(unit: &Unit, perk: u32) -> bool {
    perk != 0 && unit.stat(perk) != 0
}

/// Whether the player has the effect. The two regeneration potions are kept with the vitals.
fn running(unit: &Unit, vitals: &PlayerVitals, state: u32) -> bool {
    if state == u32::from(STATE_HEALTHPOT) {
        vitals.health_pot.is_some()
    } else if state == u32::from(STATE_MANAPOT) {
        vitals.mana_pot.is_some()
    } else {
        unit.states.by_state(state).is_some()
    }
}

fn effect_value(unit: &Unit, vitals: &PlayerVitals, state: u32, stat: u32) -> i32 {
    let pot = |pot: Option<crate::egress::vitals::PotionList>, own| pot.filter(|_| stat == own).map_or(0, |pot| pot.regen);
    if state == u32::from(STATE_HEALTHPOT) {
        pot(vitals.health_pot, HPREGEN)
    } else if state == u32::from(STATE_MANAPOT) {
        pot(vitals.mana_pot, MANARECOVERY)
    } else {
        unit.states.by_state(state).map_or(0, |at| unit.states.lists[at].base(stat))
    }
}

fn write_effect(unit: &mut Unit, vitals: &mut PlayerVitals, state: u32, stat: u32, value: i32) {
    if state == u32::from(STATE_HEALTHPOT) {
        if let Some(pot) = vitals.health_pot.as_mut().filter(|_| stat == HPREGEN) {
            vitals.hpregen = vitals.hpregen.wrapping_add(value.wrapping_sub(pot.regen));
            pot.regen = value;
            vitals.state_gfx |= GFX_HEALTHPOT;
        }
    } else if state == u32::from(STATE_MANAPOT) {
        if let Some(pot) = vitals.mana_pot.as_mut().filter(|_| stat == MANARECOVERY) {
            vitals.manarecovery = vitals.manarecovery.wrapping_add(value.wrapping_sub(pot.regen));
            pot.regen = value;
            vitals.state_gfx |= GFX_MANAPOT;
        }
    } else if let Some(at) = unit.states.by_state(state) {
        unit.states.lists[at].set_stat(stat, value, 0);
    }
}

impl State {
    /// The perk settings, read once the item tables are there.
    pub(crate) fn alchemy(&mut self) -> Option<Arc<Alchemy>> {
        if self.combat.alchemy.is_none() {
            if !self.rules.data_profile().is_d2rloader() {
                return None;
            }
            let read = Alchemy::read(self.rules.data_profile().settings(), self.loot.as_ref()?);
            self.combat.alchemy = Some(read.map(Arc::new));
        }
        self.combat.alchemy.clone().flatten()
    }

    fn potion_roll(&mut self, unit: UnitId, below: u32) -> u32 {
        self.units[unit as usize].seed.draw() % below
    }

    /// Put running effects back to their own strength, so a new potion merges into true values.
    fn unscale_potions(&mut self, vitals: &mut PlayerVitals, unit: UnitId) {
        let Some(memory) = self.combat.potions.get_mut(&unit) else { return };
        let unit = &mut self.units[unit as usize];
        for (state, stats) in &mut memory.scaled {
            for one in stats.iter_mut().filter(|one| one.written != one.base) {
                if effect_value(unit, vitals, *state, one.stat) == one.written {
                    write_effect(unit, vitals, *state, one.stat, one.base);
                }
                one.written = one.base;
            }
        }
    }

    /// Compounded Synergy: every running potion effect is stronger for each of them.
    fn scale_potions(&mut self, alchemy: &Alchemy, vitals: &mut PlayerVitals, id: UnitId) {
        if !learned(&self.units[id as usize], alchemy.perks.compounded_synergy) {
            if self.combat.potions.get(&id).is_some_and(|memory| !memory.scaled.is_empty()) {
                self.unscale_potions(vitals, id);
                self.show_scaled(id);
                self.combat.potions.get_mut(&id).expect("player").scaled.clear();
            }
            return;
        }
        let unit = &mut self.units[id as usize];
        let effects: Vec<_> = alchemy.effects.iter().filter(|(state, _)| running(unit, vitals, *state)).collect();
        let percent = 100 + i64::from(alchemy.synergy_percent) * effects.len() as i64;
        let memory = self.combat.potions.entry(id).or_default();
        let known = std::mem::take(&mut memory.scaled);
        let mut changed = false;
        for (state, stats) in effects {
            let old = known.iter().find(|(one, _)| one == state);
            let scaled = stats.iter().map(|&stat| {
                let live = effect_value(unit, vitals, *state, stat);
                // A value that is not the last one written is a new potion's.
                let base = old.and_then(|(_, stats)| stats.iter().find(|one| one.stat == stat && one.written == live)).map_or(live, |one| one.base);
                let written = (i64::from(base) * percent / 100) as i32;
                if written != live {
                    write_effect(unit, vitals, *state, stat, written);
                    changed = true;
                }
                Scaled { stat, base, written }
            });
            memory.scaled.push((*state, scaled.collect()));
        }
        if changed {
            self.show_scaled(id);
        }
    }

    /// Send the scaled states again and fit the vitals to their new stats.
    fn show_scaled(&mut self, id: UnitId) {
        let states: Vec<u32> = self.combat.potions.get(&id).map(|memory| memory.scaled.iter().map(|&(state, _)| state).collect()).unwrap_or_default();
        for state in states {
            let unit = &mut self.units[id as usize];
            if unit.states.by_state(state).is_some() {
                unit.states.toggle_gfx(&self.rules.states, state);
            }
        }
        self.reconcile_state_vitals(id);
    }

    /// Ready the perks for the potion `guid`. The item is kept when Bottomless Vials or Savvy Elixirs says so.
    pub(crate) fn before_potion(&mut self, game: &mut Game, client: usize, guid: u32) -> Option<Before> {
        let alchemy = self.alchemy()?;
        let unit = self.units.iter().find(|u| u.kind == UNIT_PLAYER && u.client == Some(client))?.id;
        let loot = self.loot.as_mut()?;
        let class = loot.inventory(client).items.iter().find(|item| item.guid == guid)?.class_id;
        let group = *alchemy.groups.get(&class)?;
        let vitals = game.clients[client].unit.as_mut()?;
        self.unscale_potions(vitals, unit);
        let player = &self.units[unit as usize];
        let percent = if group == Group::Rejuvenation && learned(player, alchemy.perks.compounded_synergy) {
            let count = alchemy.effects.iter().filter(|(state, _)| running(player, vitals, *state)).count();
            100 + alchemy.synergy_percent * count as i32
        } else {
            100
        };
        let (bottomless, savvy) = (learned(player, alchemy.perks.bottomless_vials), learned(player, alchemy.perks.savvy_elixirs));
        let before = Before { group, unit, life: vitals.hitpoints, mana: vitals.mana, percent };
        let keep = match group {
            Group::HealingMana => bottomless,
            Group::Utility => savvy && self.potion_roll(unit, 100) < alchemy.savvy_chance,
            Group::Rejuvenation => false,
        };
        self.loot.as_mut()?.keep_used = keep;
        Some(before)
    }

    pub(crate) fn after_potion(&mut self, game: &mut Game, client: usize, before: Option<Before>, used: Option<&AreaUse>) {
        let Some(before) = before else { return };
        let Some(alchemy) = self.alchemy() else { return };
        if let Some(loot) = self.loot.as_mut() {
            loot.keep_used = false;
        }
        let Before { group, unit, life, mana, percent } = before;
        if used.is_some_and(|used| used.used) {
            if group == Group::Utility && !alchemy.shrines.is_empty() && learned(&self.units[unit as usize], alchemy.perks.serendipity)
                && self.potion_roll(unit, 100) < alchemy.serendipity_chance
            {
                let pick = self.potion_roll(unit, alchemy.shrines.len() as u32);
                self.combat.granted_shrines.push((client, alchemy.shrines[pick as usize]));
            }
            if percent > 100 && let Some(vitals) = game.clients[client].unit.as_mut() {
                let more = |before: i32, now: i32, max: i32| {
                    let extra = i64::from(now) + i64::from(now - before) * i64::from(percent - 100) / 100;
                    if now > before { extra.min(i64::from(max)) as i32 } else { now }
                };
                vitals.hitpoints = more(life, vitals.hitpoints, vitals.max_life);
                vitals.mana = more(mana, vitals.mana, vitals.max_mana);
            }
        }
        if let Some(vitals) = game.clients[client].unit.as_mut() {
            self.scale_potions(&alchemy, vitals, unit);
        }
    }
}

impl Area {
    /// One frame of the perks. Returns the cooldown stats to write: the client, its unit, the stat and its seconds.
    pub(crate) fn alchemy_frame(&mut self, game: &mut Game) -> Vec<(usize, UnitId, u16, i32)> {
        let mut writes = Vec::new();
        let Some(alchemy) = self.st.alchemy() else { return writes };
        let frame = self.st.frame;
        let players: Vec<(UnitId, usize)> = self.st.units.iter().filter(|u| u.kind == UNIT_PLAYER).filter_map(|u| Some((u.id, u.client?))).collect();
        self.st.combat.potions.retain(|id, _| players.iter().any(|(player, _)| player == id));
        for (id, client) in players {
            let Some(vitals) = game.clients.get_mut(client).and_then(|client| client.unit.as_mut()) else { continue };
            let unit = &self.st.units[id as usize];
            vitals.endless_potions = learned(unit, alchemy.perks.endless_vials);
            let blessed = learned(unit, alchemy.perks.blessed_vials);
            let memory = self.st.combat.potions.entry(id).or_default();
            memory.reduction = if blessed && vitals.health_pot.is_some() { alchemy.blessed_reduction } else { 0 };
            memory.burn_immune = blessed && vitals.mana_pot.is_some();
            let fresh = std::mem::take(&mut memory.fresh);
            for entry in &alchemy.reincarnation {
                let Some(stat) = entry.cooldown_stat else { continue };
                let on_player = unit.stat(u32::from(stat));
                let known = memory.cooldowns.iter().position(|&(one, _)| one == stat);
                // Seconds without a countdown came with the character.
                let end = match known {
                    Some(at) => memory.cooldowns[at].1,
                    None if on_player > 0 => {
                        let end = frame + (on_player as u32).min(entry.cooldown_seconds.max(1)) * FRAMES_PER_SECOND;
                        memory.cooldowns.push((stat, end));
                        end
                    }
                    None => continue,
                };
                let left = end.saturating_sub(frame).div_ceil(FRAMES_PER_SECOND) as i32;
                if left == 0 {
                    memory.cooldowns.retain(|&(one, _)| one != stat);
                }
                if (left != on_player || fresh) && !writes.contains(&(client, id, stat, left)) {
                    writes.push((client, id, stat, left));
                }
            }
            if frame.is_multiple_of(SCALE_FRAMES) {
                self.st.scale_potions(&alchemy, vitals, id);
            }
        }
        writes
    }
}

impl Ctx<'_> {
    /// Percent of a hit a player takes with Blessed Vials.
    pub(crate) fn blessed_share(&self, unit: UnitId) -> i32 {
        100 - self.st.combat.potions.get(&unit).map_or(0, |memory| memory.reduction)
    }

    pub(super) fn mana_burn_immune(&self, unit: UnitId) -> bool {
        self.st.combat.potions.get(&unit).is_some_and(|memory| memory.burn_immune)
    }

    /// The life a hit leaves `victim`, of `life` before and `left` after it. A state may save a player from death.
    pub(crate) fn life_after_hit(&mut self, victim: UnitId, life: i32, left: i32) -> i32 {
        if self.u(victim).kind != UNIT_PLAYER {
            return self.training_hit(victim, left).unwrap_or(left);
        }
        let Some(alchemy) = self.st.alchemy() else { return left };
        let now = self.now();
        if left < life && self.st.combat.potions.get(&victim).is_some_and(|memory| now < memory.invulnerable_until) {
            return life;
        }
        if left >= 0x100 {
            return left;
        }
        let ready = |entry: &&Reincarnation| {
            self.u(victim).state(entry.state) && entry.cooldown_stat.is_none_or(|stat| self.u(victim).stat(u32::from(stat)) <= 0)
        };
        let Some(entry) = alchemy.reincarnation.iter().find(ready) else { return left };
        match self.u(victim).states.by_state(entry.state) {
            Some(at) => self.remove_stat_list(victim, at),
            None => self.set_state(victim, entry.state, false),
        }
        let mana = self.u(victim).stat(cstat::MAXMANA);
        self.um(victim).set(cstat::MANA, mana);
        let memory = self.st.combat.potions.entry(victim).or_default();
        memory.invulnerable_until = now + entry.invulnerable_frames;
        if let Some(stat) = entry.cooldown_stat.filter(|_| entry.cooldown_seconds > 0) {
            memory.fresh = true;
            memory.cooldowns.retain(|&(one, _)| one != stat);
            memory.cooldowns.push((stat, now + entry.cooldown_seconds * FRAMES_PER_SECOND));
            self.um(victim).set(u32::from(stat), entry.cooldown_seconds as i32);
        }
        self.u(victim).stat(stat::MAXHP)
    }

    /// The treasure class that a potion found on a corpse comes from.
    pub(super) fn found_potion_class(&mut self, code: [u8; 4]) -> Option<usize> {
        let class = self.st.loot.as_ref()?.data.tables.class_from_code(u32::from_le_bytes(code))?;
        self.st.alchemy()?.finds.iter().find(|&&(potion, _)| potion == class).map(|&(_, treasure)| treasure)
    }
}

#[cfg(test)]
#[path = "esr_alchemy_tests.rs"]
mod tests;
