//! The terror zone of the hour with a player who goes through it, and the Herald that comes for him.

use super::*;
use super::ubers::fighter;

/// The level of a Herald's message.
fn herald_level(message: &Msg) -> Option<u8> {
    match message {
        Msg::Server(ServerMessage::GameEvent(event)) if event.event_type == d2_gs::d2gs_events::HERALD_COMES => Some(event.payload[1]),
        _ => None,
    }
}

/// Every level of the zone is desecrated. The way through it calls Heralds: the message, then the Herald where a monster
/// fell, stronger than its kind, and it dies in a fight.
#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_terror_zone_and_herald() {
    let mut player = fighter();
    let player = &mut player;
    let zone = player.wire.seen.iter().rev().find_map(|message| match message {
        Msg::Raw(frame) if frame[0] == d2r::TERROR_ZONE => match d2r::Event::decode(frame).unwrap() {
            d2r::Event::TerrorZone(zone) => Some(zone),
            _ => None,
        },
        _ => None,
    }).expect("the zone is announced");
    let levels: Vec<i64> = zone.levels.iter().map(|level| level.level_id.into()).collect();
    eprintln!("ESR DATA terror zone {levels:?}");
    assert!(zone.enabled && !levels.is_empty());

    let mut called = Vec::new();
    for &level in &levels {
        player.warp(level);
        player.wire.seen.clear();
        player.steps();
        let mut terrorized = 0;
        player.tour(|player| {
            terrorized += player.steps().iter().filter(|step| {
                let words: Vec<&str> = step.split(' ').collect();
                words[1] == "state" && words[2].starts_with("1:") && words[3] == "189"
            }).count();
            player.slay_all_near();
            // The next step would kill the Herald as well.
            player.wire.seen.iter().any(|message| herald_level(message).is_some())
        });
        eprintln!("ESR DATA level {level}: {terrorized} desecrated monsters");
        assert!(terrorized > 0, "level {level} has no desecrated monsters");
        called.extend(player.wire.seen.iter().filter_map(herald_level));
        if !called.is_empty() {
            break;
        }
    }
    eprintln!("ESR DATA Heralds called in {called:?}");
    assert!(!called.is_empty(), "no Herald in a whole zone");
    // Its spawner stands for five seconds.
    player.wait(7000);
    let units = player.units();
    let herald = units.into_iter().filter(|unit| unit.kind == MONSTER && ![0, 12].contains(&unit.mode)).find(|unit| {
        player.control.debug_quietly(json!({"op": "monster", "name": player.name, "guid": unit.guid})).is_some_and(|m| m["herald"].as_i64() == Some(1))
    });
    let herald = herald.expect("the Herald came");
    let deeds = player.fight_unit(herald);
    assert!(deeds.player_lost > 0, "the Herald hurts");
    eprintln!("ESR DATA the Herald leaves {:?}", player.ground());
    eprintln!("ESR PASS terror zone and Herald");
}
