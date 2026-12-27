//! The life of a mercenary beside its owner: it fights, learns, falls, is revived for gold and comes along again.

use super::*;

/// The barbarian of act 5, the last kind that is hired.
const HIRED: &str = "561";
const QUAL_KEHK: u32 = 515;
const STRONG: i64 = 100_000 << 8;

impl Player {
    /// The guid of the living mercenary beside the player.
    fn mercenary(&mut self) -> Option<u32> {
        self.units().into_iter().find(|unit| unit.kind == MONSTER && unit.class == HIRED && ![0, 12].contains(&unit.mode)).map(|unit| unit.guid)
    }
}

#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_a_mercenary_fights_learns_falls_and_returns() {
    let rows = super::super::play::read_table("hireling.txt");
    let row = rows.iter().find(|row| row["Class"] == HIRED && row["Level"] == "85").unwrap();
    let (id, rate): (u16, u32) = (row["Id"].parse().unwrap(), row["Exp/Lvl"].parse().unwrap());
    const LEVEL: u32 = 90;
    let experience = rate * LEVEL * LEVEL * (LEVEL + 1);
    let mut player = veteran_with(SORCERESS, "hell", |save| {
        finish_quests(save, SORCERESS, "hell", 41);
        let merc = &mut save.head.header.merc;
        (merc.flags, merc.seed, merc.name, merc.hireling_id, merc.experience) = (0, 77, 0, id, experience);
        save.items.tail.as_mut().unwrap().mercenary.items = Some(Default::default());
        let stats = &mut save.stats.stats;
        let mut gold = stats[0].clone();
        (gold.id, gold.value) = (15, Some(2_000_000));
        stats.retain(|stat| stat.id != 15);
        stats.push(gold);
        stats.sort_by_key(|stat| stat.id);
    });
    let player = &mut player;
    player.guard();
    player.warp(109);
    let merc = player.mercenary().expect("it came along");
    let level = |player: &mut Player, guid: u32| player.debug(json!({"op": "monster", "guid": guid}))["level"].as_i64().unwrap();
    assert_eq!(level(player, merc), i64::from(LEVEL), "its experience is its level");

    // It wears a sword and a cap.
    for (code, body_loc) in [("ssd", 4u8), ("cap", 1)] {
        player.receive(code);
        player.lift(code);
        player.wire.raw(&[0x61, body_loc, 0]);
        player.wait(500);
        assert_eq!(player.holds(code), None, "the mercenary takes the {code}");
    }

    // It kills by itself. The player makes one step: until then an arrival is protected, and its pets do not fight.
    player.warp(2);
    player.steps();
    let merc = player.mercenary().expect("it follows");
    let mut victims = Vec::new();
    for (dx, dy) in [(4, 0), (5, 2), (3, -3)] {
        victims.push(player.guid(json!({"op": "spawn-monster", "class": 5, "dx": dx, "dy": dy, "life": 40 << 8})));
    }
    let (x, y) = player.at();
    player.wire.send(ClientMessage::Move(MoveCommand::Walk(Position { x: x + 1, y })));
    let mut steps = Vec::new();
    for _ in 0..30 {
        player.wait(1000);
        steps.extend(player.steps());
        if victims.iter().all(|guid| steps.iter().any(|step| step.ends_with(&format!(" mode 1:{guid} 12")))) {
            break;
        }
    }
    let own = format!("1:{merc}");
    let hits = steps.iter().filter(|step| step.split(' ').nth(1) == Some("hit") && step.split(' ').nth(2) == Some(&own)).count();
    let dead = victims.iter().filter(|guid| steps.iter().any(|step| step.ends_with(&format!(" mode 1:{guid} 0")))).count();
    eprintln!("ESR DATA the mercenary lands {hits} hits and kills {dead}");
    assert!(hits > 0 && dead == victims.len(), "it kills all three");

    // Then it falls to a monster that is far too strong for it.
    player.debug(json!({"op": "monster", "guid": merc, "life": 1 << 8}));
    player.guid(json!({"op": "spawn-monster", "class": 706, "dx": 3, "dy": 1, "life": STRONG}));
    for _ in 0..60 {
        if player.mercenary().is_none() {
            break;
        }
        player.wait(500);
    }
    assert_eq!(player.mercenary(), None, "it falls");
    player.wait(1500);

    // Qual-Kehk brings it back for gold, with its gear.
    player.warp(109);
    let before = player.stat(14) + player.stat(15);
    let npc = player.find(MONSTER, QUAL_KEHK);
    player.interact(&npc);
    player.wire.send(ClientMessage::NpcInit(c2s::NpcInit { unit_type: MONSTER, unit_id: npc.guid }));
    player.wait(400);
    player.wire.send(ClientMessage::ResurrectMerc(c2s::ResurrectMerc { npc_id: npc.guid }));
    player.wait(1500);
    player.wire.send(ClientMessage::NpcCancel(c2s::NpcCancel { unit_type: MONSTER, unit_id: npc.guid }));
    player.wait(500);
    let paid = before - player.stat(14) - player.stat(15);
    let revived = player.mercenary().expect("it is revived");
    eprintln!("ESR DATA revived for {paid} gold at level {}", level(player, revived));
    assert!(paid > 0 && level(player, revived) >= i64::from(LEVEL));

    // It is saved with its experience and its two items.
    let mods = required("D2_SERVER_ESR_MODS_DIR");
    let _mods = init_server_mods(Some(&mods), false, None).unwrap();
    let mut source = DataRoot::native_d2r(&required("D2_SERVER_TEST_DATA_D2R")).with_data_profile(PROFILE).unwrap().open(true).unwrap();
    let tables = NativeTables::read(&mut source).unwrap();
    let saved = player.wire.leave();
    let save = D2rSave::parse_extended(&saved, tables.save_tables()).unwrap();
    assert!(save.head.header.merc.experience > experience, "the kills are its experience");
    let worn = save.items.tail.as_ref().unwrap().mercenary.items.as_ref().unwrap().items.len();
    assert_eq!(worn, 2, "the sword and the cap");
    // The game ends with its last player, and its host with it.
    let (control, address) = Control::spawn_game(&required("D2_SERVER_TEST_DATA_D2R"), &mods, "hell");
    let mut wire = Wire::connect(address);
    let owner = wire.join(player.name, SORCERESS as u8, &saved, false);
    (player.control, player.wire, player.owner, player.address) = (control, wire, owner, address);
    player.wait(1500);
    assert!(player.mercenary().is_some(), "it comes along again");
    eprintln!("ESR PASS the life of a mercenary");
}
