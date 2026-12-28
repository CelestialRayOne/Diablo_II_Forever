//! What happens inside the stacks of the materials tab: units that leave a stack, ESR's upgrades
//! (`d2_tables::conversions`) and moves to the belt.

use std::collections::BTreeMap;

use d2_save::layout::d2r_item_lists::Record;
use d2_tables::conversions::{Conversions, Output};

use super::*;
use crate::item::generate;

/// The cube's page in item data.
const CUBE_PAGE: u8 = 4;

/// Makes items and rolls for a change to the stash.
pub(super) trait Workshop {
    /// A new item of `class`, of item level 1.
    fn make(&mut self, class: i32) -> io::Result<Record>;
    /// 0 up to `total`.
    fn roll(&mut self, total: u32) -> u32;
    /// The belt cells that take `count` more items of `class`, as far as there are any.
    fn belt_cells(&mut self, class: i32, count: u32) -> io::Result<Vec<u8>>;
}

/// Works on a copy of the game's loot state, which only an accepted change keeps.
pub(super) struct LootWorkshop<'a> {
    pub(super) loot: &'a mut Loot,
    pub(super) save: &'a TxtSaveTables,
    pub(super) client: usize,
}

impl LootWorkshop<'_> {
    fn item(&mut self, class: i32) -> io::Result<generate::Item> {
        let expansion = self.loot.inventory(self.client).expansion;
        let normal = crate::item::drop::quality::NORMAL;
        let ctx = generate::drop_context(class, normal, -1, 0, -1, 1, (0, 0), expansion, 2);
        let mut item = self.loot.generate_ground_item(&ctx).ok_or_else(|| invalid("a material could not be made"))?;
        item.mode = mode::CONTAINER;
        item.page = 4;
        item.flags |= generate::flag::IDENTIFIED;
        Ok(item)
    }
}

impl Workshop for LootWorkshop<'_> {
    fn make(&mut self, class: i32) -> io::Result<Record> {
        let item = self.item(class)?;
        record(&native::snapshot(&self.loot.data.tables, &item).map_err(invalid)?, self.save)
    }

    fn roll(&mut self, total: u32) -> u32 {
        self.loot.rng.share_game().draw_below(total.min(i32::MAX as u32) as i32)
    }

    fn belt_cells(&mut self, class: i32, count: u32) -> io::Result<Vec<u8>> {
        let mut item = self.item(class)?;
        item.mode = mode::BELT;
        let tables = &self.loot.data.tables;
        let mut inventory = self.loot.inventories.iter().find(|inv| inv.client == self.client).cloned().ok_or_else(|| invalid("missing inventory"))?;
        let mut cells = Vec::new();
        for _ in 0..count {
            let Some(cell) = inventory.find_belt_slot(tables, &item) else { break };
            item.pos = (cell, 0);
            inventory.items.push(item.clone());
            cells.push(cell as u8);
        }
        Ok(cells)
    }
}

/// The materials as numbers, so a whole stack converts at once.
struct Counts {
    now: BTreeMap<i32, u32>,
    most: u32,
}

impl Counts {
    fn add(&mut self, class: i32, count: u32) -> bool {
        let now = self.now.entry(class).or_default();
        let fits = count <= self.most.saturating_sub(*now);
        if fits {
            *now += count;
        }
        fits
    }
}

/// The free cell a new item takes: the leftmost column first.
pub(super) fn free_cell(grid: &mut Grid, size: (u8, u8), bounds: (u8, u8)) -> Option<(u8, u8)> {
    (0..bounds.0).flat_map(|x| (0..bounds.1).map(move |y| (x, y))).find(|&at| grid.reserve(at, size, bounds))
}

impl Draft {
    /// Turn units of `class` into what its recipe makes, once or as often as the stack allows. It ends early where
    /// a result has no room.
    pub(super) fn convert(
        &mut self,
        tables: &ItemTables,
        recipes: &Conversions,
        shop: &mut dyn Workshop,
        (class, down, all): (i32, bool, bool),
    ) -> io::Result<bool> {
        let Some(row) = tables.item(class) else { return Ok(false) };
        let Some(step) = recipes.direction(down).step(row.code().to_le_bytes()) else { return Ok(false) };
        if !self.writable(Tab::Materials) {
            return Ok(false);
        }
        let mut counts = Counts { now: BTreeMap::new(), most: material_limit(tables) };
        for r in &self.stash.materials.items {
            counts.now.insert(self::class(tables, r)?, stack_count(&r.item)?.unwrap_or(0));
        }
        let have = counts.now.get(&class).copied().unwrap_or(0);
        let times = (have / step.consume).min(if all { u32::MAX } else { 1 });
        let known = |code: [u8; 4]| {
            tables.class_from_code(u32::from_le_bytes(code)).filter(|&class| tables.advanced_stash_stackable(class))
        };
        let bounds = self.backpack_bounds;
        let mut grid = Grid::load(tables, &self.backpack, Tab::Backpack, bounds)?;
        let mut done = 0;
        'conversions: while done < times {
            match step.output {
                Output::Stack(code) => {
                    let Some(result) = known(code) else { return Ok(false) };
                    if !counts.add(result, step.produce) {
                        break;
                    }
                }
                Output::Pool(pool) => {
                    let pool = &recipes.pools[pool];
                    let before = counts.now.clone();
                    for _ in 0..step.produce {
                        let result = pool.pick(shop.roll(pool.total())).and_then(known);
                        if !result.is_some_and(|result| counts.add(result, 1)) {
                            counts.now = before;
                            break 'conversions;
                        }
                    }
                }
                Output::Inventory(code) => {
                    let Some(result) = tables.class_from_code(u32::from_le_bytes(code)) else { return Ok(false) };
                    let before = self.backpack.len();
                    for _ in 0..step.produce {
                        let mut made = shop.make(result)?;
                        let Some((x, y)) = free_cell(&mut grid, shape(tables, &made)?, bounds) else {
                            self.backpack.truncate(before);
                            break 'conversions;
                        };
                        place(&mut made, Tab::Backpack, x, y)?;
                        self.backpack.push(made);
                    }
                }
            }
            *counts.now.get_mut(&class).expect("the stack") -= step.consume;
            done += 1;
        }
        if done == 0 {
            return Ok(false);
        }
        let stacks = &mut self.stash.materials.items;
        let mut kept = Vec::with_capacity(stacks.len() + 1);
        for mut r in stacks.drain(..) {
            let count = counts.now.remove(&self::class(tables, &r)?).unwrap_or(0);
            if count > 0 {
                set_stack_count(&mut r.item, Some(count))?;
                kept.push(r);
            }
        }
        for (class, count) in counts.now.into_iter().filter(|&(_, count)| count > 0) {
            let mut r = shop.make(class)?;
            place(&mut r, Tab::Materials, 0, 0)?;
            set_stack_count(&mut r.item, Some(count))?;
            kept.push(r);
        }
        *stacks = kept;
        Ok(true)
    }

    /// Take up to `count` units of a stack to the belt, and what finds no cell there to the backpack.
    pub(super) fn to_belt(&mut self, tables: &ItemTables, shop: &mut dyn Workshop, class: u16, count: u32) -> io::Result<bool> {
        self.take_units(tables, shop, class, count, false)
    }

    /// Take up to `count` units of a stack to the cube, which the player must have.
    pub(super) fn to_cube(&mut self, tables: &ItemTables, shop: &mut dyn Workshop, class: u16, count: u32) -> io::Result<bool> {
        let owned = self.backpack.iter().chain(&self.personal).any(|r| item_code(&r.item).is_ok_and(|code| code == *b"box "));
        if owned { self.take_units(tables, shop, class, count, true) } else { Ok(false) }
    }

    fn take_units(&mut self, tables: &ItemTables, shop: &mut dyn Workshop, class: u16, count: u32, cube: bool) -> io::Result<bool> {
        let id = i32::from(class);
        let stacks = &mut self.stash.materials.items;
        let Some(index) = stacks.iter().position(|r| self::class(tables, r).ok() == Some(id)) else { return Ok(false) };
        let have = stack_count(&stacks[index].item)?.unwrap_or(0);
        let wanted = count.min(have);
        let cells = if cube { Vec::new() } else { shop.belt_cells(id, wanted)? };
        let (page, items, bounds) = if cube { (CUBE_PAGE, &mut self.cube, self.cube_bounds) } else { (1, &mut self.backpack, self.backpack_bounds) };
        let mut grid = Grid::default().fill(tables, items, page, bounds)?;
        let mut moved = 0;
        while moved < wanted {
            let mut unit = leaving(tables, shop, &stacks[index])?;
            match cells.get(moved as usize) {
                Some(&cell) => {
                    let at = unit.item.stored.as_mut().ok_or_else(|| invalid("missing stored position"))?;
                    (at.page, at.x, at.y) = (0, cell, 0);
                    unit.item.mode = d2_items::item_codec::MODE_BELT as _;
                    self.belt.push(unit);
                }
                None => {
                    let Some((x, y)) = free_cell(&mut grid, shape(tables, &unit)?, bounds) else { break };
                    place(&mut unit, Tab::Backpack, x, y)?;
                    unit.item.stored.as_mut().ok_or_else(|| invalid("missing stored position"))?.page = page;
                    items.push(unit);
                }
            }
            moved += 1;
        }
        if moved == have {
            stacks.remove(index);
        } else {
            set_stack_count(&mut stacks[index].item, Some(have - moved))?;
        }
        Ok(moved > 0)
    }
}

/// The item a unit of `stack` becomes when it leaves. A stack only counts, so it is a new item of level 1.
pub(super) fn leaving(tables: &ItemTables, shop: &mut dyn Workshop, stack: &Record) -> io::Result<Record> {
    if stack.item.compact.is_none() {
        return shop.make(class(tables, stack)?);
    }
    let mut unit = stack.clone();
    // An unstacked material still carries the count field.
    set_stack_count(&mut unit.item, Some(0))?;
    Ok(unit)
}
