//! The uber bosses of ESR in real fights: they use their skills on a player, take its damage and die of it.

use super::super::play::join_veteran;
use super::*;

const NECROMANCER: usize = 2;
const BONE_SPIRIT: u16 = 513;
const TOWN: i64 = 109;
const TRISTRAM: i64 = 136;
const DEAD_PLAYER: i64 = 17;
/// Lilith, Uber Duriel and Uber Izual with their organs, in the order of their levels.
const ORGANS: [(u32, &str); 3] = [(707, "dhn"), (708, "bey"), (706, "mbr")];
/// Uber Mephisto, Uber Diablo and Uber Baal.
const PRIMES: [u32; 3] = [704, 705, 709];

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

    /// Stands for a while in the reach of the boss `guid`, near and far, then kills it with Bone Spirits.
    pub(super) fn fight(&mut self, class: u32) -> Deeds {
        let boss = self.find(MONSTER, class);
        self.fight_unit(boss)
    }

    pub(super) fn fight_unit(&mut self, boss: Unit) -> Deeds {
        let class = boss.class.clone();
        let start = self.monster(boss.guid).unwrap();
        eprintln!("ESR DATA boss {class}: {start}");
        self.steps();
        let mut deeds = Deeds::default();
        for (dx, dy) in [(2, 1), (9, 0), (2, 1), (0, 16), (3, 0), (12, 12), (1, 2), (0, 8)].repeat(2) {
            let Some(now) = self.monster(boss.guid) else { break };
            let [x, y] = ["x", "y"].map(|side| now[side].as_u64().unwrap() as u16);
            self.go((x + dx, y + dy));
            for _ in 0..3 {
                self.wait(1000);
                self.refill();
            }
            deeds.read(&self.steps(), boss.guid, self.owner);
        }
        let mut seconds = 0;
        loop {
            let Some(now) = self.monster(boss.guid).filter(|now| ![0, 12].contains(&now["mode"].as_i64().unwrap())) else { break };
            assert!(seconds < 400, "{class} lives on: {now}");
            let [x, y] = ["x", "y"].map(|side| now[side].as_u64().unwrap() as u16);
            let (own_x, own_y) = self.at();
            if own_x.abs_diff(x) + own_y.abs_diff(y) > 14 {
                self.go((x + 6, y));
            }
            self.refill();
            self.cast(BONE_SPIRIT, CastTarget::Unit { unit_type: MONSTER, unit_id: boss.guid }, 2000);
            seconds += 2;
            deeds.read(&self.steps(), boss.guid, self.owner);
        }
        self.wait(2500);
        deeds.read(&self.steps(), boss.guid, self.owner);
        eprintln!(
            "ESR DATA fight {class}: dead after {seconds} s; skills {:?}; missiles {:?}; modes {:?}; states {:?}; {} hits of {}; \
             the player lost {} and got states {:?}; came {:?}; unported {:?}",
            deeds.skills, deeds.missiles, deeds.modes, deeds.states, deeds.hits, deeds.damage, deeds.player_lost,
            deeds.player_states, deeds.company, deeds.unported
        );
        deeds
    }

    /// What lies on the ground of this level, as code and quality.
    pub(super) fn ground(&mut self) -> Vec<(String, u32)> {
        self.units().into_iter().filter(|unit| unit.kind == ITEM).map(|unit| (unit.class, unit.mode)).collect()
    }
}

pub(super) fn fighter() -> Player {
    let mut player = champion_of(NECROMANCER);
    // Nothing of these bosses is weak, so the magic of the player is strong.
    for (stat, value) in [(357, 20_000), (358, 90)] {
        player.debug(json!({"op": "stat", "stat": stat, "set": value}));
    }
    player
}

/// The skills in the row of each boss that its AI uses.
fn wanted_skills(class: u32) -> &'static [u32] {
    match class {
        704 => &[1105, 1088, 325, 1106, 1107, 1108],
        705 => &[1101, 1102, 1103, 1104, 1345, 1321, 1346, 349],
        // It teleports only when a wall is in its way.
        706 => &[1100, 459],
        707 => &[1269, 1348],
        708 => &[10, 144, 326],
        // Its row lets it cast Lower Resist within a distance of 0 only.
        709 => &[316, 318, 1110],
        976 => &[719],
        977 => &[714, 715, 716],
        _ => &[1125, 713],
    }
}

fn judge(class: u32, deeds: &Deeds, wrong: &mut Vec<String>) {
    let missing: Vec<_> = wanted_skills(class).iter().filter(|id| !deeds.skills.contains_key(id)).collect();
    if !missing.is_empty() {
        wrong.push(format!("{class} never used {missing:?}"));
    }
    if deeds.player_lost == 0 {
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
    for class in PRIMES {
        judge(class, &player.fight(class), &mut wrong);
    }
    let ground = player.ground();
    eprintln!("ESR DATA the last drops {ground:?}");
    assert_eq!(ground.iter().filter(|(code, quality)| code == "cm2" && *quality == 7).count(), 1, "one Hellfire Torch");
    assert_eq!(ground.iter().filter(|(code, _)| code == "std").count(), 1, "one Standard of Heroes");
    assert!(wrong.is_empty(), "{wrong:#?}");
    eprintln!("ESR PASS uber fights");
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

    /// The living bosses of Tristram around the player, with their life.
    fn primes(&mut self) -> BTreeMap<u32, (u32, i64)> {
        let units = self.units();
        let bosses = units.iter().filter(|unit| unit.kind == MONSTER && ![0, 12].contains(&unit.mode));
        let bosses: Vec<(u32, u32)> = bosses.filter_map(|unit| Some((unit.class.parse().ok()?, unit.guid))).filter(|(class, _)| PRIMES.contains(class)).collect();
        bosses.into_iter().map(|(class, guid)| (class, (guid, self.monster(guid).unwrap()["life"].as_i64().unwrap()))).collect()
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
    player.tour(|_| false);
    let bosses = player.primes();
    assert_eq!(bosses.keys().copied().collect::<Vec<_>>(), PRIMES);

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
    player.tour(|_| false);
    let again = player.primes();
    assert_eq!(again.iter().map(|(class, boss)| (class, boss.0)).collect::<Vec<_>>(), bosses.iter().map(|(class, boss)| (class, boss.0)).collect::<Vec<_>>(), "no new bosses");
    eprintln!("ESR PASS back in Tristram through the open portal");

    player.fight(704);
    // The other player leaves the game in the middle of the fight and joins again.
    guest.wire.leave();
    player.fight(705);
    let mut guest = player.guest("Guest2");
    player.swap(&mut guest);
    player.guard();
    player.warp(TOWN);
    player.enter(&portal, TRISTRAM);
    player.swap(&mut guest);
    assert_eq!(player.ground().iter().filter(|(code, _)| code == "std").count(), 0, "not before the last boss");
    player.fight(709);
    let ground = player.ground();
    assert_eq!(ground.iter().filter(|(code, quality)| code == "cm2" && *quality == 7).count(), 1, "one Hellfire Torch: {ground:?}");
    assert_eq!(ground.iter().filter(|(code, _)| code == "std").count(), 1, "one Standard of Heroes: {ground:?}");

    // The dead stay dead for those who come later.
    player.swap(&mut guest);
    player.warp(TOWN);
    player.enter(&portal, TRISTRAM);
    player.tour(|_| false);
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
    let skills = [1101, 1102, 1103, 1104, 1345, 1346, 349];
    wrong.extend(skills.iter().filter(|id| !deeds.skills.contains_key(id)).map(|id| format!("skill {id} never used")));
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
    assert_eq!(door(player), 0, "the door is shut");
    let mut wrong = Vec::new();
    for class in [976, 977, 978] {
        assert!(!player.ground().iter().any(|(code, quality)| code == "cm2" && *quality == 7), "not before the last one");
        judge(class, &player.fight(class), &mut wrong);
    }
    let ground = player.ground();
    eprintln!("ESR DATA the Eternals drop {ground:?}");
    assert_eq!(ground.iter().filter(|(code, quality)| code == "cm2" && *quality == 7).count(), 1, "one Eternal Hourglass");
    assert_ne!(door(player), 0, "the door opens");
    assert!(wrong.is_empty(), "{wrong:#?}");
    eprintln!("ESR PASS the Eternals");
}
