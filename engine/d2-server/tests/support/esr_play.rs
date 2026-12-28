//! Characters of every class in real fights: each active skill of ESR on monsters, corpses and ground.

use super::*;

const NOT_IN_A_HAND: u32 = u32::MAX;
const LIFE: i32 = 8_000_000 << 8;
const ZOMBIE: u32 = 5;
const HANDS: [u32; 2] = [4, 5];
/// ESR's codes of the classes in `skills.txt`.
const CODES: [&str; 8] = ["ama", "sor", "nec", "pal", "bar", "dru", "ass", "war"];

struct Skill {
    id: u16,
    row: BTreeMap<String, String>,
}

impl Skill {
    fn is(&self, column: &str) -> bool {
        self.row[column] == "1"
    }

    /// Skills of neither button belong to pets and to other skills.
    fn is_used(&self) -> bool {
        !self.is("passive") && (self.is("leftskill") || self.is("rightskill"))
    }

    fn text(&self, column: &str) -> &str {
        &self.row[column]
    }
}

pub(super) fn read_table(name: &str) -> Vec<BTreeMap<String, String>> {
    let path = required("D2_SERVER_ESR_MODS_DIR").join("esr/data/global/excel").join(name);
    let text = String::from_utf8_lossy(&std::fs::read(path).unwrap()).into_owned();
    let mut lines = text.lines();
    let heads: Vec<_> = lines.next().unwrap().split('\t').map(String::from).collect();
    lines.map(|line| heads.iter().cloned().zip(line.split('\t').map(String::from)).collect()).collect()
}

/// The items for both hands that `skill` needs.
fn gear(class: usize, skill: &Skill) -> [&'static str; 2] {
    match (skill.text("itypea1"), CODES[class]) {
        ("miss", "pal") => ["lxb", "cqv"],
        ("miss", _) => ["sbw", "aqv"],
        ("jave", _) => ["jav", ""],
        ("spea", _) => ["spr", ""],
        ("thro", "ama") => ["jav", ""],
        ("thro", _) => ["tax", ""],
        ("tkni", _) => ["tkf", ""],
        ("pole", _) => ["scy", ""],
        ("shld", _) => ["scp", "lrg"],
        ("swor", _) => ["ssd", ""],
        ("h2h", _) => ["ktr", "ktr"],
        (_, "bar") => ["hax", "hax"],
        (_, "ass") => ["ktr", ""],
        (_, "pal") => ["scp", "lrg"],
        (_, "sor") => ["ob1", ""],
        (_, "nec" | "war") => ["dgr", ""],
        _ => ["clb", ""],
    }
}

pub(super) struct Player {
    pub(super) control: Control,
    pub(super) wire: Wire,
    pub(super) name: &'static str,
    pub(super) owner: u32,
    pub(super) address: SocketAddr,
    /// 0 to 2, for Normal to Hell.
    pub(super) difficulty: usize,
    /// The items in the hands.
    worn: BTreeMap<u32, u32>,
    /// The states that began and did not end, by their ids.
    states: BTreeSet<String>,
}

impl Player {
    pub(super) fn debug(&mut self, mut operation: Value) -> Value {
        operation["name"] = json!(self.name);
        self.control.debug(operation)
    }

    pub(super) fn guid(&mut self, operation: Value) -> u32 {
        self.debug(operation)["guid"].as_u64().unwrap() as u32
    }

    pub(super) fn wait(&mut self, ms: u64) {
        self.wire.settle(Duration::from_millis(ms));
    }

    /// The steps of all units since the last call.
    pub(super) fn steps(&mut self) -> Vec<String> {
        let steps: Vec<_> = self.debug(json!({"op": "trace"}))["lines"].as_str().unwrap().lines().map(String::from).collect();
        let own = format!("0:{}", self.owner);
        for step in &steps {
            match step.split(' ').collect::<Vec<_>>()[..] {
                [_, "state", who, state, ..] if who == own => _ = self.states.insert(state.into()),
                [_, "end", who, state] if who == own => _ = self.states.remove(state),
                _ => {}
            }
        }
        steps
    }

    pub(super) fn at(&mut self) -> (u16, u16) {
        let at = self.debug(json!({"op": "player"}));
        (at["x"].as_u64().unwrap() as u16, at["y"].as_u64().unwrap() as u16)
    }

    /// Sends `command` and waits until the server moves `item`.
    fn move_item(&mut self, item: u32, step: &str, command: ClientMessage) {
        self.wire.seen.clear();
        self.wire.send(command);
        self.wire.server(step, |m| match m {
            ServerMessage::ItemWorld(i) => (i.item_id == item).then_some(()),
            ServerMessage::ItemOwned(i) => (i.item_id == item).then_some(()),
            _ => None,
        });
        self.wait(200);
    }

    /// Clicks an item on the ground, and again after three seconds without it, as a player does. Prints what kept him.
    fn click_until_held(&mut self, item: u32, code: &str) {
        self.wire.seen.clear();
        for _ in 0..10 {
            self.wire.send(ClientMessage::PickupItem(c2s::PickupItem { unit_type: 4, unit_id: item, to_cursor: 1 }));
            for _ in 0..20 {
                self.wait(150);
                if self.wire.seen.iter().any(|m| match m {
                    Msg::Server(ServerMessage::ItemWorld(i)) => i.item_id == item,
                    Msg::Server(ServerMessage::ItemOwned(i)) => i.item_id == item,
                    _ => false,
                }) {
                    return self.wait(200);
                }
            }
            let hero = self.debug(json!({"op": "player"}));
            let around: Vec<_> = self.units().into_iter().filter(|unit| unit.guid == item || unit.kind == 1).collect();
            eprintln!("ESR DATA {code} ({item}) was not lifted by one click; hero {hero}; around {around:?}");
        }
        panic!("{code} ({item}) stays on the ground");
    }

    fn hold(&mut self, codes: [&str; 2]) {
        for (body_loc, item) in std::mem::take(&mut self.worn) {
            self.move_item(item, "lift from the hand", ClientMessage::PickupBodyItem(c2s::PickupBodyItem { body_loc: body_loc as u16 }));
            self.move_item(item, "drop", ClientMessage::DropItem(c2s::DropItem { item_id: item }));
        }
        for (code, body_loc) in codes.into_iter().zip(HANDS).filter(|(code, _)| !code.is_empty()) {
            let item = self.guid(json!({"op": "spawn-item", "code": code, "quality": "normal", "level": 1}));
            self.wait(150);
            self.click_until_held(item, code);
            self.move_item(item, "wear", ClientMessage::ItemToBody(c2s::ItemToBody { item_id: item, body_loc }));
            self.worn.insert(body_loc, item);
        }
    }

    /// Whether missiles fly freely wherever the enemies of a skill stand and its ground is.
    fn in_the_open(&mut self, (x, y): (u16, u16)) -> bool {
        let asked = json!({"op": "walls", "name": self.name, "x": x + 6, "y": y + 1, "width": 21, "height": 11});
        self.control.debug_quietly(asked).is_some_and(|found| found["walls"] == 0)
    }

    /// Goes to open ground of the level: most missiles do not start beside a wall, and the maps are random.
    fn seek_the_open(&mut self) {
        let at = self.at();
        if self.in_the_open(at) {
            return;
        }
        let rooms = self.debug(json!({"op": "rooms"}));
        let sides: Vec<u16> = rooms["rooms"].as_array().unwrap().iter().map(|value| value.as_i64().unwrap() as u16).collect();
        for room in sides.chunks(4) {
            for (dx, dy) in [(1, 2), (1, 1), (1, 3), (2, 2), (2, 1), (2, 3)] {
                let place = (room[0] + room[2] * dx / 4, room[1] + room[3] * dy / 4);
                let went = self.control.debug_quietly(json!({"op": "go", "name": self.name, "x": place.0, "y": place.1})).is_some();
                let at = self.at();
                if went && self.in_the_open(at) {
                    self.wait(600);
                    return;
                }
            }
        }
        panic!("no open ground in this level");
    }

    /// A zombie that nothing kills.
    fn enemy(&mut self, dx: i32, dy: i32) -> Option<u32> {
        let spawned = self.control.debug_quietly(json!({"op": "spawn-monster", "name": self.name, "class": ZOMBIE, "dx": dx, "dy": dy, "life": LIFE}))?;
        Some(spawned["guid"].as_u64().unwrap() as u32)
    }

    /// Holds the right button on `target` for a while, as a player does.
    pub(super) fn cast(&mut self, skill: u16, target: CastTarget, held: u64) {
        self.wire.send(ClientMessage::SelectSkill(c2s::SelectSkill { skill, hand: 0, source: NOT_IN_A_HAND }));
        self.wait(120);
        self.wire.send(ClientMessage::Cast(CastCommand { hand: CastHand::Right, repeat: CastRepeat::Press, stand: false, target }));
        for _ in 0..held / 120 {
            self.wait(120);
            self.wire.send(ClientMessage::Cast(CastCommand { hand: CastHand::Right, repeat: CastRepeat::Held, stand: false, target }));
        }
    }

    pub(super) fn refill(&mut self) {
        for stat in [6, 7, 8, 9] {
            self.debug(json!({"op": "stat", "stat": stat, "set": 30_000 << 8}));
        }
    }
}

/// Joins an own server with a level 99 character that knows every skill of its class.
fn veteran(class: usize, difficulty: &str) -> Player {
    // Hell is open to it.
    veteran_with(class, difficulty, |save| save.head.header.progression = 10)
}

/// The same with changes to its save.
pub(super) fn veteran_with(class: usize, difficulty: &str, edit: impl FnOnce(&mut D2rSave)) -> Player {
    let (control, address) = Control::spawn_game(&required("D2_SERVER_TEST_DATA_D2R"), &required("D2_SERVER_ESR_MODS_DIR"), difficulty);
    let name = CLASSES[class];
    let (wire, owner) = join_veteran(address, name, class, edit);
    Player { control, wire, name, owner, address, difficulty: 0, worn: BTreeMap::new(), states: BTreeSet::new() }
}

/// Such a character joins the game at `address`.
pub(super) fn join_veteran(address: SocketAddr, name: &str, class: usize, edit: impl FnOnce(&mut D2rSave)) -> (Wire, u32) {
    let (game, mods) = (required("D2_SERVER_TEST_DATA_D2R"), required("D2_SERVER_ESR_MODS_DIR"));
    let _server_mods = init_server_mods(Some(&mods), false, None).unwrap();
    let mut source = DataRoot::native_d2r(&game).with_data_profile(PROFILE).unwrap().open(true).unwrap();
    let tables = NativeTables::read(&mut source).unwrap();
    let bytes = native_starter::create(&mut source, name, class as u8, false, false, 7, 1_700_000_000).unwrap();
    let mut save = D2rSave::parse_extended(&bytes, tables.save_tables()).unwrap();
    save.items.player.items.clear();
    save.items.player.count = 0;
    save.skills.ranks.fill(20);
    save.head.header.level = 99;
    for stat in &mut save.stats.stats {
        match stat.id {
            0..=3 => stat.value = Some(500),
            6..=9 => stat.value = Some(30_000 << 8),
            12 => stat.value = Some(99),
            _ => {}
        }
    }
    edit(&mut save);
    let mut wire = Wire::connect(address);
    let owner = wire.join(name, class as u8, &save.encode_extended(tables.save_tables()).unwrap(), false);
    wire.settle(Duration::from_millis(500));
    (wire, owner)
}

/// Uses every active skill of `class` and writes what happened below `D2_ESR_PLAY_OUT`.
fn use_every_skill(class: usize) {
    let out = PathBuf::from(env::var_os("D2_ESR_PLAY_OUT").unwrap_or_else(|| "../../run/play".into())).join(CODES[class]);
    std::fs::create_dir_all(&out).unwrap();
    let only: Option<Vec<u16>> = env::var("D2_ESR_PLAY_SKILLS").ok().map(|ids| ids.split(',').map(|id| id.parse().unwrap()).collect());
    let table = read_table("skills.txt");
    let skills: Vec<Skill> = table
        .into_iter()
        .filter_map(|row| Some(Skill { id: row.get("*Id")?.parse().ok()?, row }))
        .collect();
    let mut player = veteran(class, "normal");
    player.debug(json!({"op": "warp", "level": 2}));
    player.wait(600);
    let mut held = ["", ""];
    let mut silent = Vec::new();
    let names = |file: &str, column: &str| -> Vec<String> {
        read_table(file).into_iter().map(|row| row[column].clone()).filter(|name| name != "Expansion").collect()
    };
    let (states, missiles, monsters) = (names("states.txt", "state"), names("missiles.txt", "Missile"), names("monstats.txt", "Id"));
    // The skills that change the form, with the state of the form.
    let forms: Vec<(u16, String)> = skills
        .iter()
        .filter(|s| s.text("charclass") == CODES[class] && s.text("srvdofunc") == "116")
        .map(|s| (s.id, states.iter().position(|state| state == s.text("aurastate")).unwrap().to_string()))
        .collect();
    let owned = format!("0:{}", player.owner);
    for skill in skills.iter().filter(|s| s.text("charclass") == CODES[class] && s.is_used()) {
        if only.as_ref().is_some_and(|only| !only.contains(&skill.id)) {
            continue;
        }
        let gear = gear(class, skill);
        if gear != held {
            player.hold(gear);
            held = gear;
        }
        player.refill();
        // Skills of a form are used in it, all others as a human.
        let wanted = (skill.text("restrict") == "2")
            .then(|| skills.iter().find(|s| s.text("aurastate") == skill.text("State1") && s.text("srvdofunc") == "116").map(|s| s.id))
            .flatten();
        player.steps();
        let form = forms.iter().find(|(_, state)| player.states.contains(state)).map(|(id, _)| *id);
        // The same skill ends the form.
        for (change, on) in form.filter(|_| form != wanted).map(|id| (id, false)).into_iter().chain(wanted.filter(|_| form != wanted).map(|id| (id, true))) {
            let state = &forms.iter().find(|(id, _)| *id == change).unwrap().1;
            for _ in 0..5 {
                let (x, y) = player.at();
                player.cast(change, CastTarget::Point { x, y }, 0);
                player.wait(1500);
                player.steps();
                if player.states.contains(state) == on {
                    break;
                }
            }
            assert_eq!(player.states.contains(state), on, "{} changes the form", change);
        }
        player.seek_the_open();
        let mut demon = None;
        if skill.is("requirespettype") || skill.text("srvdofunc") == "155" {
            let (x, y) = player.at();
            player.steps();
            player.cast(663, CastTarget::Point { x: x + 3, y }, 0);
            player.wait(1200);
            let class = monsters.iter().position(|name| *name == skills.iter().find(|s| s.id == 663).unwrap().text("summon")).unwrap().to_string();
            demon = player.steps().iter().find_map(|step| match step.split(' ').collect::<Vec<_>>()[..] {
                [_, "unit", who, of, ..] if of == class => who.strip_prefix("1:")?.parse().ok(),
                _ => None,
            });
            assert!(demon.is_some(), "a goatman comes");
        }
        // Only the units of this skill are near.
        let mut enemies = Vec::new();
        // Charge on somebody within reach is a plain attack, so its enemies stand off.
        let charges = skill.text("srvdofunc") == "67";
        for (dx, dy) in if charges { [(10, 0), (12, 3), (11, -3)] } else { [(4, 0), (6, 1), (5, -2)] } {
            enemies.push(player.enemy(dx, dy).expect("no room for an enemy"));
        }
        // Some skills hit only a ring around the player.
        enemies.extend(player.enemy(14, 1));
        let unit = if skill.is("TargetCorpse") {
            CastTarget::Unit { unit_type: 1, unit_id: player.guid(json!({"op": "spawn-corpse", "dx": 3, "dy": 2, "count": 4})) }
        } else if skill.is("TargetItem") {
            CastTarget::Unit { unit_type: 4, unit_id: player.guid(json!({"op": "spawn-item", "code": "ssd"})) }
        } else if skill.is("TargetPet") {
            CastTarget::Unit { unit_type: 1, unit_id: demon.unwrap() }
        } else {
            CastTarget::Unit { unit_type: 1, unit_id: enemies[0] }
        };
        player.wait(300);
        if skill.text("range") == "h2h" {
            // The client walks up to its target before it strikes.
            for _ in 0..4 {
                let (at, foe) = (player.at(), player.debug(json!({"op": "monster", "guid": enemies[0]})));
                let foe = (foe["x"].as_i64().unwrap(), foe["y"].as_i64().unwrap());
                if (foe.0 - at.0 as i64).abs().max((foe.1 - at.1 as i64).abs()) <= 3 {
                    break;
                }
                player.wire.send(ClientMessage::Move(d2_gs::movement::MoveCommand::Walk(d2_gs::d2gs::Position { x: foe.0 as _, y: foe.1 as _ })));
                player.wait(900);
            }
        }
        let (x, y) = player.at();
        player.steps();
        player.wire.seen.clear();
        player.cast(skill.id, unit, 1200);
        if skill.text("srvdofunc") == "23" {
            // Blaze burns where the player walks.
            for dx in [8, 0] {
                player.wire.send(ClientMessage::Move(d2_gs::movement::MoveCommand::Walk(d2_gs::d2gs::Position { x: (x + dx) as _, y: y as _ })));
                player.wait(1200);
            }
        }
        player.wait(1300);
        let mut steps = player.steps();
        steps.push("-- ground".into());
        let again = if skill.is("TargetCorpse") {
            CastTarget::Unit { unit_type: 1, unit_id: player.guid(json!({"op": "spawn-corpse", "dx": -3, "dy": 2, "count": 4})) }
        } else {
            CastTarget::Point { x: x + 4, y }
        };
        player.cast(skill.id, again, 1200);
        player.wait(1300);
        steps.extend(player.steps());
        if skill.text("srvdofunc") == "43" {
            // The webs scatter by the target's x alone: one place may miss everybody, however often it is cast there.
            for dx in [1, 2, 3, 5, 6] {
                player.cast(skill.id, CastTarget::Point { x: x + dx, y }, 1200);
                player.wait(1300);
                steps.extend(player.steps());
            }
        }
        if skill.text("skill") == "Call of the Ancients" {
            // Its bolts fall in a pattern that turns with the target, and may miss everybody in one direction.
            for (dx, dy) in [(8, 8), (4, 8), (0, 8), (0, 4), (4, 0), (8, 0)] {
                player.cast(skill.id, CastTarget::Point { x: x + dx - 4, y: y + dy - 4 }, 1200);
                player.wait(1300);
                steps.extend(player.steps());
            }
        }
        let of_enemies: Vec<_> = enemies.iter().map(|guid| format!("1:{guid}")).collect();
        // What the skill's row promises: a missile, a state or a unit of its own, else damage.
        let at = |names: &[String], column: &str| {
            let wanted = skill.text(column);
            names.iter().position(|name| !wanted.is_empty() && name.eq_ignore_ascii_case(wanted)).map(|at| at.to_string())
        };
        let own_missiles: Vec<_> = ["srvmissile", "srvmissilea", "srvmissileb", "srvmissilec"]
            .iter()
            // Dragon Tail's explosion is only shown by the client; the server deals its damage at once.
            .filter(|_| skill.text("srvdofunc") != "50").filter_map(|column| at(&missiles, column)).collect();
        let (aura, on_target, summon) = (at(&states, "aurastate"), at(&states, "auratargetstate"), at(&monsters, "summon"));
        // Find Treasure and the like use up the corpse.
        let opened = states.iter().position(|state| state == "corpse_noselect").map(|at| at.to_string()).filter(|_| skill.is("TargetCorpse"));
        let promised = !own_missiles.is_empty() || aura.is_some() || on_target.is_some() || summon.is_some();
        // An aura runs while it is selected, without a use.
        let used = skill.is("aura") || steps.iter().any(|step| step.ends_with(&format!(" skill {owned} {}", skill.id)));
        let works = used && steps.iter().any(|step| {
            let word: Vec<_> = step.split(' ').collect();
            let is = |wanted: &Option<String>| wanted.as_deref() == Some(word[3]);
            let enemy = || of_enemies.iter().any(|enemy| enemy == word[2]);
            match word[1] {
                "missile" => word[2] == owned && own_missiles.iter().any(|own| own == word[3]),
                // Some give their state to the demons.
                "state" => (word[2] == owned || skill.is("requirespettype") && !enemy()) && is(&aura) || enemy() && is(&on_target) || !promised && is(&opened),
                "unit" => is(&summon),
                "life" => !promised && enemy() && word[3].parse::<i32>().unwrap() > word[4].parse().unwrap(),
                _ => false,
            }
        });
        // A missile of a skill with elemental damage hits something, and so does a trap. Eldritch Blast needs an enemy
        // with a hex, Enchant gives its damage away and Apocalypse deals it without a hit.
        let traps = skill.text("srvdofunc") == "45";
        let burns = (traps || !own_missiles.is_empty()) && !skill.text("EMax").is_empty() && !matches!(skill.text("srvdofunc"), "165" | "68" | "28");
        let hit = steps.iter().any(|step| match step.split(' ').collect::<Vec<_>>()[..] {
            [_, "life", of, before, after] => {
                traps && of_enemies.iter().any(|enemy| enemy == of) && before.parse::<i32>().unwrap() > after.parse().unwrap()
            }
            [_, "hit", by, of, _, damage] => by == owned && of_enemies.iter().any(|enemy| enemy == of) && damage != "0",
            _ => false,
        });
        if !works || burns && !hit || steps.iter().any(|step| step.contains(" unported ")) {
            silent.push(format!("{} {}", skill.id, skill.text("skill")));
        }
        let places: Vec<_> = enemies.iter().map(|guid| {
            let at = player.debug(json!({"op": "monster", "guid": guid}));
            format!("{},{}", at["x"], at["y"])
        }).collect();
        let head = format!("player {owned} at {x},{y} places {} target {unit:?} enemies {}", places.join(" "), of_enemies.join(" "));
        std::fs::write(out.join(format!("{}.txt", skill.id)), head + "\n" + &steps.join("\n")).unwrap();
        for guid in enemies {
            let _ = player.control.debug_quietly(json!({"op": "kill", "name": player.name, "guid": guid}));
        }
        player.wait(100);
    }
    // For the graphical client (`tools/esr-client.py`, `ESR_SAVE`).
    player.hold(["", ""]);
    player.hold(match CODES[class] {
        "ama" => ["hbw", "aqv"],
        "sor" => ["ob1", "lrg"],
        "pal" => ["scp", "lrg"],
        "bar" => ["hax", "hax"],
        "ass" => ["ktr", "ktr"],
        "dru" => ["clb", "lrg"],
        _ => ["dgr", "lrg"],
    });
    player.wait(300);
    player.steps();
    let stats = names("itemstatcost.txt", "Stat");
    let mut passives = String::new();
    for skill in skills.iter().filter(|s| s.text("charclass") == CODES[class] && s.is("passive")) {
        if let Some(state) = states.iter().position(|state| state.eq_ignore_ascii_case(skill.text("passivestate")))
            && !player.states.contains(&state.to_string())
        {
            silent.push(format!("{} {} (passive)", skill.id, skill.text("skill")));
        }
        for n in 1..=14 {
            if let Some(stat) = stats.iter().position(|stat| stat.eq_ignore_ascii_case(skill.text(&format!("passivestat{n}")))) {
                let value = player.debug(json!({"op": "stat", "stat": stat}))["value"].clone();
                passives += &format!("{} {} {} {value}\n", skill.id, skill.text("skill"), stats[stat]);
            }
        }
    }
    std::fs::write(out.join("passives.txt"), passives).unwrap();
    std::fs::write(out.join("save.d2s"), player.wire.leave()).unwrap();
    eprintln!("ESR DATA {}: without effect {silent:#?}", CLASSES[class]);
    assert!(silent.is_empty(), "{silent:?}");
}

/// A hired hand of each kind fights beside its owner with every skill of its row in `hireling.txt`.
fn mercenaries_fight(act: usize) {
    const LEVEL: u32 = 90;
    // A town would stop the fight; the Blood Moor is the same for all.
    const MOOR: u32 = 2;
    let class_of = |act: usize| ["271", "338", "359", "561"][act];
    let out = PathBuf::from(env::var_os("D2_ESR_PLAY_OUT").unwrap_or_else(|| "../../run/play".into())).join("mercenaries");
    std::fs::create_dir_all(&out).unwrap();
    let rows = |file: &str| -> Vec<BTreeMap<String, String>> {
        read_table(file).into_iter().filter(|row| !row.values().any(|cell| cell == "Expansion")).collect()
    };
    let (skills, missiles, states) = (read_table("skills.txt"), rows("missiles.txt"), rows("states.txt"));
    // The best row of each kind; kinds with the same skills need one fight.
    let mut kinds: BTreeMap<Vec<String>, BTreeMap<String, String>> = BTreeMap::new();
    for row in read_table("hireling.txt").into_iter().filter(|row| row["Class"] == class_of(act) && row["Level"] == "85") {
        let active: Vec<_> = (1..=6).filter(|n| !["", "0"].contains(&&*row[&format!("Chance{n}")])).map(|n| row[&format!("Skill{n}")].clone()).collect();
        kinds.entry(active).or_insert(row);
    }
    let mut missing = Vec::new();
    for (wanted, row) in &kinds {
        let id: u16 = row["Id"].parse().unwrap();
        let rate: u32 = row["Exp/Lvl"].parse().unwrap();
        let mut player = veteran_with(1, "normal", |save| {
            let merc = &mut save.head.header.merc;
            (merc.flags, merc.seed, merc.name, merc.hireling_id, merc.experience) = (0, 77, 0, id, rate * LEVEL * LEVEL * (LEVEL + 1));
            save.items.tail.as_mut().unwrap().mercenary.items = Some(Default::default());
        });
        player.debug(json!({"op": "warp", "level": MOOR}));
        player.wait(600);
        // The first trace names all units.
        player.steps();
        player.wait(200);
        let merc = player
            .steps()
            .iter()
            .find_map(|step| match step.split(' ').collect::<Vec<_>>()[..] {
                [_, "unit", who, class, ..] if class == class_of(act) => Some(who.to_string()),
                _ => None,
            })
            .expect("the mercenary came along");
        let weapon = ["sbw", "spr", "ssd", "ssd"][act];
        let item = player.guid(json!({"op": "spawn-item", "code": weapon, "quality": "normal", "level": 1}));
        player.wait(150);
        player.move_item(item, "lift from the ground", ClientMessage::PickupItem(c2s::PickupItem { unit_type: 4, unit_id: item, to_cursor: 1 }));
        player.wire.raw(&[0x61, HANDS[0] as u8, 0]);
        player.wait(500);
        let mut steps = Vec::new();
        let mut zombies = Vec::new();
        let number = |rows: &[BTreeMap<String, String>], key: &str, name: &str| {
            rows.iter().position(|row| !name.is_empty() && row[key].eq_ignore_ascii_case(name)).map(|at| at.to_string())
        };
        let mut left: Vec<(String, String, Vec<Option<String>>, Vec<Option<String>>)> = wanted
            .iter()
            .map(|name| {
                let skill = skills.iter().find(|skill| skill["skill"].eq_ignore_ascii_case(name)).unwrap();
                let shot = ["srvmissile", "srvmissilea", "srvmissileb", "srvmissilec"].map(|column| number(&missiles, "Missile", &skill[column]));
                let state = ["aurastate", "auratargetstate"].map(|column| number(&states, "state", &skill[column]));
                (name.clone(), skill["*Id"].clone(), shot.to_vec(), state.to_vec())
            })
            .collect();
        for round in 0..60 {
            // A skill on the ground needs free ground (the exe's 0x140434e90): new monsters elsewhere, now and then.
            if round % 10 == 0 {
                for guid in zombies.drain(..) {
                    let _ = player.control.debug_quietly(json!({"op": "kill", "name": player.name, "guid": guid}));
                }
                let turn = round / 10;
                for (dx, dy) in [(4, 0), (6, 1), (5, -2), (-4, 2)] {
                    let (dx, dy) = if turn % 2 == 0 { (dx, dy) } else { (-dy, dx) };
                    let (dx, dy) = if turn % 4 < 2 { (dx, dy) } else { (-dx, -dy) };
                    let guid = player.guid(json!({"op": "spawn-monster", "class": ZOMBIE, "dx": dx, "dy": dy}));
                    player.debug(json!({"op": "monster", "guid": guid, "life": LIFE}));
                    zombies.push(guid);
                }
            }
            player.wait(1500);
            player.refill();
            steps.extend(player.steps());
            left.retain(|(_, id, shots, marks)| {
                let word = |step: &String| step.split(' ').map(String::from).collect::<Vec<_>>();
                let aura = skills.iter().any(|skill| skill["*Id"] == *id && skill["aura"] == "1");
                let used = aura || steps.iter().any(|step| step.ends_with(&format!(" skill {merc} {id}")));
                !(used && steps.iter().map(word).any(|word| match &word[1..] {
                    [what, who, number, ..] if what == "missile" => *who == merc && shots.contains(&Some(number.clone())),
                    [what, _, number, ..] if what == "state" => marks.contains(&Some(number.clone())),
                    _ => false,
                }))
            });
            if left.is_empty() {
                break;
            }
        }
        std::fs::write(out.join(format!("{id}.txt")), format!("merc {merc} skills {wanted:?}\n{}", steps.join("\n"))).unwrap();
        missing.extend(left.iter().map(|(name, ..)| format!("{id} {name}")));
    }
    eprintln!("ESR DATA mercenaries of act {}: {} kinds, without {missing:#?}", [1, 2, 3, 5][act], kinds.len());
    assert!(!kinds.is_empty() && missing.is_empty(), "{missing:?}");
}

/// Warps `class` through its share of all levels. In each one the level's monsters of this difficulty surround it and
/// fight for a while.
fn fight_through_levels(class: usize) {
    let out = PathBuf::from(env::var_os("D2_ESR_PLAY_OUT").unwrap_or_else(|| "../../run/play".into())).join("tour");
    std::fs::create_dir_all(&out).unwrap();
    let only: Option<Vec<usize>> = env::var("D2_ESR_PLAY_LEVELS").ok().map(|ids| ids.split(',').map(|id| id.parse().unwrap()).collect());
    let (difficulty, prefix) = [("normal", "mon"), ("nightmare", "nmon"), ("hell", "nmon")][class % 3];
    let classes: BTreeMap<String, usize> =
        read_table("monstats.txt").into_iter().filter(|row| row["Id"] != "Expansion").enumerate().map(|(at, row)| (row["Id"].to_lowercase(), at)).collect();
    let mut player = veteran(class, difficulty);
    let mut broken = Vec::new();
    for row in read_table("levels.txt") {
        let Some(level) = row.get("Id").and_then(|id| id.parse::<usize>().ok()).filter(|&level| level != 0) else { continue };
        let share = only.as_ref().map_or(level % CLASSES.len() == class, |only| only.contains(&level));
        if !share || [1, 40, 75, 103, 109].contains(&level) {
            continue;
        }
        let mut names: Vec<String> = (1..=25).filter_map(|n| row.get(&format!("{prefix}{n}"))).map(|name| name.to_lowercase()).filter(|name| !name.is_empty()).collect();
        names.dedup();
        player.refill();
        player.steps();
        let Some(_) = player.control.debug_quietly(json!({"op": "warp", "name": player.name, "level": level})) else {
            broken.push(format!("{level}: no warp"));
            continue;
        };
        player.wait(800);
        for (at, name) in names.iter().enumerate() {
            let (dx, dy) = [(5, 0), (-5, 1), (0, 6), (1, -6), (7, 7), (-7, -6), (8, -5), (-6, 8), (10, 2), (-10, 1)][at % 10];
            if player.control.debug_quietly(json!({"op": "spawn-monster", "name": player.name, "class": classes[name], "dx": dx, "dy": dy})).is_none() {
                broken.push(format!("{level}: {name} is not placed"));
            }
        }
        for _ in 0..6 {
            player.wait(1500);
            player.refill();
        }
        let steps = player.steps();
        let mut what: Vec<_> = steps.iter().filter_map(|step| step.split_once(" unported ")).map(|(_, what)| format!("{level}: {}", what.split_once(' ').unwrap().1)).collect();
        what.sort();
        what.dedup();
        broken.extend(what);
        std::fs::write(out.join(format!("{level}.txt")), format!("player 0:{} difficulty {difficulty} monsters {}\n{}", player.owner, names.join(" "), steps.join("\n"))).unwrap();
        player.wire.seen.clear();
    }
    eprintln!("ESR DATA tour of {}: {broken:#?}", CLASSES[class]);
    assert!(broken.is_empty(), "{broken:?}");
}

macro_rules! every_class {
    ($play:ident: $($test:ident $class:literal),*) => {$(
        #[test]
        #[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
        fn $test() {
            $play($class);
        }
    )*};
}

every_class!(use_every_skill:
    esr_play_amazon 0, esr_play_sorceress 1, esr_play_necromancer 2, esr_play_paladin 3,
    esr_play_barbarian 4, esr_play_druid 5, esr_play_assassin 6, esr_play_warlock 7
);

every_class!(fight_through_levels:
    esr_tour_amazon 0, esr_tour_sorceress 1, esr_tour_necromancer 2, esr_tour_paladin 3,
    esr_tour_barbarian 4, esr_tour_druid 5, esr_tour_assassin 6, esr_tour_warlock 7
);

every_class!(mercenaries_fight:
    esr_mercenaries_of_act_1 0, esr_mercenaries_of_act_2 1, esr_mercenaries_of_act_3 2, esr_mercenaries_of_act_5 3
);
