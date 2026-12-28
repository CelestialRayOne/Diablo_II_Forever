//! Every cube recipe of ESR, transmuted from inputs built out of its own row. The expected output is read from the text
//! table, so the compiled recipe is checked too. Rows share the work in parts:
//! `tools/esr-data-test.sh esr_data_recipes_3`.

use std::{collections::{BTreeMap, BTreeSet}, sync::{Arc, LazyLock}};

use super::affix::ModList;
use super::cube::{CubeHost, CubePlayer, LocalDate, PAGE_CUBE, SpecialOutput, StatRead};
use super::drop::quality;
use super::esr_data_tests::{DATA, context, path};
use super::generate::{self, GenContext, Item, flag, mode, stat};
use super::ground::Loot;

const PARTS: usize = 10;
const PLAYER_LEVEL: i32 = 90;
const QUALITIES: [&str; 9] = ["low", "nor", "hiq", "mag", "set", "rar", "uni", "crf", "tmp"];
/// How many bases are tried for an input that names an item type.
const BASES: usize = 24;

type Row = BTreeMap<String, String>;

fn text_table(name: &str) -> Vec<Row> {
    let bytes = std::fs::read(path("D2_SERVER_ESR_MODS_DIR").join("esr/data/global/excel").join(name)).unwrap();
    let text = String::from_utf8_lossy(&bytes);
    let mut lines = text.lines();
    let heads: Vec<_> = lines.next().unwrap().split('\t').map(str::to_owned).collect();
    lines.map(|line| heads.iter().cloned().zip(line.split('\t').map(str::to_owned)).collect()).collect()
}

struct Tables {
    recipes: Vec<Row>,
    /// Properties by code: the plain stats they add to.
    properties: BTreeMap<String, Option<Vec<u32>>>,
    /// Groups of properties, of which some are taken.
    groups: BTreeSet<String>,
    classes: BTreeMap<String, i32>,
    types: BTreeMap<String, i32>,
    /// Quality, row, base code and lowest level of the set and unique items by name.
    named: BTreeMap<String, (i32, i32, String, i32)>,
}

static TEXT: LazyLock<Tables> = LazyLock::new(|| {
    let t = &DATA.tables;
    let mut classes = BTreeMap::new();
    for (class, row) in t.items.iter().enumerate() {
        classes.entry(padded_text(row.code())).or_insert(class as i32);
    }
    let types: BTreeMap<_, _> = text_table("itemtypes.txt").into_iter().map(|row| row["Code"].clone()).filter(|code| !code.is_empty())
        .filter_map(|code| Some((code.clone(), t.type_from_code(&padded(&code))?))).collect();
    let mut named = BTreeMap::new();
    for (file, column, quality) in [("setitems.txt", "item", quality::SET), ("uniqueitems.txt", "code", quality::UNIQUE)] {
        for (row, item) in text_table(file).iter().filter(|row| row["index"] != "Expansion" && !row[column].is_empty()).enumerate() {
            named.insert(item["index"].clone(), (quality, row as i32, item[column].clone(), if item["spawnable"] == "1" { number(item, "lvl") } else { i32::MAX }));
        }
    }
    let stats: BTreeMap<_, _> = text_table("itemstatcost.txt").iter().enumerate().map(|(id, row)| (row["Stat"].clone(), id as u32)).collect();
    let properties = text_table("properties.txt").into_iter().map(|row| {
        let plain = (1..=7).filter(|k| !row[&format!("func{k}")].is_empty())
            .map(|k| ["1", "3"].contains(&row[&format!("func{k}")].as_str()).then(|| stats.get(&row[&format!("stat{k}")]).copied()).flatten()).collect();
        (row["code"].clone(), plain)
    }).collect();
    let groups = text_table("propertygroups.txt").into_iter().map(|row| row["code"].clone()).collect();
    Tables { recipes: text_table("cubemain.txt"), properties, groups, classes, types, named }
});

fn padded(code: &str) -> [u8; 4] {
    std::array::from_fn(|k| code.as_bytes().get(k).copied().unwrap_or(b' '))
}

fn padded_text(code: u32) -> String {
    String::from_utf8_lossy(&code.to_le_bytes()).trim_end().to_owned()
}

fn number(row: &Row, column: &str) -> i32 {
    row[column].trim().parse().unwrap_or(0)
}

/// A cell such as `"weap,nru,qty=2"`: its first word and the others.
fn cell<'a>(row: &'a Row, column: &str) -> Option<(&'a str, Vec<&'a str>)> {
    let mut words = row[column].trim_matches('"').split(',');
    let first = words.next().filter(|word| !word.is_empty())?;
    Some((first, words.collect()))
}

fn quality_of(words: &[&str]) -> Option<i32> {
    words.iter().find_map(|word| QUALITIES.iter().position(|name| name == word)).map(|at| at as i32 + 1)
}

fn value_of(words: &[&str], key: &str) -> Option<i32> {
    words.iter().find_map(|word| word.strip_prefix(key)?.strip_prefix('=')?.parse().ok())
}

/// A player whose stats pass the recipe, and `others` for the stats of other recipes.
struct Host<'a> {
    op: i32,
    stat: i32,
    value: i32,
    others: i32,
    special: &'a mut Vec<SpecialOutput>,
}

impl CubeHost for Host<'_> {
    fn local_date(&mut self) -> LocalDate {
        LocalDate { day: 1, day_of_week: 1 }
    }
    fn player_stat(&mut self, _: StatRead, stat: i32) -> i32 {
        match self.op {
            5 if stat == self.stat => self.value + 1,
            3..=14 if stat == self.stat => self.value,
            _ => self.others,
        }
    }
    fn special_output(&mut self, output: SpecialOutput) -> bool {
        self.special.push(output);
        true
    }
}

/// The total of a plain stat on the item itself.
fn total(item: &Item, id: u32) -> i32 {
    item.stat(id) + super::affix::mod_total(item, id)
}

/// The bases an input accepts, spread over the whole list when there are many.
fn bases(word: &str, words: &[&str]) -> Vec<i32> {
    if word == "any" {
        return ["hax", "cap", "lea", "rin", "hp1", "key"].map(|code| TEXT.classes[code]).to_vec();
    }
    let t = &DATA.tables;
    if let Some(&item_type) = TEXT.types.get(word) {
        let tier = |class: i32| {
            let row = t.item(class).unwrap();
            (row.code() == row.norm_code(), row.code() == row.uber_code(), row.code() == row.ultra_code())
        };
        let all: Vec<i32> = (0..t.items.len() as i32).filter(|&class| t.is_a(class, item_type)).filter(|&class| {
            let (normal, exceptional, elite) = tier(class);
            (!words.contains(&"bas") || normal) && (!words.contains(&"exc") || exceptional) && (!words.contains(&"eli") || elite)
        }).collect();
        let step = all.len().div_ceil(BASES).max(1);
        return all.iter().copied().step_by(step).collect();
    }
    let code = TEXT.named.get(word).map_or(word, |named| &named.2);
    TEXT.classes.get(code).copied().into_iter().collect()
}

/// An item of `class` that has what `words` ask for.
fn build(loot: &mut Loot, word: &str, words: &[&str], class: i32, attempt: usize, other: Option<i32>) -> Option<Item> {
    let t = &DATA.tables;
    let named = TEXT.named.get(word).filter(|_| !TEXT.types.contains_key(word) && !TEXT.classes.contains_key(word));
    let wanted = named.map(|named| named.0).or(quality_of(words)).or(other);
    let base = GenContext { item_level: 60, file_index: named.map_or(-1, |named| named.1 + 1), ..context(class, wanted.unwrap_or(quality::NORMAL)) };
    let mut item = generate::create_item_instance(t, loot, &base).or_else(|| {
        // Only the death of a player makes an ear.
        let mut item = generate::create_item_instance(t, loot, &GenContext { class_id: TEXT.classes["key"], ..base })?;
        let row = t.item(class)?;
        (item.class_id, item.code, item.item_type) = (class, row.code(), row.item_type());
        Some(item)
    })?;
    item.flags |= flag::IDENTIFIED;
    // A base without such uniques or sets is made as something else.
    item.quality = wanted.unwrap_or(item.quality);
    if let Some(named) = named {
        item.file_index = named.1;
    } else if let Some(wanted @ (quality::SET | quality::UNIQUE)) = wanted {
        let code = padded_text(t.item(class)?.code());
        let rows: Vec<i32> = TEXT.named.values().filter(|named| named.0 == wanted && named.2 == code).map(|named| named.1).collect();
        item.file_index = rows.get(attempt % rows.len().max(1)).copied().unwrap_or(-1);
    }
    let eth = words.contains(&"eth");
    item.flags = if eth { item.flags | flag::ETHEREAL } else { item.flags & !flag::ETHEREAL };
    let sockets = i32::from(words.contains(&"sock"));
    item.set(stat::ITEM_NUMSOCKETS, sockets);
    item.flags = if sockets > 0 { item.flags | flag::SOCKETED } else { item.flags & !flag::SOCKETED };
    item.socketed.clear();
    // Quest items carry the difficulty they come from.
    if t.item(class)?.quest_diff_check() {
        item.set(stat::QUESTITEMDIFFICULTY, 2);
    }
    (item.mode, item.page) = (mode::CONTAINER, PAGE_CUBE);
    Some(item)
}

/// Gives the item the stat a recipe asks for, or one it refuses. False when it cannot have it. `more` goes past a
/// lower limit.
fn satisfy(item: &mut Item, (op, id, value): (i32, i32, i32), refused: bool, more: bool) -> bool {
    let shift = DATA.tables.stat_costs.get(id as usize).map_or(0, |cost| cost.val_shift);
    let value = value >> shift;
    let Some(kind) = op.checked_sub(15).filter(|kind| (0..12).contains(kind)) else { return op != 27 || item.file_index != value };
    let id = id as u32;
    let now = match kind / 4 {
        0 => total(item, id),
        1 => item.stat(id),
        _ => super::affix::mod_total(item, id),
    };
    let wanted = match (kind % 4, refused) {
        (0, false) => value + i32::from(more),
        (0, true) => value - 1,
        (1, true) | (2, false) | (3, true) => value + 1,
        _ => value,
    };
    if wanted != now {
        if kind / 4 == 1 || id == stat::ITEM_NUMSOCKETS {
            item.set(id, item.stat(id) + wanted - now);
        } else {
            let mut list = ModList { flags: 0x40, ..Default::default() };
            list.add(id, 0, wanted - now);
            item.mods.push(list);
        }
    }
    true
}

fn gate(row: &Row) -> (i32, i32, i32) {
    (number(row, "op"), number(row, "param"), number(row, "value"))
}

/// What one row did, or why it is not as its text says.
enum Outcome {
    Works,
    /// ESR has no item for this input.
    NoItem(String),
    /// Every way to fill it is taken by these earlier rows.
    Behind(BTreeSet<usize>),
    Wrong(String),
}

fn try_row(loot: &mut Loot, index: usize) -> Outcome {
    let t = &DATA.tables;
    let row = &TEXT.recipes[index];
    let mut behind = BTreeSet::new();
    let inputs: Vec<_> = (1..=7).filter_map(|k| cell(row, &format!("input {k}"))).collect();
    let choices: Vec<Vec<i32>> = inputs.iter().map(|(word, words)| bases(word, words)).collect();
    if let Some(at) = choices.iter().position(Vec::is_empty) {
        return Outcome::NoItem(inputs[at].0.to_owned());
    }
    let (op, id, value) = gate(row);
    let class = row["class"].as_str();
    let class_id = ["ama", "sor", "nec", "pal", "bar", "dru", "ass", "war"].iter().position(|name| *name == class).unwrap_or(0) as i32;
    let tries = choices.iter().map(Vec::len).max().unwrap();
    let mut wrong = None;
    // Earlier rows with their own demand on the first item.
    let mut before: Vec<usize> = Vec::new();
    // A quality for a first item that may have any.
    let other = [None, Some(quality::MAGIC), Some(quality::RARE)];
    for (other, attempt, others) in other.into_iter().flat_map(|other| (0..tries.max(8)).flat_map(move |attempt| [(other, attempt, 1), (other, attempt, 0)])) {
        loot.unique_spawn.fill(0);
        loot.items.clear();
        loot.inventory(0).items.clear();
        let mut made = Vec::new();
        for (slot, (word, words)) in inputs.iter().enumerate() {
            // Different kinds of the same type in one recipe, and all of them in turn for the first one.
            let base = choices[slot][(attempt + slot) % choices[slot].len()];
            for _ in 0..value_of(words, "qty").unwrap_or(1).max(1) {
                let Some(mut item) = build(loot, word, words, base, attempt, other.filter(|_| slot == 0)) else { continue };
                if slot == 0 {
                    let gates: Vec<_> = before.iter().map(|&row| gate(&TEXT.recipes[row])).collect();
                    for gate in gates.iter().filter(|gate| gate.1 != id) {
                        satisfy(&mut item, *gate, true, false);
                    }
                    if !satisfy(&mut item, (op, id, value), false, gates.iter().any(|gate| gate.1 == id)) {
                        continue;
                    }
                }
                item.guid = 0x4000_0000 + made.len() as u32;
                made.push(item);
            }
        }
        if made.len() as i32 != number(row, "numinputs") {
            wrong = Some(format!("{} inputs of {}", made.len(), number(row, "numinputs")));
            continue;
        }
        loot.inventory(0).items.extend(made.iter().cloned());
        let player = CubePlayer { perks: 0, guid: 1, class_id, level: PLAYER_LEVEL, difficulty: 2, expansion: true, item_format: 0x65, ladder_excluded: false };
        let mut special = Vec::new();
        let result = loot.transmute(0, &player, &mut Host { op, stat: id, value: value >> t.stat_costs.get(id as usize).map_or(0, |cost| cost.val_shift), others, special: &mut special });
        match result.recipe {
            Some(recipe) if recipe == index => {
                let left: Vec<Item> = loot.inventory(0).items.clone();
                return match check(row, &made, &left, &result.outputs, &special) {
                    Ok(()) => Outcome::Works,
                    Err(why) => Outcome::Wrong(why),
                };
            }
            Some(recipe) => {
                behind.insert(recipe);
                if !before.contains(&recipe) && before.len() < 6 {
                    before.push(recipe);
                }
            }
            None => wrong = Some("no recipe matches".to_owned()),
        }
    }
    if behind.is_empty() { Outcome::Wrong(wrong.unwrap()) } else { Outcome::Behind(behind) }
}

/// Compares what lies in the cube with the text of the recipe.
fn check(row: &Row, made: &[Item], left: &[Item], outputs: &[u32], special: &[SpecialOutput]) -> Result<(), String> {
    let t = &DATA.tables;
    let mut outputs = outputs.iter().map(|guid| left.iter().find(|item| item.guid == *guid).unwrap());
    let mut consumed = false;
    for (column, prefix) in [("output", ""), ("output b", "b "), ("output c", "c ")] {
        let Some((word, words)) = cell(row, column) else { continue };
        let portal = match word.to_lowercase().as_str() {
            "cow portal" => Some(special.contains(&SpecialOutput::Cow)),
            "pandemonium portal" => Some(special.contains(&SpecialOutput::Pandemonium)),
            "pandemonium finale portal" => Some(special.contains(&SpecialOutput::PandemoniumFinale)),
            "red portal" => Some(special.iter().any(|output| matches!(output, SpecialOutput::RedPortal { level, .. } if Some(i32::from(*level)) == value_of(&words, "lvl")))),
            _ => None,
        };
        if let Some(opened) = portal {
            consumed = true;
            opened.then_some(()).ok_or("the portal is not asked for")?;
            continue;
        }
        if word == "void" {
            continue;
        }
        consumed = true;
        let item = outputs.next().ok_or(format!("{column} {word} is not made"))?;
        let copies = ["useitem", "cloneitem"].contains(&word) || words.contains(&"mod");
        let tiers = |item: &Item| {
            let base = t.item(item.class_id).unwrap();
            [("exc", base.uber_code()), ("eli", base.ultra_code())].iter().find(|(word, _)| words.contains(word)).and_then(|(_, code)| t.class_from_code(*code))
        };
        let named = TEXT.named.get(word);
        let fits = if ["useitem", "cloneitem", "usetype"].contains(&word) {
            item.class_id == tiers(&made[0]).filter(|_| word != "cloneitem").unwrap_or(made[0].class_id)
        } else if let Some(class) = TEXT.classes.get(word) {
            item.class_id == *class
        } else if let Some(item_type) = TEXT.types.get(word) {
            t.is_a(item.class_id, *item_type)
        } else if let Some((quality, index, code, _)) = named {
            (item.quality, item.file_index, item.class_id) == (*quality, *index, TEXT.classes[code])
        } else {
            return Err(format!("{column} {word} is unknown"));
        };
        if !fits {
            return Err(format!("{column} {word} made class {} quality {} row {}", item.class_id, item.quality, item.file_index));
        }
        let quality = match quality_of(&words) {
            _ if named.is_some() => item.quality,
            // A base without a set or unique of its level comes out magic or rare. Only the cows make the cow set.
            Some(wanted @ (quality::SET | quality::UNIQUE)) if !copies && !TEXT.named.iter().any(|(name, named)| {
                named.0 == wanted && named.2 == padded_text(item.code) && named.3 <= item.item_level && !name.starts_with("Cow King's")
            }) => if wanted == quality::SET { quality::MAGIC } else { quality::RARE },
            Some(quality) if !copies => quality,
            None if words.contains(&"reg") => made[0].quality,
            None if !copies => item.quality,
            _ => made[0].quality,
        };
        if item.quality != quality {
            return Err(format!("{column} has quality {} instead of {quality}", item.quality));
        }
        let level = |column: &str| number(row, &format!("{prefix}{column}"));
        let item_level = if copies || words.contains(&"reg") {
            made[0].item_level
        } else {
            let (fixed, player, input) = (level("lvl"), level("plvl"), level("ilvl"));
            let named_level = if named.is_some() && input == 0 { item.item_level } else { 0 };
            let level = if fixed != 0 { fixed } else { (PLAYER_LEVEL * player / 100 + made[0].item_level * input / 100).min(99) };
            if named_level != 0 { named_level } else { level.clamp(1, 127) }
        };
        if item.item_level != item_level {
            return Err(format!("{column} has level {} instead of {item_level}", item.item_level));
        }
        if copies {
            let runeword = |item: &Item| item.flags & flag::RUNEWORD;
            let own = (item.file_index, item.prefixes, item.suffixes, runeword(item));
            if own != (made[0].file_index, made[0].prefixes, made[0].suffixes, runeword(&made[0])) {
                return Err(format!("{column} is not input 1"));
            }
        }
        if let Some(count) = value_of(&words, "sock") {
            let (got, most) = (item.stat(stat::ITEM_NUMSOCKETS), i32::from(generate::max_sock_count(t, item)));
            let most = match item.quality {
                4 | 9 => most.min(3),
                5..=8 => most.min(1),
                _ => most,
            };
            if got < count.min(most) {
                return Err(format!("{column} has {got} sockets instead of {count}"));
            }
        // The count is one byte: ESR's 511 is 255.
        } else if let Some(count) = value_of(&words, "qty").map(|count| count & 0xFF)
            && t.item(item.class_id).unwrap().stackable()
            && item.stat(stat::QUANTITY) != count.min(t.item(item.class_id).unwrap().max_stack())
        {
            return Err(format!("{column} is a stack of {} instead of {count}", item.stat(stat::QUANTITY)));
        }
        if words.contains(&"eth") && item.flags & flag::ETHEREAL == 0 {
            return Err(format!("{column} is not ethereal"));
        }
        // What the modifiers add to stats, and what cannot be told from the text.
        let mut added: BTreeMap<u32, (i32, i32)> = BTreeMap::new();
        for k in 1..=5 {
            let code = row[&format!("{prefix}mod {k}")].as_str();
            if code.is_empty() {
                continue;
            }
            if TEXT.groups.contains(code) {
                continue;
            }
            let stats = TEXT.properties.get(code).ok_or(format!("{column}: no property {code}"))?;
            let own = |column: &str| number(row, &format!("{prefix}mod {k} {column}"));
            let (low, high) = (own("min").min(own("max")), own("min").max(own("max")));
            let certain = matches!(own("chance"), 0 | 100..);
            for id in stats.iter().flatten() {
                let sum = added.entry(*id).or_default();
                sum.0 += if certain { low } else { low.min(0) };
                sum.1 += if certain { high } else { high.max(0) };
            }
        }
        if copies {
            for (id, (low, high)) in added {
                let change = total(item, id) - total(&made[0], id);
                let shift = t.stat_costs[id as usize].val_shift;
                if !(low << shift..=high << shift).contains(&change) {
                    return Err(format!("{column}: stat {id} changed by {change} instead of {low} to {high}"));
                }
            }
        }
    }
    if outputs.next().is_some() {
        return Err("more items are made than the text names".into());
    }
    let kept = made.iter().filter(|item| left.iter().any(|own| own.guid == item.guid)).count();
    if kept != if consumed { 0 } else { made.len() } {
        return Err(format!("{kept} of {} inputs are left", made.len()));
    }
    Ok(())
}

/// Tries every tenth row from `part` on.
/// The key stores only what its stocker gives back as it was. Kind by kind, these are ESR's own items.
#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_data_stockers_give_back_what_the_key_stores() {
    use d2_tables::store_key::Kind;
    let storable = super::esr_stock::storable(&DATA.tables, &DATA.cube_recipes);
    let of = |kind| {
        let mut codes: Vec<_> = storable.iter().filter(|(_, k)| **k == kind).map(|(&class, _)| padded_text(DATA.tables.item(class).unwrap().code())).collect();
        codes.sort();
        codes
    };
    for kind in Kind::ALL {
        println!("ESR DATA {kind:?}: {}", of(kind).join(" "));
    }
    assert_eq!([Kind::Crystals, Kind::Gems, Kind::Runes, Kind::Decals].map(|kind| of(kind).len()), [36, 56, 47, 33]);
    assert_eq!(of(Kind::DevilsFood), ["dfc"]);
    assert_eq!(of(Kind::Stones), ["eee", "ggg", "hh2", "hly", "sss", "ttt"]);
    let parts = of(Kind::Parts);
    assert!(["hrt", "spe", "map", "ddd", "ppp", "96j", "97j", "98j", "rvl"].iter().all(|code| parts.iter().any(|c| c == code)), "{parts:?}");
    let coupons = of(Kind::Coupons);
    assert!(coupons.len() > 300 && coupons.iter().any(|c| c == "01c") && !parts.iter().any(|c| c == "01c"));
    // Jewelry is only ever used up, and a potion comes back as a better one.
    assert!(["rin", "amu", "jew", "cm1", "rvs"].iter().all(|code| !storable.contains_key(&TEXT.classes[*code])));
}

fn recipes(part: usize) {
    let compiled = &DATA.cube_recipes;
    assert_eq!(compiled.len(), TEXT.recipes.len());
    let mut loot = Loot::new(Arc::clone(&DATA), 1 + part as u32);
    loot.set_native_inventory_owner(0, 0, 3).unwrap();
    let (mut works, mut behind, mut wrong) = (0, Vec::new(), Vec::new());
    for index in (part..TEXT.recipes.len()).step_by(PARTS).filter(|&index| TEXT.recipes[index]["enabled"] == "1") {
        match try_row(&mut loot, index) {
            Outcome::Works => works += 1,
            Outcome::NoItem(word) => assert_eq!(word, "zcha", "line {}", index + 2),
            Outcome::Behind(rows) => behind.push((index, rows)),
            Outcome::Wrong(why) => wrong.push(format!("line {} {}: {why}", index + 2, TEXT.recipes[index]["description"])),
        }
    }
    let hidden: Vec<String> = behind.iter().map(|(row, by)| format!("line {} is behind {:?}", row + 2, by.iter().map(|row| row + 2).collect::<Vec<_>>())).collect();
    let out = path("D2_SERVER_ESR_MODS_DIR").join("../run");
    let out = std::env::var_os("D2_ESR_RECIPES_OUT").map_or(out, Into::into);
    let _ = std::fs::write(out.join(format!("esr-recipes-{part}.txt")), format!("{works} work\n\nhidden\n{}\n\nwrong\n{}\n", hidden.join("\n"), wrong.join("\n")));
    // Rows ESR itself hides: copies, traps before them, and inputs that also take the other parts.
    assert_eq!(hidden.len(), [17, 16, 16, 17, 17, 16, 16, 17, 20, 19][part], "{hidden:#?}");
    assert!(wrong.is_empty(), "{works} work, {} hidden, {} wrong: {:#?}", hidden.len(), wrong.len(), &wrong[..wrong.len().min(20)]);
}

macro_rules! parts {
    ($($test:ident $part:literal),*) => {$(
        #[test]
        #[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
        fn $test() {
            recipes($part);
        }
    )*};
}

parts!(
    esr_data_recipes_0 0, esr_data_recipes_1 1, esr_data_recipes_2 2, esr_data_recipes_3 3, esr_data_recipes_4 4,
    esr_data_recipes_5 5, esr_data_recipes_6 6, esr_data_recipes_7 7, esr_data_recipes_8 8, esr_data_recipes_9 9
);
