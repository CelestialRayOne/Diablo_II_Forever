//! ESR's demons and summons on its real tables (see `item/esr_data_tests.rs` for how to run them).

use super::*;
use skill_bind::BIND;

const VALKYRIE: i32 = 440;
const SKELETON: i32 = 493;
const DIRE_WOLF: i32 = 600;
const ABYSS_KNIGHT: i32 = 688;

fn esr_area() -> Area {
    let mut source = crate::item::esr_data_tests::source();
    let (combat, _) = crate::world::generated::installed_combat_rules(&mut source, 0).unwrap();
    let mut area = fixture(&combat);
    let (table, rows) = combat.summon.classes.as_ref().unwrap().spawn_tables().unwrap();
    area.set_monstats(table, rows);
    area.st.rules.runtime_profile = crate::RuntimeProfile::from_data_profile(d2_tables::DataProfile::D2rLoader);
    for unit in &mut area.st.units {
        unit.esr = true;
    }
    area
}

/// Bind a Fallen through the skill's own channel.
fn bind(ctx: &mut Ctx<'_>, x: i32) -> UnitId {
    let skill = ctx.fixed(BIND);
    ctx.st.combat.set_player_skill(OWNER, skill, 15);
    ctx.um(OWNER).set(cstat::MANA, 30_000 << 8);
    let target = ctx.spawn_monster_at_room_pos(OWNER, 0, (x, 100), 20, mode::NEUTRAL, 0, 0).unwrap();
    let max = ctx.u(target).stat(stat::MAXHP);
    ctx.um(target).set(stat::HITPOINTS, max / 4);
    for _ in 0..20 {
        if let Some(index) = ctx.u(OWNER).states.by_state(216) {
            ctx.remove_stat_list(OWNER, index);
        }
        ctx.um(OWNER).target = Some(target);
        for _ in 0..12 {
            assert!(ctx.srv_start_skill(OWNER, skill));
        }
        assert!(ctx.dispatch_srvdofunc(OWNER, skill, 15, 158));
        if ctx.ai_owner(target) == Some(OWNER) {
            return target;
        }
    }
    panic!("never bound");
}

fn pets(ctx: &Ctx<'_>) -> Vec<(i32, i32, i32)> {
    let mut pets: Vec<_> = ctx.st.combat.summon.pets[&OWNER].iter().flat_map(|list| &list.pets)
        .map(|&guid| ctx.u(ctx.find_monster(guid).unwrap()))
        .map(|u| (u.class_id, u.stat(stat::LEVEL), u.stat(stat::MAXHP))).collect();
    pets.sort_unstable();
    pets
}

#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn a_demon_binds_scales_and_comes_back() {
    let mut area = esr_area();
    let (before, aura) = area.with_ctx(|ctx| {
        let demon = bind(ctx, 104);
        assert!(ctx.scaled_demon(demon));
        assert!(ctx.u(demon).stat(stat::LEVEL) <= ctx.u(OWNER).stat(stat::LEVEL), "its level is not above its owner's");
        // 3,000 life, and Bind Demon's 25% a level.
        assert!(ctx.u(demon).stat(stat::MAXHP) >= (3000 * (100 + 15 * 25) / 100) << 8);
        (pets(ctx), ctx.st.combat.right_skill.get(&demon).copied())
    });
    assert!(aura.is_some_and(|skill| (526..=557).contains(&skill)), "level 15 gives an aura: {aura:?}");
    let saved = area.kept_pets(0).unwrap();
    assert!(!saved.is_empty());
    let mut next = esr_area();
    next.st.combat.set_player_skill(OWNER, 692, 15);
    next.restore_pets(0, &saved);
    next.with_ctx(|ctx| {
        assert_eq!(pets(ctx), before);
        let demon = ctx.st.units.last().unwrap().id;
        assert_eq!(ctx.st.combat.right_skill.get(&demon).copied(), aura, "the same aura");
        assert_eq!(ctx.ai_owner(demon), Some(OWNER));
    });
}

#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn summons_come_back() {
    let skills = [VALKYRIE, SKELETON, DIRE_WOLF, ABYSS_KNIGHT];
    let learn = |area: &mut Area| skills.iter().for_each(|&skill| area.st.combat.set_player_skill(OWNER, skill, 10));
    let mut area = esr_area();
    learn(&mut area);
    let saved = area.with_ctx(|ctx| {
        for skill in skills {
            ctx.restore_summon(OWNER, skill);
        }
        pets(ctx)
    });
    assert_eq!(saved.len(), skills.len(), "{saved:?}");
    let block = area.kept_pets(0).unwrap();
    let mut next = esr_area();
    learn(&mut next);
    next.restore_pets(0, &block);
    let classes = |pets: &[(i32, i32, i32)]| pets.iter().map(|pet| pet.0).collect::<Vec<_>>();
    assert_eq!(next.with_ctx(|ctx| classes(&pets(ctx))), classes(&saved));
}

/// Skills.txt has 14 passive stats per skill. ESR uses 13 of them.
#[test]
#[ignore = "requires ESR's package"]
fn a_skill_gives_all_its_passive_stats() {
    const SPELL_MASTERY: i32 = 786;
    let mut area = esr_area();
    for skill in [VALKYRIE, SPELL_MASTERY] {
        area.st.combat.set_player_skill(OWNER, skill, 20);
    }
    area.with_ctx(|ctx| {
        let slots = |ctx: &Ctx<'_>, skill| {
            let row = ctx.skill_row(skill);
            summon::passive_slots(ctx.st, skill, &row).into_iter().filter(|slot| slot.0 >= 0).collect::<Vec<_>>()
        };
        skill_cast::update_passive_skill_stats(ctx.st, OWNER, SPELL_MASTERY, &mut Vec::new());
        let row = ctx.skill_row(SPELL_MASTERY);
        let list = ctx.u(OWNER).states.by_state(row.passivestate as u32).unwrap();
        let passive = slots(ctx, SPELL_MASTERY);
        assert!(passive.len() > 5);
        for (id, calc) in passive {
            let value = ctx.skill_calc_value(OWNER, calc, SPELL_MASTERY, 20);
            let layer = row.passiveitype.max(0) as u32;
            let key = StatKey::new(id as u32, layer);
            let held = ctx.u(OWNER).states.lists[list].stats.iter().find(|(k, _)| *k == key).map_or(0, |(_, v)| *v);
            assert_eq!(held, value, "stat {id}");
        }

        let pet = ctx.spawn_monster_at_room_pos(OWNER, 0, (100, 100), 20, mode::NEUTRAL, 0, 0).unwrap();
        let passive = slots(ctx, VALKYRIE);
        assert!(passive.len() > 10);
        let ids: std::collections::BTreeSet<_> = passive.iter().map(|slot| slot.0).collect();
        let before: std::collections::BTreeMap<_, _> = ids.iter().map(|&id| (id, ctx.u(pet).stat(id as u32))).collect();
        let row = ctx.skill_row(VALKYRIE);
        ctx.apply_summon_passives(OWNER, pet, VALKYRIE, 20, &row);
        let mut gives = 0;
        for &id in &ids {
            let wants: i32 = passive.iter().filter(|slot| slot.0 == id).map(|slot| ctx.skill_calc_value(OWNER, slot.1, VALKYRIE, 20)).sum();
            assert_eq!(ctx.u(pet).stat(id as u32) - before[&id], wants, "stat {id}");
            gives += i32::from(wants != 0);
        }
        assert!(gives > 1, "{gives}");
    });
}

/// Every function number in ESR's skills.txt must have a handler, whichever skill and unit use it.
/// `ESR_SKILL_AUDIT=1` also prints the skills that did nothing.
#[test]
#[ignore = "requires ESR's package"]
fn every_skill_function_has_a_handler() {
    let area = esr_area();
    let combat = area.st.combat.rules.clone().unwrap();
    let print = std::env::var_os("ESR_SKILL_AUDIT").is_some();
    let mut missing = std::collections::BTreeMap::<(&'static str, bool, i32, i32), Vec<i32>>::new();
    let mut idle = std::collections::BTreeMap::<(bool, i32, i32), Vec<i32>>::new();
    let mut panics = Vec::new();
    for skill in 1..combat.skills.len() as i32 {
        let row = combat.skills[skill as usize];
        if row.srvdofunc <= 0 && row.srvstfunc <= 0 {
            continue;
        }
        for (by_monster, level) in [(false, 10), (true, 10), (false, 99), (true, 99)] {
            if by_monster && row.charclass < 7 && row.charclass >= 0 {
                continue;
            }
            let run = std::panic::catch_unwind(|| {
                let mut area = fixture(&combat);
                area.st.rules.runtime_profile = crate::RuntimeProfile::from_data_profile(d2_tables::DataProfile::D2rLoader);
                for room in area.st.ai.rooms.values_mut() {
                    room.town = false;
                }
                for room in &mut area.st.map.rooms {
                    room.town = false;
                }
                area.with_ctx(|ctx| {
                    let caster = if by_monster {
                        ctx.spawn_monster_at_room_pos(OWNER, 0, (104, 100), 20, mode::NEUTRAL, 0, 0).unwrap()
                    } else {
                        OWNER
                    };
                    let target = ctx.spawn_monster_at_room_pos(OWNER, 0, (102, 100), 20, mode::NEUTRAL, 0, 0).unwrap();
                    ctx.st.combat.set_player_skill(OWNER, skill, level);
                    ctx.um(OWNER).set(cstat::MANA, 30_000 << 8);
                    ctx.um(caster).target = Some(if by_monster { OWNER } else { target });
                    ctx.st.combat.current_skill.insert(caster, skill);
                    let from = ctx.st.events.len();
                    let started = ctx.srv_start_skill(caster, skill);
                    let done = row.srvdofunc <= 0 || ctx.dispatch_srvdofunc(caster, skill, level, row.srvdofunc);
                    let notes = ctx.st.events[from..].iter()
                        .filter_map(|e| if let Event::Unported { what, .. } = *e { Some(what) } else { None }).collect::<Vec<_>>();
                    (started && done, notes)
                })
            });
            match run {
                Ok((ok, notes)) => {
                    // The room of this test has no items and no other monster classes; Throw is part of the attack code.
                    for note in notes.into_iter().filter(|n| !n.starts_with("MonsterCreateAndEquipItem") && !n.starts_with("SpawnMonsterAtUnit") && skill != 2) {
                        missing.entry((note, by_monster, row.srvstfunc, row.srvdofunc)).or_default().push(skill);
                    }
                    if !ok {
                        idle.entry((by_monster, row.srvstfunc, row.srvdofunc)).or_default().push(skill);
                    }
                }
                Err(_) => panics.push((skill, by_monster, level, row.srvstfunc, row.srvdofunc)),
            }
        }
    }
    if print {
        for (key, skills) in &idle {
            println!("IDLE monster/start/do {key:?}: {} {:?}", skills.len(), &skills[..skills.len().min(8)]);
        }
    }
    for (key, skills) in &missing {
        println!("MISSING {key:?}: {} {:?}", skills.len(), &skills[..skills.len().min(12)]);
    }
    println!("PANICS {panics:?}");
    assert!(missing.is_empty() && panics.is_empty());
}

/// Monsters cleave too, and D2R's function works for any skill that names it.
#[test]
#[ignore = "requires ESR's package"]
fn a_monster_cleaves_with_any_skill() {
    const CLEAVE_MON: i32 = 1638;
    let mut area = esr_area();
    for room in area.st.ai.rooms.values_mut() {
        room.town = false;
    }
    for room in &mut area.st.map.rooms {
        room.town = false;
    }
    area.with_ctx(|ctx| {
        let goat = ctx.spawn_monster_at_room_pos(OWNER, 0, (102, 100), 20, mode::NEUTRAL, 0, 0).unwrap();
        let row = ctx.skill_row(CLEAVE_MON);
        assert_eq!((row.srvstfunc, row.srvdofunc, row.native), (0, 164, true));
        ctx.um(goat).target = Some(OWNER);
        ctx.um(goat).set(stat::TOHIT, 100_000);
        ctx.um(goat).set(stat::MINDAMAGE, 50);
        ctx.um(goat).set(stat::MAXDAMAGE, 50);
        ctx.um(OWNER).set(stat::MAXHP, 30_000 << 8);
        ctx.um(OWNER).set(stat::HITPOINTS, 30_000 << 8);
        ctx.st.combat.current_skill.insert(goat, CLEAVE_MON);
        assert!(ctx.srv_start_skill(goat, CLEAVE_MON), "start");
        assert_ne!(ctx.target_or_cursor(goat), (0, 0));
        assert!(!ctx.mode_zero_death(goat), "alive");
        assert!(!ctx.unit_in_town(goat), "outside");
        let mut hits = 0;
        for _ in 0..20 {
            let life = ctx.u(OWNER).stat(stat::HITPOINTS);
            assert!(ctx.dispatch_srvdofunc(goat, CLEAVE_MON, 10, 164), "action");
            hits += i32::from(ctx.u(OWNER).stat(stat::HITPOINTS) < life);
        }
        assert!(hits > 5, "{hits}");
    });
}

/// The same for missiles.txt: flight, hit and damage functions.
#[test]
#[ignore = "requires ESR's package"]
fn every_missile_function_has_a_handler() {
    crate::rules::use_esr_settings();
    let area = esr_area();
    let combat = area.st.combat.rules.clone().unwrap();
    let mut missing = std::collections::BTreeMap::<(&'static str, i32), Vec<usize>>::new();
    let mut panics = Vec::new();
    for id in 0..combat.missiles.len() {
        let row = combat.missiles[id];
        if row.srv_do_func <= 0 && row.srv_hit_func <= 0 {
            continue;
        }
        let run = std::panic::catch_unwind(|| {
            let mut area = fixture(&combat);
            area.st.rules.runtime_profile = crate::RuntimeProfile::from_data_profile(d2_tables::DataProfile::D2rLoader);
            for room in area.st.ai.rooms.values_mut() {
                room.town = false;
            }
            for room in &mut area.st.map.rooms {
                room.town = false;
            }
            area.with_ctx(|ctx| {
                let target = ctx.spawn_monster_at_room_pos(OWNER, 0, (104, 100), 20, mode::NEUTRAL, 0, 0).unwrap();
                ctx.um(OWNER).target = Some(target);
                let skill = row.damage_skill(1).filter(|&skill| skill > 0).unwrap_or(1);
                let args = MissileArgs {
                    id, skill, level: 5, origin: Some((100, 100)), aim: (104, 100), activate: None, flag2: false, quantity: -1,
                    velocity: None, frames: None, sub_loop: None,
                };
                let from = ctx.st.events.len();
                let Some(guid) = ctx.creating_missile(OWNER, &args) else { return (true, Vec::new()) };
                let hit = row.srv_hit_func <= 0
                    || ctx.missile_hit_function(guid, Some(target)).is_some()
                    || ctx.missile_hit_function(guid, None).is_some();
                for _ in 0..30 {
                    let live = ctx.st.combat.flights.keys().copied().collect::<Vec<_>>();
                    for guid in live.into_iter().take(40) {
                        ctx.missile_step(guid);
                    }
                    ctx.st.frame += 1;
                }
                let notes = ctx.st.events[from..].iter()
                    .filter_map(|e| if let Event::Unported { what, .. } = *e { Some(what) } else { None }).collect::<Vec<_>>();
                (hit, notes)
            })
        });
        match run {
            Ok((hit, notes)) => {
                // The channel's two missiles belong to Bind Demon, which steps them itself.
                if matches!(row.srv_do_func, 4 | 43) {
                    continue;
                }
                if !hit {
                    missing.entry(("hit function", row.srv_hit_func)).or_default().push(id);
                }
                for note in notes {
                    missing.entry((note, row.srv_do_func)).or_default().push(id);
                }
            }
            Err(_) => panics.push((id, row.srv_do_func, row.srv_hit_func)),
        }
    }
    for (key, ids) in &missing {
        println!("MISSING {key:?}: {} {:?}", ids.len(), &ids[..ids.len().min(12)]);
    }
    println!("PANICS {panics:?}");
    assert!(missing.is_empty() && panics.is_empty());
}

/// Culling Strike is cast like a curse and kills what is under its threshold, at once or by the next hit.
#[test]
#[ignore = "requires ESR's package"]
fn culling_strike_kills_weak_monsters() {
    const CULLING: i32 = 175;
    let mut area = esr_area();
    area.with_ctx(|ctx| {
        let row = ctx.skill_row(CULLING);
        assert_eq!(row.aura_events().map(|e| e.1), [34, 34, 34, 0]);
        let percent = ctx.skill_calc_value(OWNER, row.calc[0], CULLING, 20);
        assert!((1..100).contains(&percent), "{percent}");
        for (life, dies) in [(percent, true), (percent + 2, false)] {
            let monster = ctx.spawn_monster_at_room_pos(OWNER, 0, (104, 100), 20, mode::NEUTRAL, 0, 0).unwrap();
            ctx.um(monster).set(stat::MAXHP, 1_000 << 8);
            ctx.um(monster).set(stat::HITPOINTS, (life * 10) << 8);
            use crate::monster::live::combat::skill_sor::{Other, UnitEvent};
            let event = UnitEvent { kind: 1, skill: i64::from(CULLING), level: 20, func: 34, queue: 1, owner: 0 };
            let mut hit = Damage { dmg_total: 1 << 8, ..Damage::default() };
            assert_eq!(ctx.cull_event(monster, Other::Unit(OWNER), Some(&mut hit), event), 1);
            assert_eq!(hit.dmg_total >= (life * 10) << 8, dies, "{life}");
            ctx.cull_event(monster, Other::Unit(OWNER), None, event);
            assert_eq!(ctx.u(monster).stat(stat::HITPOINTS) <= 0, dies, "{life}");
        }
    });
}

/// Every monster of ESR lives near a player for ten seconds: beside it, at a distance and in each difficulty.
/// No number of its rows may end the game.
#[test]
#[ignore = "requires ESR's package"]
fn every_monster_can_fight() {
    crate::rules::use_esr_settings();
    let area = esr_area();
    let combat = area.st.combat.rules.clone().unwrap();
    let mut missing = std::collections::BTreeMap::<&'static str, Vec<i32>>::new();
    let (mut panics, mut absent, mut passive) = (Vec::new(), 0, Vec::new());
    let only = std::env::var("ESR_MONSTER").ok().map(|s| s.split(',').map(|c| c.parse().unwrap()).collect::<Vec<i32>>());
    let classes = only.clone().unwrap_or_else(|| (0..2000).collect());
    let places = [(2u8, 4), (0, 12), (1, 18), (2, 12)];
    for (class, (difficulty, distance)) in classes.into_iter().flat_map(|class| places.map(|place| (class, place))) {
        let live = LiveGame { difficulty, expansion: true, multiplayer: true };
        let Ok(rules) = combat.summon.classes.as_ref().unwrap().rules(class, live) else {
            absent += 1;
            continue;
        };
        let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut client = placed_archer();
            client.class = 7;
            client.level = 90;
            client.room = Some(0);
            let mut game = Game { clients: vec![client], ..Default::default() };
            let mut area = Area::new(rules, &game, &[archer_spec()], &[]);
            let (table, rows) = combat.summon.classes.as_ref().unwrap().spawn_tables().unwrap();
            area.set_monstats(table, rows);
            area.st.combat.rules = Some(combat.clone());
            area.st.rules.runtime_profile = crate::RuntimeProfile::from_data_profile(d2_tables::DataProfile::D2rLoader);
            for unit in &mut area.st.units {
                unit.esr = true;
            }
            for room in area.st.ai.rooms.values_mut() {
                room.town = false;
            }
            for room in &mut area.st.map.rooms {
                room.town = false;
            }
            let (now, first) = (area.st.frame, area.st.units.len());
            area.with_ctx(|ctx| {
                if let Some(id) = ctx.spawn_monster_at_room_pos(OWNER, 0, (100 + distance, 100), class, mode::NEUTRAL, 0, 0) {
                    ctx.set_event_kind(id, crate::monster::live::EVENT_AI_THINK, now + 1, 0, 0);
                }
            });
            if area.st.units.len() == first {
                return (-1, distance > 4, Default::default());
            }
            let ai = area.st.units[first].ai.as_ref().map_or(-1, |ai| i32::from(ai.stats.ai));
            let mut acted = false;
            for _ in 0..250 {
                area.st.units[0].set(stat::MAXHP, 30_000 << 8);
                area.st.units[0].set(stat::HITPOINTS, 30_000 << 8);
                let _ = area.game_loop(&mut game);
                if only.is_some() && let Some(ai) = area.st.units[first].ai.as_ref() {
                    println!("{class}: mode {} {:?} pos {:?} skills {:?} modes {:?} aip {:?}", area.st.units[first].mode, ai.ai.function, area.st.units[first].pos, ai.stats.skills, ai.stats.sk_mode, ai.stats.aip);
                }
                acted |= area.st.units.get(first).is_some_and(|u| u.mode != mode::NEUTRAL);
            }
            if only.is_some() {
                println!("{class}: {:?}", area.st.events.iter().take(40).collect::<Vec<_>>());
            }
            let notes = area.st.events.iter().filter_map(|e| if let Event::Unported { what, .. } = *e { Some(what) } else { None })
                .collect::<std::collections::BTreeSet<_>>();
            (ai, acted, notes)
        }));
        match run {
            Ok((ai, acted, notes)) => {
                for note in notes {
                    missing.entry(note).or_default().push(class);
                }
                if !acted {
                    passive.push((ai, class));
                }
            }
            Err(_) => panics.push((class, difficulty, distance)),
        }
    }
    for (note, classes) in &missing {
        println!("MISSING {note}: {} {:?}", classes.len(), &classes[..classes.len().min(12)]);
    }
    let mut idle = std::collections::BTreeMap::<_, Vec<i32>>::new();
    for (ai, class) in passive {
        idle.entry(ai).or_default().push(class);
    }
    for (ai, classes) in idle {
        println!("IDLE ai {ai}: {} {:?}", classes.len(), &classes[..classes.len().min(8)]);
    }
    println!("PANICS {panics:?}, {absent} numbers without a monster");
    assert!(panics.is_empty());
}

/// Who hits whom decides how much of the damage counts, from `DifficultyLevels.txt`.
#[test]
#[ignore = "requires ESR's package"]
fn damage_shares_come_from_the_difficulty_table() {
    let area = esr_area();
    let shares = area.st.combat.rules.as_ref().unwrap().damage_shares.unwrap();
    let hell = area.st.rules.difficulty == 2;
    assert_eq!((shares.player_player, shares.merc_player, shares.pet_player), (17, 17, 17));
    assert_eq!((shares.prime_merc, shares.prime_pet, shares.merc_stun), (100, 100, 13));
    assert_eq!((shares.player_prime, shares.merc_merc, shares.merc_boss), if hell { (25, 25, 25) } else { (100, 100, 50) });
    assert_eq!(shares.pet_prime, shares.player_prime);
}

/// A player reacts to one hit at a time, and not again until ten frames after the last reaction.
#[test]
#[ignore = "requires ESR's package"]
fn hits_cannot_chain_a_player_into_recovery() {
    use crate::monster::live::combat::pmode;
    let mut area = esr_area();
    area.st.frame = 1_000;
    area.with_ctx(|ctx| {
        let monster = ctx.spawn_monster_at_room_pos(OWNER, 0, (104, 100), 20, mode::NEUTRAL, 0, 0).unwrap();
        ctx.um(OWNER).set(stat::MAXHP, 1_000 << 8);
        ctx.um(OWNER).set(stat::HITPOINTS, 500 << 8);
        let hit = Damage { result_flags: 5, dmg_total: 400 << 8, phys: 400 << 8, ..Damage::default() };
        ctx.player_get_hit(monster, OWNER, &hit);
        assert_eq!(ctx.u(OWNER).mode, pmode::GETHIT);
        ctx.st.frame += 5;
        crate::monster::live::combat::note_reactions(ctx.st);
        assert_eq!(ctx.u(OWNER).stat(cstat::LASTHITREACTFRAME), 1_005);
        ctx.um(OWNER).mode = pmode::NEUTRAL;
        for (frame, reacts) in [(1_006, false), (1_014, false), (1_015, true)] {
            ctx.st.frame = frame;
            crate::monster::live::combat::note_reactions(ctx.st);
            ctx.player_get_hit(monster, OWNER, &hit);
            assert_eq!(ctx.u(OWNER).mode == pmode::GETHIT, reacts, "{frame}");
        }
    });
}

/// `Dmg-Min` and `Dmg-Max` add to every physical hit of a hireling, whatever weapon it holds.
#[test]
#[ignore = "requires ESR's package"]
fn hirelings_add_their_own_damage_to_the_weapon() {
    use super::damage::{calculate_physical_damage, stat as dstat};
    use super::umod::ustat;
    let mut area = esr_area();
    area.with_ctx(|ctx| {
        assert_eq!(ctx.hireling_stat_id(dstat::SECONDARY_MINDAMAGE), ustat::HIRELING_MINDAMAGE);
        assert_eq!(ctx.hireling_stat_id(dstat::STRENGTH), dstat::STRENGTH);
        for (class, adds) in [(338, true), (20, false)] {
            let unit = ctx.spawn_monster_at_room_pos(OWNER, 0, (104, 100), class, mode::NEUTRAL, 0, 0).unwrap();
            for (id, value) in [(dstat::MINDAMAGE, 10), (dstat::MAXDAMAGE, 11), (dstat::STRENGTH, 0), (dstat::DAMAGEPERCENT, 0)] {
                ctx.um(unit).set(id, value);
            }
            let before = calculate_physical_damage(ctx, unit, true, None, 0, 0, 0, 0, 0x80) >> 8;
            ctx.um(unit).set(ustat::HIRELING_MINDAMAGE, 50);
            ctx.um(unit).set(ustat::HIRELING_MAXDAMAGE, 50);
            let after = calculate_physical_damage(ctx, unit, true, None, 0, 0, 0, 0, 0x80) >> 8;
            assert_eq!(after >= before * 5, adds, "class {class}: {before} then {after}");
        }
    });
}

/// The first pulse of a pull missile drags its victims to its own cell; the later ones only hurt.
#[test]
#[ignore = "requires ESR's package"]
fn pull_missiles_drag_their_victims_to_the_centre() {
    use crate::monster::live::combat::pmode;
    const FIRE_PULL: usize = 4159;
    let mut area = esr_area();
    area.st.frame = 1_000;
    for room in &mut area.st.map.rooms {
        room.town = false;
    }
    area.with_ctx(|ctx| {
        let monster = ctx.spawn_monster_at_room_pos(OWNER, 0, (104, 100), 20, mode::NEUTRAL, 0, 0).unwrap();
        ctx.um(monster).set(stat::MAXHP, 9_000 << 8);
        ctx.um(monster).set(stat::HITPOINTS, 9_000 << 8);
        let args = skill_sor::missile_args(FIRE_PULL as i32, 0, 1, Some((108, 103)), (108, 103));
        let guid = ctx.creating_missile(OWNER, &args).unwrap();
        let row = *ctx.combat_rules().unwrap().missiles.get(FIRE_PULL).unwrap();
        assert_eq!((row.srv_do_func, row.result_flags), (39, 69));
        let mut flight = ctx.st.combat.flights[&guid].clone();
        assert_eq!(flight.radius, 10);
        ctx.area_missile_pulse(guid, &mut flight, &row, (108, 103));
        assert_eq!(ctx.u(monster).mode, mode::KNOCKBACK);
        let path = ctx.u(monster).path.dynamic.as_ref().unwrap();
        assert_eq!((path.path_type, path.points, path.target), (8, 1, [108, 103]));

        ctx.um(monster).mode = mode::NEUTRAL;
        ctx.area_missile_pulse(guid, &mut flight, &row, (108, 103));
        assert_ne!(ctx.u(monster).mode, mode::KNOCKBACK);

        // A monster's pull does the same to a player.
        let hit = Damage { result_flags: 0x41, dmg_total: 1 << 8, phys: 1 << 8, ..Damage::default() };
        let [x, y] = [ctx.u(monster).pos.0 as u16, ctx.u(monster).pos.1 as u16];
        ctx.player_get_hit(monster, OWNER, &hit);
        assert_eq!(ctx.u(OWNER).mode, pmode::KNOCKBACK);
        assert_eq!(ctx.u(OWNER).path.dynamic.as_ref().unwrap().target_unit, None);
        assert!(ctx.u(OWNER).path.dynamic.as_ref().unwrap().target[0] <= x && y > 0);
    });
}

/// Missiles of one use of a skill share the hit delay on a victim; another use has its own.
#[test]
#[ignore = "requires ESR's package"]
fn each_use_of_a_skill_has_its_own_hit_delay() {
    let mut area = esr_area();
    area.st.frame = 1_000;
    area.with_ctx(|ctx| {
        let id = (0..ctx.combat_rules().unwrap().missiles.len())
            .find(|&id| ctx.missile_row(id).is_some_and(|row| row.next_hit && row.next_delay > 2 && row.srv_hit_func <= 0 && !row.to_hit))
            .unwrap();
        let row = ctx.missile_row(id).unwrap();
        let victim = ctx.spawn_monster_at_room_pos(OWNER, 0, (104, 100), 20, mode::NEUTRAL, 0, 0).unwrap();
        let launch = |ctx: &mut Ctx<'_>| {
            let args = skill_sor::missile_args(id as i32, 0, 1, Some((100, 100)), (104, 100));
            let guid = ctx.creating_missile(OWNER, &args).unwrap();
            ctx.st.combat.flights[&guid].clone()
        };
        ctx.st.combat.begin_cast(OWNER);
        let (first, twin) = (launch(ctx), launch(ctx));
        ctx.st.combat.begin_cast(OWNER);
        let second = launch(ctx);
        assert_eq!(first.cast, twin.cast);
        assert_ne!(first.cast, second.cast);

        ctx.mark_missile_hit(&first, &row, Some(victim));
        let blocked = |ctx: &Ctx<'_>, flight: &Flight| ctx.next_hit_blocked(flight, ctx.u(victim));
        assert!(blocked(ctx, &twin));
        assert!(!blocked(ctx, &second));
        assert!(!ctx.u(victim).state(STATE_JUSTHIT));
        ctx.st.frame += row.next_delay as u32;
        assert!(blocked(ctx, &twin));
        ctx.st.frame += 1;
        assert!(!blocked(ctx, &twin));
    });
}

const VANILLA: d2_tables::DataProfile = d2_tables::DataProfile::D2r34Vanilla;
const ESR: d2_tables::DataProfile = d2_tables::DataProfile::D2rLoader;

/// ESR's tables under the rules of `profile`.
fn area_of(profile: d2_tables::DataProfile) -> Area {
    let mut area = esr_area();
    area.st.rules.runtime_profile = crate::RuntimeProfile::from_data_profile(profile);
    area
}

/// The Ancients wear normal items and no ring in ESR.
#[test]
#[ignore = "requires ESR's package"]
fn the_ancients_wear_normal_items() {
    for (profile, worn) in [(VANILLA, vec![4; 4]), (ESR, vec![2; 3])] {
        let mut area = area_of(profile);
        area.with_ctx(|ctx| {
            // The last one is the one with a ring.
            let ancient = ctx.spawn_monster_at_room_pos(OWNER, 0, (104, 100), 542, mode::NEUTRAL, 0, 0).unwrap();
            ctx.st.combat.summon.items.remove(&ancient);
            ctx.equip_from_class_table(ancient);
            let items: Vec<_> = ctx.st.combat.summon.items.get(&ancient).into_iter().flatten().map(|item| item.quality).collect();
            assert_eq!(items, worn, "{profile}");
        });
    }
}

/// A sentry stands ready on the next frame instead of playing its set-up animation.
#[test]
#[ignore = "requires ESR's package"]
fn a_sentry_acts_on_the_next_frame() {
    const LIGHTNING_SENTRY: i32 = 650;
    for (profile, ready) in [(VANILLA, false), (ESR, true)] {
        let mut area = area_of(profile);
        let trap = area.with_ctx(|ctx| {
            ctx.st.combat.set_player_skill(OWNER, LIGHTNING_SENTRY, 5);
            ctx.st.combat.sorc.cursor.insert(OWNER, (104, 100));
            assert!(ctx.dispatch_srvdofunc(OWNER, LIGHTNING_SENTRY, 5, 45));
            ctx.st.units.last().unwrap().id
        });
        let next = area.with_ctx(|ctx| ctx.now() as i32 + 1);
        let think = area.timers.pending_frame(crate::unit_timers::TimerFamily::Monster, &trap, summon::EVENT_AI_THINK);
        let mode = area.st.units[trap as usize].mode;
        assert_eq!((mode == mode::NEUTRAL, think == next), (ready, ready), "{profile}: mode {mode}, think {think}, next {next}");
    }
}

/// A Shadow Master in a crowd stays and fights in ESR.
#[test]
#[ignore = "requires ESR's package"]
fn a_shadow_master_does_not_flee() {
    use crate::monster::{ai::AiParam, ai_shadow, live::ai_view::{AiView, ai_id}};
    const SHADOW_MASTER: i32 = 418;
    for (profile, flees) in [(VANILLA, true), (ESR, false)] {
        let mut area = area_of(profile);
        for room in area.st.ai.rooms.values_mut() {
            room.town = false;
        }
        let ran = area.with_ctx(|ctx| {
            let shadow = ctx.spawn_monster_at_room_pos(OWNER, 0, (104, 100), SHADOW_MASTER, mode::NEUTRAL, 0, 0).unwrap();
            ctx.st.combat.summon.stored_owner.insert(shadow, OWNER);
            let crowd = [(106, 100), (104, 102), (106, 102), (104, 98), (106, 98), (108, 100)]
                .map(|at| ctx.spawn_monster_at_room_pos(OWNER, 0, at, 5, mode::NEUTRAL, 0, 0).unwrap());
            (0..30).any(|seed| {
                ctx.um(shadow).mode = mode::NEUTRAL;
                let mut m = ctx.u(shadow).ai.as_ref().unwrap().clone();
                m.id = ai_id(shadow);
                m.mode = mode::NEUTRAL;
                m.seed = crate::seed::Seed::from_words(seed, 666);
                m.ai.owner_ex_type = crate::monster::ai::UNIT_PLAYER;
                m.ai.owner_ex_guid = ctx.u(OWNER).guid;
                let param = AiParam { target: Some(ai_id(crowd[0])), distance: 2, engaged: true };
                ai_shadow::think("ThinkShadowMaster").unwrap()(&mut AiView { ctx: &mut *ctx, unit: shadow }, &mut m, &param);
                ctx.u(shadow).mode == mode::RUN
            })
        });
        assert_eq!(ran, flees, "{profile}");
    }
}

/// ESR gives the idle column of the horde to the time a corpse lies, so there it decides again on the next frame.
#[test]
#[ignore = "requires ESR's package"]
fn an_undecided_horde_idles_by_its_column_in_vanilla_only() {
    use crate::monster::{ai::AiParam, ai_act5_minions, live::{EVENT_AI_THINK, ai_view::{AiView, ai_id}}};
    const REANIMATED_HORDE: i32 = 436;
    for (profile, idle) in [(VANILLA, 40), (ESR, 1)] {
        let mut area = area_of(profile);
        let frame = area.st.frame;
        let horde = area.with_ctx(|ctx| {
            let horde = ctx.spawn_monster_at_room_pos(OWNER, 0, (112, 100), REANIMATED_HORDE, mode::NEUTRAL, 0, 0).unwrap();
            let mut m = ctx.u(horde).ai.as_ref().unwrap().clone();
            m.id = ai_id(horde);
            // Neither roll to walk succeeds, nor one to cast.
            m.stats = ctx.st.class_rules(horde).ai.clone();
            let aip = &mut m.stats.aip;
            (aip[3], aip[4], aip[5], aip[6]) = ([0; 3], [0; 3], [0; 3], [40; 3]);
            let param = AiParam { target: Some(ai_id(OWNER)), distance: 12, engaged: false };
            ai_act5_minions::think("ThinkReanimatedHorde").unwrap()(&mut AiView { ctx: &mut *ctx, unit: horde }, &mut m, &param);
            horde
        });
        assert_eq!(area.timers.pending_frame(TimerFamily::Monster, &horde, EVENT_AI_THINK), frame as i32 + idle, "{profile}");
    }
}
