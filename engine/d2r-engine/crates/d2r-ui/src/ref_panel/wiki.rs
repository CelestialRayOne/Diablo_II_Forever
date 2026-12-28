//! Reads the guide files ESR ships for its in-game wiki (`#ESRWIKI 2`) as a reference table.
//!
//! `PAGE id label`, `ENTRY name subtitle`, then blocks: `BLOCK _ title subtitle set tier type` with `FIELD name value`, `TAG text`,
//! `NOTE text` and `LINE kind text` (`T` text, `S` stat, `H` heading, `C` column names, `R` row). In a row U+001F parts the cells and
//! U+001E the lines of a cell.

use super::{COLOUR_LEADS, RefColour};

const HEAD: &str = "#ESRWIKI\t2";
/// Only says that the calculator comes from the web.
const WEB_ONLY: &str = "ias-calculator";

#[derive(Default)]
struct Entry {
    name: String,
    subtitle: String,
    lines: Vec<(&'static str, String)>,
}

/// The table text ([`super::RefTable::parse`]) of a guide file; None for any other text.
pub(super) fn table_text(text: &str) -> Option<String> {
    let mut rows = text.strip_prefix('\u{feff}').unwrap_or(text).lines();
    if rows.next()?.trim_end() != HEAD {
        return None;
    }
    let mut out = format!("V\t{}\n", super::TABLE_FORMAT);
    let mut reader = Reader::default();
    for row in rows {
        reader.row(row, &mut out);
    }
    reader.finish(&mut out);
    Some(out)
}

#[derive(Default)]
struct Reader<'a> {
    page: Option<(&'a str, &'a str)>,
    section: (&'a str, &'a str),
    entry: Option<Entry>,
    /// The entry is the section's own text, which the next block without a title continues.
    running: bool,
    columns: Vec<&'a str>,
}

impl<'a> Reader<'a> {
    fn row(&mut self, row: &'a str, out: &mut String) {
        let fields: Vec<&str> = row.split('\t').collect();
        let field = |n: usize| fields.get(n).map_or("", |f| f.trim());
        match field(0) {
            "PAGE" => {
                self.finish(out);
                self.page = (field(1) != WEB_ONLY).then(|| (field(1), field(2)));
                if let Some((id, label)) = self.page {
                    out.push_str(&format!("C\t{id}\t{label}\n"));
                }
            }
            "ENTRY" => {
                self.finish(out);
                self.section = (field(1), field(2));
            }
            "BLOCK" if field(2).is_empty() && self.running => {
                self.columns.clear();
                self.say("white", "");
            }
            "BLOCK" => {
                self.finish(out);
                let (section, about) = self.section;
                let title = field(2);
                self.running = title.is_empty();
                let kind = [field(5), field(6)].into_iter().filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ");
                let subtitle = if self.running { [about, ""] } else { [field(3), field(4)] };
                let subtitle = subtitle.into_iter().chain([kind.as_str(), section]).find(|w| !w.is_empty() && *w != title);
                let name = if self.running { section } else { title };
                self.entry = Some(Entry { name: name.to_owned(), subtitle: subtitle.unwrap_or_default().to_owned(), lines: Vec::new() });
                if !self.running && !field(3).is_empty() {
                    self.say("grey", field(3));
                }
            }
            "FIELD" if !field(2).is_empty() => self.say("grey", &format!("{}: \u{ff}c0{}", field(1), field(2))),
            "TAG" => self.say("grey", &field(1).replace("\\n", " ")),
            "NOTE" => self.say("grey", &format!("Note: {}", field(1))),
            "LINE" => match field(1) {
                "C" => self.columns = field(2).split('\u{1f}').map(str::trim).collect(),
                "R" => self.table_row(field(2)),
                "H" => {
                    if self.entry.as_ref().is_some_and(|e| !e.lines.is_empty()) {
                        self.say("white", "");
                    }
                    self.say("gold", field(2));
                }
                _ => self.say("white", field(2)),
            },
            // Pictures, and the runes the text names again.
            _ => {}
        }
    }

    /// A row stands on lines of its own: the first cell, the short ones with their column names, then the last.
    fn table_row(&mut self, row: &str) {
        let cells: Vec<&str> = row.split('\u{1f}').map(str::trim).collect();
        let parts = |cell: &str| cell.split('\u{1e}').map(|p| p.trim().to_owned()).filter(|p| !plain(p).trim().is_empty()).collect::<Vec<_>>();
        self.say("gold", &parts(cells[0]).join("\u{ff}c0 + "));
        if cells.len() > 2 {
            let short: Vec<String> = (1..cells.len() - 1)
                .filter(|&n| !cells[n].is_empty())
                .map(|n| match self.columns.get(n) {
                    Some(name) => format!("{name}: \u{ff}c0{}\u{ff}c5", parts(cells[n]).join(", ")),
                    None => parts(cells[n]).join(", "),
                })
                .collect();
            self.say("grey", &short.join(",  "));
        }
        if cells.len() > 1 {
            for part in parts(cells[cells.len() - 1]) {
                self.say("white", &format!("\u{ff}c5- \u{ff}c0{part}"));
            }
        }
    }

    fn say(&mut self, colour: &'static str, text: &str) {
        if let Some(entry) = &mut self.entry {
            entry.lines.push((colour, known_colours(text)));
        }
    }

    fn finish(&mut self, out: &mut String) {
        self.columns.clear();
        self.running = false;
        let (Some(mut entry), Some((page, label))) = (self.entry.take(), self.page) else { return };
        if entry.name.is_empty() || entry.lines.is_empty() {
            return;
        }
        // The name comes first and once.
        let title = (!plain(&entry.lines[0].1).starts_with(&entry.name)).then(|| ("gold", entry.name.clone()));
        if title.is_some() {
            entry.lines.retain(|(_, text)| plain(text) != entry.name);
        }
        let mut search = format!("{} {} {} {label}", entry.name, entry.subtitle, self.section.0);
        let mut lines = String::new();
        for (colour, text) in title.iter().chain(&entry.lines) {
            search.push(' ');
            search.push_str(plain(text).trim());
            lines.push_str(&format!("L\t{colour}\t{text}\n"));
        }
        out.push_str(&format!("E\t{page}\t{}\t{}\t{search}\n{lines}", entry.name, entry.subtitle));
    }
}

/// `text` without zero-width spaces, and with the colours of newer texts as the nearest the panel has.
fn known_colours(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().filter(|&c| c != '\u{200b}').peekable();
    while let Some(c) = chars.next() {
        out.push(c);
        if COLOUR_LEADS.contains(&c) && chars.next_if_eq(&'c').is_some() {
            out.push('c');
            if let Some(code) = chars.next_if(|&code| !code.is_whitespace()) {
                out.push(match code {
                    'R' => '1',
                    'C' | 'G' => '2',
                    'B' => '3',
                    'H' => '4',
                    'K' | 'L' => '5',
                    'D' => '7',
                    'O' => '8',
                    'Y' => '9',
                    'P' => ';',
                    known if RefColour::from_code(known).is_some() => known,
                    _ => '0',
                });
            }
        }
    }
    out
}

fn plain(text: &str) -> String {
    super::colour_spans(text, RefColour::White).into_iter().map(|s| s.text).collect()
}

#[cfg(test)]
mod tests {
    use super::super::RefTable;

    const GUIDE: &str = "#ESRWIKI\t2\n\
        PAGE\thelp\tHelp\tWiki\n\
        ENTRY\tFirst Steps\tFor beginners\n\
        BLOCK\t0\t\t\t\t\t\t0\nLINE\tT\tOpen the \u{ff}cHcrate\u{ff}cN first.\nLINE\tT\t\u{200b}\n\
        BLOCK\t0\t\t\t\t\t\t0\nLINE\tC\tIngredients\u{1f}Result\nLINE\tR\tRuby\u{1e}Any Ring\u{1f}\u{ff}c3Fire Ring\u{1e}\u{ff}c3Ash\n\
        PAGE\titems\tItems\tWiki\n\
        ENTRY\tWeapons\t2 items\tsortable\n\
        BLOCK\t1\tOld Axe\t\t1 Socket\t\t\t2\nFIELD\tSockets\t1\nIMG\taxe\nRUNE\tel\tEl\nLINE\tS\t\u{ff}c4Old Axe\nLINE\tS\t\u{ff}c3+5 Damage\nNOTE\tIt is old.\n\
        BLOCK\t1\tAxe Prefixes\t\t\tPrefix\tAxe\t0\nLINE\tH\t\u{ff}c4Axe Prefixes (1)\nLINE\tC\tName\u{1f}Req Lvl\u{1f}Group\u{1f}Stats\nLINE\tR\tSharp\u{1f}9\u{1f}\u{1f}\u{ff}c3+9 Damage\n\
        PAGE\tias-calculator\tCalculator\tEndgame\nENTRY\tCalculator\t\nBLOCK\t0\t\t\t\t\t\t0\nLINE\tT\tNeeds the web.\n";

    fn lines(table: &RefTable, name: &str) -> Vec<String> {
        let entry = table.entry(table.find_entry(name).unwrap()).unwrap();
        entry.lines.iter().map(|l| super::plain(&l.text)).collect()
    }

    #[test]
    fn a_guide_file_becomes_a_table() {
        let table = RefTable::parse(GUIDE).unwrap();
        assert_eq!(table.diagnostics, Default::default(), "nothing is skipped");
        assert_eq!(table.categories.iter().map(|c| c.label.as_str()).collect::<Vec<_>>(), ["Help", "Items"], "no page that needs the web");
        assert_eq!(table.entries.iter().map(|e| (e.name.as_str(), e.subtitle.as_str())).collect::<Vec<_>>(), [
            ("First Steps", "For beginners"), ("Old Axe", "1 Socket"), ("Axe Prefixes", "Prefix Axe"),
        ]);
        assert_eq!(lines(&table, "First Steps"), ["First Steps", "Open the crate first.", "", "", "Ruby + Any Ring", "- Fire Ring", "- Ash"]);
        assert_eq!(lines(&table, "Old Axe"), ["Old Axe", "Sockets: 1", "+5 Damage", "Note: It is old."]);
        assert_eq!(lines(&table, "Axe Prefixes"), ["Axe Prefixes (1)", "Sharp", "Req Lvl: 9", "- +9 Damage"]);
        for (words, found) in [("sharp", "Axe Prefixes"), ("fire ring", "First Steps"), ("old damage", "Old Axe")] {
            let hits = table.search(words, None);
            assert_eq!(table.entry(hits[0]).unwrap().name, found, "{words}");
        }
        assert!(RefTable::parse("#ESRWIKI\t3\nPAGE\ta\tb\n").is_err(), "an unknown version is refused");
    }

    /// The files of the installed ESR, whole.
    #[test]
    #[ignore = "requires ESR in the Mods folder of D2R_GAME"]
    fn the_shipped_guides_are_read_whole() {
        let game = std::path::PathBuf::from(std::env::var_os("D2R_GAME").expect("D2R_GAME"));
        let folder = game.join("Mods/Eastern_Sun_Resurrected/d2rloader/plugins/esr-wiki-overlay");
        for (file, categories, entries) in [("wiki-data.txt", 16, 4000), ("cube-wiki-data.txt", 10, 90)] {
            let start = std::time::Instant::now();
            let table = RefTable::parse(&std::fs::read_to_string(folder.join(file)).unwrap()).unwrap();
            eprintln!("{file}: {} entries, {} bytes, {:?}", table.entries.len(), table.retained_bytes, start.elapsed());
            assert_eq!(table.diagnostics, Default::default());
            assert_eq!(table.categories.len(), categories);
            assert!(table.entries.len() >= entries);
            for entry in &table.entries {
                assert!(super::super::wrap_entry(entry, 60).iter().all(|l| l.plain() != super::super::TRUNCATION_NOTICE), "{}", entry.name);
                assert!(entry.lines.iter().all(|l| !l.text.contains(['\u{1e}', '\u{1f}'])), "{}", entry.name);
            }
        }
    }
}
