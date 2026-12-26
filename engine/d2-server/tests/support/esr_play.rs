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
                [_, "state", who, state] if who == own => _ = self.states.insert(state.into()),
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

    fn hold(&mut self, codes: [&str; 2]) {
        for (code, body_loc) in codes.into_iter().zip(HANDS) {
            if let Some(item_id) = self.worn.remove(&body_loc) {
                self.wire.send(ClientMessage::PickupBodyItem(c2s::PickupBodyItem { body_loc: body_loc as u16 }));
                self.wait(200);
                self.wire.send(ClientMessage::DropItem(c2s::DropItem { item_id }));
                self.wait(200);
            }
            self.wire.seen.clear();
            if code.is_empty() {
                continue;
            }
            let item = self.guid(json!({"op": "spawn-item", "code": code, "quality": "normal", "level": 1}));
            self.wait(150);
            self.wire.send(ClientMessage::PickupItem(c2s::PickupItem { unit_type: 4, unit_id: item, to_cursor: 1 }));
            self.wait(300);
            self.wire.send(ClientMessage::ItemToBody(c2s::ItemToBody { item_id: item, body_loc }));
            self.worn.insert(body_loc, item);
            self.wait(250);
        }
    }

    /// Holds the right button on `target` for a while, as a player does.
    fn cast(&mut self, skill: u16, target: CastTarget, held: u64) {
        self.wire.send(ClientMessage::SelectSkill(c2s::SelectSkill { skill, hand: 0, source: NOT_IN_A_HAND }));
        self.wait(120);
        let stand = matches!(target, CastTarget::Unit { .. });
        self.wire.send(ClientMessage::Cast(CastCommand { hand: CastHand::Right, repeat: CastRepeat::Press, stand, target }));
        for _ in 0..held / 120 {
            self.wait(120);
            self.wire.send(ClientMessage::Cast(CastCommand { hand: CastHand::Right, repeat: CastRepeat::Held, stand, target }));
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
    let name = CLASSES[class];
    let (game, mods) = (required("D2_SERVER_TEST_DATA_D2R"), required("D2_SERVER_ESR_MODS_DIR"));
    let (control, address) = Control::spawn_game(&game, &mods, difficulty);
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
    Player { control, wire, name, owner, worn: BTreeMap::new(), states: BTreeSet::new() }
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
    let states: Vec<_> = read_table("states.txt").into_iter().filter(|row| row["state"] != "Expansion").map(|row| row["state"].clone()).collect();
    // The skills that change the form, with the state of the form.
    let forms: Vec<(u16, String)> = skills
        .iter()
        .filter(|s| s.text("charclass") == CODES[class] && s.text("srvdofunc") == "116")
        .map(|s| (s.id, states.iter().position(|state| state == s.text("aurastate")).unwrap().to_string()))
        .collect();
    let owned = format!("0:{}", player.owner);
    for skill in skills.iter().filter(|s| s.text("charclass") == CODES[class] && !s.is("passive")) {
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
        if form != wanted {
            // The same skill ends the form.
            for change in [form, wanted].into_iter().flatten() {
                let (x, y) = player.at();
                player.cast(change, CastTarget::Point { x, y }, 0);
                player.wait(1500);
            }
        }
        if skill.text("pettype") == "demon" && skill.text("summon").is_empty() {
            let (x, y) = player.at();
            player.cast(663, CastTarget::Point { x: x + 3, y }, 0);
            player.wait(1200);
        }
        // Only the units of this skill are near.
        let mut enemies = Vec::new();
        for (dx, dy) in [(4, 0), (6, 1), (5, -2)] {
            let guid = player.guid(json!({"op": "spawn-monster", "class": ZOMBIE, "dx": dx, "dy": dy}));
            player.debug(json!({"op": "monster", "guid": guid, "life": LIFE}));
            enemies.push(guid);
        }
        // Some skills hit only a ring around the player.
        if let Some(far) = player.control.debug_quietly(json!({"op": "spawn-monster", "name": player.name, "class": ZOMBIE, "dx": 14, "dy": 1})) {
            let guid = far["guid"].as_u64().unwrap() as u32;
            player.debug(json!({"op": "monster", "guid": guid, "life": LIFE}));
            enemies.push(guid);
        }
        let unit = if skill.is("TargetCorpse") {
            CastTarget::Unit { unit_type: 1, unit_id: player.guid(json!({"op": "spawn-corpse", "dx": 3, "dy": 2, "count": 4})) }
        } else if skill.is("TargetItem") {
            CastTarget::Unit { unit_type: 4, unit_id: player.guid(json!({"op": "spawn-item", "code": "ssd"})) }
        } else {
            CastTarget::Unit { unit_type: 1, unit_id: enemies[0] }
        };
        player.wait(300);
        let (x, y) = player.at();
        player.steps();
        player.wire.seen.clear();
        player.cast(skill.id, unit, 1200);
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
        let of_enemies: Vec<_> = enemies.iter().map(|guid| format!("1:{guid}")).collect();
        let works = steps.iter().any(|step| {
            let word: Vec<_> = step.split(' ').collect();
            match word.get(1) {
                Some(&"missile") => word[2] == owned,
                Some(&"state") => word[2] == owned || of_enemies.iter().any(|enemy| enemy == word[2]),
                Some(&"life") => of_enemies.iter().any(|enemy| enemy == word[2]) && word[3].parse::<i32>().unwrap() > word[4].parse().unwrap(),
                Some(&"unit") => true,
                _ => false,
            }
        });
        if !works || steps.iter().any(|step| step.contains(" unported ")) {
            silent.push(format!("{} {}", skill.id, skill.text("skill")));
        }
        let head = format!("player {owned} target {} enemies {}", format!("{unit:?}"), of_enemies.join(" "));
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
    std::fs::write(out.join("save.d2s"), player.wire.leave()).unwrap();
    eprintln!("ESR DATA {}: without effect {silent:#?}", CLASSES[class]);
    assert!(silent.is_empty(), "{silent:?}");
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
