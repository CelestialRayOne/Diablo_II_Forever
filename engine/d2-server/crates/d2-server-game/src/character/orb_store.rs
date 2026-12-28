//! ESR's keys that store items through the cube. `/store-items` puts materials into their stockers and `/store-orb` feeds
//! the Rerolling Orb. A run takes a few items each time: stocker and item go into the empty cube, its recipe runs and the
//! stocker goes back to its place, all within one frame. So a stop or a lost connection finds every item whole. The moves
//! are those of a player, so their rules hold.

use std::collections::{HashMap, HashSet};
use std::{io, sync::Arc};

use d2_gs::d2gs_messages::{ClientMessage, c2s};
use d2_save::stash::Stash;
use d2_tables::orb_store::{Choices, Skip};
use d2_tables::store_key::{Kind, StoreChoices};

use super::shared_stash::{invalid, position};
use super::{LiveWorld, Peer};
use crate::character::native_items::{read_record, record};
use crate::item::esr_crafting::is_a;
use crate::item::esr_stock;
use crate::item::generate::mode;
use crate::item::native;
use crate::item::pickup::{PAGE_INVENTORY, find_grid_position, page_cells};
use crate::item::save::release_hand_item;
use crate::item::tables::ItemTables;

const PAGE_CUBE: u8 = 3;
const PAGE_STASH: u8 = 4;
/// The save file counts pages from one.
const SAVED_CUBE: u8 = PAGE_CUBE + 1;
const CUBE_CODE: u32 = u32::from_le_bytes(*b"box ");
/// Items of one step, and the frames between two steps.
const STEP: usize = 8;
const PAUSE: u32 = 5;
const STOPPED: &str = "Storing stopped.";

/// Where an item lies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Home {
    Own { guid: u32, page: u8, at: (i32, i32) },
    Shared { tab: usize, at: (u8, u8) },
}

fn is_any(tables: &ItemTables, class: i32, types: &[String]) -> bool {
    types.iter().any(|code| is_a(tables, class, code))
}

/// A press of a store key until everything is stored.
pub(super) struct StoreRun {
    choices: StoreChoices,
    /// What the stockers take. Empty until the first step.
    kinds: HashMap<i32, Kind>,
    /// What a stocker did not take, for example because it is full.
    refused: HashSet<(Kind, i32)>,
    stored: u32,
    next: u32,
    began: bool,
}

/// What one step works on.
struct Plan {
    kind: Kind,
    stocker: Home,
    items: Vec<(Home, i32)>,
}

/// An item within reach.
struct Found {
    home: Home,
    place: Skip,
    class: i32,
    quality: i32,
}

impl LiveWorld {
    /// False when the text is no choice at all.
    pub(super) fn orb_command(&mut self, index: usize, text: &str) -> bool {
        let Some(choices) = text.parse().ok().filter(|&bits: &u32| bits < 1 << Choices::BITS).map(Choices) else { return false };
        self.begin_store(index, StoreChoices::orb_only(choices))
    }

    pub(super) fn store_command(&mut self, index: usize, text: &str) -> bool {
        StoreChoices::from_command(text).is_some_and(|choices| self.begin_store(index, choices))
    }

    pub(super) fn stop_store(&mut self, index: usize) {
        if let Some(run) = self.slots[index].as_mut().and_then(|slot| slot.store_run.take()) {
            self.send_system_chat(Some(index), format!("Storing stopped. Items stored: {}.", run.stored).as_bytes());
        }
    }

    fn begin_store(&mut self, index: usize, choices: StoreChoices) -> bool {
        let Some(slot) = self.slots[index].as_mut() else { return false };
        if slot.store_run.is_some() {
            return true;
        }
        slot.store_run = Some(Box::new(StoreRun { choices, kinds: HashMap::new(), refused: HashSet::new(), stored: 0, next: 0, began: false }));
        // With a shared stash the run waits for the frame's end, where the tabs are at hand.
        while self.slots[index].as_ref().is_some_and(|slot| slot.stash_source.is_none() && slot.store_run.is_some()) {
            if let Err(error) = self.store_step(index, None) {
                eprintln!("live world: storing stopped: {error}");
                break;
            }
        }
        true
    }

    /// Continues the player's run with the shared stash. The tabs it changed.
    pub fn store_items(&mut self, peer: Peer, stash: &mut Stash) -> io::Result<Vec<usize>> {
        let Some(index) = self.index(peer) else { return Ok(Vec::new()) };
        let frame = self.area.st.frame;
        let Some(run) = self.slots[index].as_mut().and_then(|slot| slot.store_run.as_mut()).filter(|run| frame >= run.next) else { return Ok(Vec::new()) };
        run.next = frame + PAUSE;
        self.store_step(index, Some(stash))
    }

    fn store_step(&mut self, index: usize, mut stash: Option<&mut Stash>) -> io::Result<Vec<usize>> {
        let mut changed = Vec::new();
        let Some(mut run) = self.slots[index].as_mut().and_then(|slot| slot.store_run.take()) else { return Ok(changed) };
        let planned = self.plan_store(index, &mut run, stash.as_deref()).and_then(|plan| match plan {
            Ok(plan) => {
                run.began = true;
                Ok(self.store_plan(index, &mut run, plan, &mut stash, &mut changed)?.then_some(STOPPED))
            }
            Err(reason) => Ok(Some(reason)),
        });
        // The tabs that changed must be saved even then, or their items would be there twice.
        let end = planned.unwrap_or_else(|error| {
            eprintln!("live world: storing stopped: {error}");
            Some(STOPPED)
        });
        match end {
            None => {
                if let Some(slot) = self.slots[index].as_mut() {
                    slot.store_run = Some(run);
                }
            }
            Some(reason) if run.began => self.send_system_chat(Some(index), format!("{reason} Items stored: {}.", run.stored).as_bytes()),
            Some(reason) => self.send_system_chat(Some(index), reason.as_bytes()),
        }
        Ok(changed)
    }

    /// Stores the items of one step. True when the run cannot go on.
    fn store_plan(&mut self, index: usize, run: &mut StoreRun, plan: Plan, stash: &mut Option<&mut Stash>, changed: &mut Vec<usize>) -> io::Result<bool> {
        if self.into_cube(index, plan.stocker, stash, changed)?.is_none() {
            return Ok(true);
        }
        for (home, class) in plan.items {
            let Some(guid) = self.into_cube(index, home, stash, changed)? else {
                run.refused.insert((plan.kind, class));
                continue;
            };
            self.cube_transmute(index);
            if self.cube_contents(index, plan.kind).iter().any(|&(held, _)| held == guid) {
                self.out_of_cube(index, guid, home, stash)?;
                run.refused.insert((plan.kind, class));
            } else {
                run.stored += 1;
            }
        }
        // The recipe made a new item of the stocker.
        if let Some(&(stocker, _)) = self.cube_contents(index, plan.kind).iter().find(|(_, is_stocker)| *is_stocker) {
            self.out_of_cube(index, stocker, plan.stocker, stash)?;
        }
        Ok(!self.cube_contents(index, plan.kind).is_empty())
    }

    /// The item types of the stocker for `kind`. The orb's own file can name others.
    fn stocker_types(&self, kind: Kind) -> Vec<String> {
        let orb = self.area.st.rules.data_profile().settings().orb_store.as_ref().filter(|_| kind == Kind::Reroll);
        orb.map_or_else(|| vec![esr_stock::stocker(kind).to_owned()], |orb| orb.orbs.clone())
    }

    /// The next items to store, or why there are none.
    fn plan_store(&self, index: usize, run: &mut StoreRun, stash: Option<&Stash>) -> io::Result<Result<Plan, &'static str>> {
        let Some(slot) = self.slots[index].as_ref() else { return Ok(Err(STOPPED)) };
        let Some(loot) = self.area.st.loot.as_ref() else { return Ok(Err(STOPPED)) };
        let tables = &loot.data.tables;
        let Some(inventory) = loot.inventories.iter().find(|inventory| inventory.client == index) else { return Ok(Err(STOPPED)) };
        if self.stash_session_ready(index, inventory).is_none() {
            return Ok(Err(if run.began { STOPPED } else { "You cannot store items right now." }));
        }
        if inventory.hand_item().is_some() {
            return Ok(Err(if run.began { STOPPED } else { "Put down the item in your hand first." }));
        }
        if run.kinds.is_empty() {
            run.kinds = esr_stock::storable(tables, &loot.data.cube_recipes);
        }
        let orb = tables.data_profile().settings().orb_store.as_ref();
        let open = self.stash_owner(slot.peer).is_ok() && self.stash_access(index, inventory).is_some();
        let (mut cube, mut found) = (false, Vec::new());
        for item in inventory.items.iter().filter(|item| item.mode == mode::CONTAINER) {
            let place = match item.page {
                PAGE_CUBE => return Ok(Err(if run.began { STOPPED } else { "Empty the Horadric Cube first." })),
                PAGE_INVENTORY => Skip::Inventory,
                PAGE_STASH if open => Skip::PersonalTab,
                _ => continue,
            };
            cube |= item.code == CUBE_CODE;
            found.push(Found { home: Home::Own { guid: item.guid, page: item.page, at: item.pos }, place, class: item.class_id, quality: item.quality });
        }
        if !cube {
            return Ok(Err(if run.began { STOPPED } else { "You need a Horadric Cube." }));
        }
        // Stockers of the inventory come first, then those of the own tab.
        found.sort_by_key(|item| item.place as u32);
        for (tab, page) in stash.filter(|_| open).iter().flat_map(|stash| stash.pages.iter().enumerate()) {
            let save = &slot.stash_source.as_ref().ok_or_else(|| invalid("missing stash owner"))?.tables;
            for record in &page.items {
                let code = u32::from_le_bytes(d2_save::stash::item_code(&record.item)?);
                let class = tables.class_from_code(code).ok_or_else(|| invalid("unknown stash base"))?;
                // Only the orb asks for the quality.
                let quality = if run.choices.has(Kind::Reroll) {
                    read_record(record, false, save.as_ref())?.item.ext.map_or(0, |ext| ext.quality.number() as i32)
                } else {
                    0
                };
                found.push(Found { home: Home::Shared { tab, at: position(record)? }, place: Skip::SharedStash, class, quality });
            }
        }
        for kind in Kind::ALL.into_iter().filter(|&kind| run.choices.has(kind)) {
            let types = self.stocker_types(kind);
            let Some(stocker) = found.iter().find(|item| is_any(tables, item.class, &types)) else { continue };
            let wanted = |item: &&Found| {
                let fits = match kind {
                    Kind::Reroll => orb.is_some_and(|orb| run.choices.orb.categories(item.quality).any(|n| is_any(tables, item.class, &orb.categories[n]))),
                    _ => run.kinds.get(&item.class) == Some(&kind),
                };
                fits && !run.choices.skips(kind, item.place) && !run.refused.contains(&(kind, item.class))
            };
            let items: Vec<_> = found.iter().filter(wanted).take(STEP).map(|item| (item.home, item.class)).collect();
            if !items.is_empty() {
                return Ok(Ok(Plan { kind, stocker: stocker.home, items }));
            }
        }
        Ok(Err(if run.began { "Done." } else { "There is nothing to store, or no stocker for it." }))
    }

    /// The items in the cube, and which of them are stockers for `kind`.
    fn cube_contents(&self, index: usize, kind: Kind) -> Vec<(u32, bool)> {
        let Some(loot) = self.area.st.loot.as_ref() else { return Vec::new() };
        let tables = &loot.data.tables;
        let types = self.stocker_types(kind);
        let items = loot.inventories.iter().filter(|inventory| inventory.client == index).flat_map(|inventory| &inventory.items);
        items
            .filter(|item| item.mode == mode::CONTAINER && item.page == PAGE_CUBE)
            .map(|item| (item.guid, is_any(tables, item.class_id, &types)))
            .collect()
    }

    /// The first free cell of the cube for an item of this class.
    fn cube_cell(&self, index: usize, class: i32) -> Option<(i32, i32)> {
        let loot = self.area.st.loot.as_ref()?;
        let tables = &loot.data.tables;
        let inventory = loot.inventories.iter().find(|inventory| inventory.client == index)?;
        let (width, height) = inventory.page_grid(tables, self.game.clients[index].class.into(), PAGE_CUBE)?;
        let (width, height) = (usize::from(width), usize::from(height));
        let row = tables.item(class)?;
        let cells = page_cells(tables, inventory, PAGE_CUBE, width, height);
        find_grid_position(&cells, width, height, row.inv_width().into(), row.inv_height().into()).map(|(x, y)| (x as i32, y as i32))
    }

    /// Lift an own item and put it down on `page`. False when it stayed where it was.
    fn carry(&mut self, index: usize, guid: u32, from: (u8, (i32, i32)), to: (u8, (i32, i32))) -> bool {
        let put = |world: &mut Self, (page, (x, y)): (u8, (i32, i32))| {
            let packet = ClientMessage::ItemToBuffer(c2s::ItemToBuffer { item_id: guid, x: x as u32, y: y as u32, page: page.into() });
            world.move_trade_item(index, &packet.encode());
            world.own_item(index, guid).is_some_and(|(mode, _, on)| mode == mode::CONTAINER && on == page)
        };
        self.move_trade_item(index, &ClientMessage::PickupBufferItem(c2s::PickupBufferItem { item_id: guid }).encode());
        if self.own_item(index, guid).is_none_or(|(mode, ..)| mode != mode::CURSOR) {
            return false;
        }
        if !put(self, to) {
            put(self, from);
            return false;
        }
        true
    }

    /// Mode, class and page of an item of the player.
    fn own_item(&self, index: usize, guid: u32) -> Option<(u8, i32, u8)> {
        let inventory = self.area.st.loot.as_ref()?.inventories.iter().find(|inventory| inventory.client == index)?;
        inventory.items.iter().find(|item| item.guid == guid).map(|item| (item.mode, item.class_id, item.page))
    }

    /// The item's GUID in the cube, or nothing when it does not go there.
    fn into_cube(&mut self, index: usize, home: Home, stash: &mut Option<&mut Stash>, changed: &mut Vec<usize>) -> io::Result<Option<u32>> {
        match home {
            Home::Own { guid, page, at } => {
                let Some((_, class, _)) = self.own_item(index, guid) else { return Ok(None) };
                let Some(cell) = self.cube_cell(index, class) else { return Ok(None) };
                Ok(self.carry(index, guid, (page, at), (PAGE_CUBE, cell)).then_some(guid))
            }
            Home::Shared { tab, at } => {
                let Some(page) = stash.as_deref_mut().and_then(|stash| stash.pages.get_mut(tab)) else { return Ok(None) };
                let mut found = None;
                for (n, record) in page.items.iter().enumerate() {
                    if position(record)? == at {
                        found = Some(n);
                    }
                }
                let Some(n) = found else { return Ok(None) };
                let mut moved = page.items[n].clone();
                let guid = self.take_shared(index, &mut moved)?;
                if guid.is_some() {
                    page.items.remove(n);
                    if !changed.contains(&tab) {
                        changed.push(tab);
                    }
                }
                Ok(guid)
            }
        }
    }

    /// Makes the item of a shared tab one of the player's own in the cube.
    fn take_shared(&mut self, index: usize, moved: &mut d2_save::layout::d2r_item_lists::Record) -> io::Result<Option<u32>> {
        let save = self.stash_tables(index)?;
        let owner = self.game.clients[index].guid;
        let code = u32::from_le_bytes(d2_save::stash::item_code(&moved.item)?);
        let class = self.area.st.loot.as_ref().and_then(|loot| loot.data.tables.class_from_code(code)).ok_or_else(|| invalid("unknown stash base"))?;
        let Some((x, y)) = self.cube_cell(index, class) else { return Ok(None) };
        let place = moved.item.stored.as_mut().ok_or_else(|| invalid("missing stored position"))?;
        (place.page, place.x, place.y) = (SAVED_CUBE, x as u8, y as u8);
        let saved = [read_record(moved, false, save.as_ref())?];

        let loot = self.area.st.loot.as_mut().ok_or_else(|| invalid("missing stash inventory"))?;
        let data = Arc::clone(&loot.data);
        let inventory = loot.inventory(index);
        let (gold, synced, start, before) = (inventory.gold, inventory.gold_synced, inventory.items.len(), inventory.direct.len());
        let placed = loot.restore_loaded(index, &saved.each_ref().map(|item| item.tree()), gold, owner);
        let inventory = loot.inventory(index);
        inventory.gold_synced = synced;
        let direct = inventory.direct.split_off(before);
        let Some(guid) = placed.first().map(|placed| placed.guid) else { return Ok(None) };
        if let Err(error) = native::bind(&data.tables, &mut inventory.items[start..], &saved) {
            // It stays in its tab only.
            inventory.items.truncate(start);
            return Err(invalid(error));
        }
        for packet in direct {
            self.game.clients[index].queue_packet(&packet);
        }
        Ok(Some(guid))
    }

    fn stash_tables(&self, index: usize) -> io::Result<Arc<d2_tables::TxtSaveTables>> {
        let source = self.slots[index].as_ref().and_then(|slot| slot.stash_source.as_ref());
        source.map(|source| Arc::clone(&source.tables)).ok_or_else(|| invalid("missing stash owner"))
    }

    /// Back to where the item came from.
    fn out_of_cube(&mut self, index: usize, guid: u32, home: Home, stash: &mut Option<&mut Stash>) -> io::Result<()> {
        let cell = |world: &Self| {
            let inventory = world.area.st.loot.as_ref()?.inventories.iter().find(|inventory| inventory.client == index)?;
            inventory.items.iter().find(|item| item.guid == guid).map(|item| item.pos)
        };
        match home {
            Home::Own { page, at, .. } => {
                if let Some(from) = cell(self) {
                    self.carry(index, guid, (PAGE_CUBE, from), (page, at));
                }
            }
            Home::Shared { tab, at } => {
                let save = self.stash_tables(index)?;
                let loot = self.area.st.loot.as_mut().ok_or_else(|| invalid("missing stash inventory"))?;
                let data = Arc::clone(&loot.data);
                let page = stash.as_deref_mut().and_then(|stash| stash.pages.get_mut(tab)).ok_or_else(|| invalid("missing stash tab"))?;
                let Some(item) = loot.inventory(index).items.iter().find(|item| item.guid == guid) else { return Ok(()) };
                let mut back = record(&native::snapshot(&data.tables, item).map_err(invalid)?, save.as_ref())?;
                let place = back.item.stored.as_mut().ok_or_else(|| invalid("missing stored position"))?;
                (place.page, place.x, place.y) = (PAGE_STASH + 1, at.0, at.1);
                let before = loot.inventory(index).direct.len();
                if loot.take_item_to_cursor(index, guid, true, true, false).is_err() {
                    return Err(invalid("the cube kept a stash item"));
                }
                if let Some(gone) = release_hand_item(loot.inventory(index)) {
                    loot.cancel_item_replenish(&gone);
                }
                loot.replenish_timers.remove(&guid);
                page.items.push(back);
                for packet in loot.inventory(index).direct.split_off(before) {
                    self.game.clients[index].queue_packet(&packet);
                }
                self.game.clients[index].refresh_inventory = true;
            }
        }
        Ok(())
    }
}
