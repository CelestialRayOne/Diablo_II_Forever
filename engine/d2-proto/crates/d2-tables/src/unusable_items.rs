//! Items ESR makes unusable: for everyone by a stat, or for characters without a perk. They count as items whose
//! requirements are not met.

use toml::{Table, Value};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rule {
    pub perk: u16,
    /// The perk's name, a text or `@d2r:Key`.
    pub title: String,
    stats: Vec<u16>,
    codes: Vec<String>,
    quality: Option<u8>,
    socketed: Option<bool>,
    runeword: Option<bool>,
}

/// What the rules look at. `stat` is a total with the socketed items.
pub struct Facts<'a> {
    pub code: &'a str,
    pub quality: u8,
    pub sockets: bool,
    pub runeword: bool,
    pub stat: &'a dyn Fn(u16) -> i32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct UnusableItems {
    stat: Option<u16>,
    /// The tooltip's line. `%s` is the perk's title.
    pub line: String,
    pub rules: Vec<Rule>,
}

const QUALITIES: [&str; 8] = ["inferior", "normal", "superior", "magic", "set", "rare", "unique", "crafted"];

impl Rule {
    fn read(table: &Table) -> Option<Self> {
        let list = |key: &str| table.get(key).and_then(Value::as_array).into_iter().flatten();
        let id = |value: &Value| value.as_integer().and_then(|v| u16::try_from(v).ok());
        let text = |key: &str| table.get(key).and_then(Value::as_str);
        let yes = |key: &str| table.get(key).and_then(Value::as_bool);
        let rule = Self {
            perk: id(table.get("perk_stat")?)?,
            title: text("perk_title").unwrap_or_default().to_owned(),
            stats: list("item_stats").filter_map(id).collect(),
            codes: list("codes").filter_map(Value::as_str).map(str::to_owned).collect(),
            quality: text("quality").and_then(|q| QUALITIES.iter().position(|&name| name == q)).map(|at| at as u8 + 1),
            socketed: yes("socketed"),
            runeword: yes("runeword"),
        };
        let any = !rule.stats.is_empty() || !rule.codes.is_empty() || rule.quality.is_some() || rule.socketed.is_some() || rule.runeword.is_some();
        any.then_some(rule)
    }

    fn matches(&self, item: &Facts<'_>) -> bool {
        (self.stats.is_empty() || self.stats.iter().any(|&id| (item.stat)(id) != 0))
            && (self.codes.is_empty() || self.codes.iter().any(|code| code == item.code.trim_end()))
            && self.quality.is_none_or(|q| q == item.quality)
            && self.socketed.is_none_or(|yes| yes == item.sockets)
            && self.runeword.is_none_or(|yes| yes == item.runeword)
    }
}

impl UnusableItems {
    pub(crate) fn read(file: &Table) -> Self {
        Self {
            stat: file.get("stat_id").and_then(Value::as_integer).and_then(|v| u16::try_from(v).ok()),
            line: file.get("perk_line").and_then(Value::as_str).unwrap_or("%s").to_owned(),
            rules: file.get("rule").and_then(Value::as_array).into_iter().flatten().filter_map(|v| Rule::read(v.as_table()?)).take(16).collect(),
        }
    }

    /// The rules whose perk a character has, as bits. `own` is its own value of a stat, without items.
    pub fn perks(&self, own: impl Fn(u16) -> i32) -> u32 {
        self.rules.iter().enumerate().filter(|(_, rule)| own(rule.perk) > 0).fold(0, |bits, (at, _)| bits | 1 << at)
    }

    /// The rules an item falls under.
    pub fn matching<'a>(&'a self, item: &'a Facts<'a>) -> impl Iterator<Item = (usize, &'a Rule)> {
        self.rules.iter().enumerate().filter(|(_, rule)| rule.matches(item))
    }

    /// `perks` is what [`Self::perks`] gives. Whoever is no player has none.
    pub fn usable(&self, item: &Facts<'_>, perks: u32) -> bool {
        self.stat.is_none_or(|id| (item.stat)(id) == 0) && self.matching(item).all(|(at, _)| perks & (1 << at) != 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rule_needs_all_its_conditions_and_its_perk() {
        let file = "stat_id = 651\n[[rule]]\nperk_stat = 974\ncodes = [\"cm1\", \"cm3\"]\nquality = \"unique\"\nsocketed = true\n[[rule]]\nperk_stat = 958\nitem_stats = [1092, 1093]\n[[rule]]\nperk_stat = 9";
        let rules = UnusableItems::read(&file.parse().unwrap());
        assert_eq!(rules.rules.len(), 2, "a rule without a condition is none");
        let none = |_| 0;
        let charm = Facts { code: "cm1 ", quality: 7, sockets: true, runeword: false, stat: &none };
        let perks = rules.perks(|id| i32::from(id == 974));
        assert_eq!((perks, rules.usable(&charm, 0), rules.usable(&charm, perks)), (1, false, true));
        assert!(rules.usable(&Facts { sockets: false, ..charm }, 0));
        let token = |id| i32::from(id == 1093);
        assert!(!rules.usable(&Facts { stat: &token, ..charm }, perks) && rules.usable(&Facts { stat: &token, ..charm }, 3));
        let broken = |id| i32::from(id == 651);
        assert!(!rules.usable(&Facts { stat: &broken, ..charm }, u32::MAX));
    }
}
