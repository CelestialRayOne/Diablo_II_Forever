//! The player's choices for the Rerolling Orb key: `reroll-orb-storing.json` in the settings folder of this client,
//! or else the one that ESR's launcher keeps in the Saved Games folder of the game.

use std::path::PathBuf;
use std::sync::LazyLock;

use d2_tables::orb_store::{CATEGORIES, Choices, Group, Skip};

const FILE: &str = "reroll-orb-storing.json";

#[derive(Debug, PartialEq, Eq)]
struct Saved {
    choices: Choices,
    hotkey: Option<String>,
}

fn parse(text: &str) -> Option<Saved> {
    let file: serde_json::Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
    let file = file.as_object()?;
    let ticked = |key: &str, name: &str| file.get(key).and_then(|boxes| boxes.get(name)).and_then(|v| v.as_bool()) == Some(true);
    let mut choices = Choices::default();
    for (key, group) in [("magic", Group::Magic), ("rare", Group::Rare), ("setUnique", Group::SetUnique)] {
        (0..CATEGORIES.len()).filter(|&n| ticked(key, CATEGORIES[n])).for_each(|n| choices.store(group, n));
    }
    for (key, place) in [("skipInventory", Skip::Inventory), ("skipPersonalTab", Skip::PersonalTab), ("skipSharedStash", Skip::SharedStash)] {
        if file.get(key).and_then(|v| v.as_bool()) == Some(true) {
            choices.skip(place);
        }
    }
    let word = |key: &str| file.get(key).and_then(|v| v.as_str()).filter(|word| !word.is_empty() && *word != "None");
    let hotkey = word("storeHotkey").map(|key| match word("storeHotkeyModifier") {
        Some("Control") => format!("Ctrl+{key}"),
        Some(modifier) => format!("{modifier}+{key}"),
        None => key.to_owned(),
    });
    Some(Saved { choices, hotkey })
}

fn path() -> Option<PathBuf> {
    let own = crate::diag::crash::settings_dir().map(|dir| dir.join(FILE)).filter(|path| path.is_file());
    own.or_else(|| {
        let mods = d2r_ui::bindings::game_keys::default_saved_games_dir()?.join("mods");
        std::fs::read_dir(mods).ok()?.flatten().map(|entry| entry.path().join(FILE)).find(|path| path.is_file())
    })
}

/// What a press stores now. A player without a file stores the magic items, and one with a broken file nothing.
pub fn choices() -> Option<Choices> {
    match path() {
        Some(path) => std::fs::read_to_string(path).ok().and_then(|text| parse(&text)).map(|saved| saved.choices),
        None => {
            let mut choices = Choices::default();
            (0..CATEGORIES.len()).for_each(|category| choices.store(Group::Magic, category));
            Some(choices)
        }
    }
}

/// The key set in the launcher, as the start value of the key in this client.
pub fn hotkey() -> Option<String> {
    static HOTKEY: LazyLock<Option<String>> = LazyLock::new(|| parse(&std::fs::read_to_string(path()?).ok()?)?.hotkey);
    HOTKEY.clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_launcher_file_sets_choices_and_key() {
        let text = r#"{"storeHotkey":"F7","storeHotkeyModifier":"Control","skipPersonalTab":true,"skipInventory":false,
            "magic":{"rings":true,"charms":true},"setUnique":{"jewels":true,"amulets":true},"other":[1]}"#;
        let saved = parse(text).unwrap();
        assert_eq!(saved.hotkey.as_deref(), Some("Ctrl+F7"));
        assert_eq!(saved.choices.categories(4).collect::<Vec<_>>(), [0, 3]);
        assert_eq!(saved.choices.categories(7).collect::<Vec<_>>(), [1], "named jewels stay");
        assert!(saved.choices.skips(Skip::PersonalTab) && !saved.choices.skips(Skip::Inventory));
        assert_eq!(parse(r#"{"storeHotkey":"None"}"#).unwrap(), Saved { choices: Choices::default(), hotkey: None });
        assert!(parse("{\"magic\":").is_none());
    }
}
