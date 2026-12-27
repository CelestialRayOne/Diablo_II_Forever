//! ESR's added levels, built from its real tables.

use crate::{data_source::DataSource, item::esr_data_tests::source, live_handoff::LiveGame, preset_resources::act45::COLOSSAL_SUMMIT};

use super::{generated::{World, WorldSource}, tests::start, warp_tile::{resolve_warp_destination, take_stairs}};

/// ESR's maps, its Goblin Realm and its extra dungeons stand in Act V on every map seed.
#[test]
#[ignore = "needs D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_data_act_five_has_every_added_level() {
    let mut data = source();
    for seed in [1, 20, 4711, 0x7fff_0001] {
        let started = std::time::Instant::now();
        let (source, stage) = WorldSource::generate_act5_for_difficulty(&mut data, seed, 2).unwrap();
        let levels: Vec<i32> = source.wild_levels.iter().map(|level| level.id).filter(|&id| id > COLOSSAL_SUMMIT).collect();
        eprintln!("seed {seed}: {} rooms in {:?}", stage.rooms.len(), started.elapsed());
        // ESR took the map of the Colossal Summit away.
        assert_eq!(source.plains_error.as_deref(), Some("level 137: lvlprest.bin has no row for LevelId 0x89"), "seed {seed}");
        assert_eq!(levels, (COLOSSAL_SUMMIT + 1..=214).collect::<Vec<_>>(), "seed {seed}");
    }
}

/// A portal can put a player into every added level.
#[test]
#[ignore = "needs D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_data_every_added_level_can_be_entered_and_left() {
    let mut data = source();
    for seed in [1, 20, 4711, 0x7fff_0001] {
        let wrong = wrong_ways(&mut data, seed);
        assert!(wrong.is_empty(), "seed {seed}: {wrong:?}");
    }
}

fn wrong_ways(data: &mut DataSource, seed: u32) -> Vec<String> {
    let (source, stage) = WorldSource::generate_act5_for_difficulty(data, seed, 2).unwrap();
    let game = LiveGame { difficulty: 2, expansion: true, multiplayer: true };
    let mut world = World::new(&source, stage, start(), game).unwrap();
    let mut map = world.map.take().unwrap();
    let mut wrong = Vec::new();
    let (town_room, [x, y]) = world.init_level(&mut map, source.wild_levels[0].id, 11, 3).unwrap().unwrap();
    for level in COLOSSAL_SUMMIT + 1..=214 {
        // A map item opens a portal and its return portal.
        match world.open_cube_red_portal(&mut map, town_room, [x, y], 1, level as u8) {
            Ok(Some((near, far, _))) if world.rooms[world.object(far).unwrap().room].level == level => world.free_object(&mut map, near),
            other => wrong.push(format!("{level}: {:?}", other.map(|made| made.is_some()))),
        }
    }
    // Every way out of them, and into them, has a room at its other end.
    for level in source.wild_levels.iter() {
        let level = level.id;
        let (vis, warp) = world.level_vis_warp(level).unwrap();
        if level <= COLOSSAL_SUMMIT && vis.iter().all(|&to| to <= COLOSSAL_SUMMIT) {
            continue;
        }
        for slot in 0..8 {
            let to = vis[slot];
            if to == 0 || warp[slot] == -1 {
                continue;
            }
            let Some(room) = world.rooms.iter().position(|room| room.level == level && room.flags & (0x10 << slot) != 0) else {
                // Some mazes list the way back twice, one for each side of the stairs, and a crypt never leads on.
                if (0..8).any(|other| other != slot && vis[other] == to) || level == 143 {
                    continue;
                }
                wrong.push(format!("{level}: no room has the way to {to} (warp {})", warp[slot]));
                continue;
            };
            world.init_room_ex(&mut map, room).unwrap();
            if !world.populated[room] {
                world.set_some_room_flags(&mut map, room).unwrap();
            }
            let Some(stairs) = world.room_warps(room).into_iter().find(|stairs| stairs.class == warp[slot]) else {
                wrong.push(format!("{level}: the room to {to} has no warp {}", warp[slot]));
                continue;
            };
            let Some((far, _)) = resolve_warp_destination(&world, room, warp[slot]) else {
                wrong.push(format!("{level}: the way to {to} (warp {}) has no other end", warp[slot]));
                continue;
            };
            if !matches!(take_stairs(&mut world, &mut map, stairs.guid, 2), Ok(Some(_))) {
                wrong.push(format!("{level}: the way to {to} (warp {}) has no place to arrive", warp[slot]));
                continue;
            }
            // The far room is freed after everybody left it, and the stairs still lead there.
            world.save_or_free_objects(&mut map, far, 0).unwrap();
            world.remove_room_from_act(&mut map, far, 0);
            if !matches!(take_stairs(&mut world, &mut map, stairs.guid, 2), Ok(Some(_))) {
                wrong.push(format!("{level}: the way to {to} (warp {}) works only once", warp[slot]));
            }
        }
    }
    wrong
}

/// Unique monsters come from the same slots of the level on every difficulty: the Normal monster of the slot in
/// Normal, and never the goblin that only `nmon` lists in Nightmare.
#[test]
#[ignore = "needs D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_data_unique_monsters_of_the_blood_moor() {
    const MOOR: i32 = 2;
    // Zombie, Fallen, quill rat and skeleton of each difficulty.
    for (difficulty, expected) in [(0, [5, 19, 63, 0]), (1, [7, 21, 65, 2])] {
        let mut found = std::collections::BTreeSet::new();
        for seed in 1..=6 {
            let mut data = source();
            let (source, stage) = WorldSource::generate_for_difficulty(&mut data, seed, difficulty).unwrap();
            let game = LiveGame { difficulty, expansion: true, multiplayer: true };
            let mut world = World::new(&source, stage, start(), game).unwrap();
            let mut map = world.map.take().unwrap();
            for room in 0..world.rooms.len() {
                if world.rooms[room].level == MOOR {
                    world.init_room_ex(&mut map, room).unwrap();
                }
            }
            world.init_new_rooms(&mut map).unwrap();
            found.extend(world.population.units.iter().filter_map(|unit| {
                let monster = unit.monster.as_ref()?;
                // Champions and random uniques, not their minions.
                (monster.monster_type & (4 | 8) != 0 && monster.monster_type & 0x10 == 0 && monster.super_unique < 0).then_some(unit.class)
            }));
        }
        assert!(found.len() > 1, "{difficulty}: {found:?}");
        assert!(found.iter().all(|class| expected.contains(class)), "{difficulty}: {found:?}");
    }
}
