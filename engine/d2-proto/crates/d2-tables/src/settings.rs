//! The settings a D2RLoader mod ships, read from its own `d2rloader/config/*.toml` files. The server and the client
//! read the same files, so a changed setting needs no change to the engine.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    ptr,
    sync::{Mutex, MutexGuard, atomic::{AtomicPtr, Ordering}},
};

pub use toml::{Table, Value};

use crate::{DataProfile, GoldLimits};

/// The file of D2RLoader itself. Every other file belongs to one plugin.
pub(crate) const LOADER_FILE: &str = "d2rloader";
/// Plugin files start with their author's name, which the settings leave out.
pub(crate) const AUTHOR: &str = "celestialrayone.";

/// Which release of the game a rule follows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Release {
    R31,
    R32,
}

/// `[d2rcore.game_rules]`.
#[derive(Clone, Debug, PartialEq)]
pub struct RuleSettings {
    /// The lowest and the highest chance to hit, in percent.
    pub hit_chance: (i32, i32),
    /// The part of the block chance that stays while running, in percent. 33 divides the chance by three.
    pub running_block: i32,
    /// The part of the defense that stays while running, in percent. 0 skips the hit roll.
    pub running_defense: i32,
    /// The highest chance of Avoid, Dodge and Evade, in percent.
    pub avoid_max: i32,
    pub dodge_max: i32,
    pub evade_max: i32,
    /// The most items one treasure class roll drops.
    pub drop_cap: i32,
    /// Diminishing factors of magic find for unique, set and rare rolls. 0: magic find counts in full.
    pub magic_find_factors: [i32; 3],
    /// The highest number `/players` takes.
    pub players_max: i32,
    /// The most players that count for monster life and experience. 0: no other limit than the game's.
    pub monster_life_players_max: i32,
    pub monster_experience_players_max: i32,
    pub monster_density: i32,
    pub unique_pack_count: i32,
    pub baal_wave_delay: i32,
    pub gamble_offers: i32,
    pub aura_enchanted: Release,
    pub bind_demon_curse: Release,
    /// A percent stat of an item works although the item has no base value of the stat it raises.
    pub item_percent_stat_fix: bool,
    /// The most sockets Larzuk adds to a magic item.
    pub larzuk_magic_sockets: i32,
    /// Percent of the gold lost at death. `None`: one percent for each level, at most 20.
    pub death_gold_loss: Option<i32>,
}

/// What the automap lists in its corner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AutomapSettings {
    pub area: bool,
    pub version: bool,
    pub difficulty: bool,
    pub address: bool,
    pub game_type: bool,
    pub game_id: bool,
    pub mod_name: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ItemSettings {
    /// Socket counts in the names of items on the ground.
    pub ground_sockets: bool,
    /// The most labels of items on the ground at once.
    pub ground_labels: usize,
    pub item_levels: bool,
    /// The possible rolls of an item's stats: while Ctrl is held, or always.
    pub stat_ranges: bool,
    pub stat_ranges_always: bool,
    /// The most sockets an item can have, in its description.
    pub maximum_sockets: bool,
    /// Drops of a monster on blocked ground land on the nearest walkable tile.
    pub relocate_blocked_drops: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlayerSettings {
    /// Alt + click on the stat or skill points resets them.
    pub respec: bool,
    /// The old mercenary's equipment drops when a new one is hired.
    pub drop_mercenary_equipment: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StashSettings {
    pub extra_shared_tabs: usize,
    /// The largest stack of a material in the advanced stash.
    pub materials: u32,
    /// Payments use shared gold once the carried and the personal gold run out.
    pub shared_gold_pays: bool,
}

impl StashSettings {
    /// The most a material stack can be set to hold. D2RLoader stops at 255, the most its 8-bit stack size stores.
    pub const MAX_MATERIALS: i32 = 1_000_000;
}

/// Gold goes to a hero who comes near it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GoldPickup {
    /// Percent of the largest pickup range, 50 subtiles. The game's own range of 4 is 8 percent.
    pub range: i32,
    /// Also while the hero stands still or casts.
    pub stationary: bool,
    /// Waits before a hero who stands still picks up gold that just dropped, and any other gold.
    pub just_dropped_delay_ms: u64,
    pub delay_ms: u64,
    pub retry_ms: u64,
}

impl GoldPickup {
    /// The game's own pickup reach, in subtiles.
    pub const GAME_REACH: i32 = 4;

    /// The pickup reach in subtiles, never less than the game's own.
    pub fn reach(self) -> i32 {
        (self.range / 2).max(Self::GAME_REACH)
    }
}

/// Stats a formula reads from what the unit does right now. -1: the mod has no such stat.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FormulaStats {
    /// The animation mode of the unit.
    pub mode: i32,
    /// The skill whose animation sequence runs, 0 outside a sequence.
    pub sequence_skill: i32,
}

impl FormulaStats {
    const NONE: Self = Self { mode: -1, sequence_skill: -1 };
}

/// The name mods already use for this.
pub const NO_CHEATS: &str = ".DISABLE_DEBUG";

/// Every setting the engine uses.
#[derive(Clone, Debug, PartialEq)]
pub struct GameSettings {
    pub gold: GoldLimits,
    pub rules: RuleSettings,
    pub automap: AutomapSettings,
    pub items: ItemSettings,
    pub player: PlayerSettings,
    pub stash: StashSettings,
    /// Life, level, auras and resistances on the monster health bar.
    pub monster_hud: bool,
    /// The in-game console, and the cheats it can turn on in an own game.
    pub console: bool,
    /// False: the mod forbids cheats and debug tools with an empty file [`NO_CHEATS`] in its folder.
    pub cheats: bool,
    pub logs: crate::logs::Logs,
    /// The language of the texts a mod asks for, as `deDE`.
    pub language: Option<String>,
    pub gold_pickup: Option<GoldPickup>,
    pub formula_stats: FormulaStats,
    /// Items that need a perk (ESR).
    pub unusable_items: Option<crate::unusable_items::UnusableItems>,
    pub craft_perks: Option<crate::craft_perks::CraftPerks>,
    /// How crossbows fire.
    pub crossbow: Option<crate::crossbow::CrossbowRules>,
    /// How belts share and refill their columns.
    pub belts: Option<crate::belts::BeltRules>,
    /// How the Chronicle fills and marks drops.
    pub chronicle: Option<crate::chronicle_tracker::Tracker>,
    /// What the Rerolling Orb key takes.
    pub orb_store: Option<crate::orb_store::OrbStore>,
    /// The page of its own for charms.
    pub charm_page: Option<crate::charm_page::CharmPage>,
    /// What stacked materials turn into.
    pub conversions: Option<crate::conversions::Conversions>,
    pub socket_perks: Option<crate::socket_perks::SocketPerks>,
    pub dig_perks: Option<crate::dig_perks::DigPerks>,
    /// Plugin files by name without the author.
    plugins: BTreeMap<String, Table>,
}

const VANILLA_RULES: RuleSettings = RuleSettings {
    hit_chance: (5, 95),
    running_block: 33,
    running_defense: 0,
    avoid_max: 100,
    dodge_max: 100,
    evade_max: 100,
    drop_cap: 6,
    magic_find_factors: [250, 500, 600],
    players_max: 8,
    monster_life_players_max: 0,
    monster_experience_players_max: 0,
    monster_density: 100,
    unique_pack_count: 100,
    baal_wave_delay: 250,
    gamble_offers: 14,
    aura_enchanted: Release::R32,
    bind_demon_curse: Release::R32,
    item_percent_stat_fix: false,
    larzuk_magic_sockets: 2,
    death_gold_loss: None,
};

const VANILLA_ITEMS: ItemSettings = ItemSettings {
    ground_sockets: false,
    ground_labels: 32,
    item_levels: false,
    stat_ranges: false,
    stat_ranges_always: false,
    maximum_sockets: false,
    relocate_blocked_drops: false,
};

const VANILLA_AUTOMAP: AutomapSettings =
    AutomapSettings { area: true, version: false, difficulty: true, address: false, game_type: false, game_id: false, mod_name: false };

const VANILLA_STASH: StashSettings = StashSettings { extra_shared_tabs: 0, materials: 99, shared_gold_pays: false };

impl GameSettings {
    /// The game without D2RLoader.
    pub const VANILLA: Self = Self {
        gold: GoldLimits::VANILLA,
        rules: VANILLA_RULES,
        automap: VANILLA_AUTOMAP,
        items: VANILLA_ITEMS,
        player: PlayerSettings { respec: false, drop_mercenary_equipment: false },
        stash: VANILLA_STASH,
        monster_hud: false,
        console: false,
        cheats: true,
        logs: crate::logs::Logs::NONE,
        language: None,
        gold_pickup: None,
        formula_stats: FormulaStats::NONE,
        unusable_items: None,
        craft_perks: None,
        crossbow: None,
        belts: None,
        chronicle: None,
        orb_store: None,
        charm_page: None,
        conversions: None,
        socket_perks: None,
        dig_perks: None,
        plugins: BTreeMap::new(),
    };

    /// D2RLoader with a mod that ships no settings: the defaults of D2RLoader 1.4.2.
    pub const D2RLOADER: Self = Self {
        rules: RuleSettings { item_percent_stat_fix: true, ..VANILLA_RULES },
        items: ItemSettings {
            stat_ranges: true,
            maximum_sockets: true,
            relocate_blocked_drops: true,
            ..VANILLA_ITEMS
        },
        player: PlayerSettings { respec: false, drop_mercenary_equipment: true },
        gold: GoldLimits::VANILLA,
        automap: AutomapSettings { address: true, game_id: true, mod_name: true, ..VANILLA_AUTOMAP },
        stash: StashSettings { shared_gold_pays: true, ..VANILLA_STASH },
        monster_hud: false,
        console: true,
        cheats: true,
        logs: crate::logs::Logs::NONE,
        language: None,
        gold_pickup: None,
        formula_stats: FormulaStats::NONE,
        unusable_items: None,
        craft_perks: None,
        crossbow: None,
        belts: None,
        chronicle: None,
        orb_store: None,
        charm_page: None,
        conversions: None,
        socket_perks: None,
        dig_perks: None,
        plugins: BTreeMap::new(),
    };

    /// Read `<package>/d2rloader/config`. The list names each value that is not usable, whose default then counts.
    pub fn read(package: &Path) -> Result<Option<(Self, Vec<String>)>, String> {
        let read = read_packages(&[Package { name: String::new(), dir: package.to_owned() }])?;
        Ok(read.map(|(installed, problems)| (installed.settings, problems)))
    }

    /// The tables of `<package>/d2rloader/config` by file. `None`: the package has no such folder.
    fn files(package: &Path) -> Result<Option<BTreeMap<String, Table>>, String> {
        let dir = config_dir(package);
        let entries = match std::fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(format!("{}: {e}", dir.display())),
        };
        let mut files = BTreeMap::new();
        for entry in entries {
            let path = entry.map_err(|e| format!("{}: {e}", dir.display()))?.path();
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else { continue };
            if path.extension().is_none_or(|e| !e.eq_ignore_ascii_case("toml")) {
                continue;
            }
            let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            let name = stem.strip_prefix(AUTHOR).unwrap_or(stem);
            files.insert(name.to_owned(), table_of(name, &text)?);
        }
        Ok(Some(files))
    }

    /// What this game fixes itself, whatever the files say.
    fn decide(&mut self) {
        self.rules.drop_cap = 1000;
        self.rules.larzuk_magic_sockets = VANILLA_RULES.larzuk_magic_sockets;
        self.automap.mod_name = false;
        self.items.item_levels = false;
        self.items.maximum_sockets = false;
    }

    /// Whether learning or losing this stat changes what [`Self::perks`] gives.
    pub fn is_item_perk(&self, stat: u16) -> bool {
        self.perks(|id| i32::from(id == stat)) != 0
    }

    /// The perks a character has that change items, sixteen bits each: those that allow one, for crafting, for
    /// sockets, for finds. `own` is its own value of a stat, without items.
    pub fn perks(&self, own: impl Fn(u16) -> i32) -> u64 {
        let items = self.unusable_items.as_ref().map_or(0, |rules| rules.perks(&own));
        let craft = self.craft_perks.as_ref().map_or(0, |rules| rules.learned(&own));
        let sockets = self.socket_perks.as_ref().map_or(0, |rules| rules.learned(&own));
        let finds = self.dig_perks.as_ref().map_or(0, |rules| rules.learned(&own));
        u64::from(items) | u64::from(craft) << 16 | u64::from(sockets) << 32 | u64::from(finds) << 48
    }

    /// The settings of files by name (without `.toml` and the author).
    pub fn parse(files: BTreeMap<String, String>) -> Result<(Self, Vec<String>), String> {
        let tables = files.into_iter().map(|(name, text)| table_of(&name, &text).map(|table| (name, table)));
        Ok(Self::of_tables(tables.collect::<Result<_, _>>()?))
    }

    fn of_tables(mut plugins: BTreeMap<String, Table>) -> (Self, Vec<String>) {
        let core = plugins.remove(LOADER_FILE).unwrap_or_default();
        let mut settings = Self::D2RLOADER;
        settings.plugins = plugins;
        settings.craft_perks = settings.plugin("blacksmith", "").and_then(crate::craft_perks::CraftPerks::read);
        settings.socket_perks = crate::socket_perks::SocketPerks::read(settings.plugin("jeweler", ""), settings.plugin("archaeology", ""));
        settings.crossbow = crate::crossbow::read(&settings);
        settings.belts = crate::belts::read(&settings);
        settings.chronicle = crate::chronicle_tracker::read(&settings);
        settings.orb_store = crate::orb_store::read(&settings);
        settings.charm_page = crate::charm_page::read(&settings, None);
        settings.conversions = settings.plugin("material-upgrade", "").and_then(crate::conversions::Conversions::read);
        settings.dig_perks = crate::dig_perks::DigPerks::read(settings.plugin("archaeology", ""));
        settings.unusable_items = settings.plugin("unusable-items", "").map(crate::unusable_items::UnusableItems::read);
        let mut problems = Vec::new();
        settings.apply_core(&mut Section { file: LOADER_FILE, name: "", table: &core, problems: &mut problems });
        settings.apply_plugins(&mut problems);
        (settings, problems)
    }

    fn apply_core(&mut self, file: &mut Section<'_>) {
        let none = Table::new();
        let core = file.table.get("d2rcore").and_then(Value::as_table).unwrap_or(&none);
        let mut section = |name: &'static str, apply: &mut dyn FnMut(&mut Section<'_>)| {
            let table = core.get(name).and_then(Value::as_table).unwrap_or(&none);
            apply(&mut Section { file: LOADER_FILE, name, table, problems: file.problems });
        };
        section("game_rules", &mut |s| {
            let r = &mut self.rules;
            s.int("hit_chance_min_percent", 0..=100, &mut r.hit_chance.0);
            s.int("hit_chance_max_percent", 0..=100, &mut r.hit_chance.1);
            s.int("running_block_percent", 0..=100, &mut r.running_block);
            s.int("running_defense_percent", 0..=100, &mut r.running_defense);
            s.int("avoid_chance_max_percent", 0..=100, &mut r.avoid_max);
            s.int("dodge_chance_max_percent", 0..=100, &mut r.dodge_max);
            s.int("evade_chance_max_percent", 0..=100, &mut r.evade_max);
            s.int("monster_drop_item_cap", 1..=99, &mut r.drop_cap);
            for (key, factor) in ["magic_find_unique_factor", "magic_find_set_factor", "magic_find_rare_factor"]
                .into_iter()
                .zip(&mut r.magic_find_factors)
            {
                s.int(key, 0..=i32::MAX, factor);
            }
            s.int("players_command_max", 1..=8, &mut r.players_max);
            s.int("monster_life_players_max", 0..=i32::MAX, &mut r.monster_life_players_max);
            s.int("monster_experience_players_max", 0..=i32::MAX, &mut r.monster_experience_players_max);
            s.int("monster_density_percent", 0..=1000, &mut r.monster_density);
            s.int("unique_pack_count_percent", 0..=1000, &mut r.unique_pack_count);
            s.int("baal_wave_delay_frames", 0..=32767, &mut r.baal_wave_delay);
            s.int("gamble_offer_max", 1..=100, &mut r.gamble_offers);
            s.release("aura_enchanted_selection", &mut r.aura_enchanted);
            s.release("bind_demon_curse_selection", &mut r.bind_demon_curse);
            s.bool("item_percent_stat_fix", &mut r.item_percent_stat_fix);
            s.int("larzuk_magic_socket_cap", 1..=4, &mut r.larzuk_magic_sockets);
            let mut loss = -1;
            s.int("death_gold_loss_percent", -1..=100, &mut loss);
            r.death_gold_loss = (loss >= 0).then_some(loss);
            s.int("shared_stash_gold_per_tab", 1..=i32::MAX, &mut self.gold.shared_tab);
            // 0 keeps the game's own limit.
            let mut gold = 0;
            s.int("carried_gold_limit", 0..=i32::MAX, &mut gold);
            if gold != 0 {
                self.gold.per_level = gold;
            }
            gold = 0;
            s.int("personal_stash_gold_limit", 0..=i32::MAX, &mut gold);
            if gold != 0 {
                self.gold.stash = gold;
            }
        });
        section("automap", &mut |s| {
            let a = &mut self.automap;
            s.bool("show_area_name", &mut a.area);
            s.bool("show_game_version", &mut a.version);
            s.bool("show_game_difficulty", &mut a.difficulty);
            s.bool("show_game_ip_address", &mut a.address);
            s.bool("show_game_type_expansion", &mut a.game_type);
            s.bool("show_game_id", &mut a.game_id);
            s.bool("show_current_mod", &mut a.mod_name);
        });
        section("items", &mut |s| {
            let i = &mut self.items;
            s.bool("show_ground_sockets", &mut i.ground_sockets);
            let mut labels = i.ground_labels as i32;
            s.int("floor_item_display_limit", 1..=128, &mut labels);
            i.ground_labels = labels as usize;
            s.bool("display_item_levels", &mut i.item_levels);
            s.bool("item_stat_ranges", &mut i.stat_ranges);
            s.bool("item_stat_ranges_always", &mut i.stat_ranges_always);
            s.bool("maximum_sockets", &mut i.maximum_sockets);
            s.bool("relocate_blocked_monster_drops", &mut i.relocate_blocked_drops);
        });
        section("player", &mut |s| {
            s.bool("enable_respec", &mut self.player.respec);
            s.bool("drop_mercenary_equipment_on_hire", &mut self.player.drop_mercenary_equipment);
        });
        section("stash", &mut |s| {
            let (mut tabs, mut materials) = (self.stash.extra_shared_tabs as i32, self.stash.materials as i32);
            s.int("add_shared_tabs", 0..=995, &mut tabs);
            s.int("set_materials_limit", 1..=StashSettings::MAX_MATERIALS, &mut materials);
            (self.stash.extra_shared_tabs, self.stash.materials) = (tabs as usize, materials as u32);
            s.bool("use_shared_gold_for_payments", &mut self.stash.shared_gold_pays);
        });
        section("gold", &mut |s| {
            let (mut on, mut stationary) = (false, true);
            let (mut range, mut dropped, mut delay, mut retry) = (100, 150, 50, 150);
            s.bool("enabled", &mut on);
            s.int("pickup_range_percent", 1..=100, &mut range);
            s.bool("stationary_pickup", &mut stationary);
            s.int("stationary_just_dropped_delay_ms", 0..=2000, &mut dropped);
            s.int("stationary_default_delay_ms", 0..=2000, &mut delay);
            s.int("direct_pickup_retry_cooldown_ms", 25..=2000, &mut retry);
            self.gold_pickup = on.then_some(GoldPickup {
                range,
                stationary,
                just_dropped_delay_ms: dropped as u64,
                delay_ms: delay as u64,
                retry_ms: retry as u64,
            });
        });
        section("monster_hud", &mut |s| s.bool("enabled", &mut self.monster_hud));
        let developer = file.table.get("d2rloader").and_then(|t| t.get("developer")).and_then(Value::as_table).unwrap_or(&none);
        Section { file: LOADER_FILE, name: "developer", table: developer, problems: file.problems }.bool("enable_console", &mut self.console);
        let (logs, wrong) = crate::logs::Logs::read(developer.get("logs").and_then(Value::as_table).unwrap_or(&none));
        self.logs = logs;
        file.problems.extend(wrong);
        let language = file.table.get("d2rloader").and_then(|t| t.get("text_locale")).and_then(Value::as_str);
        self.language = language.filter(|l| !l.is_empty()).map(str::to_owned);
    }

    /// Plugins that set the same limits as D2RLoader have the last word.
    fn apply_plugins(&mut self, problems: &mut Vec<String>) {
        let none = Table::new();
        let table = |file: &str, name: &str| {
            let table = self.plugins.get(file).and_then(|t| if name.is_empty() { Some(t) } else { t.get(name)?.as_table() });
            table.filter(|t| t.get("enabled").and_then(Value::as_bool) != Some(false))
        };
        if let Some(t) = table("gold-capacities", "gold-capacities") {
            let mut s = Section { file: "gold-capacities", name: "gold-capacities", table: t, problems };
            s.int("gold_per_level", 1..=16_909_320, &mut self.gold.per_level);
            let mut stash = self.gold.stash;
            s.int("stash_gold", 1..=i32::MAX, &mut stash);
            (self.gold.stash, self.gold.shared_tab) = (stash, stash);
        }
        if let Some(t) = table("monster-drop-cap", "monster-drop-cap") {
            Section { file: "monster-drop-cap", name: "monster-drop-cap", table: t, problems }.int("drop_cap", 1..=99, &mut self.rules.drop_cap);
        }
        for (file, stat) in [("playermode-stat", &mut self.formula_stats.mode), ("sequence-skill-stat", &mut self.formula_stats.sequence_skill)] {
            if let Some(t) = table(file, file) {
                Section { file, name: file, table: t, problems }.int("stat_id", -1..=32767, stat);
            }
        }
        if let Some(t) = table("dodge-avoid-evade-cap", "dodge_avoid_evade_cap") {
            let mut s = Section { file: "dodge-avoid-evade-cap", name: "dodge_avoid_evade_cap", table: t, problems };
            let mut all = 75;
            s.int("cap_percent", 0..=100, &mut all);
            for (key, cap) in [
                ("avoid_cap_percent", &mut self.rules.avoid_max),
                ("dodge_cap_percent", &mut self.rules.dodge_max),
                ("evade_cap_percent", &mut self.rules.evade_max),
            ] {
                let mut own = -1;
                s.int(key, -1..=100, &mut own);
                *cap = if own < 0 { all } else { own };
            }
        }
        let pickup = table("gold-pickup-range", "auto-gold-pickup").unwrap_or(&none);
        if !pickup.is_empty() {
            let mut s = Section { file: "gold-pickup-range", name: "auto-gold-pickup", table: pickup, problems };
            let (mut range, mut dropped, mut delay, mut retry) = (15, 15, 5, 25);
            s.int("range-percent", 1..=100, &mut range);
            s.int("stationary-just-dropped-delay-ms", 0..=60_000, &mut dropped);
            s.int("stationary-default-delay-ms", 0..=60_000, &mut delay);
            s.int("direct-pickup-retry-cooldown-ms", 0..=60_000, &mut retry);
            self.gold_pickup = Some(GoldPickup {
                range,
                stationary: true,
                just_dropped_delay_ms: dropped as u64,
                delay_ms: delay as u64,
                retry_ms: retry as u64,
            });
        }
    }

    /// The number `key` of a plugin's table. `None` when the plugin is off, or its file has no such number.
    pub fn plugin_int(&self, plugin: &str, section: &str, key: &str) -> Option<i64> {
        self.plugin(plugin, section)?.get(key)?.as_integer()
    }

    /// The table `section` of the plugin file `plugin`, or the whole file for an empty name. `None` when the mod has
    /// no such file or turns it off with `enabled = false`.
    pub fn plugin(&self, plugin: &str, section: &str) -> Option<&Table> {
        let file = self.plugins.get(plugin)?;
        let table = if section.is_empty() { file } else { file.get(section)?.as_table()? };
        let off = |t: &Table| t.get("enabled").and_then(Value::as_bool) == Some(false);
        (!off(file) && !off(table)).then_some(table)
    }
}

/// One table of a settings file.
struct Section<'a> {
    file: &'a str,
    name: &'a str,
    table: &'a Table,
    problems: &'a mut Vec<String>,
}

impl Section<'_> {
    fn refuse(&mut self, key: &str, value: &Value, wanted: &str) {
        self.problems.push(format!("{}.toml [{}] {key} = {value}: {wanted}", self.file, self.name));
    }

    fn int(&mut self, key: &str, range: std::ops::RangeInclusive<i32>, out: &mut i32) {
        let Some(value) = self.table.get(key) else { return };
        match value.as_integer().and_then(|v| i32::try_from(v).ok()).filter(|v| range.contains(v)) {
            Some(v) => *out = v,
            None => self.refuse(key, value, &format!("not a number from {} to {}", range.start(), range.end())),
        }
    }

    fn bool(&mut self, key: &str, out: &mut bool) {
        let Some(value) = self.table.get(key) else { return };
        match value.as_bool() {
            Some(v) => *out = v,
            None => self.refuse(key, value, "not true or false"),
        }
    }

    fn release(&mut self, key: &str, out: &mut Release) {
        let Some(value) = self.table.get(key) else { return };
        match value.as_str() {
            Some("3.1") => *out = Release::R31,
            Some("3.2") => *out = Release::R32,
            _ => self.refuse(key, value, "not \"3.1\" or \"3.2\""),
        }
    }
}

fn table_of(name: &str, text: &str) -> Result<Table, String> {
    text.strip_prefix('\u{feff}').unwrap_or(text).parse().map_err(|e| format!("{name}.toml: {e}"))
}

/// Where a mod keeps its settings.
pub fn config_dir(package: &Path) -> PathBuf {
    package.join("d2rloader").join("config")
}

/// `suppress_global_extensions`: the mod plays without the mods it does not name as its own.
pub fn plays_alone(package: &Path) -> bool {
    let files = GameSettings::files(package).ok().flatten().unwrap_or_default();
    let advanced = files.get(LOADER_FILE).and_then(|file| file.get("d2rloader")?.get("advanced")?.get("suppress_global_extensions"));
    advanced.and_then(Value::as_bool) == Some(true)
}

/// An enabled mod.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Package {
    pub name: String,
    pub dir: PathBuf,
}

/// The settings in force, and those after each mod that brings some, to tell who decided what.
#[derive(Clone, Debug)]
pub(crate) struct Installed {
    pub settings: GameSettings,
    pub after: Vec<(String, GameSettings)>,
}

/// Adds the keys of `more`, whose values win.
fn merge(into: &mut Table, more: Table) {
    for (key, value) in more {
        match (into.get_mut(&key), value) {
            (Some(Value::Table(old)), Value::Table(new)) => merge(old, new),
            (_, value) => {
                into.insert(key, value);
            }
        }
    }
}

/// The settings of several mods, the last with the last word. `None`: no mod brings any.
fn read_packages(packages: &[Package]) -> Result<Option<(Installed, Vec<String>)>, String> {
    let (mut files, mut charms, mut cheats) = (BTreeMap::<String, Table>::new(), None, true);
    let (mut after, mut problems) = (Vec::new(), Vec::new());
    for package in packages {
        let Some(own) = GameSettings::files(&package.dir)? else { continue };
        for (name, table) in own {
            merge(files.entry(name).or_default(), table);
        }
        charms = std::fs::read_to_string(package.dir.join(crate::charm_page::TABLE)).ok().or(charms);
        cheats &= !package.dir.join(NO_CHEATS).exists();
        let (mut settings, wrong) = GameSettings::of_tables(files.clone());
        settings.charm_page = crate::charm_page::read(&settings, charms.as_deref());
        settings.cheats = cheats;
        settings.decide();
        problems = wrong;
        after.push((package.name.clone(), settings));
    }
    Ok(after.last().cloned().map(|(_, settings)| (Installed { settings, after }, problems)))
}

/// Never freed: settings are read everywhere and change only when a player edits a file.
static INSTALLED: AtomicPtr<Installed> = AtomicPtr::new(ptr::null_mut());
static CHANGE: Mutex<()> = Mutex::new(());

fn changing() -> MutexGuard<'static, ()> {
    CHANGE.lock().unwrap_or_else(|e| e.into_inner())
}

pub(crate) fn whole() -> Option<&'static Installed> {
    let installed = INSTALLED.load(Ordering::Acquire);
    // SAFETY: null, or a leaked box that nothing changes.
    unsafe { installed.as_ref() }
}

fn put(new: Installed) {
    INSTALLED.store(Box::leak(Box::new(new)), Ordering::Release);
}

pub(crate) fn installed() -> Option<&'static GameSettings> {
    whole().map(|installed| &installed.settings)
}

/// Make `settings` those of [`DataProfile::D2rLoader`] for the rest of the process. The first call wins; a later one
/// with other settings is an error.
pub fn install(settings: GameSettings) -> Result<(), String> {
    install_whole(Installed { settings, after: Vec::new() })
}

fn install_whole(new: Installed) -> Result<(), String> {
    let _changing = changing();
    match installed() {
        None => put(new),
        Some(old) if *old == new.settings => {}
        Some(_) => return Err("the mod settings changed while the game runs; restart it".to_owned()),
    }
    Ok(())
}

/// Reads and installs the settings of the enabled mods, given in load order. Returns the values that are not usable.
pub fn install_packages(packages: &[Package]) -> Result<Vec<String>, String> {
    match read_packages(packages)? {
        Some((new, problems)) => install_whole(new).map(|()| problems),
        None => Ok(Vec::new()),
    }
}

/// [`install_packages`] for one mod.
pub fn install_from(package: &Path) -> Result<Vec<String>, String> {
    let name = package.file_name().unwrap_or_default().to_string_lossy().into_owned();
    install_packages(&[Package { name, dir: package.to_owned() }])
}

/// What reading the files again changed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Reread {
    /// Rules with their old and new values.
    pub changes: Vec<crate::decided::Decision>,
    /// Other settings changed too. They count from the next start.
    pub later: bool,
    /// Values that are not usable.
    pub problems: Vec<String>,
}

impl GameSettings {
    /// These settings with everything of `new` that nothing keeps a copy of.
    fn with_live(&self, new: &Self) -> Self {
        let mut now = self.clone();
        now.rules = RuleSettings {
            monster_density: self.rules.monster_density,
            unique_pack_count: self.rules.unique_pack_count,
            aura_enchanted: self.rules.aura_enchanted,
            bind_demon_curse: self.rules.bind_demon_curse,
            item_percent_stat_fix: self.rules.item_percent_stat_fix,
            ..new.rules.clone()
        };
        now.stash.shared_gold_pays = new.stash.shared_gold_pays;
        (now.automap, now.items, now.player) = (new.automap, new.items, new.player);
        (now.monster_hud, now.console, now.cheats) = (new.monster_hud, new.console, new.cheats);
        now.gold_pickup = new.gold_pickup;
        now
    }
}

/// Reads the files again and lets what can change while the game runs count at once. `seen`: what the files said last.
fn reread(packages: &[Package], seen: &mut GameSettings) -> Result<Option<Reread>, String> {
    let Some((new, problems)) = read_packages(packages)? else { return Ok(None) };
    if *seen == new.settings {
        return Ok(None);
    }
    let _changing = changing();
    let Some(old) = installed() else { return Ok(None) };
    let settings = old.with_live(&new.settings);
    let changes = settings.changes_from(old);
    let later = settings != new.settings;
    *seen = new.settings;
    put(Installed { settings, after: new.after });
    Ok(Some(Reread { changes, later, problems }))
}

/// Looks at the files every two seconds for the rest of the process and tells what changed. The error is that of a
/// file nobody can read, whose old settings stay.
pub fn watch(packages: Vec<Package>, tell: impl Fn(Result<Reread, String>) + Send + 'static) {
    let Some(mut seen) = installed().cloned() else { return };
    let look = move || {
        let mut stamp = stamp(&packages);
        loop {
            std::thread::sleep(std::time::Duration::from_secs(2));
            let now = self::stamp(&packages);
            if now == stamp {
                continue;
            }
            stamp = now;
            match reread(&packages, &mut seen) {
                Ok(None) => {}
                Ok(Some(read)) => tell(Ok(read)),
                Err(why) => tell(Err(why)),
            }
        }
    };
    if let Err(e) = std::thread::Builder::new().name("mod settings".into()).spawn(look) {
        eprintln!("mod settings: they are not read again: {e}");
    }
}

/// Changes when a settings file does.
fn stamp(packages: &[Package]) -> Vec<(PathBuf, u64, Option<std::time::SystemTime>)> {
    let entries = packages.iter().filter_map(|package| std::fs::read_dir(config_dir(&package.dir)).ok()).flatten().flatten();
    let files = entries.filter_map(|entry| entry.metadata().ok().map(|m| (entry.path(), m.len(), m.modified().ok())));
    files.chain(packages.iter().map(|package| (package.dir.join(NO_CHEATS), u64::from(package.dir.join(NO_CHEATS).exists()), None))).collect()
}

impl DataProfile {
    /// The mod's settings under D2RLoader, and the plain game's under any other profile.
    pub fn settings(self) -> &'static GameSettings {
        static VANILLA: GameSettings = GameSettings::VANILLA;
        static LOADER: GameSettings = GameSettings::D2RLOADER;
        if self.is_d2rloader() { installed().unwrap_or(&LOADER) } else { &VANILLA }
    }

    /// How much gold fits where.
    pub fn gold(self) -> GoldLimits {
        self.settings().gold
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(files: &[(&str, &str)]) -> (GameSettings, Vec<String>) {
        GameSettings::parse(files.iter().map(|&(n, t)| (n.to_owned(), t.to_owned())).collect()).unwrap()
    }

    #[test]
    fn a_mod_without_settings_gets_the_defaults_of_d2rloader() {
        let (settings, problems) = parse(&[]);
        assert_eq!((settings, problems), (GameSettings::D2RLOADER, vec![]));
        assert_eq!(GameSettings::read(Path::new("no such mod")), Ok(None));
    }

    #[test]
    fn a_marker_file_of_the_mod_forbids_cheats() {
        let package = std::env::temp_dir().join(format!("d2-tables-cheats-{}", std::process::id()));
        std::fs::create_dir_all(package.join("d2rloader").join("config")).unwrap();
        let cheats = || GameSettings::read(&package).unwrap().unwrap().0.cheats;
        assert!(cheats());
        std::fs::write(package.join(NO_CHEATS), "").unwrap();
        assert!(!cheats());
        std::fs::remove_dir_all(&package).unwrap();
    }

    #[test]
    fn mods_are_read_in_order_and_again_when_a_file_changes() {
        let root = std::env::temp_dir().join(format!("d2-two-mods-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let write = |name: &str, text: &str| {
            let dir = config_dir(&root.join(name));
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("d2rloader.toml"), text).unwrap();
        };
        write("big", "[d2rcore.game_rules]\nhit_chance_max_percent = 100\nplayers_command_max = 6\n");
        write("small", "[d2rcore.game_rules]\nhit_chance_max_percent = 90\n[d2rloader.advanced]\nsuppress_global_extensions = true\n");
        let packages = ["big", "small", "without settings"].map(|name| Package { name: name.into(), dir: root.join(name) });
        assert_eq!(packages.each_ref().map(|package| plays_alone(&package.dir)), [false, true, false]);

        // The first test that installs settings decides those of this process.
        assert_eq!(install_packages(&packages), Ok(Vec::new()));
        let rules = || &installed().unwrap().rules;
        assert_eq!((rules().hit_chance.1, rules().players_max), (90, 6));
        let by = |rule: &str| crate::decided::decisions().into_iter().find(|d| d.rule == rule).map(|d| d.by);
        assert_eq!(by("Highest chance to hit").unwrap(), ["big", "small"]);
        assert_eq!(by("Highest /players").unwrap(), ["big"]);

        let mut seen = installed().unwrap().clone();
        let before = stamp(&packages);
        assert_eq!(reread(&packages, &mut seen), Ok(None));
        write("small", "[d2rcore.game_rules]\nhit_chance_max_percent = 80\nmonster_density_percent = 300\n");
        assert_ne!(stamp(&packages), before);
        let read = reread(&packages, &mut seen).unwrap().unwrap();
        let changes: Vec<_> = read.changes.iter().map(|d| (d.rule, d.plain.as_str(), d.here.as_str())).collect();
        assert_eq!((changes, read.later), (vec![("Highest chance to hit", "90 %", "80 %")], true));
        assert_eq!((rules().hit_chance.1, rules().monster_density), (80, 100), "levels were made with the old density");
        assert_eq!(reread(&packages, &mut seen), Ok(None), "it is told once");
        write("small", "half written [");
        assert!(reread(&packages, &mut seen).unwrap_err().contains("d2rloader.toml"));
        assert_eq!(rules().hit_chance.1, 80);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn values_replace_defaults_and_unusable_ones_are_named() {
        let (s, problems) = parse(&[(
            "d2rloader",
            "[d2rcore.game_rules]\nhit_chance_min_percent = 0\nhit_chance_max_percent = 101\naura_enchanted_selection = '3.1'\n\
             death_gold_loss_percent = 0\ncarried_gold_limit = 0\npersonal_stash_gold_limit = 7\n\
             [d2rcore.items]\nfloor_item_display_limit = 128\nitem_stat_ranges = 'yes'\n",
        )]);
        assert_eq!((s.rules.hit_chance, s.rules.aura_enchanted, s.rules.death_gold_loss), ((0, 95), Release::R31, Some(0)));
        assert_eq!((s.gold.per_level, s.gold.stash, s.items.ground_labels, s.items.stat_ranges), (10_000, 7, 128, true));
        assert_eq!(problems.len(), 2, "{problems:?}");
        assert!(problems[0].contains("hit_chance_max_percent = 101"));
    }

    #[test]
    fn decided_values_win_over_the_files() {
        let (mut s, _) = parse(&[(
            "d2rloader",
            "[d2rcore.game_rules]\nmonster_drop_item_cap = 50\nlarzuk_magic_socket_cap = 4\n\
             [d2rcore.automap]\nshow_current_mod = true\n[d2rcore.items]\ndisplay_item_levels = true\nmaximum_sockets = true\n",
        )]);
        s.decide();
        assert_eq!((s.rules.drop_cap, s.rules.larzuk_magic_sockets), (1000, 2));
        assert!(!s.automap.mod_name && !s.items.item_levels && !s.items.maximum_sockets);
    }

    #[test]
    fn gold_pickup_follows_the_loader_and_its_plugin() {
        assert_eq!(parse(&[("d2rloader", "[d2rcore.gold]\npickup_range_percent = 50\n")]).0.gold_pickup, None);
        let loader = ("d2rloader", "[d2rcore.gold]\nenabled = true\nstationary_pickup = false\n");
        let gold = parse(&[loader]).0.gold_pickup.unwrap();
        assert_eq!((gold.reach(), gold.stationary, gold.just_dropped_delay_ms), (50, false, 150));
        let plugin = ("gold-pickup-range", "[auto-gold-pickup]\nrange-percent = 15\n");
        assert_eq!(parse(&[loader, plugin]).0.gold_pickup.unwrap().reach(), 7);
        let reach = |range| GoldPickup { range, ..gold }.reach();
        assert_eq!([1, 8, 9, 10].map(reach), [4, 4, 4, 5]);
    }

    #[test]
    fn plugins_override_the_loader_unless_they_are_off() {
        let loader = ("d2rloader", "[d2rcore.game_rules]\ncarried_gold_limit = 338933\nmonster_drop_item_cap = 20\n");
        let gold = "[gold-capacities]\nenabled = true\ngold_per_level = 1000000\nstash_gold = 2000000000\n";
        let evade = "[dodge_avoid_evade_cap]\ncap_percent = 60\nevade_cap_percent = 10\n";
        let (s, _) = parse(&[loader, ("gold-capacities", gold), ("dodge-avoid-evade-cap", evade)]);
        assert_eq!(s.gold, GoldLimits { per_level: 1_000_000, stash: 2_000_000_000, shared_tab: 2_000_000_000 });
        assert_eq!((s.rules.avoid_max, s.rules.dodge_max, s.rules.evade_max, s.rules.drop_cap), (60, 60, 10, 20));
        assert!(s.plugin("gold-capacities", "gold-capacities").is_some() && s.plugin("gold-capacities", "other").is_none());

        let (s, _) = parse(&[loader, ("gold-capacities", &gold.replace("true", "false"))]);
        assert_eq!((s.gold.per_level, s.gold.stash), (338_933, 2_500_000));
        assert!(s.plugin("gold-capacities", "gold-capacities").is_none());
    }
}
