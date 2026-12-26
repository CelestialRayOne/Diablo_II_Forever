//! Native Warlock fire skills. The server missile slots are inputs to the cast
//! handlers. None of these casts fires a separate primary projectile.

use super::*;
use crate::monster::defense::stat::FIRERESIST;
use skill_sor::missile_args;

pub(super) const RING: i32 = 394;
pub(super) const WAVE: i32 = 398;
pub(super) const APOCALYPSE: i32 = 401;

const RING_SHOT: usize = 689;
const PENTAGRAM: usize = 722;
const UNVEIL: i32 = 42;
const FRONT: i32 = 38;

pub(super) fn handles_cast(skill: i32, func: i32) -> bool {
    matches!((skill, func), (RING, 154) | (_, 156) | (APOCALYPSE, 123))
}

/// Do 42 spreads a wall of missiles that run do 38.
pub(super) fn wave_handler(row: &MissileRow) -> bool {
    row.native && matches!(row.srv_do_func, UNVEIL | FRONT)
}

pub(super) fn ring_missile(flight: &Flight, fixed: &FixedRows, row: &MissileRow) -> bool {
    fixed.base_skill(flight.skill) == RING && fixed.base_missile(flight.missile) == RING_SHOT && row.srv_dmg_func == 17
}

pub(super) fn apocalypse_timer(flight: &Flight, fixed: &FixedRows, row: &MissileRow) -> bool {
    fixed.base_skill(flight.skill) == APOCALYPSE && fixed.base_missile(flight.missile) == PENTAGRAM && row.srv_hit_func == 23 && row.hit_par1 == 163
}

/// The wall maker keeps the number of segments of a side in four bits.
const WIDEST: i32 = 15;
const WAVE_BLOCK: u16 = 5;

/// How long the fires of segment `index` burn (0x1403bf44c): the outer half of a wide wall loses up to `taper` frames.
fn wave_fire_frames(range: i32, taper: i32, width: i32, index: i32) -> i32 {
    if index == 0 {
        return range.max(0);
    }
    let half = width / 2;
    let inside = half - ((index + 1) / 2).min(half);
    (range - (taper.abs() - inside.min(taper.abs())) * taper.signum()).max(0)
}

/// The table at 0x142381de0.
fn lingers(frame: i32, index: i32) -> bool {
    matches!((frame % 9, (frame + index) % 9), (1, 1) | (2, 8) | (4, 2) | (6, 5))
}

fn ring_count(count: i32) -> usize {
    (count.clamp(1, 64) as usize).next_power_of_two()
}

impl Ctx<'_> {
    /// Skill ownership, including charges and item grants, is checked by the
    /// caller. Delayed skills retain their cast level after a weapon switch.
    fn fire_caster(&self, caster: UnitId) -> bool {
        missile_owner(self.st, caster).and_then(|u| u.room)
            .is_some_and(|room| !self.st.map.room_in_town(Some(room as usize)))
            && !self.mode_zero_death(caster)
    }

    pub(super) fn cast_fire_skill(&mut self, caster: UnitId, skill: i32, level: i32) -> bool {
        if level <= 0 || !self.st.rules.runs_d2r_added_content() || !self.fire_caster(caster) {
            return false;
        }
        let row = self.skill_row(skill);
        let id = self.charge_up_missile(caster, skill);
        let Some(missile) = self.missile_row(id as usize) else { return false };
        let at = self.u(caster).pos;
        let ok = match (self.base_skill(skill), self.base_missile(id as usize)) {
            (RING, RING_SHOT) if missile.srv_hit_func == 1 && missile.srv_dmg_func == 17 => {
                let count = ring_count(self.skill_calc_value(caster, row.calc[1], skill, level));
                let mut launched = false;
                for i in (0..64).step_by(64 / count) {
                    let aim = (at.0 + missile_fns::SPREAD_X[i], at.1 + missile_fns::SPREAD_Y[i]);
                    let args = missile_args(id, skill, level, Some(at), aim);
                    launched |= self.creating_missile(caster, &args).is_some();
                }
                launched
            }
            _ if row.srvdofunc == 156 && missile.srv_do_func == UNVEIL && missile.sub_missile[0] >= 0 => {
                let aim = self.target_or_cursor(caster);
                if aim == at || aim.0 == 0 || aim.1 == 0 {
                    return false;
                }
                let width = self.skill_calc_value(caster, row.calc[0], skill, level);
                let delay = self.skill_calc_value(caster, row.calc[1], skill, level);
                let args = missile_args(id, skill, level, Some(at), aim);
                let Some(guid) = self.creating_missile(caster, &args) else { return false };
                if let Some(f) = self.st.combat.flights.get_mut(&guid) {
                    f.target_xy = (width, delay);
                }
                true
            }
            (APOCALYPSE, PENTAGRAM) if missile.srv_hit_func == 23 && missile.hit_par1 == 163 => {
                let Some(aim) = self.check_missile_collision(caster, id) else { return false };
                !self.in_town_near(caster, aim) && self.create_missile_at_target(caster, id, skill, level, aim).is_some()
            }
            _ => false,
        };
        if ok {
            self.st.combat.do_done.insert(caster);
        }
        ok
    }

    /// Hit 1 resolves the area roll itself, so the frame-dependent damage
    /// calculation belongs here, before each victim's defenses.
    pub(super) fn ring_explosion(&mut self, guid: u32, mut flight: Flight, row: &MissileRow) -> u32 {
        let owner = flight.owner;
        if !self.missile_owner_present(owner) {
            return 1;
        }
        let frame = Self::elapsed(&flight);
        let mut damage = self.calculate_elemental_damage(&mut flight, row);
        let pct = self.eval_missile_frame_calc(owner, Some(&mut flight.seed), row.dmg_calc1, row, flight.level, frame);
        damage.fire = apply_percent(damage.fire, pct, 100);
        damage.hit_flags |= row.hit_flags as i32;
        damage.result_flags |= row.result_flags as u16;
        let radius = if row.hit_par1 > 0 {
            row.hit_par1
        } else {
            self.skill_calc_value(owner, self.skill_row(self.fixed(RING)).calc[0], self.fixed(RING), flight.level).max(1)
        };
        self.apply_area_effect(owner, cell(flight.fixed), radius, 0x8583, false, |ctx, target| {
            if row.next_hit && !ctx.mark_recent_hit(flight.cast, target, row.next_delay) {
                return false;
            }
            ctx.apply_damage_to_target(owner, target, &mut damage.clone());
            true
        });
        if let Some(f) = self.st.combat.flights.get_mut(&guid) {
            f.seed = flight.seed;
        }
        1
    }

    /// Do 42 (0x1404550f0) extends the wall on both sides, each up to the first blocked cell. Every segment
    /// waits for the skill's delay, which its range pays for, and then moves.
    pub(super) fn wave_step(&mut self, guid: u32, flight: &Flight, row: &MissileRow) -> bool {
        let at = cell(flight.fixed);
        if !self.missile_owner_present(flight.owner) {
            self.retire(guid, at, Retire::Expired);
            return true;
        }
        if row.srv_do_func == FRONT {
            if Self::elapsed(flight) < flight.target_xy.0 {
                return self.wave_waits(guid, flight, at);
            }
            if flight.moved && Self::elapsed(flight) >= flight.target_xy.0 + row.activate {
                self.wave_fire(flight, row, at);
            }
            return false;
        }
        let (width, delay) = (flight.target_xy.0.min(WIDEST), flight.target_xy.1);
        let (period, step) = (row.param[0].max(1), row.param[1].max(1));
        let frame = Self::elapsed(flight);
        let Some(front) = self.missile_row(row.sub_missile[0] as usize).filter(|_| width >= 0) else {
            self.retire(guid, at, Retire::Expired);
            return true;
        };
        if frame % period == 0 {
            let start = (frame / period).saturating_mul(step);
            let end = start.saturating_add(step).min(width);
            let (dx, dy) = (flight.sp1.0 - at.0, flight.sp1.1 - at.1);
            let (mut sx, mut sy) = (dx, dy);
            skill_cast::normalize_direction_perp(&mut sx, &mut sy);
            let place = |offset: i32| (at.0 + offset * sx, at.1 + offset * sy);
            let open = |offset: i32| self.st.map.block_all_width(flight.room, place(offset).0, place(offset).1, front.size, WAVE_BLOCK) == 0;
            if !open(0) {
                return self.wave_waits(guid, flight, at);
            }
            let reach = [1, -1].map(|side| (1..=end).take_while(|&distance| open(side * distance)).last().unwrap_or(0));
            let fire = self.missile_row(front.sub_missile[0] as usize);
            let range = fire.map_or(0, |fire| self.missile_range(flight, &fire));
            let center = (frame == 0).then_some((0, 0));
            // Odd numbers are on one side, even ones on the other.
            let sides = (start + 1..=end).flat_map(|distance| [(2 * distance - 1, distance), (2 * distance, -distance)]);
            for (index, offset) in center.into_iter().chain(sides) {
                if offset > reach[0] || -offset > reach[1] {
                    continue;
                }
                let origin = place(offset);
                let args = missile_args(row.sub_missile[0], flight.skill, flight.level, Some(origin), (origin.0 + dx, origin.1 + dy));
                if let Some(child) = self.creating_missile(flight.owner, &args)
                    && let Some(f) = self.st.combat.flights.get_mut(&child)
                {
                    f.target_xy = (delay, index | wave_fire_frames(range, front.param[0], width, index) << 8);
                }
            }
            if end == width {
                self.retire(guid, at, Retire::Expired);
                return true;
            }
        }
        self.wave_waits(guid, flight, at)
    }

    fn missile_range(&mut self, parent: &Flight, row: &MissileRow) -> i32 {
        match row.range_calc {
            Some(calc) => self.eval_missile_calc(parent.owner, None, calc, row, parent.level),
            None => row.range + row.lev_range * parent.level,
        }
    }

    fn wave_waits(&mut self, guid: u32, flight: &Flight, at: (i32, i32)) -> bool {
        if flight.remaining <= 1 {
            self.retire(guid, at, Retire::Expired);
        } else if let Some(f) = self.st.combat.flights.get_mut(&guid) {
            f.remaining -= 1;
        }
        true
    }

    /// Do 38 (0x140455290) leaves the first submissile on every new cell and the second one, which stays longer, on
    /// a few cells of each 9 by 9.
    fn wave_fire(&mut self, flight: &Flight, row: &MissileRow, at: (i32, i32)) {
        let (index, frames) = (flight.target_xy.1 & 0xff, flight.target_xy.1 >> 8);
        if row.sub_missile[0] >= 0 {
            let mut args = missile_args(row.sub_missile[0], flight.skill, flight.level, Some(at), at);
            args.frames = (frames > 0).then_some(frames);
            self.creating_missile(flight.owner, &args);
        }
        let id = row.sub_missile[1];
        let Some(fire) = self.missile_row(id as usize) else { return };
        let frame = Self::elapsed(flight) - row.activate;
        if !lingers(frame, index) {
            return;
        }
        let range = self.missile_range(flight, &fire);
        let mut args = missile_args(id, flight.skill, flight.level, Some(at), at);
        args.frames = Some(range.saturating_add(row.param[1]));
        self.creating_missile(flight.owner, &args);
    }

    /// Hit 23 dispatches do 163 at the fixed pentagram, independent of the
    /// caster's current target. The fire penalty belongs to this hit alone.
    pub(super) fn apocalypse_impact(&mut self, flight: &Flight) {
        let owner = flight.owner;
        if flight.missile != self.fixed_missile(PENTAGRAM) || !self.fire_caster(owner) {
            return;
        }
        let row = self.skill_row(self.fixed(APOCALYPSE));
        if row.auratargetstate <= 0 || row.aurastat[0] != FIRERESIST as i32 {
            return;
        }
        let penalty = self.skill_calc_value(owner, row.aurastatcalc[0], self.fixed(APOCALYPSE), flight.level);
        let mut shot = flight.clone();
        let mut damage = self.missile_set_damage(&mut shot, None);
        damage.result_flags = 1 | row.result_flags as u16;
        damage.hit_flags |= row.hit_flags;
        self.apply_area_effect(owner, cell(flight.fixed), flight.radius, row.aurafilter as u32, false, |ctx, target| {
            // A real negative stat list keeps the original immunity visible
            // to Sunder, which runs before ordinary attacker pierce.
            let value = ctx.clamp_resist_penalty(target, row.aurastat[0], penalty);
            let mut list = StatList::new(0, 0, ctx.u(owner).kind, ctx.u(owner).guid);
            list.state = row.auratargetstate as u32;
            list.skill = ctx.fixed(APOCALYPSE) as u32;
            list.skill_level = flight.level;
            list.set_stat(FIRERESIST, value, 0);
            ctx.um(target).states.attach(list.clone());
            ctx.apply_damage_to_target(owner, target, &mut damage.clone());
            if let Some(index) = ctx.u(target).states.lists.iter().rposition(|l| *l == list) {
                ctx.um(target).states.lists.remove(index);
            }
            if row.srvoverlay > 0 {
                ctx.set_unit_overlay(target, row.srvoverlay);
            }
            true
        });
    }
}

#[test]
fn ring_count_is_a_bounded_power_of_two() {
    assert_eq!([0, 1, 3, 16, 17, 63, 65].map(ring_count), [1, 1, 4, 16, 32, 64, 64]);
}

#[test]
fn a_wave_burns_shorter_at_its_ends_and_lingers_in_a_pattern() {
    // A side of eight segments: the outer four lose the one frame.
    assert_eq!([0, 1, 6, 7, 8, 15, 16].map(|index| wave_fire_frames(7, 1, 8, index)), [7, 7, 7, 6, 6, 6, 6]);
    assert_eq!([1, 2, 3, 4, 5].map(|index| wave_fire_frames(7, 3, 8, index)), [7, 7, 6, 6, 5]);
    // Four of 81 cells.
    assert_eq!((0..9).flat_map(|frame| (0..9).map(move |index| (frame, index))).filter(|&(frame, index)| lingers(frame, index)).count(), 4);
    assert!(lingers(1, 0) && lingers(11, 6) && !lingers(0, 0));
}

#[cfg(test)]
mod class_gate_tests {
    use super::*;
    use crate::RuntimeProfile;
    use crate::monster::live_tests::kill_award_area;

    fn combat() -> CombatRules {
        let constant = |v: i16| [vec![8u8], v.to_le_bytes().to_vec(), vec![0]].concat();
        let blank = SkillRow { native: true, srvmissile: [-1; 4], calc: [-1; 10], delay: -1, global_delay: -1, ..Default::default() };
        let mut skills = vec![blank; RING as usize + 1];
        skills[RING as usize].srvdofunc = 154;
        skills[RING as usize].srvmissile[1] = RING_SHOT as i32;
        skills[RING as usize].calc[1] = 0;
        let row = MissileRow { native: true, range: 20, vel: 24, size: 1, srv_hit_func: 1, srv_dmg_func: 17, ..Default::default() };
        CombatRules { skills: skills.into(), skill_code: constant(16).into(), missiles: vec![row; RING_SHOT + 1], ..Default::default() }
    }

    fn ring_flights(profile: RuntimeProfile) -> usize {
        let mut area = kill_award_area();
        area.st.rules.runtime_profile = profile;
        area.st.combat.rules = Some(combat());
        area.st.combat.game_seed.set(Seed::from_initial(7));
        area.with_ctx(|ctx| ctx.cast_fire_skill(0, RING, 1));
        area.st.combat.flights.len()
    }

    #[test]
    fn ring_of_fire_follows_added_content_not_the_d2r34_mechanics() {
        assert_eq!(ring_flights(RuntimeProfile::d2r34_vanilla()), 16);
        assert_eq!(ring_flights(RuntimeProfile::d2r34_classic_113c()), 16);
        assert_eq!(ring_flights(RuntimeProfile::legacy_114d()), 0);
    }
}
