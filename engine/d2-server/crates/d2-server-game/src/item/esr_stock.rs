//! Which items ESR's stockers take, read from the cube recipes: "stocker + item = the stocker with one more".

use std::collections::{HashMap, HashSet};

use d2_tables::store_key::Kind;

use super::cube::{CubeMod, Recipe, input_flag, kind};
use super::esr_crafting::is_a;
use super::tables::ItemTables;

/// The item types of the stockers and what they hold.
const STOCKERS: [(&str, Kind); 6] =
    [("can9", Kind::Crystals), ("can1", Kind::Gems), ("can2", Kind::Runes), ("can4", Kind::Decals), ("can8", Kind::Parts), ("can7", Kind::DevilsFood)];
const COUPONS: [&str; 3] = ["cpn1", "cpn2", "cpn3"];
/// Crafting stones: the stocker counts them all as one kind.
const STONES: &str = "dstn";

pub(crate) fn stocker(kind: Kind) -> &'static str {
    match kind {
        Kind::Coupons | Kind::Stones => stocker(Kind::Parts),
        Kind::Reroll => stocker(Kind::DevilsFood),
        _ => STOCKERS.iter().find(|(_, held)| *held == kind).expect("a stocker for each kind").0,
    }
}

/// The only modifier of an output, when it has a fixed value.
fn counter(mods: &[CubeMod; 5]) -> Option<(i32, i32)> {
    let mut set = mods.iter().filter(|m| m.code >= 0);
    let first = set.next().filter(|m| m.min == m.max)?;
    set.next().is_none().then_some((first.code, i32::from(first.min)))
}

/// The kind of every item class that a stocker takes.
pub(crate) fn storable(tables: &ItemTables, recipes: &[Recipe]) -> HashMap<i32, Kind> {
    let types: Vec<_> = STOCKERS.iter().map(|&(code, kind)| {
        let mut padded = *b"    ";
        padded[..code.len()].copy_from_slice(code.as_bytes());
        (tables.type_from_code(&padded), code, kind)
    }).collect();
    let recipes = || recipes.iter().filter(|r| r.enabled != 0 && r.outputs[0].kind == kind::USE_ITEM && r.outputs[0].flags == 0);

    // What comes out, as (counter, amount, class).
    let mut out = HashSet::new();
    for r in recipes() {
        let from_stocker = r.inputs[0].flags & input_flag::ITEM != 0 && STOCKERS.iter().any(|(code, _)| is_a(tables, r.inputs[0].class.into(), code));
        if let Some((code, amount)) = counter(&r.outputs[0].mods).filter(|&(_, amount)| from_stocker && amount < 0) {
            out.extend(r.outputs[1..].iter().filter(|o| o.kind == kind::ITEM).map(|o| (code, -amount, i32::from(o.class))));
        }
    }

    let mut storable = HashMap::new();
    for r in recipes().filter(|r| r.num_inputs == 2 && r.outputs[1].kind == 0 && r.outputs[2].kind == 0) {
        let [stocker, item] = [r.inputs[0], r.inputs[1]];
        let Some(&(_, _, held)) = types.iter().find(|(id, ..)| stocker.flags == input_flag::TYPE && *id == Some(stocker.class.into())) else { continue };
        let Some((code, amount)) = counter(&r.outputs[0].mods).filter(|&(_, amount)| amount > 0) else { continue };
        // A recipe that asks for a quality takes equipment.
        if item.quality != 0 || item.quantity > 1 {
            continue;
        }
        let classes = match item.flags {
            input_flag::ITEM => i32::from(item.class)..i32::from(item.class) + 1,
            input_flag::TYPE => 0..tables.items.len() as i32,
            _ => continue,
        };
        for class in classes.filter(|&class| item.flags == input_flag::ITEM || tables.is_a(class, item.class.into())) {
            let kind = if out.contains(&(code, amount, class)) {
                held
            } else if COUPONS.iter().any(|ty| is_a(tables, class, ty)) {
                Kind::Coupons
            } else if is_a(tables, class, STONES) {
                Kind::Stones
            } else {
                continue;
            };
            storable.entry(class).or_insert(kind);
        }
    }
    storable
}
