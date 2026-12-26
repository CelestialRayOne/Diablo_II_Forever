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

    /// Every column takes what its lowest cell holds now. An empty cell leaves its column as it is.
    fn snapshot_columns(&mut self, tables: &ItemTables, rules: &BeltRules) {
        self.learn_columns(tables, rules);
        let lowest: [Option<[u8; 4]>; COLUMNS] = std::array::from_fn(|index| self.belt_cell(index as i32).map(|item| code(tables, item)));
        let columns = self.belt_memory.iter_mut().flat_map(|memory| &mut memory.columns);
        for (column, code) in columns.zip(lowest) {
            if let Some(code) = code.filter(|_| !column.locked) {
                column.codes = rules.learn(code);
            }
        }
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

/// What the player asks of the belt with a key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BeltKey {
    Fill,
    Snapshot,
}

impl BeltKey {
    pub(crate) fn from_command(command: &[u8]) -> Option<Self> {
        match command {
            b"/belt-fill" => Some(Self::Fill),
            b"/belt-snapshot" => Some(Self::Snapshot),
            _ => None,
        }
    }
}

impl super::ground::Loot {
    /// Fill the belts of all players. Returns the packets for each.
    pub(crate) fn refill_belts(&mut self, mut ready: impl FnMut(usize) -> Option<u32>) -> Vec<(usize, Vec<u8>)> {
        let profile = self.data.tables.data_profile();
        if !profile.is_d2rloader() || !profile.settings().belts.as_ref().is_some_and(|rules| rules.refill) {
            return Vec::new();
        }
        let clients: Vec<usize> = self.inventories.iter().map(|inventory| inventory.client).collect();
        clients.into_iter().filter_map(|client| Some((client, ready(client)?))).flat_map(|(client, player)| self.fill_belt(client, player)).collect()
    }

    /// A belt key of one player. It works without the automatic refill too.
    pub(crate) fn belt_key(&mut self, client: usize, player: u32, key: BeltKey) -> Vec<(usize, Vec<u8>)> {
        let data = std::sync::Arc::clone(&self.data);
        let profile = data.tables.data_profile();
        let Some(rules) = profile.settings().belts.as_ref().filter(|_| profile.is_d2rloader()) else { return Vec::new() };
        match key {
            BeltKey::Fill => self.fill_belt(client, player),
            BeltKey::Snapshot => {
                self.inventory(client).snapshot_columns(&data.tables, rules);
                Vec::new()
            }
        }
    }

    fn fill_belt(&mut self, client: usize, player: u32) -> Vec<(usize, Vec<u8>)> {
        let data = std::sync::Arc::clone(&self.data);
        let Some(rules) = data.tables.data_profile().settings().belts.as_ref() else { return Vec::new() };
        let before = self.inventory(client).direct.len();
        while let Some((guid, cell)) = self.inventory(client).next_refill(&data.tables, rules) {
            self.put_container_item_in_belt(client, player, guid, cell);
            if self.inventory(client).belt_cell(cell).is_none() {
                break;
            }
        }
        self.inventory(client).direct.drain(before..).map(|packet| (client, packet)).collect()
    }
}

#[cfg(test)]
#[path = "belt_refill_tests.rs"]
mod tests;
