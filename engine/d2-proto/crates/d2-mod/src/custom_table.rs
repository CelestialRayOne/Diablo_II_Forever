//! Tables of a mod's own: a tab-separated file with a declared type for each column. The whole table is checked when
//! the mod loads, so a mod never meets a wrong cell in the middle of a game.
//!
//! ```toml
//! [[tables]]
//! name = "bounties"
//! file = "tables/bounties.txt"
//! key = "code"
//! columns = { code = "text", level = "int", chance = "number", hidden = "flag" }
//! ```
//!
//! A Wasm module reads a table with `read_mod_file("table:bounties")`: a JSON list with one object for each row.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::{ModError, ModManifest, ModResult, TsvTable};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColumnType {
    /// A whole number. Empty: 0.
    Int,
    /// Empty: 0.
    Number,
    Text,
    /// `1`, `0` or empty.
    Flag,
}

/// One `[[tables]]` declaration.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TableDecl {
    pub name: String,
    /// The file relative to the mod directory.
    pub file: String,
    /// A column whose cells are filled and different in every row.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    pub columns: BTreeMap<String, ColumnType>,
}

/// The rows of a checked table.
#[derive(Clone, Debug, PartialEq)]
pub struct CustomTable {
    pub rows: Vec<Map<String, Value>>,
    key: Option<String>,
}

impl CustomTable {
    pub fn load(mod_dir: &Path, decl: &TableDecl) -> ModResult<Self> {
        let file = crate::confined_fs::open_confined_file(mod_dir, &decl.file, false)
            .map_err(|_| wrong(decl, format!("there is no file {}", decl.file)))?;
        Self::parse(decl, &std::io::read_to_string(file)?)
    }

    pub fn parse(decl: &TableDecl, text: &str) -> ModResult<Self> {
        let table = TsvTable::parse_str(text);
        let columns: Vec<_> = decl.columns.iter().map(|(name, kind)| (name, *kind, table.column_index(name))).collect();
        if let Some((name, ..)) = columns.iter().find(|(.., at)| at.is_none()) {
            return Err(wrong(decl, format!("the file has no column {name}")));
        }
        if let Some(key) = decl.key.as_ref().filter(|key| !decl.columns.contains_key(*key)) {
            return Err(wrong(decl, format!("the key {key} is not a declared column")));
        }
        let mut seen = BTreeSet::new();
        let mut rows = Vec::new();
        for (line, cells) in table.rows.iter().enumerate().filter(|(_, cells)| cells.iter().any(|cell| !cell.trim().is_empty())) {
            let mut row = Map::new();
            for &(name, kind, at) in &columns {
                let cell = at.and_then(|at| cells.get(at)).map_or("", |cell| cell.trim());
                // The header is line 1.
                let value = value(kind, cell).ok_or_else(|| wrong(decl, format!("line {}, column {name}: {cell:?} is not {}", line + 2, wanted(kind))))?;
                if decl.key.as_ref() == Some(name) && (cell.is_empty() || !seen.insert(cell.to_owned())) {
                    return Err(wrong(decl, format!("line {}, column {name}: {cell:?} is empty or already used", line + 2)));
                }
                row.insert(name.clone(), value);
            }
            rows.push(row);
        }
        Ok(Self { rows, key: decl.key.clone() })
    }

    /// The row whose key cell is `key`.
    pub fn find(&self, key: &str) -> Option<&Map<String, Value>> {
        let column = self.key.as_ref()?;
        self.rows.iter().find(|row| match &row[column] {
            Value::String(text) => text == key,
            value => value.to_string() == key,
        })
    }
}

fn wrong(decl: &TableDecl, why: String) -> ModError {
    ModError::Manifest(format!("table {}: {why}", decl.name))
}

fn wanted(kind: ColumnType) -> &'static str {
    match kind {
        ColumnType::Int => "a whole number",
        ColumnType::Number => "a number",
        ColumnType::Text => "a text",
        ColumnType::Flag => "0 or 1",
    }
}

fn value(kind: ColumnType, cell: &str) -> Option<Value> {
    match (kind, cell) {
        (ColumnType::Text, _) => Some(cell.into()),
        (ColumnType::Flag, "" | "0") => Some(false.into()),
        (ColumnType::Flag, "1") => Some(true.into()),
        (ColumnType::Flag, _) => None,
        (_, "") => Some(0.into()),
        (ColumnType::Int, _) => cell.parse::<i64>().ok().map(Value::from),
        (ColumnType::Number, _) => cell.parse::<f64>().ok().filter(|v| v.is_finite()).map(Value::from),
    }
}

/// Checks every table a manifest declares.
pub(crate) fn check(mod_dir: &Path, tables: &[TableDecl]) -> ModResult<()> {
    let mut names = BTreeSet::new();
    for decl in tables {
        if !names.insert(&decl.name) {
            return Err(wrong(decl, "declared twice".into()));
        }
        CustomTable::load(mod_dir, decl)?;
    }
    Ok(())
}

/// The table `name` of the mod in `mod_dir` as JSON.
pub fn json_of(mod_dir: &Path, name: &str) -> ModResult<Vec<u8>> {
    let manifest = ModManifest::parse_toml(&std::fs::read_to_string(mod_dir.join("mod.toml"))?)?;
    let decl = manifest.tables.iter().find(|decl| decl.name == name).ok_or_else(|| ModError::Manifest(format!("there is no table {name}")))?;
    serde_json::to_vec(&CustomTable::load(mod_dir, decl)?.rows).map_err(|e| ModError::Manifest(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const MANIFEST: &str = "id = 'x'\nname = 'X'\n[[tables]]\nname = 'bounties'\nfile = 'bounties.txt'\nkey = 'code'\ncolumns = { code = 'text', level = 'int', chance = 'number', hidden = 'flag' }\n";

    fn read(text: &str) -> Result<CustomTable, String> {
        let manifest = ModManifest::parse_toml(MANIFEST).unwrap();
        CustomTable::parse(&manifest.tables[0], text).map_err(|e| e.to_string())
    }

    #[test]
    fn cells_have_the_declared_types_and_a_wrong_one_names_its_place() {
        let table = read("code\tnotes\tlevel\tchance\thidden\r\nrat\tx\t12\t0.5\t1\r\n\t\t\t\t\r\ncow\t\t\t\t\r\n").unwrap();
        assert_eq!(table.rows.len(), 2, "an empty line is no row");
        let rat = table.find("rat").unwrap();
        assert_eq!((rat["level"].as_i64(), rat["chance"].as_f64(), rat["hidden"].as_bool()), (Some(12), Some(0.5), Some(true)));
        assert_eq!(table.find("cow").unwrap()["level"], 0);
        assert!(!rat.contains_key("notes"), "a column nobody declared stays out");
        for (text, why) in [
            ("code\tlevel\tchance\n", "no column hidden"),
            ("code\tlevel\tchance\thidden\nrat\tmany\t\t\n", "line 2, column level: \"many\" is not a whole number"),
            ("code\tlevel\tchance\thidden\nrat\t\t\t\nrat\t\t\t\n", "line 3, column code: \"rat\" is empty or already used"),
        ] {
            let error = read(text).unwrap_err();
            assert!(error.contains(why), "{error}");
        }
    }

    #[test]
    fn a_mod_with_a_wrong_table_does_not_load() {
        let dir = std::env::temp_dir().join(format!("d2-mod-custom-table-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("mod.toml"), MANIFEST).unwrap();
        let load = |text: &str| {
            std::fs::write(dir.join("bounties.txt"), text).unwrap();
            ModManifest::load_from_file(&dir.join("mod.toml")).is_ok()
        };
        assert!(!load("code\tlevel\tchance\thidden\nrat\tmany\t\t\n"));
        assert!(load("code\tlevel\tchance\thidden\nrat\t3\t\t\n"));
        let json: Value = serde_json::from_slice(&json_of(&dir, "bounties").unwrap()).unwrap();
        assert_eq!(json[0]["level"], 3);
        assert!(json_of(&dir, "others").is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
