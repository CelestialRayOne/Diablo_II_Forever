//! The lowest and highest value each stat of an item could have rolled, worked out from the installed affix, unique,
//! set and runeword tables. The hover card shows them on request ([`d2r_ui::item_stat_lines::StatRanges`]).
//!
//! The item does not say which cube recipe or superior bonus it got: those that explain most of its stats count, and
//! only what they agree on. A stat whose value lies outside the computed range is left out, because something else
//! changed it.
use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::item_affixes::LevelAffixes;
use d2_items::items::ItemQuality;
use d2r_assets::item_catalog::{CatalogFiles, WireRow};

/// The rolls of one table row by (stat, param). Fixed values count too: they add to another affix's roll.
type Rolls = BTreeMap<(u16, u32), (i64, i64)>;

#[derive(Debug, Default)]
pub(crate) struct RollTables {
    prefixes: Vec<Rolls>,
    suffixes: Vec<Rolls>,
    automagic: Vec<Rolls>,
    uniques: HashMap<u16, Rolls>,
    sets: HashMap<u16, Rolls>,
    /// By the string id the item packet carries. One name can stand for several recipes with their own rolls.
    runewords: HashMap<u16, Vec<Rolls>>,
    superior: Vec<ForTypes>,
    crafted: Vec<ForTypes>,
    /// The skills of the class whose skills an item of the type can carry by itself.
    staff: Vec<(String, BTreeSet<u32>)>,
    single_skill: Option<u16>,
}

#[derive(Debug)]
struct ForTypes {
    /// Item types or base codes; empty: every item.
    of: Vec<String>,
    not: Vec<String>,
    rolls: Rolls,
}

impl ForTypes {
    fn takes(&self, is: &dyn Fn(&str) -> bool) -> bool {
        (self.of.is_empty() || self.of.iter().any(|t| is(t))) && !self.not.iter().any(|t| is(t))
    }
}

/// The levels a skill of a base item can have.
const STAFF_SKILL: (i64, i64) = (1, 3);

/// What one item could have rolled.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ItemRolls {
    /// The rows belong to the item's runeword list, not to its own.
    pub runeword: bool,
    /// The table rows the item can come from; more than one for runewords, crafted and superior items.
    pub rows: Vec<BTreeMap<(u16, u32), (i64, i64)>>,
    /// The stats that the base itself can have.
    pub staff: BTreeSet<(u16, u32)>,
}

struct Table<'a> {
    columns: HashMap<&'a str, usize>,
    rows: Vec<Vec<&'a str>>,
}

impl<'a> Table<'a> {
    fn parse(text: &'a str) -> Self {
        let mut lines = text.trim_start_matches('\u{feff}').lines();
        let head = lines.next().unwrap_or_default().split('\t').map(str::trim);
        let mut columns = HashMap::new();
        for (index, name) in head.enumerate() {
            columns.entry(name).or_insert(index);
        }
        let rows = lines.filter(|l| !l.trim().is_empty()).map(|l| l.split('\t').map(str::trim).collect()).collect();
        Table { columns, rows }
    }

    fn cell(&self, row: &[&'a str], column: &str) -> &'a str {
        self.columns.get(column).and_then(|&c| row.get(c)).copied().unwrap_or("")
    }

    /// The records: every row but the `Expansion` separator.
    fn records(&self) -> impl Iterator<Item = &Vec<&'a str>> {
        self.rows.iter().filter(|r| r.first() != Some(&"Expansion"))
    }
}

/// One `func` / `stat` / `val` triple of properties.txt.
struct Step {
    func: u8,
    stat: Option<u16>,
    val: u32,
}

struct Properties {
    steps: HashMap<String, Vec<Step>>,
    skills: HashMap<String, u32>,
}

const MIN_DAMAGE: [u16; 2] = [21, 23];
const MAX_DAMAGE: [u16; 2] = [22, 24];
const ENHANCED_DAMAGE: [u16; 2] = [17, 18];
const ENHANCED_ARMOR: u16 = 16;

impl Properties {
    fn add(&self, out: &mut Rolls, code: &str, param: &str, min: &str, max: &str) {
        let Some(steps) = self.steps.get(&code.to_ascii_lowercase()) else { return };
        let (min, max) = (min.parse::<i64>().ok(), max.parse::<i64>().ok());
        let number = param.parse::<i64>().ok();
        let rolled = min.zip(max).map(|(lo, hi)| (lo, hi.max(lo)));
        let mut put = |stat: Option<u16>, param: u32, range: Option<(i64, i64)>| {
            if let (Some(stat), Some((lo, hi))) = (stat, range) {
                let sum = out.entry((stat, param)).or_default();
                *sum = (sum.0 + lo, sum.1 + hi);
            }
        };
        for step in steps {
            match step.func {
                1 | 3 | 8 | 13 => put(step.stat, 0, rolled),
                2 => put(step.stat.or(Some(ENHANCED_ARMOR)), 0, rolled),
                5 => MIN_DAMAGE.into_iter().for_each(|s| put(Some(s), 0, rolled)),
                6 => MAX_DAMAGE.into_iter().for_each(|s| put(Some(s), 0, rolled)),
                7 => ENHANCED_DAMAGE.into_iter().for_each(|s| put(Some(s), 0, rolled)),
                // Tabs count through all classes here, three to a class; the stat keeps eight places for each.
                10 => put(step.stat, number.map_or(0, |n| (n / 3 * 8 + n % 3) as u32), rolled.filter(|_| number.is_some())),
                15 => put(step.stat, 0, min.map(|v| (v, v))),
                16 => put(step.stat, 0, max.map(|v| (v, v))),
                17 => put(step.stat, 0, number.map(|v| (v, v)).or(rolled)),
                21 => put(step.stat, step.val, rolled),
                22 => {
                    let skill = number.and_then(|n| u32::try_from(n).ok()).or_else(|| self.skills.get(&param.to_ascii_lowercase()).copied());
                    put(step.stat, skill.unwrap_or_default(), rolled.filter(|_| skill.is_some()));
                }
                _ => {}
            }
        }
    }

    /// The rolls of `row`, whose columns `names` gives for each slot: property, parameter, lowest, highest.
    fn row<'a>(&self, table: &Table<'a>, row: &[&'a str], slots: u8, names: impl Fn(u8) -> [String; 4]) -> Rolls {
        let mut out = Rolls::new();
        for slot in 1..=slots {
            let [code, param, min, max] = names(slot).map(|column| table.cell(row, &column));
            self.add(&mut out, code, param, min, max);
        }
        out
    }
}

fn affix_columns(n: u8) -> [String; 4] {
    ["code", "param", "min", "max"].map(|part| format!("mod{n}{part}"))
}

fn quality_columns(n: u8) -> [String; 4] {
    ["prop", "par", "min", "max"].map(|part| format!("{part}{n}"))
}

fn recipe_columns(n: u8) -> [String; 4] {
    ["", " param", " min", " max"].map(|part| format!("mod {n}{part}"))
}

fn runeword_columns(n: u8) -> [String; 4] {
    ["Code", "Param", "Min", "Max"].map(|part| format!("T1{part}{n}"))
}

impl RollTables {
    pub(crate) fn load(files: &dyn CatalogFiles) -> Self {
        Self::build(|rel| files.read(rel).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default())
    }

    fn build(read: impl Fn(&str) -> String) -> Self {
        let excel = |name: &str| read(&format!("data/global/excel/{name}.txt"));
        let (stats, properties, skills) = (excel("itemstatcost"), excel("properties"), excel("skills"));
        let (stats, properties, skills) = (Table::parse(&stats), Table::parse(&properties), Table::parse(&skills));
        let ids: HashMap<&str, u16> = stats.rows.iter().enumerate()
            .filter_map(|(i, r)| Some((stats.cell(r, "Stat"), stats.cell(r, "*ID").parse().ok().or_else(|| u16::try_from(i).ok())?)))
            .collect();
        let steps = |r: &Vec<&str>| {
            (1..=7u8).filter_map(|n| {
                Some(Step {
                    func: properties.cell(r, &format!("func{n}")).parse().ok()?,
                    stat: ids.get(properties.cell(r, &format!("stat{n}"))).copied(),
                    val: properties.cell(r, &format!("val{n}")).parse().unwrap_or(0),
                })
            }).collect()
        };
        let properties = Properties {
            steps: properties.records().map(|r| (properties.cell(r, "code").to_ascii_lowercase(), steps(r))).collect(),
            skills: skills.rows.iter()
                .filter_map(|r| Some((skills.cell(r, "skill").to_ascii_lowercase(), skills.cell(r, "*Id").parse().ok()?)))
                .collect(),
        };
        let affixes = |name: &str| {
            let text = excel(name);
            let table = Table::parse(&text);
            table.records().map(|r| properties.row(&table, r, 3, affix_columns)).collect::<Vec<_>>()
        };
        let named = |name: &str, base: &str, slots: u8| {
            let text = excel(name);
            let table = Table::parse(&text);
            let mut out = HashMap::new();
            for (record, row) in table.records().enumerate() {
                let id = table.cell(row, "*ID");
                if id.is_empty() && table.cell(row, base).is_empty() {
                    continue;
                }
                if let Some(id) = if id.is_empty() { u16::try_from(record).ok() } else { id.parse().ok() } {
                    out.insert(id, properties.row(&table, row, slots, quality_columns));
                }
            }
            out
        };
        let names = read("data/local/lng/strings/item-runes.json");
        let names: HashMap<String, u32> = serde_json::from_str::<Vec<serde_json::Value>>(names.trim_start_matches('\u{feff}'))
            .unwrap_or_default().iter()
            .filter_map(|r| Some((r["Key"].as_str()?.to_owned(), r["id"].as_u64()?.try_into().ok()?)))
            .collect();
        let runes = excel("runes");
        let runes = Table::parse(&runes);
        let mut runewords: HashMap<u16, Vec<Rolls>> = HashMap::new();
        for row in runes.records() {
            if let Some(id) = names.get(runes.cell(row, "Name")).and_then(|&id| u16::try_from(id).ok()) {
                let rolls = properties.row(&runes, row, 7, runeword_columns);
                let rows = runewords.entry(id).or_default();
                if !rows.contains(&rolls) {
                    rows.push(rolls);
                }
            }
        }
        let cells = |table: &Table, row: &[&str], names: &mut dyn Iterator<Item = String>| -> Vec<String> {
            names.map(|n| table.cell(row, &n).to_owned()).filter(|v| !v.is_empty()).collect()
        };
        let text = excel("qualityitems");
        let table = Table::parse(&text);
        let superior = table.records().map(|row| ForTypes {
            of: cells(&table, row, &mut (1..=7).map(|n| format!("itype{n}"))),
            not: cells(&table, row, &mut (1..=5).map(|n| format!("etype{n}"))),
            rolls: properties.row(&table, row, 2, affix_columns),
        }).collect();
        let text = excel("cubemain");
        let table = Table::parse(&text);
        let crafted = table.records().filter_map(|row| {
            let mut output = table.cell(row, "output").trim_matches('"').split(',').map(str::trim);
            let made = output.next()?;
            // A property with a chance may be missing, so such a recipe explains nothing.
            let sure = |n: u8| matches!(table.cell(row, &format!("mod {n} chance")), "" | "100");
            if !output.any(|word| matches!(word, "crf" | "tmp")) || !(1..=5).all(sure) {
                return None;
            }
            let made = if made.starts_with("use") { table.cell(row, "input 1").trim_matches('"').split(',').next()? } else { made };
            Some(ForTypes { of: vec![made.trim().to_owned()], not: Vec::new(), rolls: properties.row(&table, row, 5, recipe_columns) })
        }).collect();
        let text = excel("itemtypes");
        let table = Table::parse(&text);
        let staff = table.records().filter(|row| !table.cell(row, "StaffMods").is_empty()).map(|row| {
            let class = table.cell(row, "StaffMods");
            let ids = skills.rows.iter().filter(|r| skills.cell(r, "charclass").eq_ignore_ascii_case(class));
            (table.cell(row, "Code").to_owned(), ids.filter_map(|r| skills.cell(r, "*Id").parse().ok()).collect())
        }).collect();
        RollTables {
            superior,
            crafted,
            staff,
            single_skill: ids.get("item_singleskill").copied(),
            prefixes: affixes("magicprefix"),
            suffixes: affixes("magicsuffix"),
            automagic: affixes("automagic"),
            uniques: named("uniqueitems", "code", 12),
            sets: named("setitems", "item", 9),
            runewords,
        }
    }

    /// `is`: whether the item is of a type or base code. `None`: nothing about the item's rolls is known.
    pub(crate) fn of(
        &self, quality: Option<ItemQuality>, row: WireRow, runeword: Option<u16>, affixes: Option<&LevelAffixes>, is: &dyn Fn(&str) -> bool,
    ) -> Option<ItemRolls> {
        let quality = quality?;
        let mut staff = BTreeSet::new();
        // A low quality item always gets one level.
        if let Some(stat) = self.single_skill.filter(|_| quality != ItemQuality::Inferior) {
            staff.extend(self.staff.iter().filter(|(kind, _)| is(kind)).flat_map(|(_, skills)| skills.iter().map(|&skill| (stat, skill))));
        }
        let rows = match runeword {
            Some(id) => self.runewords.get(&id).cloned(),
            None => self.rows(quality, row, affixes, is),
        };
        if rows.is_none() && staff.is_empty() {
            return None;
        }
        Some(ItemRolls { runeword: runeword.is_some(), rows: rows.unwrap_or_default(), staff })
    }

    fn rows(&self, quality: ItemQuality, row: WireRow, affixes: Option<&LevelAffixes>, is: &dyn Fn(&str) -> bool) -> Option<Vec<Rolls>> {
        let ranges = match (quality, row) {
            (ItemQuality::Unique, WireRow::Row(id)) => self.uniques.get(&id)?.clone(),
            (ItemQuality::Set, WireRow::Row(id)) => self.sets.get(&id)?.clone(),
            (ItemQuality::Superior, _) => {
                return Some(self.superior.iter().filter(|row| row.takes(is)).map(|row| row.rolls.clone()).collect());
            }
            (ItemQuality::Magic | ItemQuality::Rare | ItemQuality::Crafted | ItemQuality::Tempered, _) => {
                let affixes = affixes?;
                let mut sum = Rolls::new();
                let ids = (affixes.prefixes.iter().map(|id| (&self.prefixes, id)))
                    .chain(affixes.suffixes.iter().map(|id| (&self.suffixes, id)))
                    .chain(affixes.automagic.iter().map(|id| (&self.automagic, id)));
                for (table, id) in ids {
                    // An affix outside the table leaves the whole item unknown.
                    add_rolls(&mut sum, table.get(usize::from(*id).checked_sub(1)?)?);
                }
                if matches!(quality, ItemQuality::Crafted | ItemQuality::Tempered) {
                    return Some(self.crafted.iter().filter(|recipe| recipe.takes(is)).map(|recipe| {
                        let mut all = sum.clone();
                        add_rolls(&mut all, &recipe.rolls);
                        all
                    }).collect());
                }
                sum
            }
            _ => return None,
        };
        Some(vec![ranges])
    }
}

fn add_rolls(sum: &mut Rolls, more: &Rolls) {
    for (key, (lo, hi)) in more {
        let total = sum.entry(*key).or_default();
        *total = (total.0 + lo, total.1 + hi);
    }
}

impl ItemRolls {
    /// The ranges of the totals the card shows. `own` holds the values of the list the rows belong to, `base` those of
    /// the item's own list, `total` those with everything else on the item, such as gems. A fixed stat has no range.
    pub fn shown(&self, own: &BTreeMap<(u16, u32), i64>, base: &BTreeMap<(u16, u32), i64>, total: &BTreeMap<(u16, u32), i64>) -> BTreeMap<(u16, u32), (i64, i64)> {
        let mut out = self.shown_rows(own, total);
        for key in &self.staff {
            // A skill the item's row gives has the range of that row, or none.
            let (Some(&value), Some(all)) = (base.get(key), total.get(key)) else { continue };
            if !(STAFF_SKILL.0..=STAFF_SKILL.1).contains(&value) || self.rows.iter().any(|row| row.contains_key(key)) {
                continue;
            }
            out.insert(*key, (STAFF_SKILL.0 + all - value, STAFF_SKILL.1 + all - value));
        }
        out
    }

    fn shown_rows(&self, own: &BTreeMap<(u16, u32), i64>, total: &BTreeMap<(u16, u32), i64>) -> Rolls {
        let holds = |key, &(lo, hi): &(i64, i64)| own.get(key).is_some_and(|v| (lo..=hi).contains(v));
        // Of several rows only those count whose stats are all there, and of these the ones with most stats.
        let known = |r: &Rolls| r.values().filter(|range| **range != (0, 0)).count();
        let mut fitting: Vec<&Rolls> = match self.rows.as_slice() {
            [only] => vec![only],
            rows => rows.iter().filter(|r| r.iter().all(|(key, range)| *range == (0, 0) || holds(key, range))).collect(),
        };
        let most = fitting.iter().map(|r| known(r)).max();
        fitting.retain(|r| Some(known(r)) == most);
        let Some((first, others)) = fitting.split_first() else { return Rolls::new() };
        first.iter()
            .filter(|(key, range)| range.0 < range.1 && holds(key, range) && others.iter().all(|r| r.get(key) == Some(range)))
            .filter_map(|(key, &(lo, hi))| {
                let extra = total.get(key)? - own.get(key)?;
                Some((*key, (lo + extra, hi + extra)))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tables() -> RollTables {
        RollTables::build(|rel| {
            match rel.rsplit('/').next().unwrap() {
                "itemstatcost.txt" => "Stat\t*ID\nstrength\t0\nitem_addskill_tab\t188\nitem_singleskill\t107\nfiremindam\t48\nfiremaxdam\t49\nperlevel\t220\nitem_addclassskills\t83\n",
                "qualityitems.txt" => "mod1code\tmod1min\tmod1max\titype1\tetype1\nstr\t5\t10\tarmo\t\nstr\t11\t20\tarmo\t\nstr\t30\t90\tweap\tstaf\n",
                "cubemain.txt" => "input 1\toutput\tmod 1\tmod 1 min\tmod 1 max\tmod 2\tmod 2 min\tmod 2 max\thelm\nhelm,mag\tusetype,crf\tstr\t1\t9\t\t\t\t\n\
                    helm,mag\tusetype,crf\tstr\t1\t9\tdmg%\t50\t60\t\nring,mag\tusetype,crf\tstr\t1\t99\t\t\t\t\nhelm\tusetype,mag\tstr\t1\t99\t\t\t\t\n",
                "itemtypes.txt" => "Code\tStaffMods\nstaf\tsor\nhelm\t\n",
                "properties.txt" => "code\tfunc1\tstat1\tval1\tfunc2\tstat2\nstr\t1\tstrength\t\t\t\ndmg%\t7\t\t\t\t\nskilltab\t10\titem_addskill_tab\t\t\t\n\
                    skill\t22\titem_singleskill\t\t\t\ndmg-fire\t15\tfiremindam\t\t16\tfiremaxdam\nstr/lvl\t17\tperlevel\t\t\t\npal\t21\titem_addclassskills\t3\t\t\n",
                "skills.txt" => "skill\t*Id\tcharclass\nFire Bolt\t36\tsor\nBash\t126\tbar\n",
                "magicprefix.txt" => "Name\tmod1code\tmod1param\tmod1min\tmod1max\nA\tstr\t\t1\t5\nExpansion\t\t\t\t\nB\tskilltab\t4\t1\t2\n",
                "magicsuffix.txt" => "Name\tmod1code\tmod1param\tmod1min\tmod1max\nC\tstr\t\t10\t20\n",
                "uniqueitems.txt" => "index\t*ID\tcode\tprop1\tpar1\tmin1\tmax1\tprop2\tpar2\tmin2\tmax2\nU\t7\taxe\tskill\tfire bolt\t1\t3\tdmg-fire\t\t5\t9\n",
                "setitems.txt" => "index\t*ID\titem\tprop1\tpar1\tmin1\tmax1\nS\t\tcap\tpal\t\t1\t2\n",
                "runes.txt" => "Name\tT1Code1\tT1Param1\tT1Min1\tT1Max1\tT1Code2\tT1Param2\tT1Min2\tT1Max2\nRW1\tdmg%\t\t50\t90\tstr/lvl\t8\t\t\nRW1\tdmg%\t\t150\t190\tstr/lvl\t8\t\t\n",
                "item-runes.json" => r#"[{"id":20507,"Key":"RW1","enUS":"x"}]"#,
                _ => "",
            }.to_owned()
        })
    }

    #[test]
    fn every_kind_of_item_gives_its_rolls() {
        let t = tables();
        let affixes = LevelAffixes { prefixes: vec![1, 2], suffixes: vec![1], automagic: None };
        let rare = t.of(Some(ItemQuality::Rare), WireRow::NotDecoded, None, Some(&affixes), &|_| false).unwrap();
        assert_eq!(rare.rows, [Rolls::from([((0, 0), (11, 25)), ((188, 9), (1, 2))])], "two affixes add up; tab 4 is class 1, tab 1");
        let unique = t.of(Some(ItemQuality::Unique), WireRow::Row(7), None, None, &|_| false).unwrap();
        assert_eq!(unique.rows, [Rolls::from([((107, 36), (1, 3)), ((48, 0), (5, 5)), ((49, 0), (9, 9))])]);
        assert_eq!(t.of(Some(ItemQuality::Set), WireRow::Row(0), None, None, &|_| false).unwrap().rows, [Rolls::from([((83, 3), (1, 2))])]);
        let word = t.of(Some(ItemQuality::Normal), WireRow::NotDecoded, Some(20507), None, &|_| false).unwrap();
        let recipe = |lo, hi| Rolls::from([((17, 0), (lo, hi)), ((18, 0), (lo, hi)), ((220, 0), (8, 8))]);
        assert_eq!((word.runeword, &word.rows), (true, &vec![recipe(50, 90), recipe(150, 190)]));
        // The item's own values tell which recipe it is.
        let own = BTreeMap::from([((17, 0), 160), ((18, 0), 160), ((220, 0), 8)]);
        assert_eq!(word.shown(&own, &own, &own), Rolls::from([((17, 0), (150, 190)), ((18, 0), (150, 190))]));
        let neither = BTreeMap::from([((17, 0), 120), ((18, 0), 120), ((220, 0), 8)]);
        assert!(word.shown(&neither, &neither, &neither).is_empty());
        for (quality, row) in [(ItemQuality::Unique, WireRow::Row(8)), (ItemQuality::Normal, WireRow::NotDecoded)] {
            assert_eq!(t.of(Some(quality), row, None, Some(&affixes), &|_| false), None);
        }
        let outside = LevelAffixes { prefixes: vec![9], ..affixes };
        assert_eq!(t.of(Some(ItemQuality::Rare), WireRow::NotDecoded, None, Some(&outside), &|_| false), None);
    }

    #[test]
    fn only_true_ranges_are_shown_and_gems_move_them() {
        let rolls = ItemRolls { runeword: false, rows: vec![Rolls::from([((0, 0), (11, 25)), ((1, 0), (5, 5)), ((2, 0), (1, 3)), ((3, 0), (1, 3))])], staff: Default::default() };
        let own = BTreeMap::from([((0, 0), 20), ((1, 0), 5), ((2, 0), 9)]);
        let total = BTreeMap::from([((0, 0), 30), ((1, 0), 5), ((2, 0), 9)]);
        assert_eq!(rolls.shown(&own, &own, &total), Rolls::from([((0, 0), (21, 35))]));
    }

    #[test]
    fn superior_crafted_and_staff_stats_have_ranges() {
        let t = tables();
        let armour = t.of(Some(ItemQuality::Superior), WireRow::NotDecoded, None, None, &|kind| kind == "armo").unwrap();
        let value = |v| BTreeMap::from([((0, 0), v)]);
        assert_eq!(armour.shown(&value(12), &value(12), &value(12)), Rolls::from([((0, 0), (11, 20))]));
        assert!(armour.shown(&value(40), &value(40), &value(40)).is_empty(), "40 is a bonus of weapons only");
        let staff = t.of(Some(ItemQuality::Superior), WireRow::NotDecoded, None, None, &|kind| ["staf", "weap"].contains(&kind)).unwrap();
        assert!(staff.rows.is_empty(), "the row leaves staves out");

        let affixes = LevelAffixes { prefixes: vec![1], suffixes: vec![], automagic: None };
        let helm = t.of(Some(ItemQuality::Crafted), WireRow::NotDecoded, None, Some(&affixes), &|kind| kind == "helm").unwrap();
        assert_eq!(helm.rows.len(), 2);
        let two = BTreeMap::from([((0, 0), 8), ((17, 0), 55), ((18, 0), 55)]);
        assert_eq!(helm.shown(&two, &two, &two), Rolls::from([((0, 0), (2, 14)), ((17, 0), (50, 60)), ((18, 0), (50, 60))]));

        // A skill of the base, one of another class and one above what a base can have.
        let own = BTreeMap::from([((107, 36), 2), ((107, 126), 2)]);
        let total = BTreeMap::from([((107, 36), 3), ((107, 126), 2)]);
        assert_eq!(staff.shown(&own, &own, &total), Rolls::from([((107, 36), (2, 4))]));
        assert!(t.of(Some(ItemQuality::Inferior), WireRow::NotDecoded, None, None, &|kind| kind == "staf").is_none());
    }

    /// Every roll of the installed ESR tables is read: no property code of an affix, unique, set or runeword is unknown.
    #[test]
    #[ignore = "requires D2_SERVER_ESR_MODS_DIR"]
    fn esr_tables_give_ranges() {
        let root = std::path::PathBuf::from(std::env::var_os("D2_SERVER_ESR_MODS_DIR").expect("D2_SERVER_ESR_MODS_DIR")).join("esr");
        let t = RollTables::build(|rel| std::fs::read(root.join(rel)).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default());
        let ranged = |rolls: &mut dyn Iterator<Item = &Rolls>| {
            let all: Vec<_> = rolls.collect();
            (all.len(), all.iter().filter(|r| r.values().any(|(lo, hi)| lo < hi)).count())
        };
        let counts = [
            ranged(&mut t.prefixes.iter()), ranged(&mut t.suffixes.iter()), ranged(&mut t.automagic.iter()),
            ranged(&mut t.uniques.values()), ranged(&mut t.sets.values()), ranged(&mut t.runewords.values().flatten()),
            ranged(&mut t.crafted.iter().map(|row| &row.rolls)),
        ];
        eprintln!("ESR DATA rows and rows with a range: {counts:?}");
        assert!(counts.iter().all(|&(rows, ranges)| rows > 100 && ranges > 0), "{counts:?}");
        assert!(t.superior.iter().any(|row| row.rolls.values().any(|(lo, hi)| lo < hi)));
        assert!(t.staff.len() > 10 && t.staff.iter().all(|(_, skills)| skills.len() >= 30), "{:?}", t.staff);
    }
}
