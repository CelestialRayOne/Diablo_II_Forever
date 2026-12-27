//! The commands of the in-game console that change the world. They arrive as chat lines, and only the host of a game
//! it owns can use them (`LiveWorld::try_dev_chat_command`). A mod's console first needs `/cheats on`, so that no
//! typed line changes a character by accident.

use super::{DebugCommand, DebugValue, LiveWorld};
use crate::item::drop::quality;
use crate::monster::ai::UNIT_MONSTER;
use d2_gs::d2r::DebugLines;
use d2_save::stash::ChronicleKind;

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
    /// The ingredients of a recipe, or its results without them.
    Recipe { row: usize, made: bool },
    /// How far the next Herald is, or one of a tier beside the player.
    Herald { tier: Option<usize> },
    Chronicle { find: bool, which: Option<(ChronicleKind, u32)> },
    /// What a monster would drop, so many times over.
    Drops { class: i32, count: u32 },
    Seed,
    Remove { items: bool },
    Shrine { row: u8 },
    Hireling { level: i32 },
    /// Turns one debug drawing on or off, or all of them off.
    Draw { kind: Option<u8> },
    Frames(Frames),
}

/// Stops the time of a game with one player.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Frames {
    Stop,
    Go,
    Pass(u32),
}

/// The most monsters one command makes.
const MONSTERS: u32 = 50;
/// The training monster when nobody names one.
const ZOMBIE: i32 = 5;
/// The most kills one command tries. They all happen in one frame.
const ROLLS: u32 = 2000;

pub(super) const HELP: &str = "/item <code> [quality 1-9] [level], /monster <id> [count], /warp <level id>, /stat <id> [value], /waypoints, /quests, /dummy [id], /hits";

pub(super) const HELP_TRIALS: &str = "/recipe <row> [made], /herald [tier], /chronicle <find or forget> <all, unique, set, runeword> [row], /drops <monster id> [count], /seed, /remove <corpses or items>, /shrine <row>, /hireling <level>";
pub(super) const HELP_VIEW: &str = "/draw <rooms, tiles, blocked, paths, units, missiles, off>, /frames <stop, go or count>, /op [name], /deop <name>";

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
        "/recipe" => {
            let mut args = rest.split_ascii_whitespace();
            let row = args.next().and_then(|text| text.parse().ok());
            let made = match args.next() {
                None => Some(false),
                Some(word) => (word == "made").then_some(true),
            };
            (row.zip(made).map(|(row, made)| WorldCommand::Recipe { row, made }), "/recipe <row> [made]")
        }
        "/herald" => match number(Some(0)) {
            Some(tier) => (Some(WorldCommand::Herald { tier: usize::try_from(tier).ok().filter(|&tier| tier > 0) }), ""),
            None => (None, "/herald [tier]"),
        },
        "/chronicle" => (chronicle(rest), "/chronicle <find or forget> <all, unique, set, runeword> [row]"),
        "/drops" => {
            let class = number(None).filter(|&id| id >= 0);
            let count = number(Some(100)).and_then(|n| u32::try_from(n).ok()).filter(|n| (1..=ROLLS).contains(n));
            (class.zip(count).map(|(class, count)| WorldCommand::Drops { class, count }), "/drops <monster id> [count 1-2000]")
        }
        "/seed" => (rest.is_empty().then_some(WorldCommand::Seed), "/seed"),
        "/remove" => {
            let items = match rest {
                "items" => Some(true),
                "corpses" => Some(false),
                _ => None,
            };
            (items.map(|items| WorldCommand::Remove { items }), "/remove <corpses or items>")
        }
        "/shrine" => (number(None).and_then(|row| u8::try_from(row).ok()).map(|row| WorldCommand::Shrine { row }), "/shrine <row>"),
        "/hireling" => (number(None).filter(|&level| level > 0).map(|level| WorldCommand::Hireling { level }), "/hireling <level>"),
        "/draw" => {
            let kind = DebugLines::KINDS.iter().position(|kind| *kind == rest).map(|kind| Some(kind as u8));
            (kind.or((rest == "off").then_some(None)).map(|kind| WorldCommand::Draw { kind }), "/draw <rooms, tiles, blocked, paths, units, missiles or off>")
        }
        "/frames" => {
            let frames = match rest {
                "stop" => Some(Frames::Stop),
                "go" => Some(Frames::Go),
                _ => rest.parse().ok().filter(|count| (1..=250).contains(count)).map(Frames::Pass),
            };
            (frames.map(WorldCommand::Frames), "/frames <stop, go or a count up to 250>")
        }
        "/quests" => (rest.is_empty().then_some(WorldCommand::Quests), "/quests"),
        _ => return None,
    };
    Some(parsed.ok_or(usage))
}

fn chronicle(rest: &str) -> Option<WorldCommand> {
    let mut args = rest.split_ascii_whitespace();
    let find = match args.next()? {
        "find" => true,
        "forget" => false,
        _ => return None,
    };
    let kind = match args.next()? {
        "all" => return args.next().is_none().then_some(WorldCommand::Chronicle { find, which: None }),
        "unique" => ChronicleKind::Unique,
        "set" => ChronicleKind::Set,
        "runeword" => ChronicleKind::Runeword,
        _ => return None,
    };
    let row = args.next()?.parse().ok()?;
    Some(WorldCommand::Chronicle { find, which: Some((kind, row)) })
}

impl LiveWorld {
    /// The host may cheat, and those the host allows while he is here.
    pub(super) fn may_cheat(&self, index: usize) -> bool {
        let Some(host) = self.seated_host() else { return false };
        self.game.clients.get(index).is_some_and(|client| client.guid == host)
            || self.slots.get(index).and_then(Option::as_ref).is_some_and(|slot| slot.may_cheat)
    }

    /// The client shows its debug views by this. A mod without cheats has none.
    pub(super) fn tell_cheat_rights(&mut self) {
        let profile = self.area.st.rules.data_profile();
        if !profile.is_d2rloader() {
            return;
        }
        let here = self.session_policy.is_player_owned() && profile.settings().cheats;
        for index in 0..self.slots.len() {
            let allowed = here && self.may_cheat(index);
            let Some(slot) = self.slots[index].as_mut().filter(|slot| slot.native_items && slot.told_may_cheat != Some(allowed)) else { continue };
            if let Ok(bytes) = (d2_gs::d2r::Event::CheatRight { allowed }).encode() {
                slot.told_may_cheat = Some(allowed);
                self.game.clients[index].queue_packet(&bytes);
            }
        }
    }

    /// `/op` and `/deop`. The caller checked that the sender may cheat at all.
    pub(super) fn right_command(&mut self, index: usize, give: bool, name: &str) {
        let answer = self.give_right(index, give, name).unwrap_or_else(|why| why);
        for line in answer.lines() {
            self.send_system_chat(Some(index), line.as_bytes());
        }
    }

    fn give_right(&mut self, index: usize, give: bool, name: &str) -> Result<String, String> {
        if self.seated_host() != self.game.clients.get(index).map(|client| client.guid) {
            return Err("Only the host gives or takes this right.".to_owned());
        }
        let name_of = |world: &Self, index: usize| String::from_utf8_lossy(world.game.clients[index].char_name.split(|&byte| byte == 0).next().unwrap_or_default()).into_owned();
        let here: Vec<usize> = (0..self.slots.len()).filter(|&other| self.slots[other].is_some()).collect();
        if name.is_empty() {
            let allowed: Vec<_> = here.iter().filter(|&&other| other != index && self.may_cheat(other)).map(|&other| name_of(self, other)).collect();
            return Ok(if allowed.is_empty() { "Nobody but the host may cheat.".to_owned() } else { allowed.join("\n") });
        }
        let other = here.into_iter().find(|&other| name_of(self, other).to_lowercase() == name.to_lowercase());
        let other = other.ok_or_else(|| format!("There is no player {name} here."))?;
        if other == index {
            return Err("The host can always do this.".to_owned());
        }
        let slot = self.slots[other].as_mut().expect("a player that is here");
        if std::mem::replace(&mut slot.may_cheat, give) != give {
            let told: &[u8] = if give { b"The host lets you cheat in this game." } else { b"The host no longer lets you cheat." };
            self.send_system_chat(Some(other), told);
        }
        let name = name_of(self, other);
        Ok(if give { format!("{name} may cheat until one of you leaves.") } else { format!("{name} may no longer cheat.") })
    }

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
        if !on {
            self.end_views();
        }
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
            WorldCommand::Recipe { row, made: false } => self.recipe_ingredients(index, row),
            WorldCommand::Recipe { row, made: true } => self.recipe_results(index, row),
            WorldCommand::Herald { tier } => self.herald_trial(index, tier),
            WorldCommand::Chronicle { find, which } => self.edit_chronicle(index, find, which),
            WorldCommand::Drops { class, count } => self.drop_trial(index, class, count),
            WorldCommand::Seed => Ok(format!("This map has the number {}.", self.rng.map_seed())),
            WorldCommand::Remove { items } => self.remove_litter(index, items),
            WorldCommand::Shrine { row } => self.place_shrine(index, row),
            WorldCommand::Hireling { level } => self.set_hireling_level(index, level),
            WorldCommand::Draw { kind } => self.draw(index, kind),
            WorldCommand::Frames(frames) => self.hold_frames(frames),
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
        assert_eq!(ok("/recipe 12"), Ok(WorldCommand::Recipe { row: 12, made: false }));
        assert_eq!(ok("/recipe 12 made"), Ok(WorldCommand::Recipe { row: 12, made: true }));
        assert_eq!(ok("/herald"), Ok(WorldCommand::Herald { tier: None }));
        assert_eq!(ok("/herald 3"), Ok(WorldCommand::Herald { tier: Some(3) }));
        assert_eq!(ok("/chronicle find all"), Ok(WorldCommand::Chronicle { find: true, which: None }));
        assert_eq!(ok("/chronicle forget set 4"), Ok(WorldCommand::Chronicle { find: false, which: Some((ChronicleKind::Set, 4)) }));
        assert_eq!(ok("/drops 5"), Ok(WorldCommand::Drops { class: 5, count: 100 }));
        assert_eq!(ok("/remove items"), Ok(WorldCommand::Remove { items: true }));
        for bad in ["/item", "/item toolong", "/item r01 12", "/monster", "/monster 5 51", "/warp x", "/stat 0 x", "/quests now", "/recipe", "/recipe 1 x", "/chronicle find", "/chronicle set 1", "/drops 5 9999", "/remove", "/shrine 300", "/hireling 0"] {
            assert!(ok(bad).is_err(), "{bad}");
        }
        assert_eq!(parse("/players", "4"), None);
    }
}
