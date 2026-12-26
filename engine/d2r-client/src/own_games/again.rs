//! "Same players, new game": the host's client hosts again after its game, the others are asked to follow.
//! The game's window hears of it, the character select acts on it; both run on the same thread.

use std::cell::Cell;

thread_local! {
    static ANNOUNCED: Cell<bool> = const { Cell::new(false) };
}

/// The running game is followed by another one.
pub fn announce() {
    ANNOUNCED.set(true);
}

/// Whether the game that just ended is followed by another one. Asking forgets it.
pub fn take() -> bool {
    ANNOUNCED.take()
}
