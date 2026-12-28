//! What a mod's settings decide, as a list a player can read: each rule that differs from the plain game.
use crate::GameSettings;
use crate::settings::Release;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Decision {
    pub rule: &'static str,
    /// In the plain game.
    pub plain: String,
    pub here: String,
    /// The mods that decided it, the last with the last word. Empty: every such mod has it.
    pub by: Vec<String>,
}

type Rule = (&'static str, fn(&GameSettings) -> String);

fn on(value: bool) -> String {
    if value { "on" } else { "off" }.into()
}

fn percent(value: i32) -> String {
    format!("{value} %")
}

fn or_all(value: i32) -> String {
    if value == 0 { "all".into() } else { value.to_string() }
}

fn release(value: Release) -> String {
    match value {
        Release::R31 => "as in 3.1",
        Release::R32 => "as in 3.2",
    }
    .into()
}

const RULES: &[Rule] = &[
    ("Lowest chance to hit", |s| percent(s.rules.hit_chance.0)),
    ("Highest chance to hit", |s| percent(s.rules.hit_chance.1)),
    ("Block chance kept while running", |s| percent(s.rules.running_block)),
    ("Defense kept while running", |s| percent(s.rules.running_defense)),
    ("Highest chance to avoid", |s| percent(s.rules.avoid_max)),
    ("Highest chance to dodge", |s| percent(s.rules.dodge_max)),
    ("Highest chance to evade", |s| percent(s.rules.evade_max)),
    ("Items from one monster roll", |s| s.rules.drop_cap.to_string()),
    ("Magic find factor for uniques", |s| s.rules.magic_find_factors[0].to_string()),
    ("Magic find factor for sets", |s| s.rules.magic_find_factors[1].to_string()),
    ("Magic find factor for rares", |s| s.rules.magic_find_factors[2].to_string()),
    ("Highest /players", |s| s.rules.players_max.to_string()),
    ("Players counted for monster life", |s| or_all(s.rules.monster_life_players_max)),
    ("Players counted for experience", |s| or_all(s.rules.monster_experience_players_max)),
    ("Monster density", |s| percent(s.rules.monster_density)),
    ("Unique monster packs", |s| percent(s.rules.unique_pack_count)),
    ("Pause between Baal's waves, in frames", |s| s.rules.baal_wave_delay.to_string()),
    ("Gamble offers", |s| s.rules.gamble_offers.to_string()),
    ("Aura enchanted monsters", |s| release(s.rules.aura_enchanted)),
    ("Curses of Bind Demon", |s| release(s.rules.bind_demon_curse)),
    ("Percent stats work without a base value", |s| on(s.rules.item_percent_stat_fix)),
    ("Gold lost at death", |s| s.rules.death_gold_loss.map_or_else(|| "by level".into(), percent)),
    ("Carried gold for each level", |s| s.gold.per_level.to_string()),
    ("Gold in the personal stash", |s| s.gold.stash.to_string()),
    ("Gold in a shared tab", |s| s.gold.shared_tab.to_string()),
    ("Extra shared tabs", |s| s.stash.extra_shared_tabs.to_string()),
    ("Largest stack of materials", |s| s.stash.materials.to_string()),
    ("Shared gold pays", |s| on(s.stash.shared_gold_pays)),
    ("Points can be given back", |s| on(s.player.respec)),
    ("A dismissed mercenary drops its items", |s| on(s.player.drop_mercenary_equipment)),
    ("Blocked drops move to free ground", |s| on(s.items.relocate_blocked_drops)),
    ("Reach of the gold pickup", |s| s.gold_pickup.map_or(crate::settings::GoldPickup::GAME_REACH, |g| g.reach()).to_string()),
    ("Cheats in own games", |s| if s.cheats { "allowed" } else { "forbidden" }.into()),
];

/// What the player sees. The rules of the game are above.
const DISPLAY: &[Rule] = &[
    ("Area name on the map", |s| on(s.automap.area)),
    ("Version on the map", |s| on(s.automap.version)),
    ("Difficulty on the map", |s| on(s.automap.difficulty)),
    ("Address on the map", |s| on(s.automap.address)),
    ("Kind of game on the map", |s| on(s.automap.game_type)),
    ("Code of the game on the map", |s| on(s.automap.game_id)),
    ("Sockets in the names on the ground", |s| on(s.items.ground_sockets)),
    ("Names on the ground at once", |s| s.items.ground_labels.to_string()),
    ("Possible rolls of an item", |s| if s.items.stat_ranges_always { "always".into() } else { on(s.items.stat_ranges) }),
    ("Details on the health bar of monsters", |s| on(s.monster_hud)),
    ("Console", |s| on(s.console)),
];

/// The rules that differ from the plain game, with the mods that decided them.
pub fn decisions() -> Vec<Decision> {
    let Some(installed) = crate::settings::whole() else { return Vec::new() };
    let mut decisions = installed.settings.decisions();
    for decision in &mut decisions {
        let (_, value) = RULES.iter().find(|(rule, _)| *rule == decision.rule).expect("a listed rule");
        let mut before = value(&GameSettings::D2RLOADER);
        for (name, settings) in &installed.after {
            let after = value(settings);
            if after != before {
                decision.by.push(name.clone());
                before = after;
            }
        }
    }
    decisions
}

fn differences(rules: &[&Rule], old: &GameSettings, new: &GameSettings) -> Vec<Decision> {
    let differs = |(rule, value): &&Rule| {
        let (plain, here) = (value(old), value(new));
        (plain != here).then_some(Decision { rule, plain, here, by: Vec::new() })
    };
    rules.iter().filter_map(differs).collect()
}

impl GameSettings {
    /// What differs from `old`, whose values stand for the plain game's.
    pub(crate) fn changes_from(&self, old: &Self) -> Vec<Decision> {
        differences(&RULES.iter().chain(DISPLAY).collect::<Vec<_>>(), old, self)
    }

    /// The rules that differ from the plain game.
    pub fn decisions(&self) -> Vec<Decision> {
        differences(&RULES.iter().collect::<Vec<_>>(), &Self::VANILLA, self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_a_mod_changes_is_listed() {
        assert!(GameSettings::VANILLA.decisions().is_empty());
        let mut settings = GameSettings::VANILLA;
        settings.rules.hit_chance.1 = 100;
        settings.rules.death_gold_loss = Some(0);
        let listed: Vec<_> = settings.decisions().into_iter().map(|d| (d.rule, d.plain, d.here)).collect();
        assert_eq!(listed, [
            ("Highest chance to hit", "95 %".into(), "100 %".into()),
            ("Gold lost at death", "by level".into(), "0 %".to_owned()),
        ]);
    }
}
