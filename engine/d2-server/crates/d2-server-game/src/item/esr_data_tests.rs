//! ESR's item rules on its real tables. The package replaces files for the whole process, so these run on their own:
//! `cargo test -p d2-server-game --lib esr_data -- --ignored --test-threads 1`.

use std::{env, path::PathBuf, sync::{Arc, LazyLock}};

use super::cube::{CubeHost, CubePlayer, LocalDate, PAGE_CUBE, SpecialOutput, StatRead};
use super::drop::quality;
use super::generate::{self, GenContext, Item, mode};
use super::ground::{Loot, LootData};
use super::item_save_replenish_tests::make_item;
use d2_tables::DataProfile;

pub(super) fn path(name: &str) -> PathBuf {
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
    // Before any test looks at the settings.
    let _ = d2_tables::settings::install_from(&path("D2_SERVER_ESR_MODS_DIR").join("esr"));
    // The package stays in place until the process ends.
    std::mem::forget(mods);
});

pub(super) static DATA: LazyLock<Arc<LootData>> = LazyLock::new(|| Arc::new(LootData::load(&mut source()).unwrap()));

fn npc_tables() -> crate::npc::NpcTables {
    let mut source = source();
    let strings = source.load_strings().unwrap();
    crate::npc::NpcTables::load(&mut source, &DATA.tables, &strings).unwrap()
}

pub(super) struct Host;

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

pub(super) fn context(class_id: i32, quality: i32) -> GenContext {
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
    let player = CubePlayer { perks: 0, guid: 1, class_id: 0, level: 90, difficulty: 0, expansion: true, item_format: 0x65, ladder_excluded: false };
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
fn esr_data_potions_follow_the_classes_own_share() {
    // Amazon, Barbarian, Druid and Warlock, whose shares are not those of the plain game.
    let classes = [0, 4, 5, 7];
    assert_eq!(classes.map(|class| DATA.potion_percent(class, false)), [125, 150, 125, 125].map(Some));
    assert_eq!(classes.map(|class| DATA.potion_percent(class, true)), [150, 100, 200, 175].map(Some));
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

/// Whatever a level 113 boss drops reaches the client and the save, also the uniques of level 130.
#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_data_every_item_can_be_sent_and_saved() {
    use super::serialize::{action, item_packet, serialize_item_save};
    let t = &DATA.tables;
    let mut loot = Loot::new(DATA.clone(), 5);
    let mut lost = std::collections::BTreeSet::new();
    let mut check = |loot: &mut Loot, class, quality, item_level, file_index, flags: u32| {
        let base = context(class, quality);
        let ctx = GenContext { item_level, difficulty: 2, file_index, flags: base.flags | flags, ..base };
        let Some(item) = generate::create_item_instance(t, &mut loot.rng, &ctx) else { return };
        if item_packet(t, &item, action::ADD_TO_GROUND, 0).is_none() || serialize_item_save(t, &item).is_none() {
            let stats: Vec<_> = item.mods.iter().flat_map(|list| &list.stats).map(|(key, value)| (key.stat(), key.layer(), *value)).collect();
            lost.insert(format!("{} quality {} row {}: {stats:?}", String::from_utf8_lossy(&t.item(class).unwrap().code_bytes()), item.quality, item.file_index));
        }
    };
    for class in 0..t.items.len() as i32 {
        for quality in quality::LOW..=9 {
            for _ in 0..4 {
                check(&mut loot, class, quality, 113, 0, 0);
            }
        }
    }
    // A treasure class can also name its unique or set item.
    let named = t.uniques.iter().map(|row| (row.code, quality::UNIQUE)).enumerate()
        .chain(t.sets.iter().map(|row| (row.code, quality::SET)).enumerate());
    for (index, (code, quality)) in named {
        let Some(class) = t.class_from_code(code) else { continue };
        for _ in 0..4 {
            check(&mut loot, class, quality, 130, index as i32 + 1, super::affix::CTX_FORCE_NAMED_ROW);
        }
    }
    assert!(lost.is_empty(), "{} items: {:#?}", lost.len(), lost.iter().take(30).collect::<Vec<_>>());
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
    let aside = Item { body_loc: 12, ..worn.clone() };
    assert!(super::socket::can_wear(t, &new, &[aside.clone()], &[]) && super::socket::can_wear(t, &aside, &[worn.clone()], &[]));
    let second = Item { guid: 3, body_loc: 6, ..worn.clone() };
    assert_eq!([&worn, &second].map(|own| super::socket::can_wear(t, own, &[worn.clone(), second.clone()], &[])), [true, false]);
    assert!(super::socket::can_wear(t, &new, &[worn], &[5]), "the new one replaces the old");

    let mut charm = |code: &[u8; 4], guid| {
        let class = t.class_from_code(u32::from_le_bytes(*code)).unwrap();
        let item = generate::create_item_instance(t, &mut loot.rng, &context(class, quality::NORMAL)).unwrap();
        Item { guid, mode: mode::CONTAINER, page: super::pickup::PAGE_INVENTORY, pos: (guid as i32, 0), flags: item.flags | generate::flag::IDENTIFIED, ..item }
    };
    let charms = [charm(b"c12 ", 5), charm(b"c11 ", 3), charm(b"cm1 ", 4)];
    let wearer = super::equip::Wearer { class_id: 0, level: 99, strength: 500, dexterity: 500, perks: 0, weapon_req_percent: 0, expansion: true };
    let grouped = |working: &[u32]| super::stats::grouped_charms(t, &charms, &wearer, working);
    assert_eq!(grouped(&[]), (vec![3], vec![5]), "the older of the two works");
    assert_eq!(grouped(&[5]), (vec![5], vec![3]), "unless the other one already did");
}

#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_data_every_listed_demon_can_be_bound_and_eaten() {
    // One of the 723 rows is there twice.
    let (bound, eaten) = crate::monster::live::combat::skill_demons::demon_species(&mut source());
    assert_eq!((bound, eaten), (722, 740));
}

/// Without its perk an item is refused like one whose requirements are not met.
#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_data_some_items_need_a_perk() {
    const PERFECT_FORM: u32 = 974;
    const TRUE_MASTER: u32 = 958;
    let t = &DATA.tables;
    let mut loot = Loot::new(DATA.clone(), 2);
    let mut make = |code: &[u8; 4], quality, sockets| {
        let class = t.class_from_code(u32::from_le_bytes(*code)).unwrap();
        let mut item = generate::create_item_instance(t, &mut loot.rng, &context(class, quality)).unwrap();
        item.flags |= generate::flag::IDENTIFIED;
        item.set(generate::stat::ITEM_NUMSOCKETS, sockets);
        item
    };
    let learned = |perk| super::equip::perks(t.data_profile(), |id| i32::from(id == perk));
    let usable = |item: &Item, perks| {
        let wearer = super::equip::Wearer { class_id: 0, level: 99, strength: 500, dexterity: 500, perks, weapon_req_percent: 0, expansion: true };
        super::equip::check_equip_requirements(t, item, &item.socketed, &wearer, false)
    };
    let charm = make(b"cm1 ", quality::UNIQUE, 1);
    assert_eq!([0, learned(TRUE_MASTER), learned(PERFECT_FORM)].map(|perks| usable(&charm, perks)), [false, false, true]);
    assert!(usable(&make(b"cm1 ", quality::UNIQUE, 0), 0));
    let mut cap = make(b"cap ", quality::NORMAL, 0);
    assert!(usable(&cap, 0));
    cap.set(1092, 1);
    assert_eq!([0, learned(TRUE_MASTER)].map(|perks| usable(&cap, perks)), [false, true]);
    cap.set(651, 1);
    assert!(!usable(&cap, u64::MAX), "unusable for everyone");
}

/// The crafting perks change items made for their owner, each for its own kinds of item and ways to get one.
#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_data_crafting_perks_improve_new_items() {
    use super::esr_crafting::{Maker, Origin};
    const TRIES: usize = 1000;
    let t = &DATA.tables;
    let mut loot = Loot::new(DATA.clone(), 9);
    let mut make = |code: &[u8; 4], quality, perk: u32, origin| -> Vec<Item> {
        let class = t.class_from_code(u32::from_le_bytes(*code)).unwrap();
        let maker = Maker::new(super::equip::perks(t.data_profile(), |id| i32::from(id == perk)), origin);
        assert_eq!(maker.perks != 0, perk != 0);
        (0..TRIES).map(|_| loot.made_for(maker, |loot| generate::create_item_instance(t, loot, &context(class, quality))).unwrap()).collect()
    };
    let percent = |items: &[Item], holds: &dyn Fn(&Item) -> bool| items.iter().filter(|item| holds(item)).count() * 100 / TRIES;
    // Half of all magic items have both affixes. A quarter more get another, some of them a second of one kind.
    let both = |item: &Item| item.prefixes[0] != 0 && item.suffixes[0] != 0;
    let usual = percent(&make(b"ssd ", quality::MAGIC, 0, Origin::Drop), &both);
    let more = percent(&make(b"ssd ", quality::MAGIC, 952, Origin::Vendor), &both);
    assert!(more >= usual + 10, "{usual} -> {more}");
    let ring = |make: &mut dyn FnMut(&[u8; 4], i32, u32, Origin) -> Vec<Item>, perk, origin| percent(&make(b"rin ", quality::MAGIC, perk, origin), &both);
    let [none, sword_perk, vendor, gamble] = [(0, Origin::Drop), (952, Origin::Drop), (967, Origin::Vendor), (967, Origin::Gamble)].map(|(perk, origin)| ring(&mut make, perk, origin));
    assert!(sword_perk.abs_diff(none) < 8 && vendor.abs_diff(none) < 8 && gamble >= none + 10, "{none} {sword_perk} {vendor} {gamble}");
    // Ethereal weapons, better bases: only what drops.
    let ethereal = |item: &Item| item.flags & generate::flag::ETHEREAL != 0;
    let found = [(0, Origin::Drop), (949, Origin::Drop), (949, Origin::Request)].map(|(perk, origin)| percent(&make(b"ssd ", quality::MAGIC, perk, origin), &ethereal));
    assert!((3..=7).contains(&found[0]) && (8..=13).contains(&found[1]) && (3..=7).contains(&found[2]), "{found:?}");
    let sword = t.class_from_code(u32::from_le_bytes(*b"ssd ")).unwrap();
    let blessed = make(b"ssd ", quality::RARE, 950, Origin::Drop);
    let better: Vec<&Item> = blessed.iter().filter(|item| item.class_id != sword).collect();
    assert!((60..=140).contains(&better.len()), "{}", better.len());
    for item in better {
        assert_eq!(Some(item.class_id), t.class_from_code(t.item(sword).unwrap().uber_code()));
        assert!(item.stat(generate::stat::MINDAMAGE) > 0 && item.stat(generate::stat::DURABILITY) > 0);
    }
    assert!(make(b"ssd ", quality::RARE, 950, Origin::Gamble).iter().all(|item| item.class_id == sword));
    // One modifier of a jewel in four is doubled.
    let perks = Maker::new(super::equip::perks(t.data_profile(), |id| i32::from(id == 968)), Origin::Drop).perks;
    let mut doubled = 0;
    for mut jewel in make(b"jew ", quality::RARE, 0, Origin::Drop) {
        let before = values(&jewel);
        super::esr_crafting::brilliant_quality(t, &mut jewel, perks);
        let changed: Vec<_> = before.iter().zip(values(&jewel)).filter(|(a, b)| **a != *b).collect();
        assert!(changed.iter().all(|(a, b)| a.0 == b.0 && a.1 * 2 == b.1), "{changed:?}");
        doubled += usize::from(!changed.is_empty());
    }
    assert!((200..=300).contains(&doubled), "{doubled}");
}

/// Worn items grow with their wearer's perks, and the requirements shrink.
#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_data_crafting_perks_improve_worn_items() {
    let t = &DATA.tables;
    let mut loot = Loot::new(DATA.clone(), 4);
    let mut worn = |code: &[u8; 4], body, stats: &[(u32, i32)]| {
        let class = t.class_from_code(u32::from_le_bytes(*code)).unwrap();
        let mut item = generate::create_item_instance(t, &mut loot, &context(class, quality::NORMAL)).unwrap();
        item.flags = item.flags & !generate::flag::ETHEREAL | generate::flag::IDENTIFIED;
        (item.mode, item.body_loc) = (mode::EQUIPMENT, body);
        item.set(generate::stat::ITEM_NUMSOCKETS, 0);
        let mut list = super::affix::ModList { flags: 0x40, ..Default::default() };
        stats.iter().for_each(|&(id, value)| list.add(id, 0, value));
        item.mods = vec![list];
        item
    };
    let mut sword = worn(b"ssd ", 4, &[(17, 100), (18, 100), (0, 20)]);
    for id in [21, 22] {
        sword.set(id, 40);
    }
    let mut mail = worn(b"rng ", 3, &[(16, 50)]);
    mail.set(31, 100);
    mail.set(72, 25);
    let items = [sword, mail];
    let stats = |perks: &[u32]| {
        let perks = super::equip::perks(t.data_profile(), |id| i32::from(perks.contains(&id)));
        let wearer = super::equip::Wearer { class_id: 0, level: 99, strength: 500, dexterity: 500, perks, weapon_req_percent: 0, expansion: true };
        let all = super::stats::player_item_stats(t, &items, Some(items[0].guid), &wearer);
        [22, 31, 0, 516, 398].map(|id: u32| all.get(&id.into()).copied().unwrap_or(0))
    };
    assert_eq!(stats(&[]), [80, 150, 20, 0, 0]);
    // 110 and 120 percent of enhanced damage.
    assert_eq!([stats(&[946])[0], stats(&[946, 954])[0], stats(&[954])[2]], [84, 88, 22]);
    // 100 -> 110 -> 137 of base defense, all of it enhanced by half.
    assert_eq!([stats(&[947])[1], stats(&[953, 947])[1]], [165, 205]);
    assert_eq!(stats(&[957])[3], 25);
    let durability: i32 = items.iter().map(|item| item.stat(72)).sum();
    assert_eq!(stats(&[956])[4], durability / 25);
    let needs = |perks: &[u32], strength| {
        let perks = super::equip::perks(t.data_profile(), |id| i32::from(perks.contains(&id)));
        let wearer = super::equip::Wearer { class_id: 0, level: 99, strength, dexterity: 500, perks, weapon_req_percent: 0, expansion: true };
        super::equip::check_equip_requirements(t, &items[1], &[], &wearer, false)
    };
    let strength = i32::from(t.item(items[1].class_id).unwrap().req_str());
    let less = strength - strength / 4;
    assert_eq!([needs(&[], strength), needs(&[], strength - 1), needs(&[948], less), needs(&[948], less - 1)], [true, false, true, false]);
}

/// The Jeweler's perks on real items: a mirrored ring, socketed gems and what a jewel's look hides.
#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_data_socket_perks_raise_worn_items() {
    let t = &DATA.tables;
    let mut loot = Loot::new(DATA.clone(), 6);
    let mut worn = |code: &[u8; 4], body, stats: &[(u32, i32)]| {
        let class = t.class_from_code(u32::from_le_bytes(*code)).unwrap();
        let mut item = generate::create_item_instance(t, &mut loot, &context(class, quality::NORMAL)).unwrap();
        item.flags = item.flags & !generate::flag::ETHEREAL | generate::flag::IDENTIFIED;
        (item.mode, item.body_loc) = (mode::EQUIPMENT, body);
        let mut list = super::affix::ModList { flags: 0x40, ..Default::default() };
        stats.iter().for_each(|&(id, value)| list.add(id, 0, value));
        item.mods = vec![list];
        item
    };
    let perks = |ids: &[u32]| super::equip::perks(t.data_profile(), |id| i32::from(ids.contains(&id)));
    let stats = |items: &[Item], ids: &[u32]| {
        let wearer = super::equip::Wearer { class_id: 0, level: 99, strength: 500, dexterity: 500, perks: perks(ids), weapon_req_percent: 0, expansion: true };
        super::stats::player_item_stats(t, items, None, &wearer)
    };
    let one = |items: &[Item], ids: &[u32], id: u32| stats(items, ids).get(&id.into()).copied().unwrap_or(0);
    let gear = [worn(b"rin ", 6, &[(0, 20)]), worn(b"amu ", 2, &[(0, 50)])];
    assert_eq!([one(&gear, &[], 0), one(&gear, &[961], 0), one(&gear, &[962], 0), one(&gear, &[970], 0), one(&gear, &[970, 962], 0)], [70, 75, 71, 90, 92]);
    let mut mail = worn(b"rng ", 3, &[(0, 100)]);
    mail.set(generate::stat::ITEM_NUMSOCKETS, 2);
    let ruby = worn(b"grb ", 0, &[]);
    let mut jewel = worn(b"jew ", 0, &[(0, 40)]);
    mail.socketed = vec![Item { mods: Vec::new(), ..ruby }];
    let absorbed = one(&[mail.clone()], &[], 143);
    assert!(absorbed > 0, "a ruby absorbs fire");
    // Two times six percent for the one color and the one gem.
    assert_eq!(one(&[mail.clone()], &[969, 972], 143), absorbed + absorbed * 12 / 100);
    // 100 percent of gem effect.
    let mut ring = worn(b"rin ", 6, &[(1022, 100)]);
    assert_eq!(one(&[mail.clone(), ring.clone()], &[], 143), absorbed * 2);
    ring.mods[0] = super::affix::ModList { flags: 0x40, ..Default::default() };
    ring.mods[0].add(1044, 0, 50);
    assert_eq!(one(&[mail.clone(), ring], &[], 143), absorbed);
    // The client gets the bonuses with the item, the save does not.
    let received = |items: &mut Vec<Item>, ids: &[u32], at: usize| {
        let wearer = super::equip::Wearer { class_id: 0, level: 99, strength: 500, dexterity: 500, perks: perks(ids), weapon_req_percent: 0, expansion: true };
        let player = super::statlist::UnitRef { kind: super::statlist::unit_type::PLAYER, guid: 0, class_id: 0 };
        let (g, _) = super::stats::player_graph(t, items, None, &[], &wearer, player, &Default::default(), Default::default());
        for item in items.iter_mut() {
            item.shown = g.shown.iter().find(|one| one.0 == item.guid).map(|one| one.1.clone()).unwrap_or_default();
        }
        let bits = super::serialize::serialize_item(t, &items[at], 0).unwrap();
        let width = d2_items::items::SaveWidth { bits: 16, add: 0 };
        let armor = t.is_a(items[at].class_id, super::tables::item_type::ANY_ARMOR);
        let layout = d2_items::items::TailLayout { armor, weapon: false, gold: false, stackable: false, armor_class: width, max_durability: width, durability: width, sockets: width };
        let bits = d2_items::items::decode_item_bits_full_for_profile(&bits, Some(Default::default()), Some(layout), t.data_profile());
        let text = std::fs::read_to_string(path("D2_SERVER_ESR_MODS_DIR").join("esr/data/global/excel/itemstatcost.txt")).unwrap();
        let stats = d2_items::item_stats::decode_item_stats(&bits, &d2_items::item_stats::parse_itemstatcost_for_profile(&text, t.data_profile()).unwrap());
        assert!(stats.complete() && stats.padding_only() == Some(true), "{stats:?}");
        move |kind, id| stats.sum(kind, id, 0)
    };
    let mut worn_items = vec![mail.clone(), gear[0].clone()];
    let saved = super::serialize::serialize_item_save(t, &worn_items[1]);
    use d2_items::item_stats::StatListKind::{Base, Raised};
    let mail_sent = received(&mut worn_items, &[970, 947], 0);
    let defense = i64::from(mail.stat(generate::stat::ARMORCLASS));
    assert_eq!([mail_sent(Base, 0), mail_sent(Raised, 31)], [Some(100), Some(defense / 10)]);
    let ring_sent = received(&mut worn_items, &[970, 947], 1);
    assert_eq!([ring_sent(Base, 0), ring_sent(Raised, 0)], [Some(40), None]);
    assert_eq!(super::serialize::serialize_item_save(t, &worn_items[1]), saved);
    assert_ne!((&worn_items[0].shown, &worn_items[1].shown), (&Default::default(), &Default::default()));
    // Each look and seed has its own hidden modifier.
    let mut seen = std::collections::BTreeSet::new();
    for seed in 0..200 {
        jewel.init_seed = seed * 7919;
        jewel.variant = (seed % 8) as u8;
        mail.socketed = vec![jewel.clone()];
        let hidden: Vec<_> = {
            let (before, after) = (stats(&[mail.clone()], &[]), stats(&[mail.clone()], &[973]));
            after.into_iter().filter(|(key, value)| before.get(key) != Some(value)).collect()
        };
        assert!(!hidden.is_empty(), "variant {} seed {}", jewel.variant, jewel.init_seed);
        seen.insert(hidden);
    }
    assert!(seen.len() > 20, "{}", seen.len());
}

/// The Archaeologist perks on what drops: better coupons and crystals, sockets, gold for magic gear.
#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_data_archaeology_perks_change_drops() {
    use super::drop::{DropConditions, DropContext, VictimKind, item_quality};
    use super::esr_crafting::{Maker, Origin};
    use super::ground::{DropGame, Victim};
    const TRIES: usize = 1000;
    let t = &DATA.tables;
    let mut loot = Loot::new(DATA.clone(), 8);
    loot.npc_tables = Some(Arc::new(npc_tables()));
    let perks = |id: u32| super::equip::perks(t.data_profile(), |own| i32::from(own == id));
    let class = |code: &[u8; 4]| t.class_from_code(u32::from_le_bytes(*code)).unwrap();
    let game = DropGame { expansion: true, difficulty: 2, player_count: 1, party_in_level: 1, closed_non_ladder: false };
    let victim = Victim {
        class_id: 0, level: 85, pos: (150, 150), room: None, monstats_flags: [0; 4], treasure: [[0; 4]; 3], tc_quest_id: 0, tc_quest_cp: 0,
        kind: VictimKind::Normal, playercount: None, object: false,
    };
    let mut seed = crate::seed::Seed::from_words(11, 666);
    let mut dropped = |code: &[u8; 4], quality, perk| -> Vec<Item> {
        let mut map = super::drop_spot::open_area(1, (100, 100), 100);
        (0..TRIES).map(|_| {
            loot.made_for(Maker::new(perks(perk), Origin::Drop), |loot| loot.spawn_object_drop(&mut map, &game, &victim, &mut seed, class(code), quality, -1));
            let item = loot.items.pop().expect("a drop").item;
            map = super::drop_spot::open_area(1, (100, 100), 100);
            item
        }).collect()
    };
    let share = |items: &[Item], holds: &dyn Fn(&Item) -> bool| items.iter().filter(|item| holds(item)).count() * 100 / TRIES;
    // Sockets, also on what never has one of its own.
    let socketed = |item: &Item| item.flags & generate::flag::SOCKETED != 0;
    let ring = [0, 982].map(|perk| share(&dropped(b"rin ", quality::MAGIC, perk), &socketed));
    assert!(ring[0] == 0 && (43..=57).contains(&ring[1]), "{ring:?}");
    let quiver = dropped(b"aq2 ", quality::MAGIC, 982);
    let twins: Vec<&Item> = quiver.iter().filter(|item| item.class_id == class(b"aq0 ")).collect();
    assert!((430..=570).contains(&twins.len()) && twins.iter().all(|item| item.stat(generate::stat::ITEM_NUMSOCKETS) == 1), "{}", twins.len());
    // Crystals.
    let better = share(&dropped(b"xr0 ", quality::NORMAL, 987), &|item| item.class_id == class(b"xt0 "));
    assert!((1..=4).contains(&better), "{better}");
    // Coupons.
    let tier = |item: &Item, code: &str| super::esr_crafting::is_a(t, item.class_id, code);
    let coupon = (0..t.items.len() as i32).find(|&class| super::esr_crafting::is_a(t, class, "cpn1")).unwrap();
    let code = t.item(coupon).unwrap().code_bytes();
    let coupons = dropped(&code, quality::NORMAL, 986);
    let [low, middle, high] = ["cpn1", "cpn2", "cpn3"].map(|code| share(&coupons, &|item| tier(item, code)));
    assert!((70..=80).contains(&low) && (17..=26).contains(&middle) && (1..=7).contains(&high), "{low} {middle} {high}");
    // Magic gear is gold at once, at the price of a vendor. Rings are not gear.
    let gold = dropped(b"ssd ", quality::MAGIC, 983);
    assert!(gold.iter().all(|item| item.class_id == class(b"gld ") && item.stat(generate::stat::GOLD) > 0));
    assert!(dropped(b"ssd ", quality::RARE, 983).iter().chain(&dropped(b"rin ", quality::MAGIC, 983)).all(|item| item.class_id != class(b"gld ")));
    // Identified.
    let known = |item: &Item| item.flags & generate::flag::IDENTIFIED != 0;
    assert_eq!([0, 981].map(|perk| share(&dropped(b"rin ", quality::UNIQUE, perk), &known)), [0, 100]);
    // Superior and unique rolls. A mythical base is unique a quarter more often.
    let mut rolled = |code: &[u8; 4], perk: u32, wanted: i32, magic_find: i32| {
        const ROLLS: usize = 200_000;
        let ctx = DropContext {
            expansion: true, difficulty: 2, nearby_players: 1, player_count: 1, victim_level: 85, magic_find,
            conditions: DropConditions { perks: perks(perk), ..Default::default() }, ..Default::default()
        };
        (0..ROLLS).filter(|_| item_quality(t, class(code), &ctx, &mut seed, &[0; 6]) == wanted).count()
    };
    let superior = [0, 977].map(|perk| rolled(b"ssd ", perk, quality::SUPERIOR, -100));
    assert!(superior[1] > superior[0] + 20_000, "{superior:?}");
    let unique = [0, 985].map(|perk| rolled(b"m37 ", perk, quality::UNIQUE, 300));
    assert!(unique[1] * 100 > unique[0] * 115 && unique[1] * 100 < unique[0] * 135, "{unique:?}");
    assert_eq!([1000, 0].map(|gold| super::esr_finds::gold(t, perks(980), 10, gold)), [1300, 0]);
}

/// The Archaeologist perks on what a character makes: ethereal gear from coupons, runewords in magic items.
#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_data_archaeology_perks_change_crafts() {
    use super::esr_crafting::Maker;
    let t = &DATA.tables;
    let perks = |id: u32| super::equip::perks(t.data_profile(), |own| i32::from(own == id));
    let class = |code: &[u8; 4]| t.class_from_code(u32::from_le_bytes(*code)).unwrap();
    let mut loot = Loot::new(DATA.clone(), 9);
    let coupon = (0..t.items.len() as i32).find(|&class| super::esr_crafting::is_a(t, class, "coup")).unwrap();
    assert!(super::esr_finds::coupon_recipe(t, perks(984), [class(b"rin "), coupon].into_iter()));
    assert!(!super::esr_finds::coupon_recipe(t, perks(984), [class(b"rin ")].into_iter()));
    assert!(!super::esr_finds::coupon_recipe(t, 0, [coupon].into_iter()));
    let mut ethereal = |code: &[u8; 4]| (0..1000).filter(|_| {
        let mut ctx = context(class(code), quality::RARE);
        ctx.flags |= generate::flag::IGNORE;
        let mut item = generate::create_item_instance(t, &mut loot, &ctx).unwrap();
        item.flags &= !generate::flag::ETHEREAL;
        let before = item.stat(generate::stat::MAXDURABILITY);
        super::esr_finds::coupon_ethereal(t, &mut item);
        let made = item.flags & generate::flag::ETHEREAL != 0;
        assert_eq!(item.stat(generate::stat::MAXDURABILITY), if made { before / 2 + 1 } else { before });
        made
    }).count();
    let found = [b"ssd ", b"sbw ", b"rin "].map(|code| ethereal(code));
    assert!((25..=80).contains(&found[0]) && found[1..] == [0, 0], "{found:?}");
    // The first recipe of one or two runes that fits a base with enough sockets.
    let recipe = t.runes.iter().filter(|rune| rune.complete).find_map(|rune| {
        let runes: Vec<i32> = rune.runes.iter().copied().take_while(|&rune| rune > 0).collect();
        let base = [b"ssd ", b"qui ", b"cap ", b"buc "].map(|code| class(code)).into_iter().find(|&base| {
            rune.itypes.iter().any(|&kind| kind != 0 && t.is_a(base, i32::from(kind))) && !rune.etypes.iter().any(|&kind| kind != 0 && t.is_a(base, i32::from(kind)))
        })?;
        (runes.len() == 2 && runes.iter().all(|&rune| super::esr_crafting::is_a(t, rune, "rune"))).then_some((runes, base))
    }).expect("a recipe of two runes");
    for (perk, prefix, suffix, works) in [(988, 1, 0, true), (988, 1, 1, false), (0, 1, 0, false)] {
        let mut loot = Loot::new(DATA.clone(), 10);
        loot.set_native_inventory_owner(0, 0, 3).unwrap();
        let mut base = generate::create_item_instance(t, &mut loot, &context(recipe.1, quality::MAGIC)).unwrap();
        (base.mode, base.page) = (mode::CONTAINER, super::pickup::PAGE_INVENTORY);
        (base.prefixes[0], base.suffixes[0]) = (prefix, suffix);
        base.flags |= generate::flag::SOCKETED | generate::flag::IDENTIFIED;
        base.set(generate::stat::ITEM_NUMSOCKETS, 2);
        let guid = base.guid;
        loot.inventory(0).items.push(base);
        for &rune in &recipe.0 {
            let mut rune = generate::create_item_instance(t, &mut loot, &context(rune, quality::NORMAL)).unwrap();
            rune.mode = mode::CURSOR;
            let mut packet = vec![0x28];
            packet.extend_from_slice(&rune.guid.to_le_bytes());
            packet.extend_from_slice(&guid.to_le_bytes());
            loot.inventory(0).items.push(rune);
            let status = loot.made_for(Maker::new(perks(perk), Default::default()), |loot| loot.socket_item_in_game(0, &packet, true, true));
            assert_eq!(status, super::pickup::Status::Ok);
        }
        let item = &loot.inventory(0).items[0];
        assert_eq!(item.socketed.len(), 2);
        assert_eq!((item.flags & generate::flag::RUNEWORD != 0, item.prefixes[0]), (works, prefix), "{perk} {prefix} {suffix}");
        assert_eq!(item.mods.iter().any(|list| list.state == super::runeword::STATE_RUNEWORD), works);
        assert_eq!(super::runeword::calculate_runeword(t, item).is_some(), works);
    }
}

#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_data_the_warlock_holds_a_two_handed_weapon_beside_a_grimoire() {
    use super::equip::{Wearer, body, equip_action_skip_requirements, find_best_body_loc};
    let tables = &DATA.tables;
    let make = |code: &[u8; 4], loc| make_item(tables, 1, code, mode::EQUIPMENT, 0, loc);
    let action = |held: &Item, new: &Item, loc, class| equip_action_skip_requirements(tables, loc, new, std::slice::from_ref(held), class);
    let staff = make(b"sst ", body::RIGHT_ARM);
    let grimoire = make(b"wa1 ", body::LEFT_ARM);
    let shield = make(b"buc ", body::LEFT_ARM);
    let bow = make(b"sbw ", body::RIGHT_ARM);
    let sword = make(b"ssd ", body::LEFT_ARM);
    let (warlock, sorceress) = (7, 1);
    let only = i32::from(tables.two_handed_off_hand[7]);
    assert!(only > 0 && tables.is_a(grimoire.class_id, only) && !tables.is_a(shield.class_id, only));
    // 1 puts the item beside the other one, 2 needs that one taken off.
    assert_eq!(action(&staff, &grimoire, body::LEFT_ARM, warlock), 1);
    assert_eq!(action(&grimoire, &staff, body::RIGHT_ARM, warlock), 1);
    assert_eq!(action(&staff, &shield, body::LEFT_ARM, warlock), 2, "only a grimoire");
    assert_eq!(action(&bow, &grimoire, body::LEFT_ARM, warlock), 2, "only a melee weapon");
    assert_eq!(action(&staff, &sword, body::LEFT_ARM, warlock), 2, "never two weapons");
    assert_eq!(action(&staff, &shield, body::LEFT_ARM, sorceress), 2);
    let wearer = Wearer { class_id: warlock, level: 99, strength: 999, dexterity: 999, perks: 0, weapon_req_percent: 0, expansion: true };
    let identified = |mut item: Item| { item.flags |= generate::flag::IDENTIFIED; item };
    let (grimoire, shield) = (identified(grimoire), identified(shield));
    assert_eq!(find_best_body_loc(tables, &grimoire, std::slice::from_ref(&staff), &wearer), body::LEFT_ARM);
    assert_eq!(find_best_body_loc(tables, &shield, &[staff], &wearer), 0);
}

#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_data_hirelings_hold_what_their_monster_row_names() {
    use super::hireling::{merc_can_equip_type, merc_equip_body_loc};
    let tables = &DATA.tables;
    let make = |code: &[u8; 4]| make_item(tables, 1, code, mode::CURSOR, 0, 0);
    let may = |class, code: &[u8; 4]| merc_can_equip_type(tables, class, &make(code));
    let (rogue, wolf, barbarian) = (271, 359, 561);
    assert!(may(rogue, b"sbw ") && may(rogue, b"aqv "));
    assert!(may(rogue, b"am1 "), "her class's own bow");
    assert!(may(wolf, b"ssd ") && !may(wolf, b"2hs ") && may(wolf, b"buc "));
    assert!(may(barbarian, b"2hs ") && may(barbarian, b"ssd ") && !may(barbarian, b"hax "));
    assert!(may(barbarian, b"ba1 ") && !may(barbarian, b"dr1 ") && !may(wolf, b"ba1 "), "class helms");
    assert_eq!(merc_equip_body_loc(tables, rogue, &make(b"aqv "), &[]), 5);
    assert_eq!(merc_equip_body_loc(tables, wolf, &make(b"buc "), &[]), 5);
    assert_eq!(merc_equip_body_loc(tables, wolf, &make(b"ssd "), &[]), 4);
}

/// The rewards of the uber bosses and of Diablo Clone roll each stat over its whole range in `uniqueitems.txt`.
#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_data_uber_rewards_roll_what_their_rows_say() {
    use std::collections::{BTreeMap, BTreeSet};
    let (attributes, resistances, percents) = ([0, 1, 2, 3], [39, 41, 43, 45], [255, 256, 257, 258]);
    let rows = |lists: &[(&[u32], i32, i32)]| -> Vec<(u32, i32, i32)> {
        lists.iter().flat_map(|&(stats, min, max)| stats.iter().map(move |&stat| (stat, min, max))).collect()
    };
    let torch = rows(&[(&attributes, 20, 30), (&resistances, 20, 30), (&[89], 10, 10), (&percents, 6, 13)]);
    let annihilus = rows(&[(&[127], 1, 1), (&attributes, 10, 20), (&resistances, 10, 20), (&[85], 5, 10), (&[76, 77], 10, 20)]);
    let t = &DATA.tables;
    let mut loot = Loot::new(Arc::clone(&DATA), 1);
    for (name, wanted) in [(b"Hellfire Torch".as_slice(), torch), (b"Annihilus", annihilus)] {
        let at = t.uniques.iter().position(|row| row.name == name).unwrap();
        let class = t.class_from_code(t.uniques[at].code).unwrap();
        let context = GenContext { item_level: 130, file_index: at as i32 + 1, ..context(class, quality::UNIQUE) };
        let (mut seen, mut skills) = (BTreeMap::<u32, BTreeSet<i32>>::new(), BTreeSet::new());
        for _ in 0..600 {
            let item = generate::create_item_instance(t, &mut loot.rng, &context).unwrap();
            // Level 130 does not fit into the message, but the players must see the item.
            assert!(super::serialize::item_packet(t, &item, 0, 0).is_some());
            let own = values(&item);
            for group in [attributes, resistances] {
                let of: BTreeSet<_> = own.iter().filter(|(stat, _)| group.contains(stat)).map(|(_, value)| value).collect();
                assert_eq!(of.len(), 1, "one roll for all four of {group:?}");
            }
            for list in &item.mods {
                skills.extend(list.stats.iter().filter(|(key, _)| key.stat() == 83).map(|&(key, value)| (key.layer(), value)));
            }
            for (stat, value) in own {
                seen.entry(stat).or_default().insert(value);
            }
        }
        let name = String::from_utf8_lossy(name);
        for (stat, min, max) in wanted {
            let values = seen.remove(&stat).unwrap_or_default();
            assert_eq!(values, (min..=max).collect(), "{name}: stat {stat}");
        }
        if name == "Hellfire Torch" {
            assert_eq!(skills, (0..8).map(|class| (class, 2)).collect(), "two levels for one of the eight classes");
            seen.remove(&83);
        }
        assert!(seen.is_empty(), "{name} has more: {seen:?}");
    }
}

/// Property function 25 draws one of the stats of the property its parameter names.
#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_data_every_property_function_is_known_and_one_stat_is_drawn() {
    let tables = &DATA.tables;
    for (code, row) in tables.affix.properties.iter().enumerate() {
        for k in 0..7 {
            assert!(matches!(row.func(k), 0..=25 | 36), "property {code} function {}", row.func(k));
        }
    }
    let code = tables.property_by_code("extra-skill-dmg%-rand").unwrap();
    let modifier = d2_tables::ascendancies::Modifier { code: "affix-rand".into(), param: code, min: 5, max: 9 };
    let named: std::collections::BTreeSet<_> = (0..7).map(|k| tables.affix.properties[code as usize].stat(k)).filter(|&id| id as i16 > 0).collect();
    let mut drawn = std::collections::BTreeSet::new();
    for seed in 1..200 {
        let stats = super::affix::modifier_stats(tables, std::slice::from_ref(&modifier), crate::seed::Seed::from_words(seed, 666));
        let [(key, value)] = stats[..] else { panic!("{stats:?}") };
        assert!((5..=9).contains(&value) && named.contains(&(key.stat() as u16)), "{key:?} {value}");
        drawn.insert(key.stat() as u16);
    }
    assert_eq!(drawn, named);
    assert!(named.len() >= 5);
}

/// The Book of Skill and the Potion of Life give their reward in full, and nothing is noted as missing.
#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_data_quest_rewards_are_used_up() {
    use crate::monster::states::{StateRules, UnitStates};
    let mut loot = Loot::new(DATA.clone(), 10);
    for (guid, code) in [(200, b"ass "), (201, b"xyz ")] {
        loot.inventory(0).items.push(make_item(&DATA.tables, guid, code, mode::CONTAINER, super::pickup::PAGE_INVENTORY, 0));
    }
    let rules = StateRules::default();
    let mut done = vec![0u16; 48];
    done[super::pickable::quest::RADAMENTS_LAIR] = 1 << 5;
    done[super::pickable::quest::THE_GOLDEN_BIRD] = 1 << 5;
    for (record, left) in [(vec![0u16; 48], 2), (done, 0)] {
        for guid in [200, 201] {
            let mut vitals = crate::egress::vitals::PlayerVitals { hitpoints: 100 << 8, max_life: 100 << 8, ..Default::default() };
            let mut seed = crate::seed::Seed::from_words(1, 2);
            let mut states = UnitStates::default();
            let mut drinker = super::belt_use::Drinker {
                guid: 1, class_id: 1, stats: Default::default(), base_stats: Default::default(), experience_cap: 0, expansion: true,
                seed: &mut seed, vitals: &mut vitals, frame: 100, in_town: true, trade_blocks_use: false, states: &mut states,
                state_rules: &rules, merc: None, blood_golem: None, quest_record: &record, other_scroll_bonus: 0, town_portal: None,
            };
            loot.use_stored_item(0, &mut drinker, guid);
        }
        assert_eq!(loot.inventory(0).items.len(), left);
        assert!(loot.unported.is_empty(), "{:?}", loot.unported);
    }
}

/// What a player takes from the corpse of a friend concerns the saves of both; his own corpse only his.
#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_data_the_corpse_of_another_player_is_an_exchange() {
    let mut loot = Loot::new(DATA.clone(), 10);
    let picker = super::item_save_replenish_tests::test_picker(vec![0; 48]);
    let wearer = super::equip::Wearer { class_id: 1, level: 99, strength: 500, dexterity: 500, perks: 0, weapon_req_percent: 0, expansion: true };
    for (owner_client, exchange) in [(0, vec![]), (1, vec![[1, 0]])] {
        let mut inventory = Loot::new(DATA.clone(), 11).inventory(0).clone();
        let guid = 900 + owner_client as u32;
        inventory.items.push(make_item(&DATA.tables, guid + 100, b"cap ", mode::EQUIPMENT, 0xFF, 1));
        loot.corpses.push(super::corpse::CorpseInventory { guid, owner_client, room: Some(1), inventory });
        assert!(loot.equip_corpse_items(0, &picker, &wearer, guid), "the corpse is empty");
        assert_eq!(loot.take_cross_player_pickups(), exchange);
    }
}
