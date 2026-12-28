//! Items the players came to know, for the Chronicle of their account.

use d2_save::stash::{ChronicleEntry, ChronicleKind};

use super::drop::quality;
use super::generate::{Item, flag};
use super::ground::Loot;
use super::runeword;
use super::tables::ItemTables;

/// The entry of an identified item, unless the Chronicle does not list it.
fn entry(tables: &ItemTables, item: &Item) -> Option<ChronicleEntry> {
    let rules = tables.native_drops.as_ref()?;
    if item.flags & flag::IDENTIFIED == 0 {
        return None;
    }
    let (kind, id) = if item.flags & flag::RUNEWORD != 0 {
        (ChronicleKind::Runeword, u32::from(runeword::calculate_runeword(tables, item)?.string_id))
    } else {
        let row = usize::try_from(item.file_index).ok()?;
        let (kind, unlisted) = match item.quality {
            quality::SET => (ChronicleKind::Set, &rules.unlisted_sets),
            quality::UNIQUE => {
                let base = tables.item(item.class_id)?;
                if base.quest() || base.quest_diff_check() {
                    return None;
                }
                (ChronicleKind::Unique, &rules.unlisted_uniques)
            }
            _ => return None,
        };
        if *unlisted.get(row)? {
            return None;
        }
        (kind, row as u32)
    };
    Some(ChronicleEntry { kind, id, source: 0, minutes: minutes_now() })
}

fn minutes_now() -> u32 {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    (now.as_secs() / 60) as u32
}

impl Loot {
    /// The player identified this item or made this runeword.
    pub(crate) fn discovered(&mut self, client: usize, item: &Item) {
        if let Some(entry) = entry(&self.data.tables, item)
            && !self.discoveries.iter().any(|(who, known)| (*who, known.kind, known.id) == (client, entry.kind, entry.id))
        {
            self.discoveries.push((client, entry));
        }
    }

    /// Enters one item the Chronicle lists, or all of them. Returns how many.
    pub(crate) fn find_for_chronicle(&mut self, client: usize, which: Option<(ChronicleKind, u32)>) -> usize {
        let data = std::sync::Arc::clone(&self.data);
        let Some(rules) = data.tables.native_drops.as_ref() else { return 0 };
        let listed = |rows: &[bool]| rows.iter().enumerate().filter(|(_, unlisted)| !**unlisted).map(|(row, _)| row as u32).collect::<Vec<_>>();
        let words = data.tables.runes.iter().filter(|word| word.complete && word.string_id != 0).map(|word| u32::from(word.string_id)).collect();
        let groups = [(ChronicleKind::Set, listed(&rules.unlisted_sets)), (ChronicleKind::Unique, listed(&rules.unlisted_uniques)), (ChronicleKind::Runeword, words)];
        let all = groups.into_iter().flat_map(|(kind, ids)| ids.into_iter().map(move |id| (kind, id)));
        let before = self.discoveries.len();
        let minutes = minutes_now();
        self.discoveries.extend(all.filter(|entry| which.is_none_or(|which| which == *entry)).map(|(kind, id)| (client, ChronicleEntry { kind, id, source: 0, minutes })));
        self.discoveries.len() - before
    }

    /// The player picked this item up or got it from the cube. In ESR that alone counts for an identified item.
    pub(super) fn acquired(&mut self, client: usize, item: &Item) {
        let profile = self.data.tables.data_profile();
        if profile.is_d2rloader() && profile.settings().chronicle.as_ref().is_some_and(|rules| rules.on_acquire) {
            self.discovered(client, item);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::item::esr_data_tests::DATA;
    use crate::item::generate::mode;
    use crate::item::item_save_replenish_tests::make_item;

    fn named(code: &[u8; 4], quality: i32, row: usize) -> Item {
        let mut item = make_item(&DATA.tables, 1, code, mode::CURSOR, 0xFF, 0);
        (item.quality, item.file_index) = (quality, row as i32);
        item
    }

    #[test]
    #[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
    fn esr_data_the_chronicle_lists_identified_named_items() {
        let tables = &DATA.tables;
        let rules = tables.native_drops.as_ref().unwrap();
        // The rows that uniqueitems.txt and setitems.txt keep out by `disableChronicle`, and those that are off.
        let kept_out = |rows: &[bool]| rows.iter().filter(|&&row| row).count();
        println!("ESR DATA kept out: {} uniques, {} set items", kept_out(&rules.unlisted_uniques), kept_out(&rules.unlisted_sets));
        assert!(kept_out(&rules.unlisted_uniques) >= 270 && kept_out(&rules.unlisted_sets) >= 3);

        let listed = rules.unlisted_uniques.iter().position(|&row| !row).unwrap();
        let hidden = rules.unlisted_uniques.iter().position(|&row| row).unwrap();
        let of = |item: &Item| entry(tables, item).map(|entry| (entry.kind, entry.id));
        assert_eq!(of(&named(b"rin ", quality::UNIQUE, listed)), Some((ChronicleKind::Unique, listed as u32)));
        assert_eq!(of(&named(b"rin ", quality::UNIQUE, hidden)), None);
        assert_eq!(of(&named(b"rin ", quality::RARE, listed)), None);
        let set = rules.unlisted_sets.iter().position(|&row| !row).unwrap();
        assert_eq!(of(&named(b"rin ", quality::SET, set)), Some((ChronicleKind::Set, set as u32)));
        let mut unknown = named(b"rin ", quality::UNIQUE, listed);
        unknown.flags &= !flag::IDENTIFIED;
        assert_eq!(of(&unknown), None);

        // The test command knows the same rows.
        let mut loot = Loot::new(std::sync::Arc::clone(&DATA), 1);
        assert_eq!(loot.find_for_chronicle(0, Some((ChronicleKind::Unique, hidden as u32))), 0);
        assert_eq!(loot.find_for_chronicle(0, Some((ChronicleKind::Unique, listed as u32))), 1);
        assert!(loot.find_for_chronicle(1, None) > 1000);

        // Twice the same item is one discovery.
        let mut loot = Loot::new(std::sync::Arc::clone(&DATA), 1);
        for client in [0, 0, 1] {
            loot.acquired(client, &named(b"rin ", quality::UNIQUE, listed));
        }
        assert_eq!(loot.discoveries.iter().map(|(client, entry)| (*client, entry.id)).collect::<Vec<_>>(), [(0, listed as u32), (1, listed as u32)]);
    }

    /// ESR's stones that make a unique from a plain item.
    #[test]
    #[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
    fn esr_data_a_unique_from_the_cube_is_found() {
        use crate::item::cube::{CubePlayer, PAGE_CUBE};
        let mut loot = Loot::new(std::sync::Arc::clone(&DATA), 1);
        loot.set_native_inventory_owner(0, 0, 3).unwrap();
        let cap = make_item(&DATA.tables, 900, b"cap ", mode::CONTAINER, PAGE_CUBE, 0);
        let mut stone = make_item(&DATA.tables, 901, b"an0 ", mode::CONTAINER, PAGE_CUBE, 0);
        stone.pos = (2, 0);
        loot.inventory(0).items.extend([cap, stone]);
        let player = CubePlayer { perks: 0, guid: 1, class_id: 0, level: 90, difficulty: 0, expansion: true, item_format: 0x65, ladder_excluded: false };
        assert!(loot.transmute(0, &player, &mut crate::item::esr_data_tests::Host).recipe.is_some());
        let made: Vec<_> = loot.inventory(0).items.iter().map(|item| (item.quality, item.file_index as u32)).collect();
        assert_eq!((made.len(), made[0].0), (1, quality::UNIQUE));
        assert_eq!(loot.discoveries.iter().map(|(client, found)| (*client, found.kind, found.id)).collect::<Vec<_>>(), [(0, ChronicleKind::Unique, made[0].1)]);
    }
}
