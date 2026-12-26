//! With which mods a hero was played last. A save holds row numbers of the mod's tables, so the same bytes mean other
//! items when the rows moved. A small file beside the save remembers the mods and the rows; the character screen warns
//! before a hero goes into a game that reads its save differently.
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use d2_tables::environment::digest;
use d2_tables::table::Table;
use d2r_ui::frontend::ModMark;

use crate::open_game::sibling;

/// A mod by its folder name, with the name and version a player knows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Mod {
    id: String,
    version: String,
    name: String,
}

/// The part of a table a save depends on, over its first rows. Rows a newer version adds behind them do not count.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Rows {
    table: String,
    digests: Vec<u64>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Origin {
    mods: Vec<Mod>,
    /// How many rows each table had, and the digest over them.
    tables: Vec<(String, usize, u64)>,
}

/// The tables whose row numbers are in a save, with the columns that must stay.
const SAVED_ROWS: &[(&str, &[&str])] = &[
    ("automagic", &["name"]),
    ("magicprefix", &["name"]),
    ("magicsuffix", &["name"]),
    ("rareprefix", &["name"]),
    ("raresuffix", &["name"]),
    ("setitems", &["index"]),
    ("skills", &["skill"]),
    ("uniqueitems", &["index"]),
    (STATS, &["stat", "saved", "csvbits", "csvparam", "save bits", "save add", "save param bits"]),
];
const STATS: &str = "itemstatcost";

/// The digest after each row, so that a shorter table of an older version compares with the start of a longer one.
fn rows(name: &str, table: &Table, columns: &[&str]) -> Rows {
    let columns: Vec<_> = columns.iter().filter_map(|c| table.col(c)).collect();
    let mut value = 0;
    let digests = table.records().into_iter().map(|row| {
        for &column in &columns {
            value = digest(value, row.get(column).map_or("", |cell| cell.trim()).as_bytes());
        }
        value
    });
    Rows { table: name.to_owned(), digests: digests.collect() }
}

/// The tables of this game. Empty without game files.
fn installed_rows() -> &'static [Rows] {
    static ROWS: OnceLock<Vec<Rows>> = OnceLock::new();
    ROWS.get_or_init(|| {
        let Some(files) = d2r_assets::gamefiles::active() else { return Vec::new() };
        let read = |&(name, columns): &(&str, &[&str])| {
            let bytes = files.read(&format!("data/global/excel/{name}.txt")).ok()?;
            Some(rows(name, &Table::parse(name, bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes)), columns))
        };
        SAVED_ROWS.iter().filter_map(read).collect()
    })
}

fn enabled_mods() -> Vec<Mod> {
    let mods = crate::mods::enabled_mod_dirs();
    let manifests = mods.iter().filter_map(|m| d2_mod::ModManifest::load_from_file(&m.dir.join("mod.toml")).ok());
    manifests.map(|m| Mod { id: m.id, version: m.version, name: m.name }).collect()
}

/// The mods of this client in one line, and their versions: what the public list shows about a game.
pub fn playing() -> (String, String) {
    let mods = enabled_mods();
    let joined = |of: fn(&Mod) -> &str| mods.iter().map(of).filter(|text| !text.is_empty()).collect::<Vec<_>>().join(" + ");
    (joined(|m| &m.name), joined(|m| &m.version))
}

fn older(now: &str, then: &str) -> bool {
    matches!(d2_gs::d2r::compare_semver(now, then), Ok(std::cmp::Ordering::Less))
}

impl Origin {
    fn file(save: &Path) -> PathBuf {
        sibling(save, "origin")
    }

    fn now(mods: &[Mod], rows: &[Rows]) -> Self {
        let table = |r: &Rows| (r.table.clone(), r.digests.len(), r.digests.last().copied().unwrap_or(0));
        Self { mods: mods.to_vec(), tables: rows.iter().map(table).collect() }
    }

    /// `mod id version name` and `table name rows digest`, one a line.
    fn text(&self) -> String {
        let mods = self.mods.iter().map(|m| format!("mod {} {} {}\n", m.id, m.version, m.name));
        let tables = self.tables.iter().map(|(name, count, digest)| format!("table {name} {count} {digest:016x}\n"));
        mods.chain(tables).collect()
    }

    /// Lines nobody knows are from a later version of this program and do not count.
    fn parse(text: &str) -> Self {
        let mut origin = Self::default();
        for line in text.lines() {
            let mut words = line.splitn(4, ' ');
            let (kind, a, b, c) = (words.next(), words.next(), words.next(), words.next());
            match (kind, a, b, c) {
                (Some("mod"), Some(id), Some(version), Some(name)) => {
                    origin.mods.push(Mod { id: id.into(), version: version.into(), name: name.into() });
                }
                (Some("table"), Some(name), Some(count), Some(digest)) => {
                    if let (Ok(count), Ok(digest)) = (count.parse(), u64::from_str_radix(digest, 16)) {
                        origin.tables.push((name.into(), count, digest));
                    }
                }
                _ => {}
            }
        }
        origin
    }

    fn mark(&self, mods: &[Mod], rows: &[Rows]) -> ModMark {
        let mut warnings = Vec::new();
        for then in &self.mods {
            match mods.iter().find(|m| m.id == then.id) {
                None => warnings.push(format!("{} is not active.", then.name)),
                Some(now) if older(&now.version, &then.version) => {
                    warnings.push(format!("{} was at version {}, this is {}.", then.name, then.version, now.version));
                }
                Some(_) => {}
            }
        }
        let same = |(name, count, digest): &&(String, usize, u64)| {
            // A table that cannot be read now says nothing.
            let Some(now) = rows.iter().find(|r| r.table == *name) else { return true };
            *count == 0 || now.digests.get(count - 1) == Some(digest)
        };
        let changed: Vec<_> = self.tables.iter().filter(|t| !same(t)).map(|(name, ..)| name.as_str()).collect();
        if changed.contains(&STATS) {
            warnings.push("Item properties have other numbers or sizes.".into());
        }
        let moved: Vec<_> = changed.into_iter().filter(|name| *name != STATS).collect();
        if !moved.is_empty() {
            warnings.push(format!("Rows moved in {}.", moved.join(", ")));
        }
        let names = match self.mods.as_slice() {
            [] => String::new(),
            [one] => one.name.clone(),
            [first, rest @ ..] => format!("{} +{}", first.name, rest.len()),
        };
        ModMark { names, warnings }
    }
}

/// Remembers that the game of now wrote `save`.
pub fn written(save: &Path) {
    let origin = Origin::now(&enabled_mods(), installed_rows());
    if origin == Origin::default() {
        return;
    }
    let file = Origin::file(save);
    let text = origin.text();
    if std::fs::read_to_string(&file).ok().as_deref() != Some(&text) && let Err(e) = std::fs::write(&file, text) {
        crate::notices::tell(crate::notices::Level::Warning, format!("The list of mods was not kept in {}: {e}", file.display()));
    } else if logged() {
        let mods: Vec<_> = origin.mods.iter().map(|m| format!("{} {}", m.id, m.version)).collect();
        eprintln!("own-games: {:?} was written with {}", save.file_name().unwrap_or_default(), mods.join(", "));
    }
}

/// What to show of the hero in `save`.
pub fn mark(save: &Path) -> ModMark {
    let Ok(text) = std::fs::read_to_string(Origin::file(save)) else { return ModMark::default() };
    let mark = Origin::parse(&text).mark(&enabled_mods(), installed_rows());
    if logged() {
        eprintln!("own-games: {:?} was last written with {}; {} warnings", save.file_name().unwrap_or_default(), mark.names, mark.warnings.len());
    }
    mark
}

fn logged() -> bool {
    d2_tables::logs::on(d2_tables::logs::Subject::Characters)
}

/// The record goes with its hero.
pub fn forget(save: &Path) {
    let _ = std::fs::remove_file(Origin::file(save));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(columns: &[&str], text: &str) -> Rows {
        rows("skills", &Table::parse("skills", text.as_bytes()), columns)
    }

    fn a_mod(id: &str, version: &str) -> Mod {
        Mod { id: id.into(), version: version.into(), name: format!("The {id} mod") }
    }

    #[test]
    fn a_hero_of_another_version_is_marked_and_added_rows_are_fine() {
        let then = table(&["skill"], "skill\tdamage\nattack\t1\nkick\t2\n");
        let more = table(&["skill"], "skill\tdamage\nattack\t5\nkick\t2\njump\t1\n");
        let moved = table(&["skill"], "skill\tdamage\njump\t1\nattack\t1\nkick\t2\n");
        let fewer = table(&["skill"], "skill\tdamage\nattack\t1\n");
        let mods = [a_mod("east", "1.2.0"), a_mod("extra", "1.0.0")];
        let origin = Origin::parse(&Origin::now(&mods, std::slice::from_ref(&then)).text());
        assert_eq!(origin, Origin::now(&mods, std::slice::from_ref(&then)));
        let warnings = |mods: &[Mod], rows: &Rows| origin.mark(mods, std::slice::from_ref(rows)).warnings;
        assert_eq!(origin.mark(&mods, &[then]).names, "The east mod +1");
        assert!(warnings(&mods, &more).is_empty());
        assert_eq!(warnings(&mods, &moved), ["Rows moved in skills."]);
        assert_eq!(warnings(&mods, &fewer), ["Rows moved in skills."]);
        let old = [a_mod("east", "1.1.0")];
        assert_eq!(warnings(&old, &more), ["The east mod was at version 1.2.0, this is 1.1.0.", "The extra mod is not active."]);
        assert!(warnings(&[a_mod("east", "1.3.0"), a_mod("extra", "1.0.0")], &more).is_empty());
    }

    #[test]
    fn a_stat_of_another_size_is_named_apart() {
        let stats = |bits: u8| rows(STATS, &Table::parse(STATS, format!("Stat\tSave Bits\nstrength\t{bits}\n").as_bytes()), SAVED_ROWS[8].1);
        let origin = Origin::now(&[], &[stats(8)]);
        assert!(origin.mark(&[], &[stats(8)]).warnings.is_empty());
        assert_eq!(origin.mark(&[], &[stats(9)]).warnings, ["Item properties have other numbers or sizes."]);
    }
}
