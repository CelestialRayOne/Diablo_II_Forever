//! One negotiated owner's account storage. Record the result at the old
//! generation and enqueue it together with its complete successor, in order.

use std::{
    io,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
};

use d2_gs::stash::{Action, Request, Snapshot};
use d2_save::stash::Stash;

use crate::{
    character::{live_world::{AccountStash, LiveWorld, touched_pages}, native_load::NativeTables},
    multi_peer::Peer,
};

pub(crate) const INTERVAL: u32 = 30 * 25;

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

#[derive(Default)]
struct Confirmation {
    nonce: AtomicU32,
    failed: AtomicBool,
}

/// Immutable bytes captured at the same instant as a realm character. Only
/// the controller can advance the two durable revisions.
#[derive(Clone)]
pub(crate) struct StashImage {
    pub(crate) bytes: Arc<[u8]>,
    nonce: u32,
    confirmed: Arc<Confirmation>,
}

impl StashImage {
    pub(crate) fn confirm(&self) {
        self.confirmed.nonce.store(self.nonce, Ordering::Release);
    }

    pub(crate) fn fail(&self) {
        self.confirmed.failed.store(true, Ordering::Release);
    }

    /// A handle with a nonce of its own, and what the controller side has seen of it: `(confirmed, failed)`.
    #[cfg(all(test, feature = "quic"))]
    pub(crate) fn probe(nonce: u32) -> Self {
        Self { bytes: Vec::new().into(), nonce, confirmed: Arc::default() }
    }

    #[cfg(all(test, feature = "quic"))]
    pub(crate) fn outcome(&self) -> (bool, bool) {
        (
            self.confirmed.nonce.load(Ordering::Acquire) == self.nonce,
            self.confirmed.failed.load(Ordering::Acquire),
        )
    }

    fn check(&self) -> io::Result<()> {
        if self.confirmed.failed.load(Ordering::Acquire) {
            return Err(invalid("account storage must be reloaded"));
        }
        Ok(())
    }
}

pub(crate) struct SharedStash {
    pub(crate) value: Stash,
    image: StashImage,
    /// The stash of the last snapshot sent; the next one leaves out what is the same.
    sent: Arc<[u8]>,
    /// Taken once when the controller receives the attached seat.
    pub(crate) baseline: Option<(u64, Vec<u8>)>,
    generation: u64,
    result: Option<(Request, bool)>,
    due: bool,
    realm: bool,
    closed: bool,
}

impl SharedStash {
    pub(crate) fn load(tables: &NativeTables, bytes: Vec<u8>, revision: Option<u64>) -> io::Result<Self> {
        let realm = revision.is_some();
        let data = if bytes.is_empty() && revision == Some(0) {
            Stash::empty_bytes_for(d2_save::d2r::save_version(tables.data_profile()))
        } else {
            bytes.clone()
        };
        let value = Stash::parse_native(&data, tables.save_tables())?;
        if value.encode_native(tables.save_tables())? != data {
            return Err(invalid("stash cannot be restored losslessly"));
        }
        let bytes_now: Arc<[u8]> = data.into();
        Ok(Self {
            value,
            // An owner that uploaded the stash has it already.
            sent: if realm { Vec::new().into() } else { Arc::clone(&bytes_now) },
            image: StashImage { bytes: bytes_now, nonce: 0, confirmed: Arc::default() },
            baseline: revision.map(|version| (version, bytes)),
            generation: 0,
            result: None,
            due: true,
            realm,
            closed: false,
        })
    }

    pub(crate) fn image(&self) -> StashImage {
        self.image.clone()
    }

    /// The owner came with an older stash than this one: the next snapshot follows from that.
    pub(crate) fn owner_has(&mut self, bytes: Vec<u8>) {
        self.sent = bytes.into();
    }

    pub(crate) fn pending(&self) -> bool {
        self.realm && self.image.nonce != self.image.confirmed.nonce.load(Ordering::Acquire)
    }

    pub(crate) fn checkpoint(&mut self) {
        self.due = true;
    }

    pub(crate) fn apply(
        &mut self,
        world: &mut LiveWorld,
        tables: &NativeTables,
        peer: Peer,
        request: Request,
    ) -> io::Result<bool> {
        self.image.check()?;
        if self.closed || self.generation == 0 || self.result.is_some() || self.pending() {
            return Err(invalid("stash is not ready for an action"));
        }
        let mut edited = touched_pages(request.action);
        let pages = self.value.pages.len();
        let transfer = matches!(request.action, Action::Transfer { .. });
        let held: Vec<usize> = self.value.pages.iter().filter(|_| transfer).map(|tab| tab.items.len()).collect();
        let accepted = request.generation == self.generation && !self.due
            && world.apply_shared_stash(peer, &mut self.value, request.action)?;
        edited.extend(pages..self.value.pages.len());
        // A transfer only adds items.
        edited.extend((0..held.len()).filter(|&i| self.value.pages[i].items.len() != held[i]));
        self.value.trim();
        if accepted {
            self.encode(&edited, tables)?;
            self.image.nonce = request.nonce;
            self.due = true;
        }
        self.result = Some((request, accepted));
        Ok(accepted)
    }

    /// The edit handle a mod frame uses for this account's stash.
    pub(crate) fn mod_edit<'a>(&'a mut self, tables: &'a NativeTables) -> ModStash<'a> {
        ModStash { stash: self, tables }
    }

    /// The new bytes after an edit of `pages` and the materials.
    fn encode(&mut self, pages: &[usize], tables: &NativeTables) -> io::Result<()> {
        self.image.bytes = self.value.encode_edited(&self.image.bytes, pages, tables.save_tables())?.into();
        Ok(())
    }

    /// Book what the game did with the stash since the last frame: payments with shared gold, the Rerolling Orb and
    /// new entries of the Chronicle.
    pub(crate) fn settle(&mut self, world: &mut LiveWorld, tables: &NativeTables, peer: Peer) -> io::Result<()> {
        if self.closed {
            return Ok(());
        }
        let before: Vec<u32> = self.value.pages.iter().map(|tab| tab.gold).collect();
        let paid = world.settle_shared_gold(peer, &mut self.value);
        let mut edited = world.press_orb(peer, &mut self.value)?;
        let found = world.record_discoveries(peer, &mut self.value)?;
        if paid || found || !edited.is_empty() {
            edited.extend((0..before.len()).filter(|&i| self.value.pages[i].gold != before[i]));
            self.encode(&edited, tables)?;
            self.due = true;
        }
        Ok(())
    }

    pub(crate) fn needs_snapshot(&self, terminal: bool) -> bool {
        self.due || terminal
    }

    #[cfg(test)]
    fn output(&mut self, terminal: bool, character: Vec<u8>) -> io::Result<Vec<Vec<u8>>> {
        self.checkpoint_now(terminal)?.map_or(Ok(Vec::new()), |checkpoint| checkpoint.frames(character))
    }

    /// What goes to the owner next. The caller captures the live character at the same instant: no pre-action
    /// character may accompany a newer stash.
    pub(crate) fn checkpoint_now(&mut self, terminal: bool) -> io::Result<Option<Checkpoint>> {
        self.image.check()?;
        if self.closed {
            return Err(invalid("stash stream is closed"));
        }
        if self.pending() {
            return if terminal {
                Err(invalid("realm write still unconfirmed"))
            } else {
                Ok(None)
            };
        }
        let mut checkpoint = Checkpoint { result: None, stash: None, realm: self.realm };
        if let Some((request, accepted)) = &self.result {
            checkpoint.result = Some(request.result(self.generation, *accepted)?);
        }
        if self.needs_snapshot(terminal) {
            let generation = self.generation.checked_add(1).ok_or_else(|| invalid("stash generation exhausted"))?;
            let now = Arc::clone(&self.image.bytes);
            let before = std::mem::replace(&mut self.sent, Arc::clone(&now));
            checkpoint.stash = Some(CheckpointStash { generation, terminal, now, before });
            self.generation = generation;
            self.due = false;
            self.closed = terminal;
        }
        self.result = None;
        Ok((checkpoint.result.is_some() || checkpoint.stash.is_some()).then_some(checkpoint))
    }
}

/// One output of the account storage. It needs nothing of the game any more, so it may be written beside it.
pub(crate) struct Checkpoint {
    result: Option<Vec<u8>>,
    stash: Option<CheckpointStash>,
    realm: bool,
}

struct CheckpointStash {
    generation: u64,
    terminal: bool,
    now: Arc<[u8]>,
    /// What the owner has when this arrives.
    before: Arc<[u8]>,
}

impl Checkpoint {
    /// The stash of this instant, when it goes to the owner.
    pub(crate) fn stash(&self) -> Option<Arc<[u8]>> {
        self.stash.as_ref().map(|stash| Arc::clone(&stash.now))
    }

    pub(crate) fn wants_character(&self) -> bool {
        self.stash.is_some() && !self.realm
    }

    pub(crate) fn frames(self, character: Vec<u8>) -> io::Result<Vec<Vec<u8>>> {
        let mut batch: Vec<_> = self.result.into_iter().collect();
        if let Some(stash) = self.stash {
            if character.is_empty() != self.realm {
                return Err(invalid("invalid character for this stash session"));
            }
            let snapshot = Snapshot {
                generation: stash.generation,
                final_save: stash.terminal,
                character,
                stash: stash.now.to_vec(),
            };
            batch.extend(snapshot.frames_after(&stash.before)?);
        }
        Ok(batch)
    }
}

/// A mod frame's edit of a local session's account stash; a realm takes none.
pub(crate) struct ModStash<'a> {
    stash: &'a mut SharedStash,
    tables: &'a NativeTables,
}

impl AccountStash for ModStash<'_> {
    fn stash_mut(&mut self) -> io::Result<&mut Stash> {
        let stash = &mut *self.stash;
        stash.image.check()?;
        if stash.realm || stash.closed || stash.generation == 0 || stash.result.is_some() || stash.pending() {
            return Err(invalid("account storage takes no mod edits right now"));
        }
        Ok(&mut stash.value)
    }

    fn edited(&mut self) -> io::Result<()> {
        let stash = &mut *self.stash;
        stash.value.trim();
        stash.image.bytes = stash.value.encode_native(self.tables.save_tables())?.into();
        stash.due = true;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use d2_gs::stash::{Inbox, Tab, Update};

    fn session() -> SharedStash {
        SharedStash {
            value: Stash::empty(),
            image: StashImage { bytes: Stash::empty_bytes().into(), nonce: 0, confirmed: Arc::default() },
            sent: Vec::new().into(),
            baseline: Some((0, Vec::new())),
            generation: 0,
            result: None,
            due: true,
            realm: true,
            closed: false,
        }
    }

    fn updates(inbox: &mut Inbox, frames: &[Vec<u8>]) -> Vec<Update> {
        frames.iter().filter_map(|part| inbox.push(part).unwrap()).collect()
    }

    fn queued(state: &mut SharedStash) {
        let request = Request { nonce: 1, generation: 1, action: Action::Gold { tab: Tab::Shared(0), amount: 17 } };
        state.image.nonce = request.nonce;
        state.result = Some((request, true));
        state.checkpoint();
    }

    #[test]
    fn shared_stash_result_waits_for_the_matching_write_across_a_periodic_checkpoint() {
        let mut state = session();
        let mut inbox = Inbox::realm();
        let initial = state.output(false, Vec::new()).unwrap();
        assert!(matches!(updates(&mut inbox, &initial).as_slice(),
            [Update::Snapshot(Snapshot { generation: 1, final_save: false, character, .. })] if character.is_empty()));
        let older = state.image();
        queued(&mut state);
        let write = state.image();
        state.checkpoint();
        older.confirm();
        assert!(state.pending());
        assert!(state.output(false, Vec::new()).unwrap().is_empty());
        assert!(state.output(true, Vec::new()).is_err());
        write.confirm();
        let batch = state.output(false, Vec::new()).unwrap();
        assert!(matches!(updates(&mut inbox, &batch).as_slice(), [
            Update::Result { nonce: 1, generation: 1, accepted: true },
            Update::Snapshot(Snapshot { generation: 2, final_save: false, character, .. })
        ] if character.is_empty()));
        assert!(state.output(false, Vec::new()).unwrap().is_empty());
        let last = state.output(true, Vec::new()).unwrap();
        assert!(matches!(updates(&mut inbox, &last).as_slice(),
            [Update::Snapshot(Snapshot { generation: 3, final_save: true, .. })]));
        assert!(state.output(true, Vec::new()).is_err());
    }

    /// The tables of a loader game. These stashes hold gold only.
    struct Wide;

    impl d2_tables::SaveTables for Wide {
        fn base(&self, _: [u8; 4]) -> Option<d2_tables::BaseColumns> {
            None
        }

        fn stat(&self, _: u16) -> Option<d2_tables::StatColumns> {
            None
        }

        fn data_profile(&self) -> d2_tables::DataProfile {
            d2_tables::DataProfile::D2rLoader
        }
    }

    /// Two checkpoints are captured before the first one is written, and the second one is written first.
    #[test]
    fn checkpoints_written_beside_the_game_keep_the_stash_of_their_own_moment() {
        const VERSION: u32 = d2_save::d2r::D2RLOADER_VERSION;
        // A header the wire takes, with a mark of its own.
        let hero = |mark: u8| {
            let mut bytes = vec![mark; 0x100];
            bytes[..4].copy_from_slice(&d2_save::save_header::MAGIC);
            bytes[4..8].copy_from_slice(&VERSION.to_le_bytes());
            bytes[8..12].copy_from_slice(&0x100u32.to_le_bytes());
            bytes[0xf8] = 3;
            let sum = d2_save::save_header::checksum(&bytes);
            bytes[12..16].copy_from_slice(&sum.to_le_bytes());
            bytes
        };
        // Only the stash of a loader game leaves out what the owner has.
        let with_gold = |gold: u32| {
            let mut stash = Stash::empty_for(VERSION);
            stash.pages[0].gold = gold;
            stash.encode_native(&Wide).unwrap()
        };
        let mut state = session();
        (state.realm, state.image.bytes) = (false, with_gold(10).into());
        state.sent = Arc::clone(&state.image.bytes);
        let mut inbox = Inbox::after_upload(&state.sent);
        state.image.bytes = with_gold(20).into();
        let first = state.checkpoint_now(false).unwrap().unwrap();
        assert!(first.wants_character());
        state.image.bytes = with_gold(30).into();
        let last = state.checkpoint_now(true).unwrap().unwrap();
        let last = last.frames(hero(3)).unwrap();
        let first = first.frames(hero(2)).unwrap();
        for (frames, generation, mark, gold) in [(first, 1, 2, 20), (last, 2, 3, 30)] {
            let updates = updates(&mut inbox, &frames);
            let [Update::Snapshot(snapshot)] = updates.as_slice() else { panic!("one checkpoint") };
            assert_eq!((snapshot.generation, &snapshot.character, &snapshot.stash), (generation, &hero(mark), &with_gold(gold)));
        }
        assert!(state.checkpoint_now(true).is_err(), "nothing follows the last one");
    }

    #[test]
    fn shared_stash_failed_write_cannot_be_confirmed_by_a_later_cleanup() {
        let mut state = session();
        state.output(false, Vec::new()).unwrap();
        queued(&mut state);
        let write = state.image();
        write.fail();
        state.image().confirm();
        assert!(state.output(false, Vec::new()).is_err());
        assert!(state.output(true, Vec::new()).is_err());
        assert_eq!(state.generation, 1);
    }
}
