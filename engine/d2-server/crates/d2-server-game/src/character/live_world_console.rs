//! The commands of the in-game console that change the world. They arrive as chat lines, and only the host of a game
//! it owns can use them (`LiveWorld::try_dev_chat_command`). A mod's console first needs `/cheats on`, so that no
//! typed line changes a character by accident.

use super::{DebugCommand, DebugValue, LiveWorld};
use crate::item::drop::quality;
use crate::monster::ai::UNIT_MONSTER;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum WorldCommand {
    Item { code: [u8; 4], quality: u8, level: i32 },
    Monster { class: i32, count: u32 },
    Warp { level: i32 },
    Stat { id: u32, value: Option<i32> },
    Waypoints,
    Quests,
    /// A training monster, or the report of the one that is there.
    Dummy { class: Option<i32> },
    Hits,
}

/// The most monsters one command makes.
const MONSTERS: u32 = 50;
/// The training monster when nobody names one.
const ZOMBIE: i32 = 5;

pub(super) const HELP: &str = "/item <code> [quality 1-9] [level], /monster <id> [count], /warp <level id>, /stat <id> [value], /waypoints, /quests, /dummy [id], /hits";

/// The command of a chat line, or how it is written. `None`: no command of the world.
pub(super) fn parse(command: &str, rest: &str) -> Option<Result<WorldCommand, &'static str>> {
    let mut args = rest.split_ascii_whitespace();
    let mut number = |default: Option<i32>| match args.next() {
        Some(text) => text.parse::<i32>().ok(),
        None => default,
    };
    let (parsed, usage) = match command {
        "/item" => {
            let mut args = rest.split_ascii_whitespace();
            let mut item = || {
                let text = args.next().filter(|text| text.is_ascii() && text.len() <= 4)?;
                let mut code = *b"    ";
                code[..text.len()].copy_from_slice(text.as_bytes());
                let quality = args.next().map_or(Some(quality::NORMAL as u8), |text| text.parse().ok())?;
                let level = args.next().map_or(Some(0), |text| text.parse().ok())?;
                ((1..=9).contains(&quality) && (0..=255).contains(&level)).then_some(WorldCommand::Item { code, quality, level })
            };
            (item(), "/item <code> [quality 1-9] [level]")
        }
        "/monster" => {
            let class = number(None).filter(|&id| id >= 0);
            let count = number(Some(1)).and_then(|n| u32::try_from(n).ok()).filter(|n| (1..=MONSTERS).contains(n));
            (class.zip(count).map(|(class, count)| WorldCommand::Monster { class, count }), "/monster <id> [count 1-50]")
        }
        "/warp" => (number(None).filter(|&id| id > 0).map(|level| WorldCommand::Warp { level }), "/warp <level id>"),
        "/stat" => {
            let id = number(None).and_then(|id| u32::try_from(id).ok());
            let value = rest.split_ascii_whitespace().nth(1).map(|text| text.parse::<i32>().ok());
            let stat = id.filter(|_| value != Some(None)).map(|id| WorldCommand::Stat { id, value: value.flatten() });
            (stat, "/stat <id> [value]")
        }
        "/waypoints" => (rest.is_empty().then_some(WorldCommand::Waypoints), "/waypoints"),
        "/dummy" => {
            let class = number(Some(-1)).filter(|id| *id >= -1);
            (class.map(|id| WorldCommand::Dummy { class: Some(id).filter(|id| *id >= 0) }), "/dummy [monster id]")
        }
        "/hits" => (rest.is_empty().then_some(WorldCommand::Hits), "/hits"),
        "/quests" => (rest.is_empty().then_some(WorldCommand::Quests), "/quests"),
        _ => return None,
    };
    Some(parsed.ok_or(usage))
}

impl LiveWorld {
    /// Turns the commands on or off for a game of a mod with a console.
    pub(super) fn cheats_command(&mut self, index: usize, choice: &str) -> bool {
        let on = match choice.trim() {
            "on" => true,
            "off" => false,
            _ => return false,
        };
        let guid = self.game.clients.get(index).map(|client| client.guid);
        let owner = self.session_policy.is_player_owned() && guid.is_some() && self.seated_host() == guid;
        if !owner || !self.area.st.rules.data_profile().settings().console {
            self.send_system_chat(Some(index), b"Only the host of an own game can do this.");
            return true;
        }
        if on && !self.area.st.rules.data_profile().settings().cheats {
            self.send_system_chat(Some(index), b"This mod does not allow cheats.");
            return true;
        }
        self.set_dev_chat_enabled(on);
        self.send_system_chat(Some(index), if on { b"Cheats are on in this game." } else { b"Cheats are off." });
        true
    }

    pub(super) fn world_command(&mut self, index: usize, command: WorldCommand) {
        let done = self.run_world_command(index, command).unwrap_or_else(|why| format!("Not done: {why}."));
        for line in done.lines() {
            self.send_system_chat(Some(index), line.as_bytes());
        }
    }

    fn run_world_command(&mut self, index: usize, command: WorldCommand) -> Result<String, String> {
        let peer = self.slots.get(index).and_then(Option::as_ref).map(|slot| slot.peer).ok_or("the player is not in the game")?;
        match command {
            WorldCommand::Item { code, quality, level } => {
                self.debug_command(peer, &DebugCommand::SpawnItem { code, quality, level, row: None, sockets: None })?;
                Ok(format!("Made {}.", String::from_utf8_lossy(&code).trim_end()))
            }
            WorldCommand::Monster { class, count } => {
                for i in 0..count as i32 {
                    // Rows of seven beside the hero.
                    let offset = [4 + 2 * (i / 7), 2 * (i % 7) - 6];
                    let made = self.debug_command(peer, &DebugCommand::SpawnMonster { class, offset, dead: false, life: None });
                    // Later ones may find no room.
                    if i == 0 {
                        made?;
                    } else if made.is_err() {
                        return Ok(format!("Made {i} of {count}; no more fit here."));
                    }
                }
                Ok(format!("Made {count}."))
            }
            WorldCommand::Warp { level } => {
                self.debug_command(peer, &DebugCommand::Warp { level })?;
                Ok(format!("Now in level {level}."))
            }
            WorldCommand::Stat { id, value } => {
                let reply = self.debug_command(peer, &DebugCommand::Stat { id, param: 0, set: value })?;
                let total = reply.iter().find_map(|(_, value)| match value {
                    DebugValue::Number(total) => Some(*total),
                    _ => None,
                });
                Ok(format!("Stat {id} is {}.", total.unwrap_or(0)))
            }
            WorldCommand::Waypoints => {
                let count = self.dev_unlock_all_waypoints(index, &[]).map_err(|(_, why)| why)?;
                Ok(format!("{count} waypoints are open."))
            }
            WorldCommand::Dummy { class } => {
                let units = &self.area.st.units;
                let there = units.iter().rev().find(|unit| unit.kind == UNIT_MONSTER && unit.training.is_some() && !unit.dead()).map(|unit| unit.id);
                if let (Some(unit), None) = (there, class) {
                    let report = self.area.with_game_ctx(Some(&mut self.game), |ctx| ctx.training_report(unit));
                    return Ok(report.unwrap_or_default().join("\n"));
                }
                let made = self.debug_command(peer, &DebugCommand::SpawnMonster { class: class.unwrap_or(ZOMBIE), offset: [4, 0], dead: false, life: None })?;
                let guid = made.iter().find_map(|(name, value)| match value {
                    DebugValue::Number(guid) if *name == "guid" => u32::try_from(*guid).ok(),
                    _ => None,
                });
                self.area.with_game_ctx(Some(&mut self.game), |ctx| {
                    if let Some(unit) = guid.and_then(|guid| ctx.find_monster(guid)) {
                        ctx.start_training(unit);
                    }
                });
                Ok("It stands still and does not die. Type dummy again to see what your hits did.".to_owned())
            }
            WorldCommand::Hits => {
                let unit = self.player_unit_id(index).ok_or("the player has no unit")?;
                Ok(self.area.with_game_ctx(Some(&mut self.game), |ctx| ctx.hits_on_hero(unit)).join("\n"))
            }
            WorldCommand::Quests => {
                self.dev_complete_quests(index).map_err(|(_, why)| why)?;
                Ok("The quests of this difficulty are done.".to_owned())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_of_the_world_are_read_with_their_defaults() {
        let ok = |line: &str| {
            let (command, rest) = line.split_once(' ').unwrap_or((line, ""));
            parse(command, rest).unwrap()
        };
        assert_eq!(ok("/item r01"), Ok(WorldCommand::Item { code: *b"r01 ", quality: 2, level: 0 }));
        assert_eq!(ok("/item 7gd 7 99"), Ok(WorldCommand::Item { code: *b"7gd ", quality: 7, level: 99 }));
        assert_eq!(ok("/monster 5"), Ok(WorldCommand::Monster { class: 5, count: 1 }));
        assert_eq!(ok("/monster 5 9"), Ok(WorldCommand::Monster { class: 5, count: 9 }));
        assert_eq!(ok("/warp 40"), Ok(WorldCommand::Warp { level: 40 }));
        assert_eq!(ok("/stat 0"), Ok(WorldCommand::Stat { id: 0, value: None }));
        assert_eq!(ok("/stat 0 -5"), Ok(WorldCommand::Stat { id: 0, value: Some(-5) }));
        assert_eq!(ok("/waypoints"), Ok(WorldCommand::Waypoints));
        for bad in ["/item", "/item toolong", "/item r01 12", "/monster", "/monster 5 51", "/warp x", "/stat 0 x", "/quests now"] {
            assert!(ok(bad).is_err(), "{bad}");
        }
        assert_eq!(parse("/players", "4"), None);
    }
}
