//! ESR's charging monsters: a charge lasts until it reaches its target or something solid stops it
//! (`d2rloader/config/celestialrayone.charge-pursuit.toml`).

use super::*;
use crate::path::{COLLIDE_DOOR, COLLIDE_PLAYER};

const CHARGE: i32 = 67;
const CHARGING: u32 = 1;
const COLLIDE_UNIT_HERE: u16 = 0x1000;
/// The walking mask of a monster that opens doors.
const DOOR_OPENER: u16 = 0x3401;
/// Steps a path may still take; a charge never uses them up.
const STEPS: u8 = 77;
/// One yard, in subtiles: a charge comes this much closer than a blow needs.
const CLOSER: i32 = 2;

/// Allied monsters no longer stop the path. Players, hirelings and summons do.
fn charge_mask(walking: u16) -> u16 {
    let stepped = if walking == DOOR_OPENER { walking | COLLIDE_DOOR } else { walking };
    (stepped & !COLLIDE_UNIT_HERE) | COLLIDE_PLAYER
}

impl Ctx<'_> {
    /// The charge a monster is in the middle of.
    fn monster_charge(&self, unit: UnitId) -> Option<i32> {
        if !self.esr_combat() || self.u(unit).kind != UNIT_MONSTER || self.u(unit).path.dynamic.is_none() {
            return None;
        }
        let skill = self.st.combat.current_skill.get(&unit).copied()?;
        let charging = self.st.combat.pal.skills.get(&(unit, skill)).is_some_and(|vars| vars.flags & CHARGING != 0);
        (charging && self.skill_row(skill).srvdofunc == CHARGE).then_some(skill)
    }

    /// Swap in the charge's mask. Returns both masks when they differ.
    pub(super) fn enter_charge_mask(&mut self, unit: UnitId) -> Option<(u16, u16)> {
        use crate::path::{PATTERN_BIG_PET, PATTERN_SMALL_PET};
        if !self.esr_combat() || self.u(unit).kind != UNIT_MONSTER {
            return None;
        }
        let path = self.um(unit).path.dynamic.as_mut()?;
        if matches!(path.collision_pattern, PATTERN_SMALL_PET | PATTERN_BIG_PET) {
            return None;
        }
        let walking = path.move_test_mask;
        path.move_test_mask = charge_mask(walking);
        Some((walking, path.move_test_mask))
    }

    pub(super) fn leave_charge_mask(&mut self, unit: UnitId, masks: Option<(u16, u16)>) {
        if let (Some((walking, charging)), Some(path)) = (masks, self.um(unit).path.dynamic.as_mut())
            && path.move_test_mask == charging
        {
            path.move_test_mask = walking;
        }
    }

    /// Prepare one step of a charge: enough steps left, an animation that goes on, and the mask.
    pub(super) fn begin_charge_step(&mut self, unit: UnitId) -> Option<(u16, u16)> {
        self.monster_charge(unit)?;
        let u = self.um(unit);
        if let Some(path) = u.path.dynamic.as_mut() {
            path.dist = path.dist.max(STEPS);
        }
        if let Some(seq) = u.anim.seq.as_ref().filter(|seq| seq.frame_count > 0) {
            let (length, floor) = (seq.frame_count, seq.frame_count + 2 * seq.speed.clamp(0, seq.frame_count));
            let missing = (floor - u.anim.frame_count.max(0)).max(0);
            u.anim.frame_count = u.anim.frame_count.max(0) + (missing + length - 1) / length * length;
        }
        self.enter_charge_mask(unit)
    }

    /// Run the charge this frame, whatever the animation shows, and strike on contact.
    pub(super) fn charge_step(&mut self, unit: UnitId, path_ended: bool) -> bool {
        const NO_TARGET: i32 = 6;
        let Some(skill) = self.monster_charge(unit) else { return false };
        self.mon_periodic_spawn(unit);
        let vars = self.st.combat.pal.skills.get(&(unit, skill)).copied();
        let contact = self.st.combat.current_skill.get(&unit) == Some(&skill)
            && self.u(unit).mode == mon_skill::MODE_SEQUENCE
            && vars.is_some_and(|vars| vars.flags == 0 && vars.params[0] != NO_TARGET);
        let again = path_ended && self.u(unit).anim.action_frame == 4;
        if contact && !again && self.timers.pending(TimerFamily::Monster, unit, EVENT_MODE_CHANGE) == 0 {
            self.mon_periodic_spawn(unit);
        }
        true
    }

    /// The extra reach of a charge's contact test. Touching the target always counts.
    pub(super) fn charge_reach(&self, unit: UnitId, reach: i32) -> i32 {
        if self.monster_charge(unit).is_some() { reach - CLOSER } else { reach }
    }
}
