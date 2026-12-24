//! ESR's Whirlwind: it lasts as long as the button is held and goes where the player aims. The numbers are the mod's
//! settings (`d2rloader/config/celestialrayone.whirlwind.toml`).

use super::skill_bar::sflag;
use super::*;
use crate::item::tables::item_type;

const WHIRLWIND: i32 = 76;
/// Frames without a new aim that end the spin: 120 ms and two frames for the network.
const GRACE: u32 = 5;
/// Frames between two payments of a held spin.
const COST_INTERVAL: u32 = 25;
/// Hits that count as one attack.
const HITS_PER_ATTACK: i32 = 3;
const ATTACK_RATE_WEIGHT: i64 = 50;
const INTERVAL_STRETCH: i64 = 170;
const MIN_FRAMES: i64 = 6;
const RATES: (i64, i64) = (15, 300);

/// A player's running spin.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Spin {
    last_aim: u32,
    next_cost: u32,
    /// The attack counter as this spin last left it, and the hits made with it.
    attack: i32,
    hits: i32,
}

/// The frames between two hits of one weapon.
pub(super) fn hit_interval(marker: i32, animation_speed: i32, attack_rate: i32, ias: i32) -> i32 {
    let rate = 100 + (i64::from(attack_rate) - 100) * ATTACK_RATE_WEIGHT / 100 + i64::from(ias);
    let step = (i64::from(animation_speed) * rate.clamp(RATES.0, RATES.1) / 100).max(1);
    (256 * i64::from(marker) * INTERVAL_STRETCH / (100 * step)).clamp(MIN_FRAMES, i64::from(i32::MAX)) as i32
}

impl Ctx<'_> {
    pub(super) fn spin_started(&mut self, player: UnitId) {
        if self.esr_combat() && self.u(player).kind == UNIT_PLAYER {
            let (now, attack) = (self.now(), self.u(player).stat(cstat::PIERCE_IDX));
            self.st.combat.barb.spins.insert(player, Spin { last_aim: now, next_cost: now + COST_INTERVAL, attack, hits: 0 });
        }
    }

    /// The spin of the player's current skill, while it runs.
    fn spin_skill(&self, player: UnitId) -> Option<i32> {
        self.st.combat.barb.spins.get(&player)?;
        let skill = self.st.combat.current_skill.get(&player).copied()?;
        let running = self.st.combat.barb.skills.get(&(player, skill)).is_some_and(|spin| spin.flags & sflag::MOVE != 0);
        (running && self.skill_row(skill).srvdofunc == WHIRLWIND).then_some(skill)
    }

    /// Walk speed with faster run/walk, slows and haste, as the client starts with.
    pub(super) fn spin_velocity(&self, player: UnitId) -> i32 {
        let walk = self.walk_velocity(player);
        let percent = self.st.combat.human_movement_percent(self.u(player)).filter(|_| self.esr_combat() && self.u(player).kind == UNIT_PLAYER);
        percent.map_or(walk, |percent| walk.wrapping_mul(percent.max(25)) / 100)
    }

    /// Whether the spin ends this frame: a death is due, the button is up, or the cost cannot be paid.
    pub(super) fn spin_over(&mut self, player: UnitId, skill: i32) -> bool {
        let now = self.now();
        let Some(spin) = self.st.combat.barb.spins.get(&player).copied() else { return true };
        if self.u(player).state(STATE_DEATH_DELAY) || now.wrapping_sub(spin.last_aim) > GRACE {
            return true;
        }
        if now < spin.next_cost {
            return false;
        }
        if let Some(spin) = self.st.combat.barb.spins.get_mut(&player) {
            spin.next_cost = now + COST_INTERVAL;
        }
        let (row, level) = (self.skill_row(skill), skill_level(self.st, self.u(player), skill));
        if row.mana == 0 && row.lvlmana == 0 {
            return false;
        }
        if !self.check_mana_for_cast(player, skill, &row, level) {
            return true;
        }
        self.calculate_mana_use(player, skill, level);
        false
    }

    /// A held spin that reached its point turns there until the next aim.
    pub(super) fn held_spin_step(&mut self, player: UnitId, skill: i32) -> bool {
        let over = self.spin_over(player, skill);
        self.advance_barb_path(player, skill);
        let pos = self.u(player).pos;
        self.st.ai.record_player_history(player, pos);
        let flags = &mut self.bskill_mut(player, skill).flags;
        if over { *flags |= sflag::ENDED } else { *flags &= !sflag::ENDED }
        if over {
            self.st.combat.barb.spins.remove(&player);
        }
        over
    }

    /// A new aim of the held button. Returns whether a spin took it.
    fn steer_spin(&mut self, player: UnitId, left: bool, aim: (i32, i32)) -> bool {
        let Some(skill) = self.spin_skill(player) else { return false };
        let hand = if left { &self.st.combat.left_skill } else { &self.st.combat.right_skill };
        if hand.get(&player) != Some(&skill) {
            return false;
        }
        let pos = self.u(player).pos;
        if pos.0.abs_diff(aim.0) > 50 || pos.1.abs_diff(aim.1) > 50 {
            return true;
        }
        let now = self.now();
        if let Some(spin) = self.st.combat.barb.spins.get_mut(&player) {
            spin.last_aim = now;
        }
        let old = self.bskill(player, skill).params;
        let velocity = self.spin_velocity(player);
        let st = &mut *self.st;
        let Some(path) = st.units[player as usize].path.dynamic.as_mut() else { return true };
        let (room, pattern) = (path.room, path.collision_pattern);
        if old[0] != 0 && old[1] != 0 {
            st.map.remove_type(room, old[0], old[1], pattern, crate::path::COLLIDE_PLAYER);
        }
        path.set_target(None);
        path.set_sp1(aim.0 as u16, aim.1 as u16);
        path.move_test_mask = 0xC01;
        path.set_path_type(7);
        let points = super::super::with_dynamic_path(self.st, player, |path, env| path.calculate_path(env, false));
        let st = &mut *self.st;
        let path = st.units[player as usize].path.dynamic.as_mut().expect("checked above");
        path.move_test_mask = 0x401;
        // Without a route, as with an aim inside a wall, the player turns in place.
        let end = if points > 0 {
            path.set_velocities(velocity);
            let [x, y] = path.path_points[(points - 1) as usize];
            (i32::from(x), i32::from(y))
        } else {
            pos
        };
        st.map.add_type(path.room, end.0, end.1, pattern, crate::path::COLLIDE_PLAYER);
        let spin = self.bskill_mut(player, skill);
        (spin.params[0], spin.params[1]) = end;
        spin.flags &= !sflag::ENDED;
        self.um(player).do_update = true;
        true
    }

    /// Every third hit raises the attack counter, which a cast alone raises otherwise.
    pub(super) fn count_spin_hit(&mut self, player: UnitId) {
        let attack = self.u(player).stat(cstat::PIERCE_IDX);
        let Some(spin) = self.st.combat.barb.spins.get_mut(&player) else { return };
        if spin.attack != attack {
            (spin.attack, spin.hits) = (attack, 0);
        }
        spin.hits += 1;
        if spin.hits > HITS_PER_ATTACK {
            (spin.attack, spin.hits) = (attack.wrapping_add(1), 1);
            self.um(player).set(cstat::PIERCE_IDX, attack.wrapping_add(1));
        }
    }

    /// Whether a carried item is a potion.
    fn is_potion(&self, player: UnitId, guid: u32) -> bool {
        self.gear_of(player).is_some_and(|gear| {
            gear.items.iter().any(|item| item.guid == guid && gear.tables.is_a(item.class_id, item_type::POTION))
        })
    }

    /// Whether the item is gold on the ground, close enough to take without a walk.
    fn gold_in_reach(&self, player: UnitId, guid: u32) -> bool {
        let Some(loot) = self.st.loot.as_ref() else { return false };
        let reach = self.st.rules.data_profile().settings().gold_pickup.map_or(4, |pickup| pickup.reach());
        loot.items.iter().any(|ground| {
            let item = &ground.item;
            let from = self.u(player).pos;
            item.guid == guid && item.item_type == item_type::GOLD
                && crate::monster::live::distance_between((from, 2), (item.pos, 1)) <= reach
        })
    }
}

impl crate::monster::live::Area {
    /// Commands that count while the player whirls: a new aim, a potion, gold on the ground. Every other command waits
    /// for the end. Returns whether the command may go on to its own handler.
    pub(crate) fn whirlwind_command(&mut self, client: usize, packet: &[u8]) -> bool {
        use d2_gs::skill_casts::{CastCommand, CastHand, CastTarget};
        let word = |at: usize| packet.get(at..at + 4).map_or(0, |b| u32::from_le_bytes(b.try_into().expect("four bytes")));
        if self.st.combat.barb.spins.is_empty() {
            return false;
        }
        let Some(player) = self.st.units.iter().find(|u| u.client == Some(client)).map(|u| u.id) else { return false };
        self.with_ctx(|ctx| {
            if ctx.spin_skill(player).is_none() {
                return false;
            }
            match packet[0] {
                0x05 | 0x08 | 0x0C | 0x0F if packet.len() == 5 => {
                    if let Some(CastCommand { hand, target: CastTarget::Point { x, y }, .. }) = CastCommand::decode(packet) {
                        ctx.steer_spin(player, hand == CastHand::Left, (i32::from(x), i32::from(y)));
                    }
                    false
                }
                0x20 | 0x26 if packet.len() == 0xD => ctx.is_potion(player, word(1)),
                0x16 if packet.len() == 0xD && word(1) == u32::from(crate::item::pickup::UNIT_ITEM) => ctx.gold_in_reach(player, word(5)),
                _ => false,
            }
        })
    }
}
