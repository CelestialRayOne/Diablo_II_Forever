//! ESR's Rerolling Orb key. `/store-orb <choices>` puts the orb into the empty cube, feeds it the chosen items one
//! by one through the cube's recipes and puts it back. The moves are those of a player, so their rules hold.

use std::{io, sync::Arc};

use d2_gs::d2gs_messages::{ClientMessage, c2s};
use d2_save::stash::Stash;
use d2_tables::orb_store::{Choices, OrbStore, Skip};

use super::shared_stash::{invalid, position};
use super::{LiveWorld, Peer};
use crate::character::native_items::{read_record, record};
use crate::item::esr_crafting::is_a;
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

/// Where an item lies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Home {
    Own { guid: u32, page: u8, at: (i32, i32) },
    Shared { tab: usize, at: (u8, u8) },
}

fn is_any(tables: &ItemTables, class: i32, types: &[String]) -> bool {
    types.iter().any(|code| is_a(tables, class, code))
}

fn wanted(tables: &ItemTables, rules: &OrbStore, choices: Choices, class: i32, quality: i32) -> bool {
    choices.categories(quality).any(|category| is_any(tables, class, &rules.categories[category]))
}

/// What one press works on.
struct Plan {
    orb: Home,
    items: Vec<Home>,
}

impl LiveWorld {
    /// False when the text is no choice at all.
    pub(super) fn orb_command(&mut self, index: usize, text: &str) -> bool {
        let Some(choices) = text.parse().ok().filter(|&bits: &u32| bits < 1 << Choices::BITS).map(Choices) else { return false };
        let Some(slot) = self.slots[index].as_mut() else { return false };
        if slot.stash_source.is_some() {
            // The stash of the account is not at hand here.
            slot.orb_press = Some(choices);
        } else if let Err(error) = self.store_in_orb(index, choices, None) {
            eprintln!("live world: the Rerolling Orb stopped: {error}");
        }
        true
    }

    /// Runs a press that waited for the shared stash. The tabs it changed.
    pub fn press_orb(&mut self, peer: Peer, stash: &mut Stash) -> io::Result<Vec<usize>> {
        let Some(index) = self.index(peer) else { return Ok(Vec::new()) };
        let Some(choices) = self.slots[index].as_mut().and_then(|slot| slot.orb_press.take()) else { return Ok(Vec::new()) };
        self.store_in_orb(index, choices, Some(stash))
    }

    fn store_in_orb(&mut self, index: usize, choices: Choices, mut stash: Option<&mut Stash>) -> io::Result<Vec<usize>> {
        let mut changed = Vec::new();
        let Some(plan) = self.plan_orb(index, choices, stash.as_deref())? else { return Ok(changed) };
        let Some(mut orb) = self.into_cube(index, plan.orb, &mut stash, &mut changed)? else { return Ok(changed) };
        for home in plan.items {
            let Some(guid) = self.into_cube(index, home, &mut stash, &mut changed)? else { break };
            self.cube_transmute(index);
            let cube = self.cube_contents(index);
            let left = cube.iter().any(|&(held, _)| held == guid);
            if left {
                // No recipe took it, for example because the orb is full.
                self.out_of_cube(index, guid, home, &mut stash)?;
            }
            let Some(&(now, _)) = cube.iter().find(|(_, is_orb)| *is_orb) else { return Ok(changed) };
            orb = now;
            if left {
                break;
            }
        }
        self.out_of_cube(index, orb, plan.orb, &mut stash)?;
        Ok(changed)
    }

    /// Nothing without an empty cube, an orb and a chosen item.
    fn plan_orb(&self, index: usize, choices: Choices, stash: Option<&Stash>) -> io::Result<Option<Plan>> {
        let Some(peer) = self.slots[index].as_ref().map(|slot| slot.peer) else { return Ok(None) };
        let Some(loot) = self.area.st.loot.as_ref() else { return Ok(None) };
        let tables = &loot.data.tables;
        let Some(rules) = tables.data_profile().settings().orb_store.as_ref() else { return Ok(None) };
        let Some(inventory) = loot.inventories.iter().find(|inventory| inventory.client == index) else { return Ok(None) };
        if inventory.hand_item().is_some() || self.stash_session_ready(index, inventory).is_none() {
            return Ok(None);
        }
        let open = self.stash_owner(peer).is_ok() && self.stash_access(index, inventory).is_some();
        let (mut cube, mut orb, mut items) = (false, None::<(u8, Home)>, Vec::new());
        let mut take_orb = |rank: u8, home| {
            if orb.is_none_or(|(best, _)| rank < best) {
                orb = Some((rank, home));
            }
        };
        for item in inventory.items.iter().filter(|item| item.mode == mode::CONTAINER) {
            let skip = match item.page {
                PAGE_CUBE => return Ok(None),
                PAGE_INVENTORY => Skip::Inventory,
                PAGE_STASH if open => Skip::PersonalTab,
                _ => continue,
            };
            let home = Home::Own { guid: item.guid, page: item.page, at: item.pos };
            if item.code == CUBE_CODE {
                cube = true;
            } else if is_any(tables, item.class_id, &rules.orbs) {
                take_orb(u8::from(item.page == PAGE_STASH), home);
            } else if !choices.skips(skip) && wanted(tables, rules, choices, item.class_id, item.quality) {
                items.push(home);
            }
        }
        for (tab, page) in stash.filter(|_| open).iter().flat_map(|stash| stash.pages.iter().enumerate()) {
            let save = &self.slots[index].as_ref().and_then(|slot| slot.stash_source.as_ref()).ok_or_else(|| invalid("missing stash owner"))?.tables;
            for record in &page.items {
                let saved = read_record(record, false, save.as_ref())?;
                let code = u32::from_le_bytes(d2_save::stash::item_code(&record.item)?);
                let class = tables.class_from_code(code).ok_or_else(|| invalid("unknown stash base"))?;
                let home = Home::Shared { tab, at: position(record)? };
                if is_any(tables, class, &rules.orbs) {
                    take_orb(2, home);
                } else if !choices.skips(Skip::SharedStash)
                    && let Some(ext) = &saved.item.ext
                    && wanted(tables, rules, choices, class, ext.quality.number() as i32)
                {
                    items.push(home);
                }
            }
        }
        Ok(orb.filter(|_| cube && !items.is_empty()).map(|(_, orb)| Plan { orb, items }))
    }

    /// The items in the cube, and which of them are orbs.
    fn cube_contents(&self, index: usize) -> Vec<(u32, bool)> {
        let Some(loot) = self.area.st.loot.as_ref() else { return Vec::new() };
        let tables = &loot.data.tables;
        let Some(rules) = tables.data_profile().settings().orb_store.as_ref() else { return Vec::new() };
        let items = loot.inventories.iter().filter(|inventory| inventory.client == index).flat_map(|inventory| &inventory.items);
        items
            .filter(|item| item.mode == mode::CONTAINER && item.page == PAGE_CUBE)
            .map(|item| (item.guid, is_any(tables, item.class_id, &rules.orbs)))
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
        native::bind(&data.tables, &mut inventory.items[start..], &saved).map_err(invalid)?;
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
