//! ESR saves every bound demon, the summons of the listed skills and a lasting Consume with the character
//! (`d2rloader/config/celestialrayone.{summon-enhancements,forever-states}.toml`).

use super::esr_demons::LASTING;
use super::skill_demons::CONSUME;
use super::*;
use crate::monster::live::EVENT_REMOVE_STATE;
use crate::monster::states::StatList;
use crate::stat_key::StatKey;

const MAGIC: &[u8; 4] = b"EPET";
const VERSION: u8 = 1;
/// Skills whose summons come back. The Iron Golem comes back with its item.
const SAVED_SUMMONS: [i32; 20] = [
    440, 493, 504, 498, 506, 514, 518, 552, 593, 594, 600, 612, 626, 641, 644, 663, 675, 680, 688, 385,
];
/// Monster mod 30, and the auras a bound demon with it can have: skill, level divisor, lowest monster level.
const AURA_ENCHANTED: u8 = 30;
const DEMON_AURAS: [(i32, i32, i32); 17] = [
    (526, 3, 10), (527, 6, 5), (528, 6, 5), (529, 5, 5), (530, 6, 5), (531, 4, 5), (532, 1, 1), (533, 3, 5), (537, 6, 5),
    (540, 4, 5), (543, 4, 5), (545, 5, 5), (549, 5, 5), (550, 5, 5), (554, 5, 5), (555, 5, 5), (557, 6, 5),
];

/// The aura and its level for a demon's level and name seed.
fn demon_aura(level: i32, seed: u16) -> Option<(i32, i32)> {
    let open: Vec<_> = DEMON_AURAS.iter().filter(|(_, _, lowest)| level >= *lowest).collect();
    let roll = u32::from(seed).wrapping_mul(0x6AC6_90C5).wrapping_add(0x29A);
    let &&(skill, divisor, _) = open.get(roll as usize % open.len().max(1))?;
    Some((skill, (level / divisor).clamp(1, 99)))
}

type Stats = Vec<(u32, u32, i32)>;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Demon {
    class: u16,
    boss: i16,
    kind: u16,
    name_seed: u16,
    mods: Vec<u8>,
    stats: Stats,
}

/// Consume's list: skill level, frames left and bonuses.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Eaten {
    level: i32,
    left: i32,
    stats: Stats,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Kept {
    demons: Vec<Demon>,
    summons: Vec<u16>,
    eaten: Option<Eaten>,
}

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn take<const N: usize>(&mut self) -> Option<[u8; N]> {
        let (head, rest) = self.0.split_first_chunk::<N>()?;
        self.0 = rest;
        Some(*head)
    }
    fn byte(&mut self) -> Option<u8> {
        self.take().map(|[b]| b)
    }
    fn short(&mut self) -> Option<u16> {
        self.take().map(u16::from_le_bytes)
    }
    fn int(&mut self) -> Option<i32> {
        self.take().map(i32::from_le_bytes)
    }
    fn stats(&mut self) -> Option<Stats> {
        (0..self.short()?).map(|_| Some((self.int()? as u32, self.int()? as u32, self.int()?))).collect()
    }
}

fn write_stats(out: &mut Vec<u8>, stats: &Stats) {
    out.extend((stats.len() as u16).to_le_bytes());
    for &(stat, layer, value) in stats {
        out.extend([stat, layer, value as u32].iter().flat_map(|v| v.to_le_bytes()));
    }
}

impl Kept {
    /// Nothing to keep writes nothing.
    fn encode(&self) -> Vec<u8> {
        if *self == Self::default() {
            return Vec::new();
        }
        let mut out = MAGIC.to_vec();
        out.extend([VERSION, self.demons.len() as u8]);
        for demon in &self.demons {
            for word in [demon.class, demon.boss as u16, demon.kind, demon.name_seed] {
                out.extend(word.to_le_bytes());
            }
            out.push(demon.mods.len() as u8);
            out.extend(&demon.mods);
            write_stats(&mut out, &demon.stats);
        }
        out.push(self.summons.len() as u8);
        out.extend(self.summons.iter().flat_map(|skill| skill.to_le_bytes()));
        out.push(u8::from(self.eaten.is_some()));
        if let Some(eaten) = &self.eaten {
            out.extend(eaten.level.to_le_bytes());
            out.extend(eaten.left.to_le_bytes());
            write_stats(&mut out, &eaten.stats);
        }
        out
    }

    fn decode(bytes: &[u8]) -> Option<Self> {
        let mut r = Reader(bytes.strip_prefix(MAGIC)?);
        if r.byte()? != VERSION {
            return None;
        }
        let demons = (0..r.byte()?).map(|_| Some(Demon {
            class: r.short()?, boss: r.short()? as i16, kind: r.short()?, name_seed: r.short()?,
            mods: (0..r.byte()?).map(|_| r.byte()).collect::<Option<_>>()?, stats: r.stats()?,
        })).collect::<Option<_>>()?;
        let summons = (0..r.byte()?).map(|_| r.short()).collect::<Option<_>>()?;
        let eaten = match r.byte()? {
            0 => None,
            _ => Some(Eaten { level: r.int()?, left: r.int()?, stats: r.stats()? }),
        };
        r.0.is_empty().then_some(Self { demons, summons, eaten })
    }
}

/// Whether the bytes after a save's last section are this block.
pub(crate) fn is_block(bytes: &[u8]) -> bool {
    bytes.starts_with(MAGIC)
}

fn listed<'a>(stats: impl IntoIterator<Item = (&'a StatKey, &'a i32)>) -> Stats {
    stats.into_iter().map(|(key, &value)| (key.stat(), key.layer(), value)).collect()
}

impl Ctx<'_> {
    /// Give a bound demon with Aura Enchanted an aura of ESR's list. A demon without a name seed gets one first, so the
    /// same aura comes back with it.
    pub(super) fn enchant_demon(&mut self, demon: UnitId, new: bool) {
        if !self.esr_combat() || !self.st.combat.summon.umods.get(&demon).is_some_and(|mods| mods.contains(&AURA_ENCHANTED)) {
            return;
        }
        let elite = self.check_monster_type(demon, summon::montype::SUPERUNIQUE | summon::montype::CHAMPION | summon::montype::UNIQUE);
        let mut seed = self.st.combat.monskill.name_seed.get(&demon).copied().unwrap_or(0);
        if seed == 0 || new && !elite {
            seed = self.um(demon).seed.draw() as u16;
            self.st.combat.monskill.name_seed.insert(demon, seed);
        }
        let Some((skill, level)) = demon_aura(self.u(demon).stat(stat::LEVEL), seed) else { return };
        mon_skill::add_skill(self.st, demon, skill, level);
        let previous = self.st.combat.right_skill.insert(demon, skill);
        self.select_right_aura(demon, previous, skill);
    }

    fn living_pets(&self, owner: UnitId) -> impl Iterator<Item = (usize, UnitId)> + '_ {
        let lists = self.st.combat.summon.pets.get(&owner);
        lists.into_iter().flatten().enumerate()
            .flat_map(|(ty, list)| list.pets.iter().map(move |&guid| (ty, guid)))
            .filter_map(|(ty, guid)| Some((ty, self.find_monster(guid)?)))
            .filter(|&(_, pet)| !self.mode_zero_death(pet) && self.u(pet).stat(stat::HITPOINTS) > 0)
    }

    fn kept(&self, owner: UnitId) -> Kept {
        let bind = self.skill_row(self.fixed(skill_bind::BIND));
        let summon = &self.st.combat.summon;
        let mut kept = Kept::default();
        for (ty, pet) in self.living_pets(owner) {
            let u = self.u(pet);
            if ty == bind.pettype as usize {
                kept.demons.push(Demon {
                    class: u.class_id as u16,
                    boss: self.st.combat.monskill.boss_no.get(&pet).copied().unwrap_or(-1),
                    kind: summon.mon_type.get(&pet).copied().unwrap_or(0),
                    name_seed: self.st.combat.monskill.name_seed.get(&pet).copied().unwrap_or(0),
                    mods: summon.umods.get(&pet).cloned().unwrap_or_default(),
                    stats: listed(u.base_stats()),
                });
                continue;
            }
            // Several skills can share a pet type. Their monsters tell them apart.
            let mut of_type = SAVED_SUMMONS.into_iter().filter(|&skill| self.summon_pet_type(skill) as usize == ty);
            let (first, more) = (of_type.next(), of_type.next().is_some());
            let skill = if more {
                SAVED_SUMMONS.into_iter()
                    .find(|&skill| self.summon_pet_type(skill) as usize == ty && self.summon_class(skill).0 == u.class_id)
            } else {
                first
            };
            kept.summons.extend(skill.map(|skill| skill as u16));
        }
        kept.demons.truncate(255);
        kept.summons.truncate(255);
        let state = self.skill_row(self.fixed(CONSUME)).aurastate;
        let u = self.u(owner);
        kept.eaten = (state > 0).then(|| u.states.by_state(state as u32)).flatten().map(|i| &u.states.lists[i])
            .filter(|list| LASTING.iter().any(|&(stat, marker)| list.base(marker) > 0 && u.stat(stat) > 0))
            .map(|list| Eaten {
                level: list.skill_level,
                left: list.timeout.saturating_sub(self.now() as i32).max(1),
                stats: list.stats.iter().map(|(key, value)| (key.stat(), key.layer(), *value)).collect(),
            });
        kept
    }

    fn restore_eaten(&mut self, owner: UnitId, eaten: &Eaten) {
        let state = self.skill_row(self.fixed(CONSUME)).aurastate;
        if state <= 0 || self.u(owner).states.by_state(state as u32).is_some() {
            return;
        }
        let end = (self.now() as i32).saturating_add(eaten.left.max(1));
        let mut list = StatList::new(2, end, UNIT_PLAYER, self.u(owner).guid);
        (list.state, list.skill, list.skill_level) = (state as u32, self.fixed(CONSUME) as u32, eaten.level);
        for &(stat, layer, value) in &eaten.stats {
            list.set_stat(stat, value, layer);
        }
        self.um(owner).states.attach(list);
        self.set_state(owner, state as u32, true);
        self.set_event_kind(owner, EVENT_REMOVE_STATE, end as u32, 0, 0);
        self.reconcile_state_vitals(owner);
        item_events::sync_player_item_events(self.st, owner);
        self.recalc_pet_limits(owner);
    }

    fn restore_demon(&mut self, owner: UnitId, demon: &Demon, count: i32) {
        let skill = self.fixed(skill_bind::BIND);
        let level = skill_level(self.st, self.u(owner), skill);
        let row = self.skill_row(skill);
        if level <= 0 || row.aurastate <= 0 {
            return;
        }
        let limit = self.skill_calc_value(owner, row.petmax, skill, level);
        let Some(unit) = self.spawn_monster_at_unit(owner, i32::from(demon.class), mode::NEUTRAL, 4, 0x42) else { return };
        self.st.combat.monskill.name_seed.insert(unit, demon.name_seed);
        if demon.boss >= 0 {
            self.st.combat.monskill.boss_no.insert(unit, demon.boss);
        }
        for &umod in &demon.mods {
            self.init_umods(unit, umod, true);
        }
        self.st.combat.summon.mon_type.insert(unit, demon.kind);
        let life = self.u(unit).stat(stat::MAXHP);
        // Every saved demon returns. The usual limit counts from the next bind on.
        self.bind_monster(owner, unit, level, &row, limit.max(count), life, false);
        for &(stat, layer, value) in &demon.stats {
            self.um(unit).set(StatKey::new(stat, layer), value);
        }
        self.register_warlock_minion(unit, skill, level);
        self.send_pet_ally_info(owner, unit);
    }

    /// Make a saved summon again at the player's feet, with the skill's present level and limit.
    pub(super) fn restore_summon(&mut self, owner: UnitId, skill: i32) {
        let level = skill_level(self.st, self.u(owner), skill);
        let row = self.skill_row(skill);
        if !SAVED_SUMMONS.contains(&skill) || level <= 0 || self.summon_locked(owner, skill, level, &row) {
            return;
        }
        let at = self.u(owner).pos;
        let target = self.um(owner).target.take();
        let cursor = self.st.combat.sorc.cursor.insert(owner, at);
        match row.srvdofunc {
            16 => self.summon_valkyrie(owner, skill, level),
            31 => self.raise_skeleton_at(owner, skill, level, &row, at),
            56 => self.summon_servant(owner, skill, level, &row),
            119 => self.druid_summon(owner, skill, level, &row),
            _ => false,
        };
        self.st.combat.do_done.remove(&owner);
        self.um(owner).target = target;
        match cursor {
            Some(cursor) => self.st.combat.sorc.cursor.insert(owner, cursor),
            None => self.st.combat.sorc.cursor.remove(&owner),
        };
    }
}

impl crate::monster::live::Area {
    /// The pets and the lasting Consume of a player, as saved. Empty when there is nothing to keep, and `None` when
    /// the save's own block stays: outside ESR and while the player is not in the world.
    pub(crate) fn kept_pets(&mut self, client: usize) -> Option<Vec<u8>> {
        if !self.st.rules.data_profile().is_d2rloader() {
            return None;
        }
        let owner = self.st.units.iter().find(|u| u.kind == UNIT_PLAYER && u.client == Some(client))?.id;
        Some(self.with_ctx(|ctx| ctx.kept(owner)).encode())
    }

    /// Bring back what [`Self::kept_pets`] saved. Consume comes first, since it raises pet limits.
    pub(crate) fn restore_pets(&mut self, client: usize, saved: &[u8]) {
        if !self.st.rules.data_profile().is_d2rloader() {
            return;
        }
        let Some(kept) = Kept::decode(saved) else { return };
        let Some(owner) = self.st.units.iter().find(|u| u.kind == UNIT_PLAYER && u.client == Some(client)).map(|u| u.id) else { return };
        self.with_ctx(|ctx| {
            if let Some(eaten) = &kept.eaten {
                ctx.restore_eaten(owner, eaten);
            }
            let first = ctx.st.units.len();
            for demon in &kept.demons {
                ctx.restore_demon(owner, demon, kept.demons.len() as i32);
            }
            for &skill in &kept.summons {
                ctx.restore_summon(owner, i32::from(skill));
            }
            // As the golem's: new for every client's next room update.
            for unit in ctx.st.units[first..].iter_mut().filter(|u| u.kind == UNIT_MONSTER) {
                unit.pending_spawn = true;
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_block_reads_back_as_written() {
        let stats = vec![(6, 0, 768_000), (107, 692, -3)];
        let demon = Demon { class: 1290, boss: -1, kind: 8, name_seed: 77, mods: vec![5, 30], stats: stats.clone() };
        let kept = Kept { demons: vec![demon.clone(), demon], summons: vec![440, 688], eaten: Some(Eaten { level: 9, left: 40, stats }) };
        assert_eq!(Kept::decode(&kept.encode()), Some(kept.clone()));
        assert!(Kept::decode(&kept.encode()[..30]).is_none());
        assert!(Kept::default().encode().is_empty());
    }

    #[test]
    fn a_demons_aura_follows_its_seed_and_level() {
        assert_eq!(demon_aura(0, 1), None);
        assert_eq!(demon_aura(1, 1), Some((532, 1)), "only Thorns has no higher minimum");
        let first = demon_aura(60, 1234).unwrap();
        assert_eq!(demon_aura(60, 1234), Some(first));
        assert!((0..200).map(|seed| demon_aura(60, seed).unwrap().0).collect::<BTreeSet<_>>().len() > 10);
    }
}

/// monai.txt row of the Shadow Warrior.
const SHADOW_WARRIOR: i16 = 105;
/// The delay all skills of a unit share.
const SHARED: i32 = -1;

impl Ctx<'_> {
    fn is_shadow_warrior(&self, unit: UnitId) -> bool {
        self.esr_combat() && self.u(unit).kind == UNIT_MONSTER && self.st.class_rules(unit).ai.ai == SHADOW_WARRIOR
    }

    /// A shadow warrior follows a player's rules (shadow-warrior-fixes): the cooldowns of its skills and the
    /// weapons they need.
    pub(crate) fn shadow_may_use(&mut self, unit: UnitId, skill: i32) -> bool {
        if !self.is_shadow_warrior(unit) {
            return true;
        }
        let armed = self.st.loot.as_ref().is_none_or(|loot| {
            let Some(rule) = loot.data.skill_rules.get(skill as usize) else { return true };
            let items = self.st.combat.summon.equipment.get(&unit).map_or(&[][..], |items| items);
            let class_id = self.u(unit).class_id;
            crate::item::skill_use::Gear { tables: &loot.data.tables, items, class_id, primary: None, skills: &[] }.weapon_requirements(rule, skill)
        });
        if !armed {
            return false;
        }
        let (guid, now) = (self.u(unit).guid, self.now());
        let runs = |ctx: &Self, slot| ctx.st.combat.shadow_cooldowns.get(&(guid, slot)).is_some_and(|&end| now < end);
        if runs(self, skill) {
            return false;
        }
        if !runs(self, SHARED) {
            return true;
        }
        let (row, level) = (self.skill_row(skill), skill_level(self.st, self.u(unit), skill));
        [row.global_delay, row.delay].into_iter().all(|delay| delay < 0 || self.skill_calc_value(unit, delay, skill, level) <= 0)
    }

    /// Start the cooldowns of a skill a shadow warrior just used.
    pub(super) fn start_shadow_delays(&mut self, unit: UnitId, skill: i32, level: i32, row: &SkillRow) {
        if !self.is_shadow_warrior(unit) {
            return;
        }
        let (guid, now) = (self.u(unit).guid, self.now());
        for (slot, delay) in [(SHARED, row.global_delay), (skill, row.delay)] {
            let frames = if delay < 0 { 0 } else { self.skill_calc_value(unit, delay, skill, level) };
            if frames > 0 {
                self.st.combat.shadow_cooldowns.retain(|_, &mut end| now < end);
                self.st.combat.shadow_cooldowns.insert((guid, slot), now + frames as u32);
            }
        }
    }
}
