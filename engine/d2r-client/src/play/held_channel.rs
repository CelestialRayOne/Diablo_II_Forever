//! A skill with skills.txt `repeat` goes on while its button is held. The server ends the channel 20 frames after
//! the last command, so the held command is sent every game frame.

use super::Network;
use crate::casts::{ActiveFireBoltHold, FireBoltCadence, HELD_FALLBACK_MS, HELD_FRAME_MS, HeldStep, PointerDispatch};

impl Network {
    /// Keep the held channel aimed. False when the held skill is no channel.
    pub(super) fn hold_channel(&mut self, hold: &mut ActiveFireBoltHold, now: u64) -> bool {
        let kind = hold.gesture.kind;
        if !self.casts.repeat(kind.skill()) {
            self.release_channel();
            return false;
        }
        if !hold.cadence.due(now) {
            return true;
        }
        hold.cadence = FireBoltCadence::after_send(now, HELD_FRAME_MS);
        let Some(press) = self.cast_feed.as_ref().and_then(|feed| feed.take_fire_bolt_aim(hold.gesture)) else { return true };
        let PointerDispatch::Cast(aim) = press.route_hold_repeat_for_world(hold.gesture, &self.pointer, &self.world, false) else {
            return true;
        };
        self.channelling = true;
        if !self.cast_held(HeldStep::Hold { hand: kind.hand(), aim: Some(aim), stand: press.stand, busy: false }, now) {
            hold.cadence = FireBoltCadence::after_send(now, HELD_FALLBACK_MS);
        }
        true
    }

    pub(super) fn release_channel(&mut self) {
        if std::mem::take(&mut self.channelling) {
            self.casts.held_end();
            if let Some(feed) = &self.cast_feed {
                feed.set_held(None);
            }
        }
    }
}
