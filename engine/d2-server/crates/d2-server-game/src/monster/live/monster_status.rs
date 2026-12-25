//! Native status follows each client's monster assignments. Finish the room changes and
//! equipment sync before reading stats, even when the initial reveal preceded the player.

use crate::stat_key::StatKey;
use super::*;
use d2_gs::d2r::{Event as NativeEvent, MonsterDetails, SheetHands};
use std::io;

const STAT_ITEM_FASTERATTACKRATE: u32 = 93;
const STAT_ITEM_FASTERCASTRATE: u32 = 105;
/// Life changes with every hit. The bar reads it a few times a second.
const DETAILS_FRAMES: u32 = 5;
const AURA_ENCHANTED: u8 = 30;

#[derive(Default)]
pub(super) struct View {
    pub(super) player: Option<UnitId>,
    assigned: BTreeMap<u32, Assignment>,
    hands: Option<SheetHands>,
}

struct Assignment {
    slot: usize,
    sent: Option<(u8, u8)>,
    sent_speeds: Option<(u8, u8)>,
    details: Option<MonsterDetails>,
    details_frame: u32,
}

fn base_plus_item_stat(unit: &Unit, id: u32) -> i32 {
    let base = unit.base_stats().get(&StatKey::from(id)).copied().unwrap_or(0);
    let item = unit.item_stats.get(&StatKey::from(id)).copied().unwrap_or(0);
    base.wrapping_add(item)
}

fn diminished_positive(index: usize, value: i32) -> i32 {
    if value > 0 { anim::diminished(index, value) } else { 0 }
}

/// Base hireling animation speeds (base + equipped items, excluding temporary buffs/debuffs):
/// `(attack_speed, cast_speed)`. `cast_speed` is calculated only for Act III Iron Wolf hirelings
/// (`100 + diminished(fcr)`, clamped to `100..=175`) and is always `0` for all other hireling types.
pub(super) fn hireling_base_speeds(unit: &Unit) -> (u8, u8) {
    let attack_rate = base_plus_item_stat(unit, stat::ATTACKRATE);
    let ias = base_plus_item_stat(unit, STAT_ITEM_FASTERATTACKRATE);
    let attack_speed = attack_rate
        .wrapping_add(diminished_positive(0, ias))
        .clamp(0, 255) as u8;
    let cast_speed = if unit.class_id == crate::item::hireling::merc_class::IRON_WOLF {
        let fcr = base_plus_item_stat(unit, STAT_ITEM_FASTERCASTRATE);
        100i32
            .wrapping_add(diminished_positive(2, fcr))
            .clamp(100, 175) as u8
    } else {
        0
    };
    (attack_speed, cast_speed)
}

/// The numbers ESR shows over a monster.
fn monster_details(ctx: &mut Ctx<'_>, player: UnitId, monster: UnitId) -> MonsterDetails {
    let ally = ctx.stat_rules(monster).class.align == 1;
    let (mut defense, mut hits_you, mut block) = (0, 0, 0);
    if !ally {
        defense = hit::attack_numbers(ctx, player, monster, 0, false).1;
        let rules = ctx.stat_rules(monster);
        let own = level_scaled(rules, rules.multiplayer, ctx.u(monster).stat(stat::LEVEL), 8).th;
        let (rating, armor) = hit::attack_numbers(ctx, monster, player, own, false);
        hits_you = ctx.esr_hit_chance(monster, player, rating, armor).unwrap_or(0);
        let expansion = i32::from(ctx.st.rules.expansion);
        block = HitHost::block_rate(ctx, player, expansion);
        if block <= 0 && ctx.weapon_block_stance(player) {
            block = ctx.ass_passive_weapon_block(player);
        }
    }
    let ctx = &*ctx;
    let unit = ctx.u(monster);
    // A player cannot hit an ally, so what he takes off resistances does not count there.
    let hitter = if ally { monster } else { player };
    let mut auras: Vec<(u16, u8)> = Vec::new();
    if ctx.st.combat.summon.umods.get(&unit.id).is_some_and(|mods| mods.contains(&AURA_ENCHANTED)) {
        let chosen = ctx.st.combat.right_skill.get(&unit.id).map(|&skill| (skill, super::combat::skill_level(ctx.st, unit, skill)));
        let worn = unit.item_stats.range(StatKey::layers(combat::aura::STAT_ITEM_AURA)).map(|(key, &level)| (key.layer() as i32, level));
        for (skill, level) in chosen.into_iter().chain(worn).filter(|&(skill, level)| skill > 0 && level > 0) {
            let Ok(skill) = u16::try_from(skill) else { continue };
            if auras.len() < 4 && !auras.iter().any(|&(known, _)| known == skill) {
                auras.push((skill, level.min(255) as u8));
            }
        }
    }
    MonsterDetails {
        unit_id: unit.guid,
        life: [stat::HITPOINTS, stat::MAXHP].map(|id| unit.stat(id) as u32 >> 8),
        resistances: defense::monster_resistances(ctx, hitter, unit.id).map(|value| value.clamp(-32_000, 32_000) as i16),
        defense: defense.max(0) as u32,
        hits_you: hits_you.clamp(0, 100) as u8,
        block: block.clamp(0, 100) as u8,
        auras,
    }
}

fn is_owned_hireling(ctx: &Ctx<'_>, unit: &Unit) -> bool {
    if !ctx.is_hireling(unit.id) {
        return false;
    }
    let Some(ai) = unit.ai.as_ref() else { return false };
    if ai.ai.owner_ex_guid == super::ai::NO_OWNER || ai.ai.owner_ex_type != UNIT_PLAYER {
        return false;
    }
    ctx.st
        .units
        .iter()
        .find(|u| {
            u.kind == UNIT_PLAYER
                && u.guid == ai.ai.owner_ex_guid
                && !ctx.st.combat.summon.freed.contains(&u.id)
        })
        .is_some_and(|owner| {
            ctx.st.combat.summon.owners_pet_type(owner.id, unit.guid)
                == super::combat::merc_load::PETTYPE_HIREABLE as i32
        })
}

impl View {
    pub(super) fn assign(&mut self, slot: usize, guid: u32) {
        // A fresh assignment replaces even an identical snapshot under a reused GUID.
        self.assigned.insert(guid, Assignment { slot, sent: None, sent_speeds: None, details: None, details_frame: 0 });
    }

    fn sync(&mut self, ctx: &mut Ctx<'_>, index: usize, client: &mut Client) -> io::Result<()> {
        self.assigned.retain(|&guid, assignment| {
            let Some(unit) = ctx.st.units.get(assignment.slot) else { return false };
            unit.kind == UNIT_MONSTER
                && unit.guid == guid
                && unit.known_in_room(index)
                && unit.room.is_some_and(|room| client.room == Some(room) || client.adjacent_rooms.contains(&room))
        });
        let Some(player) = self.player else { return Ok(()) };
        if client.connection_state != STATE_IN_GAME || client.unit.is_none() || client.room.is_none() {
            return Ok(());
        }
        if ctx.esr_combat() && (self.hands.is_none() || ctx.st.frame as u32 % DETAILS_FRAMES == 0) {
            let hands = ctx.sheet_hands(player);
            if self.hands.replace(hands) != Some(hands) {
                client.queue_packet(&NativeEvent::SheetHands(hands).encode()?);
            }
        }
        // Observer equipment and passives can change while the monster has no update link.
        for (&unit_id, assignment) in &mut self.assigned {
            let unit = &ctx.st.units[assignment.slot];
            let level = unit.stat(stat::LEVEL);
            let level = u8::try_from(level)
                .map_err(|_| io::Error::other(format!("monster {unit_id} level {level} outside u8")))?;
            let immunities = defense::monster_immunities(ctx, player, unit.id);
            if assignment.sent != Some((level, immunities)) {
                let packet = NativeEvent::MonsterStatus { unit_id, level, immunities }.encode()?;
                client.queue_packet(&packet);
                assignment.sent = Some((level, immunities));
            }
            let frame = ctx.st.frame as u32;
            if ctx.esr_combat() && (assignment.details.is_none() || frame.wrapping_sub(assignment.details_frame) >= DETAILS_FRAMES) {
                let details = monster_details(ctx, player, unit.id);
                if assignment.details.as_ref() != Some(&details) {
                    client.queue_packet(&NativeEvent::MonsterDetails(details.clone()).encode()?);
                    assignment.details = Some(details);
                }
                assignment.details_frame = frame;
            }
            let unit = &ctx.st.units[assignment.slot];
            if is_owned_hireling(ctx, unit) {
                let speeds @ (attack_speed, cast_speed) = hireling_base_speeds(unit);
                if assignment.sent_speeds != Some(speeds) {
                    let packet = NativeEvent::HirelingSpeeds { unit_id, attack_speed, cast_speed }.encode()?;
                    client.queue_packet(&packet);
                    assignment.sent_speeds = Some(speeds);
                }
            }
        }
        Ok(())
    }
}

impl Area {
    pub(crate) fn sync_monster_statuses(&mut self, game: &mut Game) -> io::Result<()> {
        if !self.st.rules.uses_d2r34_rules() {
            return Ok(());
        }
        let mut views = std::mem::take(&mut self.st.monster_views);
        let result = self.with_ctx(|ctx| {
            for (&index, view) in &mut views {
                view.sync(ctx, index, &mut game.clients[index])?;
            }
            Ok(())
        });
        self.st.monster_views = views;
        result
    }
}

#[cfg(test)]
#[path = "monster_status_tests.rs"]
mod tests;
