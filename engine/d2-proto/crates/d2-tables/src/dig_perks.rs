//! ESR's Archaeologist perks and skill scrolls (archaeology). Its rune perk is part of [`crate::socket_perks`].

use toml::{Table, Value};

use crate::craft_perks::Value3;

/// The perks, each a bit of what [`DigPerks::learned`] gives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Perk {
    Containers,
    SuperiorDrops,
    GoldFind,
    IdentifiedDrops,
    Sockets,
    SellValue,
    CouponEthereal,
    MythicalUniques,
    CouponUpgrade,
    CrystalUpgrade,
    MagicRunewords,
    MassDig,
}

const SECTIONS: [&str; 12] = [
    "containers", "superior_drops", "gold_find", "identified_drops", "sockets", "sell_value", "coupon_ethereal",
    "mythical_uniques", "coupon_upgrade", "crystal_upgrade", "magic_runewords", "mass_dig",
];

impl Perk {
    pub fn of(self, learned: u16) -> bool {
        learned & (1 << self as u8) != 0
    }
}

/// The perks here in the perks of a character ([`crate::settings::Settings::perks`]).
pub fn of(perks: u64) -> u16 {
    (perks >> 48) as u16
}

/// An item that casts a skill and is used up.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scroll {
    pub code: String,
    pub skill: u32,
    pub level: i32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DigPerks {
    stats: [u16; 12],
    /// Total damage per container opened, in percent.
    container_percent: i32,
    /// How long an opened container counts.
    pub container_seconds: u32,
    container_stats: Vec<u16>,
    pub superior_chance: i32,
    gold_percent: i32,
    /// A stat that raises gold piles by its value in percent, with or without the perk.
    pub gold_stat: Option<u16>,
    pub socket_chance: i32,
    pub socket_types: Vec<String>,
    /// Bases that take no socket, with the ones that do.
    pub socketed_twins: Vec<(String, String)>,
    /// Whose prices a sold drop gets.
    pub sell_vendor: i32,
    pub sell_types: Vec<String>,
    pub coupon_ethereal_chance: i32,
    pub coupon_types: Vec<String>,
    pub never_ethereal_types: Vec<String>,
    pub mythical_percent: i32,
    pub mythical_codes: Vec<String>,
    /// The normal, exceptional and elite coupon types, and the chances to become the next.
    pub coupon_tiers: [String; 3],
    pub coupon_chances: [i32; 2],
    pub crystal_chance: i32,
    crystal_codes: Vec<String>,
    pub runeword_excluded_types: Vec<String>,
    /// The server skill function of the skill that searches all corpses around.
    pub mass_dig_function: Option<i32>,
    pub mass_dig_radius: Option<i32>,
    pub mass_dig_chance: Option<i32>,
    mass_dig_skill: Option<(u32, i32)>,
    pub scrolls: Vec<Scroll>,
}

impl DigPerks {
    pub(crate) fn read(file: Option<&Table>) -> Option<Self> {
        let file = file?;
        let on = |name: &str| file.get(name).and_then(|t| t.get("enabled")?.as_bool()).unwrap_or(true);
        if !on("archaeology") {
            return None;
        }
        let number = |name: &str, key: &str| file.get(name).and_then(|t| t.get(key)?.as_integer()).unwrap_or(0) as i32;
        let positive = |name: &str, key: &str| Some(number(name, key)).filter(|_| on(name) && file.get(name).and_then(|t| t.get(key)).is_some());
        let list = |name: &str, key: &str| file.get(name).and_then(|t| t.get(key)?.as_array()).into_iter().flatten();
        let texts = |name: &str, key: &str| -> Vec<String> { list(name, key).filter_map(|v| Some(v.as_str()?.to_owned())).collect() };
        let text = |name: &str, key: &str| file.get(name).and_then(|t| t.get(key)?.as_str()).unwrap_or_default().to_owned();
        Some(Self {
            stats: SECTIONS.map(|name| if on(name) { u16::try_from(number(name, "perk_stat")).unwrap_or(0) } else { 0 }),
            container_percent: number("containers", "percent_per_container"),
            container_seconds: number("containers", "window_seconds").max(0) as u32,
            container_stats: list("containers", "total_damage_stats").filter_map(Value::as_integer).filter_map(|v| u16::try_from(v).ok()).collect(),
            superior_chance: number("superior_drops", "chance_percent"),
            gold_percent: number("gold_find", "percent"),
            gold_stat: positive("total_gold_found", "stat_id").and_then(|v| u16::try_from(v).ok()),
            socket_chance: number("sockets", "chance_percent"),
            socket_types: texts("sockets", "item_types"),
            socketed_twins: texts("sockets", "socketed_twins").iter().filter_map(|pair| pair.split_once(':'))
                .map(|(base, twin)| (base.trim().to_owned(), twin.trim().to_owned())).collect(),
            sell_vendor: number("sell_value", "vendor"),
            sell_types: texts("sell_value", "item_types"),
            coupon_ethereal_chance: number("coupon_ethereal", "chance_percent"),
            coupon_types: texts("coupon_ethereal", "coupon_types"),
            never_ethereal_types: texts("coupon_ethereal", "exclude_item_types"),
            mythical_percent: number("mythical_uniques", "bonus_percent"),
            mythical_codes: texts("mythical_uniques", "item_codes"),
            coupon_tiers: ["normal_type", "exceptional_type", "elite_type"].map(|key| text("coupon_upgrade", key)),
            coupon_chances: ["exceptional_chance", "elite_chance"].map(|key| number("coupon_upgrade", key)),
            crystal_chance: number("crystal_upgrade", "chance_percent"),
            crystal_codes: texts("crystal_upgrade", "item_codes"),
            runeword_excluded_types: texts("magic_runewords", "exclude_ingredient_types"),
            mass_dig_function: positive("mass_dig", "srvdofunc"),
            mass_dig_radius: positive("mass_dig", "radius").filter(|&radius| radius > 0),
            mass_dig_chance: positive("mass_dig", "chance_percent").filter(|&chance| chance >= 0),
            mass_dig_skill: positive("mass_dig", "skill_id").filter(|&skill| skill > 0).map(|skill| (skill as u32, number("mass_dig", "skill_level"))),
            scrolls: if on("skill_scrolls") { texts("skill_scrolls", "scrolls") } else { Vec::new() }.iter().filter_map(|entry| {
                let mut parts = entry.split(',').map(str::trim);
                let (code, skill, level) = (parts.next()?, parts.next()?.parse().ok()?, parts.next()?.parse().ok()?);
                Some(Scroll { code: code.to_owned(), skill, level })
            }).collect(),
        })
    }

    /// The perks a character has, as bits. `own` is its own value of a stat, without items.
    pub fn learned(&self, own: impl Fn(u16) -> i32) -> u16 {
        self.stats.iter().enumerate().filter(|&(_, &stat)| stat != 0 && own(stat) > 0).fold(0, |bits, (at, _)| bits | 1 << at)
    }

    /// The change of a gold pile in percent, for a character with the total `stat` of [`Self::gold_stat`].
    pub fn gold_percent(&self, learned: u16, stat: i32) -> i64 {
        let perk = if Perk::GoldFind.of(learned) { self.gold_percent } else { 0 };
        (i64::from(perk) + i64::from(stat)).max(-100)
    }

    /// The crystal that this one can become.
    pub fn better_crystal(&self, code: &str) -> Option<String> {
        self.crystal_codes.iter().any(|one| one == code).then(|| format!("xt{}", &code[code.len() - 1..]))
    }

    /// What a character has while the perks last: total damage from `opened` containers and a skill.
    pub fn own_stats(&self, learned: u16, opened: usize) -> Vec<Value3> {
        const SKILL: u16 = 97;
        let percent = if Perk::Containers.of(learned) { self.container_percent.saturating_mul(opened as i32) } else { 0 };
        let mut out: Vec<Value3> = self.container_stats.iter().filter(|_| percent != 0).map(|&stat| (stat, 0, percent)).collect();
        out.extend(self.mass_dig_skill.filter(|_| Perk::MassDig.of(learned)).map(|(skill, level)| (SKILL, skill, level)));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_gives_the_perks() {
        let file = r#"
[containers]
perk_stat = 976
percent_per_container = 5
window_seconds = 15
total_damage_stats = [398, 1012]
[gold_find]
perk_stat = 980
percent = 20
[total_gold_found]
stat_id = 1025
[crystal_upgrade]
perk_stat = 987
chance_percent = 2
item_codes = ["xr0"]
[mass_dig]
srvdofunc = 172
radius = -1
chance_percent = -1
perk_stat = 989
skill_id = 1566
skill_level = 1
[skill_scrolls]
scrolls = ["aa1,1567,1", "bad"]
"#;
        let rules = DigPerks::read(Some(&file.parse().unwrap())).unwrap();
        let all = rules.learned(|_| 1);
        assert_eq!(rules.own_stats(all, 3), [(398, 0, 15), (1012, 0, 15), (97, 1566, 1)]);
        assert_eq!(rules.own_stats(0, 3), []);
        assert_eq!([rules.gold_percent(all, 10), rules.gold_percent(0, 10), rules.gold_percent(all, -500)], [30, 10, -100]);
        assert_eq!(rules.better_crystal("xr0").as_deref(), Some("xt0"));
        assert_eq!((rules.mass_dig_radius, rules.mass_dig_chance, rules.mass_dig_function), (None, None, Some(172)));
        assert_eq!(rules.scrolls, [Scroll { code: "aa1".into(), skill: 1567, level: 1 }]);
    }
}
