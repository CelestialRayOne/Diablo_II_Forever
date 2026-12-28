//! What the key that puts a player's materials into ESR's stockers may take.

use crate::orb_store::{CATEGORIES, Choices, Group, Skip};
use crate::settings::GameSettings;

/// The player's own file for it, `d2rloader/config/esr-utils.toml`.
const FILE: &str = "esr-utils";

/// What goes in, in the order of a run.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Crystals,
    Gems,
    Runes,
    Decals,
    /// Body parts, crafting materials and wildcard coupons.
    Parts,
    DevilsFood,
    /// Comes back only as a wildcard coupon.
    Coupons,
    /// Comes back only as another stone.
    Stones,
    /// Rings, amulets, jewels, charms and quivers. The orb uses them up.
    Reroll,
}

impl Kind {
    pub const ALL: [Self; 9] = [
        Self::Crystals, Self::Gems, Self::Runes, Self::Decals, Self::Parts, Self::DevilsFood, Self::Coupons, Self::Stones, Self::Reroll,
    ];

    /// Its name in the file, and whether it is stored without one: only what comes out of its stocker again.
    fn setting(self) -> (&'static str, bool) {
        match self {
            Self::Crystals => ("crystals", true),
            Self::Gems => ("gems", true),
            Self::Runes => ("runes", true),
            Self::Decals => ("decals", true),
            Self::Parts => ("parts", true),
            Self::DevilsFood => ("devils_food", true),
            Self::Coupons => ("coupons", false),
            Self::Stones => ("stones", false),
            Self::Reroll => ("reroll", false),
        }
    }
}

/// The chosen kinds, and for [`Kind::Reroll`] what the orb takes. Both travel as numbers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StoreChoices {
    kinds: u32,
    pub orb: Choices,
}

impl StoreChoices {
    const SKIP_PERSONAL: u32 = 1 << Kind::ALL.len();

    /// Only the orb, for its own key.
    pub fn orb_only(orb: Choices) -> Self {
        Self { kinds: 1 << Kind::Reroll as u32, orb }
    }

    pub fn read(settings: &GameSettings) -> Self {
        let table = |section| settings.plugin(FILE, section);
        let flag = |section, key: &str, usual| table(section).and_then(|t| t.get(key)?.as_bool()).unwrap_or(usual);
        let mut kinds = 0;
        for kind in Kind::ALL {
            let (name, usual) = kind.setting();
            if flag("store", name, usual) {
                kinds |= 1 << kind as u32;
            }
        }
        if flag("store", "skip_personal_tab", true) {
            kinds |= Self::SKIP_PERSONAL;
        }
        let mut orb = Choices::default();
        for (key, group, usual) in [("magic", Group::Magic, true), ("rare", Group::Rare, false), ("set_unique", Group::SetUnique, false)] {
            let list = table("reroll").and_then(|t| t.get(key)?.as_array());
            for (n, name) in CATEGORIES.iter().enumerate() {
                if list.map_or(usual, |list| list.iter().any(|v| v.as_str() == Some(name))) {
                    orb.store(group, n);
                }
            }
        }
        for (key, place) in [("skip_inventory", Skip::Inventory), ("skip_personal_tab", Skip::PersonalTab)] {
            if flag("reroll", key, true) {
                orb.skip(place);
            }
        }
        Self { kinds, orb }
    }

    pub fn has(self, kind: Kind) -> bool {
        self.kinds & 1 << kind as u32 != 0
    }

    /// Whether a run leaves items of this kind in this place alone.
    pub fn skips(self, kind: Kind, place: Skip) -> bool {
        (place == Skip::PersonalTab && self.kinds & Self::SKIP_PERSONAL != 0) || (kind == Kind::Reroll && self.orb.skips(place))
    }

    /// The numbers of the command.
    pub fn command(self) -> String {
        format!("{} {}", self.kinds, self.orb.0)
    }

    pub fn from_command(text: &str) -> Option<Self> {
        let (kinds, orb) = text.split_once(' ')?;
        let kinds = kinds.parse().ok().filter(|&bits: &u32| bits < Self::SKIP_PERSONAL << 1)?;
        let orb = orb.parse().ok().filter(|&bits: &u32| bits < 1 << Choices::BITS)?;
        Some(Self { kinds, orb: Choices(orb) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> StoreChoices {
        StoreChoices::read(&GameSettings::parse([(FILE.to_owned(), text.to_owned())].into()).unwrap().0)
    }

    #[test]
    fn without_a_choice_only_what_comes_back_is_stored() {
        let usual = StoreChoices::read(&GameSettings::VANILLA);
        assert_eq!(Kind::ALL.map(|kind| usual.has(kind)), [true, true, true, true, true, true, false, false, false]);
        assert_eq!(usual, read(""));
        assert!(usual.skips(Kind::Gems, Skip::PersonalTab) && !usual.skips(Kind::Gems, Skip::Inventory));
        assert!(usual.skips(Kind::Reroll, Skip::Inventory) && !usual.skips(Kind::Reroll, Skip::SharedStash));
        let of = |quality| usual.orb.categories(quality).count();
        assert_eq!([4, 6, 5, 7].map(of), [5, 0, 0, 0], "magic only");
    }

    #[test]
    fn the_file_changes_the_choices_and_the_command_carries_them() {
        let file = "[store]\ngems = false\nreroll = true\nskip_personal_tab = false\n[reroll]\nmagic = [\"rings\"]\nrare = [\"jewels\"]\nskip_inventory = false\n";
        let choices = read(file);
        assert!(!choices.has(Kind::Gems) && choices.has(Kind::Reroll) && choices.has(Kind::Runes));
        assert!(!choices.skips(Kind::Runes, Skip::PersonalTab) && choices.skips(Kind::Reroll, Skip::PersonalTab));
        assert!(!choices.skips(Kind::Reroll, Skip::Inventory));
        assert_eq!((choices.orb.categories(4).collect::<Vec<_>>(), choices.orb.categories(6).collect::<Vec<_>>()), (vec![0], vec![2]));
        assert_eq!(StoreChoices::from_command(&choices.command()), Some(choices));
        for wrong in ["", "1", "1 x", "1024 0", "0 262144"] {
            assert_eq!(StoreChoices::from_command(wrong), None, "{wrong}");
        }
    }
}
