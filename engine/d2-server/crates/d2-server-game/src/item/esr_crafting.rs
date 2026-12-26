//! ESR's crafting perks (blacksmith, and the Jeweler perks beside them) on the server: what they do to items made
//! for a character and to worn items. The rules are `d2_tables::craft_perks`.

use std::collections::BTreeMap;

use d2_tables::craft_perks::{self, CraftPerks, Perk, Share, Value3, Worn};
use d2_tables::socket_perks::{self, Holder, Socketed};

use super::affix::{self, ModList};
use super::drop::quality;
use super::generate::{self, Item, ItemUnits, flag, mode, stat};
use super::runeword::STATE_RUNEWORD;
use super::statlist::{Graph, unit_type};
use super::stats::item_unit;
use super::tables::{Choice, ItemTables, Property};
use crate::stat_key::StatKey;

/// How an item comes to be.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Origin {
    /// Made for a character: a reward. An imbued item names nobody.
    #[default]
    Request,
    /// Its recipe's own modifiers follow.
    Cube,
    Drop,
    Gamble,
    Vendor,
}

/// Whom an item is made for. `perks` as [`super::equip::perks`] gives them, none without a player.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Maker {
    pub(crate) perks: u64,
    pub(crate) origin: Origin,
}

impl Maker {
    pub(crate) fn new(perks: u64, origin: Origin) -> Self {
        Self { perks, origin }
    }
}

pub(crate) fn is_a(tables: &ItemTables, class: i32, code: &str) -> bool {
    let mut padded = *b"    ";
    let Some(text) = padded.get_mut(..code.len()) else { return false };
    text.copy_from_slice(code.as_bytes());
    tables.type_from_code(&padded).is_some_and(|ty| tables.is_a(class, ty))
}

pub(crate) fn rules(tables: &ItemTables) -> Option<&'static CraftPerks> {
    tables.data_profile().settings().craft_perks.as_ref()
}

/// The chance in percent that a new weapon is ethereal.
pub(super) fn ethereal_chance(tables: &ItemTables, class: i32, maker: Maker) -> u32 {
    const USUAL: u32 = 5;
    if maker.perks == 0 || maker.origin != Origin::Drop {
        return USUAL;
    }
    match rules(tables).map_or(0, |rules| rules.applies(Perk::SpectralArsenal, craft_perks::of(maker.perks), &|code| is_a(tables, class, code))) {
        0 => USUAL,
        percent => percent as u32,
    }
}

/// The range of a drop's unique roll.
pub(super) fn unique_range(tables: &ItemTables, class: i32, perks: u64, range: i32) -> i32 {
    match rules(tables) {
        Some(rules) if perks != 0 => rules.unique_range(craft_perks::of(perks), range, &|code| is_a(tables, class, code)),
        _ => range,
    }
}

/// The perks' share in an item that was just made.
pub(super) fn finish(tables: &ItemTables, item: &mut Item, units: &mut dyn ItemUnits) {
    let Maker { perks, origin } = units.maker();
    make_better(tables, item, units, perks, origin);
    if origin == Origin::Drop {
        super::esr_finds::finish_drop(tables, item, perks);
    }
}

fn make_better(tables: &ItemTables, item: &mut Item, units: &mut dyn ItemUnits, perks: u64, origin: Origin) {
    let Some(rules) = rules(tables).filter(|_| perks != 0) else { return };
    additional_modifier(tables, rules, item, Perk::AdditionalModifier, perks);
    let gamble = origin == Origin::Gamble;
    if origin != Origin::Vendor && (!gamble || rules.hidden_gambling) {
        additional_modifier(tables, rules, item, Perk::HiddenPotential, perks);
    }
    if !matches!(origin, Origin::Vendor | Origin::Cube) && (!gamble || rules.brilliant_gambling) {
        brilliant_quality(tables, item, perks);
    }
    if origin == Origin::Drop {
        blessed_gear(tables, rules, item, perks, units);
    }
}

fn chance(tables: &ItemTables, rules: &CraftPerks, item: &mut Item, perk: Perk, perks: u64) -> bool {
    let class = item.class_id;
    let percent = rules.applies(perk, craft_perks::of(perks), &|code| is_a(tables, class, code));
    percent > 0 && item.item_seed.draw_below(100) < percent as u32
}

/// One more affix by the game's own roll. Beyond the item's places for affixes only its stats stay.
fn additional_modifier(tables: &ItemTables, rules: &CraftPerks, item: &mut Item, perk: Perk, perks: u64) {
    let places = match item.quality {
        quality::MAGIC => 1,
        quality::RARE | quality::CRAFTED => 3,
        _ => return,
    };
    if !chance(tables, rules, item, perk, perks) {
        return;
    }
    let free = |list: &[u16; 3]| list[..places].iter().position(|&id| id == 0);
    let (prefix, suffix) = (free(&item.prefixes), free(&item.suffixes));
    let prefix_first = if prefix.is_some() == suffix.is_some() { item.item_seed.draw_below(2) == 0 } else { prefix.is_some() };
    for is_prefix in [prefix_first, !prefix_first] {
        let id = affix::roll_magic_affix(tables, item, true, true, true, is_prefix, 0, 0);
        if id == 0 {
            continue;
        }
        if let Some(at) = if is_prefix { prefix } else { suffix } {
            (if is_prefix { &mut item.prefixes } else { &mut item.suffixes })[at] = id;
        }
        return;
    }
}

/// One modifier of a new jewel doubled, as its tooltip counts modifiers.
pub(super) fn brilliant_quality(tables: &ItemTables, item: &mut Item, perks: u64) {
    /// The list of an item's own modifiers.
    const MODIFIERS: u32 = 0x40;
    /// A skill with a chance or with charges.
    const PACKED: [u8; 2] = [2, 3];
    let Some(rules) = rules(tables).filter(|rules| rules.doubles(item.quality as u8)) else { return };
    if !chance(tables, rules, item, Perk::BrilliantQuality, perks) {
        return;
    }
    let Some(list) = item.mods.iter().position(|list| list.state == 0 && list.flags & MODIFIERS != 0) else { return };
    let costs = &tables.stat_costs;
    let stats: Vec<_> = item.mods[list].stats.iter()
        .filter(|(key, value)| *value != 0 && costs.get(key.stat() as usize).is_some_and(|cost| !PACKED.contains(&cost.encode)))
        .map(|&(key, value)| (key.stat() as u16, key.layer(), value))
        .filter(|one| !rules.never_doubled(one.0)).collect();
    let lines = craft_perks::modifier_lines(&stats, &|id| match costs[usize::from(id)].group {
        0 => Vec::new(),
        group => (0..costs.len()).filter(|&at| costs[at].group == group).map(|at| at as u16).collect(),
    });
    let line = match lines.len() {
        0 => return,
        1 => 0,
        count => item.item_seed.draw_below(count as i32) as usize,
    };
    for &at in &lines[line] {
        let (id, layer, value) = stats[at];
        item.mods[list].add(id.into(), layer, value.saturating_mul(2).wrapping_sub(value));
    }
}

/// A dropped item becomes the next better version of its base.
fn blessed_gear(tables: &ItemTables, rules: &CraftPerks, item: &mut Item, perks: u64, units: &mut dyn ItemUnits) {
    let Some(row) = tables.item(item.class_id) else { return };
    let (code, blank) = (row.code(), u32::from_le_bytes(*b"    "));
    let better = match code {
        _ if code == row.norm_code() => row.uber_code(),
        _ if code == row.uber_code() => row.ultra_code(),
        _ => return,
    };
    if matches!(better, 0) || better == blank || better == code || !chance(tables, rules, item, Perk::BlessedGear, perks) {
        return;
    }
    let Some(class) = tables.class_from_code(better) else { return };
    let Some(row) = tables.item(class) else { return };
    item.class_id = class;
    item.code = row.code();
    item.item_type = row.item_type();
    generate::reinit_item_base_stats(tables, item, units);
    if item.flags & flag::ETHEREAL != 0 {
        generate::apply_ethereal_bonus(tables, item);
        generate::halve_durability(tables, item);
    }
}

/// What the blacksmith's perks add to each worn item, by its id.
fn shares(tables: &ItemTables, items: &[Item], perks: u64) -> Vec<(u32, Share)> {
    let learned = craft_perks::of(perks);
    let Some(rules) = rules(tables).filter(|_| learned != 0) else { return Vec::new() };
    let equipped: Vec<&Item> = items.iter().filter(|item| item.mode == mode::EQUIPMENT && (1..=12).contains(&item.body_loc)).collect();
    let checks: Vec<_> = equipped.iter().map(|item| types(tables, item.class_id)).collect();
    let worn: Vec<Worn<'_>> = equipped.iter().zip(&checks).map(|(item, is)| Worn {
        body: item.body_loc,
        ethereal: item.flags & flag::ETHEREAL != 0,
        durability: item.stat(stat::DURABILITY).wrapping_add(affix::mod_total(item, stat::DURABILITY)),
        max_durability: affix::max_durability(tables, item),
        is,
    }).collect();
    equipped.iter().map(|item| item.guid).zip(rules.shares(learned, &worn)).collect()
}

fn types(tables: &ItemTables, class: i32) -> impl Fn(&str) -> bool {
    move |code| is_a(tables, class, code)
}

/// Everything the active child lists of an item hold.
fn child_values(g: &Graph, item: &Item) -> Vec<Value3> {
    let mut sums = BTreeMap::<StatKey, i32>::new();
    let mut next = g.root(item_unit(item)).and_then(|root| g.lists[root].active_head);
    while let Some(at) = next {
        let list = &g.lists[at];
        for (&key, &value) in if list.ex() { &list.full } else { &list.base } {
            let sum = sums.entry(key).or_default();
            *sum = sum.wrapping_add(value);
        }
        next = list.prev;
    }
    sums.into_iter().map(|(key, value)| (key.stat() as u16, key.layer(), value)).collect()
}

/// The perks' share of an item as its owner's client gets it with the item.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Shown {
    /// Part of the item's modifier lines.
    pub(super) lines: Vec<Value3>,
    /// Changes the item's numbers without a line of its own.
    pub(super) raised: Vec<Value3>,
}

impl Shown {
    pub(super) fn of_lines(list: &ModList) -> Self {
        Self { lines: list.stats.iter().map(|(key, value)| (key.stat() as u16, key.layer(), *value)).collect(), raised: Vec::new() }
    }

    /// The modifier lists to send for an item with the list `own`: the one with the lines, and the raise in
    /// unshifted values, with what shifted lines cannot hold.
    pub(super) fn lists(&self, tables: &ItemTables, own: Option<&ModList>) -> (ModList, ModList) {
        let mut lines = own.cloned().unwrap_or(ModList { flags: 0x40, ..Default::default() });
        let mut raised = ModList { flags: 0x40, ..Default::default() };
        self.lines.iter().for_each(|&(stat, layer, value)| lines.add(stat.into(), layer, value));
        self.raised.iter().for_each(|&(stat, layer, value)| raised.add(stat.into(), layer, value));
        for &(stat, layer, _) in &self.lines {
            let shift = tables.stat_save.get(usize::from(stat)).map_or(0, |save| save.val_shift & 31);
            let value = lines.get(stat.into(), layer);
            raised.add(stat.into(), layer, value - (value >> shift << shift));
        }
        (lines, raised)
    }
}

/// Note what the perks add to each item, and send an item again when it changed.
pub(super) fn show(inventory: &mut super::pickup::Inventory, mut shown: Vec<(u32, Shown)>) {
    let none = shown.is_empty();
    let mut take = |guid: u32| shown.iter().position(|(id, _)| *id == guid).map(|at| shown.swap_remove(at).1).unwrap_or_default();
    let mut changed = Vec::new();
    for item in &mut inventory.items {
        // Most items of a full character: nothing shown, before or now.
        if none && item.socketed.is_empty() && item.shown.lines.is_empty() && item.shown.raised.is_empty() {
            continue;
        }
        let mut differs = false;
        let mut set = |guid: u32, shown: &mut Shown| {
            let new = take(guid);
            differs |= *shown != new;
            *shown = new;
        };
        set(item.guid, &mut item.shown);
        item.socketed.iter_mut().for_each(|one| set(one.guid, &mut one.shown));
        if differs {
            changed.push(item.guid);
        }
    }
    for guid in changed {
        // A pending update carries it already.
        if inventory.updates.iter().all(|(id, _)| *id != guid) {
            inventory.upsert(guid, super::pickup::Update::UnitEx(super::serialize::action::UPDATE_STATS));
        }
    }
}

/// What the perks and gem effects of a wearer add to the items in the graph: one more list for each. `worn` are all
/// it wears and the charms at work, with whether their stats are about to reach the character.
pub(super) fn raise_worn(g: &mut Graph, tables: &ItemTables, worn: &[(&Item, bool)], items: &[Item], perks: u64, character: &dyn Fn(u16) -> i32) {
    let settings = tables.data_profile().settings();
    if settings.craft_perks.is_none() && settings.socket_perks.is_none() {
        return;
    }
    let rows = tables.stat_costs.len();
    let attached: Vec<&Item> = worn.iter().map(|one| one.0).collect();
    let mut values: Vec<Vec<Value3>> = attached.iter().map(|item| child_values(g, item)).collect();
    let mut bonuses: Vec<Vec<Value3>> = vec![Vec::new(); attached.len()];
    let sum = |values: &[Value3], id: u16| values.iter().filter(|one| one.0 == id && one.1 == 0).map(|one| one.2).fold(0, i32::wrapping_add);
    let total = |id: u16| values.iter().zip(worn).filter(|(_, one)| one.1).map(|(values, _)| sum(values, id)).fold(character(id), i32::wrapping_add);
    let learned = socket_perks::of(perks);
    if let Some(rules) = settings.socket_perks.as_ref().filter(|rules| rules.affects(learned, total)) {
        let checks: Vec<_> = attached.iter().map(|item| {
            let sockets = item.socketed.iter().map(|one| (one.code.to_le_bytes(), types(tables, one.class_id))).collect::<Vec<_>>();
            (types(tables, item.class_id), sockets)
        }).collect();
        let holders: Vec<Holder<'_>> = worn.iter().zip(&checks).zip(&values).map(|(((item, counts), (is, sockets)), values)| Holder {
            body: if item.mode == mode::EQUIPMENT { item.body_loc } else { 0 },
            counts: *counts,
            is,
            modifiers: values.clone(),
            runeword: item.mods.iter().filter(|list| list.state == STATE_RUNEWORD).flat_map(|list| &list.stats)
                .map(|(key, value)| (key.stat() as u16, key.layer(), *value)).collect(),
            sockets: item.socketed.iter().zip(sockets).map(|(one, (code, is))| Socketed {
                code: std::str::from_utf8(code).unwrap_or_default(), is, modifiers: child_values(g, one),
            }).collect(),
        }).collect();
        bonuses = rules.bonuses(learned, &holders, &total);
    }
    let mut shown: Vec<Shown> = bonuses.iter().map(|lines| Shown { lines: lines.clone(), raised: Vec::new() }).collect();
    let shares = shares(tables, items, perks);
    if let Some(rules) = rules(tables).filter(|_| !shares.is_empty()) {
        for (((item, values), bonus), shown) in attached.iter().zip(&mut values).zip(&mut bonuses).zip(&mut shown) {
            let Some((_, share)) = shares.iter().find(|(guid, _)| *guid == item.guid) else { continue };
            // Its perks raise what the socket perks gave, too.
            values.extend(bonus.iter().copied());
            let merged = values.iter().fold(BTreeMap::<(u16, u32), i32>::new(), |mut all, &(id, layer, value)| {
                *all.entry((id, layer)).or_default() += value;
                all
            });
            let merged: Vec<Value3> = merged.into_iter().map(|((id, layer), value)| (id, layer, value)).collect();
            let root = g.root(item_unit(item));
            let base = |id: u16| root.and_then(|root| g.lists[root].base.get(&StatKey::from(u32::from(id)))).copied().unwrap_or(0);
            shown.raised = rules.bonus(share, &base, &merged);
            bonus.extend(&shown.raised);
        }
    }
    g.shown.extend(attached.iter().map(|item| item.guid).zip(shown).filter(|(_, shown)| *shown != Shown::default()));
    let costs = &tables.stat_costs;
    for (item, bonus) in attached.iter().zip(bonuses).filter(|(_, bonus)| !bonus.is_empty()) {
        let list = g.alloc(0x40, unit_type::ITEM, item.guid);
        g.attach(costs, item_unit(item), list, true);
        for (id, layer, value) in bonus.into_iter().filter(|one| usize::from(one.0) < rows) {
            g.add_stat(costs, list, id.into(), value, layer);
        }
    }
}

/// The modifier Primordial Jewels gives a jewel in a socket: one of the perfect gem that its look shows, always the
/// same one.
pub(super) fn primordial_modifier(tables: &ItemTables, jewel: &Item, perks: u64) -> Option<ModList> {
    /// Functions whose bounds are two values, not a roll.
    const RANGES: std::ops::RangeInclusive<u8> = 15..=17;
    let rules = tables.data_profile().settings().socket_perks.as_ref()?;
    if !rules.primordial(socket_perks::of(perks), &types(tables, jewel.class_id)) {
        return None;
    }
    let mut code = *b"    ";
    let name = rules.primordial_gems.get(usize::from(jewel.variant))?;
    code.get_mut(..name.len())?.copy_from_slice(name.as_bytes());
    let gem = tables.class_from_code(u32::from_le_bytes(code))?;
    let row = tables.gems.get(*tables.gem_offsets.get(&gem)?)?;
    let mut choices: Vec<Choice> = Vec::new();
    for at in 0..9 {
        let one = Property::at(row, 0x30 + 16 * at);
        match tables.property_group(one.code) {
            Some(group) => choices.extend(&group.choices),
            None => choices.push(Choice { code: one.code, param: (one.param, one.param), value: (one.min, one.max), weight: 0 }),
        }
    }
    let row = |one: &Choice| usize::try_from(one.code).ok().and_then(|code| tables.affix.properties.get(code));
    choices.retain(|one| row(one).is_some_and(|row| {
        (0..7).take_while(|&at| row.func(at) != 0).count() > 0
            && (0..7).take_while(|&at| row.func(at) != 0).all(|at| !rules.primordial_excludes.contains(&row.stat(at)))
    }));
    let seed = jewel.init_seed;
    let pick = choices.get(mix(seed ^ 0x9E37_79B9) as usize % choices.len().max(1))?;
    let param = between(pick.param, mix(seed ^ 0x85EB_CA6B));
    let (mut min, mut max) = pick.value;
    if !(0..7).any(|at| row(pick).is_some_and(|row| RANGES.contains(&row.func(at)))) {
        min = between(pick.value, mix(seed ^ 0xC2B2_AE35));
        max = min;
    }
    let mut scratch = Item { mods: Vec::new(), ..jewel.clone() };
    affix::apply_property(tables, &mut scratch, 0, Property { code: pick.code, param, min, max }, 0, 0x40);
    scratch.mods.into_iter().next()
}

fn mix(mut x: u32) -> u32 {
    x = (x ^ x >> 16).wrapping_mul(0x7FEB_352D);
    x = (x ^ x >> 15).wrapping_mul(0x846C_A68B);
    x ^ x >> 16
}

/// A value between both, either way round, fixed by the seed.
fn between((a, b): (i32, i32), seed: u32) -> i32 {
    let (low, high) = (a.min(b), a.max(b));
    low.wrapping_add((i64::from(seed) % (i64::from(high) - i64::from(low) + 1)) as i32)
}

/// The melee range a weapon gains by its wearer's perks.
pub(crate) fn reach(tables: &ItemTables, class: i32, perks: u64) -> i32 {
    rules(tables).map_or(0, |rules| rules.reach(craft_perks::of(perks), &|code| is_a(tables, class, code)))
}

/// An item's requirement percent for a wearer with perks.
pub(super) fn requirement_percent(tables: &ItemTables, class: i32, perks: u64, percent: i32) -> i32 {
    match rules(tables) {
        Some(rules) if craft_perks::of(perks) != 0 => rules.requirement_percent(craft_perks::of(perks), percent, &|code| is_a(tables, class, code)),
        _ => percent,
    }
}

/// Whether the perks depend on the durability of worn items.
pub(crate) fn durability_counts(perks: u64) -> bool {
    Perk::DurabilityDefense.of(craft_perks::of(perks))
}

/// Whether worn items of someone with these perks lose no durability.
pub(crate) fn unbreakable(perks: u64) -> bool {
    Perk::UnbreakableGear.of(craft_perks::of(perks))
}
