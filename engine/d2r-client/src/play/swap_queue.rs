//! ESR's weapon-swap-queue: a Swap Weapons press made while the hero is busy waits for the end of the animation. One
//! swap waits at most, held attack buttons pause for it, and it is dropped when the weapon set changed meanwhile.

use super::Network;
use crate::play::movement::LifeState;
use d2_gs::ui_commands::{ActiveWeaponSet, UiCommand};

const LIFETIME_MS: u64 = 3_000;
const CONFIRM_MS: u64 = 1_500;
const RESEND_MS: u64 = 80;

#[derive(Clone, Copy, Debug)]
struct Swap {
    /// The set of the press.
    from: ActiveWeaponSet,
    pressed: u64,
    /// The first and the last request.
    sent: Option<(u64, u64)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Wait,
    Ask(ActiveWeaponSet),
    /// The server turned the request down: its copy of the animation can end later than ours.
    AskAgain(ActiveWeaponSet),
}

#[derive(Debug, Default)]
pub(super) struct SwapQueue(Option<Swap>);

pub(crate) fn on() -> bool {
    crate::native_profile::data_profile().settings().plugin("weapon-swap-queue", "weapon-swap-queue").is_some()
}

fn other(set: ActiveWeaponSet) -> ActiveWeaponSet {
    match set {
        ActiveWeaponSet::First => ActiveWeaponSet::Second,
        ActiveWeaponSet::Second => ActiveWeaponSet::First,
    }
}

impl SwapQueue {
    fn press(&mut self, from: ActiveWeaponSet, now: u64) {
        self.0.get_or_insert(Swap { from, pressed: now, sent: None });
    }

    pub(super) fn waits(&self) -> bool {
        self.0.is_some()
    }

    fn step(&mut self, set: Option<ActiveWeaponSet>, alive: bool, busy: bool, now: u64) -> Step {
        let Some(swap) = &mut self.0 else { return Step::Wait };
        let late = match swap.sent {
            None => now.saturating_sub(swap.pressed) > LIFETIME_MS,
            Some((first, _)) => now.saturating_sub(first) > CONFIRM_MS,
        };
        if !alive || set != Some(swap.from) || late {
            self.0 = None;
            return Step::Wait;
        }
        match &mut swap.sent {
            None if !busy => {
                swap.sent = Some((now, now));
                Step::Ask(other(swap.from))
            }
            Some((_, last)) if now.saturating_sub(*last) >= RESEND_MS => {
                *last = now;
                Step::AskAgain(swap.from)
            }
            _ => Step::Wait,
        }
    }
}

impl Network {
    pub(super) fn press_weapon_swap(&mut self, to: ActiveWeaponSet, now: u64) {
        if let Some(from) = self.ui.weapon_set().filter(|&from| from != to) {
            self.swap_queue.press(from, now);
            self.tick_swap_queue(now);
        }
    }

    pub(super) fn tick_swap_queue(&mut self, now: u64) {
        if !self.swap_queue.waits() {
            return;
        }
        let asked = self.ui.pending() == Some(UiCommand::SwapWeaponSets);
        let busy = now < self.cast_lock_until
            || self.movement.spinning()
            || self.inventory.busy()
            || self.belt.busy()
            || (self.ui.pending().is_some() && !asked);
        let alive = self.movement.life == LifeState::Alive;
        match self.swap_queue.step(self.ui.weapon_set(), alive, busy, now) {
            Step::Ask(to) => {
                self.ui.set_item_transfer_pending(false);
                match self.ui.swap_to(to, now) {
                    Ok(Some(command)) => self.send_ui(command),
                    Ok(None) => {}
                    Err(why) => {
                        eprintln!("ui: weapon swap not sent: {why:?}");
                        self.swap_queue.0 = None;
                    }
                }
            }
            // This one names the set it starts from, so it cannot swap back if the first was only slow.
            Step::AskAgain(from) => {
                let command = format!("/swap {}", u8::from(from == ActiveWeaponSet::Second));
                if let Some(command) = crate::wire::chat_input::server_command(&command)
                    && let Err(why) = self.on_action(crate::presentation::Action::Wire(command))
                {
                    eprintln!("ui: weapon swap not repeated: {why}");
                }
            }
            Step::Wait if asked && !self.swap_queue.waits() => {
                self.ui.cancel();
            }
            Step::Wait => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ActiveWeaponSet::{First, Second};

    #[test]
    fn one_swap_waits_for_the_animation_and_is_repeated_until_the_set_changes() {
        let mut queue = SwapQueue::default();
        queue.press(First, 0);
        queue.press(First, 100);
        assert_eq!(queue.step(Some(First), true, true, 400), Step::Wait);
        assert_eq!(queue.step(Some(First), true, false, 410), Step::Ask(Second));
        assert_eq!(queue.step(Some(First), true, false, 489), Step::Wait);
        assert_eq!(queue.step(Some(First), true, false, 490), Step::AskAgain(First));
        assert_eq!(queue.step(Some(Second), true, false, 570), Step::Wait);
        assert!(!queue.waits(), "the second press did nothing");
    }

    #[test]
    fn a_waiting_swap_is_dropped_when_it_cannot_happen_any_more() {
        let dropped = |sent: bool, set, alive, now| {
            let mut queue = SwapQueue::default();
            queue.press(First, 0);
            if sent {
                assert_eq!(queue.step(Some(First), true, false, 0), Step::Ask(Second));
            }
            queue.step(set, alive, true, now);
            !queue.waits()
        };
        assert!(dropped(false, Some(Second), true, 10), "another swap");
        assert!(dropped(false, Some(First), false, 10), "death");
        assert!(dropped(false, None, true, 10), "the game ended");
        assert_eq!([3_000, 3_001].map(|now| dropped(false, Some(First), true, now)), [false, true]);
        assert_eq!([1_500, 1_501].map(|now| dropped(true, Some(First), true, now)), [false, true]);
    }
}
