//! The console commands that try the rules of a mod: recipes, Heralds, the Chronicle, drops, shrines.

use std::collections::BTreeMap;

use d2_gs::d2r::{DebugLines, Event};
use d2_save::stash::ChronicleKind;

use super::live_world_console::Frames;
use super::LiveWorld;
use crate::item::{cube::Transmute, drop::quality};

/// Lines of one answer in the chat.
const LINES: usize = 12;

/// The time of a game that a player stopped (`/frames`).
#[derive(Default)]
pub(super) struct Held {
    /// Frames that still pass. `None`: the time runs.
    left: Option<u32>,
    /// Frames that did not happen.
    missed: u32,
}

fn quality_name(id: i32) -> &'static str {
    match id {
        quality::LOW => "low",
        quality::NORMAL => "normal",
        quality::SUPERIOR => "superior",
        quality::MAGIC => "magic",
        quality::SET => "set",
        quality::RARE => "rare",
        quality::UNIQUE => "unique",
        quality::CRAFTED => "crafted",
        _ => "other",
    }
}

fn code_name(code: u32) -> String {
    String::from_utf8_lossy(&code.to_le_bytes()).trim_end().to_owned()
}

impl LiveWorld {
    /// `None`: the time stands still. Otherwise the frame of the game, which does not know of the missed ones.
    pub(super) fn pass_frame(&mut self, frame: u32) -> Option<u32> {
        // Nobody else has to wait.
        if self.slots.iter().flatten().count() != 1 {
            self.held.left = None;
        }
        if let Some(left) = &mut self.held.left {
            if *left == 0 {
                self.held.missed += 1;
                return None;
            }
            *left -= 1;
        }
        Some(frame.wrapping_sub(self.held.missed))
    }

    pub(super) fn hold_frames(&mut self, frames: Frames) -> Result<String, String> {
        if self.slots.iter().flatten().count() != 1 {
            return Err("the time stops only for a player who is alone".to_owned());
        }
        let (left, said) = match frames {
            Frames::Stop => (Some(0), "The time stands still.".to_owned()),
            Frames::Go => (None, "The time runs.".to_owned()),
            Frames::Pass(count) => (Some(count), format!("{count} frames pass.")),
        };
        self.held.left = left;
        Ok(said)
    }

    /// Without the commands nobody could turn these off again.
    pub(super) fn end_views(&mut self) {
        self.held.left = None;
        for index in 0..self.slots.len() {
            let _ = self.draw(index, None);
        }
    }

    /// Five times a second, for those who asked and may cheat.
    pub(super) fn send_debug_lines(&mut self, frame: u32) {
        if !frame.is_multiple_of(5) || !self.dev_chat_commands_allowed() {
            return;
        }
        for index in 0..self.slots.len() {
            let Some(drawn) = self.slots[index].as_ref().map(|slot| slot.drawn).filter(|&drawn| drawn != 0) else { continue };
            if !self.may_cheat(index) {
                continue;
            }
            let Some(unit) = self.player_unit_id(index) else { continue };
            for kind in (0..DebugLines::KINDS.len() as u8).filter(|kind| drawn & 1 << kind != 0) {
                if let Some(lines) = self.area.debug_lines(unit, kind) && let Ok(bytes) = Event::DebugLines(lines).encode() {
                    self.game.clients[index].queue_packet(&bytes);
                }
            }
        }
    }

    /// `/draw`: turns one drawing on or off, or all of them off.
    pub(super) fn draw(&mut self, index: usize, kind: Option<u8>) -> Result<String, String> {
        let slot = self.slots[index].as_mut().ok_or("the player is not in the game")?;
        let before = slot.drawn;
        slot.drawn = kind.map_or(0, |kind| before ^ 1 << kind);
        let after = slot.drawn;
        for kind in (0..DebugLines::KINDS.len() as u8).filter(|kind| before & !after & 1 << kind != 0) {
            if let Ok(nothing) = Event::DebugLines(DebugLines { kind, ..Default::default() }).encode() {
                self.game.clients[index].queue_packet(&nothing);
            }
        }
        let names: Vec<_> = DebugLines::KINDS.iter().enumerate().filter(|(kind, _)| after & 1 << kind != 0).map(|(_, name)| *name).collect();
        Ok(if names.is_empty() { "Nothing is drawn.".to_owned() } else { format!("Drawn: {}.", names.join(", ")) })
    }

    fn hero(&self, index: usize) -> Result<crate::monster::ai::UnitId, String> {
        self.player_unit_id(index).ok_or_else(|| "the player has no unit".to_owned())
    }

    pub(super) fn recipe_ingredients(&mut self, index: usize, row: usize) -> Result<String, String> {
        let player = self.area.cube_player(self.hero(index)?);
        let loot = self.area.st.loot.as_mut().ok_or("the game has no items")?;
        let items = loot.recipe_ingredients(&player, row)?;
        let names: Vec<_> = items.iter().map(|item| code_name(item.code)).collect();
        for item in items {
            self.dev_give_item(index, item)?;
        }
        Ok(format!("Recipe {row} takes {}.", names.join(", ")))
    }

    pub(super) fn recipe_results(&mut self, index: usize, row: usize) -> Result<String, String> {
        let Transmute { outputs, special, .. } = self.cube_work(index, Some(row))?;
        Ok(match (outputs.len(), special.len()) {
            (0, _) => format!("Recipe {row} opened its portal."),
            (items, _) => format!("Recipe {row} put {items} items into the cube."),
        })
    }

    pub(super) fn herald_trial(&mut self, index: usize, tier: Option<usize>) -> Result<String, String> {
        let unit = self.hero(index)?;
        let Some(tier) = tier else { return self.area.herald_report(unit) };
        let level = self.debug_level(index)?;
        if !self.area.heralds_come_to(level) {
            self.terrorize(index, level)?;
        }
        self.area.herald_trial(unit, tier)?;
        Ok(format!("A Herald of tier {tier} is here."))
    }

    /// Makes the level a terror zone until the next one is due.
    fn terrorize(&mut self, index: usize, level: i32) -> Result<(), String> {
        const NONE: &str = "no terror zone has this level at this difficulty";
        let reference = i32::from(self.game.clients[index].level);
        let (difficulty, ladder) = (self.area.st.rules.difficulty, self.area.st.ladder);
        let rotation = self.terror.as_mut().ok_or(NONE)?;
        let (zone, packet) = rotation.with_level(level, reference, difficulty, ladder).ok_or(NONE)?;
        debug_assert!(matches!(Event::decode(&packet), Ok(Event::TerrorZone(_))));
        self.area.set_terror_zone(Some(&zone), reference);
        for (client, slot) in self.game.clients.iter_mut().zip(&self.slots) {
            if slot.as_ref().is_some_and(|slot| slot.native_items) {
                client.queue_packet(&packet);
            }
        }
        Ok(())
    }

    pub(super) fn edit_chronicle(&mut self, index: usize, find: bool, which: Option<(ChronicleKind, u32)>) -> Result<String, String> {
        if self.slots[index].as_ref().is_none_or(|slot| slot.stash_source.is_none()) {
            return Err("the player brought no Chronicle".to_owned());
        }
        let loot = self.area.st.loot.as_mut().ok_or("the game has no items")?;
        if !find {
            loot.forgotten.push((index, which));
            return Ok("Taken out of the Chronicle.".to_owned());
        }
        match loot.find_for_chronicle(index, which) {
            0 => Err("the Chronicle lists no such item".to_owned()),
            count => Ok(format!("The Chronicle gets {count} entries, if it did not have them.")),
        }
    }

    pub(super) fn drop_trial(&mut self, index: usize, class: i32, count: u32) -> Result<String, String> {
        if !self.area.has_monstats_row(class) {
            return Err(format!("no monster class {class}"));
        }
        let unit = self.hero(index)?;
        let found = self.area.with_game_ctx(Some(&mut self.game), |ctx| ctx.drop_trial(unit, class, count)).ok_or("the monster found no place here")?;
        let all: u32 = found.values().sum();
        let mut found: Vec<_> = found.into_iter().collect();
        found.sort_by_key(|&(_, count)| std::cmp::Reverse(count));
        let mut kinds = BTreeMap::new();
        for &((_, quality), count) in &found {
            *kinds.entry(quality).or_insert(0) += count;
        }
        let kinds: Vec<_> = kinds.into_iter().map(|(quality, count)| format!("{count} {}", quality_name(quality))).collect();
        let mut lines = vec![format!("{count} kills of {class} drop {all}: {}", kinds.join(", "))];
        lines.extend(found.iter().take(LINES).map(|&((code, quality), count)| format!("{count}x {} {}", code_name(code), quality_name(quality))));
        if found.len() > LINES {
            lines.push(format!("and {} more kinds", found.len() - LINES));
        }
        Ok(lines.join("\n"))
    }

    pub(super) fn remove_litter(&mut self, index: usize, items: bool) -> Result<String, String> {
        let rooms = self.rooms_of_level(index);
        if items {
            let area = &mut self.area.st;
            let count = area.loot.as_mut().map_or(0, |loot| loot.remove_ground_items(&mut area.map, &rooms));
            return Ok(format!("{count} items are gone."));
        }
        let count = self.area.with_game_ctx(Some(&mut self.game), |ctx| ctx.remove_corpses(&rooms));
        Ok(format!("{count} corpses are gone."))
    }

    pub(super) fn place_shrine(&mut self, index: usize, row: u8) -> Result<String, String> {
        let (_, (x, y), room) = self.debug_player_unit(index)?;
        let act = self.client_act(index);
        let world = &mut self.acts[usize::from(act)].as_mut().ok_or("the act is not loaded")?.world;
        if row == 0 || world.population.shrine_row(row).is_none() {
            return Err(format!("no shrine {row}"));
        }
        let (base, count) = (world.room_base, world.rooms.len());
        let room = world.local_room(room as usize).ok_or("the player is in no room")?;
        let placed = self.area.map_mut().with_act_slice(base, count, act, |map| world.place_shrine(map, room, [x + 3, y], row));
        let guid = placed.map_err(|error| error.to_string())?.ok_or("there is no room for a shrine here")?;
        crate::world::host::link_objects(world, &mut self.game, &[guid]);
        Ok(format!("Shrine {row} is here."))
    }

    pub(super) fn set_hireling_level(&mut self, index: usize, level: i32) -> Result<String, String> {
        let unit = self.hero(index)?;
        let done = self.area.with_game_ctx(Some(&mut self.game), |ctx| ctx.set_hireling_level(unit, level));
        done.map(|()| format!("The hireling has level {level}."))
    }
}
