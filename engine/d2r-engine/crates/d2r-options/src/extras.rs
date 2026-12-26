//! The Extras page: what a player chooses for themselves in a modded game. A mod sets the rules of the game in its own
//! settings files; these options change only what this player sees, types and keeps on this computer.
use crate::{Def, Kind};
use serde_json::json;

/// Option ids (permanent document keys).
pub mod ids {
    /// The lines beside the automap.
    pub const AUTOMAP_AREA: &str = "extras.automap_area";
    pub const AUTOMAP_DIFFICULTY: &str = "extras.automap_difficulty";
    pub const AUTOMAP_GAME_TYPE: &str = "extras.automap_game_type";
    pub const AUTOMAP_ADDRESS: &str = "extras.automap_address";
    pub const AUTOMAP_GAME_ID: &str = "extras.automap_game_id";
    pub const AUTOMAP_VERSION: &str = "extras.automap_version";
    /// The socket count in the label of an item on the ground.
    pub const GROUND_SOCKETS: &str = "extras.ground_sockets";
    /// When a description shows what an item could have rolled ([`super::ITEM_ROLLS`]).
    pub const ITEM_ROLLS: &str = "extras.item_rolls";
    /// The G key switches to the old graphics in a modded game too.
    pub const LEGACY_KEY: &str = "extras.legacy_key";
    /// The console opens with Ctrl and the key left of 1.
    pub const CONSOLE: &str = "extras.console";
    /// Which map an own game gets ([`super::MAPS`]).
    pub const MAPS: &str = "extras.maps";
    /// How many play sessions of each hero and shared stash are kept as backups. 0: none.
    pub const BACKUPS: &str = "extras.backups";
    /// The language of the texts ([`super::LANGUAGES`]). It counts from the next start on.
    pub const LANGUAGE: &str = "extras.language";
    /// Ask the router to let players in while a public game runs.
    pub const PORT_MAPPING: &str = "extras.port_mapping";
}

/// While Ctrl is held, always, never.
pub const ITEM_ROLLS: &[&str] = &["hold", "always", "off"];
/// The map of the difficulty played last, one map for each difficulty, a new map each game.
pub const MAPS: &[&str] = &["last", "each", "new"];
/// What the mod asks for, or one language.
pub const LANGUAGES: &[&str] = &["mod", "enUS", "deDE", "esES", "esMX", "frFR", "itIT", "jaJP", "koKR", "plPL", "ptBR", "ruRU", "zhCN", "zhTW"];
pub const BACKUPS_MAX: i64 = 500;

pub fn defs() -> Vec<Def> {
    let flag = |id, on: bool| Def { id, kind: Kind::Bool, default: json!(on), env: None };
    vec![
        flag(ids::AUTOMAP_AREA, true),
        flag(ids::AUTOMAP_DIFFICULTY, true),
        flag(ids::AUTOMAP_GAME_TYPE, false),
        flag(ids::AUTOMAP_ADDRESS, true),
        flag(ids::AUTOMAP_GAME_ID, true),
        flag(ids::AUTOMAP_VERSION, false),
        flag(ids::GROUND_SOCKETS, true),
        Def { id: ids::ITEM_ROLLS, kind: Kind::Word(ITEM_ROLLS), default: json!("hold"), env: None },
        flag(ids::LEGACY_KEY, false),
        flag(ids::CONSOLE, true),
        Def { id: ids::MAPS, kind: Kind::Word(MAPS), default: json!("last"), env: None },
        Def { id: ids::BACKUPS, kind: Kind::Int { min: 0, max: BACKUPS_MAX }, default: json!(10), env: None },
        flag(ids::PORT_MAPPING, true),
        Def { id: ids::LANGUAGE, kind: Kind::Word(LANGUAGES), default: json!("mod"), env: None },
    ]
}

/// A switch of the page, its default without an installed store.
pub fn on(id: &str) -> bool {
    crate::get_bool(id).unwrap_or_else(|| defs().iter().any(|d| d.id == id && d.default == json!(true)))
}

/// A word of the page, its default without an installed store.
pub fn word(id: &str) -> String {
    let default = || defs().into_iter().find(|d| d.id == id).and_then(|d| d.default.as_str().map(str::to_owned));
    crate::get_word(id).or_else(default).unwrap_or_default()
}
