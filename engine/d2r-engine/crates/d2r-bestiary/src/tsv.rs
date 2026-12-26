//! Tab-separated original tables (first row = column names, Latin-1 text), the same parse rule as
//! `d2r_audio::tables::Tsv`; columns are matched ignoring case (the installed headers spell some
//! slots in mixed case, `Rav` / `Lav`). Empty cells read as 0 in [`Tsv::int`] (the compiled table).
use std::collections::HashMap;

#[derive(Clone, Debug, Default)]
pub struct Tsv {
    cols: HashMap<String, usize>,
    pub header: Vec<String>,
    pub rows: Vec<Row>,
}

/// The cells of one row in one text. A `String` for each of them took 24 bytes and an allocation, blank or not: 75 MB
/// for the Bestiary's tables, which stay loaded.
#[derive(Debug, Default, Clone)]
pub struct Row {
    text: Box<str>,
    /// Where each cell ends in `text`.
    ends: Box<[u32]>,
}

impl Row {
    fn of<'a>(cells: impl Iterator<Item = &'a str>) -> Self {
        let (mut text, mut ends) = (String::new(), Vec::new());
        for cell in cells {
            text.push_str(cell);
            ends.push(text.len() as u32);
        }
        Self { text: text.into(), ends: ends.into() }
    }
    pub fn get(&self, cell: usize) -> Option<&str> {
        let end = *self.ends.get(cell)? as usize;
        let start = cell.checked_sub(1).map_or(0, |before| self.ends[before] as usize);
        Some(&self.text[start..end])
    }
    pub fn iter(&self) -> impl Iterator<Item = &str> {
        (0..self.ends.len()).filter_map(|cell| self.get(cell))
    }
}

impl Tsv {
    pub fn parse(bytes: &[u8]) -> Self {
        let text: String = bytes.iter().map(|&b| b as char).collect();
        let mut it = text.lines();
        let header: Vec<String> = it.next().map(|h| h.split('\t').map(|c| c.trim().trim_start_matches('\u{feff}').trim_start_matches("\u{ef}\u{bb}\u{bf}").to_owned()).collect()).unwrap_or_default();
        let mut cols = HashMap::new();
        for (i, c) in header.iter().enumerate() {
            cols.entry(c.to_ascii_lowercase()).or_insert(i);
        }
        let rows = it.filter(|l| !l.trim().is_empty()).map(|l| Row::of(l.split('\t').map(str::trim))).collect();
        Self { cols, header, rows }
    }
    pub fn has(&self, col: &str) -> bool {
        self.cols.contains_key(&col.to_ascii_lowercase())
    }
    pub fn col(&self, col: &str) -> Option<usize> {
        self.cols.get(&col.to_ascii_lowercase()).copied()
    }
    /// Cell text ("" for a missing column or a short row).
    pub fn get(&self, row: usize, col: &str) -> &str {
        match (self.rows.get(row), self.col(col)) {
            (Some(r), Some(c)) => r.get(c).unwrap_or(""),
            _ => "",
        }
    }
    /// Integer cell; empty or missing = 0; unparsable = 0 (the cell text stays visible through [`Self::get`]).
    pub fn int(&self, row: usize, col: &str) -> i32 {
        let v = self.get(row, col);
        v.parse::<i32>().or_else(|_| v.parse::<f64>().map(|f| f as i32)).unwrap_or(0)
    }
    /// Integer cell, `None` for a missing column (so "unknown" can be told from 0).
    pub fn int_opt(&self, row: usize, col: &str) -> Option<i32> {
        self.has(col).then(|| self.int(row, col))
    }
    pub fn flag(&self, row: usize, col: &str) -> bool {
        let v = self.get(row, col);
        !v.is_empty() && v != "0"
    }
    /// First row whose `col` equals `value` (ignoring case).
    pub fn find(&self, col: &str, value: &str) -> Option<usize> {
        let c = self.col(col)?;
        self.rows.iter().position(|r| r.get(c).is_some_and(|v| v.eq_ignore_ascii_case(value)))
    }
    pub fn len(&self) -> usize {
        self.rows.len()
    }
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cells_keep_their_text_and_their_place() {
        let t = Tsv::parse(b"Id\tName\tNote\n1\t K\xf6nig \t\n\n2\t\tx\t\n3\n");
        assert_eq!((t.len(), t.get(0, "name"), t.get(0, "Note")), (3, "K\u{f6}nig", ""));
        assert_eq!((t.get(1, "Name"), t.get(1, "Note"), t.int(1, "Id")), ("", "x", 2));
        assert_eq!((t.get(2, "Name"), t.rows[2].get(1)), ("", None), "a short row");
        assert_eq!(t.rows[1].iter().collect::<Vec<_>>(), ["2", "", "x", ""]);
    }
}
