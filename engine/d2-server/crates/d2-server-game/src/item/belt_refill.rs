//! ESR's belt: potions of the backpack fill the cells that empty, and a column remembers what it holds.

use d2_tables::belts::{BeltRules, COLUMNS, Column};

use super::generate::{Item, mode};
use super::inv_ops::is_beltable_1x1;
use super::pickup::{Inventory, PAGE_INVENTORY};
use super::tables::ItemTables;

/// What each column of one player's belt takes, until the player leaves the game.
#[derive(Clone, Debug)]
pub(crate) struct BeltMemory {
    columns: [Column; COLUMNS],
    /// The potions of the lowest cells when the columns last learned.
    seen: [Option<u32>; COLUMNS],
}

fn code(tables: &ItemTables, item: &Item) -> [u8; 4] {
    tables.item(item.class_id).map_or([0; 4], |row| row.code().to_le_bytes())
}

impl Inventory {
    /// A potion that arrives in a lowest cell decides what its column takes, unless the column takes it already.
    fn learn_columns(&mut self, tables: &ItemTables, rules: &BeltRules) {
        let mut memory = self.belt_memory.take().unwrap_or_else(|| BeltMemory { columns: rules.columns.clone(), seen: [None; COLUMNS] });
        for (index, (column, seen)) in memory.columns.iter_mut().zip(&mut memory.seen).enumerate() {
            let Some(item) = self.belt_cell(index as i32) else {
                *seen = None;
                continue;
            };
            let code = code(tables, item);
            if seen.replace(item.guid) != Some(item.guid) && !column.locked && !column.codes.contains(&code) {
                column.codes = rules.learn(code);
            }
        }
        self.belt_memory = Some(memory);
    }

    /// The next potion of the backpack that a column wants, and its cell.
    pub(super) fn next_refill(&mut self, tables: &ItemTables, rules: &BeltRules) -> Option<(u32, i32)> {
        if self.items.iter().all(|item| item.mode != mode::BELT) && self.belt_memory.is_none() {
            return None;
        }
        self.learn_columns(tables, rules);
        // The player may be about to put this item into the belt.
        if self.hand_item().is_some() {
            return None;
        }
        let boxes = self.belt_boxes(tables)?;
        let columns = &self.belt_memory.as_ref()?.columns;
        (0..boxes).filter(|&cell| self.belt_cell(cell).is_none()).find_map(|cell| {
            let column = &columns[cell as usize % COLUMNS];
            column.codes.iter().find_map(|&wanted| {
                let stock = self.items.iter().find(|item| {
                    item.mode == mode::CONTAINER && item.page == PAGE_INVENTORY && code(tables, item) == wanted && is_beltable_1x1(tables, item)
                })?;
                Some((stock.guid, cell))
            })
        })
    }
}

impl super::ground::Loot {
    /// Fill the belts of all players. Returns the packets for each.
    pub(crate) fn refill_belts(&mut self, mut ready: impl FnMut(usize) -> Option<u32>) -> Vec<(usize, Vec<u8>)> {
        let data = std::sync::Arc::clone(&self.data);
        let profile = data.tables.data_profile();
        let Some(rules) = profile.settings().belts.as_ref().filter(|rules| rules.refill && profile.is_d2rloader()) else { return Vec::new() };
        let mut packets = Vec::new();
        for index in 0..self.inventories.len() {
            let client = self.inventories[index].client;
            let Some(player) = ready(client) else { continue };
            let before = self.inventories[index].direct.len();
            while let Some((guid, cell)) = self.inventories[index].next_refill(&data.tables, rules) {
                self.put_container_item_in_belt(client, player, guid, cell);
                if self.inventories[index].belt_cell(cell).is_none() {
                    break;
                }
            }
            packets.extend(self.inventories[index].direct.drain(before..).map(|packet| (client, packet)));
        }
        packets
    }
}
