//! Keep the parsed character and the first authoritative snapshot together
//! for both open and realm games. Unchanged fields retain their saved form.

mod realm;
pub(super) use realm::RealmSaveImage;

use std::{io, num::NonZeroU32, sync::Arc};

use crate::{
    character::{
        CharacterAdmission, PreparedCharacterTables,
        live_world::{LivePlayer, LiveSave},
        native_items::{self, Placed},
        native_load::{NativeAdmission, NativeTables},
        native_write,
    },
    later::Later,
    save_transfer::UploadGameSpec,
    session::{Application, ApplicationLoad},
};
use d2_gs::{d2gs_messages::ClientMessage, open_game::D2R_UPLOAD_LIMIT, system_error::code};

pub(super) enum Tables {
    Classic(PreparedCharacterTables),
    Native {
        rotw: Arc<NativeTables>,
        base: Arc<NativeTables>,
    },
}

impl Tables {
    #[cfg(test)]
    pub(super) fn classic(&self) -> &PreparedCharacterTables {
        match self {
            Self::Classic(tables) => tables,
            Self::Native { .. } => panic!("expected classic admission tables"),
        }
    }

    pub(super) fn admit(
        &self,
        data: &[u8],
        spec: &UploadGameSpec<'_>,
        class: u8,
        edition: u8,
    ) -> io::Result<Result<Admission, u32>> {
        match self {
            Self::Classic(tables) => Ok(CharacterAdmission::from_network_save(data, spec, tables)?
                .map(|hero| Admission::Classic(Box::new(hero)))),
            Self::Native { rotw, base } => {
                let tables = if edition == d2_save::d2r::game_version::WARLOCK { rotw } else { base };
                let hero = NativeAdmission::from_network_save(data, spec, edition, tables)?;
                Ok(hero.and_then(|hero| {
                    if hero.saved_class_and_level().0 != class {
                        return Err(code::BAD_CHARACTER);
                    }
                    Ok(Admission::Native(Box::new(NativeSeat::new(hero, spec.difficulty, tables))))
                }))
            }
        }
    }
}

pub(super) struct NativeSeat {
    hero: NativeAdmission,
    original: Option<Arc<LiveSave>>,
    latest: Option<Arc<LiveSave>>,
    difficulty: u8,
    tables: Arc<NativeTables>,
    pub(crate) stash: Option<crate::shared_stash::SharedStash>,
    placing: Placing,
}

/// The items of a hero with very many are placed beside the game before it joins.
enum Placing {
    NotYet,
    Underway(Later<Placed>),
    Over,
}

impl NativeSeat {
    fn new(hero: NativeAdmission, difficulty: u8, tables: &Arc<NativeTables>) -> Self {
        Self { hero, original: None, latest: None, difficulty, tables: tables.clone(), stash: None, placing: Placing::NotYet }
    }

    /// Write the hero as it is in `snapshot` and make `then` of the bytes: beside the game when it has very many items,
    /// at once otherwise.
    pub(super) fn encode<T: Send + 'static>(
        &self,
        snapshot: LiveSave,
        then: impl FnOnce(Vec<u8>) -> io::Result<T> + Send + 'static,
    ) -> io::Result<Later<T>> {
        let original = self.original.clone().ok_or_else(|| io::Error::other("native character is not admitted"))?;
        let (source, tables, difficulty) = (self.hero.shared_save(), Arc::clone(&self.tables), self.difficulty);
        let large = snapshot.is_large();
        let work = move || encode_native(&source, &original, &snapshot, difficulty, &tables).and_then(then);
        Ok(if large { Later::run(work) } else { Later::done(work()) })
    }
}

fn encode_native(
    save: &d2_save::d2r::D2rSave,
    original: &LiveSave,
    snapshot: &LiveSave,
    difficulty: u8,
    tables: &NativeTables,
) -> io::Result<Vec<u8>> {
    let _span = crate::stall_profile::span("hero encode");
    let data = native_write::write_native(save, original, snapshot, difficulty, tables.save_tables())?;
    if data.is_empty() || data.len() >= D2R_UPLOAD_LIMIT as usize {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid native save length"));
    }
    Ok(data)
}

pub(super) enum Admission {
    Classic(Box<CharacterAdmission>),
    Native(Box<NativeSeat>),
}

impl Admission {
    pub(crate) fn stash(&self) -> Option<&crate::shared_stash::SharedStash> {
        match self {
            Self::Native(n) => n.stash.as_ref(),
            Self::Classic(_) => None,
        }
    }

    pub(crate) fn stash_mut(&mut self) -> io::Result<&mut crate::shared_stash::SharedStash> {
        if let Self::Native(n) = self && let Some(s) = &mut n.stash {
            return Ok(s);
        }
        Err(io::Error::other("missing shared stash"))
    }

    pub(crate) fn attach_stash(&mut self, bytes: Vec<u8>, revision: Option<u64>) -> io::Result<()> {
        let Self::Native(n) = self else { return Err(io::Error::other("not a native character")) };
        let stash = crate::shared_stash::SharedStash::load(&n.tables, bytes, revision)?;
        n.hero.enable_shared_stash(&n.tables)?;
        n.stash = Some(stash);
        Ok(())
    }

    /// The stash edit handle of a native character with account storage.
    pub(crate) fn mod_stash(&mut self) -> Option<crate::shared_stash::ModStash<'_>> {
        let Self::Native(n) = self else { return None };
        let stash = n.stash.as_mut()?;
        Some(stash.mod_edit(&n.tables))
    }

    pub(crate) fn apply_stash(&mut self, world: &mut crate::character::live_world::LiveWorld,
        peer: crate::multi_peer::Peer, request: d2_gs::stash::Request) -> io::Result<bool> {
        let Self::Native(n) = self else { return Err(io::Error::other("not a native character")) };
        let stash = n.stash.as_mut().ok_or_else(|| io::Error::other("missing shared stash"))?;
        stash.apply(world, &n.tables, peer, request)
    }

    /// Book what this hero did with the shared stash.
    pub(crate) fn settle_stash(&mut self, world: &mut crate::character::live_world::LiveWorld, peer: crate::multi_peer::Peer) -> io::Result<()> {
        match self {
            Self::Native(n) => n.stash.as_mut().map_or(Ok(()), |stash| stash.settle(world, &n.tables, peer)),
            Self::Classic(_) => Ok(()),
        }
    }

    /// Take the character as it is now for a save. What it paid with shared gold leaves the stash first, so no save
    /// holds a bought item beside the gold that paid for it.
    pub(crate) fn capture_live(&mut self, world: &mut crate::character::live_world::LiveWorld, peer: crate::multi_peer::Peer) -> io::Result<()> {
        self.settle_stash(world, peer)?;
        self.set_live_save(world.save_state(peer));
        Ok(())
    }

    pub(super) fn saved_act(&self) -> u8 {
        match self {
            Self::Classic(c) => c.saved_act(),
            Self::Native(n) => n.hero.saved_act(),
        }
    }

    pub(super) fn load_will_be_refused(&self) -> bool {
        match self {
            Self::Classic(c) => c.load_will_be_refused(),
            Self::Native(n) => n.hero.load_will_be_refused(),
        }
    }

    pub(super) fn load_for_peer(&mut self, unit: NonZeroU32) -> io::Result<ApplicationLoad> {
        match self {
            Self::Classic(c) => c.load_for_peer(unit),
            Self::Native(n) => n.hero.load_for_peer(unit),
        }
    }

    pub(super) fn live_player(&self, unit: NonZeroU32) -> io::Result<LivePlayer> {
        match self {
            Self::Classic(c) => c.live_player(unit),
            Self::Native(n) => n.hero.live_player(unit),
        }
    }

    pub(super) fn load_priming_at(&self) -> Option<usize> {
        match self {
            Self::Classic(c) => c.load_priming_at(),
            Self::Native(n) => n.hero.load_priming_at(),
        }
    }

    pub(super) fn has_many_items(&self) -> bool {
        matches!(self, Self::Native(n) if n.hero.many_items().is_some())
    }

    /// Place the items of a hero with very many beside the game. `true` while that lasts.
    pub(super) fn place_ahead(&mut self, world: &mut crate::character::live_world::LiveWorld, unit: NonZeroU32) -> bool {
        let Self::Native(n) = self else { return false };
        match std::mem::replace(&mut n.placing, Placing::Over) {
            Placing::NotYet => {
                let Some(needed) = n.hero.many_items() else { return false };
                n.placing = Placing::Underway(n.hero.place_later(world.arrival_desk(needed), unit));
                true
            }
            Placing::Underway(work) if !work.is_ready() => {
                n.placing = Placing::Underway(work);
                true
            }
            Placing::Underway(work) => {
                // The admission checks the same items again and names what is wrong with them.
                if let Ok(placed) = work.wait() {
                    n.hero.set_placed(placed);
                }
                false
            }
            Placing::Over => false,
        }
    }

    pub(super) fn queue_active_pongs(&self) -> bool {
        match self {
            Self::Classic(c) => c.queue_active_pongs(),
            Self::Native(_) => true,
        }
    }

    pub(super) fn apply_command(&mut self, command: &ClientMessage) {
        // Only classic saves maintain a second hotkey image in CharacterAdmission.
        // Native bindings come from the same world snapshot as the inventory.
        if let Self::Classic(c) = self {
            c.apply_command(command);
        }
    }

    pub(super) fn establish_baseline(&mut self, original: LiveSave) -> io::Result<()> {
        if let Self::Native(n) = self {
            native_items::validate(&original)?;
            n.original = Some(Arc::new(original));
        }
        Ok(())
    }

    pub(super) fn network_save(&mut self, snapshot: Option<LiveSave>) -> io::Result<Option<Vec<u8>>> {
        match self {
            Self::Classic(c) => {
                if let Some(snapshot) = snapshot {
                    c.set_live_save(snapshot);
                }
                c.network_save()
            }
            Self::Native(n) => {
                let live = snapshot.ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidData, "missing native live snapshot")
                })?;
                n.encode(live, Ok)?.wait().map(Some)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        character::{live_world::LiveWorld, native_starter},
        data_source::DataRoot,
        multi_peer::{ConnectionId, Peer, PeerIdentity},
    };

    /// The realm saves a hero and the stash together. A stash saved before its payment would give the gold back.
    #[test]
    #[ignore = "requires a native D2R installation via D2_SERVER_TEST_DATA_D2R_INSTALL"]
    fn a_capture_takes_shared_gold_that_paid_out_of_the_saved_stash() {
        const EDITION: u8 = d2_save::d2r::game_version::WARLOCK;
        let roots = std::env::var_os("D2_SERVER_TEST_DATA_D2R_INSTALL").expect("set D2_SERVER_TEST_DATA_D2R_INSTALL");
        let root = DataRoot::native_d2r(std::env::split_paths(&roots).next().unwrap());
        let mut source = root.open(true).unwrap();
        let tables = Arc::new(NativeTables::read(&mut source).unwrap());
        let bytes = native_starter::create_for_edition(&mut source, "Payer", 0, EDITION, false, false, 1, 1).unwrap();
        let spec = UploadGameSpec { char_name: "Payer", expansion: true, hardcore: false, difficulty: 0, ladder: false, is_bnet: true };
        let hero = NativeAdmission::from_network_save(&bytes, &spec, EDITION, &tables).unwrap().unwrap();
        let mut seat = Admission::Native(Box::new(NativeSeat::new(hero, 0, &tables)));
        let mut stash = d2_save::stash::Stash::empty();
        (stash.pages[0].gold, stash.pages[1].gold) = (300, 500);
        seat.attach_stash(stash.encode_native(tables.save_tables()).unwrap(), Some(1)).unwrap();

        let unit = NonZeroU32::MIN;
        let ApplicationLoad::ReadyGrouped(load) = seat.load_for_peer(unit).unwrap() else { panic!("the hero did not load") };
        let player = seat.live_player(unit).unwrap();
        let mut world = LiveWorld::create_game(None, &root, true, 0, false, 1).unwrap();
        world.use_shared_gold_in_test();
        let peer = Peer { identity: PeerIdentity(1), connection: ConnectionId(1) };
        world.admit(peer, player.client.clone(), &player, &load, seat.load_priming_at(), &|_, _, _| Ok(())).unwrap();
        // The first capture tells the world how much there is to spend.
        seat.capture_live(&mut world, peer).unwrap();
        // A new hero has no gold of its own.
        assert!(!world.pay_in_test(peer, 801), "nobody has that much");
        assert!(world.pay_in_test(peer, 450));
        seat.capture_live(&mut world, peer).unwrap();
        let saved = d2_save::stash::Stash::parse_native(&seat.stash().unwrap().image().bytes, tables.save_tables()).unwrap();
        assert_eq!((saved.pages[0].gold, saved.pages[1].gold), (0, 350));
    }
}
