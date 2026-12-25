//! ESR's belt (auto-belt-refill): a column holds one family of potions, and an emptied cell takes the next
//! potion of its family from the backpack.

use crate::settings::GameSettings;

pub const COLUMNS: usize = 4;
type Code = [u8; 4];

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Column {
    /// What the column takes, the first one first.
    pub codes: Vec<Code>,
    /// Potions the player puts in do not change the list.
    pub locked: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BeltRules {
    pub refill: bool,
    families: Vec<Vec<Code>>,
    /// The first of a family comes first in a column.
    best_first: bool,
    pub columns: [Column; COLUMNS],
}

pub fn read(settings: &GameSettings) -> Option<BeltRules> {
    let file = settings.plugin("auto-belt-refill", "")?;
    let section = |name: &str| file.get(name).and_then(|v| v.as_table());
    let on = |table: Option<&toml::Table>, key: &str, default: bool| {
        table.and_then(|table| table.get(key)).and_then(|v| v.as_bool()).unwrap_or(default)
    };
    let general = section("general");
    if !on(general, "enabled", true) {
        return None;
    }
    let codes = |value: Option<&toml::Value>| -> Vec<Code> {
        let list = value.and_then(|v| v.as_array()).into_iter().flatten();
        list.filter_map(|v| v.as_str()).filter_map(crate::conversions::code).collect()
    };
    Some(BeltRules {
        refill: on(general, "auto_refill", true),
        families: section("families").into_iter().flatten().map(|(_, list)| codes(Some(list))).collect(),
        best_first: on(general, "prefer_large", true),
        columns: std::array::from_fn(|index| {
            let column = section(&format!("column{}", index + 1));
            Column { codes: codes(column.and_then(|c| c.get("consumables"))), locked: on(column, "locked", false) }
        }),
    })
}

impl BeltRules {
    fn family(&self, code: Code) -> Option<usize> {
        self.families.iter().position(|family| family.contains(&code))
    }

    /// Whether the two share a column. `None` when neither has a family, and the game decides.
    pub fn share_column(&self, a: Code, b: Code) -> Option<bool> {
        let families = (self.family(a), self.family(b));
        (families != (None, None)).then_some(families.0 == families.1)
    }

    /// The list a column gets from a potion put into its lowest cell.
    pub fn learn(&self, code: Code) -> Vec<Code> {
        let Some(family) = self.family(code) else { return vec![code] };
        let mut list = self.families[family].clone();
        if !self.best_first {
            list.reverse();
        }
        list
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_keep_to_one_family() {
        let text = "[general]\nenabled = true\nprefer_large = false\n[families]\na = [\"18p\", \"01p\"]\nb = [\"19p\", \"02p\"]\n\
                    [column2]\nconsumables = [\"02p\"]\nlocked = true\n";
        let (settings, _) = GameSettings::parse([("auto-belt-refill".to_string(), text.to_string())].into()).unwrap();
        let rules = read(&settings).unwrap();
        assert_eq!(rules.share_column(*b"18p ", *b"01p "), Some(true));
        assert_eq!(rules.share_column(*b"18p ", *b"02p "), Some(false));
        assert_eq!(rules.share_column(*b"18p ", *b"tsc "), Some(false));
        assert_eq!(rules.share_column(*b"tsc ", *b"isc "), None);
        assert_eq!(rules.learn(*b"18p "), [*b"01p ", *b"18p "]);
        assert_eq!(rules.learn(*b"tsc "), [*b"tsc "]);
        assert_eq!((rules.refill, rules.columns[1].locked, rules.columns[1].codes.len()), (true, true, 1));
        assert!(rules.columns[0].codes.is_empty());
    }
}
