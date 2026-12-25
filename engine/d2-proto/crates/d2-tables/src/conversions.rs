//! ESR's upgrades of stacked materials (material-upgrade): a click on a stack turns some of it into the next
//! tier, or back.

use std::collections::{BTreeMap, BTreeSet};

use toml::Table;

/// An item code, padded with spaces.
pub type Code = [u8; 4];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Output {
    /// The stack of this item.
    Stack(Code),
    /// Items in the player's inventory.
    Inventory(Code),
    /// Every result is rolled from [`Conversions::pools`].
    Pool(usize),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    pub consume: u32,
    pub produce: u32,
    pub output: Output,
    /// The string that names the result.
    pub text: String,
}

/// Possible results with their weights.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Pool {
    pub name: String,
    pub results: Vec<(Code, u32)>,
}

impl Pool {
    pub fn total(&self) -> u32 {
        self.results.iter().map(|&(_, weight)| weight).sum()
    }

    /// The result of `roll`, 0 up to [`Self::total`].
    pub fn pick(&self, mut roll: u32) -> Option<Code> {
        self.results.iter().find_map(|&(code, weight)| {
            let hit = roll < weight;
            roll = roll.saturating_sub(weight);
            hit.then_some(code)
        })
    }
}

/// The conversions of one direction.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Direction {
    steps: BTreeMap<Code, Step>,
    /// Every item of a chain. The last one has no step, but its clicks belong to the chain.
    listed: BTreeSet<Code>,
}

impl Direction {
    pub fn step(&self, code: Code) -> Option<&Step> {
        self.steps.get(&code)
    }

    pub fn lists(&self, code: Code) -> bool {
        self.listed.contains(&code)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Conversions {
    pub up: Direction,
    pub down: Direction,
    pub pools: Vec<Pool>,
}

const MOST: i64 = 999;
const HEAVIEST: i64 = 1_000_000;

pub fn code(text: &str) -> Option<Code> {
    let bytes = text.as_bytes();
    if !(1..=4).contains(&bytes.len()) || !bytes.iter().all(u8::is_ascii_graphic) {
        return None;
    }
    let mut code = [b' '; 4];
    code[..bytes.len()].copy_from_slice(bytes);
    Some(code)
}

fn tables<'a>(file: &'a Table, name: &str) -> impl Iterator<Item = &'a Table> {
    file.get(name).and_then(|list| list.as_array()).into_iter().flatten().filter_map(|entry| entry.as_table())
}

fn text<'a>(table: &'a Table, key: &str) -> &'a str {
    table.get(key).and_then(|value| value.as_str()).unwrap_or("")
}

/// `None` for a list with an item that has no valid code.
fn items(table: &Table) -> Option<Vec<Code>> {
    table.get("items")?.as_array()?.iter().map(|item| code(item.as_str()?)).collect()
}

/// How many items a conversion takes and makes.
fn amounts(table: &Table) -> Option<(u32, u32)> {
    let amount = |key: &str, default: i64| {
        let amount = table.get(key).map_or(Some(default), |value| value.as_integer())?;
        (1..=MOST).contains(&amount).then_some(amount as u32)
    };
    Some((amount("consume", 0)?, amount("produce", 1)?))
}

impl Conversions {
    /// The recipes of the settings file. A recipe that cannot work is left out.
    pub fn read(file: &Table) -> Option<Self> {
        let switch = file.get("material_upgrade").and_then(|section| section.get("enabled"));
        if switch.and_then(|on| on.as_bool()) == Some(false) {
            return None;
        }
        let mut out = Self::default();
        for pool in tables(file, "pool") {
            let results: Vec<_> = pool.get("results").and_then(|list| list.as_array()).into_iter().flatten()
                .filter_map(|entry| {
                    let weight = entry.get("weight")?.as_integer().filter(|weight| (1..=HEAVIEST).contains(weight))?;
                    Some((code(entry.get("item")?.as_str()?)?, weight as u32))
                })
                .collect();
            let name = text(pool, "name");
            if !results.is_empty() && !name.is_empty() && out.pools.iter().all(|other| other.name != name) {
                out.pools.push(Pool { name: name.to_owned(), results });
            }
        }
        for (list, down) in [("chain", false), ("downgrade", true)] {
            for chain in tables(file, list) {
                out.add_chain(chain, down);
            }
        }
        for recipe in tables(file, "random") {
            out.add_random(recipe);
        }
        Some(out)
    }

    pub fn direction(&self, down: bool) -> &Direction {
        if down { &self.down } else { &self.up }
    }

    fn add(&mut self, down: bool, from: Code, step: Step) {
        let direction = if down { &mut self.down } else { &mut self.up };
        direction.steps.entry(from).or_insert(step);
        direction.listed.insert(from);
    }

    fn add_chain(&mut self, chain: &Table, down: bool) {
        let (Some(items), Some((consume, produce))) = (items(chain), amounts(chain)) else { return };
        let output: fn(Code) -> Output = match text(chain, "output") {
            "" | "stash" => Output::Stack,
            "inventory" => Output::Inventory,
            _ => return,
        };
        let names: BTreeMap<Code, &str> = chain.get("strings").and_then(|list| list.as_array()).into_iter().flatten()
            .filter_map(|pair| Some((code(pair.get("item")?.as_str()?)?, pair.get("key")?.as_str()?)))
            .collect();
        for pair in items.windows(2).filter(|pair| pair[0] != pair[1]) {
            let text = names.get(&pair[0]).copied().unwrap_or_default().to_owned();
            self.add(down, pair[0], Step { consume, produce, output: output(pair[1]), text });
            let direction = if down { &mut self.down } else { &mut self.up };
            direction.listed.insert(pair[1]);
        }
    }

    fn add_random(&mut self, recipe: &Table) {
        let (Some(items), Some((consume, produce))) = (items(recipe), amounts(recipe)) else { return };
        let Some(pool) = self.pools.iter().position(|pool| pool.name == text(recipe, "pool")) else { return };
        let down = match text(recipe, "click") {
            "shift" => false,
            "alt" => true,
            _ => return,
        };
        for from in items {
            self.add(down, from, Step { consume, produce, output: Output::Pool(pool), text: text(recipe, "key").to_owned() });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = r#"
        [material_upgrade]
        enabled = true
        [[chain]]
        consume = 3
        items = ["a", "b", "c"]
        strings = [{ item = "a", key = "NameOfB" }]
        [[downgrade]]
        consume = 1
        produce = 3
        output = "inventory"
        items = ["b", "a"]
        [[chain]]
        consume = 0
        items = ["x", "y"]
        [[pool]]
        name = "tier"
        results = [{ item = "p", weight = 3 }, { item = "q", weight = 1 }, { item = "none", weight = 0 }]
        [[random]]
        click = "alt"
        consume = 2
        pool = "tier"
        key = "Tier"
        items = ["c", "b"]
        [[random]]
        click = "alt"
        consume = 2
        pool = "missing"
        items = ["d"]
    "#;

    #[test]
    fn recipes_are_read_in_order() {
        let read = Conversions::read(&FILE.parse().unwrap()).unwrap();
        let at = |text: &str| code(text).unwrap();
        assert_eq!(
            read.up.step(at("a")),
            Some(&Step { consume: 3, produce: 1, output: Output::Stack(at("b")), text: "NameOfB".into() }),
        );
        assert!(read.up.step(at("c")).is_none() && read.up.lists(at("c")), "the last tier");
        assert!(!read.up.lists(at("x")), "a recipe that takes nothing");
        assert_eq!(read.down.step(at("b")).unwrap().output, Output::Inventory(at("a")), "the first recipe wins");
        assert_eq!(read.down.step(at("c")).unwrap().output, Output::Pool(0));
        assert!(!read.down.lists(at("d")));
        let pool = &read.pools[0];
        assert_eq!((pool.total(), pool.pick(2), pool.pick(3), pool.pick(4)), (4, Some(at("p")), Some(at("q")), None));
        assert_eq!(Conversions::read(&"[material_upgrade]\nenabled = false".parse().unwrap()), None);
    }
}
