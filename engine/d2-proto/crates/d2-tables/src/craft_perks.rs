//! ESR's Blacksmith perks (blacksmith), with the Jeweler ones that share their rolls: what they add to worn items
//! and to items made for a character.

use toml::{Table, Value};

pub const ENHANCED_MAX: u16 = 17;
pub const ENHANCED_MIN: u16 = 18;
const ENHANCED_DEFENSE: u16 = 16;
const DEFENSE: u16 = 31;
/// Its value packs two numbers, so it never grows.
const CHARGES: u16 = 204;
/// Always raised by Tempered Steel: enhanced damage, the flat damages and both per level.
const TEMPERED: [u16; 10] = [ENHANCED_MAX, ENHANCED_MIN, 21, 22, 23, 24, 159, 160, 218, 219];
/// Each base damage with the enhanced damage that applies to it.
const BASE_DAMAGE: [(u16, u16); 6] = [(21, ENHANCED_MIN), (22, ENHANCED_MAX), (23, ENHANCED_MIN), (24, ENHANCED_MAX), (159, ENHANCED_MIN), (160, ENHANCED_MAX)];
/// The worn item that carries what belongs to the character as a whole, by body location.
const CARRIERS: [u8; 10] = [3, 1, 10, 9, 8, 2, 6, 7, 4, 5];
const HANDS: [[u8; 2]; 2] = [[4, 5], [11, 12]];

/// The perks, each a bit of what [`CraftPerks::learned`] gives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Perk {
    TemperedSteel,
    MithrilWeaving,
    DurabilityDefense,
    ModifierMagnitude,
    EtherealWeapons,
    UnbreakableGear,
    ExtendedReach,
    Weightless,
    AdditionalModifier,
    HiddenPotential,
    BrilliantQuality,
    SpectralArsenal,
    BlessedGear,
    RelicHunter,
    SecretPocket,
}

const SECTIONS: [(&str, &str); 15] = [
    ("tempered_steel", "bonus_percent"),
    ("mithril_weaving", "bonus_percent"),
    ("durability_defense", "percent_per_point"),
    ("modifier_magnitude", "bonus_percent"),
    ("ethereal_weapons", "base_bonus_percent"),
    ("unbreakable_gear", "points_per_percent"),
    ("extended_reach", "range_bonus"),
    ("weightless", "reduction_percent"),
    ("additional_modifier", "chance_percent"),
    ("hidden_potential", "chance_percent"),
    ("brilliant_quality", "chance_percent"),
    ("spectral_arsenal", "chance_percent"),
    ("blessed_gear", "chance_percent"),
    ("relic_hunter", "bonus_percent"),
    ("the_secret_pocket", "bonus_percent"),
];

impl Perk {
    pub fn of(self, learned: u32) -> bool {
        learned & (1 << self as u8) != 0
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Entry {
    stat: u16,
    value: i32,
    types: Vec<String>,
}

/// The crafting perks in the perks of a character ([`crate::settings::Settings::perks`]).
pub fn of(perks: u64) -> u32 {
    u32::from((perks >> 16) as u16)
}

/// A stat, its parameter and its value.
pub type Value3 = (u16, u32, i32);

/// A worn item.
pub struct Worn<'a> {
    /// 1 to 10, or 11 and 12 for the other weapon set.
    pub body: u8,
    pub ethereal: bool,
    pub durability: i32,
    pub max_durability: i32,
    pub is: &'a dyn Fn(&str) -> bool,
}

/// What the perks give one worn item.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Share {
    tempered: i32,
    magnitude: i32,
    mithril: i32,
    durability: i32,
    base_damage: i32,
    extra: Vec<Value3>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct CraftPerks {
    entries: Vec<Entry>,
    tempered_stats: Vec<u16>,
    magnitude_stats: Vec<u16>,
    use_max_durability: bool,
    spell_damage: (i32, Vec<u16>),
    unbreakable_stats: Vec<u16>,
    reach_excludes: Vec<String>,
    projectile_speed: (u16, i32),
    jewel_qualities: Vec<String>,
    jewel_excludes: Vec<u16>,
    pub hidden_gambling: bool,
    pub brilliant_gambling: bool,
}

fn percent_of(value: i32, percent: i32) -> i64 {
    i64::from(value) * i64::from(percent) / 100
}

fn clamped(value: i64) -> i32 {
    value.clamp(i32::MIN.into(), i32::MAX.into()) as i32
}

impl CraftPerks {
    pub(crate) fn read(file: &Table) -> Option<Self> {
        let section = |name: &str| file.get(name).and_then(Value::as_table);
        let yes = |table: Option<&Table>, key: &str| table.and_then(|t| t.get(key)?.as_bool()).unwrap_or(true);
        if !yes(section("blacksmith"), "enabled") {
            return None;
        }
        let number = |name: &str, key: &str| section(name).and_then(|t| t.get(key)?.as_integer()).unwrap_or(0) as i32;
        let texts = |name: &str, key: &str| -> Vec<String> {
            section(name).and_then(|t| t.get(key)?.as_array()).into_iter().flatten().filter_map(|v| Some(v.as_str()?.to_owned())).collect()
        };
        let stats = |name: &str, key: &str| -> Vec<u16> {
            let list = section(name).and_then(|t| t.get(key)?.as_array()).into_iter().flatten();
            list.filter_map(|v| u16::try_from(v.as_integer()?).ok()).filter(|&stat| stat != CHARGES).collect()
        };
        let entries = SECTIONS.iter().map(|&(name, value)| Entry {
            // A perk that is off has no stat to learn.
            stat: if yes(section(name), "enabled") { u16::try_from(number(name, "perk_stat")).unwrap_or(0) } else { 0 },
            value: number(name, value).max(0),
            types: texts(name, "item_types"),
        });
        let mut tempered_stats = TEMPERED.to_vec();
        for key in ["total_damage_stats", "spell_damage_stats", "elemental_damage_stats"] {
            tempered_stats.extend(stats("tempered_steel", key));
        }
        Some(Self {
            entries: entries.collect(),
            tempered_stats,
            magnitude_stats: stats("modifier_magnitude", "stats"),
            use_max_durability: section("durability_defense").and_then(|t| t.get("use_max_durability")?.as_bool()) == Some(true),
            spell_damage: (number("ethereal_weapons", "spell_damage_percent"), stats("ethereal_weapons", "spell_damage_stats")),
            unbreakable_stats: stats("unbreakable_gear", "total_damage_stats"),
            reach_excludes: texts("extended_reach", "exclude_item_types"),
            projectile_speed: (number("extended_reach", "projectile_speed_stat") as u16, number("extended_reach", "projectile_speed_percent")),
            jewel_qualities: texts("brilliant_quality", "qualities"),
            jewel_excludes: stats("brilliant_quality", "exclude_stats"),
            hidden_gambling: yes(section("hidden_potential"), "gambling"),
            brilliant_gambling: yes(section("brilliant_quality"), "gambling"),
        })
    }

    /// The perks a character has, as bits. `own` is its own value of a stat, without items.
    pub fn learned(&self, own: impl Fn(u16) -> i32) -> u32 {
        self.entries.iter().enumerate().filter(|(_, entry)| entry.stat != 0 && own(entry.stat) > 0).fold(0, |bits, (at, _)| bits | 1 << at)
    }

    pub fn value(&self, perk: Perk) -> i32 {
        self.entries[perk as usize].value
    }

    /// The value of a perk that is learned and covers the item's type, or 0.
    pub fn applies(&self, perk: Perk, learned: u32, is: &dyn Fn(&str) -> bool) -> i32 {
        let entry = &self.entries[perk as usize];
        if perk.of(learned) && entry.types.iter().any(|code| is(code)) { entry.value } else { 0 }
    }

    /// What each worn item gets, in the order of `items`.
    pub fn shares(&self, learned: u32, items: &[Worn<'_>]) -> Vec<Share> {
        let covers = |perk: Perk, item: &Worn<'_>| self.applies(perk, learned, item.is);
        let mut shares: Vec<Share> = items.iter().map(|item| Share {
            tempered: covers(Perk::TemperedSteel, item),
            magnitude: covers(Perk::ModifierMagnitude, item),
            mithril: covers(Perk::MithrilWeaving, item),
            durability: covers(Perk::DurabilityDefense, item)
                * if self.use_max_durability { item.max_durability } else { item.durability }.max(0),
            base_damage: if item.ethereal { covers(Perk::EtherealWeapons, item) } else { 0 },
            extra: Vec::new(),
        }).collect();
        let at = |body: u8| items.iter().position(|item| item.body == body);
        if Perk::EtherealWeapons.of(learned) && self.spell_damage.0 != 0 {
            let ethereal = |&index: &usize| {
                items[index].ethereal && self.entries[Perk::EtherealWeapons as usize].types.iter().any(|code| (items[index].is)(code))
            };
            for hands in HANDS {
                if let Some(index) = hands.into_iter().filter_map(at).find(ethereal) {
                    shares[index].extra.extend(self.spell_damage.1.iter().map(|&stat| (stat, 0, self.spell_damage.0)));
                }
            }
        }
        if let Some(carrier) = CARRIERS.into_iter().find_map(at) {
            let per_percent = self.value(Perk::UnbreakableGear);
            if Perk::UnbreakableGear.of(learned) && per_percent > 0 {
                let pool: i64 = items.iter().filter(|item| item.body <= 10 && covers(Perk::UnbreakableGear, item) != 0)
                    .map(|item| i64::from(item.durability.max(0))).sum();
                let bonus = clamped(pool / i64::from(per_percent));
                if bonus > 0 {
                    shares[carrier].extra.extend(self.unbreakable_stats.iter().map(|&stat| (stat, 0, bonus)));
                }
            }
            if Perk::ExtendedReach.of(learned) && self.projectile_speed.1 != 0 {
                shares[carrier].extra.push((self.projectile_speed.0, 0, self.projectile_speed.1));
            }
        }
        shares
    }

    /// The stats a share adds to its item. `base` is the item's own base value of a stat, `modifiers` everything its
    /// modifiers and socketed items hold.
    pub fn bonus(&self, share: &Share, base: &dyn Fn(u16) -> i32, modifiers: &[Value3]) -> Vec<Value3> {
        let mut out: Vec<Value3> = Vec::new();
        if share.tempered != 0 || share.magnitude != 0 {
            for &(stat, layer, value) in modifiers {
                let percent = if self.tempered_stats.contains(&stat) { share.tempered } else { 0 }
                    + if self.magnitude_stats.contains(&stat) { share.magnitude } else { 0 };
                let more = clamped(percent_of(value, percent));
                if more != 0 {
                    out.push((stat, layer, more));
                }
            }
        }
        let total = |out: &[Value3], stat: u16| {
            let sum = |list: &[Value3]| list.iter().filter(|one| one.0 == stat && one.1 == 0).map(|one| i64::from(one.2)).sum::<i64>();
            clamped(i64::from(base(stat)) + sum(modifiers) + sum(out))
        };
        let add = |out: &mut Vec<Value3>, stat: u16, layer: u32, value: i64| {
            match out.iter_mut().find(|one| one.0 == stat && one.1 == layer) {
                Some(one) => one.2 = clamped(i64::from(one.2) + value),
                None if value != 0 => out.push((stat, layer, clamped(value))),
                None => {}
            }
        };
        if share.mithril != 0 || share.durability != 0 {
            let own = base(DEFENSE);
            let raised = clamped(i64::from(own) + percent_of(own, share.mithril));
            let raised = clamped(i64::from(raised) + percent_of(raised, share.durability));
            let enhanced = total(&out, ENHANCED_DEFENSE);
            add(&mut out, DEFENSE, 0, i64::from(raised) + percent_of(raised, enhanced) - i64::from(own) - percent_of(own, enhanced));
        }
        if share.base_damage != 0 {
            for (stat, enhanced) in BASE_DAMAGE {
                let more = clamped(percent_of(base(stat).max(0), share.base_damage));
                let enhanced = total(&out, enhanced);
                add(&mut out, stat, 0, i64::from(more) + percent_of(more, enhanced));
            }
        }
        for &(stat, layer, value) in &share.extra {
            add(&mut out, stat, layer, value.into());
        }
        out
    }

    /// The melee range a weapon gains.
    pub fn reach(&self, learned: u32, is: &dyn Fn(&str) -> bool) -> i32 {
        if self.reach_excludes.iter().any(|code| is(code)) { 0 } else { self.applies(Perk::ExtendedReach, learned, is) }
    }

    /// An item's requirement percent with Weightless.
    pub fn requirement_percent(&self, learned: u32, percent: i32, is: &dyn Fn(&str) -> bool) -> i32 {
        match self.applies(Perk::Weightless, learned, is) {
            0 => percent,
            less => clamped((100 + i64::from(percent)) * i64::from(100 - less) / 100 - 100),
        }
    }

    /// The range of the unique roll. A smaller one is a better chance.
    pub fn unique_range(&self, learned: u32, range: i32, is: &dyn Fn(&str) -> bool) -> i32 {
        [Perk::RelicHunter, Perk::SecretPocket].into_iter().fold(range, |range, perk| match self.applies(perk, learned, is) {
            more if more > 0 && range > 0 => clamped(i64::from(range) * 100 / i64::from(100 + more)).max(1),
            _ => range,
        })
    }

    /// Whether Brilliant Quality can double a modifier of a jewel of this quality.
    pub fn doubles(&self, quality: u8) -> bool {
        let name = match quality {
            4 => "magic",
            5 => "set",
            6 => "rare",
            7 => "unique",
            8 => "crafted",
            _ => return false,
        };
        self.jewel_qualities.iter().any(|one| one == name)
    }

    pub fn never_doubled(&self, stat: u16) -> bool {
        self.jewel_excludes.contains(&stat)
    }
}

/// The modifiers of an item as its tooltip shows them, one line each, as indexes into `stats`. `group` is a stat's
/// itemstatcost group with all its members.
pub fn modifier_lines(stats: &[Value3], group: &dyn Fn(u16) -> Vec<u16>) -> Vec<Vec<usize>> {
    const DAMAGE: [&[u16]; 7] = [&[17, 18], &[48, 49], &[50, 51], &[52, 53], &[54, 55], &[57, 58], &[21, 22, 23, 24, 159, 160]];
    let mut used = vec![false; stats.len()];
    let find = |used: &[bool], stat: u16| (0..stats.len()).find(|&at| !used[at] && stats[at].0 == stat && stats[at].1 == 0);
    let mut lines: Vec<Vec<usize>> = Vec::new();
    for damage in DAMAGE {
        let line: Vec<usize> = damage.iter().filter_map(|&stat| find(&used, stat)).collect();
        if !line.is_empty() {
            line.iter().for_each(|&at| used[at] = true);
            lines.push(line);
        }
    }
    for at in 0..stats.len() {
        if used[at] || stats[at].1 != 0 {
            continue;
        }
        let members = group(stats[at].0);
        let line: Option<Vec<usize>> = members.iter().map(|&stat| find(&used, stat).filter(|&one| stats[one].2 == stats[at].2)).collect();
        if let Some(line) = line.filter(|line| line.len() > 1) {
            line.iter().for_each(|&at| used[at] = true);
            lines.push(line);
        }
    }
    lines.extend((0..stats.len()).filter(|&at| !used[at]).map(|at| vec![at]));
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = r#"
[tempered_steel]
perk_stat = 946
bonus_percent = 10
item_types = ["weap"]
total_damage_stats = [466]
[mithril_weaving]
perk_stat = 947
bonus_percent = 10
item_types = ["armo"]
[durability_defense]
perk_stat = 953
percent_per_point = 1
item_types = ["armo"]
[modifier_magnitude]
perk_stat = 954
bonus_percent = 10
item_types = ["weap"]
stats = [0, 18, 107, 204]
[ethereal_weapons]
perk_stat = 955
base_bonus_percent = 25
spell_damage_percent = 10
spell_damage_stats = [398]
item_types = ["weap"]
[unbreakable_gear]
perk_stat = 956
points_per_percent = 25
total_damage_stats = [1012]
item_types = ["weap", "armo"]
[extended_reach]
perk_stat = 957
range_bonus = 3
item_types = ["weap"]
exclude_item_types = ["miss"]
projectile_speed_stat = 516
projectile_speed_percent = 25
[weightless]
perk_stat = 948
reduction_percent = 25
item_types = ["weap", "armo"]
[relic_hunter]
perk_stat = 951
bonus_percent = 5
item_types = ["weap"]
"#;

    fn perks() -> CraftPerks {
        CraftPerks::read(&FILE.parse().unwrap()).unwrap()
    }

    fn weapon(code: &str) -> bool {
        code == "weap"
    }

    fn armor(code: &str) -> bool {
        code == "armo"
    }

    #[test]
    fn weapons_and_armor_grow_from_their_own_values() {
        let rules = perks();
        let learned = rules.learned(|_| 1);
        let sword = Worn { body: 4, ethereal: true, durability: 30, max_durability: 40, is: &weapon };
        let mail = Worn { body: 3, ethereal: false, durability: 45, max_durability: 50, is: &armor };
        let shares = rules.shares(learned, &[sword, mail]);
        // 75 points of durability on the whole.
        assert_eq!(shares[1].extra, [(1012, 0, 3), (516, 0, 25)]);
        // Enhanced damage 100 by both perks, strength and a skill by one, charges never.
        let base = |stat| if stat == 21 { 40 } else { 0 };
        let got = rules.bonus(&shares[0], &base, &[(18, 0, 100), (0, 0, 20), (107, 54, 12), (107, 60, 3), (204, 5, 999)]);
        // A quarter of 40 base damage, itself enhanced by 120 percent.
        assert_eq!(got, [(18, 0, 20), (0, 0, 2), (107, 54, 1), (21, 0, 22), (398, 0, 10)]);
        // 100 becomes 110, by 45 percent 159, and all of it is enhanced by 50 percent.
        let base = |stat| if stat == 31 { 100 } else { 0 };
        assert_eq!(rules.bonus(&Share { extra: Vec::new(), ..shares[1].clone() }, &base, &[(16, 0, 50)]), [(31, 0, 238 - 150)]);
        assert_eq!(rules.shares(0, &[Worn { body: 4, ethereal: true, durability: 1, max_durability: 1, is: &weapon }]), [Share::default()]);
    }

    #[test]
    fn requirements_reach_and_the_unique_roll() {
        let rules = perks();
        let all = rules.learned(|_| 1);
        assert_eq!([rules.requirement_percent(all, 0, &weapon), rules.requirement_percent(all, -20, &weapon), rules.requirement_percent(0, -20, &weapon)], [-25, -40, -20]);
        assert_eq!([rules.reach(all, &weapon), rules.reach(all, &|code| code == "weap" || code == "miss"), rules.reach(0, &weapon)], [3, 0, 0]);
        assert_eq!([rules.unique_range(all, 1050, &weapon), rules.unique_range(all, 1050, &armor), rules.unique_range(all, 0, &weapon)], [1000, 1050, 0]);
    }

    #[test]
    fn a_modifier_is_a_line_of_the_tooltip() {
        let group = |stat| if (39..=45).contains(&stat) { vec![39, 41, 43, 45] } else { Vec::new() };
        let resist = |poison| vec![(17, 0, 5), (18, 0, 5), (39, 0, 9), (41, 0, 9), (43, 0, 9), (45, 0, poison), (107, 3, 1)];
        assert_eq!(modifier_lines(&resist(9), &group), [vec![0, 1], vec![2, 3, 4, 5], vec![6]]);
        assert_eq!(modifier_lines(&resist(8), &group).len(), 6);
    }
}
