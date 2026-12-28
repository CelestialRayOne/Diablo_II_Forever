//! Heroes of a direct game live with their players, so nothing kept somebody from giving an item away, pulling the plug
//! and coming back with the save from before. The host therefore knows the saves its heroes came with and got, by
//! fingerprint: who brings an older one continues with the newest. A save the host has never seen is taken as it is,
//! since the hero may have been elsewhere, and starts a history of its own. The fingerprint is the proof of ownership:
//! only the owner has the save, so neither a name nor an address gets anybody the hero of another.

use std::{
    collections::BTreeSet,
    hash::{BuildHasher, RandomState},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

/// Histories of heroes that are not in the game, and the bytes their saves may hold; the oldest is forgotten first.
const MAX_KNOWN: usize = 64;
const MAX_BYTES: usize = 128 * 1024 * 1024;

/// A hero and, with a shared stash, the account's stash of the same instant.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Image {
    pub(crate) character: Arc<[u8]>,
    pub(crate) stash: Option<Arc<[u8]>>,
}

#[derive(Default)]
struct State {
    seen: BTreeSet<u64>,
    newest: Option<(u64, Image)>,
    /// Images are numbered by their instant; they may be written out of order.
    announced: u64,
    unwritten: usize,
}

/// The saves of one hero in this game.
#[derive(Clone)]
pub(crate) struct History {
    seal: RandomState,
    state: Arc<Mutex<State>>,
}

fn fingerprint(seal: &RandomState, character: &[u8], stash: Option<&[u8]>) -> u64 {
    seal.hash_one((character, stash))
}

impl History {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Announces an image of this instant, which may be written beside the game.
    pub(crate) fn announce(&self) -> Coming {
        let mut state = self.lock();
        state.announced += 1;
        state.unwritten += 1;
        Coming { number: state.announced, history: self.clone() }
    }

    /// The newest image, once everything announced is written. `Err` while it is not.
    pub(crate) fn newest(&self) -> Result<Option<Image>, ()> {
        let state = self.lock();
        if state.unwritten != 0 { Err(()) } else { Ok(state.newest.as_ref().map(|(_, image)| image.clone())) }
    }

    fn bytes(&self) -> usize {
        let state = self.lock();
        state.newest.as_ref().map_or(0, |(_, image)| image.character.len() + image.stash.as_ref().map_or(0, |s| s.len()))
    }
}

/// An image that is still being written. Dropped without one, the images before it stay the newest.
pub(crate) struct Coming {
    number: u64,
    history: History,
}

impl Coming {
    pub(crate) fn written(self, character: &[u8], stash: Option<Arc<[u8]>>) {
        let print = fingerprint(&self.history.seal, character, stash.as_deref());
        let mut state = self.history.lock();
        state.seen.insert(print);
        if state.newest.as_ref().is_none_or(|(number, _)| *number < self.number) {
            state.newest = Some((self.number, Image { character: character.into(), stash }));
        }
    }
}

impl Drop for Coming {
    fn drop(&mut self) {
        self.history.lock().unwritten -= 1;
    }
}

#[derive(Default)]
pub(crate) struct KnownHeroes {
    seal: RandomState,
    histories: Vec<History>,
}

impl KnownHeroes {
    pub(crate) fn fingerprint(&self, character: &[u8], stash: Option<&[u8]>) -> u64 {
        fingerprint(&self.seal, character, stash)
    }

    pub(crate) fn find(&self, print: u64) -> Option<History> {
        self.histories.iter().find(|history| history.lock().seen.contains(&print)).cloned()
    }

    /// Begins the history of a hero that was accepted with a save the host has not seen.
    pub(crate) fn begin(&mut self, print: u64) -> History {
        let mut bytes: usize = self.histories.iter().map(History::bytes).sum();
        while self.histories.len() >= MAX_KNOWN || bytes > MAX_BYTES {
            // A seat or a thread that writes holds the history of its hero as well.
            let Some(at) = self.histories.iter().position(|history| Arc::strong_count(&history.state) == 1) else { break };
            bytes -= self.histories.remove(at).bytes();
        }
        let history = History { seal: self.seal.clone(), state: Arc::default() };
        history.lock().seen.insert(print);
        self.histories.push(history.clone());
        history
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn character(history: &History) -> Vec<u8> {
        history.newest().unwrap().unwrap().character.to_vec()
    }

    #[test]
    fn an_older_save_leads_to_the_newest_and_a_strange_one_nowhere() {
        let mut known = KnownHeroes::default();
        let brought = known.fingerprint(b"one", None);
        assert!(known.find(brought).is_none());
        let hero = known.begin(brought);
        assert_eq!(known.find(brought).unwrap().newest(), Ok(None), "nothing newer than the upload");
        hero.announce().written(b"two", None);
        hero.announce().written(b"three", None);
        for older in [&b"one"[..], b"two", b"three"] {
            assert_eq!(character(&known.find(known.fingerprint(older, None)).unwrap()), b"three");
        }
        assert!(known.find(known.fingerprint(b"four", None)).is_none());
        // A hero of the same player from elsewhere does not mix with this one.
        let other = known.begin(known.fingerprint(b"four", None));
        other.announce().written(b"five", None);
        assert_eq!(character(&known.find(brought).unwrap()), b"three");
    }

    #[test]
    fn a_hero_and_the_stash_of_another_instant_are_strangers() {
        let mut known = KnownHeroes::default();
        let print = known.fingerprint(b"hero", Some(b"stash"));
        known.begin(print).announce().written(b"later", Some(b"fuller"[..].into()));
        assert!(known.find(known.fingerprint(b"hero", Some(b"fuller"))).is_none());
        assert!(known.find(known.fingerprint(b"hero", None)).is_none());
        let newest = known.find(print).unwrap().newest().unwrap().unwrap();
        assert_eq!((&newest.character[..], newest.stash.as_deref()), (&b"later"[..], Some(&b"fuller"[..])));
    }

    #[test]
    fn saves_written_out_of_order_keep_the_newest_and_a_failed_one_the_last() {
        let mut known = KnownHeroes::default();
        let hero = known.begin(1);
        let (first, second, failed) = (hero.announce(), hero.announce(), hero.announce());
        second.written(b"second", None);
        assert_eq!(hero.newest(), Err(()), "two are still being written");
        first.written(b"first", None);
        drop(failed);
        assert_eq!(character(&hero), b"second");
    }

    #[test]
    fn heroes_in_the_game_are_never_forgotten_and_the_others_in_turn() {
        let mut known = KnownHeroes::default();
        let playing = known.begin(0);
        for print in 1..=MAX_KNOWN as u64 + 5 {
            drop(known.begin(print));
        }
        assert_eq!(known.histories.len(), MAX_KNOWN);
        assert!(known.find(0).is_some() && known.find(6).is_none() && known.find(7).is_some());
        drop(playing);
        // One huge save is not kept for ever either.
        known.find(7).unwrap().announce().written(&vec![0; MAX_BYTES + 1], None);
        known.begin(1000);
        assert!(known.find(7).is_none());
    }
}
