//! ESR's Jeweler perks and gem effects (jeweler), with the rune perk that works like them (archaeology): what they
//! add to the worn items of a character.

use std::collections::BTreeMap;

use toml::{Table, Value};

use crate::craft_perks::Value3;

/// Its value packs two numbers, so it never grows.
const CHARGES: u16 = 204;

/// The perks, each a bit of what [`SocketPerks::learned`] gives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Perk {
    AmuletModifiers,
    RingModifiers,
    SocketedGems,
    PrismaticResonance,
    MirroredRing,
    KindredGems,
    PrimordialJewels,
    SteadyPliers,
    SocketedRunes,
}

const SECTIONS: [(&str, &str); 9] = [
    ("amulet_modifiers", "bonus_percent"),
    ("ring_modifiers", "bonus_percent"),
    ("socketed_gems", "bonus_percent"),
    ("prismatic_resonance", "percent_per_color"),
    ("mirrored_ring", "bonus_percent"),
    ("kindred_gems", "percent_per_gem"),
    ("primordial_jewels", ""),
    ("steady_pliers", "bonus_percent"),
    ("socketed_runes", "bonus_percent"),
];

impl Perk {
    pub fn of(self, learned: u16) -> bool {
        learned & (1 << self as u8) != 0
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Entry {
    stat: u16,
    value: i32,
    types: Vec<String>,
    stats: Vec<u16>,
}

/// The socket perks in the perks of a character ([`crate::settings::Settings::perks`]).
pub fn of(perks: u64) -> u16 {
    (perks >> 32) as u16
}

/// A stat that raises socketed items by its own value in percent.
#[derive(Clone, Debug, PartialEq)]
struct Effect {
    stat: u16,
    types: Vec<String>,
    /// It counts in the item that has it only.
    own_sockets: bool,
}

/// An item socketed in a worn one.
pub struct Socketed<'a> {
    pub code: &'a str,
    pub is: &'a dyn Fn(&str) -> bool,
    /// Everything its modifiers hold.
    pub modifiers: Vec<Value3>,
}

/// A worn item or a charm.
pub struct Holder<'a> {
    /// 0 for a charm, 1 to 10, or 11 and 12 for the other weapon set.
    pub body: u8,
    /// Whether its stats reach the character.
    pub counts: bool,
    pub is: &'a dyn Fn(&str) -> bool,
    /// Everything its modifiers and socketed items hold.
    pub modifiers: Vec<Value3>,
    /// What a runeword or gemword added to it.
    pub runeword: Vec<Value3>,
    pub sockets: Vec<Socketed<'a>>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SocketPerks {
    entries: Vec<Entry>,
    effects: Vec<Effect>,
    /// Stats that change only the item they are on.
    per_item: Vec<u16>,
    rune_per_item: Vec<u16>,
    rune_codes: Vec<String>,
    gem_types: Vec<String>,
    colors: Vec<String>,
    mirror_slot: u8,
    mirror_excludes: Vec<u16>,
    gemword_types: Vec<String>,
    /// The gem behind each look of a jewel.
    pub primordial_gems: Vec<String>,
    pub primordial_excludes: Vec<u16>,
}

/// The shares of one bonus: per pool, stat and parameter, the numerators by item.
type Pool = BTreeMap<(Option<usize>, u16, u32), BTreeMap<usize, i64>>;

fn clamped(value: i64) -> i32 {
    value.clamp(i32::MIN.into(), i32::MAX.into()) as i32
}

fn add(out: &mut Vec<Value3>, stat: u16, layer: u32, value: i64) {
    if value == 0 {
        return;
    }
    match out.iter_mut().find(|one| one.0 == stat && one.1 == layer) {
        Some(one) => one.2 = clamped(i64::from(one.2) + value),
        None => out.push((stat, layer, clamped(value))),
    }
}

/// Each pool's sum gives one bonus, rounded once. The points its shares lose go to the largest remainders.
fn share_out(pool: &Pool, out: &mut [Vec<Value3>]) {
    for (&(_, stat, layer), terms) in pool {
        let total = terms.values().sum::<i64>() / 100;
        let mut extra = total - terms.values().map(|n| n.div_euclid(100)).sum::<i64>();
        let mut order: Vec<_> = terms.iter().map(|(&holder, &n)| (holder, n.div_euclid(100), n.rem_euclid(100))).collect();
        order.sort_by_key(|one| std::cmp::Reverse(one.2));
        for (holder, mut share, rest) in order {
            if extra > 0 && rest > 0 {
                share += 1;
                extra -= 1;
            }
            add(&mut out[holder], stat, layer, share);
        }
    }
}

impl SocketPerks {
    pub(crate) fn read(jeweler: Option<&Table>, archaeology: Option<&Table>) -> Option<Self> {
        let on = |file: Option<&Table>, name: &str| {
            file.is_some_and(|f| f.get(name).and_then(|t| t.get("enabled")?.as_bool()).unwrap_or(true))
        };
        let jeweler = jeweler.filter(|_| on(jeweler, "jeweler"));
        let archaeology = archaeology.filter(|_| on(archaeology, "archaeology"));
        if jeweler.is_none() && archaeology.is_none() {
            return None;
        }
        let find = |name: &str, key: &str| [jeweler, archaeology].into_iter().flatten().find_map(|f| f.get(name)?.get(key));
        let number = |name: &str, key: &str| find(name, key).and_then(Value::as_integer).unwrap_or(0) as i32;
        let list = |name: &str, key: &str| find(name, key).and_then(Value::as_array).into_iter().flatten();
        let texts = |name: &str, key: &str| -> Vec<String> { list(name, key).filter_map(|v| Some(v.as_str()?.to_owned())).collect() };
        let stats = |name: &str, key: &str| -> Vec<u16> { list(name, key).filter_map(|v| u16::try_from(v.as_integer()?).ok()).collect() };
        let entries = SECTIONS.iter().map(|&(name, value)| Entry {
            stat: if on(jeweler, name) || on(archaeology, name) { u16::try_from(number(name, "perk_stat")).unwrap_or(0) } else { 0 },
            value: number(name, value).max(0),
            types: texts(name, "item_types"),
            stats: stats(name, "stats").into_iter().filter(|&stat| stat != CHARGES).collect(),
        }).collect();
        let mut effects: Vec<Effect> = Vec::new();
        for one in jeweler.and_then(|f| f.get("gem_effect")?.as_array()).into_iter().flatten() {
            let Some(stat) = one.get("stat_id").and_then(Value::as_integer).and_then(|v| u16::try_from(v).ok()) else { continue };
            if one.get("enabled").and_then(Value::as_bool) == Some(false) {
                continue;
            }
            let types = one.get("item_types").and_then(Value::as_array).into_iter().flatten().filter_map(|v| Some(v.as_str()?.to_owned()));
            match effects.iter_mut().find(|effect| effect.stat == stat) {
                Some(known) => known.types.extend(types),
                None => effects.push(Effect { stat, types: types.collect(), own_sockets: one.get("own_sockets").and_then(Value::as_bool) == Some(true) }),
            }
        }
        Some(Self {
            entries,
            effects,
            per_item: stats("jeweler", "per_item_stats"),
            rune_per_item: stats("socketed_runes", "per_item_stats"),
            rune_codes: texts("socketed_runes", "item_codes"),
            gem_types: texts("prismatic_resonance", "gem_types"),
            colors: texts("prismatic_resonance", "color_types"),
            mirror_slot: number("mirrored_ring", "ring_slot") as u8,
            mirror_excludes: stats("mirrored_ring", "exclude_stats"),
            gemword_types: texts("steady_pliers", "socket_types"),
            primordial_gems: texts("primordial_jewels", "gems"),
            primordial_excludes: stats("primordial_jewels", "exclude_stats"),
        })
    }

    /// The perks a character has, as bits. `own` is its own value of a stat, without items.
    pub fn learned(&self, own: impl Fn(u16) -> i32) -> u16 {
        self.entries.iter().enumerate().filter(|(_, entry)| entry.stat != 0 && own(entry.stat) > 0).fold(0, |bits, (at, _)| bits | 1 << at)
    }

    /// The ring slot that a character with Mirrored Ring keeps empty. The ring in the other one works twice.
    pub fn blocked_ring_slot(&self, learned: u16) -> Option<u8> {
        Perk::MirroredRing.of(learned).then_some(if self.mirror_slot == 6 { 7 } else { 6 })
    }

    pub fn primordial(&self, learned: u16, is: &dyn Fn(&str) -> bool) -> bool {
        Perk::PrimordialJewels.of(learned) && self.entries[Perk::PrimordialJewels as usize].types.iter().any(|code| is(code))
    }

    /// Whether a character without any of the perks can still have a bonus: `total` is a stat of all its items.
    pub fn affects(&self, learned: u16, total: impl Fn(u16) -> i32) -> bool {
        learned != 0 || self.effects.iter().any(|effect| total(effect.stat) != 0)
    }

    /// What each item gains, in the order of `items`. `total` is the character's total of a stat without what this
    /// gives.
    pub fn bonuses(&self, learned: u16, items: &[Holder<'_>], total: &dyn Fn(u16) -> i32) -> Vec<Vec<Value3>> {
        let matches = |types: &[String], is: &dyn Fn(&str) -> bool| types.iter().any(|code| is(code));
        let entry = |perk: Perk| Some(&self.entries[perk as usize]).filter(|_| perk.of(learned));
        let mut out: Vec<Vec<Value3>> = vec![Vec::new(); items.len()];
        let mirrored = entry(Perk::MirroredRing)
            .filter(|_| self.blocked_ring_slot(learned).is_some_and(|empty| items.iter().all(|item| item.body != empty)))
            .and_then(|mirror| items.iter().position(|item| item.body == self.mirror_slot && item.counts && matches(&mirror.types, item.is)));
        let copies = |at: usize| if mirrored == Some(at) { 2 } else { 1 };
        if let Some(at) = mirrored {
            let percent = i64::from(self.entries[Perk::MirroredRing as usize].value);
            for &(stat, layer, value) in items[at].modifiers.iter().filter(|one| !self.mirror_excludes.contains(&one.0)) {
                add(&mut out[at], stat, layer, i64::from(value) * percent / 100);
            }
        }
        // The mirrored ring's second copy counts like a second ring.
        let effects: Vec<i64> = self.effects.iter().map(|effect| match effect.own_sockets {
            true => 0,
            false => i64::from(total(effect.stat)) + mirrored.map_or(0, |at| sum(&out[at], effect.stat)),
        }).collect();
        let place = |at: usize, stat: u16, per_item: &[u16]| if items[at].counts && !per_item.contains(&stat) { None } else { Some(at) };
        let (mut rings, mut gems, mut runes) = (Pool::new(), Pool::new(), Pool::new());
        let pooled = |pool: &mut Pool, key: (Option<usize>, u16, u32), at: usize, numerator: i64| {
            if numerator != 0 {
                *pool.entry(key).or_default().entry(at).or_default() += numerator;
            }
        };
        let color = |one: &Socketed<'_>| {
            matches(&self.gem_types, one.is).then(|| self.colors.iter().position(|code| (one.is)(code))).flatten()
        };
        let colors = items.iter().filter(|item| item.counts).flat_map(|item| &item.sockets).filter_map(color)
            .fold(0u32, |mask, at| mask | 1 << at.min(31)).count_ones();
        for (at, item) in items.iter().enumerate() {
            let worn = item.body != 0;
            if let Some(amulet) = entry(Perk::AmuletModifiers).filter(|one| worn && matches(&one.types, item.is)) {
                for &(stat, layer, value) in item.modifiers.iter().filter(|one| amulet.stats.contains(&one.0)) {
                    add(&mut out[at], stat, layer, i64::from(value) * i64::from(amulet.value) / 100);
                }
            }
            if let Some(ring) = entry(Perk::RingModifiers).filter(|one| worn && matches(&one.types, item.is)) {
                for &(stat, layer, value) in item.modifiers.iter().filter(|one| ring.stats.contains(&one.0)) {
                    pooled(&mut rings, (place(at, stat, &self.per_item), stat, layer), at, i64::from(value) * i64::from(ring.value) * copies(at));
                }
            }
            let gem_stats = &self.entries[Perk::SocketedGems as usize].stats;
            for one in &item.sockets {
                let gem = matches(&self.gem_types, one.is);
                let mut percent = 0;
                if let Some(entry) = entry(Perk::SocketedGems).filter(|entry| matches(&entry.types, one.is)) {
                    percent += i64::from(entry.value);
                }
                if let Some(entry) = entry(Perk::PrismaticResonance).filter(|_| gem) {
                    percent += i64::from(entry.value) * i64::from(colors);
                }
                if let Some(entry) = entry(Perk::KindredGems)
                    && let Some(own) = color(one)
                {
                    percent += i64::from(entry.value) * item.sockets.iter().filter(|other| color(other) == Some(own)).count() as i64;
                }
                let effect: i64 = self.effects.iter().zip(&effects).filter(|(effect, _)| matches(&effect.types, one.is))
                    .map(|(effect, &value)| if effect.own_sockets { sum(&item.modifiers, effect.stat) } else { value }).sum();
                let limit = |percent: i64| percent.clamp(-100, 1_000_000);
                for &(stat, layer, value) in one.modifiers.iter().filter(|one| gem_stats.contains(&one.0)) {
                    // A gem effect never raises itself.
                    let percent = limit(if self.effects.iter().any(|effect| effect.stat == stat) { percent } else { percent + effect });
                    pooled(&mut gems, (place(at, stat, &self.per_item), stat, layer), at, i64::from(value) * percent * copies(at));
                }
                if let Some(rune) = entry(Perk::SocketedRunes).filter(|_| self.rune_codes.iter().any(|code| code == one.code.trim_end())) {
                    for &(stat, layer, value) in one.modifiers.iter().filter(|one| rune.stats.contains(&one.0)) {
                        pooled(&mut runes, (place(at, stat, &self.rune_per_item), stat, layer), at, i64::from(value) * i64::from(rune.value));
                    }
                }
            }
            if let Some(pliers) = entry(Perk::SteadyPliers)
                && !item.sockets.is_empty() && item.sockets.iter().all(|one| matches(&self.gemword_types, one.is))
            {
                for &(stat, layer, value) in item.runeword.iter().filter(|one| gem_stats.contains(&one.0)) {
                    pooled(&mut gems, (place(at, stat, &self.per_item), stat, layer), at, i64::from(value) * i64::from(pliers.value) * copies(at));
                }
            }
        }
        for pool in [&rings, &gems, &runes] {
            share_out(pool, &mut out);
        }
        out
    }
}

fn sum(list: &[Value3], stat: u16) -> i64 {
    list.iter().filter(|one| one.0 == stat && one.1 == 0).map(|one| i64::from(one.2)).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    const JEWELER: &str = r#"
[jeweler]
per_item_stats = [16]
[amulet_modifiers]
perk_stat = 961
bonus_percent = 10
item_types = ["amul"]
stats = [0, 1]
[ring_modifiers]
perk_stat = 962
bonus_percent = 5
item_types = ["ring"]
stats = [0, 1]
[socketed_gems]
perk_stat = 963
bonus_percent = 5
item_types = ["gem", "jewl"]
stats = [0, 1, 16, 1022]
[prismatic_resonance]
perk_stat = 969
percent_per_color = 6
gem_types = ["gem"]
color_types = ["gemr", "gems"]
[mirrored_ring]
perk_stat = 970
bonus_percent = 100
ring_slot = 6
item_types = ["ring"]
exclude_stats = [91]
[kindred_gems]
perk_stat = 972
percent_per_gem = 6
[steady_pliers]
perk_stat = 975
bonus_percent = 20
socket_types = ["gem"]
[[gem_effect]]
stat_id = 1022
item_types = ["gem"]
[[gem_effect]]
stat_id = 1044
item_types = ["jewl"]
own_sockets = true
"#;
    const ARCHAEOLOGY: &str = "[socketed_runes]\nperk_stat = 978\nbonus_percent = 5\nitem_codes = [\"r01\"]\nstats = [0]";

    fn rules() -> SocketPerks {
        SocketPerks::read(Some(&JEWELER.parse().unwrap()), Some(&ARCHAEOLOGY.parse().unwrap())).unwrap()
    }

    fn holder<'a>(body: u8, is: &'a dyn Fn(&str) -> bool, modifiers: &[Value3], sockets: Vec<Socketed<'a>>) -> Holder<'a> {
        Holder { body, counts: true, is, modifiers: modifiers.to_vec(), runeword: Vec::new(), sockets }
    }

    fn gem<'a>(is: &'a dyn Fn(&str) -> bool, modifiers: &[Value3]) -> Socketed<'a> {
        Socketed { code: "x", is, modifiers: modifiers.to_vec() }
    }

    fn learned(perks: &[u16]) -> u16 {
        rules().learned(|id| i32::from(perks.contains(&id)))
    }

    const RING: &dyn Fn(&str) -> bool = &|code| code == "ring";
    const ARMOR: &dyn Fn(&str) -> bool = &|code| code == "armo";
    const RUBY: &dyn Fn(&str) -> bool = &|code| matches!(code, "gem" | "gemr");
    const SAPPHIRE: &dyn Fn(&str) -> bool = &|code| matches!(code, "gem" | "gems");
    const JEWEL: &dyn Fn(&str) -> bool = &|code| code == "jewl";

    #[test]
    fn rings_share_one_bonus_and_a_lone_one_is_mirrored() {
        let rules = rules();
        let two = [holder(6, RING, &[(0, 0, 13), (91, 0, 7)], vec![]), holder(7, RING, &[(0, 0, 15)], vec![])];
        // 0.65 and 0.75: one point, for the larger remainder.
        assert_eq!(rules.bonuses(learned(&[962, 970]), &two, &|_| 0), [vec![], vec![(0, 0, 1)]]);
        let one = &two[..1];
        assert_eq!(rules.bonuses(learned(&[962, 970]), one, &|_| 0), [vec![(0, 0, 13 + 1)]]);
        assert_eq!(rules.blocked_ring_slot(learned(&[970])), Some(7));
        assert_eq!(rules.bonuses(0, one, &|_| 0), [vec![]]);
    }

    #[test]
    fn gems_grow_with_colors_their_kind_and_effects() {
        let rules = rules();
        let armor = || [holder(3, ARMOR, &[(1044, 0, 50)], vec![gem(RUBY, &[(0, 0, 100)]), gem(RUBY, &[(0, 0, 100)]), gem(SAPPHIRE, &[(1, 0, 100), (1022, 0, 100)]), gem(JEWEL, &[(1, 0, 10)])])];
        let get = |perks: &[u16], total: i32| rules.bonuses(learned(perks), &armor(), &|id| if id == 1022 { total } else { 0 }).remove(0);
        // Only the jewel's own item raises it.
        assert_eq!(get(&[], 0), [(1, 0, 5)]);
        assert_eq!(get(&[963], 0), [(0, 0, 10), (1, 0, 10), (1022, 0, 5)]);
        // Two colors at six each, two rubies at six each.
        assert_eq!(get(&[969], 0), [(0, 0, 24), (1, 0, 17), (1022, 0, 12)]);
        assert_eq!(get(&[972], 0), [(0, 0, 24), (1, 0, 11), (1022, 0, 6)]);
        assert_eq!(get(&[], 10), [(0, 0, 20), (1, 0, 15)]);
        assert_eq!(get(&[], -500), [(0, 0, -200), (1, 0, -95)]);
    }

    #[test]
    fn gemwords_and_runes() {
        let rules = rules();
        let mut word = holder(3, ARMOR, &[], vec![gem(RUBY, &[])]);
        word.runeword = vec![(0, 0, 50), (5, 0, 50)];
        assert_eq!(rules.bonuses(learned(&[975]), &[word], &|_| 0), [vec![(0, 0, 10)]]);
        let rune = |code: &str| code == "rune";
        let host = holder(3, ARMOR, &[], vec![Socketed { code: "r01 ", is: &rune, modifiers: vec![(0, 0, 40)] }]);
        assert_eq!(rules.bonuses(learned(&[978]), &[host], &|_| 0), [vec![(0, 0, 2)]]);
    }
}
