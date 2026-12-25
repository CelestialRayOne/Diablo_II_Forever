//! Keys for the D2RLoader features that the installed game data turns on. The loader adds them to the controls by
//! itself, so no mod has to declare them.

use d2_mod::data_patch::KeybindDecl;
use d2_tables::settings::GameSettings;

use super::ModKeybindSet;

/// The owner of the rows under Controls, Mods.
pub const OWNER: &str = "loader-features";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FeatureKey {
    CharmPage,
    StoreOrb,
    RefillBelt,
    SnapshotBelt,
}

impl FeatureKey {
    pub const ALL: [Self; 4] = [Self::CharmPage, Self::StoreOrb, Self::RefillBelt, Self::SnapshotBelt];

    pub fn id(self) -> &'static str {
        match self {
            Self::CharmPage => "charm-inventory",
            Self::StoreOrb => "store-in-orb",
            Self::RefillBelt => "refill-belt",
            Self::SnapshotBelt => "snapshot-belt",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::CharmPage => "Charm Inventory",
            Self::StoreOrb => "Store in Rerolling Orb",
            Self::RefillBelt => "Refill Belt",
            Self::SnapshotBelt => "Snapshot Belt Columns",
        }
    }

    fn on(self, settings: &GameSettings) -> bool {
        match self {
            Self::CharmPage => settings.charm_page.is_some(),
            Self::StoreOrb => settings.orb_store.is_some(),
            Self::RefillBelt | Self::SnapshotBelt => settings.belts.is_some(),
        }
    }

    /// The key the mod's or the player's files give it.
    fn default(self, settings: &GameSettings) -> Option<String> {
        let belt = |key: &str| {
            let general = settings.plugin("auto-belt-refill", "general")?;
            general.get(key)?.as_str().filter(|name| !name.is_empty()).map(str::to_owned)
        };
        match self {
            Self::CharmPage => None,
            Self::StoreOrb => super::orb_choices::hotkey(),
            Self::RefillBelt => belt("fill_key"),
            Self::SnapshotBelt => belt("snapshot_key"),
        }
    }

    /// The chat line that has the server do it. The charm page opens in the client.
    pub fn command(self) -> Option<String> {
        match self {
            Self::CharmPage => None,
            Self::StoreOrb => super::orb_choices::choices().map(|choices| format!("/store-orb {}", choices.0)),
            Self::RefillBelt => Some("/belt-fill".into()),
            Self::SnapshotBelt => Some("/belt-snapshot".into()),
        }
    }
}

/// The rows of the features that `settings` turn on.
pub fn declared(settings: &GameSettings) -> Option<ModKeybindSet> {
    let decls: Vec<_> = FeatureKey::ALL.into_iter().filter(|key| key.on(settings))
        .map(|key| KeybindDecl { id: key.id().into(), label: key.label().into(), default: key.default(settings), secondary_default: None })
        .collect();
    (!decls.is_empty()).then(|| ModKeybindSet { mod_id: OWNER.into(), decls, enabled: true })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_features_of_the_game_data_get_a_key() {
        assert!(declared(&GameSettings::VANILLA).is_none());
        let settings = GameSettings::parse([("charm-inv".to_owned(), "[charm-inv]\n".to_owned())].into()).unwrap().0;
        assert_eq!(declared(&settings).unwrap().decls[0].id, "charm-inventory");
        let belt = "[general]\nfill_key = \"F9\"\nsnapshot_key = \"\"\n";
        let settings = GameSettings::parse([("auto-belt-refill".to_owned(), belt.to_owned())].into()).unwrap().0;
        let keys = declared(&settings).unwrap().decls;
        assert_eq!(keys.iter().map(|key| (key.id.as_str(), key.default.as_deref())).collect::<Vec<_>>(), [("refill-belt", Some("F9")), ("snapshot-belt", None)]);
    }

    #[test]
    fn the_server_knows_the_commands() {
        for key in FeatureKey::ALL {
            let Some(command) = key.command() else { continue };
            assert!(crate::wire::chat_input::server_command(&command).is_some(), "{command}");
        }
    }
}
