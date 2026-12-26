use super::*;
use crate::{
    egress::vitals::PlayerVitals,
    item::tc::native::HERALD_TIER,
    monster::live_tests::fixture_rules,
    seed::streams::GameStream,
    terror_zone::{Calendar, HeraldCurve, HeraldLevel, HeraldTier, Rules as ZoneRules},
};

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
    let mut rules = fixture_rules();
    rules.runtime_profile = crate::RuntimeProfile::d2r34_vanilla();
    rules.difficulty = 2;
    rules.class.spawn_col = Some(0);
    rules.states.flags.resize(HERALD as usize + 1, 0);
    rules.monlvl.resize(100, rules.monlvl[1]);
    let (mut area, game) = encounter(rules, &zone(), 2);
    let mut combat = combat::CombatRules::default();
    combat.summon.monstats_count = 100;
    area.st.combat.rules = Some(combat);
    (area, game)
}

fn spawn(guid: u32) -> SpawnSpec {
    SpawnSpec { guid, x: 110 + (guid % 8) as i32 * 4, y: 110, seed: (17, 666), room: 0, class: None, creation_level: None }
}

fn deliver(area: &mut Area) {
    area.st.frame = area.st.frame.wrapping_add(DELAY);
    area.deliver_herald();
}

#[test]
fn weighted_progress_counts_unvisited_levels_and_partial_room_population() {
    let (mut area, game) = fixture();
    area.add_spawns(&game, &[spawn(1), spawn(2)], 1);
    let active = zone();
    assert!(area.kill_scripted(1, 0));
    assert_eq!(area.st.group_completion(&active, "a"), 12.5);
    assert_eq!(area.st.group_completion(&active, "b"), 0.0);
    let mut quests = crate::quest::Quests::new(0, true, 2);
    quests.regions.insert(2, crate::quest::Region { spawn: 2, rooms_count: 1, level_rooms: 4, ..Default::default() });
    area.st.quests = Some(Box::new(quests));
    assert_eq!(area.st.group_completion(&active, "a"), 3.125);
    area.st.heralds.levels.entry(3).or_default().kills = 9;
    area.st.heralds.levels.entry(4).or_default().kills = 2;
    assert_eq!(area.st.group_completion(&active, "a"), 78.125);
    deliver(&mut area);
    assert_eq!(area.st.group_completion(&active, "a"), 0.0);
    assert_eq!(area.st.group_completion(&active, "b"), 100.0);
    assert_eq!(area.st.quests.as_ref().unwrap().regions[&2].spawn, 2);
}

#[test]
fn losing_the_roll_keeps_progress_for_the_next_kill() {
    let (mut area, game) = fixture();
    let mut active = zone();
    active.herald_tiers[0].curve = Some(HeraldCurve {
        asymptote: 100.0, slope: 0.2, midpoint: 12.5, vertical_shift: 0.0,
    });
    area.set_terror_zone(Some(&active), 79);
    area.add_spawns(&game, &[spawn(1), spawn(2)], 1);
    // Both rolls are 75%. The first kill puts the group at the midpoint,
    // the second brings it to 25% completion and passes the same roll.
    for guid in [1, 2] {
        area.st.combat.game_seed = GameStream::new(Seed::from_words(0, 0xc000_0000));
        assert!(area.kill_scripted(guid, 0));
        assert_eq!(area.st.heralds.levels[&2].kills, guid);
        assert_eq!(area.st.heralds.pending.is_some(), guid == 2);
    }
}

#[test]
fn simultaneous_kills_reserve_one_location_and_the_leader_cannot_retrigger() {
    let (mut area, game) = fixture();
    area.add_spawns(&game, &[spawn(1), spawn(2)], 1);
    area.st.combat.game_seed = GameStream::new(Seed::from_initial(42));
    assert!(area.kill_scripted(1, 0));
    let pending = area.st.heralds.pending.unwrap();
    let seed = area.st.combat.game_seed.words();
    assert!(area.kill_scripted(2, 0));
    assert_eq!(area.st.heralds.levels[&2].kills, 2);
    assert_eq!(area.st.combat.game_seed.words(), seed);
    assert_eq!(area.st.heralds.pending.unwrap().pos, pending.pos);
    assert_eq!(area.st.heralds.last_tier, 0);
    area.free_server_unit(1);
    deliver(&mut area);
    area.deliver_herald();
    assert_eq!(area.st.units.len(), 4);
    let leader = &area.st.units[3];
    assert_eq!(leader.pos, pending.pos);
    assert!(leader.state(HERALD) && leader.state(DESECRATED));
    assert_eq!(leader.stat(HERALD_TIER), 1);
    assert_eq!(leader.stat(stat::LEVEL), 84);
    assert_ne!(area.monster_type_flags(3) & montype::UNIQUE, 0);
    let guid = leader.guid;
    assert!(area.kill_scripted(guid, 0));
    assert_eq!(area.st.heralds.last_tier, 1);
    assert_eq!(area.st.heralds.levels[&2].kills, 0);
    assert!(area.st.heralds.pending.is_none());
}

#[test]
fn restored_leader_retains_its_name_and_stays_out_of_population_counts() {
    let (mut area, game) = fixture();
    area.add_spawns(&game, &[spawn(1)], 1);
    assert!(area.kill_scripted(1, 0));
    deliver(&mut area);
    let name = area.st.combat.monskill.name_seed[&2];
    let save = inactive::SaveRules { save_monsters: true, restore: 1 };
    let record = area.save_or_free_monster(2, &save, &mut || 0).unwrap();
    assert_ne!(record.type_flags & inactive::type_flag::MONSTER_FLAG2, 0);
    assert_eq!(record.type_flags & inactive::type_flag::BIT0, 0);
    let spec = SpawnSpec { x: record.pos.0, y: record.pos.1, ..spawn(record.guid) };
    area.add_spawns_with_restores(&game, &[spec], 1, std::slice::from_ref(&record));
    area.restore_monster(&record, &|_| true);
    assert_eq!(area.st.heralds.levels[&2].registered, 1);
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
fn global_tier_survives_rotation_and_caps_at_five_even_with_living_leaders() {
    let (mut area, game) = fixture();
    for index in 1..=6 {
        let mut active = zone();
        active.expires_at += i64::from(index);
        area.set_terror_zone(Some(&active), 79);
        area.st.ai.rooms.get_mut(&0).unwrap().level = if index % 2 == 1 { 2 } else { 4 };
        let guid = index * 10;
        area.add_spawns(&game, &[spawn(guid)], 1);
        assert!(area.kill_scripted(guid, 0));
        deliver(&mut area);
        let leader = area.st.units.last().unwrap();
        assert_eq!(leader.stat(HERALD_TIER), index.min(5) as i32);
        assert!(!leader.dead());
    }
}

#[test]
fn inactive_or_blocked_rooms_and_zone_expiry_never_consume_a_tier() {
    for case in 0..4 {
        let (mut area, game) = fixture();
        area.add_spawns(&game, &[spawn(1)], 1);
        assert!(area.kill_scripted(1, 0));
        assert!(area.st.heralds.pending.is_some());
        match case {
            0 => area.st.occupied_rooms.clear(),
            1 => area.st.ai.rooms.get_mut(&0).unwrap().populated = false,
            2 => area.st.map.rooms[0].cells.fill(u16::MAX),
            _ => area.set_terror_zone(None, 0),
        }
        deliver(&mut area);
        assert!(area.st.heralds.pending.is_none());
        assert_eq!(area.st.heralds.last_tier, 0);
        assert_eq!(area.st.units.len(), 2);
        assert_eq!(area.st.heralds.levels[&2].kills, u32::from(case != 3));
    }
}

#[test]
fn quest_actors_contribute_without_being_copied_and_disabled_games_do_not_roll() {
    for case in 0..6 {
        let (mut area, game) = fixture();
        match case {
            0 => area.st.rules.runtime_profile = crate::RuntimeProfile::legacy_114d(),
            1 => area.st.rules.difficulty = 1,
            2 => area.st.rules.expansion = false,
            3 => area.st.ai.rooms.get_mut(&0).unwrap().level = 7,
            4 => area.st.rules.class.cannot_herald = true,
            _ => {}
        }
        area.add_spawns(&game, &[spawn(1)], 1);
        if case == 5 {
            area.apply_monster_traits(&[MonsterTraits {
                guid: 1, monster_type: montype::UNIQUE | montype::SUPERUNIQUE, boss_no: Some(5), ..Default::default()
            }]);
        }
        area.st.combat.game_seed = GameStream::new(Seed::from_initial(123));
        assert!(area.kill_scripted(1, 0));
        assert!(area.st.heralds.pending.is_none());
        if case < 4 {
            assert_eq!(area.st.combat.game_seed.words(), (123, 666));
        } else {
            assert_eq!(area.st.heralds.levels[&2].kills, 1);
        }
    }
}

#[test]
fn excluded_class_uses_an_ordinary_level_roster_entry() {
    let (mut area, game) = fixture();
    let mut substitute = area.st.rules.clone();
    substitute.class.id = 6;
    area.st.classes.push(substitute);
    area.st.rules.class.cannot_herald = true;
    let field = components::RegionField { class_id: 6, rarity: 1, ..Default::default() };
    area.set_level_regions([(2, MonsterRegion { fields: vec![field] })]);
    area.add_spawns(&game, &[spawn(1)], 1);
    assert!(area.kill_scripted(1, 0));
    deliver(&mut area);
    assert_eq!(area.st.units[2].class_id, 6);
    assert!(area.st.units[2].state(HERALD));
    assert!(!area.st.combat.monskill.boss_no.contains_key(&2));
}

#[test]
fn installed_ordinary_kill_spawns_a_new_unique_on_frame_125() {
    use crate::{data_source::DataSource, live_handoff::{ClassTables, LiveGame}};

    let Some(paths) = std::env::var_os("D2_SERVER_TEST_DATA_D2R_INSTALL") else { return };
    for path in std::env::split_paths(&paths) {
        let mut source = DataSource::open_native_d2r(&path).unwrap();
        let calendar = Calendar::load(&mut source).unwrap().unwrap();
        let active = calendar.active(1_764_892_800, "rotw", 2, false).unwrap();
        let tables = ClassTables::read(&mut source).unwrap();
        let rules = tables.rules(5, LiveGame { difficulty: 2, expansion: true, multiplayer: true }).unwrap();
        let (mut area, mut game) = encounter(rules, &active, 66);
        let (table, rows) = tables.spawn_tables().unwrap();
        area.set_monstats(table, rows);
        area.add_spawns(&game, &[spawn(1)], 1);
        assert_eq!(area.monster_type_flags(1), 0);
        assert!(area.st.units[1].desecrated());
        // The next game roll is below the installed full-clear probability.
        area.st.combat.game_seed = GameStream::new(Seed::from_words(0, 1));
        assert!(area.kill_scripted(1, 0));
        assert!(area.st.heralds.pending.is_some());
        for _ in 1..125 {
            area.game_loop(&mut game).unwrap();
        }
        assert_eq!(area.st.units.len(), 2);
        assert_eq!(area.st.heralds.last_tier, 0);
        area.game_loop(&mut game).unwrap();
        assert_eq!(area.st.units.len(), 3);
        let leader = &area.st.units[2];
        assert_ne!(leader.guid, 1);
        assert_eq!((leader.class_id, leader.room), (5, Some(0)));
        assert_eq!(leader.stat(HERALD_TIER), 1);
        assert_eq!(leader.stat(stat::LEVEL), 84);
        assert_eq!(leader.stat(combat::cstat::DAMAGEPERCENT), active.herald_tiers[0].damage_percent);
        assert!(leader.state(HERALD) && leader.state(DESECRATED));
        assert_ne!(area.monster_type_flags(2) & montype::UNIQUE, 0);
        let output = MonsterOutput { st: &mut area.st };
        assert_ne!(output.umod_block(2).unwrap().monster_type & montype::UNIQUE, 0);
    }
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
    let pending = Pending { start: 0, room: 0, level: 2, pos: (110, 110), class: 5, killer: 0 };
    let leader = area.with_ctx(|ctx| ctx.spawn_herald(pending, 2)).unwrap();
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
    let pending = Pending { start: 0, room: 0, level: 2, pos: (110, 110), class: 5, killer: 0 };
    let leader = area.with_ctx(|ctx| ctx.spawn_herald(pending, 1)).unwrap();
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
    let pending = Pending { start: 0, room: 0, level: 2, pos: (110, 110), class: 5, killer: 0 };
    let leader = area.with_ctx(|ctx| ctx.spawn_herald(pending, 1)).unwrap();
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
    let pending = Pending { start: 0, room: 0, level: 2, pos: (110, 110), class: 5, killer: 0 };
    let leader = area.with_ctx(|ctx| ctx.spawn_herald(pending, 2)).unwrap();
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
