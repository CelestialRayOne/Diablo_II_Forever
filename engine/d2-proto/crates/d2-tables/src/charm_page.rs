//! D2RLoader's charm inventory (charm-inv): a page of its own whose charms work, while those of the backpack do not.

use crate::settings::GameSettings;

/// The page of the save file and the item messages.
pub const PAGE: u8 = 6;
/// The save file keeps four bits for each coordinate.
const LARGEST: u8 = 16;
/// The table with which a mod sets the size, below its package folder.
pub const TABLE: &str = "data/global/excel/d2rloader/charm-inv/charminv.txt";

/// How a charm that does not work is marked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tint {
    Red,
    Green,
    Blue,
    Yellow,
    PaleRed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CharmPage {
    /// Columns and rows.
    pub size: (u8, u8),
    /// Charms of the backpack work, too.
    pub backpack_works: bool,
    pub tint: Tint,
    /// The inventory gets a button that opens the page.
    pub button: bool,
}

/// `table` is the mod's own [`TABLE`], whose size counts more than the setting.
pub fn read(settings: &GameSettings, table: Option<&str>) -> Option<CharmPage> {
    let file = settings.plugin("charm-inv", "charm-inv")?;
    let on = |key: &str, default: bool| file.get(key).and_then(|v| v.as_bool()).unwrap_or(default);
    let text = |key: &str| file.get(key).and_then(|v| v.as_str()).unwrap_or_default();
    let chosen = match text("size") {
        "half" => (5, 4),
        "double" => (10, 8),
        "triple" => (10, 12),
        _ => (10, 4),
    };
    Some(CharmPage {
        size: table.and_then(table_size).unwrap_or(chosen),
        backpack_works: on("allow_inventory_charms", false),
        tint: match text("inactive_charm_tint") {
            "red" => Tint::Red,
            "green" => Tint::Green,
            "blue" => Tint::Blue,
            "pale_red" => Tint::PaleRed,
            _ => Tint::Yellow,
        },
        button: on("inject_inventory_button", true),
    })
}

fn table_size(text: &str) -> Option<(u8, u8)> {
    let mut lines = text.trim_start_matches('\u{feff}').lines().map(|line| line.split('\t').map(str::trim).collect::<Vec<_>>());
    let head = lines.next()?;
    let column = |name: &str| head.iter().position(|title| title.eq_ignore_ascii_case(name));
    let (id, x, y) = (column("Id")?, column("gridX")?, column("gridY")?);
    let row = lines.find(|row| row.get(id) == Some(&"charm-inv"))?;
    let edge = |at: usize| row.get(at)?.parse::<u8>().ok().filter(|cells| (1..=LARGEST).contains(cells));
    Some((edge(x)?, edge(y)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(file: &str, table: Option<&str>) -> Option<CharmPage> {
        read(&GameSettings::parse([("charm-inv".to_owned(), file.to_owned())].into()).unwrap().0, table)
    }

    #[test]
    fn the_mods_table_sets_the_size_before_the_setting() {
        let small = page("[charm-inv]\nsize = 'half'\ninactive_charm_tint = 'red'\n", None).unwrap();
        assert_eq!(small, CharmPage { size: (5, 4), backpack_works: false, tint: Tint::Red, button: true });
        let table = "Id\tgridX\tgridY\r\ncharm-inv\t8\t8\r\n";
        assert_eq!(page("[charm-inv]\nsize = 'half'\n", Some(table)).unwrap().size, (8, 8));
        // A row without a size leaves the setting in force, and so does one the save file cannot hold.
        assert_eq!(page("[charm-inv]\n", Some("Id\tgridX\tgridY\ncharm-inv\t\t\n")).unwrap().size, (10, 4));
        assert_eq!(page("[charm-inv]\n", Some("Id\tgridX\tgridY\ncharm-inv\t17\t8\n")).unwrap().size, (10, 4));
        assert_eq!(page("[other]\n", None), None);
        assert_eq!(GameSettings::VANILLA.charm_page, None);
    }
}
