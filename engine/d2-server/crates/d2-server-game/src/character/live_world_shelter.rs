//! The hero of a player whose line died waits in the game for the return. Nothing hurts it from the moment the game
//! would have let it go: pulling the plug saves nobody who could not have left as well.

use super::*;

impl LiveWorld {
    pub fn shelter(&mut self, peer: Peer, on: bool) {
        let held = self.sheltered.iter().position(|&held| held == peer);
        if on == held.is_some() {
            return;
        }
        match held {
            Some(at) => drop(self.sheltered.swap_remove(at)),
            // A hero that is invulnerable for another reason stays so afterwards.
            None if self.player_god_mode(peer) => return,
            None => self.sheltered.push(peer),
        }
        let Some(index) = self.index(peer) else { return };
        if let Some(unit) = self.area.st.units.iter_mut().find(|unit| unit.client == Some(index)) {
            unit.god_mode = on;
        }
        if let Some(vitals) = self.game.clients.get_mut(index).and_then(|client| client.unit.as_mut()) {
            vitals.god_mode = on;
        }
    }
}
