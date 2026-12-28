//! The five acts of ESR played over the wire: every quest is started, fought, turned in and rewarded by the packets of a
//! player. Debug commands only shorten the ways and the fights.

use super::play::{Player, veteran_with};
use super::*;

#[path = "esr_hirelings.rs"]
mod hirelings;
#[path = "esr_ubers.rs"]
mod ubers;
#[path = "esr_zones.rs"]
mod zones;

const COMPLETED: i64 = 1;
const MONSTER: u32 = 1;
const OBJECT: u32 = 2;
const ITEM: u32 = 4;
const WARP: u32 = 5;
const NEW_SKILLS: u32 = 5;
const SORCERESS: usize = 1;

#[derive(Clone, Debug)]
struct Unit {
    kind: u32,
    /// The class, or an item's code.
    class: String,
    guid: u32,
    at: (u16, u16),
    /// The mode, an item's quality or a portal's level.
    mode: u32,
}

impl Player {
    fn lines(&mut self, op: &str) -> Vec<Vec<String>> {
        let reply = self.debug(json!({"op": op}));
        reply["lines"].as_str().unwrap().lines().map(|line| line.split(' ').map(String::from).collect()).collect()
    }

    fn units(&mut self) -> Vec<Unit> {
        self.lines("units").into_iter().map(|line| {
            let number = |at: usize| line[at].parse().unwrap();
            Unit { kind: number(0), class: line[1].clone(), guid: number(2), at: (number(3) as u16, number(4) as u16), mode: number(5) }
        }).collect()
    }

    /// How many of the unique item `name` lie on the ground of this level. Ordinary loot can hold others of its code.
    fn uniques(&mut self, name: &str) -> usize {
        self.lines("units").iter().filter(|line| line[0] == "4" && line[6..].join(" ") == name).count()
    }

    fn level(&mut self) -> i64 {
        self.debug(json!({"op": "player"}))["level"].as_i64().unwrap()
    }

    fn stat(&mut self, stat: u32) -> i64 {
        self.debug(json!({"op": "stat", "stat": stat}))["value"].as_i64().unwrap()
    }

    fn quest(&mut self, word: usize) -> i64 {
        self.debug(json!({"op": "quests"}))["words"][word].as_i64().unwrap()
    }

    #[track_caller]
    fn completed(&mut self, word: usize, what: &str) {
        let quest = self.quest(word);
        assert!(quest & COMPLETED != 0, "{what}: quest {word} is {quest:#x}");
        eprintln!("ESR PASS {what}");
    }

    /// Stands next to a point of the act.
    fn go(&mut self, (x, y): (u16, u16)) -> bool {
        let went = self.control.debug_quietly(json!({"op": "go", "name": self.name, "x": x, "y": y})).is_some();
        if went {
            self.wait(120);
        }
        went
    }

    fn warp(&mut self, level: i64) {
        self.debug(json!({"op": "warp", "level": level}));
        // The first visit builds the act.
        for _ in 0..100 {
            self.wait(300);
            if self.level() == level {
                break;
            }
        }
        assert_eq!(self.level(), level, "arrived");
        self.refill();
        self.wait(300);
    }

    /// The rooms of the level: a corner and the size.
    fn rooms(&mut self) -> Vec<[u16; 4]> {
        let rooms = self.debug(json!({"op": "rooms"}));
        let sides: Vec<u16> = rooms["rooms"].as_array().unwrap().iter().map(|value| value.as_i64().unwrap() as u16).collect();
        sides.chunks_exact(4).map(|room| [room[0], room[1], room[2], room[3]]).collect()
    }

    /// Goes through the level from room to room until `stop`. Only the rooms around the player are loaded, so the way
    /// to the nearest new one leads through the others.
    fn tour(&mut self, mut stop: impl FnMut(&mut Self) -> bool) {
        let rooms = self.rooms();
        let touch = |a: [u16; 4], b: [u16; 4]| (0..2).all(|k| a[k] <= b[k] + b[k + 2] && b[k] <= a[k] + a[k + 2]);
        let (x, y) = self.at();
        let Some(mut here) = rooms.iter().position(|&room| touch(room, [x, y, 0, 0])) else { return };
        // The rooms seen, and those without a place to stand.
        let (mut seen, mut shut) = (BTreeSet::new(), BTreeSet::new());
        loop {
            // The way back from each room reached.
            let mut from = BTreeMap::from([(here, here)]);
            let mut queue = std::collections::VecDeque::from([here]);
            let mut next = None;
            while let Some(at) = queue.pop_front() {
                if !seen.contains(&at) {
                    next = Some(at);
                    break;
                }
                for to in (0..rooms.len()).filter(|to| touch(rooms[at], rooms[*to])) {
                    if !shut.contains(&to) && !from.contains_key(&to) {
                        from.insert(to, at);
                        queue.push_back(to);
                    }
                }
            }
            let Some(goal) = next else { break };
            let mut way = vec![goal];
            while from[way.last().unwrap()] != *way.last().unwrap() {
                way.push(from[way.last().unwrap()]);
            }
            for &room in way.iter().rev() {
                if room == here && room != goal {
                    continue;
                }
                let [x, y, wide, high] = rooms[room];
                let points = [(2, 2), (1, 1), (3, 3), (1, 3), (3, 1)];
                if !points.iter().any(|at| self.go((x + wide * at.0 / 4, y + high * at.1 / 4))) {
                    shut.insert(room);
                    if room == here {
                        seen.insert(room);
                    }
                    break;
                }
                here = room;
                self.refill();
            }
            if here == goal {
                seen.insert(goal);
                let mode = self.debug(json!({"op": "player"}))["mode"].as_i64().unwrap();
                assert!(mode != 0 && mode != 17, "the player died in level {}", self.level());
                if stop(self) {
                    return;
                }
            }
        }
        if seen.len() < rooms.len() {
            eprintln!("ESR DATA level {} has {} rooms out of reach, {} without a place", self.level(), rooms.len() - seen.len(), shut.len());
        }
    }

    /// Walks the rooms of the level until `wanted` picks a unit, and stands next to it.
    fn seek(&mut self, wanted: impl Fn(&Unit) -> bool) -> Option<Unit> {
        let find = |player: &mut Self| player.units().into_iter().find(&wanted);
        let mut found = find(self);
        if found.is_none() {
            self.tour(|player| {
                found = find(player);
                found.is_some()
            });
        }
        let unit = found?;
        if ![(2, 2), (0, 0), (3, 0), (0, 3)].iter().any(|step| self.go((unit.at.0 + step.0, unit.at.1 + step.1))) {
            eprintln!("ESR DATA no place next to {unit:?}");
        }
        Some(unit)
    }

    #[track_caller]
    fn find(&mut self, kind: u32, class: u32) -> Unit {
        // Not the bodies.
        let found = self.seek(|unit| unit.kind == kind && unit.class == class.to_string() && (kind != MONSTER || ![0, 12].contains(&unit.mode)));
        let level = self.level();
        found.unwrap_or_else(|| panic!("no unit {kind}:{class} in level {level}; there are {:?}", self.units()))
    }

    /// Talks to an NPC of the town and hears everything it says.
    #[track_caller]
    fn talk(&mut self, class: u32) -> Unit {
        let npc = self.find(MONSTER, class);
        self.hear(&npc);
        self.wire.send(ClientMessage::NpcCancel(c2s::NpcCancel { unit_type: MONSTER, unit_id: npc.guid }));
        self.wait(400);
        npc
    }

    #[track_caller]
    fn talk_in(&mut self, town: i64, class: u32) {
        self.warp(town);
        self.talk(class);
    }

    /// Interacts with a unit and answers each of its messages.
    fn hear(&mut self, unit: &Unit) -> Vec<u16> {
        self.wire.seen.clear();
        self.interact(unit);
        if unit.kind == MONSTER {
            self.wire.send(ClientMessage::NpcInit(c2s::NpcInit { unit_type: MONSTER, unit_id: unit.guid }));
            self.wait(300);
        }
        let messages: Vec<u16> = self.wire.seen.iter().filter_map(|m| match m {
            Msg::Server(ServerMessage::NpcInfo(info)) if info.unit_id == unit.guid => Some(info.entries.iter().take(info.count.into()).map(|entry| entry.string_id)),
            _ => None,
        }).flatten().collect();
        eprintln!("ESR DATA {} {} says {messages:x?}", unit.kind, unit.class);
        for &message in &messages {
            self.wire.send(ClientMessage::QuestMessage(c2s::QuestMessage { npc_id: unit.guid, message: message.into() }));
            self.wait(150);
        }
        messages
    }

    fn interact(&mut self, unit: &Unit) {
        self.wire.send(ClientMessage::Interact(c2s::Interact { unit_type: unit.kind, unit_id: unit.guid }));
        self.wait(700);
    }

    /// Stands within reach of the object `class`. The place next to it can be taken, and the free one be far away.
    #[track_caller]
    fn stand_at(&mut self, class: u32) -> Unit {
        let object = self.find(OBJECT, class);
        for (x, y) in [(2, 2), (4, 0), (0, 4), (-4, 0), (0, -4), (6, 6), (-6, 6), (6, -6), (-6, -6)] {
            let at = self.at();
            if at.0.abs_diff(object.at.0).max(at.1.abs_diff(object.at.1)) <= 8 {
                return object;
            }
            self.go((object.at.0.wrapping_add_signed(x), object.at.1.wrapping_add_signed(y)));
        }
        panic!("no place at {object:?}, player at {:?}", self.at());
    }

    /// Uses the object `class` of this level.
    #[track_caller]
    fn operate(&mut self, class: u32) -> Unit {
        let object = self.find(OBJECT, class);
        // A hit stops the hand, so a disturbed player tries again. Some stand at a wall and open to one side only.
        for (x, y) in [(0, 0), (0, 0), (3, -3), (-3, 3), (-3, -3), (4, 0), (0, 4), (-4, 0), (0, -4)] {
            self.slay_all_near();
            if (x, y) != (0, 0) {
                self.go((object.at.0.wrapping_add_signed(x), object.at.1.wrapping_add_signed(y)));
            }
            self.interact(&object);
            let mode = self.units().into_iter().find(|unit| unit.guid == object.guid && unit.kind == OBJECT).map(|unit| unit.mode);
            eprintln!("ESR DATA object {class} at {:?} went from mode {} to {mode:?}, player at {:?}", object.at, object.mode, self.at());
            if mode != Some(object.mode) {
                break;
            }
        }
        object
    }

    /// Kills the monster `class` of this level.
    #[track_caller]
    fn slay(&mut self, class: u32) -> Unit {
        let monster = self.find(MONSTER, class);
        self.has_level(&monster);
        self.debug(json!({"op": "kill", "guid": monster.guid}));
        self.wait(1500);
        monster
    }

    /// A boss has the level of its own row for this difficulty, not that of the area.
    #[track_caller]
    fn has_level(&mut self, monster: &Unit) {
        let level = self.debug(json!({"op": "monster", "guid": monster.guid}))["level"].as_i64().unwrap();
        let area = self.level();
        eprintln!("ESR DATA monster {} in level {area} has level {level}", monster.class);
        let table = super::play::read_table("monstats.txt");
        let row = table.iter().find(|row| row["*hcIdx"] == monster.class).unwrap();
        if row["boss"] == "1" {
            // One placed as a super unique has three levels more, as every unique monster.
            let unique = super::play::read_table("superuniques.txt").iter().any(|unique| unique["Class"] == row["Id"]);
            let own: i64 = row[["Level", "Level(N)", "Level(H)"][self.difficulty]].parse().unwrap();
            assert!(level == own || unique && level == own + 3, "{} has level {level}, not {own}", row["Id"]);
        }
    }

    /// Kills every monster `class` of the level: a boss shares it with its lesser kin.
    fn slay_every(&mut self, class: u32) {
        let mut killed = 0;
        self.tour(|player| {
            for monster in player.units().into_iter().filter(|unit| unit.kind == MONSTER && unit.class == class.to_string() && unit.mode != 12) {
                player.go(monster.at);
                player.debug(json!({"op": "kill", "guid": monster.guid}));
                killed += 1;
            }
            false
        });
        assert!(killed > 0, "no {class}");
        self.wait(1500);
    }

    /// Kills every enemy around, and what comes after it.
    fn slay_all_near(&mut self) -> usize {
        let mut killed = 0;
        for monster in self.units().into_iter().filter(|unit| unit.kind == MONSTER && unit.mode != 12 && unit.mode != 0) {
            killed += usize::from(self.control.debug_quietly(json!({"op": "kill", "name": self.name, "guid": monster.guid})).is_some());
        }
        killed
    }

    /// Kills everything in the level, as often as something is left.
    fn clear_level(&mut self) {
        for _ in 0..4 {
            let mut killed = 0;
            self.tour(|player| {
                killed += player.slay_all_near();
                false
            });
            self.wait(500);
            if killed == 0 {
                break;
            }
        }
        let level = self.level().to_string();
        let count = self.lines("quests").into_iter().find(|line| line[0] == level);
        eprintln!("ESR DATA level, monsters, kills, visited rooms, rooms: {count:?}");
    }

    /// Picks the item `code` up from the ground of this room into the backpack.
    #[track_caller]
    fn pick_up(&mut self, code: &str) -> u32 {
        let mut item = None;
        // A chest or a monster lets go of it at the end of its animation.
        for _ in 0..16 {
            self.wait(500);
            item = self.units().into_iter().find(|unit| unit.kind == ITEM && unit.class == code);
            if item.is_some() {
                break;
            }
        }
        let item = item.unwrap_or_else(|| panic!("no {code} on the ground: {:?}", self.units()));
        self.go(item.at);
        self.wire.send(ClientMessage::PickupItem(c2s::PickupItem { unit_type: ITEM, unit_id: item.guid, to_cursor: 0 }));
        self.wait(500);
        self.carried(code)
    }

    fn holds(&mut self, code: &str) -> Option<u32> {
        self.lines("items").into_iter().find(|line| line[1] == code).map(|line| line[0].parse().unwrap())
    }

    #[track_caller]
    fn carried(&mut self, code: &str) -> u32 {
        self.holds(code).unwrap_or_else(|| {
            let player = self.debug(json!({"op": "player"}));
            panic!("{code} is not carried: {:?}, player {player}", self.lines("items"))
        })
    }

    fn use_item(&mut self, code: &str) {
        let item_id = self.carried(code);
        let (x, y) = self.at();
        self.wire.send(ClientMessage::UseItem(c2s::UseItem { item_id, x: x.into(), y: y.into() }));
        self.wait(600);
    }

    /// Lifts a carried item with the mouse.
    fn lift(&mut self, code: &str) -> u32 {
        let item_id = self.carried(code);
        // Picked up with empty hands, a weapon, a cap or an amulet is worn at once.
        if self.lines("items").iter().any(|line| line[0] == item_id.to_string() && line[2] == "1") {
            let body_loc = match code { "vip" => 2, "cap" => 1, _ => 4 };
            self.wire.send(ClientMessage::PickupBodyItem(c2s::PickupBodyItem { body_loc }));
        } else {
            self.wire.send(ClientMessage::PickupBufferItem(c2s::PickupBufferItem { item_id }));
        }
        self.wait(300);
        item_id
    }

    /// Puts `parts` into the Cube and transmutes them.
    fn cube(&mut self, parts: &[&str]) {
        let cube_id = self.carried("box");
        for part in parts {
            let item_id = self.lift(part);
            self.wire.send(ClientMessage::ItemToCube(c2s::ItemToCube { item_id, cube_id }));
            self.wait(300);
        }
        self.wire.send(ClientMessage::UiButton(c2s::UiButton { button: 0x18, param_high: 0, param_low: 0 }));
        self.wait(500);
    }

    /// Holds an item in the right hand.
    fn wield(&mut self, code: &str) {
        let item_id = self.carried(code);
        let in_cube = self.lines("items").iter().any(|line| line[0] == item_id.to_string() && line[3] == "3");
        if in_cube {
            // Nothing can be taken out of a closed cube.
            self.use_item("box");
        }
        self.lift(code);
        if in_cube {
            self.wire.send(ClientMessage::UiButton(c2s::UiButton { button: 0x17, param_high: 0, param_low: 0 }));
        }
        self.wire.send(ClientMessage::ItemToBody(c2s::ItemToBody { item_id, body_loc: 4 }));
        self.wait(500);
    }

    /// Lets the NPC `class` work on a weapon until the quest `quest` is done. A plain weapon can
    /// have sockets from the start, and then it is refused. Gives the weapon's code.
    #[track_caller]
    fn serve(&mut self, class: u32, quest: usize) -> &'static str {
        for code in ["hax", "axe", "2ax", "mpi", "wax"] {
            self.receive(code);
            let npc = self.find(MONSTER, class);
            self.hear(&npc);
            let item_id = self.lift(code);
            self.wire.send(ClientMessage::NpcTrade(c2s::NpcTrade { action: 0, npc_id: npc.guid, item_id }));
            self.wait(500);
            self.wire.send(ClientMessage::NpcCancel(c2s::NpcCancel { unit_type: MONSTER, unit_id: npc.guid }));
            self.wait(300);
            if self.quest(quest) & 1 != 0 {
                return code;
            }
            // A refused weapon stays on the cursor.
            self.wire.send(ClientMessage::DropItem(c2s::DropItem { item_id }));
            self.wait(500);
        }
        panic!("{class} refuses every weapon");
    }

    /// Goes through the portal or door `object` to `level`.
    #[track_caller]
    fn enter(&mut self, object: &Unit, level: i64) {
        // Some stand in a wall and open to one side only.
        for (x, y) in [(2, 2), (4, 0), (0, 4), (-4, 0), (0, -4)] {
            self.slay_all_near();
            self.go((object.at.0.wrapping_add_signed(x), object.at.1.wrapping_add_signed(y)));
            self.interact(object);
            self.wait(1500);
            if self.level() == level {
                break;
            }
            eprintln!("ESR DATA {} {} at {:?} stays shut for the player at {:?}", object.class, object.guid, object.at, self.at());
        }
        self.arrives(level);
    }

    /// Travels with the NPC `class` to the town `level`.
    #[track_caller]
    fn travel(&mut self, class: u32, level: i64) {
        let npc = self.find(MONSTER, class);
        self.hear(&npc);
        self.wire.send(ClientMessage::NpcTrade(c2s::NpcTrade { action: 0, npc_id: npc.guid, item_id: 0 }));
        self.arrives(level);
    }

    #[track_caller]
    fn arrives(&mut self, level: i64) {
        for _ in 0..100 {
            self.wait(300);
            if self.level() == level {
                self.wait(500);
                eprintln!("ESR PASS arrived in level {level}");
                return;
            }
        }
        panic!("still in level {}", self.level());
    }
}

const DIFFICULTIES: [&str; 3] = ["normal", "nightmare", "hell"];

/// A level 99 Sorceress in `difficulty` whose first `words` quests of it are done.
pub(super) fn hero(difficulty: &str, words: usize) -> Player {
    let mut player = hero_of(SORCERESS, difficulty, words);
    if player.difficulty > 0 {
        // The monsters of Nightmare and Hell kill a player who only stands there: take most of the damage away.
        let guard = [(34, 30_000), (35, 30_000), (36, 50), (37, 75), (39, 300), (41, 300), (43, 300), (45, 300), (110, 100)];
        for (stat, value) in guard {
            player.debug(json!({"op": "stat", "stat": stat, "set": value}));
        }
    }
    player
}

fn hero_of(class: usize, difficulty: &str, words: usize) -> Player {
    let mut player = veteran_with(class, difficulty, |save| finish_quests(save, class, difficulty, words));
    player.difficulty = DIFFICULTIES.iter().position(|name| *name == difficulty).unwrap();
    player.wait(500);
    player
}

fn finish_quests(save: &mut D2rSave, class: usize, difficulty: &str, words: usize) {
    let at = DIFFICULTIES.iter().position(|name| *name == difficulty).unwrap();
    // The first kill sets the level that the experience allows.
    let table = super::play::read_table("experience.txt");
    let experience: u64 = table.iter().find(|row| row["Level"] == "98").unwrap()[CLASSES[class]].parse().unwrap();
    let stats = &mut save.stats.stats;
    let mut own = stats[0].clone();
    (own.id, own.value) = (13, Some(experience as _));
    stats.retain(|stat| stat.id != 13);
    stats.push(own);
    stats.sort_by_key(|stat| stat.id);
    save.head.header.progression = 5 * at as u8;
    for (index, record) in save.head.quests.records.iter_mut().enumerate() {
        record.words.fill(0);
        let done = if index < at { 41 } else if index == at { words } else { 0 };
        record.words[..done].fill(COMPLETED as u16);
    }
}

macro_rules! acts {
    ($($test:ident $act:ident $difficulty:literal),*) => {$(
        #[test]
        #[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
        fn $test() {
            $act($difficulty);
        }
    )*};
}

acts!(
    esr_quests_act_1 act_1 "normal", esr_quests_act_2 act_2 "normal", esr_quests_act_3 act_3 "normal",
    esr_quests_act_4 act_4 "normal", esr_quests_act_5 act_5 "normal",
    esr_nightmare_quests_act_1 act_1 "nightmare", esr_nightmare_quests_act_2 act_2 "nightmare", esr_nightmare_quests_act_3 act_3 "nightmare",
    esr_nightmare_quests_act_4 act_4 "nightmare", esr_nightmare_quests_act_5 act_5 "nightmare",
    esr_hell_quests_act_1 act_1 "hell", esr_hell_quests_act_2 act_2 "hell", esr_hell_quests_act_3 act_3 "hell",
    esr_hell_quests_act_4 act_4 "hell", esr_hell_quests_act_5 act_5 "hell"
);

fn act_1(difficulty: &str) {
    let [akara, kashya, charsi, cain, warriv] = [0x94, 0x96, 0x9a, 0x109, 0x9b];
    let mut player = hero(difficulty, 0);
    let player = &mut player;
    for npc in [warriv, akara, kashya, charsi] {
        player.talk(npc);
    }
    // The Den of Evil.
    player.talk(akara);
    player.warp(8);
    // The last kill counts only when every room has been seen.
    player.tour(|_| false);
    player.clear_level();
    player.warp(1);
    let points = player.stat(NEW_SKILLS);
    player.talk(akara);
    player.completed(1, "Den of Evil");
    assert_eq!(player.stat(NEW_SKILLS), points + 1, "a skill point");

    player.talk(kashya);
    player.warp(17);
    player.slay(0x10b);
    player.warp(1);
    player.talk(kashya);
    player.completed(2, "Sisters' Burial Grounds");

    // The Search for Cain.
    player.talk(akara);
    player.warp(5);
    player.operate(0x1e);
    player.pick_up("bks");
    player.warp(1);
    player.talk(akara);
    player.carried("bkd");
    player.warp(4);
    player.wire.seen.clear();
    player.use_item("bkd");
    let order = player.wire.seen.iter().find_map(|m| match m {
        Msg::Server(ServerMessage::QuestSpecial(quest)) => Some(format!("{quest:?}")),
        _ => None,
    });
    eprintln!("ESR DATA stones {order:?}");
    player.find(OBJECT, 0x11);
    // The wrong stones do nothing.
    for _ in 0..5 {
        for stone in 0x11..=0x15 {
            player.operate(stone);
        }
    }
    player.wait(4000);
    let portal = player.find(OBJECT, 60);
    player.enter(&portal, 38);
    player.operate(0x1a);
    player.wait(5000);
    player.warp(1);
    player.talk(cain);
    player.talk(akara);
    player.completed(4, "The Search for Cain");
    player.carried("rin");

    // The Forgotten Tower.
    player.warp(4);
    let tome = player.find(OBJECT, 8);
    player.interact(&tome);
    player.hear(&tome);
    player.warp(20);
    player.warp(25);
    player.clear_level();
    player.wait(3000);
    player.completed(5, "The Forgotten Tower");

    // Tools of the Trade.
    player.warp(1);
    player.talk(charsi);
    player.warp(28);
    player.operate(0x6c);
    player.pick_up("hdm");
    player.warp(1);
    player.talk(charsi);
    assert!(player.holds("hdm").is_none(), "Charsi takes the Malus");
    let made = player.serve(charsi, 3);
    let axe = player.lines("items").into_iter().find(|line| line[1] == made).unwrap_or_else(|| panic!("no axe comes back: {:?}, {:?}", player.lines("items"), player.units()));
    assert_eq!(axe[4], "6", "Charsi makes it rare");
    player.completed(3, "Tools of the Trade");

    // Sisters to the Slaughter.
    player.warp(37);
    player.slay(0x9c);
    player.warp(1);
    player.talk(warriv);
    player.completed(6, "Sisters to the Slaughter");
    player.travel(warriv, 40);
}

fn act_2(difficulty: &str) {
    let [atma, drognan, jerhyn, meshif, cain, tyrael] = [0xb0, 0xb1, 0xc9, 0xd2, 0xf4, 0xfb];
    let mut player = hero(difficulty, 8);
    let player = &mut player;
    player.warp(40);
    player.talk(jerhyn);
    // Radament's Lair.
    player.talk(atma);
    player.warp(49);
    player.slay(0xe5);
    player.pick_up("ass");
    player.warp(40);
    player.talk(atma);
    player.completed(9, "Radament's Lair");
    let points = player.stat(NEW_SKILLS);
    player.use_item("ass");
    assert_eq!(player.stat(NEW_SKILLS), points + 1, "the Book of Skill");

    // The Horadric Staff and the Tainted Sun.
    player.warp(60);
    player.operate(354);
    player.pick_up("box");
    player.warp(64);
    player.operate(356);
    player.pick_up("msf");
    player.warp(61);
    player.operate(149);
    player.pick_up("vip");
    player.warp(40);
    player.talk(cain);
    player.talk(drognan);
    player.completed(11, "The Tainted Sun");
    player.cube(&["msf", "vip"]);
    player.carried("hst");
    player.talk(cain);

    // The Arcane Sanctuary and the Summoner.
    player.talk(jerhyn);
    player.warp(74);
    player.slay(0xfa);
    let journal = player.find(OBJECT, 357);
    player.hear(&journal);
    player.wait(1500);
    let portal = player.find(OBJECT, 60);
    player.enter(&portal, 46);
    player.warp(40);
    for npc in [jerhyn, drognan, atma, cain] {
        player.talk(npc);
    }
    player.completed(13, "The Summoner");
    player.completed(12, "The Arcane Sanctuary");

    // The Seven Tombs.
    let mut orifice = None;
    for tomb in 66..=72 {
        player.warp(tomb);
        orifice = player.seek(|unit| unit.kind == OBJECT && unit.class == "152");
        if orifice.is_some() {
            break;
        }
    }
    let orifice = orifice.expect("one tomb has the orifice");
    player.interact(&orifice);
    let item_id = player.lift("hst");
    player.wire.send(ClientMessage::AnvilSlot(c2s::AnvilSlot { player_id: player.owner, anvil_id: orifice.guid, item_id, state: 3, zero_0f: 0 }));
    player.wait(12_000);
    player.completed(10, "The Horadric Staff");
    let door = player.find(OBJECT, 100);
    player.enter(&door, 73);
    player.slay(0xd3);
    player.wait(2000);
    player.talk(tyrael);
    player.wait(1500);
    let portal = player.find(OBJECT, 59);
    player.enter(&portal, 40);
    player.talk(jerhyn);
    player.talk(meshif);
    player.completed(14, "The Seven Tombs");
    player.travel(meshif, 75);
}

fn act_3(difficulty: &str) {
    let [hratli, ormus, asheara, alkor, meshif, cain] = [0xfd, 0xff, 0xfc, 0xfe, 0x108, 0xf5];
    let mut player = hero(difficulty, 16);
    let player = &mut player;
    player.warp(75);
    for npc in [hratli, ormus, asheara, alkor, cain] {
        player.talk(npc);
    }
    // The Golden Bird.
    player.warp(76);
    player.clear_level();
    let jade = player.seek(|unit| unit.class == "j34").expect("a unique monster drops the figurine");
    player.pick_up(&jade.class);
    for npc in [cain, meshif, cain] {
        player.talk_in(75, npc);
    }
    player.talk(alkor);
    player.warp(76);
    player.talk_in(75, alkor);
    let life = player.stat(7);
    player.use_item("xyz");
    assert!(player.stat(7) >= life + (20 << 8), "the Potion of Life");
    player.completed(20, "The Golden Bird");

    // The Blade of the Old Religion.
    player.talk(hratli);
    player.warp(78);
    player.operate(252);
    player.wait(3000);
    for _ in 0..4 {
        player.slay_all_near();
        player.wait(1500);
    }
    player.pick_up("g33");
    player.warp(75);
    for npc in [ormus, asheara, ormus] {
        player.talk(npc);
    }
    player.completed(19, "The Blade of the Old Religion");
    player.carried("rin");

    // Lam Esen's Tome.
    player.talk(alkor);
    player.warp(94);
    player.operate(193);
    player.pick_up("bbb");
    player.warp(75);
    let points = player.stat(4);
    player.talk(alkor);
    player.completed(17, "Lam Esen's Tome");
    assert_eq!(player.stat(4), points + 5, "five stat points");

    // Khalim's Will and the Blackened Temple.
    player.talk(cain);
    for (level, chest, relic) in [(85, 407, "qey"), (91, 406, "qbr"), (93, 405, "qhr")] {
        player.warp(level);
        player.operate(chest);
        player.pick_up(relic);
    }
    player.talk_in(75, ormus);
    player.warp(83);
    player.clear_level();
    let flail = player.seek(|unit| unit.class == "qf1").expect("the Council drops the flail");
    player.pick_up(&flail.class);
    if player.holds("box").is_none() {
        let cube = player.seek(|unit| unit.class == "box").expect("the Council drops a Cube");
        player.pick_up(&cube.class);
    }
    player.cube(&["qey", "qbr", "qhr", "qf1"]);
    player.wield("qf2");
    let orb = player.find(OBJECT, 404);
    for _ in 0..4 {
        player.slay_all_near();
        player.interact(&orb);
        player.wait(1500);
        let orb = player.units().into_iter().find(|unit| unit.guid == orb.guid);
        eprintln!("ESR DATA the orb {orb:?}, player at {:?} with {:?}", player.at(), player.lines("items"));
    }
    player.wait(3000);
    player.completed(18, "Khalim's Will");
    player.talk_in(75, cain);
    player.talk(ormus);
    player.completed(21, "The Blackened Temple");

    // The Guardian.
    player.warp(83);
    let stairs = player.find(WARP, 64);
    player.interact(&stairs);
    player.arrives(100);
    player.warp(102);
    player.slay(0xf2);
    player.pick_up("mss");
    player.wait(3000);
    let gate = player.find(OBJECT, 342);
    player.wait(8000);
    player.interact(&gate);
    player.arrives(103);
    player.completed(22, "The Guardian");
}

fn act_4(difficulty: &str) {
    let [tyrael, spirit, cain, halbu] = [0x16f, 0x196, 0xf6, 0x101];
    let mut player = hero(difficulty, 24);
    let player = &mut player;
    player.warp(103);
    for npc in [tyrael, halbu] {
        player.talk(npc);
    }
    // The Fallen Angel.
    player.warp(105);
    player.slay(256);
    player.wait(3000);
    player.talk(spirit);
    let points = player.stat(NEW_SKILLS);
    player.talk_in(103, tyrael);
    player.completed(25, "The Fallen Angel");
    assert_eq!(player.stat(NEW_SKILLS), points + 2, "two skill points");

    // Hell's Forge.
    player.talk(cain);
    player.carried("mss");
    player.warp(107);
    player.slay(409);
    player.pick_up("hfh");
    player.wield("hfh");
    let forge = player.find(OBJECT, 376);
    player.interact(&forge);
    player.wait(2000);
    // Three strikes count. A hit stops the hand.
    for _ in 0..12 {
        player.slay_all_near();
        player.interact(&forge);
        player.wait(1500);
        if player.quest(27) & 0x2000 != 0 {
            break;
        }
    }
    player.wait(6000);
    // One of eleven runes, which each difficulty moves up.
    let runes: Vec<i32> = player.units().iter().filter(|unit| unit.kind == ITEM && unit.at.0.abs_diff(forge.at.0) < 12 && unit.at.1.abs_diff(forge.at.1) < 12)
        .filter_map(|unit| unit.class.strip_prefix('r')?.parse().ok()).collect();
    let range = [1..=11, 12..=22, 15..=25][player.difficulty].clone();
    assert!(runes.iter().any(|rune| range.contains(rune)), "the forge gives a rune: {runes:?}");
    assert!(player.holds("mss").is_none());
    player.talk_in(103, cain);
    player.completed(27, "Hell's Forge");

    // Terror's End.
    player.warp(108);
    for seal in 392..=396 {
        player.operate(seal);
        for _ in 0..3 {
            player.wait(1500);
            player.slay_all_near();
        }
    }
    player.find(OBJECT, 255);
    player.wait(12_000);
    player.slay(243);
    player.wait(12_000);
    player.talk_in(103, tyrael);
    player.completed(26, "Terror's End");
    player.travel(tyrael, 109);
}

fn act_5(difficulty: &str) {
    let [larzuk, anya, malah, qual_kehk, cain] = [0x1ff, 0x200, 0x201, 0x203, 0x208];
    let mut player = hero(difficulty, 34);
    let player = &mut player;
    player.warp(109);
    for npc in [cain, malah, larzuk, qual_kehk] {
        player.talk(npc);
    }
    // Siege on Harrogath.
    player.warp(110);
    player.slay_every(479);
    player.talk_in(109, larzuk);
    player.serve(larzuk, 35);
    player.completed(35, "Siege on Harrogath");

    // Rescue on Mount Arreat.
    player.talk(qual_kehk);
    player.warp(111);
    for _ in 0..3 {
        player.slay(0x1b2);
        player.wait(12_000);
    }
    player.talk_in(109, qual_kehk);
    player.completed(36, "Rescue on Mount Arreat");
    for rune in ["r07", "r08", "r09"] {
        player.carried(rune);
    }

    // Prison of Ice.
    for level in 112..=114 {
        player.warp(level);
    }
    let frozen = player.stand_at(558);
    assert!(!player.hear(&frozen).is_empty(), "Anya asks for help");
    player.talk_in(109, malah);
    player.carried("ice");
    player.warp(114);
    let frozen = player.stand_at(558);
    player.interact(&frozen);
    player.wait(8000);
    player.talk_in(109, malah);
    player.use_item("tr2");
    player.wait(5000);
    player.talk(anya);
    player.completed(37, "Prison of Ice");

    // Betrayal of Harrogath.
    let portal = player.find(OBJECT, 60);
    player.enter(&portal, 121);
    player.warp(124);
    player.slay(526);
    player.talk_in(109, anya);
    player.serve(anya, 38);
    player.completed(38, "Betrayal of Harrogath");

    // Rite of Passage.
    player.warp(120);
    let altar = player.find(OBJECT, 546);
    player.slay_all_near();
    player.hear(&altar);
    player.wait(6000);
    for ancient in 540..=542 {
        player.slay(ancient);
    }
    player.wait(4000);
    player.completed(39, "Rite of Passage");
    let door = player.find(OBJECT, 547);
    player.enter(&door, 128);

    destroy_baal(player, difficulty);
}

/// Eve of Destruction and the next difficulty, which Hell does not have.
fn destroy_baal(player: &mut Player, difficulty: &str) {
    player.warp(131);
    player.find(MONSTER, 543);
    for _ in 0..90 {
        // Baal on his throne cannot be fought. He leaves after his five waves.
        let units = player.units();
        if units.iter().all(|unit| unit.kind != MONSTER || unit.class != "543") {
            break;
        }
        for unit in units.iter().filter(|unit| unit.kind == MONSTER && unit.class != "543" && ![0, 12].contains(&unit.mode)) {
            player.control.debug_quietly(json!({"op": "kill", "name": player.name, "guid": unit.guid}));
        }
        player.wait(2000);
        player.refill();
    }
    player.wait(3000);
    let portal = player.find(OBJECT, 563);
    player.enter(&portal, 132);
    player.slay(544);
    player.wait(12_000);
    player.completed(40, "Eve of Destruction");
    // Tyrael opens the way home when he has spoken.
    player.talk(0x209);
    let home = player.find(OBJECT, 565);
    player.enter(&home, 109);
    let mods = required("D2_SERVER_ESR_MODS_DIR");
    let mut source = DataRoot::native_d2r(&required("D2_SERVER_TEST_DATA_D2R")).with_data_profile(PROFILE).unwrap().open(true).unwrap();
    let tables = NativeTables::read(&mut source).unwrap();
    let saved = player.wire.leave();
    let save = D2rSave::parse_extended(&saved, tables.save_tables()).unwrap();
    let at = DIFFICULTIES.iter().position(|name| *name == difficulty).unwrap();
    assert_eq!(usize::from(save.head.header.progression), 5 * (at + 1), "the title of {difficulty}");
    let words = |index: usize| save.head.quests.records[index].words[40] & COMPLETED as u16;
    assert_eq!([0, 1, 2].map(words), [1, u16::from(at > 0), u16::from(at > 1)], "only this difficulty is done");
    let Some(next) = DIFFICULTIES.get(at + 1) else { return };

    // The next difficulty.
    let (control, address) = Control::spawn_game(&required("D2_SERVER_TEST_DATA_D2R"), &mods, next);
    let mut wire = Wire::connect(address);
    let owner = wire.join(player.name, SORCERESS as u8, &saved, false);
    (player.control, player.wire, player.owner) = (control, wire, owner);
    player.wait(500);
    assert_eq!((player.level(), player.quest(1)), (1, 0), "{next} begins in the first town");
    player.talk(0x94);
    assert_ne!(player.quest(1), 0, "Akara asks again");
}

impl Player {
    /// Makes the item `code` and picks it up.
    #[track_caller]
    fn receive(&mut self, code: &str) {
        self.debug(json!({"op": "spawn-item", "code": code, "quality": "normal", "level": 1}));
        self.pick_up(code);
    }

    /// Transmutes `parts` into a red portal. Gives its unit id and level.
    #[track_caller]
    fn open_portal(&mut self, parts: &[&str]) -> Unit {
        let known: Vec<u32> = self.units().iter().filter(|unit| unit.class == "60").map(|unit| unit.guid).collect();
        self.cube(parts);
        self.wait(500);
        let portal = self.units().into_iter().find(|unit| unit.kind == OBJECT && unit.class == "60" && !known.contains(&unit.guid));
        portal.unwrap_or_else(|| panic!("{parts:?} open no portal: {:?}", self.lines("items")))
    }

    /// Kills everything in this level, then takes each of its exits to a level not seen before. `out` lines tell what
    /// was there.
    fn explore(&mut self, seen: &mut BTreeSet<i64>, out: &mut Vec<String>) {
        let level = self.level();
        seen.insert(level);
        let (mut exits, mut killed, mut classes) = (BTreeMap::new(), 0, BTreeSet::new());
        self.tour(|player| {
            for unit in player.units() {
                match unit.kind {
                    WARP => _ = exits.insert(unit.at, unit),
                    MONSTER if ![0, 12].contains(&unit.mode) => _ = classes.insert(unit.class),
                    _ => {}
                }
            }
            killed += player.slay_all_near();
            false
        });
        self.wait(500);
        out.push(format!("level {level}: {killed} killed of {classes:?}, {} exits", exits.len()));
        eprintln!("ESR DATA {}", out.last().unwrap());
        for exit in exits.values() {
            if self.level() != level {
                self.warp(level);
            }
            // Only the rooms around the player are there, so the way back is walked.
            self.tour(|player| {
                let (x, y) = player.at();
                x.abs_diff(exit.at.0) < 40 && y.abs_diff(exit.at.1) < 40
            });
            // One side of the stairs is always a wall.
            for (x, y) in [(2, 2), (-3, 3), (3, -3), (4, 0), (0, 4), (-4, 0), (0, -4)] {
                if self.go((exit.at.0.wrapping_add_signed(x), exit.at.1.wrapping_add_signed(y))) {
                    break;
                }
            }
            // A warp gets a new unit id with its room.
            let warp = self.units().into_iter().find(|unit| unit.kind == WARP && unit.at == exit.at);
            if let Some(warp) = &warp {
                self.interact(warp);
                self.wait(1500);
            }
            let next = self.level();
            if next == level {
                out.push(format!("level {level}: exit {} at {:?} leads nowhere", exit.class, exit.at));
                eprintln!("ESR DATA {} with {warp:?} and the player {}", out.last().unwrap(), self.debug(json!({"op": "player"})));
            } else if !seen.contains(&next) {
                self.explore(seen, out);
            }
        }
    }
}

/// A Hell hero of Act V with a Cube.
fn champion() -> Player {
    champion_of(SORCERESS)
}

fn champion_of(class: usize) -> Player {
    let mut player = hero_of(class, "hell", 41);
    player.guard();
    player.warp(109);
    player.receive("box");
    player
}

impl Player {
    /// The monsters of the hardest maps kill a player who only stands there: takes most of the damage away.
    fn guard(&mut self) {
        let guard = [(34, 30_000), (35, 30_000), (36, 50), (37, 75), (39, 300), (41, 300), (43, 300), (45, 300), (110, 100)];
        for (stat, value) in guard {
            self.debug(json!({"op": "stat", "stat": stat, "set": value}));
        }
    }
}

/// Opens each of these maps, clears it to its last level and compares the levels with the exits of `levels.txt`.
fn maps(tier: u32, codes: std::ops::RangeInclusive<u32>) {
    let levels = super::play::read_table("levels.txt");
    let row = |id: i64| levels.iter().find(|row| row["Id"] == id.to_string()).unwrap();
    let mut player = champion();
    let mut wrong = Vec::new();
    for code in codes {
        let code = format!("z{code:02}");
        player.warp(109);
        player.receive(&code);
        let portal = player.open_portal(&[&code]);
        player.enter(&portal, portal.mode.into());
        let (mut seen, mut out) = (BTreeSet::new(), Vec::new());
        player.explore(&mut seen, &mut out);
        let mut linked = BTreeSet::from([i64::from(portal.mode)]);
        loop {
            let exits = linked.iter().flat_map(|&id| (0..8).map(move |k| (id, k))).map(|(id, k)| row(id)[&format!("Vis{k}")].parse().unwrap_or(0));
            // Its table leads from the crypt (143) into the next map (144), but a crypt has no stairs down.
            let new: Vec<i64> = exits.filter(|id| ![0, 144].contains(id) && !linked.contains(id)).collect();
            if new.is_empty() {
                break;
            }
            linked.extend(new);
        }
        wrong.extend(linked.difference(&seen).map(|level| format!("{code}: level {level} is not reached")));
        wrong.extend(out.iter().filter(|line| line.contains("nowhere")).map(|line| format!("{code}: {line}")));
        // The first level of a map is empty.
        wrong.extend(out.iter().skip(1).filter(|line| line.contains(": 0 killed")).map(|line| format!("{code}: {line}")));
        eprintln!("ESR DATA map {code} has levels {seen:?}");
    }
    assert!(wrong.is_empty(), "tier {tier}: {wrong:#?}");
}

macro_rules! map_tiers {
    ($($test:ident $tier:literal $codes:expr),*) => {$(
        #[test]
        #[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
        fn $test() {
            maps($tier, $codes);
        }
    )*};
}

map_tiers!(
    esr_maps_tier_1 1 1..=4, esr_maps_tier_2 2 5..=8, esr_maps_tier_3 3 9..=12, esr_maps_tier_4 4 13..=16,
    esr_maps_tier_5 5 17..=20, esr_maps_goblin_realm 6 99..=99
);

#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_uber_bosses() {
    let mut player = champion();
    let player = &mut player;
    let mut organs = BTreeSet::new();
    for _ in 0..3 {
        player.warp(109);
        for key in ["pk1", "pk2", "pk3"] {
            player.receive(key);
        }
        let portal = player.open_portal(&["pk1", "pk2", "pk3"]);
        player.enter(&portal, portal.mode.into());
        // Lilith, Uber Duriel and Uber Izual.
        let (boss, organ) = [(707, "mbr"), (708, "bey"), (706, "dhn")][portal.mode as usize - 133];
        player.slay(boss);
        let organ = player.units().into_iter().find(|unit| ["mbr", "bey", "dhn"].contains(&unit.class.as_str())).unwrap_or_else(|| panic!("{boss} drops {organ}")).class;
        player.pick_up(&organ);
        organs.insert(organ);
    }
    assert_eq!(organs.len(), 3, "each boss drops its own organ: {organs:?}");
    player.warp(109);
    let portal = player.open_portal(&["dhn", "bey", "mbr"]);
    assert_eq!(portal.mode, 136);
    player.enter(&portal, 136);
    for boss in [704, 705, 709] {
        player.slay(boss);
    }
    player.wait(2000);
    let drops: Vec<Unit> = player.units().into_iter().filter(|unit| unit.kind == ITEM).collect();
    eprintln!("ESR DATA the last drops {drops:?}");
    assert_eq!(player.uniques("Hellfire Torch"), 1, "one Hellfire Torch");
    assert!(drops.iter().any(|unit| unit.class == "std"), "the Standard of Heroes");
    eprintln!("ESR PASS uber bosses");
}

/// The levels ESR adds to the way up Mount Arreat and to the Worldstone Keep, and the cow level.
#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_added_levels() {
    let mut player = champion();
    let (mut seen, mut out) = (BTreeSet::from([115, 116, 129, 131]), Vec::new());
    player.warp(130);
    player.explore(&mut seen, &mut out);
    assert!(seen.contains(&138) && seen.contains(&214), "{out:#?}");
    player.warp(1);
    for code in ["clb", "tbk"] {
        player.receive(code);
    }
    let portal = player.open_portal(&["clb", "tbk"]);
    player.enter(&portal, 39);
    player.explore(&mut BTreeSet::from([39]), &mut out);
    eprintln!("ESR PASS added levels");
}

/// A waypoint opens for the difficulty it was found in.
#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_waypoints_belong_to_their_difficulty() {
    let mut player = hero("hell", 0);
    let player = &mut player;
    player.warp(3);
    let waypoint = player.find(OBJECT, 119);
    player.interact(&waypoint);
    player.wait(500);
    let saved = player.wire.leave();
    let mut source = DataRoot::native_d2r(&required("D2_SERVER_TEST_DATA_D2R")).with_data_profile(PROFILE).unwrap().open(true).unwrap();
    let save = D2rSave::parse_extended(&saved, NativeTables::read(&mut source).unwrap().save_tables()).unwrap();
    // The second waypoint of the first act.
    let open: Vec<bool> = save.head.waypoints.records.iter().map(|record| record.history[1] & 2 != 0).collect();
    assert_eq!(open, [false, false, true]);
}
