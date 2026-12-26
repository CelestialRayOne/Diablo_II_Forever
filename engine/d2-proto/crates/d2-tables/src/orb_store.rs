//! ESR's Rerolling Orb key (reroll-orb-storing): which items one press feeds into the orb.

use crate::settings::GameSettings;

/// Rings, amulets, jewels, charms and quivers, by the names of the player's file.
pub const CATEGORIES: [&str; 5] = ["rings", "amulets", "jewels", "charms", "quivers"];
const SETTINGS: [(&str, &[&str]); 5] = [
    ("ring_types", &["ring"]),
    ("amulet_types", &["amul"]),
    ("jewel_types", &["jewl"]),
    ("charm_types", &["char"]),
    ("quiver_types", &["bowq", "xboq"]),
];

/// The item types of the orb and of each category.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OrbStore {
    pub categories: [Vec<String>; 5],
    pub orbs: Vec<String>,
}

pub fn read(settings: &GameSettings) -> Option<OrbStore> {
    let file = settings.plugin("reroll-orb-storing", "reroll_orb_storing")?;
    let types = |key: &str, default: &[&str]| -> Vec<String> {
        let list = file.get(key).and_then(|v| v.as_array());
        list.map_or_else(
            || default.iter().map(|&code| code.to_owned()).collect(),
            |list| list.iter().filter_map(|v| v.as_str()).map(str::to_owned).collect(),
        )
    };
    Some(OrbStore { categories: SETTINGS.map(|(key, default)| types(key, default)), orbs: types("orb_types", &["can7"]) })
}

/// What the player chose, as one number for the command: a bit for each category of magic, rare and named items,
/// then the places to leave alone.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Choices(pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    Magic,
    Rare,
    SetUnique,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Skip {
    Inventory,
    PersonalTab,
    SharedStash,
}

impl Choices {
    pub const BITS: u32 = 18;

    pub fn store(&mut self, group: Group, category: usize) {
        // Jewels and charms of these qualities do not go into the orb.
        if group != Group::SetUnique || !matches!(category, 2 | 3) {
            self.0 |= 1 << (group as usize * CATEGORIES.len() + category);
        }
    }

    pub fn skip(&mut self, place: Skip) {
        self.0 |= 1 << (15 + place as u32);
    }

    pub fn skips(self, place: Skip) -> bool {
        self.0 & 1 << (15 + place as u32) != 0
    }

    /// The categories chosen for an item quality.
    pub fn categories(self, quality: i32) -> impl Iterator<Item = usize> {
        let group = match quality {
            4 => Some(Group::Magic),
            6 => Some(Group::Rare),
            5 | 7 => Some(Group::SetUnique),
            _ => None,
        };
        let bits = group.map_or(0, |group| self.0 >> (group as usize * CATEGORIES.len()));
        (0..CATEGORIES.len()).filter(move |category| bits & 1 << category != 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choices_name_the_categories_of_a_quality() {
        let mut choices = Choices::default();
        choices.store(Group::Magic, 0);
        choices.store(Group::Magic, 3);
        choices.store(Group::SetUnique, 3);
        choices.store(Group::SetUnique, 4);
        choices.skip(Skip::PersonalTab);
        let of = |quality| choices.categories(quality).collect::<Vec<_>>();
        assert_eq!((of(4), of(6), of(5), of(7), of(2)), (vec![0, 3], vec![], vec![4], vec![4], vec![]), "no named charms");
        assert_eq!([Skip::Inventory, Skip::PersonalTab, Skip::SharedStash].map(|place| choices.skips(place)), [false, true, false]);
        assert!(choices.0 < 1 << Choices::BITS);
    }

    #[test]
    fn the_file_can_change_the_types() {
        let text = "[reroll_orb_storing]\nring_types = [\"rin2\"]\n";
        let (settings, _) = GameSettings::parse([("reroll-orb-storing".to_owned(), text.to_owned())].into()).unwrap();
        let rules = read(&settings).unwrap();
        assert_eq!((&rules.categories[0], &rules.categories[4], &rules.orbs), (&vec!["rin2".to_owned()], &vec!["bowq".to_owned(), "xboq".to_owned()], &vec!["can7".to_owned()]));
        assert!(read(&GameSettings::VANILLA).is_none());
    }
}
