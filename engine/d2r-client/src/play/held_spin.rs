//! ESR's Whirlwind follows the cursor while its button is held (`d2rloader/config/celestialrayone.whirlwind.toml`).
//! The server ends a spin that gets no new aim, so the aim is sent every game frame.

use d2_gs::d2gs::Position;
use d2_gs::skill_casts::{CastCommand, CastRepeat, CastTarget};

use super::{Network, mod_packets_bridge};

/// One game frame.
const AIM_MS: u64 = 40;
/// How long the server keeps a spin without a new aim: five frames.
const GRACE_MS: u64 = 200;
/// How long a written spin may wait for the server's state.
const ANSWER_MS: u64 = 1_000;
/// A cursor this close to the hero keeps the last heading, with the next point this far ahead.
const NEAR: f32 = 3.;
const RUNWAY: f32 = 8.;
/// The server refuses aims more than 50 subtiles away.
const FARTHEST: f32 = 40.;

#[derive(Debug, Default)]
pub(super) struct HeldSpin {
    active: bool,
    /// The server's spin state was on.
    seen: bool,
    started: u64,
    last_aim: u64,
    next_send: u64,
    heading: Option<[f32; 2]>,
    cursor: Option<Position>,
}

impl HeldSpin {
    fn start(hero: [f32; 2], aim: Position, now: u64) -> Self {
        let mut spin = Self { active: true, started: now, last_aim: now, next_send: now + AIM_MS, ..Self::default() };
        let (dx, dy) = (f32::from(aim.x) - hero[0], f32::from(aim.y) - hero[1]);
        let length = dx.hypot(dy);
        spin.heading = (length > 1. / 256.).then(|| [dx / length, dy / length]);
        spin
    }

    /// Whether the spin still runs. A state that went out, or never came, ends it.
    fn runs(&mut self, state: Option<bool>, now: u64) -> bool {
        self.seen |= state == Some(true);
        self.active &= if self.seen { state == Some(true) } else { now <= self.started + ANSWER_MS };
        self.active
    }

    /// The point to spin to from `hero`, with the cursor at `self.cursor`.
    fn target(&mut self, hero: [f32; 2]) -> Position {
        let hero = hero.map(f32::round);
        let mut length = RUNWAY;
        if let Some(cursor) = self.cursor {
            let (dx, dy) = (f32::from(cursor.x) - hero[0], f32::from(cursor.y) - hero[1]);
            let away = dx.hypot(dy);
            if away > NEAR {
                self.heading = Some([dx / away, dy / away]);
                length = away.min(FARTHEST);
            }
        }
        let [x, y] = self.heading.map_or(hero, |h| [hero[0] + h[0] * length, hero[1] + h[1] * length]);
        Position { x: x.round().clamp(1., 65_535.) as u16, y: y.round().clamp(1., 65_535.) as u16 }
    }
}

impl Network {
    /// A written spin begins to follow the cursor.
    pub(super) fn held_spin_written(&mut self, skill: u16, target: CastTarget, now: u64) {
        if !crate::casts::steered_spin(skill) {
            return;
        }
        let aim = match target {
            CastTarget::Point { x, y } => Some(Position { x, y }),
            CastTarget::Unit { unit_id, .. } => self.whirlwind_unit_aim(unit_id, now, false),
            _ => None,
        };
        let hero = self.movement.predicted(now).or(self.world.position.map(|p| [f32::from(p.x), f32::from(p.y)]));
        if let (Some(aim), Some(hero)) = (aim, hero) {
            self.held_spin = HeldSpin::start(hero, aim, now);
        }
    }

    /// One tick of the held button of a running spin. Returns false when no spin runs, so the button may cast again.
    pub(super) fn steer_held_spin(&mut self, gesture: crate::casts::PointerHoldGesture, now: u64) -> bool {
        if !self.held_spin.runs(self.world.resistance.player_state(super::remote_whirlwind::WHIRLWIND_STATE), now) {
            return false;
        }
        self.held_spin.last_aim = now;
        if let Some(ground) = self.cast_feed.as_ref().and_then(|feed| feed.take_fire_bolt_aim(gesture)).and_then(|press| press.ground) {
            self.held_spin.cursor = Some(ground);
        }
        if now < self.held_spin.next_send {
            return true;
        }
        let (Some(player), Some(class), Some(position)) = (self.world.player_id, self.world.hud.class, self.world.position) else { return true };
        self.held_spin.next_send = now + AIM_MS;
        let hero = self.movement.predicted(now).unwrap_or([f32::from(position.x), f32::from(position.y)]);
        let target = self.held_spin.target(hero);
        let command = CastCommand {
            hand: gesture.kind.hand(), repeat: CastRepeat::Press, stand: false,
            target: CastTarget::Point { x: target.x, y: target.y },
        };
        match mod_packets_bridge::send_cast_hooked(&mut self.session, player, &command) {
            // A route that cannot be drawn leaves the hero to the server's own positions.
            Ok(true) => _ = self.movement.steer_whirlwind(target, class, Some(player), Some(position), now),
            Ok(false) => {}
            Err(e) => eprintln!("casts: could not steer the spin: {e}"),
        }
        true
    }

    /// Without the button the drawn spin stops when the server's does.
    pub(super) fn held_spin_released(&mut self, now: u64) {
        if self.held_spin.active && now > self.held_spin.last_aim + GRACE_MS {
            self.held_spin.active = false;
            self.movement.stop_whirlwind(now);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HERO: [f32; 2] = [100., 100.];

    #[test]
    fn a_spin_follows_the_cursor_and_keeps_its_heading_close_by() {
        let mut spin = HeldSpin::start(HERO, Position { x: 100, y: 90 }, 0);
        assert_eq!(spin.target(HERO), Position { x: 100, y: 92 }, "no cursor yet: on in the cast's direction");
        spin.cursor = Some(Position { x: 110, y: 100 });
        assert_eq!(spin.target(HERO), Position { x: 110, y: 100 });
        spin.cursor = Some(Position { x: 102, y: 101 });
        assert_eq!(spin.target(HERO), Position { x: 108, y: 100 }, "a near cursor changes nothing");
        spin.cursor = Some(Position { x: 100, y: 190 });
        assert_eq!(spin.target(HERO), Position { x: 100, y: 140 }, "never farther than the server accepts");
    }

    #[test]
    fn a_spin_ends_with_the_servers_state() {
        let mut spin = HeldSpin::start(HERO, Position { x: 100, y: 90 }, 0);
        assert!(spin.runs(Some(false), 100), "the server has not answered yet");
        assert!(spin.runs(Some(true), 200) && spin.runs(Some(true), 60_000));
        assert!(!spin.runs(Some(false), 60_040) && !spin.runs(Some(true), 60_080), "the next spin needs its own cast");
        let mut refused = HeldSpin::start(HERO, Position { x: 100, y: 90 }, 0);
        assert!(!refused.runs(None, ANSWER_MS + 1));
    }
}
