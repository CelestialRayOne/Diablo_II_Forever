//! The uber bosses of ESR in real fights: they use their skills on a player, take its damage and die of it.

use super::super::play::join_veteran;
use super::*;

const NECROMANCER: usize = 2;
const BONE_SPIRIT: u16 = 513;
const TOWN: i64 = 109;
const TRISTRAM: i64 = 136;
const DEAD_PLAYER: i64 = 17;
/// The mode of the summit door that lets players through.
const DOOR_OPEN: u32 = 0;
/// Lilith, Uber Duriel and Uber Izual with their organs, in the order of their levels.
const ORGANS: [(u32, &str); 3] = [(707, "dhn"), (708, "bey"), (706, "mbr")];
/// Uber Mephisto, Uber Diablo and Uber Baal.
const PRIMES: [u32; 3] = [704, 705, 709];
/// Talic, Madawc and Korlic the Eternal.
const ETERNALS: [u32; 3] = [976, 977, 978];

/// What a monster did in a fight.
#[derive(Default)]
pub(super) struct Deeds {
    skills: BTreeMap<u32, u32>,
    missiles: BTreeMap<u32, u32>,
    hits: u32,
    damage: i64,
    modes: BTreeSet<u32>,
    states: BTreeSet<u32>,
    /// The monsters that came during the fight, by class.
    company: BTreeMap<u32, u32>,
    player_states: BTreeSet<u32>,
    pub(super) player_lost: i64,
    unported: BTreeSet<String>,
}

impl Deeds {
    /// It is in its death or lies dead.
    fn dead(&self) -> bool {
        self.modes.contains(&0) || self.modes.contains(&12)
    }

    fn read(&mut self, steps: &[String], boss: u32, owner: u32) {
        let (boss, owner) = (format!("1:{boss}"), format!("0:{owner}"));
        for step in steps {
            let words: Vec<&str> = step.split(' ').collect();
            let number = |at: usize| words[at].parse::<u32>().unwrap();
            match (words[1], words[2] == boss) {
                ("skill", true) => *self.skills.entry(number(3)).or_default() += 1,
                ("missile", true) => *self.missiles.entry(number(3)).or_default() += 1,
                ("mode", true) => _ = self.modes.insert(number(3)),
                ("state", true) => _ = self.states.insert(number(3)),
                ("hit", true) if words[3] == owner => {
                    self.hits += 1;
                    self.damage += words[5].parse::<i64>().unwrap_or(0);
                }
                ("unported", _) => _ = self.unported.insert(words[2..].join(" ")),
                ("unit", false) if words[2].starts_with("1:") => *self.company.entry(number(3)).or_default() += 1,
                ("state", false) if words[2] == owner => _ = self.player_states.insert(number(3)),
                ("life", false) if words[2] == owner => {
                    let [before, after] = [3, 4].map(|at| words[at].parse::<i64>().unwrap());
                    self.player_lost += (before - after).max(0) >> 8;
                }
                _ => {}
            }
        }
    }
}

impl Player {
    fn monster(&mut self, guid: u32) -> Option<Value> {
        self.control.debug_quietly(json!({"op": "monster", "name": self.name, "guid": guid}))
    }

    /// Fights the boss `class` until it is dead.
    pub(super) fn fight(&mut self, class: u32) -> Deeds {
        let boss = self.find(MONSTER, class);
        self.fight_unit(boss)
    }

    pub(super) fn fight_unit(&mut self, boss: Unit) -> Deeds {
        let mut foes = [(boss, Deeds::default())];
        self.steps();
        self.stand_near(0, &mut foes);
        self.kill(0, &mut foes);
        let [(_, deeds)] = foes;
        deeds
    }

    /// Fights bosses that stand near each other: first all of them do what they can, then they die one by one.
    fn fight_together(&mut self, classes: &[u32]) -> Vec<(Unit, Deeds)> {
        // They act from the start, so all are watched while the player stands near the first.
        let mut foes: Vec<_> = classes.iter().map(|&class| (self.find(MONSTER, class), Deeds::default())).collect();
        self.steps();
        for index in 0..foes.len() {
            self.stand_near(index, &mut foes);
        }
        for index in 0..foes.len() {
            self.kill(index, &mut foes);
        }
        foes
    }

    /// More life than the bosses take in a second, so that all their damage shows.
    /// Nor do 30,000 last between two rooms of the tier 5 maps: the fire of `Line of Fire Mon Uber` does 2 to 3 times 206 = 412 to 619
    /// a frame at level 111, 1,052 to 1,578 from a monster with 155 % fire mastery and twice that on a critical hit. A 25th of the
    /// flat reduction and 75 to 79 % resistance leave up to 400 of it, and four such monsters took 22,800 life in 92 frames.
    pub(super) fn heal(&mut self) {
        for (stat, points) in [(7, 1_000_000), (6, 1_000_000), (9, 30_000), (8, 30_000)] {
            self.debug(json!({"op": "stat", "stat": stat, "set": points << 8}));
        }
    }

    fn watch(&mut self, foes: &mut [(Unit, Deeds)]) {
        let steps = self.steps();
        for (boss, deeds) in foes {
            deeds.read(&steps, boss.guid, self.owner);
        }
    }

    /// Stands in the reach of `boss`, near and far, until it has used all its skills: it rolls dice for them. It is
    /// one of the `foes`, which are all watched.
    fn stand_near(&mut self, index: usize, foes: &mut [(Unit, Deeds)]) {
        let boss = &foes[index].0;
        eprintln!("ESR DATA boss {}: {}", boss.class, self.monster(boss.guid).unwrap());
        let guid = boss.guid;
        let wanted = boss.class.parse().map_or(&[][..], wanted_skills);
        self.watch(foes);
        for (step, (dx, dy)) in [(2, 1), (9, 0), (2, 1), (0, 16), (3, 0), (12, 12), (1, 2), (0, 8)].repeat(10).into_iter().enumerate() {
            let skills = &foes[index].1.skills;
            if step >= 16 && wanted.iter().all(|id| skills.contains_key(id)) {
                break;
            }
            let Some(now) = self.monster(guid) else { break };
            let [x, y] = ["x", "y"].map(|side| now[side].as_u64().unwrap() as u16);
            self.go((x + dx, y + dy));
            for _ in 0..3 {
                self.heal();
                self.wait(1000);
            }
            self.watch(foes);
        }
    }

    /// Kills one of the `foes` with Bone Spirits. These hunt whatever is near, so another may die first.
    fn kill(&mut self, index: usize, foes: &mut [(Unit, Deeds)]) {
        let (class, guid) = (foes[index].0.class.clone(), foes[index].0.guid);
        let mut seconds = 0;
        while !foes[index].1.dead() {
            let now = self.monster(guid).unwrap_or_else(|| panic!("{class} is lost"));
            assert!(seconds < 400, "{class} lives on: {now}");
            let [x, y] = ["x", "y"].map(|side| now[side].as_u64().unwrap() as u16);
            let (own_x, own_y) = self.at();
            if own_x.abs_diff(x) + own_y.abs_diff(y) > 14 {
                self.go((x + 6, y));
            }
            self.heal();
            self.cast(BONE_SPIRIT, CastTarget::Unit { unit_type: MONSTER, unit_id: guid }, 2000);
            seconds += 2;
            self.watch(foes);
        }
        self.wait(2500);
        self.watch(foes);
        let deeds = &foes[index].1;
        eprintln!(
            "ESR DATA fight {class}: dead after {seconds} s; skills {:?}; missiles {:?}; modes {:?}; states {:?}; {} hits of {}; \
             the player lost {} and got states {:?}; came {:?}; unported {:?}",
            deeds.skills, deeds.missiles, deeds.modes, deeds.states, deeds.hits, deeds.damage >> 8, deeds.player_lost,
            deeds.player_states, deeds.company, deeds.unported
        );
    }

    /// What lies on the ground of this level, as code and quality.
    pub(super) fn ground(&mut self) -> Vec<(String, u32)> {
        self.units().into_iter().filter(|unit| unit.kind == ITEM).map(|unit| (unit.class, unit.mode)).collect()
    }
}

pub(super) fn fighter() -> Player {
    let mut player = champion_of(NECROMANCER);
    // Nothing of these bosses is weak, so the magic of the player is strong.
    // It takes no points off a hit: what they take beyond one kind of damage lowers the other kinds too.
    // The Eternals resist 1595 percent: only much Sundering lets magic through.
    // It is never chilled: Uber Diablo and his clone do not use their cold touch on a chilled player.
    for (stat, value) in [(357, 20_000), (358, 90), (193, 1500), (34, 0), (35, 0), (153, 1)] {
        player.debug(json!({"op": "stat", "stat": stat, "set": value}));
    }
    player
}

/// The skills in the row of each boss that its AI uses.
fn wanted_skills(class: u32) -> &'static [u32] {
    match class {
        704 => &[1105, 1088, 325, 1106, 1107, 1108],
        // His Firewall answers skills a necromancer does not have.
        705 => &[1101, 1102, 1103, 1104, 1345, 1346, 349],
        333 => &[1101, 1102, 1103, 1104, 1345, 1346, 349],
        // It teleports only when a wall is in its way.
        706 => &[1100, 459],
        707 => &[1269, 1348],
        708 => &[10, 144, 326],
        // Its row lets it cast Lower Resist within a distance of 0 only.
        709 => &[316, 318, 1110],
        976 => &[719],
        977 => &[714, 715, 716],
        978 => &[1125, 713],
        _ => &[],
    }
}

fn judge(class: u32, deeds: &Deeds, wrong: &mut Vec<String>) {
    let missing: Vec<_> = wanted_skills(class).iter().filter(|id| !deeds.skills.contains_key(id)).collect();
    if !missing.is_empty() {
        wrong.push(format!("{class} never used {missing:?}"));
    }
    if deeds.damage <= 0 {
        wrong.push(format!("{class} did no damage"));
    }
    wrong.extend(deeds.unported.iter().map(|what| format!("{class}: not handled: {what}")));
}

/// The whole way with a player who fights: three keys, three bosses with their organs, then Tristram.
#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_uber_fights() {
    let mut player = fighter();
    let player = &mut player;
    let mut wrong = Vec::new();
    for _ in 0..3 {
        player.warp(TOWN);
        for key in ["pk1", "pk2", "pk3"] {
            player.receive(key);
        }
        let portal = player.open_portal(&["pk1", "pk2", "pk3"]);
        player.enter(&portal, portal.mode.into());
        let (class, organ) = ORGANS[portal.mode as usize - 133];
        judge(class, &player.fight(class), &mut wrong);
        let ground = player.ground();
        eprintln!("ESR DATA {class} drops {ground:?}");
        if ground.iter().filter(|(code, _)| code == organ).count() != 1 {
            wrong.push(format!("{class} drops no single {organ}"));
        }
        player.pick_up(organ);
    }
    player.warp(TOWN);
    let portal = player.open_portal(&["dhn", "bey", "mbr"]);
    player.enter(&portal, TRISTRAM);
    for (class, (_, deeds)) in PRIMES.into_iter().zip(player.fight_together(&PRIMES)) {
        judge(class, &deeds, &mut wrong);
    }
    let ground = player.ground();
    eprintln!("ESR DATA the last drops {ground:?}");
    assert_eq!(player.uniques("Hellfire Torch"), 1, "one Hellfire Torch");
    assert_eq!(ground.iter().filter(|(code, _)| code == "std").count(), 1, "one Standard of Heroes");
    assert!(wrong.is_empty(), "{wrong:#?}");
    eprintln!("ESR PASS uber fights");
}

/// Uber Diablo answers an enemy who holds Meteor with a wall of fire.
#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_uber_diablo_fears_meteor() {
    const PRIME_FIREWALL: u32 = 1321;
    let mut player = champion_of(SORCERESS);
    let player = &mut player;
    let rows = super::super::play::read_table("skills.txt");
    let meteor = rows.iter().find(|row| row["skill"] == "Meteor Shower").unwrap()["*Id"].parse().unwrap();
    player.warp(2);
    player.wire.send(ClientMessage::SelectSkill(c2s::SelectSkill { skill: meteor, hand: 0, source: u32::MAX }));
    player.debug(json!({"op": "spawn-monster", "class": 705, "dx": 6, "dy": 0}));
    let boss = player.find(MONSTER, 705);
    let mut foes = [(boss, Deeds::default())];
    player.stand_near(0, &mut foes);
    assert!(foes[0].1.skills.contains_key(&PRIME_FIREWALL), "{:?}", foes[0].1.skills);
    eprintln!("ESR PASS Uber Diablo fears Meteor");
}

/// Another player in the same game.
struct Guest {
    wire: Wire,
    name: &'static str,
    owner: u32,
}

impl Player {
    fn guest(&self, name: &'static str) -> Guest {
        let (wire, owner) = join_veteran(self.address, name, SORCERESS, |save| finish_quests(save, SORCERESS, "hell", 41));
        Guest { wire, name, owner }
    }

    /// The other player acts now.
    fn swap(&mut self, guest: &mut Guest) {
        std::mem::swap(&mut self.wire, &mut guest.wire);
        std::mem::swap(&mut self.name, &mut guest.name);
        std::mem::swap(&mut self.owner, &mut guest.owner);
    }

    fn mode(&mut self) -> i64 {
        self.debug(json!({"op": "player"}))["mode"].as_i64().unwrap()
    }

    /// The living bosses of the level with their unit ids.
    fn primes(&mut self) -> BTreeSet<(u32, u32)> {
        let mut bosses = BTreeSet::new();
        self.tour(|player| {
            let living = player.units().into_iter().filter(|unit| unit.kind == MONSTER && ![0, 12].contains(&unit.mode));
            bosses.extend(living.filter_map(|unit| Some((unit.class.parse().ok()?, unit.guid))).filter(|(class, _)| PRIMES.contains(class)));
            false
        });
        bosses
    }
}

/// Two players in Tristram: one dies, revives and comes back, the other leaves and comes back, one leaves the game. The
/// bosses are the same ones all the time and leave one Torch.
#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_uber_tristram_with_two_players() {
    let mut player = fighter();
    let player = &mut player;
    let mut guest = player.guest("Guest");
    for organ in ["dhn", "bey", "mbr"] {
        player.receive(organ);
    }
    let portal = player.open_portal(&["dhn", "bey", "mbr"]);
    player.enter(&portal, TRISTRAM);
    let bosses = player.primes();
    assert_eq!(bosses.iter().map(|boss| boss.0).collect::<Vec<_>>(), PRIMES);

    player.swap(&mut guest);
    player.warp(TOWN);
    player.enter(&portal, TRISTRAM);
    player.find(MONSTER, 705);
    // A sorceress without the guard of the other player.
    player.debug(json!({"op": "stat", "stat": 6, "set": 10 << 8}));
    for _ in 0..60 {
        player.wait(500);
        if [0, DEAD_PLAYER].contains(&player.mode()) {
            break;
        }
    }
    player.wait(3000);
    assert_eq!(player.mode(), DEAD_PLAYER, "the bosses kill a weak player");
    player.wire.send(ClientMessage::Move(MoveCommand::Resurrect));
    player.arrives(TOWN);
    assert_ne!(player.mode(), DEAD_PLAYER);
    player.guard();
    player.enter(&portal, TRISTRAM);
    player.refill();
    eprintln!("ESR PASS back in Tristram after a death");

    player.swap(&mut guest);
    player.warp(TOWN);
    player.enter(&portal, TRISTRAM);
    assert_eq!(player.primes(), bosses, "no new bosses");
    eprintln!("ESR PASS back in Tristram through the open portal");

    player.slay(704);
    // The other player leaves the game between two bosses and joins again.
    guest.wire.leave();
    player.slay(705);
    let mut guest = player.guest("Guestb");
    player.swap(&mut guest);
    player.guard();
    player.warp(TOWN);
    player.enter(&portal, TRISTRAM);
    player.swap(&mut guest);
    assert_eq!(player.ground().iter().filter(|(code, _)| code == "std").count(), 0, "not before the last boss");
    player.slay(709);
    let ground = player.ground();
    assert_eq!(player.uniques("Hellfire Torch"), 1, "one Hellfire Torch: {ground:?}");
    assert_eq!(ground.iter().filter(|(code, _)| code == "std").count(), 2, "a Standard of Heroes for each player: {ground:?}");

    // The dead stay dead for those who come later.
    player.swap(&mut guest);
    player.warp(TOWN);
    player.enter(&portal, TRISTRAM);
    assert!(player.primes().is_empty());
    eprintln!("ESR PASS two players in Tristram");
}

/// Diablo Clone in a fight, with Annihilus or a charm of his among the drops.
#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_uber_diablo_clone() {
    let mut player = fighter();
    let player = &mut player;
    player.warp(2);
    player.debug(json!({"op": "spawn-monster", "class": 333, "dx": 6, "dy": 0}));
    let deeds = player.fight(333);
    let ground = player.ground();
    eprintln!("ESR DATA Diablo Clone drops {ground:?}");
    let mut wrong = Vec::new();
    judge(333, &deeds, &mut wrong);
    if ground.is_empty() {
        wrong.push("no drop".into());
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    eprintln!("ESR PASS Diablo Clone");
}

/// Talic, Madawc and Korlic the Eternal wait in the last level of the Icecrown Citadel. They hold ESR's place of the
/// Colossal Ancients: the last one leaves the Eternal Hourglass, and the door behind them opens.
#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_uber_eternals() {
    let mut player = fighter();
    let player = &mut player;
    player.warp(203);
    let door = |player: &mut Player| player.find(OBJECT, 564).mode;
    assert_ne!(door(player), DOOR_OPEN, "the door is shut");
    let mut wrong = Vec::new();
    for (class, (_, deeds)) in ETERNALS.into_iter().zip(player.fight_together(&ETERNALS)) {
        judge(class, &deeds, &mut wrong);
    }
    let ground = player.ground();
    eprintln!("ESR DATA the Eternals drop {ground:?}");
    assert_eq!(player.uniques("Eternal Hourglass"), 1, "one Eternal Hourglass");
    assert_eq!(door(player), DOOR_OPEN, "the door opens");
    assert!(wrong.is_empty(), "{wrong:#?}");
    eprintln!("ESR PASS the Eternals");
}
