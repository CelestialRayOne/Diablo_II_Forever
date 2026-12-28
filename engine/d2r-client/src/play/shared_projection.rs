//! Read-only projection of a confirmed native shared stash. Keep the original
//! bytes for persistence, including the chronicle and instance data.
use std::collections::{HashMap, HashSet};
use std::io;
use std::sync::{Arc, OnceLock};

use crate::live_items::{LiveItems, Place};
use crate::presentation::{ItemView, SharedBank, StashView};
use d2_save::stash::Stash;
use d2_tables::{DataProfile, TxtSaveTables, table::Table};
use d2r_assets::item_catalog::{ARMOR, ITEMSTATCOST, ITEMTYPES, ItemCode, MISC, WEAPONS};

/// The most cells a tab has in one direction.
const SIDE: u8 = 16;

fn invalid(reason: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason.into())
}

struct Tables {
    save: TxtSaveTables,
    classes: HashMap<ItemCode, u16>,
}

fn classes(bases: [&Table; 3]) -> io::Result<HashMap<ItemCode, u16>> {
    let mut result = HashMap::new();
    let mut index = 0usize;
    for table in bases {
        for row in table.records() {
            let code = ItemCode::new(table.get(row, "code").trim()).ok_or_else(|| invalid("invalid item class code"))?;
            let class = u16::try_from(index).map_err(|_| invalid("item class overflow"))?;
            if result.insert(code, class).is_some() {
                return Err(invalid("ambiguous item class code"));
            }
            index += 1;
        }
    }
    Ok(result)
}

fn installed() -> io::Result<&'static Tables> {
    static TABLES: OnceLock<Tables> = OnceLock::new();
    if let Some(tables) = TABLES.get() {
        return Ok(tables);
    }
    let files = d2r_assets::gamefiles::active().ok_or_else(|| io::Error::other("no active D2R game files"))?;
    let tables = build(
        |path: &str| {
            let bytes = files.read(path).map_err(|e| io::Error::other(format!("{path}: {e}")))?;
            Ok(Table::parse(path, bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes)))
        },
        crate::native_profile::data_profile(),
    )?;
    Ok(TABLES.get_or_init(|| tables))
}

/// The save tables and item class ids from the item tables `read` returns, decoded at `profile`'s stat id width.
fn build(read: impl Fn(&str) -> io::Result<Table>, profile: DataProfile) -> io::Result<Tables> {
    let bases = [read(WEAPONS)?, read(ARMOR)?, read(MISC)?];
    let save = TxtSaveTables::from_d2r_with_profile(&read(ITEMSTATCOST)?, &read(ITEMTYPES)?, bases.each_ref(), profile).map_err(invalid)?;
    let classes = classes(bases.each_ref())?;
    Ok(Tables { save, classes })
}

fn page(limits: &StashView, gold: u32, withdraw_only: bool) -> StashView {
    let tab_limit = crate::native_profile::data_profile().gold().shared_tab as u32;
    // StashViews supplies carried gold and free carry room before per-tab clipping.
    StashView {
        size: limits.size,
        gold_bank: Some(gold),
        max_withdraw: limits.max_withdraw.map(|room| room.min(gold)),
        withdraw_only,
        max_deposit: if withdraw_only {
            Some(0)
        } else {
            limits.max_deposit.map(|held| held.min(tab_limit.saturating_sub(gold)))
        },
        opened: limits.opened,
        close_deferrals: limits.close_deferrals,
        ..Default::default()
    }
}

fn occupy(grid: &mut [[bool; SIDE as usize]; SIDE as usize], size: [u8; 2], x: u8, y: u8, [w, h]: [u8; 2]) -> io::Result<()> {
    let [cols, rows] = size.map(|side| side.min(SIDE));
    if w == 0 || h == 0 || x > cols || y > rows || w > cols - x || h > rows - y {
        return Err(invalid("invalid shared stash footprint"));
    }
    for row in y..y + h {
        for col in x..x + w {
            if std::mem::replace(&mut grid[row as usize][col as usize], true) {
                return Err(invalid("overlapping shared stash footprints"));
            }
        }
    }
    Ok(())
}

fn material(classes: &HashMap<ItemCode, u16>, seen: &mut HashSet<u16>, raw: [u8; 4], count: u32) -> io::Result<(String, u16, u32)> {
    let code = ItemCode::from_wire(&raw).ok_or_else(|| invalid("invalid material code"))?;
    let class = *classes.get(&code).ok_or_else(|| invalid("unknown material class"))?;
    if !seen.insert(class) {
        return Err(invalid("duplicate material class"));
    }
    Ok((code.as_str().to_owned(), class, count))
}

pub(super) fn chronicle_entries(bytes: &[u8]) -> io::Result<Vec<d2_save::stash::ChronicleEntry>> {
    Stash::parse_native(bytes, &installed()?.save)?.chronicle_entries()
}

/// The shared tabs of the last projection. After an action only the tabs whose file bytes changed are read again.
#[derive(Default)]
pub(super) struct Cache {
    pages: Vec<CachedPage>,
    /// The last draw handle given out; see [`LiveItems::shared_projector`].
    last_id: std::cell::Cell<u32>,
}

struct CachedPage {
    section: Vec<u8>,
    gold: u32,
    withdraw_only: bool,
    items: Arc<Vec<ItemView>>,
    /// False: an item shows something of the hero's own equipment, which can change without the tab.
    keep: bool,
}

pub(super) fn project(cache: &mut Cache, generation: u64, bytes: &[u8], pending: bool, limits: &StashView, items: &mut LiveItems) -> io::Result<SharedBank> {
    project_with(installed()?, cache, generation, bytes, pending, limits, items)
}

fn project_with(
    tables: &Tables,
    cache: &mut Cache,
    generation: u64,
    bytes: &[u8],
    pending: bool,
    limits: &StashView,
    items: &LiveItems,
) -> io::Result<SharedBank> {
    // Handles go down from the top of the range and are not given out again until half of it is used.
    if cache.last_id.get() < u32::MAX / 2 {
        *cache = Cache { pages: Vec::new(), last_id: u32::MAX.into() };
    }
    let mut changed = Vec::new();
    let known = &cache.pages;
    let stash = Stash::parse_where(bytes, &tables.save, |i, section| {
        let read = !known.get(i).is_some_and(|page| page.keep && page.section == section);
        if read {
            changed.push((i, section.to_vec()));
        }
        read
    })?;
    // Local draw handles only. Never insert into LiveItems or send as unit
    // ids. Shared actions address the confirmed tab and top-left cell.
    let mut fresh = Vec::with_capacity(changed.len());
    {
        let mut project_item = items.shared_projector(&tables.save, &cache.last_id);
        for (i, section) in changed {
            let tab = &stash.pages[i];
            let mut grid = [[false; SIDE as usize]; SIDE as usize];
            let entries = tab.projection()?;
            if entries.len() != tab.items.len() {
                return Err(invalid("incomplete shared grid projection"));
            }
            let mut views = Vec::with_capacity(entries.len());
            for (entry, record) in entries.into_iter().zip(&tab.items) {
                let item = project_item(record)?;
                occupy(&mut grid, limits.size, entry.x, entry.y, item.size)?;
                views.push(item);
            }
            let keep = views.iter().all(|item| item.hover.set_membership.is_none());
            fresh.push((i, CachedPage { section, gold: tab.gold, withdraw_only: tab.withdraw_only(), items: Arc::new(views), keep }));
        }
    }
    cache.pages.truncate(stash.pages.len());
    for (i, page) in fresh {
        // in ascending order, and a tab beyond the known ones is always read
        if i < cache.pages.len() { cache.pages[i] = page } else { cache.pages.push(page) }
    }
    let mut pages: Vec<_> = cache.pages.iter()
        .map(|known| StashView { items: Arc::clone(&known.items), ..page(limits, known.gold, known.withdraw_only) })
        .collect();
    // The file ends at its last used tab; the player can open every tab the version allows.
    while pages.len() < d2_save::stash::page_limit(stash.materials.version()) {
        pages.push(page(limits, 0, false));
    }
    // Material x/y encode file positions. Only the installed class addresses
    // a material, regardless of its position or localized name.
    let mut seen = HashSet::new();
    let mut materials = Vec::new();
    for entry in stash.materials.projection()? {
        materials.push(material(&tables.classes, &mut seen, entry.code, entry.count)?);
    }
    let cube = items.items().any(|item| {
        matches!(item.place, Place::Bag { .. } | Place::Stash { .. })
            && items.is_local(item)
            && item.code.as_ref().is_some_and(|code| code.as_str() == "box")
    });
    Ok(SharedBank {
        generation,
        pending,
        pages,
        materials,
        cube,
    })
}

#[cfg(d2r_private_overlay)]
include!(concat!(env!("CARGO_MANIFEST_DIR"), "/.workspace/private/src/play/shared_projection/_hook_shared_projection.rs"));

#[cfg(test)]
mod tests {
    use super::*;
    use d2_tables::SaveTables as _;

    #[test]
    fn native_empty_bank_preserves_session_and_independent_balances() {
        let tables = Tables {
            save: TxtSaveTables::default(),
            classes: HashMap::new(),
        };
        let mut stash = Stash::empty();
        stash.pages[1].gold = 123;
        let bytes = stash.encode_native(&tables.save).unwrap();
        let limits = StashView {
            opened: 4,
            close_deferrals: 2,
            max_withdraw: Some(200),
            ..Default::default()
        };
        let items = LiveItems::new(None);
        let mut cache = Cache::default();
        let bank = project_with(&tables, &mut cache, 31, &bytes, true, &limits, &items).unwrap();
        assert_eq!((bank.generation, bank.pending, bank.cube), (31, true, false));
        assert!(bank.materials.is_empty());
        assert_eq!(bank.pages.len(), 5);
        assert_eq!(bank.pages[0].gold_bank, Some(0));
        let tab = &bank.pages[1];
        assert_eq!(
            (tab.opened, tab.close_deferrals, tab.gold_bank, tab.max_withdraw),
            (4, 2, Some(123), Some(123))
        );
        assert!(project_with(&tables, &mut cache, 31, &[], false, &limits, &items).is_err());
    }

    /// The installed item tables with `itemstatcost` widened past the vanilla stat list (extra rows cloned from the last one).
    fn extended_tables(rows: usize) -> impl Fn(&str) -> io::Result<Table> {
        d2r_assets::gamefiles::require();
        move |path: &str| {
            let files = d2r_assets::gamefiles::active().ok_or_else(|| io::Error::other("no active D2R game files"))?;
            let bytes = files.read(path).map_err(|e| io::Error::other(format!("{path}: {e}")))?;
            let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes).to_vec();
            if path != ITEMSTATCOST {
                return Ok(Table::parse(path, &bytes));
            }
            let text = String::from_utf8_lossy(&bytes).into_owned();
            let mut lines: Vec<String> = text.lines().filter(|l| !l.trim().is_empty()).map(str::to_owned).collect();
            let name = lines[0].split('\t').position(|c| c.trim() == "Stat").unwrap();
            let template: Vec<String> = lines.last().unwrap().split('\t').map(str::to_owned).collect();
            while lines.len() - 1 < rows {
                let mut row = template.clone();
                row[name] = format!("extended_stat_{}", lines.len());
                lines.push(row.join("\t"));
            }
            Ok(Table::parse(path, lines.join("\r\n").as_bytes()))
        }
    }

    #[test]
    fn an_extended_itemstatcost_decodes_only_under_the_extended_profile() {
        let read = extended_tables(538);
        let tables = build(&read, DataProfile::D2r34Extended).expect("538 stat rows decode under the extended profile");
        assert_eq!(tables.save.data_profile(), DataProfile::D2r34Extended);
        assert_eq!((tables.save.stat_id_bits(), tables.save.stat_id_terminator()), (10, 0x3FF));
        let err = build(&read, DataProfile::D2r34Vanilla).err().expect("the vanilla profile refuses them");
        assert!(err.to_string().contains("is the end of a stat list"), "{err}");
    }

    /// 1,000 full tabs: the first reading takes them all, a change of one tab only that one, and every view has a
    /// handle of its own.
    #[test]
    fn a_changed_tab_is_read_alone_and_the_others_are_kept() {
        use d2_items::d2r_item_codec::{D2rItemData, d2r_from_item};
        use d2_items::item_codec::{Extended, F_IDENTIFIED, Item, MODE_STORED, Quality, Stat};
        use d2_save::{d2r::D2RLOADER_VERSION, layout::d2r_item_lists::Record};
        let tables = build(extended_tables(700), DataProfile::D2rLoader).unwrap();
        let ring = |x: u8, y: u8, value: i64| {
            let item = Item {
                flags: F_IDENTIFIED, format: 101, mode: MODE_STORED, ground: None, body_loc: 0,
                x: x.into(), y: y.into(), page: 5, ear: None, code: *b"rin ", gold: None, quest_diff: None,
                name: None, realm: None, socketed: Vec::new(),
                ext: Some(Extended {
                    n_socketed: 0, seed: 9, ilvl: 3, quality: Quality::Magic { prefix: 0, suffix: 0 }, gfx: None,
                    auto_affix: None, runeword: None, defense: None, max_dur: None, cur_dur: None, gold: None,
                    quantity: None, sockets: None, set_mask: None,
                    lists: vec![vec![Stat { id: 39, param: 0, value }, Stat { id: 650, param: 0, value: 4 }]],
                }),
            };
            Record { item: d2r_from_item(&item, &D2rItemData::default(), 0, D2RLOADER_VERSION, &tables.save).unwrap(), socketed: Vec::new() }
        };
        let mut stash = Stash::empty_for(D2RLOADER_VERSION);
        assert!(stash.reach(999));
        let full: Vec<Record> = (0..100).map(|i| ring(i % 10, i / 10, 30)).collect();
        stash.pages.iter_mut().for_each(|page| page.items.clone_from(&full));
        let first = stash.encode_native(&tables.save).unwrap();
        let catalog = d2r_assets::item_catalog::ItemCatalog::load(d2r_assets::gamefiles::active().unwrap(), "enUS");
        let items = LiveItems::new(Some(Arc::new(catalog)));
        let mut cache = Cache::default();
        let limits = StashView { size: [10, 10], ..Default::default() };
        let mut run = |generation, bytes: &[u8]| {
            let started = std::time::Instant::now();
            let bank = project_with(&tables, &mut cache, generation, bytes, false, &limits, &items).unwrap();
            println!("generation {generation}: {:?}", started.elapsed());
            bank
        };
        let before = run(1, &first);
        assert_eq!(before.pages.len(), 1000);
        stash.pages[640].items.pop();
        stash.pages[640].items[0] = ring(0, 0, 31);
        let after = run(2, &stash.encode_native(&tables.save).unwrap());
        assert_eq!(after.pages[640].items.len(), 99);
        for (i, (a, b)) in before.pages.iter().zip(&after.pages).enumerate() {
            assert_eq!(Arc::ptr_eq(&a.items, &b.items), i != 640, "tab {i}");
        }
        let ids: HashSet<u32> = after.pages.iter().flat_map(|page| page.items.iter().map(|item| item.id)).collect();
        assert_eq!(ids.len(), 99_999);
        let crate::presentation::HoverField::Value(stats) = &after.pages[640].items[0].hover.stats else { panic!("no stats") };
        assert_eq!(stats.base.iter().map(|s| (s.id, s.value)).collect::<Vec<_>>(), [(39, 31), (650, 4)]);
        // a stash that got shorter still offers every tab
        stash.pages[5..].iter_mut().for_each(|page| page.items.clear());
        stash.trim();
        assert_eq!(stash.pages.len(), 5);
        let short = run(3, &stash.encode_native(&tables.save).unwrap());
        assert_eq!(short.pages.len(), 1000);
        assert!(short.pages[5..].iter().all(|page| page.items.is_empty()) && short.pages[4].items.len() == 100);
    }

    #[test]
    fn gold_bounds_and_unknowns() {
        let mut limits = StashView::default();
        let unknown = page(&limits, 10, false);
        assert_eq!((unknown.max_deposit, unknown.max_withdraw), (None, None));
        limits.max_deposit = Some(50);
        let missing_level = page(&limits, 10, false);
        assert_eq!((missing_level.max_deposit, missing_level.max_withdraw), (Some(50), None));
        limits.max_withdraw = Some(40);
        let tab = page(&limits, d2_save::stash::GOLD_LIMIT - 9, false);
        assert_eq!((tab.max_deposit, tab.max_withdraw), (Some(9), Some(40)));
        let full = page(&limits, d2_save::stash::GOLD_LIMIT, false);
        assert_eq!((full.max_deposit, full.withdraw_only), (Some(0), false));
        limits.max_deposit = Some(0);
        let empty_purse = page(&limits, 10, false);
        assert_eq!((empty_purse.max_deposit, empty_purse.withdraw_only), (Some(0), false));
        limits.max_deposit = Some(50);
        let locked = page(&limits, 10, true);
        assert!(locked.withdraw_only);
        assert_eq!((locked.max_deposit, locked.max_withdraw), (Some(0), Some(10)));
    }

    #[test]
    fn rejects_overlap_and_bounds_including_overflow() {
        let mut grid = [[false; 16]; 16];
        occupy(&mut grid, [10, 10], 8, 7, [2, 3]).unwrap();
        for (x, y, size) in [
            (9, 9, [1, 1]),
            (7, 6, [2, 2]),
            (9, 0, [2, 1]),
            (0, 0, [0, 1]),
            (255, 0, [1, 1]),
            (0, 9, [1, 255]),
        ] {
            assert!(occupy(&mut grid, [10, 10], x, y, size).is_err());
        }
        occupy(&mut grid, [16, 13], 14, 11, [2, 2]).unwrap();
    }

    #[test]
    #[ignore = "requires installed 95032 game data"]
    fn installed_material_classes_and_empty_bank() {
        d2r_assets::gamefiles::require();
        let tables = installed().unwrap();
        let mut seen = HashSet::new();
        for code in [*b"r01 ", *b"r33 ", *b"gcv "] {
            let (name, class, count) = material(&tables.classes, &mut seen, code, 1).unwrap();
            assert_eq!(name.as_bytes(), &code[..3]);
            assert_eq!(d2_gs::stash::Slot::material(class).material_class(), Some(class));
            assert_eq!(count, 1);
        }
        let bytes = Stash::empty_bytes();
        let bank = project_with(tables, &mut Cache::default(), 1, &bytes, false, &StashView { size: [16, 13], ..Default::default() }, &LiveItems::new(None)).unwrap();
        assert_eq!(bank.pages.len(), 5);
        assert!(bank.pages.iter().all(|page| page.size == [16, 13] && page.items.is_empty()));
    }

    #[test]
    fn material_class_order_padding_and_duplicates() {
        let w = Table::parse("weapons", b"name\tcode\nA\taxe\nB\tdgr\n");
        let a = Table::parse("armor", b"name\tcode\nC\tcap\n");
        let m = Table::parse("misc", b"name\tcode\nD\tr01\n");
        let map = classes([&w, &a, &m]).unwrap();
        let mut seen = HashSet::new();
        assert_eq!(material(&map, &mut seen, *b"r01 ", 70000).unwrap(), ("r01".to_owned(), 3, 70000));
        assert!(material(&map, &mut seen, *b"R01\0", 1).is_err());
        assert!(material(&map, &mut seen, *b"??? ", 1).is_err());
        assert!(classes([&w, &a, &w]).is_err());
    }
}

#[cfg(test)]
mod advanced_flags;
