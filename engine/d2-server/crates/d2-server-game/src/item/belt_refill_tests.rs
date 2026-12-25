use super::*;
use crate::item::esr_data_tests::DATA;
use crate::item::ground::Loot;
use crate::item::item_save_replenish_tests::make_item;

fn belt_item(guid: u32, code: &[u8; 4], cell: i32) -> Item {
    let mut item = make_item(&DATA.tables, guid, code, mode::BELT, 0xFF, 0);
    item.pos = (cell, 0);
    item
}

fn belt(loot: &mut Loot) -> Vec<Option<u32>> {
    (0..COLUMNS as i32).map(|cell| loot.inventory(0).belt_cell(cell).map(|item| item.guid)).collect()
}

#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_data_the_belt_keys_learn_and_fill() {
    let mut loot = Loot::new(std::sync::Arc::clone(&DATA), 1);
    loot.set_native_inventory_owner(0, 0, 3).unwrap();
    let columns = [
        Column { codes: vec![*b"05p "], locked: false },
        Column { codes: vec![*b"05p "], locked: true },
        Column { codes: vec![*b"02p "], locked: false },
        Column::default(),
    ];
    let mut lesser = make_item(&DATA.tables, 3, b"01p ", mode::CONTAINER, PAGE_INVENTORY, 0);
    lesser.pos = (4, 0);
    let mut skill = make_item(&DATA.tables, 4, b"02p ", mode::CONTAINER, PAGE_INVENTORY, 0);
    skill.pos = (5, 0);
    let inventory = loot.inventory(0);
    inventory.items.extend([belt_item(1, b"18p ", 0), belt_item(2, b"18p ", 1), lesser, skill]);
    inventory.belt_memory = Some(BeltMemory { columns, seen: [Some(1), Some(2), None, None] });

    assert!(loot.belt_key(0, 1, BeltKey::Snapshot).is_empty());
    let columns = &loot.inventory(0).belt_memory.as_ref().unwrap().columns;
    assert_eq!(columns[0].codes, [*b"18p ", *b"01p "], "the family of what lies there");
    assert_eq!(columns[1].codes, [*b"05p "], "a locked column keeps its list");
    assert_eq!(columns[2].codes, [*b"02p "], "an empty column keeps its list");
    assert_eq!(belt(&mut loot), [Some(1), Some(2), None, None], "learning moves nothing");

    // The potion of the first column is drunk.
    loot.inventory(0).items.retain(|item| item.guid != 1);
    assert!(!loot.belt_key(0, 1, BeltKey::Fill).is_empty());
    assert_eq!(belt(&mut loot), [Some(3), Some(2), Some(4), None]);
}

#[test]
fn belt_commands_are_exact() {
    assert_eq!(BeltKey::from_command(b"/belt-fill"), Some(BeltKey::Fill));
    assert_eq!(BeltKey::from_command(b"/belt-snapshot"), Some(BeltKey::Snapshot));
    assert_eq!(BeltKey::from_command(b"/belt"), None);
}
