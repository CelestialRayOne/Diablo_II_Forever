//! The installed game tables the protocol and save layouts read.
//!
//! - [`SaveTables`] and its columns ([`StatColumns`], [`BaseColumns`]): what a conditional layout looks up (the
//!   generated item and character stat layouts). A table loader implements it; no game data is embedded.
//! - [`calc`]: the formula cell compiler and bytecode evaluator for skill, missile and item formulas.
//! - [`table`]: a tab-separated .txt table.
//! - [`classic114`]: finds the classic 1.14d itemstatcost.txt in an installed classic game.
//! - [`environment`]: a digest of what the enabled mods decide, to compare a host's files with a guest's.
//! - [`fixed_rows`]: where a mod's tables hold the skills and missiles that have rules of their own.
//! - [`logs`]: what a mod asks to see in the logs.
//! - [`settings`]: the settings files a D2RLoader mod ships.
//! - [`txt_tables`]: [`SaveTables`] read from a directory of .txt tables (the D2R tables are .txt files).

pub mod calc;
pub mod classic114;
mod columns;
pub mod decided;
pub mod environment;
pub mod extra_pages;
pub mod fixed_rows;
pub mod logs;
pub mod profile;
pub mod ascendancies;
pub mod attack_rating;
pub mod belts;
pub mod charm_page;
pub mod chronicle_tracker;
pub mod conversions;
pub mod cooldown_sweeps;
pub mod craft_perks;
pub mod crossbow;
pub mod dig_perks;
pub mod socket_perks;
pub mod perks;
pub mod unusable_items;
pub mod orb_store;
pub mod store_key;
pub mod settings;
pub mod table;
pub mod txt_tables;

pub use columns::*;
pub use profile::{DataProfile, GoldLimits};
pub use settings::GameSettings;
pub use txt_tables::TxtSaveTables;
