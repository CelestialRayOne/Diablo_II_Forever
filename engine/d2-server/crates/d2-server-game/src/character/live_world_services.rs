//! The services a mod asks of the running game, and what it is told about it.
//!
//! A mod dispatches `mod:game.request` with a JSON object: `op`, the fields of that operation and an `id` of its choice.
//! The world works the requests off after the hook that made them, with nothing of it borrowed, and answers with the
//! hook `server.reply` (`to`, `id` and `result` or `error`). Mods hook `server.events` to hear what happened in a frame.
//!
//! `player` is the unit id of a hero. A `unit` is `[kind, id]`, kind 0 for heroes and 1 for monsters. Life, mana and
//! damage are in whole points; `stat` reads and writes the raw value.

use std::cell::RefCell;

use d2_gs::d2gs_messages::{ServerMessage, s2c};
use d2_mod::{HookFlow, ItemLocation, MoveItemRequest, Phase, SerializedHookOutcome};
use serde_json::{Map, Value, json};

use super::{LiveWorld, live_world_debug_ops as debug_ops};
use crate::monster::{ai::UNIT_PLAYER, live::{UnitOp, stat}};
use crate::stat_key::StatKey;

/// The hook a mod asks with.
pub const REQUEST_HOOK: &str = "mod:game.request";
/// The hook that brings the answers.
pub const REPLY_HOOK: &str = "server.reply";
/// Requests one frame takes; later ones are refused at once.
const MAX_REQUESTS: usize = 4096;
/// Units one answer lists.
const MAX_UNITS: usize = 4096;
const HOST: &str = "game-host";

struct Request {
    from: Option<String>,
    body: Map<String, Value>,
}

thread_local! {
    /// What the mods asked for during this frame of the world on this thread.
    static REQUESTS: RefCell<Vec<Request>> = const { RefCell::new(Vec::new()) };
}

/// Offers [`REQUEST_HOOK`] on the global registry, once.
pub(crate) fn offer() {
    let hooks = d2_mod::global_hooks();
    if hooks.has_hooks(REQUEST_HOOK) {
        return;
    }
    hooks.register_serialized(REQUEST_HOOK, HOST, Phase::Replace, 0, |bytes| {
        let Ok(Value::Object(body)) = serde_json::from_slice(bytes) else { return Err("a request is a JSON object".into()) };
        let from = d2_mod::hooks::current_dispatch_caller().map(|id| id.as_str().to_owned());
        REQUESTS.with(|requests| {
            let mut requests = requests.borrow_mut();
            if requests.len() >= MAX_REQUESTS {
                return Err(format!("more than {MAX_REQUESTS} requests in one frame"));
            }
            requests.push(Request { from, body });
            Ok(SerializedHookOutcome::Unchanged(HookFlow::Continue))
        })
    });
}

fn whole(body: &Map<String, Value>, key: &str) -> Result<i32, String> {
    let value = body.get(key).ok_or_else(|| format!("{key} is missing"))?;
    value.as_i64().and_then(|value| i32::try_from(value).ok()).ok_or_else(|| format!("{key} is a whole number"))
}

fn whole_or(body: &Map<String, Value>, key: &str, default: i32) -> Result<i32, String> {
    if body.contains_key(key) { whole(body, key) } else { Ok(default) }
}

fn id(body: &Map<String, Value>, key: &str) -> Result<u32, String> {
    body.get(key).and_then(Value::as_u64).and_then(|value| u32::try_from(value).ok()).ok_or_else(|| format!("{key} is a unit id"))
}

/// The `[kind, id]` under `key`.
fn unit(body: &Map<String, Value>, key: &str) -> Result<(u32, u32), String> {
    let pair = body.get(key).and_then(Value::as_array).map(|pair| pair.iter().map(Value::as_u64).collect::<Vec<_>>());
    match pair.as_deref() {
        Some([Some(kind), Some(id)]) => u32::try_from(*kind).ok().zip(u32::try_from(*id).ok()),
        _ => None,
    }
    .ok_or_else(|| format!("{key} is [kind, id]"))
}

fn text<'a>(body: &'a Map<String, Value>, key: &str) -> Result<&'a str, String> {
    body.get(key).and_then(Value::as_str).ok_or_else(|| format!("{key} is a text"))
}

impl LiveWorld {
    /// Works off what the mods asked for since the last call and tells each what came of it.
    pub(super) fn answer_mod_requests(&mut self) {
        // Asking again in the answer waits for the next frame.
        for Request { from, body } in REQUESTS.with(|requests| std::mem::take(&mut *requests.borrow_mut())) {
            let answered = self.mod_request(&body);
            if !d2_mod::global_hooks().has_hooks(REPLY_HOOK) {
                continue;
            }
            let mut reply = json!({ "to": from, "id": body.get("id"), "op": body.get("op") });
            match answered {
                Ok(result) => reply["result"] = result,
                Err(error) => reply["error"] = Value::from(error),
            }
            crate::mod_hooks::tell(REPLY_HOOK, reply);
        }
    }

    fn mod_player(&self, body: &Map<String, Value>) -> Result<usize, String> {
        let guid = id(body, "player")?;
        self.game.clients.iter().position(|client| client.guid == guid)
            .filter(|&index| self.slots.get(index).is_some_and(Option::is_some))
            .ok_or_else(|| format!("no hero {guid} in the game"))
    }

    fn mod_request(&mut self, body: &Map<String, Value>) -> Result<Value, String> {
        let op = text(body, "op")?;
        match op {
            "session" => Ok(json!({
                "frame": self.game.frame,
                "difficulty": self.difficulty,
                "expansion": self.expansion,
                "own_game": self.session_policy.is_player_owned(),
                "host": self.seated_host(),
            })),
            "players" => {
                let players = (0..self.slots.len()).filter_map(|index| {
                    let (guid, (x, y), room) = self.debug_player_unit(index).ok()?;
                    let client = &self.game.clients[index];
                    let unit = self.area.st.units.iter().find(|unit| unit.client == Some(index))?;
                    Some(json!({
                        "unit": [UNIT_PLAYER, guid], "name": String::from_utf8_lossy(&client.char_name).trim_end_matches(char::from(0)), "class": client.class, "level": unit.stat(stat::LEVEL),
                        "act": self.client_act(index), "area": self.room_level(room as usize), "x": x, "y": y,
                    }))
                });
                Ok(Value::Array(players.collect()))
            }
            // Those of a kind, or all within `range` of a unit.
            "units" => {
                let kind = body.get("kind").and_then(Value::as_u64);
                let around = match body.get("near") {
                    Some(_) => Some((self.area.unit_place(unit(body, "near")?).ok_or("no such unit")?, whole_or(body, "range", 40)?)),
                    None => None,
                };
                let near = |at: (i32, i32)| around.is_none_or(|((x, y), range)| (at.0 - x).abs().max((at.1 - y).abs()) <= range);
                let units = self.area.st.units.iter()
                    .filter(|unit| kind.is_none_or(|kind| u64::from(unit.kind) == kind) && unit.room.is_some() && near(unit.pos));
                Ok(Value::Array(units.take(MAX_UNITS).map(crate::monster::live::unit_facts).collect()))
            }
            "unit" => self.area.unit_of(unit(body, "unit")?).map(crate::monster::live::unit_facts).ok_or_else(|| "no such unit".into()),
            "stats" => {
                let unit = self.area.unit_of(unit(body, "unit")?).ok_or("no such unit")?;
                Ok(unit.stat_totals().into_iter().map(|(key, value)| json!([key.stat(), key.layer(), value])).collect())
            }
            "stat" => {
                let who = unit(body, "unit")?;
                let key = StatKey::new(whole(body, "stat")? as u32, whole_or(body, "param", 0)? as u32);
                let found = self.area.unit_of(who).ok_or("no such unit")?;
                let (unit, client) = (found.id, found.client);
                let own = found.base_stats().get(&key).copied().unwrap_or(0);
                let new = match (body.contains_key("set"), body.contains_key("add")) {
                    (true, _) => Some(whole(body, "set")?),
                    (_, true) => Some(own.saturating_add(whole(body, "add")?)),
                    _ => None,
                };
                match (new, client) {
                    (Some(value), Some(index)) => self.write_own_stats(index, unit, &[(u16::try_from(key.stat()).map_err(|_| "stat is out of range")?, value)]),
                    (Some(value), None) => self.area.st.units[unit as usize].set(key, value),
                    _ => {}
                }
                Ok(json!(self.area.st.units[unit as usize].stat(key)))
            }
            "set-state" | "end-state" | "cast" | "damage" | "heal" | "missile" | "kill" | "skills" => {
                let who = unit(body, "unit")?;
                let target = if body.contains_key("target") { Some(unit(body, "target")?) } else { None };
                let request = match op {
                    "set-state" => UnitOp::State {
                        state: whole(body, "state")? as u32,
                        frames: whole(body, "frames")?,
                        stat: whole_or(body, "stat", -1)?,
                        value: whole_or(body, "value", 0)?,
                    },
                    "end-state" => UnitOp::EndState(whole(body, "state")? as u32),
                    "cast" => UnitOp::Cast { skill: whole(body, "skill")?, level: whole_or(body, "level", 1)? },
                    "missile" => UnitOp::Missile {
                        missile: whole(body, "missile")? as usize,
                        skill: whole_or(body, "skill", 0)?,
                        level: whole_or(body, "level", 1)?,
                        aim: (whole(body, "x")?, whole(body, "y")?),
                    },
                    "damage" => UnitOp::Damage { kind: text(body, "type").unwrap_or("physical").to_owned(), amount: whole(body, "amount")? },
                    "heal" => UnitOp::Heal(whole(body, "amount")?),
                    "kill" => UnitOp::Kill,
                    _ => UnitOp::Skills,
                };
                let done = self.area.with_game_ctx(Some(&mut self.game), |ctx| ctx.mod_unit_op(who, target, request));
                self.area.sync_players_out(&mut self.game);
                done
            }
            "items" => {
                let player = id(body, "player")?;
                let items = self.with_mod_bridge(None, |bridge| bridge.player_items(player)).map_err(|error| error.to_string())?;
                serde_json::to_value(items).map_err(|error| error.to_string())
            }
            "belt" => {
                let player = id(body, "player")?;
                let belt = self.with_mod_bridge(None, |bridge| bridge.belt_slots(player)).map_err(|error| error.to_string())?;
                serde_json::to_value(belt).map_err(|error| error.to_string())
            }
            "move-item" => {
                let to: ItemLocation = serde_json::from_value(body.get("to").cloned().unwrap_or_default()).map_err(|error| format!("to: {error}"))?;
                let cell = |key| whole_or(body, key, 0).and_then(|at| u8::try_from(at).map_err(|_| format!("{key} is a cell")));
                let request = MoveItemRequest { player_unit_id: id(body, "player")?, item_unit_id: id(body, "item")?, to, x: cell("x")?, y: cell("y")? };
                let moved = self.with_mod_bridge(None, |bridge| bridge.move_item(request)).map_err(|error| error.to_string())?;
                serde_json::to_value(moved).map_err(|error| error.to_string())
            }
            "destroy-item" => {
                let index = self.mod_player(body)?;
                let item = id(body, "item")?;
                self.area.consume_stored_item(&mut self.game, index, item);
                Ok(Value::Null)
            }
            // The same operations a test host offers, for one hero.
            "make-monster" | "make-item" | "make-kit" | "warp" => {
                let index = self.mod_player(body)?;
                let peer = self.slots[index].as_ref().ok_or("the hero is gone")?.peer;
                let command = debug_ops::operation(&op.replace("make-", "spawn-"), body)?;
                self.debug_command(peer, &command).map(|reply| Value::Object(debug_ops::fields(reply)))
            }
            "experience" => {
                let index = self.mod_player(body)?;
                let amount = body.get("amount").and_then(Value::as_u64).ok_or("amount is a whole number")?;
                self.grant_experience(index, amount);
                Ok(Value::Null)
            }
            "waypoints" => {
                let index = self.mod_player(body)?;
                self.dev_unlock_all_waypoints(index, &[]).map(Value::from).map_err(|(_, why)| why)
            }
            // One word of the quest record of this difficulty; `set` writes it.
            "quest" => {
                let index = self.mod_player(body)?;
                let word = usize::try_from(whole(body, "word")?).map_err(|_| "word is 0 or more")?;
                let new = match body.get("set") {
                    None => None,
                    Some(bits) => Some(bits.as_u64().and_then(|bits| u16::try_from(bits).ok()).ok_or("set is 0 to 65535")?),
                };
                let quests = self.area.quests_mut().ok_or("the game has no quests")?;
                let player = quests.player_by_client(index).ok_or("the hero has no quests")?;
                let slot = quests.players[player].record.get_mut(word).ok_or("no such quest word")?;
                if let Some(bits) = new {
                    *slot = bits;
                }
                let bits = *slot;
                if new.is_some() {
                    self.area.refresh_quest_data(&mut self.game, index);
                }
                Ok(json!(bits))
            }
            // A line in the chat, for one hero or all.
            "say" => {
                let line = text(body, "text")?;
                let index = if body.contains_key("player") { Some(self.mod_player(body)?) } else { None };
                self.send_system_chat(index, line.as_bytes());
                Ok(Value::Null)
            }
            // A sound at a unit, for one hero or all.
            "sound" => {
                let at = unit(body, "unit")?;
                let sound = u16::try_from(whole(body, "sound")?).map_err(|_| "sound is out of range")?;
                let message = ServerMessage::PlaySound(s2c::PlaySound { unit_type: at.0 as u8, unit_id: at.1, sound }).encode();
                let only = if body.contains_key("player") { Some(self.mod_player(body)?) } else { None };
                for (index, client) in self.game.clients.iter_mut().enumerate() {
                    if only.is_none_or(|only| only == index) && client.unit.is_some() {
                        client.queue_packet(&message);
                    }
                }
                Ok(Value::Null)
            }
            other => Err(format!("unknown op {other:?}")),
        }
    }
}
