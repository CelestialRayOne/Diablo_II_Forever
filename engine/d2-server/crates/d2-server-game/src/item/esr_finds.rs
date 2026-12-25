//! ESR's Archaeologist perks (archaeology) on dropped items, coupon recipes and magic runewords. The rules are
//! `d2_tables::dig_perks`.

use d2_tables::dig_perks::{self, DigPerks, Perk};

use super::drop::quality;
use super::esr_crafting::is_a;
use super::generate::{self, Item, flag};
use super::tables::{ItemTables, item_type};
use crate::seed::Seed;

pub(crate) fn rules(tables: &ItemTables) -> Option<&'static DigPerks> {
    tables.data_profile().settings().dig_perks.as_ref()
}

/// The rules when these perks have `perk`.
fn with(tables: &ItemTables, perks: u64, perk: Perk) -> Option<&'static DigPerks> {
    if !perk.of(dig_perks::of(perks)) {
        return None;
    }
    rules(tables)
}

fn class_of(tables: &ItemTables, code: &str) -> Option<i32> {
    let mut padded = *b"    ";
    padded.get_mut(..code.len())?.copy_from_slice(code.as_bytes());
    tables.class_from_code(u32::from_le_bytes(padded))
}

fn one_of(tables: &ItemTables, class: i32, codes: &[String]) -> bool {
    let Some(own) = tables.item(class).map(|row| row.code_bytes()) else { return false };
    codes.iter().any(|code| code.as_bytes() == own.trim_ascii_end())
}

fn is_any(tables: &ItemTables, class: i32, types: &[String]) -> bool {
    types.iter().any(|code| is_a(tables, class, code))
}

fn hit(seed: &mut Seed, percent: i32) -> bool {
    percent > 0 && (percent >= 100 || seed.draw_below(100) < percent as u32)
}

/// A second try after the unique roll failed with this final `range`, for the perk's share of the first one's chance.
pub(super) fn second_unique_roll(tables: &ItemTables, class: i32, perks: u64, range: i32, seed: &mut Seed) -> bool {
    /// The part of a range that wins.
    const WINS: i32 = 128;
    let Some(rules) = with(tables, perks, Perk::MythicalUniques) else { return false };
    let more = WINS.saturating_mul(rules.mythical_percent) / 100;
    if range <= WINS || more <= 0 || !one_of(tables, class, &rules.mythical_codes) {
        return false;
    }
    let rest = range - WINS;
    more >= rest || seed.draw_below(rest) < more as u32
}

/// Whether an item that just missed superior quality has it anyway.
pub(super) fn superior(tables: &ItemTables, perks: u64, seed: &mut Seed) -> bool {
    with(tables, perks, Perk::SuperiorDrops).is_some_and(|rules| hit(seed, rules.superior_chance))
}

/// The gold of a dropped pile after the usual gold find, for a killer with the total `found` of the gold stat.
pub(super) fn gold(tables: &ItemTables, perks: u64, found: i32, gold: i32) -> i32 {
    let percent = rules(tables).map_or(0, |rules| rules.gold_percent(dig_perks::of(perks), found));
    if gold <= 0 || percent == 0 {
        return gold;
    }
    (i64::from(gold) * (100 + percent) / 100).min(i64::from(i32::MAX)) as i32
}

/// What a drop becomes before it is made, and whether it gets a socket for certain.
pub(super) fn upgrade(tables: &ItemTables, class: i32, perks: u64, seed: &mut Seed) -> (i32, bool) {
    let mut class = class;
    if let Some(rules) = with(tables, perks, Perk::CouponUpgrade) {
        for (step, &chance) in rules.coupon_chances.iter().enumerate() {
            if !is_a(tables, class, &rules.coupon_tiers[step]) || !hit(seed, chance) {
                continue;
            }
            let better: Vec<i32> = (0..tables.items.len() as i32).filter(|&class| is_a(tables, class, &rules.coupon_tiers[step + 1])).collect();
            if !better.is_empty() {
                class = better[seed.draw_below(better.len() as i32) as usize];
            }
        }
    }
    if let Some(rules) = with(tables, perks, Perk::CrystalUpgrade)
        && let Some(better) = tables.item(class).and_then(|row| rules.better_crystal(String::from_utf8_lossy(&row.code_bytes()).trim_end()))
        && let Some(better) = class_of(tables, &better)
        && hit(seed, rules.crystal_chance)
    {
        class = better;
    }
    if let Some(rules) = with(tables, perks, Perk::Sockets)
        && let Some((_, twin)) = rules.socketed_twins.iter().find(|(base, _)| class_of(tables, base) == Some(class))
        && let Some(twin) = class_of(tables, twin)
        && hit(seed, rules.socket_chance)
    {
        return (twin, true);
    }
    (class, false)
}

/// The perks' share in a dropped item that was just made.
pub(super) fn finish_drop(tables: &ItemTables, item: &mut Item, perks: u64) {
    if with(tables, perks, Perk::IdentifiedDrops).is_some() {
        item.flags |= flag::IDENTIFIED;
    }
    if let Some(rules) = with(tables, perks, Perk::Sockets)
        && can_take_socket(tables, item)
        && is_any(tables, item.class_id, &rules.socket_types)
        && hit(&mut item.item_seed, rules.socket_chance)
    {
        generate::set_socket_count(tables, item, 1);
    }
}

pub(super) fn can_take_socket(tables: &ItemTables, item: &Item) -> bool {
    item.flags & flag::SOCKETED == 0 && generate::max_sock_count(tables, item) > 0
}

/// Whose price a dropped item leaves as gold instead of itself.
pub(super) fn sold_to(tables: &ItemTables, item: &Item, perks: u64) -> Option<i32> {
    let rules = with(tables, perks, Perk::SellValue)?;
    (item.quality == quality::MAGIC && is_any(tables, item.class_id, &rules.sell_types)).then_some(rules.sell_vendor)
}

/// Whether items made from these `inputs` may turn out ethereal.
pub(super) fn coupon_recipe(tables: &ItemTables, perks: u64, inputs: impl Iterator<Item = i32>) -> bool {
    let mut inputs = inputs;
    with(tables, perks, Perk::CouponEthereal).is_some_and(|rules| inputs.any(|class| is_any(tables, class, &rules.coupon_types)))
}

/// An item made by a coupon recipe may be ethereal.
pub(super) fn coupon_ethereal(tables: &ItemTables, item: &mut Item) {
    let Some(rules) = rules(tables) else { return };
    let class = item.class_id;
    let gear = tables.is_a(class, item_type::WEAPON) || tables.is_a(class, item_type::ANY_ARMOR);
    if !gear
        || item.quality >= 10
        || matches!(item.quality, quality::LOW | quality::SET)
        || item.version < 100
        || item.flags & flag::ETHEREAL != 0
        || !generate::has_durability(tables, item)
        || is_any(tables, class, &rules.never_ethereal_types)
        || !hit(&mut item.item_seed, rules.coupon_ethereal_chance)
    {
        return;
    }
    generate::apply_ethereal_bonus(tables, item);
    generate::halve_durability(tables, item);
}

/// Whether the character who fills the sockets of a magic item can make a runeword in it.
pub(super) fn magic_runeword(tables: &ItemTables, item: &Item, perks: u64) -> bool {
    with(tables, perks, Perk::MagicRunewords).is_some_and(|rules| {
        item.quality == quality::MAGIC
            && (item.prefixes[0] == 0 || item.suffixes[0] == 0)
            && !item.socketed.iter().any(|filler| is_any(tables, filler.class_id, &rules.runeword_excluded_types))
    })
}

/// The skill scroll of an item class.
pub(crate) fn scroll(tables: &ItemTables, class: i32) -> Option<usize> {
    rules(tables)?.scrolls.iter().position(|scroll| class_of(tables, &scroll.code) == Some(class))
}
