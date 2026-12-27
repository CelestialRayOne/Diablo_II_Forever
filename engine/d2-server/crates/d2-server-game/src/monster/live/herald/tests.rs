use super::*;
use crate::{
    egress::vitals::PlayerVitals,
    item::tc::native::HERALD_TIER,
    monster::live_tests::fixture_rules,
    terror_zone::{Calendar, HeraldCurve, HeraldLevel, HeraldTier, Rules as ZoneRules},
};

/// The spawner's frames until the Herald comes.
const DELAY: i32 = 125;

fn zone() -> ActiveZone {
    let tier = HeraldTier {
        curve: Some(HeraldCurve { asymptote: 200.0, slope: 0.0, midpoint: 0.0, vertical_shift: 0.0 }),
        health_percent: 100, damage_percent: 50, treasure_level: 3, ..Default::default()
    };
    ActiveZone {
        id: "test".into(),
        levels: vec![2, 3, 4],
        expires_at: 3600,
        rules: ZoneRules { min: 1, max: 90, boost_level: 2, boost_experience_percent: 25, difficulty_scale: 1 },
        herald_tiers: vec![tier; 6],
        herald_levels: [(2, "a", 1.0), (3, "a", 3.0), (4, "b", 1.0)].into_iter().map(|(level_id, group, weight)| {
            HeraldLevel { level_id, zone_data_id: group.into(), zone_completion_weight: weight }
        }).collect(),
        umod_boosts: Vec::new(),
        always_umods: Vec::new(),
        level_rules: Vec::new(),
    }
}

fn encounter(rules: Rules, active: &ActiveZone, level: i32) -> (Area, Game) {
    let mut game = Game::default();
    game.clients.push(Client {
        room: Some(0), guid: 12, level: 1,
        unit: Some(PlayerVitals { hitpoints: 100 << 8, max_life: 100 << 8, position: (100, 100), ..Default::default() }),
        ..Default::default()
    });
    let player = PlayerSpec {
        client: 0, strength: 20, dexterity: 20, armor_class: 0, tohit: 0, tohit_factor: 5,
        seed: (1, 2), vitality: 20, energy: 15, stats: &[],
    };
    let mut area = Area::new(rules, &game, &[player], &[]);
    area.set_rooms([(0, ai_view::LiveRoom {
        rect: [80, 80, 80, 80], near: vec![0], seed: Seed::from_initial(7),
        town: false, los_draw: false, level, populated: true,
    })]);
    area.set_terror_zone(Some(active), 79);
    area.sync_players_in(&game);
    (area, game)
}

fn fixture() -> (Area, Game) {
    fixture_at(&zone(), 2)
}

fn fixture_at(active: &ActiveZone, level: i32) -> (Area, Game) {
    let mut rules = fixture_rules();
    rules.runtime_profile = crate::RuntimeProfile::d2r34_vanilla();
    rules.difficulty = 2;
    rules.class.spawn_col = Some(0);
    rules.states.flags.resize(HERALD as usize + 1, 0);
    rules.monlvl.resize(100, rules.monlvl[1]);
    let (mut area, game) = encounter(rules, active, level);
    let mut combat = combat::CombatRules::default();
    combat.summon.monstats_count = 100;
    combat.missiles = vec![combat::MissileRow { srv_hit_func: HIT_SPAWN_HERALD, range: DELAY, always_explode: true, ..Default::default() }];
    area.st.combat.rules = Some(combat);
    (area, game)
}

fn spawn(guid: u32) -> SpawnSpec {
    SpawnSpec { guid, x: 110 + (guid % 8) as i32 * 4, y: 110, seed: (17, 666), room: 0, class: None, creation_level: None }
}

/// The level's monsters and rooms, half of the rooms reached.
fn populate(area: &mut Area, level: i32, spawn: u32, kill: u32) {
    let quests = area.st.quests.get_or_insert_with(|| Box::new(crate::quest::Quests::new(0, true, 2)));
    quests.regions.insert(level, crate::quest::Region { spawn, kill, rooms_count: 2, level_rooms: 4, ..Default::default() });
}

fn wait(area: &mut Area, game: &mut Game, frames: i32) {
    for _ in 0..frames {
        area.game_loop(game).unwrap();
    }
}

fn heralds(area: &Area) -> Vec<&Unit> {
    area.st.units.iter().filter(|u| u.kind == UNIT_MONSTER && u.state(HERALD)).collect()
}

#[test]
fn a_level_counts_by_its_rooms_and_its_kills_and_its_weight() {
    let (mut area, _) = fixture();
    let active = zone();
    populate(&mut area, 2, 4, 2);
    assert_eq!(area.st.group_completion(&active, "a"), 6.25, "half the rooms, half the kills, a quarter of the weight");
    populate(&mut area, 3, 10, 10);
    assert_eq!(area.st.group_completion(&active, "a"), 43.75);
    assert_eq!(area.st.group_completion(&active, "b"), 0.0, "not reached");
    populate(&mut area, 4, 0, 0);
    assert_eq!(area.st.group_completion(&active, "b"), 50.0, "a level without monsters counts by its rooms");
}

#[test]
fn only_the_progress_since_the_last_herald_counts() {
    let (mut area, game) = fixture();
    let mut active = zone();
    // No chance below 5 percent, always above.
    active.herald_tiers.iter_mut().for_each(|tier| {
        tier.curve = Some(HeraldCurve { asymptote: 400.0, slope: 50.0, midpoint: 5.0, vertical_shift: -200.0 });
    });
    area.set_terror_zone(Some(&active), 79);
    area.add_spawns(&game, &[spawn(1), spawn(2), spawn(3), spawn(4)], 1);
    let mut called = |guid, kill: u32| {
        // The death itself adds one more.
        populate(&mut area, 2, 40, kill - 1);
        assert!(area.kill_scripted(guid, 0));
        area.take_called_heralds()
    };
    assert_eq!(called(1, 10), [] as [u32; 0], "3.1 percent");
    assert_eq!(called(2, 20), [2], "6.25 percent");
    assert_eq!(called(3, 30), [] as [u32; 0], "3.1 percent more");
    assert_eq!(called(4, 40), [2]);
}

#[test]
fn every_kill_calls_its_own_herald_where_it_fell() {
    let (mut area, mut game) = fixture();
    populate(&mut area, 2, 9, 0);
    area.add_spawns(&game, &[spawn(1), spawn(2)], 1);
    let fell: Vec<_> = [1, 2].map(|id| area.st.units[id].pos).into();
    assert!(area.kill_scripted(1, 0) && area.kill_scripted(2, 0));
    assert_eq!(area.take_called_heralds(), [2, 2]);
    assert_eq!(area.st.combat.flights.len(), 2);
    wait(&mut area, &mut game, DELAY - 2);
    assert!(heralds(&area).is_empty());
    wait(&mut area, &mut game, 4);
    let mut came = heralds(&area);
    came.sort_by_key(|u| u.stat(HERALD_TIER));
    assert_eq!(came.iter().map(|u| u.stat(HERALD_TIER)).collect::<Vec<_>>(), [1, 2], "the tier rises with the call");
    assert!(came.iter().zip(&fell).all(|(u, at)| (u.pos.0 - at.0).abs() < 8 && u.state(DESECRATED)), "{fell:?}");
    assert_eq!(came[0].stat(stat::LEVEL), 84);
    let guid = came[0].guid;
    assert!(area.kill_scripted(guid, 0));
    assert!(area.take_called_heralds().is_empty(), "a Herald calls no other");
    assert!(area.st.heralds.coming.is_empty());
}

#[test]
fn the_players_in_sight_see_where_a_herald_will_come() {
    use d2_gs::d2gs_messages::ServerMessage;
    let (mut area, mut game) = fixture();
    populate(&mut area, 2, 9, 1);
    area.add_spawns(&game, &[spawn(1)], 1);
    let fell = area.st.units[1].pos;
    area.with_game_ctx(Some(&mut game), |ctx| ctx.herald_kill(1));
    let shown = game.clients[0].queue.chain().iter().find_map(|packet| match ServerMessage::decode(packet.as_ref()) {
        Ok(ServerMessage::Missile(m)) => Some(m),
        _ => None,
    }).unwrap();
    assert_eq!((shown.zero_01, shown.missile, shown.level, shown.current_frame), (1, 0, 1, DELAY as i16));
    assert_eq!(((shown.x, shown.y), (shown.first_x, shown.first_y)), (fell, fell));
}

/// D2RCore c0de538a326.
#[test]
fn after_the_seals_the_heralds_of_the_chaos_sanctuary_come_to_a_player() {
    use crate::quest::{Quests, int};
    for (level, seals, to_player) in [(108, true, true), (108, false, false), (2, true, false)] {
        let mut active = zone();
        active.levels.push(108);
        active.herald_levels.push(HeraldLevel { level_id: 108, zone_data_id: "c".into(), zone_completion_weight: 1.0 });
        let (mut area, game) = fixture_at(&active, level);
        let mut quests = Quests::new(0, true, 2);
        let index = quests.find(int::TERRORS_END).unwrap();
        quests.list[index].sp.a4q2.all_seals_activated = seals;
        area.st.quests = Some(Box::new(quests));
        populate(&mut area, level, 9, 0);
        area.add_spawns(&game, &[spawn(1)], 1);
        let fell = area.st.units[1].pos;
        assert!(area.kill_scripted(1, 0));
        let at = area.st.combat.flights.values().map(|f| combat::cell(f.fixed)).next().unwrap();
        assert_eq!(at, if to_player { (100, 100) } else { fell }, "level {level}, seals {seals}");
    }
}

#[test]
fn a_herald_without_a_way_in_waits_for_a_player_to_change_rooms() {
    let (mut area, mut game) = fixture();
    populate(&mut area, 2, 9, 0);
    area.add_spawns(&game, &[spawn(1)], 1);
    assert!(area.kill_scripted(1, 0));
    // Its spawner goes away with its room.
    area.st.combat.flights.clear();
    wait(&mut area, &mut game, 5);
    assert_eq!((area.st.combat.flights.len(), area.st.heralds.coming.len()), (0, 1));
    // The player was next door until now.
    let next = ai_view::LiveRoom { rect: [0, 80, 80, 80], ..area.st.ai.rooms[&0].clone() };
    area.st.ai.rooms.insert(1, next);
    area.st.heralds.rooms.insert(0, 1);
    wait(&mut area, &mut game, 1);
    assert_eq!(area.st.combat.flights.len(), 1);
    wait(&mut area, &mut game, DELAY + 1);
    assert_eq!(heralds(&area).len(), 1);
    assert!(area.st.heralds.coming.is_empty());
}

#[test]
fn restored_leader_retains_its_name_and_stays_out_of_population_counts() {
    let (mut area, mut game) = fixture();
    populate(&mut area, 2, 9, 0);
    area.add_spawns(&game, &[spawn(1)], 1);
    assert!(area.kill_scripted(1, 0));
    wait(&mut area, &mut game, DELAY + 1);
    let name = area.st.combat.monskill.name_seed[&2];
    let save = inactive::SaveRules { save_monsters: true, restore: 1 };
    let record = area.save_or_free_monster(2, &save, &mut || 0).unwrap();
    assert_ne!(record.type_flags & inactive::type_flag::MONSTER_FLAG2, 0);
    assert_eq!(record.type_flags & inactive::type_flag::BIT0, 0);
    let spec = SpawnSpec { x: record.pos.0, y: record.pos.1, ..spawn(record.guid) };
    area.add_spawns_with_restores(&game, &[spec], 1, std::slice::from_ref(&record));
    area.restore_monster(&record, &|_| true);
    let leader = &area.st.units[3];
    assert!(leader.summoner && leader.state(HERALD));
    assert_eq!(leader.stat(stat::MAXHP), record.max_hp);
    assert_eq!(area.st.combat.monskill.name_seed[&3], name);
    let output = MonsterOutput { st: &mut area.st };
    assert_eq!(output.umod_block(3).unwrap().name_seed, name);
    assert_ne!(area.monster_type_flags(3) & montype::UNIQUE, 0);
}

#[test]
fn a_heralds_minion_keeps_its_boost_when_the_room_comes_back() {
    let (mut area, game) = fixture();
    area.add_spawns(&game, &[spawn(1)], 1);
    let before = area.st.units[1].stat(stat::MAXHP);
    let regeneration = area.st.units[1].stat(stat::HPREGEN);
    let damage = |unit: &Unit| ELEMENT_MASTERIES.map(|id| unit.stat(id));
    let plain = damage(&area.st.units[1]);
    area.with_ctx(|ctx| ctx.herald_bonus(1, 2, true, 150, 10, 4));
    let check = |unit: &Unit| {
        assert_eq!((unit.stat(stat::MAXHP), unit.stat(stat::HITPOINTS)), (before * 5 / 2, before * 5 / 2));
        assert_eq!((damage(unit), unit.stat(HERALD_TIER)), (plain.map(|value| value + 10), 2));
        assert_eq!((unit.stat(stat::HPREGEN), unit.state(HERALD)), (regeneration, false), "only the Herald stops healing");
    };
    check(&area.st.units[1]);
    let save = inactive::SaveRules { save_monsters: true, restore: 1 };
    let record = area.save_or_free_monster(1, &save, &mut || 0).unwrap();
    let spec = SpawnSpec { x: record.pos.0, y: record.pos.1, ..spawn(record.guid) };
    area.add_spawns_with_restores(&game, &[spec], 1, std::slice::from_ref(&record));
    area.restore_monster(&record, &|_| false);
    check(area.st.units.last().unwrap());
}

#[test]
fn the_tier_of_the_game_survives_rotation_and_caps_at_five() {
    let (mut area, mut game) = fixture();
    for index in 1..=6 {
        let mut active = zone();
        active.expires_at += i64::from(index);
        area.set_terror_zone(Some(&active), 79);
        let level = if index % 2 == 1 { 2 } else { 4 };
        area.st.ai.rooms.get_mut(&0).unwrap().level = level;
        populate(&mut area, level, 9, 0);
        let guid = index * 10;
        area.add_spawns(&game, &[spawn(guid)], 1);
        assert!(area.kill_scripted(guid, 0));
        wait(&mut area, &mut game, DELAY + 1);
        assert_eq!(heralds(&area).last().unwrap().stat(HERALD_TIER), index.min(5) as i32);
    }
}

#[test]
fn a_herald_that_cannot_come_stays_called() {
    for case in 0..2 {
        let (mut area, mut game) = fixture();
        populate(&mut area, 2, 9, 0);
        area.add_spawns(&game, &[spawn(1)], 1);
        assert!(area.kill_scripted(1, 0));
        match case {
            0 => area.set_terror_zone(None, 0),
            _ => area.st.map.rooms[0].cells.fill(u16::MAX),
        }
        wait(&mut area, &mut game, DELAY + 1);
        assert!(heralds(&area).is_empty());
        assert_eq!((area.st.heralds.coming.len(), area.st.heralds.last_tier), (1, 1));
    }
}

#[test]
fn games_and_classes_without_heralds_call_none() {
    for case in 0..5 {
        let (mut area, game) = fixture();
        populate(&mut area, 2, 9, 0);
        match case {
            0 => area.st.rules.runtime_profile = crate::RuntimeProfile::legacy_114d(),
            1 => area.st.rules.expansion = false,
            2 => area.st.ai.rooms.get_mut(&0).unwrap().level = 7,
            3 => area.st.rules.class.cannot_herald = true,
            _ => {}
        }
        area.add_spawns(&game, &[spawn(1)], 1);
        if case == 4 {
            area.st.combat.summon.set_flag(1, uflag::NOTC, true);
        }
        assert!(area.kill_scripted(1, 0));
        assert!(area.take_called_heralds().is_empty(), "case {case}");
    }
}

fn moor_herald(tier: usize) -> Coming {
    Coming { level: 2, class: 5, tier, missile: None }
}

/// The tables, the calendar's Hell zone with the Moor in it, and an area of ESR's game.
fn esr_encounter() -> (Area, Game, ActiveZone) {
    use crate::live_handoff::LiveGame;

    let mut source = crate::item::esr_data_tests::source();
    let mut active = Calendar::load(&mut source).unwrap().unwrap().active(1_764_892_800, "rotw", 2, false).unwrap();
    active.levels = vec![2];
    active.level_rules.clear();
    let (combat, _) = crate::world::generated::installed_combat_rules(&mut source, 2).unwrap();
    let classes = combat.summon.classes.clone().unwrap();
    let mut rules = classes.rules(5, LiveGame { difficulty: 2, expansion: true, multiplayer: true }).unwrap();
    rules.runtime_profile = crate::RuntimeProfile::from_data_profile(d2_tables::DataProfile::D2rLoader);
    let (mut area, game) = encounter(rules, &active, 2);
    let (table, rows) = classes.spawn_tables().unwrap();
    area.set_monstats(table, rows);
    area.st.combat.rules = Some(combat);
    area.set_population_tables(Arc::new(PopulationTables::read(&mut source).unwrap()));
    (area, game, active)
}

#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_data_a_herald_rolls_its_modifiers_and_leads_followers() {
    let (mut area, game, active) = esr_encounter();
    let tier = active.herald_tiers[1].clone();
    let forced: Vec<u8> = tier.umod_boosts.iter().filter(|boost| boost.behavior == 1).map(|boost| boost.unique_mod).collect();
    assert!(!forced.is_empty() && !tier.minions.is_empty());
    area.st.zone_umod = Some(0);
    let leader = area.with_ctx(|ctx| ctx.spawn_herald(0, 0, (110, 110), moor_herald(2))).unwrap();
    let umods = area.st.combat.summon.umods[&leader].clone();
    assert!((tier.min_unique_mods..=tier.max_unique_mods).contains(&(umods.len() as u32)), "{umods:?}");
    assert!(forced.iter().all(|umod| umods.contains(umod)), "{umods:?}");
    let followers: Vec<UnitId> = (leader + 1..area.st.units.len() as UnitId).collect();
    let group = &tier.minions[0];
    assert!((group.min..=group.max).contains(&(followers.len() as i32)));
    let damage = |area: &Area, id: UnitId| ELEMENT_MASTERIES.map(|stat| area.st.units[id as usize].stat(stat));
    for &id in &followers {
        assert_ne!(area.monster_type_flags(id) & montype::MINION, 0);
        assert!(area.with_ctx(|ctx| ctx.ai_owner(id) == Some(leader) && !ctx.herald_leader(id)));
        let unit = &area.st.units[id as usize];
        assert_eq!((unit.stat(HERALD_TIER), unit.state(HERALD)), (2, false));
        assert!(damage(&area, id).iter().all(|&bonus| bonus >= tier.minion_damage_percent));
    }
    let unit = &area.st.units[leader as usize];
    assert_eq!((unit.stat(HERALD_TIER), unit.state(HERALD), unit.stat(stat::HPREGEN)), (2, true, 0));
    assert!(damage(&area, leader).iter().all(|&bonus| bonus >= tier.damage_percent));

    // It leaves with its room and comes back the same.
    let (bonus, max) = (damage(&area, leader), unit.stat(stat::MAXHP));
    let save = inactive::SaveRules { save_monsters: true, restore: 1 };
    let record = area.save_or_free_monster(leader, &save, &mut || 0).unwrap();
    let spec = SpawnSpec { x: record.pos.0, y: record.pos.1, ..spawn(record.guid) };
    area.add_spawns_with_restores(&game, &[spec], 1, std::slice::from_ref(&record));
    area.restore_monster(&record, &|_| true);
    let back = area.st.units.len() as UnitId - 1;
    assert_eq!((damage(&area, back), area.st.units[back as usize].stat(stat::MAXHP)), (bonus, max));
    assert_eq!(area.st.combat.summon.umods[&back], umods);
}

#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_data_terror_zones_change_the_modifier_chances() {
    use crate::terror_zone::UmodBoost;
    const AURA_ENCHANTED: u8 = 30;
    let tables = PopulationTables::read(&mut crate::item::esr_data_tests::source()).unwrap();
    let count = |boost, behavior| {
        let boosts = [UmodBoost { unique_mod: AURA_ENCHANTED, boost, behavior }];
        (0..1000).filter(|&seed| {
            let mut umods = [0; 9];
            tables.roll_unique_umods(&mut Seed::from_initial(seed), 5, 2, true, &mut umods, (3, 3), &boosts);
            assert_eq!(umods.iter().filter(|&&umod| umod != 0).count(), 3);
            umods.contains(&AURA_ENCHANTED)
        }).count()
    };
    let (own, more) = (count(0, 0), count(6, 0));
    assert!(own > 0 && more > own * 3 / 2, "{own} {more}");
    assert_eq!((count(1, 1), count(1, 2)), (1000, 0));
}

#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_data_a_first_tier_herald_has_its_pack_around_it() {
    let (mut area, _, active) = esr_encounter();
    let leader = area.with_ctx(|ctx| ctx.spawn_herald(0, 0, (110, 110), moor_herald(1))).unwrap();
    assert_eq!(area.st.combat.summon.umods[&leader].len(), 4);
    assert_eq!(area.st.combat.summon.minions[&leader].len(), active.herald_tiers[0].minions[0].max as usize);
    let guid = area.st.units[leader as usize].guid;
    for unit in &area.st.units[leader as usize + 1..] {
        assert_eq!(unit.ai.as_ref().unwrap().ai.owner_ex_guid, guid);
    }
}

#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_data_the_pack_of_a_herald_follows_its_groups() {
    let (mut area, _, _) = esr_encounter();
    let tables = area.st.population_tables.clone().unwrap();
    let leader = area.with_ctx(|ctx| ctx.spawn_herald(0, 0, (110, 110), moor_herald(1))).unwrap();
    let group = |class, always_include, min, max| HeraldMinions { monster_id: Some(class), always_include, chance: 1, min, max, ..Default::default() };
    let mut pack = |minion_behavior, number, minions: &[HeraldMinions]| {
        let tier = HeraldTier { minion_behavior, min_minions: number, max_minions: number, minions: minions.to_vec(), ..Default::default() };
        let followers = area.with_ctx(|ctx| ctx.spawn_herald_followers(leader, &tables, &tier, &[]));
        followers.into_iter().map(|id| area.st.units[id as usize].class_id).collect::<Vec<_>>()
    };
    // The one that always comes is first, up to its number, whatever the order in the list.
    assert_eq!(pack(0, 4, &[group(6, false, 1, 0), group(5, true, 1, 2)]), [5, 5, 6, 6]);
    // One group ignores the number of the tier, whole groups end at it.
    let pair = [group(5, false, 2, 0)];
    assert_eq!([0, 1, 2].map(|behavior| pack(behavior, 5, &pair).len()), [5, 2, 5]);
    // A group without anyone still takes a place, but a single follower does not ask for its number.
    let nobody = [group(5, false, 0, 0)];
    assert_eq!([0, 1, 2].map(|behavior| pack(behavior, 3, &nobody).len()), [3, 0, 0]);
    assert!(pack(0, 3, &[HeraldMinions { chance: 1, ..Default::default() }]).is_empty(), "no class named");
}

#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_data_a_herald_has_two_different_auras() {
    let (mut area, _, _) = esr_encounter();
    let leader = area.with_ctx(|ctx| ctx.spawn_herald(0, 0, (110, 110), moor_herald(2))).unwrap();
    area.with_ctx(|ctx| {
        for seed in 1..200 {
            let (first, _) = ctx.affix_aura(leader, 90, seed, -1).unwrap();
            let (second, level) = ctx.affix_herald_aura(leader, 90, seed, first).unwrap();
            assert!(first != second && level > 0);
        }
        // Another monster has one.
        let other = ctx.spawn_monster_at_room_pos(0, 0, (120, 110), 5, mode::NEUTRAL, 3, 0).unwrap();
        assert_eq!(ctx.affix_herald_aura(other, 90, 7, -1), None);
    });
}

#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_data_the_last_boss_of_a_set_drops_its_unique() {
    let data = std::sync::Arc::new(crate::item::ground::LootData::load(&mut crate::item::esr_data_tests::source()).unwrap());
    let (mut area, game) = fixture();
    area.st.rules.runtime_profile = crate::RuntimeProfile::from_data_profile(crate::DataProfile::D2rLoader);
    area.st.loot = Some(crate::item::ground::Loot::new(data, 1));
    area.add_spawns(&game, &[spawn(1)], 1);
    area.with_ctx(|ctx| {
        ctx.um(1).set(stat::LEVEL, 110);
        for class in [976, 977, 978] {
            ctx.um(1).class_id = class;
            ctx.boss_set_death(1);
        }
    });
    let loot = area.st.loot.as_ref().unwrap();
    let [drop] = loot.items.as_slice() else { panic!("{} items", loot.items.len()) };
    assert_eq!(drop.item.quality, crate::item::drop::quality::UNIQUE);
    assert_eq!(loot.data.tables.uniques[drop.item.file_index as usize].name, b"Eternal Hourglass");
}

#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_data_ordinary_monsters_of_a_terror_zone_share_a_modifier() {
    let (mut area, _, active) = esr_encounter();
    let shared = area.st.zone_umod.unwrap();
    assert!(active.always_umods.iter().any(|umod| umod.unique_mod == i32::from(shared)));
    area.set_terror_zone(Some(&active), 79);
    assert_eq!(area.st.zone_umod, Some(shared));
    area.with_ctx(|ctx| {
        for (x, flags, want) in [(110, 0, Some(vec![shared])), (116, ELITE, None), (122, 2, None)] {
            let unit = ctx.spawn_monster_at_room_pos(0, 0, (x, 110), 5, mode::NEUTRAL, 3, flags).unwrap();
            assert_eq!(ctx.st.combat.summon.umods.get(&unit).cloned(), want, "flags {flags:#x}");
        }
    });
}

#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_data_modifier_boosts_force_and_forbid() {
    use crate::terror_zone::UmodBoost;

    let tables = PopulationTables::read(&mut crate::item::esr_data_tests::source()).unwrap();
    let roll = |seed: u32, boosts: &[UmodBoost]| {
        let mut umods = [0; 9];
        tables.roll_unique_umods(&mut Seed::from_initial(seed), 5, 2, true, &mut umods, (3, 3), boosts);
        umods
    };
    let has = |umod: u8, boosts: &[UmodBoost]| (1..100).filter(|&seed| roll(seed, boosts).contains(&umod)).count();
    let boost = |boost, behavior| [UmodBoost { unique_mod: 5, boost, behavior }];
    let plain = has(5, &[]);
    assert!(plain > 0 && plain < 99);
    assert!(has(5, &boost(100, 0)) > plain);
    assert_eq!((has(5, &boost(0, 1)), has(5, &boost(0, 2))), (99, 0));
    assert_eq!(roll(9, &boost(0, 1))[0], 5);
}
