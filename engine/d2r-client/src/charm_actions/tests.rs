use super::*;
use d2_items::items::{
    BodyLoc, InvPage, ItemAction, ItemBase, ItemBits, ItemCode, ItemFlags, ItemLocation, ItemMode, ItemPacket, ItemStop,
};
use d2r_assets::item_catalog::{ARMOR, CatalogFiles, ITEMS_JSON, ITEMTYPES, ItemCatalog, MISC, STRING_FILES, WEAPONS};
use std::{collections::HashMap, sync::Arc};

struct Files(HashMap<&'static str, &'static str>);

impl CatalogFiles for Files {
    fn read(&self, rel: &str) -> Result<Vec<u8>, String> {
        self.0.get(rel).map(|s| s.as_bytes().to_vec()).ok_or_else(|| format!("{rel}: not found"))
    }
    fn contains(&self, _: &str) -> bool {
        false
    }
}

const SIZE: (u8, u8) = (8, 8);
/// A 1 x 3 and a 1 x 1 charm of the backpack, a cap, and a charm of the page at 2,2.
const LONG: u32 = 10;
const SMALL: u32 = 11;
const CAP: u32 = 12;
const WORN: u32 = 13;

fn items() -> LiveItems {
    let files = Files([
        (WEAPONS, "name\ttype\tcode\tnamestr\tinvwidth\tinvheight\tinvfile\n"),
        (ARMOR, "name\ttype\tcode\tnamestr\tinvwidth\tinvheight\tinvfile\nCap\thelm\tcap\tcap\t2\t2\tinvcap\n"),
        (MISC, "name\ttype\tcode\tnamestr\tinvwidth\tinvheight\tinvfile\nLong\tchar\tcm3\tcm3\t1\t3\tinvch\nSmall\tchar\tcm1\tcm1\t1\t1\tinvch\n"),
        (ITEMTYPES, "ItemType\tCode\tEquiv1\tEquiv2\nCharm\tchar\t\t\nHelm\thelm\t\t\n"),
        (ITEMS_JSON, "[]"),
        (STRING_FILES[0], "[]"),
    ].into());
    let mut items = LiveItems::new(Some(Arc::new(ItemCatalog::load(&files, "enUS"))));
    items.set_player(1);
    items.set_bag_size([10, 4]);
    for (id, code, x, y, page) in [
        (LONG, b"cm3 ", 0, 0, InvPage::Inventory),
        (SMALL, b"cm1 ", 1, 0, InvPage::Inventory),
        (CAP, b"cap ", 2, 0, InvPage::Inventory),
        (WORN, b"cm1 ", 2, 2, InvPage::Other(PAGE)),
    ] {
        put(&mut items, id, code, ItemMode::Stored, ItemLocation::Stored { body_loc: BodyLoc::None, x, y, page: Some(page) });
    }
    items
}

fn put(items: &mut LiveItems, id: u32, code: &[u8; 4], mode: ItemMode, location: ItemLocation) {
    let item = ItemBits {
        flags: Some(ItemFlags(ItemFlags::IDENTIFIED | ItemFlags::ITEM)),
        format: Some(101),
        mode: Some(mode),
        location: Some(location),
        base: Some(ItemBase::Code(ItemCode(*code))),
        stop: Some(ItemStop::Tables),
        ..ItemBits::default()
    };
    items.apply(&ItemPacket { opcode: 0x9c, action: ItemAction::PutInContainer, length: 0, component: 0, item_id: id, owner: None, item });
}

fn on_page(items: &LiveItems, item_id: u32, x: u8, y: u8) -> Result<Vec<ItemCommand>, CharmRejected> {
    plan(items, CharmMove { item_id, to: CharmTarget::Page { x, y } }, SIZE)
}

#[test]
fn a_charm_moves_between_the_backpack_and_the_page() {
    let items = items();
    let place = |id, x, y, page| ItemCommand::PlaceCursorItem { item: ItemGuid(id), cell: GridCell { x, y }, page };
    let lift = |id| ItemCommand::PickUpStoredItem { item: ItemGuid(id) };
    assert_eq!(on_page(&items, LONG, 7, 5), Ok(vec![lift(LONG), place(LONG, 7, 5, StoragePage::Charms)]));
    assert_eq!(plan(&items, CharmMove { item_id: WORN, to: CharmTarget::Cursor }, SIZE), Ok(vec![lift(WORN)]));
    assert_eq!(plan(&items, CharmMove { item_id: WORN, to: CharmTarget::Bag { x: 9, y: 3 } }, SIZE), Ok(vec![lift(WORN), place(WORN, 9, 3, StoragePage::Inventory)]));
}

#[test]
fn what_the_server_refuses_is_not_sent() {
    let items = items();
    assert_eq!(on_page(&items, CAP, 0, 0), Err(CharmRejected::NotACharm));
    assert_eq!(on_page(&items, LONG, 7, 6), Err(CharmRejected::OutOfPage));
    assert_eq!(on_page(&items, LONG, 2, 1), Err(CharmRejected::Move(MoveRejected::Overlaps(WORN))), "only the cursor item swaps");
    assert!(plan(&items, CharmMove { item_id: WORN, to: CharmTarget::Bag { x: 0, y: 2 } }, SIZE).is_err(), "taken by the long charm");
    assert_eq!(on_page(&items, 99, 0, 0), Err(CharmRejected::Move(MoveRejected::UnknownItem)));
}

#[test]
fn a_charm_on_the_cursor_changes_places_with_one_of_the_page() {
    let mut items = items();
    put(&mut items, LONG, b"cm3 ", ItemMode::OnCursor, ItemLocation::Stored { body_loc: BodyLoc::None, x: 0, y: 0, page: None });
    let swap = ItemCommand::SwapCursorWithStored { cursor: ItemGuid(LONG), stored: ItemGuid(WORN), cell: GridCell { x: 2, y: 1 } };
    assert_eq!(on_page(&items, LONG, 2, 1), Ok(vec![swap]));
    assert_eq!(on_page(&items, SMALL, 0, 0), Err(CharmRejected::Move(MoveRejected::CursorBusy(LONG))));
}
