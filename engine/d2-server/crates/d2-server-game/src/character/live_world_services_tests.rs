//! A small mod for each service: it asks through the hooks only, as a mod in a package does.

use std::sync::{Arc, Mutex};
use std::thread;

use d2_mod::{HookFlow, HookHandle, Phase};
use serde_json::{Value, json};

use super::*;
use crate::character::live_world::live_world_services::{self, REPLY_HOOK, REQUEST_HOOK};
use crate::mod_hooks;

const ZOMBIE: UnitId = 2;

/// A mod that listens to some hooks. Other tests share the registry, so it hears its own thread only.
struct TestMod {
    hooks: Vec<HookHandle>,
    heard: Arc<Mutex<Vec<Value>>>,
}

impl TestMod {
    fn new(on: &[&str], answer: impl Fn(&str, &mut Value) -> HookFlow + Send + Sync + Clone + 'static) -> Self {
        live_world_services::offer();
        let heard = Arc::new(Mutex::new(Vec::new()));
        let me = thread::current().id();
        let hooks = on.iter().map(|&hook| {
            let (heard, answer, name) = (heard.clone(), answer.clone(), hook.to_owned());
            d2_mod::global_hooks().register_json(hook, "service-test", Phase::Before, 0, move |payload| {
                if thread::current().id() != me {
                    return HookFlow::Continue;
                }
                heard.lock().unwrap().push(payload.clone());
                answer(&name, payload)
            })
        }).collect();
        Self { hooks, heard }
    }

    fn listener(on: &[&str]) -> Self {
        Self::new(on, |_, _| HookFlow::Continue)
    }

    fn take(&self) -> Vec<Value> {
        std::mem::take(&mut *self.heard.lock().unwrap())
    }

    /// Asks as a mod does, inside a frame, and gives the answer.
    fn ask(&self, world: &mut LiveWorld, mut request: Value) -> Result<Value, String> {
        self.take();
        let report = d2_mod::global_hooks().dispatch_json(REQUEST_HOOK, &mut request);
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        world.answer_mod_requests();
        let reply = self.take().into_iter().find(|reply| reply["op"] == request["op"]).expect("an answer");
        assert_eq!(reply["id"], request["id"]);
        match reply.get("error").and_then(Value::as_str) {
            Some(error) => Err(error.to_owned()),
            None => Ok(reply["result"].clone()),
        }
    }
}

impl Drop for TestMod {
    fn drop(&mut self) {
        for &hook in &self.hooks {
            d2_mod::global_hooks().deregister(hook);
        }
    }
}

fn zombie(world: &LiveWorld) -> Value {
    json!([1, world.area.st.units[ZOMBIE as usize].guid])
}

#[test]
fn a_mod_reads_the_game_its_heroes_and_units() {
    let mut world = synthetic_world();
    let mods = TestMod::listener(&[REPLY_HOOK]);
    let session = mods.ask(&mut world, json!({ "op": "session", "id": 7 })).unwrap();
    assert_eq!((&session["difficulty"], &session["expansion"]), (&json!(world.difficulty), &json!(world.expansion)));
    let players = mods.ask(&mut world, json!({ "op": "players" })).unwrap();
    assert_eq!(players[0]["name"], "HostHero");
    assert_eq!((&players[1]["unit"], &players[1]["level"]), (&json!([0, 2]), &json!(2)));
    let who = zombie(&world);
    let all = mods.ask(&mut world, json!({ "op": "units", "kind": 1 })).unwrap();
    assert!(all.as_array().unwrap().iter().any(|unit| unit["unit"] == who), "{all}");
    let near = mods.ask(&mut world, json!({ "op": "units", "near": who, "range": 0 })).unwrap();
    assert_eq!(near[0]["unit"], who);
    assert!(mods.ask(&mut world, json!({ "op": "unit", "unit": [1, 999_999] })).is_err());
    assert!(mods.ask(&mut world, json!({ "op": "dance" })).unwrap_err().contains("dance"));
}

#[test]
fn a_mod_changes_stats_states_and_life() {
    let mut world = synthetic_world();
    let mods = TestMod::listener(&[REPLY_HOOK]);
    let hero = json!([0, HOST_GUID]);
    assert_eq!(mods.ask(&mut world, json!({ "op": "stat", "unit": hero, "stat": STAT_STRENGTH })), Ok(json!(20)));
    assert_eq!(mods.ask(&mut world, json!({ "op": "stat", "unit": hero, "stat": STAT_STRENGTH, "add": 5 })), Ok(json!(25)));
    let stats = mods.ask(&mut world, json!({ "op": "stats", "unit": hero })).unwrap();
    assert!(stats.as_array().unwrap().contains(&json!([STAT_STRENGTH, 0, 25])), "{stats}");

    let who = zombie(&world);
    mods.ask(&mut world, json!({ "op": "stat", "unit": who, "stat": stat::MAXHP, "set": 100 << 8 })).unwrap();
    mods.ask(&mut world, json!({ "op": "stat", "unit": who, "stat": stat::HITPOINTS, "set": 50 << 8 })).unwrap();
    assert_eq!(mods.ask(&mut world, json!({ "op": "heal", "unit": who, "amount": 20 })), Ok(json!(20)));
    let hit = mods.ask(&mut world, json!({ "op": "damage", "unit": hero, "target": who, "type": "fire", "amount": 30 })).unwrap();
    let left = mods.ask(&mut world, json!({ "op": "unit", "unit": who })).unwrap();
    assert_eq!((hit, &left["life"]), (json!(30), &json!(40)));
    assert!(mods.ask(&mut world, json!({ "op": "damage", "unit": hero, "target": who, "type": "love", "amount": 1 })).is_err());
    mods.ask(&mut world, json!({ "op": "kill", "unit": who, "target": hero })).unwrap();
    assert!(world.area.st.units[ZOMBIE as usize].dead());
}

#[test]
fn a_mod_speaks_to_one_hero_or_to_all() {
    let mut world = synthetic_world();
    let mods = TestMod::listener(&[REPLY_HOOK]);
    mods.ask(&mut world, json!({ "op": "say", "player": GUEST_GUID, "text": "for you" })).unwrap();
    assert_eq!(system_chats(&drain_packets(&mut world, GUEST_PEER)), ["for you"]);
    assert!(drain_packets(&mut world, HOST_PEER).is_empty());
    mods.ask(&mut world, json!({ "op": "sound", "unit": [0, HOST_GUID], "sound": 77 })).unwrap();
    for peer in [HOST_PEER, GUEST_PEER] {
        assert!(!drain_packets(&mut world, peer).is_empty(), "both hear it");
    }
    assert!(mods.ask(&mut world, json!({ "op": "say", "player": 99, "text": "nobody" })).is_err());
}

#[test]
fn a_mod_changes_or_stops_a_hit_roll_and_a_price_of_mana() {
    let mut world = synthetic_world();
    let host = world.player_unit_id(0).unwrap();
    let _mods = TestMod::new(&[mod_hooks::HIT_ROLL, mod_hooks::SKILL_COST], |hook, asked| {
        if hook == mod_hooks::HIT_ROLL {
            assert_eq!(asked["attacker"], json!([0, HOST_GUID]));
            asked["chance"] = json!(asked["chance"].as_i64().unwrap() / 2);
            return HookFlow::Continue;
        }
        asked["mana"] = json!(10 << 8);
        HookFlow::Continue
    });
    let (chance, mana) = world.area.with_ctx(|ctx| {
        let chance = crate::monster::hit::HitHost::hit_chance_of_mods(ctx, host, ZOMBIE, 80);
        assert!(ctx.deduct_mana_cost(host, 30 << 8));
        (chance, ctx.u(host).stat(cstat::MANA))
    });
    assert_eq!((chance, mana), (40, 50 << 8));
}

#[test]
fn a_frame_is_told_as_events() {
    let mut world = synthetic_world();
    let mods = TestMod::listener(&[mod_hooks::EVENTS, REPLY_HOOK]);
    world.drain_history();
    let first = mods.take();
    let who = zombie(&world);
    let events = first[0]["events"].as_array().unwrap();
    assert!(events.iter().any(|event| event["event"] == "unit" && event["unit"] == who), "{events:?}");
    let before = world.area.st.units[ZOMBIE as usize].stat(stat::HITPOINTS);
    world.area.st.units[ZOMBIE as usize].set(stat::HITPOINTS, before + 256);
    world.drain_history();
    let events = mods.take()[0]["events"].clone();
    assert_eq!(events, json!([{ "event": "life", "unit": who, "before": before, "life": before + 256 }]));
    world.drain_history();
    assert!(mods.take().is_empty(), "a quiet frame says nothing");
}

#[test]
fn a_mod_cannot_flood_the_game_with_requests() {
    let _mods = TestMod::listener(&[REPLY_HOOK]);
    let refused = (0..5000).filter(|_| {
        let mut request = json!({ "op": "session" });
        !d2_mod::global_hooks().dispatch_json(REQUEST_HOOK, &mut request).errors.is_empty()
    });
    assert_eq!(refused.count(), 5000 - 4096);
    synthetic_world().answer_mod_requests();
}
