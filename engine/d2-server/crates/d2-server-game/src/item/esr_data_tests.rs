//! ESR's item rules on its real tables. The package replaces files for the whole process, so these run on their own:
//! `cargo test -p d2-server-game --lib esr_data -- --ignored --test-threads 1`.

use std::{env, path::PathBuf, sync::{Arc, LazyLock}};

use super::cube::{CubeHost, CubePlayer, LocalDate, PAGE_CUBE, SpecialOutput, StatRead};
use super::drop::quality;
use super::generate::{self, GenContext, Item, mode};
use super::ground::{Loot, LootData};
use super::item_save_replenish_tests::make_item;
use d2_tables::DataProfile;

fn path(name: &str) -> PathBuf {
    PathBuf::from(env::var_os(name).unwrap_or_else(|| panic!("{name} is not set")))
}

/// ESR's package over the installed game.
pub(crate) fn source() -> crate::data_source::DataSource {
    LazyLock::force(&MODS);
    crate::data_source::DataRoot::native_d2r(path("D2_SERVER_TEST_DATA_D2R"))
        .with_data_profile(DataProfile::D2rLoader).unwrap().open(true).unwrap()
}

static MODS: LazyLock<()> = LazyLock::new(|| {
    let mods = crate::mods::init_server_mods(Some(&path("D2_SERVER_ESR_MODS_DIR")), false, None).unwrap();
    // The package stays in place until the process ends.
    std::mem::forget(mods);
});

static DATA: LazyLock<Arc<LootData>> = LazyLock::new(|| Arc::new(LootData::load(&mut source()).unwrap()));

struct Host;

impl CubeHost for Host {
    fn local_date(&mut self) -> LocalDate {
        LocalDate::default()
    }
    fn player_stat(&mut self, _: StatRead, _: i32) -> i32 {
        0
    }
    fn special_output(&mut self, _: SpecialOutput) -> bool {
        false
    }
}

fn context(class_id: i32, quality: i32) -> GenContext {
    GenContext {
        class_id, quality, file_index: -1, flags: 0x10, item_level: 80, pos: (0, 0), item_format: 0x65, expansion: true,
        difficulty: 0, closed_non_ladder: false, source_class: None, source_is_player: false,
    }
}

fn values(item: &Item) -> Vec<(u32, i32)> {
    let mut all: Vec<_> = item.mods.iter().flat_map(|list| list.stats.iter().map(|&(key, value)| (key.stat(), value))).collect();
    all.sort_unstable();
    all
}

#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_data_the_everburning_halo_makes_a_branded_copy() {
    let data = Arc::clone(&DATA);
    let mut loot = Loot::new(Arc::clone(&data), 1);
    loot.set_native_inventory_owner(0, 0, 3).unwrap();
    let ring = data.tables.class_from_code(u32::from_le_bytes(*b"rin ")).unwrap();
    let mut item = generate::create_item_instance(&data.tables, &mut loot.rng, &context(ring, quality::RARE)).unwrap();
    (item.mode, item.page, item.pos) = (mode::CONTAINER, PAGE_CUBE, (0, 0));
    let original = values(&item);
    assert!(!original.is_empty());
    let mut halo = make_item(&data.tables, 900, b"u40 ", mode::CONTAINER, PAGE_CUBE, 0);
    halo.pos = (1, 0);
    loot.inventory(0).items.extend([item, halo]);
    let player = CubePlayer { guid: 1, class_id: 0, level: 90, difficulty: 0, expansion: true, item_format: 0x65, ladder_excluded: false };
    let result = loot.transmute(0, &player, &mut Host);
    assert!(result.recipe.is_some(), "the recipe matches");
    let made: Vec<_> = loot.inventory(0).items.iter().map(values).collect();
    assert_eq!(made.len(), 2, "the ring and its copy");
    assert!(made.contains(&original), "one is as it was");
    let copy = made.iter().find(|v| **v != original).expect("the copy is branded");
    let extra: Vec<_> = copy.iter().filter(|v| !original.contains(v)).collect();
    assert_eq!((copy.len(), extra.len(), extra[0].1), (original.len() + 1, 1, 1));
    let guids: Vec<_> = loot.inventory(0).items.iter().map(|i| i.guid).collect();
    assert_ne!(guids[0], guids[1]);
}

#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_data_superior_rows_follow_their_frequency_and_types() {
    let data = Arc::clone(&DATA);
    let mut loot = Loot::new(Arc::clone(&data), 1);
    let belt = data.tables.class_from_code(u32::from_le_bytes(*b"lbl ")).unwrap();
    let mut rolls = std::collections::BTreeMap::new();
    const ITEMS: i32 = 20_000;
    for _ in 0..ITEMS {
        let item = generate::create_item_instance(&data.tables, &mut loot.rng, &context(belt, quality::SUPERIOR)).unwrap();
        assert_eq!(item.quality, quality::SUPERIOR);
        *rolls.entry(item.file_index).or_insert(0) += 1;
    }
    // Worked out from the text tables: a belt may use 49 rows, whose frequencies add up to 6,716.
    for (row, frequency) in [(0, 125), (6, 500), (13, 50), (69, 15), (95, 500), (116, 5), (139, 125), (142, 500)] {
        let (got, want) = (rolls.get(&row).copied().unwrap_or(0), ITEMS * frequency / 6716);
        assert!((got - want).abs() < 8 + want / 5, "row {row}: {got} rolls, about {want} expected");
    }
    let allowed = [0..=0, 3..=3, 6..=8, 10..=19, 27..=27, 29..=29, 69..=71, 77..=79, 95..=110, 114..=117, 138..=145];
    assert!(rolls.keys().all(|row| allowed.iter().any(|rows| rows.contains(row))), "{rolls:?}");
}

#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_data_charms_take_no_sockets_from_larzuk() {
    let charm = make_item(&DATA.tables, 1, b"cm3 ", mode::CONTAINER, 0, 0);
    assert!(!crate::npc::store::can_have_sockets(&DATA.tables, &charm));
    let helm = make_item(&DATA.tables, 2, b"hlm ", mode::CONTAINER, 0, 0);
    assert!(crate::npc::store::can_have_sockets(&DATA.tables, &helm));
}

#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_data_only_cows_drop_the_cow_set() {
    let data = Arc::clone(&DATA);
    let mut loot = Loot::new(Arc::clone(&data), 1);
    // Rows 239 to 241 of setitems.txt are the Cow King's helm, armor and boots.
    for code in [b"ydw ", b"yar ", b"ybt "] {
        let class = data.tables.class_from_code(u32::from_le_bytes(*code)).unwrap();
        let mut cow_items = |flags| {
            (0..200).filter(|_| {
                let ctx = GenContext { flags: 0x10 | flags, item_level: 99, ..context(class, quality::SET) };
                let item = generate::create_item_instance(&data.tables, &mut loot.rng, &ctx).unwrap();
                item.quality == quality::SET && (239..=241).contains(&item.file_index)
            }).count()
        };
        assert_eq!(cow_items(0), 0);
        assert!(cow_items(generate::flag::RELOAD) > 0);
    }
}

#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_data_elixirs_carry_up_to_six_stats() {
    let row = |code: &[u8; 4]| DATA.tables.item(DATA.tables.class_from_code(u32::from_le_bytes(*code)).unwrap()).unwrap();
    let stats = |code| {
        let row = row(code);
        (0..row.spell_slots()).map(|i| row.spell_stat(i)).filter(|&stat| stat >= 0).collect::<Vec<_>>()
    };
    assert_eq!(stats(b"01p "), [0, 2, 3, 1], "strength, dexterity, vitality and energy");
    assert_eq!(stats(b"13p ").len(), 6);
    let formulas: Vec<u32> = (0..6).map(|i| row(b"13p ").spell_calc(i)).collect();
    assert!(formulas.iter().all(|&at| (at as usize) < DATA.items_code.len()), "{formulas:?}");
    assert_eq!(stats(b"hp1 ").len(), 1, "a potion keeps its one stat");
}

#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_data_staff_skills_never_need_more_than_the_item() {
    let data = Arc::clone(&DATA);
    let mut loot = Loot::new(Arc::clone(&data), 1);
    // A short staff needs no level, and a gnarled staff's upgrades do.
    let mut highest = std::collections::BTreeMap::new();
    for code in [b"sst ", b"8ss ", b"6ss "] {
        let class = data.tables.class_from_code(u32::from_le_bytes(*code)).unwrap();
        let limit = i32::from(data.tables.item(class).unwrap().level_req()).max(1);
        let mut skills = 0;
        for _ in 0..600 {
            let item = generate::create_item_instance(&data.tables, &mut loot.rng, &GenContext { item_level: 99, ..context(class, quality::NORMAL) }).unwrap();
            for (key, _) in item.mods.iter().flat_map(|list| &list.stats).filter(|(key, _)| key.stat() == 107) {
                let needs = i32::from(data.tables.affix.skill(key.layer() as i32).unwrap().req_level);
                assert!(needs <= limit, "{}: a level {needs} skill on a level {limit} item", String::from_utf8_lossy(code));
                highest.entry(limit).and_modify(|h: &mut i32| *h = needs.max(*h)).or_insert(needs);
                skills += 1;
            }
        }
        assert!(skills > 100, "{skills}");
    }
    eprintln!("{highest:?}");
}

#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_data_only_one_aegis_and_one_grouped_charm_work() {
    let data = Arc::clone(&DATA);
    let t = &data.tables;
    // The numbers the weapon block rule uses.
    assert_eq!([b"h2h ", b"swor"].map(|code| t.type_from_code(code)), [Some(68), Some(30)]);

    let mut loot = Loot::new(Arc::clone(&data), 1);
    let mut unique = |name: &[u8]| {
        let at = t.uniques.iter().position(|row| row.name == name).unwrap();
        let class = t.class_from_code(t.uniques[at].code).unwrap();
        // A drop names a unique by its row plus one.
        let context = GenContext { item_level: 130, file_index: at as i32 + 1, ..context(class, quality::UNIQUE) };
        let item = generate::create_item_instance(t, &mut loot.rng, &context).unwrap();
        assert_eq!((item.quality, item.file_index), (quality::UNIQUE, at as i32), "{}", String::from_utf8_lossy(name));
        item
    };
    for name in [b"Eternal Hourglass".as_slice(), b"Hellfire Torch"] {
        unique(name);
    }
    let aegis = unique(b"Aegis");
    let worn = Item { guid: 1, mode: mode::EQUIPMENT, body_loc: 5, ..aegis.clone() };
    let new = Item { guid: 2, mode: mode::CONTAINER, ..aegis };
    assert!(t.equip_once(&new));
    assert!(super::socket::can_wear(t, &new, &[], &[]));
    assert!(!super::socket::can_wear(t, &new, &[worn.clone()], &[]));
    assert!(super::socket::can_wear(t, &new, &[worn], &[5]), "the new one replaces the old");

    let mut charm = |code: &[u8; 4], guid| {
        let class = t.class_from_code(u32::from_le_bytes(*code)).unwrap();
        let item = generate::create_item_instance(t, &mut loot.rng, &context(class, quality::NORMAL)).unwrap();
        Item { guid, mode: mode::CONTAINER, page: super::pickup::PAGE_INVENTORY, pos: (guid as i32, 0), flags: item.flags | generate::flag::IDENTIFIED, ..item }
    };
    let charms = [charm(b"c12 ", 5), charm(b"c11 ", 3), charm(b"cm1 ", 4)];
    let wearer = super::equip::Wearer { class_id: 0, level: 99, strength: 500, dexterity: 500, weapon_req_percent: 0, expansion: true };
    assert_eq!(super::stats::grouped_charms(t, &charms, &wearer), [5], "the older of the two works");
}

#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_data_every_listed_demon_can_be_bound_and_eaten() {
    // One of the 723 rows is there twice.
    let (bound, eaten) = crate::monster::live::combat::skill_demons::demon_species(&mut source());
    assert_eq!((bound, eaten), (722, 740));
}
