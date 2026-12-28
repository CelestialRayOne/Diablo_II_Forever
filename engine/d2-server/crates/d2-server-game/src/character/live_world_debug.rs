//! Debug commands use the same monster spawns, nearby item drops and level transitions as quests.
//! Each command targets a player and returns named values for inspection.

use crate::{
    builtins::dev_menu::SocketPlan,
    monster::{
        ai::{UNIT_MONSTER, UNIT_PLAYER},
        live::stat,
    },
    multi_peer::Peer,
};

use super::{
    LiveWorld,
    live_world_mod::dev_spawn::ItemRequest,
};

/// One debug command for one player.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DebugCommand {
    /// A monster of MonStats row `class` at the player's position moved by `offset`.
    /// When `dead` is true, places the monster already in `mode::DEAD` (12) as a corpse.
    SpawnMonster {
        class: i32,
        offset: [i32; 2],
        dead: bool,
        life: Option<i32>,
    },
    /// One or more dead monster corpses (`mode::DEAD` = 12) of MonStats row `class` at either
    /// explicit `position` or the player's position moved by `offset`.
    SpawnCorpse {
        class: i32,
        offset: [i32; 2],
        position: Option<[i32; 2]>,
        count: u32,
    },
    /// An item of `code` and `quality` next to the player; `level` 0 takes the area's monster level, `row` forces a unique or set row.
    SpawnItem {
        code: [u8; 4],
        quality: u8,
        level: i32,
        row: Option<u32>,
        sockets: Option<SocketPlan>,
    },
    /// The normal `base` with `sockets` sockets and each of `runes`, in the backpack or else on the ground.
    SpawnRunewordKit {
        base: [u8; 4],
        sockets: u32,
        runes: Vec<[u8; 4]>,
    },
    /// Move the player to `level`.
    Warp { level: i32 },
    /// The player's own unit.
    Player,
    /// The total of one of the player's stats. `set` first gives the player's own stat that value.
    Stat { id: u32, param: u32, set: Option<i32> },
    /// The player kills a monster.
    Kill { guid: u32 },
    /// A monster by its unit id. `life` first gives it that much life.
    Monster { guid: u32, life: Option<i32> },
    /// What every unit did since the last trace.
    Trace,
    /// The rooms of the player's level.
    Rooms,
    /// Puts the player on the nearest free spot to a point of its act.
    Go { at: [i32; 2] },
    /// Whether something in a box around a point of the player's act stops missiles.
    Walls { at: [i32; 2], size: [u32; 2] },
    /// Every unit in the player's level.
    Units,
    /// The items the player carries.
    Items,
    /// The player's quest words of this difficulty.
    Quests,
}

/// A value of a command's result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DebugValue {
    Number(i64),
    Text(String),
    Numbers(Vec<i64>),
}

/// A command's result: named values in a fixed order.
pub type DebugReply = Vec<(&'static str, DebugValue)>;

fn number(value: impl Into<i64>) -> DebugValue {
    DebugValue::Number(value.into())
}

impl LiveWorld {
    /// Runs `command` for `peer`'s player. An error says why nothing happened.
    pub fn debug_command(
        &mut self,
        peer: Peer,
        command: &DebugCommand,
    ) -> Result<DebugReply, String> {
        let index = self.index(peer).ok_or("the player is not in the game")?;
        match *command {
            DebugCommand::SpawnMonster {
                class,
                offset,
                dead,
                life,
            } => {
                if dead {
                    self.debug_spawn_corpse(index, class, offset, None, 1)
                } else {
                    self.debug_spawn_monster(index, class, offset, life)
                }
            }
            DebugCommand::SpawnCorpse {
                class,
                offset,
                position,
                count,
            } => self.debug_spawn_corpse(index, class, offset, position, count),
            DebugCommand::SpawnItem {
                code,
                quality,
                level,
                row,
                sockets,
            } => self.debug_spawn_item(index, code, quality, level, row, sockets),
            DebugCommand::SpawnRunewordKit {
                base,
                sockets,
                ref runes,
            } => self.debug_spawn_runeword_kit(index, base, sockets, runes),
            DebugCommand::Warp { level } => {
                self.host_init_level(index, level, 0)
                    .map_err(|error| error.to_string())?;
                self.debug_player(index)
            }
            DebugCommand::Player => self.debug_player(index),
            DebugCommand::Stat { id, param, set } => {
                let unit = self.player_unit_id(index).ok_or("the player has no unit")?;
                if let Some(value) = set {
                    self.write_own_stats(index, unit, &[(u16::try_from(id).map_err(|error| error.to_string())?, value)]);
                }
                Ok(vec![("value", number(self.area.st.units[unit as usize].stat(crate::stat_key::StatKey::new(id, param))))])
            }
            DebugCommand::Kill { guid } => {
                let killer = self.player_unit_id(index).ok_or("the player has no unit")?;
                let killed = self.area.with_game_ctx(Some(&mut self.game), |ctx| {
                    let victim = ctx.find_monster(guid)?;
                    ctx.um(victim).set(stat::HITPOINTS, 0);
                    ctx.kill_monster_by(victim, Some(killer), true);
                    Some(victim)
                });
                killed.ok_or_else(|| format!("no monster {guid}"))?;
                self.area.sync_players_out(&mut self.game);
                self.debug_monster(guid)
            }
            DebugCommand::Monster { guid, life } => {
                self.debug_life(guid, life);
                self.debug_monster(guid)
            }
            DebugCommand::Trace => Ok(vec![("lines", DebugValue::Text(self.read_trace().join("\n")))]),
            DebugCommand::Rooms => {
                let level = self.debug_level(index)?;
                let world = &self.act_slot(self.client_act(index)).world;
                let rooms = world.rooms.iter().filter(|room| room.level == level);
                Ok(vec![("rooms", DebugValue::Numbers(rooms.flat_map(|room| [room.origin, room.size].concat()).map(|tile| i64::from(tile) * 5).collect()))])
            }
            DebugCommand::Go { at } => {
                let room = self.act_slot(self.client_act(index)).world.room_at(at).ok_or_else(|| format!("no room at {at:?}"))?;
                let room = self.act_slot(self.client_act(index)).world.global_room(room);
                self.with_frame_state(|state, area, game| super::relocate(state, area, game, index, room, at))
                    .and_then(|moved| moved)
                    .map_err(|error| error.to_string())?;
                self.debug_player(index)
            }
            DebugCommand::Walls { at: [x, y], size } => {
                let act = self.client_act(index);
                let world = &self.act_slot(act).world;
                let room = world.global_room(world.room_at([x, y]).ok_or_else(|| format!("no room at {x},{y}"))?);
                let map = self.area.map_mut();
                let before = map.active_act.replace(act);
                let found = map.check_vector(Some(room), x, y, size[0], size[1], crate::path::COLLIDE_WALL | crate::path::COLLIDE_MISSILE_BARRIER);
                map.active_act = before;
                Ok(vec![("walls", number(u8::from(found != 0)))])
            }
            DebugCommand::Units => {
                let lines = self.debug_units(index)?;
                Ok(vec![("lines", DebugValue::Text(lines.join("\n")))])
            }
            DebugCommand::Items => {
                let items = &self.area.st.loot.as_mut().ok_or("the game has no items")?.inventory(index).items;
                let lines = items.iter().map(|item| {
                    let code = item.code.to_le_bytes();
                    format!("{} {} {} {} {} {}", item.guid, String::from_utf8_lossy(&code).trim_end(), item.mode, item.page, item.quality, item.file_index)
                });
                Ok(vec![("lines", DebugValue::Text(lines.collect::<Vec<_>>().join("\n")))])
            }
            DebugCommand::Quests => {
                let quests = self.area.quests_mut().ok_or("the game has no quests")?;
                let player = quests.player_by_client(index).ok_or("the player has no quests")?;
                let words = quests.players[player].record.iter().map(|&word| i64::from(word)).collect();
                let regions = quests.regions.iter().map(|(level, region)| format!("{level} {} {} {} {}", region.spawn, region.kill, region.rooms_count, region.level_rooms));
                Ok(vec![("words", DebugValue::Numbers(words)), ("lines", DebugValue::Text(regions.collect::<Vec<_>>().join("\n")))])
            }
        }
    }

    pub(super) fn debug_level(&self, index: usize) -> Result<i32, String> {
        let (_, _, room) = self.debug_player_unit(index)?;
        self.room_level(room as usize).ok_or_else(|| "the player is in no level".to_owned())
    }

    /// One line for each unit in the player's level: `<kind> <class> <guid> <x> <y> <mode>`, with an item's code as its
    /// class and a portal's level as its mode.
    fn debug_units(&self, index: usize) -> Result<Vec<String>, String> {
        let level = self.debug_level(index)?;
        let world = &self.act_slot(self.client_act(index)).world;
        let here = |room: Option<u32>| room.and_then(|room| self.room_level(room as usize)) == Some(level);
        let monsters = self.area.st.units.iter().filter(|unit| unit.kind == UNIT_MONSTER && here(unit.room))
            .map(|unit| format!("1 {} {} {} {} {}", unit.class_id, unit.guid, unit.pos.0, unit.pos.1, unit.mode));
        let objects = world.objects.iter().filter(|object| world.rooms[object.room].level == level).map(|object| {
            let mode = if [59, 60].contains(&object.class) { object.shrine } else { object.mode };
            format!("2 {} {} {} {} {mode}", object.class, object.guid, object.position[0], object.position[1])
        });
        // A unique also tells its name: several can share one code.
        let items = self.area.st.loot.iter().flat_map(|loot| loot.items.iter().map(move |ground| (loot, ground))).filter(|(_, ground)| here(ground.room)).map(|(loot, ground)| {
            let item = &ground.item;
            let code = item.code.to_le_bytes();
            let unique = usize::try_from(item.file_index).ok().filter(|_| item.quality == crate::item::drop::quality::UNIQUE);
            let name = unique.and_then(|row| loot.data.tables.uniques.get(row)).map_or(String::new(), |row| format!(" {}", String::from_utf8_lossy(&row.name)));
            format!("4 {} {} {} {} {}{name}", String::from_utf8_lossy(&code).trim_end(), item.guid, item.pos.0, item.pos.1, item.quality)
        });
        let warps = world.warps.iter().filter(|warp| world.rooms[warp.room].level == level)
            .map(|warp| format!("5 {} {} {} {} 0", warp.class, warp.guid, warp.position[0], warp.position[1]));
        Ok(monsters.chain(objects).chain(items).chain(warps).collect())
    }

    /// The player's unit id, its position and its global room, as its walk holds them.
    pub(super) fn debug_player_unit(&self, index: usize) -> Result<(u32, (i32, i32), u32), String> {
        let slot = self
            .slots
            .get(index)
            .and_then(Option::as_ref)
            .ok_or("the player has no unit")?;
        let room = slot.walker.path.room.ok_or("the player is in no room")?;
        let [x, y] = slot.walker.path.subtile();
        Ok((
            self.game.clients[index].guid,
            (i32::from(x), i32::from(y)),
            room as u32,
        ))
    }

    fn debug_spawn_monster(
        &mut self,
        index: usize,
        class: i32,
        offset: [i32; 2],
        life: Option<i32>,
    ) -> Result<DebugReply, String> {
        if !self.area.has_monstats_row(class) {
            return Err(format!("no monster class {class}"));
        }
        let (_, (x, y), room) = self.debug_player_unit(index)?;
        let guid = self
            .spawn_quest_monster(class, Some(room), x + offset[0], y + offset[1])
            .ok_or_else(|| format!("no monster of class {class} was placed"))?;
        self.debug_life(guid, life);
        self.debug_monster(guid)
    }

    fn debug_life(&mut self, guid: u32, life: Option<i32>) {
        if let Some(life) = life {
            self.area.with_game_ctx(Some(&mut self.game), |ctx| {
                if let Some(monster) = ctx.find_monster(guid) {
                    ctx.um(monster).set(stat::MAXHP, life);
                    ctx.um(monster).set(stat::HITPOINTS, life);
                }
            });
        }
    }

    fn debug_spawn_corpse(
        &mut self,
        index: usize,
        class: i32,
        offset: [i32; 2],
        position: Option<[i32; 2]>,
        count: u32,
    ) -> Result<DebugReply, String> {
        if !self.area.has_monstats_row(class) {
            return Err(format!("no monster class {class}"));
        }
        let (_, (px, py), player_room) = self.debug_player_unit(index)?;
        let (base_x, base_y, target_room) = match position {
            Some([ax, ay]) => (
                ax,
                ay,
                self.area
                    .st
                    .map
                    .room_at(ax, ay)
                    .map(|r| r as u32)
                    .unwrap_or(player_room),
            ),
            None => (px + offset[0], py + offset[1], player_room),
        };
        let count = count.clamp(1, 64);
        let mut guids = Vec::with_capacity(count as usize);
        let mut first_selectable = false;
        for i in 0..count {
            let (sx, sy) = corpse_scatter_offset(i);
            let tx = base_x + sx;
            let ty = base_y + sy;
            let Some(guid) = self.spawn_quest_monster(class, Some(target_room), tx, ty) else {
                continue;
            };
            if let Some(selectable) = self.area.make_dead_corpse(guid) {
                if guids.is_empty() {
                    first_selectable = selectable;
                }
                guids.push(guid);
            }
        }
        let Some(&first) = guids.first() else {
            return Err(format!("no corpse of class {class} was placed"));
        };
        let mut reply = self.debug_monster(first)?;
        reply.push(("corpse_selectable", number(i64::from(first_selectable))));
        reply.push(("count", number(guids.len() as i64)));
        reply.push((
            "guids",
            DebugValue::Numbers(guids.into_iter().map(i64::from).collect()),
        ));
        Ok(reply)
    }

    fn debug_spawn_item(
        &mut self,
        index: usize,
        code: [u8; 4],
        quality: u8,
        level: i32,
        row: Option<u32>,
        sockets: Option<SocketPlan>,
    ) -> Result<DebugReply, String> {
        let request = ItemRequest {
            code,
            quality,
            level,
            row,
            sockets,
        };
        let placed = self.dev_spawn_on_ground(index, &request)?;
        Ok(vec![
            ("guid", number(placed.guid)),
            (
                "code",
                DebugValue::Text(String::from_utf8_lossy(&code).trim_end().to_owned()),
            ),
            ("x", number(placed.pos.0)),
            ("y", number(placed.pos.1)),
        ])
    }

    fn debug_spawn_runeword_kit(
        &mut self,
        index: usize,
        base: [u8; 4],
        sockets: u32,
        runes: &[[u8; 4]],
    ) -> Result<DebugReply, String> {
        let placed = self.dev_spawn_runeword_kit(index, base, sockets, runes)?;
        let backpack = placed.iter().filter(|item| item.backpack).count();
        Ok(vec![
            ("guid", number(placed[0].guid)),
            (
                "code",
                DebugValue::Text(String::from_utf8_lossy(&base).trim_end().to_owned()),
            ),
            ("count", number(placed.len() as i64)),
            ("backpack", number(backpack as i64)),
            ("ground", number((placed.len() - backpack) as i64)),
            (
                "guids",
                DebugValue::Numbers(placed.iter().map(|item| i64::from(item.guid)).collect()),
            ),
        ])
    }

    fn debug_player(&self, index: usize) -> Result<DebugReply, String> {
        let (guid, (x, y), room) = self.debug_player_unit(index)?;
        let player = self
            .area
            .st
            .units
            .iter()
            .find(|unit| unit.kind == UNIT_PLAYER && unit.guid == guid);
        let life = player.map_or(0, |unit| unit.stat(stat::HITPOINTS));
        let max_life = player.map_or(0, |unit| unit.stat(stat::MAXHP));
        Ok(vec![
            ("guid", number(guid)),
            ("act", number(self.client_act(index))),
            ("level", number(self.room_level(room as usize).unwrap_or(0))),
            ("x", number(x)),
            ("y", number(y)),
            ("life", number(life)),
            ("max_life", number(max_life)),
            ("mode", number(player.map_or(0, |unit| unit.mode))),
        ])
    }

    fn debug_monster(&self, guid: u32) -> Result<DebugReply, String> {
        let monster = self
            .area
            .st
            .units
            .iter()
            .find(|unit| unit.kind == UNIT_MONSTER && unit.guid == guid)
            .ok_or_else(|| format!("no monster {guid}"))?;
        Ok(vec![
            ("guid", number(guid)),
            ("class", number(monster.class_id)),
            ("mode", number(monster.mode)),
            ("x", number(monster.pos.0)),
            ("y", number(monster.pos.1)),
            ("level", number(monster.stat(stat::LEVEL))),
            ("life", number(monster.stat(stat::HITPOINTS))),
            ("max_life", number(monster.stat(stat::MAXHP))),
            ("herald", number(i64::from(monster.is_herald()))),
        ])
    }
}

/// Deterministic ring scatter offsets (in subtiles) for multi-corpse spawns (`count > 1`).
fn corpse_scatter_offset(index: u32) -> (i32, i32) {
    if index == 0 {
        return (0, 0);
    }
    let ring = ((index - 1) / 8 + 1) as i32;
    let step = (index - 1) % 8;
    let r = ring * 2;
    match step {
        0 => (r, 0),
        1 => (-r, 0),
        2 => (0, r),
        3 => (0, -r),
        4 => (r, r),
        5 => (-r, r),
        6 => (r, -r),
        _ => (-r, -r),
    }
}
