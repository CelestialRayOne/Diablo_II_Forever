//! Item moves of the charm inventory (page 6), planned for the one item sequencer
//! (`crate::inventory_actions::InventoryActions::on_charm_move`) with the game's own item commands.
//!
//! The page needs no open window on the server, so it takes items anywhere. An item goes there from the cursor (0x18,
//! or 0x1F over one other item) or from the backpack (0x19 first). Everything the server refuses is refused here,
//! too: a refused place is not answered.

use d2_gs::item_commands::{GridCell, ItemCommand, ItemGuid, StoragePage};
use d2_tables::charm_page::PAGE;

use crate::live_items::{LiveItem, LiveItems, MoveRejected, Place};

/// Where an item of the charm page, the backpack or the cursor goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CharmTarget {
    Cursor,
    Page { x: u8, y: u8 },
    Bag { x: u8, y: u8 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CharmMove {
    pub item_id: u32,
    pub to: CharmTarget,
}

/// Why a move was not started. Nothing was sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CharmRejected {
    /// The page takes nothing but charms.
    NotACharm,
    OutOfPage,
    Move(MoveRejected),
}

impl From<MoveRejected> for CharmRejected {
    fn from(why: MoveRejected) -> Self {
        Self::Move(why)
    }
}

/// The ordered commands of `request` on a page of `size` cells.
pub fn plan(items: &LiveItems, request: CharmMove, size: (u8, u8)) -> Result<Vec<ItemCommand>, CharmRejected> {
    use MoveRejected as R;
    let item = items.get(request.item_id).ok_or(R::UnknownItem)?;
    if !items.is_local(item) {
        return Err(R::NotTheCharacters.into());
    }
    let (id, guid) = (item.id, ItemGuid(item.id));
    let mut steps = Vec::new();
    match items.cursor() {
        Some(cursor) if cursor.id == id => {}
        Some(cursor) => return Err(R::CursorBusy(cursor.id).into()),
        None if matches!(item.place, Place::Bag { .. } | Place::Extra { page: PAGE, .. }) => steps.push(ItemCommand::PickUpStoredItem { item: guid }),
        None => return Err(R::Stale.into()),
    }
    let cell = |x: u8, y: u8| GridCell { x: x.into(), y: y.into() };
    match request.to {
        CharmTarget::Cursor => {}
        CharmTarget::Bag { x, y } => {
            items.check_bag_fit(items.size_of(item).ok_or(R::UnknownSize)?, x, y, &[id])?;
            steps.push(ItemCommand::PlaceCursorItem { item: guid, cell: cell(x, y), page: StoragePage::Inventory });
        }
        CharmTarget::Page { x, y } => {
            if !items.entry(item).is_some_and(|row| row.is_type("char")) {
                return Err(CharmRejected::NotACharm);
            }
            let [w, h] = items.size_of(item).ok_or(R::UnknownSize)?;
            if u16::from(x) + u16::from(w) > size.0.into() || u16::from(y) + u16::from(h) > size.1.into() {
                return Err(CharmRejected::OutOfPage);
            }
            let covered = covered(items, item, [w, h], (x, y));
            steps.push(match covered[..] {
                [] => ItemCommand::PlaceCursorItem { item: guid, cell: cell(x, y), page: StoragePage::Charms },
                [other] if steps.is_empty() => ItemCommand::SwapCursorWithStored { cursor: guid, stored: ItemGuid(other), cell: cell(x, y) },
                [other, ..] => return Err(R::Overlaps(other).into()),
            });
        }
    }
    if steps.is_empty() {
        return Err(R::SameLocation.into());
    }
    Ok(steps)
}

/// The page's other items under a footprint.
fn covered(items: &LiveItems, item: &LiveItem, [w, h]: [u8; 2], (x, y): (u8, u8)) -> Vec<u32> {
    let meets = |a: u8, long: u8, b: u8, other: u8| u16::from(a) < u16::from(b) + u16::from(other) && u16::from(b) < u16::from(a) + u16::from(long);
    let mut ids: Vec<u32> = items.items().filter(|i| i.id != item.id && items.is_local(i)).filter_map(|i| {
        let Place::Extra { page: PAGE, x: column, y: row } = i.place else { return None };
        let size = items.size_of(i).unwrap_or([1, 1]);
        (meets(x, w, column, size[0]) && meets(y, h, row, size[1])).then_some(i.id)
    }).collect();
    ids.sort_unstable();
    ids
}

#[cfg(test)]
mod tests;
