//! ESR's plugin rules through the live combat code, each beside the vanilla behaviour it replaces.

use super::warlock_weapon::{field, synthetic};
use super::*;
use super::skill_sor::{Other, UnitEvent};
use crate::monster::live::{Herald, TerrorStats};
use crate::monster::hit::StateArgs;
use crate::monster::defense::calculate_resistance;
use crate::monster::states::{Expire, flag as state_flag};
use d2_tables::DataProfile;

const PLAYER: UnitId = 0;
const ZOMBIE: UnitId = 1;
const OTHER: UnitId = 2;
const VANILLA: DataProfile = DataProfile::D2r34Vanilla;
const ESR: DataProfile = DataProfile::D2rLoader;
const CURSES: [u32; 3] = [100, 101, 102];
const LIFE: i32 = 200 << 8;

fn area(profile: DataProfile) -> Area {
    crate::rules::use_esr_settings();
    let mut area = field(synthetic(), &[(104, 100), (106, 100)]);
    area.st.rules.runtime_profile = crate::RuntimeProfile::from_data_profile(profile);
    area.st.rules.states.flags.resize(700, 0);
    area.st.rules.states.stats.resize(1100, Default::default());
    for state in CURSES {
        area.st.rules.states.flags[state as usize] |= 1 << state_flag::CURSE;
    }
    for unit in &mut area.st.units {
        unit.esr = profile == ESR;
        unit.set(stat::MAXHP, LIFE);
        unit.set(stat::HITPOINTS, LIFE);
    }
    area
}

fn state(ctx: &mut Ctx<'_>, caster: UnitId, target: UnitId, state: u32) {
    let args = StateArgs { unit: caster, target, skill: 1, skill_level: 1, duration_frames: 100, stat: -1i32 as u32, skill_calc: 0, state };
    ctx.set_state_with_expiry_list(args, Expire::Default).expect("state applied");
}

fn hit(ctx: &mut Ctx<'_>, attacker: UnitId, victim: UnitId, physical: i32) -> i32 {
    let before = ctx.u(victim).stat(stat::HITPOINTS);
    let mut damage = Damage { phys: physical, result_flags: 1, ..Default::default() };
    ctx.apply_damage_to_unit(attacker, victim, &mut damage, true);
    before - ctx.u(victim).stat(stat::HITPOINTS)
}

/// Make the second zombie a summon of the player.
fn summon(area: &mut Area, class_id: i32) {
    area.st.units[OTHER as usize].class_id = class_id;
    area.st.combat.summon.stored_owner.insert(OTHER, PLAYER);
}

#[test]
fn an_invincible_unit_loses_no_life() {
    for (profile, lost) in [(VANILLA, 20 << 8), (ESR, 0)] {
        area(profile).with_ctx(|ctx| {
            state(ctx, ZOMBIE, ZOMBIE, 679);
            assert_eq!(hit(ctx, PLAYER, ZOMBIE, 20 << 8), lost, "{profile}");
        });
    }
}

#[test]
fn max_life_one_leaves_one_point_until_it_ends() {
    for (profile, life) in [(VANILLA, LIFE), (ESR, 0x100)] {
        let mut area = area(profile);
        let unit = &mut area.st.units[PLAYER as usize];
        unit.set(512u32, 1);
        assert_eq!((unit.stat(stat::MAXHP), unit.stat(stat::HITPOINTS)), (life, life), "{profile}");
        unit.set(512u32, 0);
        assert_eq!(unit.stat(stat::MAXHP), LIFE);
    }
}

#[test]
fn poison_immunity_refuses_poison() {
    for (profile, poisoned) in [(VANILLA, true), (ESR, false)] {
        area(profile).with_ctx(|ctx| {
            state(ctx, ZOMBIE, ZOMBIE, 25);
            ctx.apply_poison(Some(PLAYER), 100, 50, ZOMBIE);
            assert_eq!(ctx.u(ZOMBIE).state(2), poisoned, "{profile}");
        });
    }
}

/// A Herald is a boss and a prime evil from the moment it becomes one (herald-bosses).
#[test]
fn a_herald_counts_as_a_boss_and_a_prime_evil() {
    for (profile, counts) in [(VANILLA, false), (ESR, true)] {
        let mut area = area(profile);
        let mark = |herald| Some(TerrorStats { level: 1, experience: 0, players: 1, herald });
        area.st.units[ZOMBIE as usize].terror = mark(None);
        area.with_ctx(|ctx| assert!(!ctx.marked_boss(ZOMBIE) && !ctx.marked_prime_evil(ZOMBIE), "only terrorized"));
        area.st.units[ZOMBIE as usize].terror = mark(Some(Herald { tier: 1, follower: false, damage_percent: 0, boost: 0, treasure_level: 1, live_name: None }));
        area.with_ctx(|ctx| assert_eq!((ctx.marked_boss(ZOMBIE), ctx.marked_prime_evil(ZOMBIE)), (counts, counts), "{profile}"));
    }
}

/// A hexed monster is given the event function in Param1. When the hex's owner hits it, that casts the subskill
/// (hex-debuff-installer and event function 33).
#[test]
fn a_hexed_monster_sets_off_the_subskill_of_whoever_hits_it() {
    const HEX: i32 = 385;
    const MARK: u32 = 199;
    let run = |profile, chance: i32, knows: UnitId, attacker: UnitId| {
        let mut area = area(profile);
        let rules = area.st.combat.rules.as_mut().unwrap();
        let rows = std::sync::Arc::make_mut(&mut rules.skills);
        let (hundred, none) = (rows[HEX as usize].auralencalc, -1);
        let row = &mut rows[HEX as usize];
        row.param[0] = 33;
        row.sumskill[0] = HEX;
        row.sumskcalc[0] = hundred;
        // The chance, no weapon needed, and the attacker casts.
        row.aurastatcalc = [if chance == 0 { none } else { hundred }, none, hundred, none, none, none];
        area.st.combat.skill_levels.entry(knows).or_default().insert(HEX, 1);
        area.with_ctx(|ctx| {
            let mut damage = Damage { result_flags: 1, ..Default::default() };
            ctx.st.combat.sorc.add_event(PLAYER, UnitEvent { kind: 15, skill: HEX as i64, level: 1, func: 36, queue: 1, owner: 198 });
            state(ctx, PLAYER, PLAYER, 198);
            ctx.dispatch_sorc_events(15, PLAYER, Other::Unit(ZOMBIE), Some(&mut damage));
            assert!(ctx.u(ZOMBIE).state(MARK), "{profile}");
            let installed = ctx.st.combat.sorc.unit_events.get(&ZOMBIE).map_or(0, Vec::len);
            // Draws until the seed is not zero for the chance of nothing.
            let casts = (0..20).filter(|_| ctx.dispatch_sorc_events(2, ZOMBIE, Other::Unit(attacker), Some(&mut damage)) == 1).count();
            assert!(ctx.st.combat.subskills.is_empty());
            (installed, casts)
        })
    };
    assert_eq!(run(VANILLA, 100, PLAYER, PLAYER), (0, 0));
    assert_eq!(run(ESR, 100, PLAYER, PLAYER), (3, 20));
    assert_eq!(run(ESR, 100, PLAYER, OTHER), (3, 0), "the attacker does not know the hex");
    assert!(run(ESR, 0, PLAYER, PLAYER).1 < 5, "almost no chance");
}

/// Death stops the auras of charms, which only a change of gear used to start again (aura-reactivation).
#[test]
fn a_carried_aura_returns_after_a_resurrection() {
    use crate::unit_timers::TimerFamily::Player;
    use super::warlock_weapon::MIRROR;
    const ITEM_AURA: u32 = 151;
    for (profile, returns) in [(VANILLA, false), (ESR, true)] {
        let mut area = area(profile);
        let rules = area.st.combat.rules.as_mut().unwrap();
        let row = &mut std::sync::Arc::make_mut(&mut rules.skills)[MIRROR as usize];
        (row.flags, row.aurastate) = (row.flags | 0x20, 100);
        assert!(row.aura(), "the flag of an aura");
        area.st.units[PLAYER as usize].item_stats.insert(StatKey::new(ITEM_AURA, MIRROR as u32), 3);
        area.with_ctx(|ctx| ctx.restart_carried_auras(PLAYER));
        assert_eq!(area.timers.pending_frame(Player, &PLAYER, aura::EVENT_PERIODIC_STATS) != 0, returns, "{profile}");
    }
}

/// Turn the first zombie into a unique monster with one modifier, and run its spawn bonus.
fn modified(profile: DataProfile, umod: u8, level: i32) -> Area {
    let mut area = area(profile);
    area.st.combat.summon.umods.insert(ZOMBIE, vec![umod]);
    area.st.combat.summon.mon_type.insert(ZOMBIE, super::summon::montype::UNIQUE);
    area.with_ctx(|ctx| {
        ctx.um(ZOMBIE).set(stat::LEVEL, level);
        ctx.umod_init(ZOMBIE, umod::UmodInit { umod, apply: true, ..Default::default() }, false);
    });
    area
}

/// The monster modifiers of ESR (monster-affixes).
#[test]
fn monster_modifiers_give_their_esr_bonuses() {
    let stats = |umod, level, ids: &[u32]| {
        let before = area(ESR);
        let after = modified(ESR, umod, level);
        ids.iter().map(|&id| after.st.units[ZOMBIE as usize].stat(id) - before.st.units[ZOMBIE as usize].stat(id)).collect::<Vec<_>>()
    };
    assert_eq!(stats(5, 100, &[25, 329, 483]), [100, 100, 100]);
    assert_eq!(stats(5, 120, &[25, 329]), [200, 200], "five percent more for each level above 100");
    assert_eq!(stats(6, 110, &[68, 105, 1029]), [25, 25, 50]);
    assert_eq!(stats(28, 50, &[36, 31]), [0, 0], "Stone Skin has only its skill");
    // Fire Enchanted keeps its damage and loses its resistance.
    assert_eq!(stats(9, 50, &[39]), [0]);
    let magic = modified(ESR, 8, 50);
    let plain = area(ESR);
    let (now, old) = (&magic.st.units[ZOMBIE as usize], &plain.st.units[ZOMBIE as usize]);
    for resist in [36, 37, 39, 41, 43, 45] {
        let gain = (95 - old.stat(resist)).clamp(0, 50);
        assert_eq!(now.stat(resist) - old.stat(resist), gain, "{resist}");
    }
    assert_eq!(now.stat(142), (50 - (95 - old.stat(39)).clamp(0, 50)) / 2);
}

#[test]
fn mana_burn_takes_a_share_of_all_mana_once_for_a_while() {
    let mut area = modified(ESR, 25, 100);
    let player = &mut area.st.units[PLAYER as usize];
    player.set(9u32, 1000 << 8);
    player.set(8u32, 900 << 8);
    area.with_ctx(|ctx| {
        for left in [700, 700] {
            ctx.affix_landed(ZOMBIE, PLAYER);
            assert_eq!(ctx.u(PLAYER).stat(8), left << 8);
        }
        ctx.st.frame += 50;
        ctx.affix_landed(ZOMBIE, PLAYER);
        assert_eq!(ctx.u(PLAYER).stat(8), 500 << 8);
    });
}

#[test]
fn a_struck_fire_enchanted_monster_casts_its_skill() {
    for (profile, casts) in [(VANILLA, 0), (ESR, 1)] {
        let mut area = modified(profile, 9, 50);
        let rows = std::sync::Arc::make_mut(&mut area.st.combat.rules.as_mut().unwrap().skills);
        rows[1] = SkillRow { item_effect: 1, ..rows[385] };
        area.with_ctx(|ctx| {
            ctx.affix_struck(ZOMBIE, PLAYER);
            let queued = ctx.u(ZOMBIE).queue.iter().filter(|msg| matches!(msg, crate::monster::unit_queue::QueuedMsg::CastOnUnit { skill: 1, level: 50, .. }));
            assert_eq!(queued.count(), casts, "{profile}");
        });
    }
}

#[test]
fn an_aura_enchanted_monster_takes_the_mods_aura() {
    let area = |profile| modified(profile, 30, 50);
    area(ESR).with_ctx(|ctx| assert_eq!(ctx.affix_aura(ZOMBIE, 50, 7, -1), Some((1608, 50))));
    area(VANILLA).with_ctx(|ctx| assert_eq!(ctx.affix_aura(ZOMBIE, 50, 7, -1), None));
}

/// Two reductions of a hit, one after the other: the Armor Shrine's and the damage reduction stat's (shrine-rework).
#[test]
fn an_armor_shrine_and_a_stat_take_a_share_off_every_hit() {
    const POINTS: i32 = 100 << 8;
    for (profile, both) in [(VANILLA, POINTS), (ESR, POINTS * 67 / 100 / 2)] {
        area(profile).with_ctx(|ctx| {
            state(ctx, ZOMBIE, ZOMBIE, 128);
            ctx.um(ZOMBIE).set(1075u32, 50);
            assert_eq!(hit(ctx, PLAYER, ZOMBIE, POINTS), both, "{profile}");
        });
    }
}

#[test]
fn shrines_give_their_esr_bonuses() {
    use crate::world::shrines::esr;
    use d2_server_drlg::preset_resources::act1_town::moor_border::room_population::ShrineRow;
    let row = |code| ShrineRow { code, arg0: 75, arg1: 0, duration: 1200, reset_minutes: 5 };
    let given = |profile, code, stats: &[u32]| {
        let mut area = area(profile);
        area.st.units[PLAYER as usize].set(stat::MAXHP, 1000 << 8);
        let before: Vec<_> = stats.iter().map(|&stat| area.st.units[PLAYER as usize].stat(stat)).collect();
        let done = esr::apply(&mut area, PLAYER, (2, 9), row(code));
        assert_eq!(done, profile == ESR, "{profile} {code}");
        let unit = &area.st.units[PLAYER as usize];
        stats.iter().zip(before).map(|(&stat, before)| unit.stat(stat) - before).collect::<Vec<_>>()
    };
    assert_eq!(given(VANILLA, 8, &[39, 40]), [0, 0]);
    assert_eq!(given(ESR, 8, &[39, 40]), [75, 10]);
    assert_eq!(given(ESR, 7, &[398, 832]), [50, 50]);
    // Five percent of 1,000 life a second is 2 a frame.
    assert_eq!(given(ESR, 13, &[74]), [2 << 8]);
}

#[test]
fn a_shrine_reaches_the_users_summons_within_forty_yards() {
    let shares = |profile, code, x| {
        let mut area = area(profile);
        summon(&mut area, 0);
        let guid = area.st.units[OTHER as usize].guid;
        area.st.units[PLAYER as usize].client = Some(0);
        area.st.combat.summon.pets.insert(PLAYER, vec![super::summon::PetList { pets: vec![guid], ..Default::default() }]);
        let at = area.st.units[OTHER as usize].pos;
        area.with_ctx(|ctx| ctx.shares_shrine([at.0 + x, at.1], PLAYER, code))
    };
    assert_eq!(shares(VANILLA, 6, 0), []);
    assert_eq!(shares(ESR, 6, 60), [(OTHER, 0)]);
    assert_eq!(shares(ESR, 6, 61), []);
    // Gems and explosions are not for summons.
    assert_eq!(shares(ESR, 18, 0), []);
    assert_eq!(shares(ESR, 21, 0), []);
}

/// A tick due in this frame stays due when a new hit poisons or burns the monster; the classic rule puts it off.
#[test]
fn a_new_hit_does_not_put_off_the_life_tick() {
    use crate::unit_timers::TimerFamily::Monster;
    for (profile, delay) in [(VANILLA, 1), (ESR, 0)] {
        for burn in [false, true] {
            let mut area = area(profile);
            area.st.frame = 10;
            let now = area.with_ctx(|ctx| {
                // Scheduled a frame ago for this one.
                let now = ctx.now() + 1;
                ctx.set_event_kind(ZOMBIE, EVENT_STAT_REGEN, now, 0, 0);
                ctx.st.frame = now;
                if burn {
                    ctx.apply_burning(PLAYER, 100, 50, ZOMBIE);
                } else {
                    ctx.apply_poison(Some(PLAYER), 100, 50, ZOMBIE);
                }
                now
            });
            assert_eq!(area.timers.pending_frame(Monster, &ZOMBIE, EVENT_STAT_REGEN) as u32, now + delay, "{profile} {burn}");
        }
    }
}

#[test]
fn a_hit_bleeds_for_a_share_of_its_physical_damage() {
    for (profile, bleeds) in [(VANILLA, false), (ESR, true)] {
        let mut area = area(profile);
        let unit = &mut area.st.units[PLAYER as usize];
        for (id, value) in [(435u32, 40), (436, 40), (437, 100)] {
            unit.set(id, value);
        }
        unit.bleed_sources = 1;
        area.with_ctx(|ctx| {
            let regen = ctx.u(ZOMBIE).stat(stat::HPREGEN);
            hit(ctx, PLAYER, ZOMBIE, 20 << 8);
            assert_eq!(ctx.u(ZOMBIE).state(62), bleeds, "{profile}");
            let lost = regen - ctx.u(ZOMBIE).stat(stat::HPREGEN);
            assert_eq!(lost, if bleeds { 40 * (20 << 8) / (100 * 100) } else { 0 }, "{profile}");
        });
    }
}

#[test]
fn extra_curses_stay_beside_each_other_and_the_oldest_leaves_first() {
    let left = |profile, extra| {
        let mut area = area(profile);
        area.st.units[PLAYER as usize].set(1016u32, extra);
        area.with_ctx(|ctx| CURSES.iter().for_each(|&curse| state(ctx, PLAYER, ZOMBIE, curse)));
        CURSES.map(|curse| area.st.units[ZOMBIE as usize].state(curse))
    };
    assert_eq!(left(VANILLA, 1), [false, false, true]);
    assert_eq!(left(ESR, 0), [false, false, true]);
    assert_eq!(left(ESR, 1), [false, true, true]);
    assert_eq!(left(ESR, 5), [true, true, true]);
}

#[test]
fn a_repeated_curse_is_refreshed_not_stacked() {
    let mut area = area(ESR);
    area.st.units[PLAYER as usize].set(1016u32, 2);
    area.with_ctx(|ctx| [CURSES[0], CURSES[1], CURSES[0]].iter().for_each(|&curse| state(ctx, PLAYER, ZOMBIE, curse)));
    assert_eq!(area.st.units[ZOMBIE as usize].states.lists.iter().filter(|l| l.flags & 0x20 != 0).count(), 2);
}

#[test]
fn physical_resistance_can_pass_fifty_percent() {
    let resist = |profile, bonus| {
        let mut area = area(profile);
        area.st.units[PLAYER as usize].set(36u32, 200);
        area.st.units[PLAYER as usize].set(1091u32, bonus);
        area.with_ctx(|ctx| calculate_resistance(&*ctx, ZOMBIE, PLAYER, false, Some(36), None, None))
    };
    assert_eq!([resist(VANILLA, 20), resist(ESR, 0), resist(ESR, 20), resist(ESR, 80)], [50, 50, 70, 95]);
}

#[test]
fn a_summon_has_a_players_resistance_limits() {
    let resist = |profile, align, class_id, uncapped| {
        let mut area = area(profile);
        summon(&mut area, class_id);
        area.st.rules.class.align = align;
        area.st.units[PLAYER as usize].set(511u32, uncapped);
        area.st.units[OTHER as usize].set(39u32, 150);
        area.with_ctx(|ctx| calculate_resistance(&*ctx, ZOMBIE, OTHER, true, Some(39), Some(40), None))
    };
    assert_eq!(resist(VANILLA, 1, 423, 0), 150);
    assert_eq!(resist(ESR, 1, 423, 0), 75);
    assert_eq!(resist(ESR, 0, 423, 0), 150, "an enemy");
    assert_eq!(resist(ESR, 1, 423, 1), 150, "the owner lifts the limit of this summon");
    assert_eq!(resist(ESR, 1, 422, 1), 75, "and of no other");
}

#[test]
fn trap_hits_and_kills_count_for_the_owner() {
    for (profile, class_id, credit) in [(VANILLA, 412, None), (ESR, 412, Some(PLAYER)), (ESR, 414, None)] {
        let mut area = area(profile);
        summon(&mut area, class_id);
        area.with_ctx(|ctx| assert_eq!(ctx.trap_credit(OTHER), credit, "{profile} {class_id}"));
    }
}

#[test]
fn the_picks_bonus_of_a_summons_kill_is_its_owners() {
    for (profile, percent) in [(VANILLA, 0), (ESR, 35)] {
        let mut area = area(profile);
        summon(&mut area, 412);
        area.st.units[PLAYER as usize].set(426u32, 35);
        area.with_ctx(|ctx| assert_eq!([PLAYER, OTHER, ZOMBIE].map(|k| ctx.esr_extra_items(k)), [percent, percent, 0], "{profile}"));
    }
}

#[test]
fn a_death_costs_no_experience_on_a_safe_level() {
    for (profile, level, safe) in [(VANILLA, 141, false), (ESR, 141, true), (ESR, 142, false)] {
        let mut area = area(profile);
        area.st.units[PLAYER as usize].room = None;
        area.st.combat.level_id = level;
        area.with_ctx(|ctx| assert_eq!(ctx.death_costs_no_experience(PLAYER), safe, "{profile} {level}"));
    }
}

#[test]
fn formulas_read_the_mode_and_the_running_sequence() {
    use crate::monster::live::combat::skill_cast::UnitView;
    use crate::monster::live::combat::skills::SkillUnit;
    for (profile, expected) in [(VANILLA, [[0, 0], [0, 0], [0, 0]]), (ESR, [[18, 151], [3, 0], [14, 77]])] {
        let mut area = area(profile);
        area.st.combat.current_skill.insert(PLAYER, 151);
        area.st.combat.current_skill.insert(ZOMBIE, 77);
        let read = [(PLAYER, 18), (PLAYER, 3), (ZOMBIE, 14)].map(|(unit, mode)| {
            area.st.units[unit as usize].mode = mode;
            let view = UnitView::new(&mut area.st, unit);
            [view.stat(410), view.stat(1050)]
        });
        assert_eq!(read, expected, "{profile}");
    }
}

#[test]
fn aura_delays_below_five_frames_count() {
    use crate::monster::live::combat::aura::per_delay_interval;
    assert_eq!([0, 1, 4, 7].map(|delay| per_delay_interval(104, delay, false)), [106, 106, 106, 106]);
    assert_eq!([-1, 0, 1, 2, 4, 7].map(|delay| per_delay_interval(104, delay, true)), [106, 106, 105, 105, 105, 106]);
}

#[test]
fn a_death_leaves_no_body_and_keeps_the_rest_of_the_gold() {
    for (profile, bodies, gold, bank) in [(VANILLA, 1, 0, 5000), (ESR, 0, 900, 5000)] {
        let mut area = area(profile);
        area.st.rules.multiplayer = true;
        area.st.units[PLAYER as usize].set(stat::LEVEL, 10);
        area.st.units[PLAYER as usize].set(cstat::GOLDBANK, 5000);
        area.st.combat.gold.insert(PLAYER, 1500);
        area.with_ctx(|ctx| {
            // Ten percent of 6,500 is lost.
            assert_eq!(ctx.apply_gold_penalty_on_death(PLAYER, false), 650, "{profile}");
            ctx.handle_player_death(PLAYER);
        });
        assert_eq!(area.st.combat.corpses.len(), bodies, "{profile}");
        let gold = if profile == ESR { gold - 50 } else { gold };
        assert_eq!((area.st.combat.gold[&PLAYER], area.st.units[PLAYER as usize].stat(cstat::GOLDBANK)), (gold, bank), "{profile}");
    }
}

#[test]
fn fast_missiles_keep_their_direction() {
    use crate::monster::live::combat::frame_step;
    assert_eq!(frame_step((4096, -4096), 64), (1024, -1024));
    assert_eq!(frame_step((4096, -4096), 255), (4080, -4080));
}

#[test]
fn collide_friend_one_hits_allies_only() {
    let sides = |profile, friend| {
        let row = MissileRow { collide_friend: friend, ..Default::default() };
        area(profile).with_ctx(|ctx| [true, false].map(|hostile| ctx.missile_takes_side(&row, hostile)))
    };
    assert_eq!([0, 1, 2].map(|friend| sides(VANILLA, friend)), [[true, false], [true, true], [true, true]]);
    assert_eq!([0, 1, 2].map(|friend| sides(ESR, friend)), [[true, false], [false, true], [true, true]]);
}

#[test]
fn a_formula_replaces_the_weapon_damage_of_the_skill_that_runs() {
    use super::warlock_weapon::MIRROR;
    for (profile, share) in [(VANILLA, 128), (ESR, 16)] {
        let mut area = area(profile);
        let rules = area.st.combat.rules.as_mut().unwrap();
        let rows = std::sync::Arc::make_mut(&mut rules.skills);
        // The formula answers 16.
        rows[MIRROR as usize].calc[9] = rows[MIRROR as usize].calc[7];
        area.with_ctx(|ctx| {
            assert_eq!(ctx.skill_row(MIRROR).src_dam, 128);
            ctx.set_weapon_share(PLAYER, MIRROR, 1);
            assert_eq!(ctx.skill_row(MIRROR).src_dam, share, "{profile}");
            // The next skill does not keep it.
            ctx.set_weapon_share(PLAYER, 0, 1);
            assert_eq!(ctx.skill_row(MIRROR).src_dam, 128);
        });
    }
}

/// The ninth formula turns a cast into lightning, with its physical damage, its missiles and its level.
#[test]
fn a_formula_decides_the_element_of_a_cast() {
    use super::warlock_weapon::{ECHO, MIRROR};
    for (profile, element) in [(VANILLA, 1), (ESR, 2)] {
        let mut area = area(profile);
        let rules = area.st.combat.rules.as_mut().unwrap();
        let rows = std::sync::Arc::make_mut(&mut rules.skills);
        let two = rows[ECHO as usize].calc[4];
        let row = &mut rows[MIRROR as usize];
        (row.calc[8], row.etype, row.hit_shift) = (two, 1, 0);
        (row.min_dam, row.max_dam, row.emin, row.emax) = (100, 200, 10, 20);
        rules.missiles[0].etype = 1;
        area.st.combat.skill_levels.entry(PLAYER).or_default().insert(MIRROR, 1);
        area.with_ctx(|ctx| {
            ctx.um(PLAYER).set(cstat::PASSIVE_LTNG_MASTERY, 50);
            ctx.um(PLAYER).set(layer(2, cstat::ITEM_ELEMSKILL), 2);
            let mut level = 0;
            ctx.in_cast(PLAYER, MIRROR, None, true, |ctx| {
                level = skill_level(ctx.st, ctx.u(PLAYER), MIRROR);
                assert_eq!(ctx.skill_row(MIRROR).etype, element, "{profile}");
                assert_eq!(ctx.missile_row(0).unwrap().etype, element);
                let damage = ctx.skill_damage(PLAYER, MIRROR, 1);
                let expected = if element == 2 { (0, 0, 165, 330) } else { (100, 200, 10, 20) };
                assert_eq!((damage.min, damage.max, damage.emin, damage.emax), expected, "{profile}");
                let mut hit = Damage::default();
                ctx.add_random_skill_damage(PLAYER, &mut hit, MIRROR, 1);
                assert_eq!((hit.phys == 0, hit.ltng > 0), (element == 2, element == 2));
            });
            assert_eq!(level, if element == 2 { 3 } else { 1 }, "{profile}");
            assert_eq!(ctx.skill_row(MIRROR).etype, 1, "only during the cast");
            assert_eq!(ctx.missile_row(0).unwrap().etype, 1);
        });
    }
}

#[test]
fn a_moved_skill_keeps_its_rules() {
    use super::warlock_weapon::CLEAVE;
    use crate::monster::live::combat::fixed_rows::FixedRows;
    const NOW: i32 = 420;
    for (known, runs) in [(false, false), (true, true)] {
        let mut area = area(ESR);
        let rules = area.st.combat.rules.as_mut().unwrap();
        let rows = std::sync::Arc::make_mut(&mut rules.skills);
        let row = rows[CLEAVE as usize];
        rows.resize(NOW as usize + 1, SkillRow::default());
        rows[NOW as usize] = row;
        if known {
            rules.fixed = FixedRows::moved(&[(CLEAVE, NOW)]);
        }
        area.with_ctx(|ctx| {
            assert_eq!(ctx.warlock_melee_skill(NOW), runs);
            assert_eq!(ctx.warlock_melee_skill(CLEAVE), !runs);
        });
    }
}

#[test]
fn corpses_fly_by_the_skill_and_not_by_its_number() {
    use crate::monster::live::combat::fixed_rows::FixedRows;
    const TORNADO: i32 = 245;
    const NOW: i32 = 420;
    let mut area = area(ESR);
    area.st.combat.rules.as_mut().unwrap().fixed = FixedRows::moved(&[(TORNADO, NOW)]);
    for skill in [NOW, TORNADO] {
        area.with_ctx(|ctx| ctx.creating_missile(PLAYER, &skill_sor::missile_args(0, skill, 1, Some((104, 100)), (104, 100))).unwrap());
    }
    let skills: Vec<u16> = area.active_ragdoll_vortexes().iter().map(|vortex| vortex.skill_id).collect();
    assert_eq!(skills, [TORNADO as u16]);
}

#[test]
fn hit_52_curses_an_enemy_with_the_owners_values() {
    const BANE: i32 = 385;
    for (profile, state) in [(VANILLA, false), (ESR, true)] {
        let mut area = area(profile);
        area.with_ctx(|ctx| {
            let args = skill_sor::missile_args(0, BANE, 1, Some((104, 100)), (104, 100));
            let guid = ctx.creating_missile(PLAYER, &args).unwrap();
            ctx.st.combat.rules.as_mut().unwrap().missiles[0].srv_hit_func = 52;
            ctx.hits(guid, Some(ZOMBIE), true);
            assert_eq!(ctx.u(ZOMBIE).state(198), state, "{profile}");
            assert!(!ctx.u(PLAYER).state(198));
        });
    }
}

#[test]
fn blood_magic_refuses_what_life_cannot_pay_and_stays() {
    const BLOOD_MANA: u32 = 114;
    let pay = |profile, cost| {
        area(profile).with_ctx(|ctx| {
            state(ctx, PLAYER, PLAYER, BLOOD_MANA);
            let paid = ctx.pay_blood_mana(PLAYER, cost);
            (paid, ctx.u(PLAYER).stat(stat::HITPOINTS), ctx.u(PLAYER).state(BLOOD_MANA))
        })
    };
    assert_eq!(pay(ESR, 50 << 8), (true, 150 << 8, true));
    assert_eq!(pay(ESR, LIFE), (true, 0, true));
    assert_eq!(pay(ESR, LIFE + 1), (false, LIFE, true));
    assert_ne!(pay(VANILLA, LIFE + 1), (false, LIFE, true));
}

#[test]
fn a_finisher_leaves_the_protected_states() {
    for state in [208, 223, 234, 250] {
        area(ESR).with_ctx(|ctx| assert!(ctx.survives_finisher(state)));
        area(VANILLA).with_ctx(|ctx| assert!(!ctx.survives_finisher(state)));
    }
    area(ESR).with_ctx(|ctx| assert!(!ctx.survives_finisher(209)));
}

#[test]
fn restriction_four_refuses_a_listed_state() {
    for (profile, blocked) in [(VANILLA, true), (ESR, false)] {
        area(profile).with_ctx(|ctx| {
            let mut row = ctx.skill_row(0);
            row.restrict = 4;
            row.restrict_states.fill(-1);
            row.restrict_states[1] = 25;
            assert!(ctx.check_restriction(PLAYER, &row), "{profile}");
            state(ctx, PLAYER, PLAYER, 25);
            assert_eq!(ctx.check_restriction(PLAYER, &row), blocked, "{profile}");
        });
    }
}

#[test]
fn a_zero_pet_limit_locks_the_skill_for_players() {
    use super::warlock_weapon::MIRROR;
    for (profile, locked) in [(VANILLA, false), (ESR, true)] {
        area(profile).with_ctx(|ctx| {
            let mut row = ctx.skill_row(MIRROR);
            // One formula answers 16, the other names no code and answers 0.
            row.petmax = row.calc[7];
            assert!(!ctx.summon_locked(PLAYER, MIRROR, 1, &row));
            row.petmax = -1;
            assert!(!ctx.summon_locked(PLAYER, MIRROR, 1, &row), "no formula, no limit");
            row.petmax = i32::MAX;
            assert_eq!(ctx.summon_locked(PLAYER, MIRROR, 1, &row), locked, "{profile}");
            assert!(!ctx.summon_locked(ZOMBIE, MIRROR, 1, &row), "monsters keep it");
        });
    }
}

#[test]
fn a_chance_to_cast_waits_for_its_cooldown() {
    use super::warlock_weapon::{CLEAVE, MIRROR};
    for (profile, again) in [(VANILLA, true), (ESR, false)] {
        let mut area = area(profile);
        let rules = area.st.combat.rules.as_mut().unwrap();
        let rows = std::sync::Arc::make_mut(&mut rules.skills);
        // Sixteen frames.
        rows[MIRROR as usize].proc_cooldown = rows[MIRROR as usize].calc[7];
        rows[CLEAVE as usize].proc_cooldown = -1;
        area.with_ctx(|ctx| {
            assert!(ctx.proc_ready(PLAYER, MIRROR, 1));
            assert_eq!(ctx.proc_ready(PLAYER, MIRROR, 1), again, "{profile}");
            assert!(ctx.proc_ready(ZOMBIE, MIRROR, 1), "each caster has its own");
            assert!(ctx.proc_ready(PLAYER, CLEAVE, 1) && ctx.proc_ready(PLAYER, CLEAVE, 1));
            ctx.proc_failed(PLAYER, MIRROR);
            assert!(ctx.proc_ready(PLAYER, MIRROR, 1), "nothing was cast");
            if profile == ESR {
                let end = ctx.now() + 16;
                assert_eq!(ctx.st.combat.proc_cooldowns[&(PLAYER, MIRROR)], end);
            }
        });
    }
}

#[test]
fn an_auras_share_of_life_raises_its_own_element() {
    area(ESR).with_ctx(|ctx| {
        let mut row = ctx.skill_row(0);
        row.etype = 1;
        let mut raise = |fire, percent| {
            let mut damage = Damage { fire, cold: 7, ..Default::default() };
            ctx.aura_life_damage(ZOMBIE, &mut damage, &row, percent);
            (damage.fire, damage.cold)
        };
        assert_eq!(raise(5, 0), (5, 7));
        assert_eq!(raise(5, 10), (20 << 8, 7));
        assert_eq!(raise(30 << 8, 10), (30 << 8, 7), "the aura's own damage is larger");
        assert_eq!(raise(5, 100), (199 << 8, 7), "one point is left");
    });
}

#[test]
fn a_monsters_percentage_lowers_the_defense_it_attacks() {
    use crate::monster::hit::{self, HitHost};
    for (profile, lowers) in [(VANILLA, false), (ESR, true)] {
        let mut area = area(profile);
        area.st.units[ZOMBIE as usize].set(hit::stat::ITEM_FRACTIONALTARGETAC, 100);
        area.with_ctx(|ctx| assert_eq!(ctx.monsters_lower_defense(), lowers, "{profile}"));
    }
}

/// ESR runs Armageddon as an aura: a refresh takes the new level and keeps the round that is due (armageddon-aura).
#[test]
fn a_refreshed_armageddon_aura_keeps_its_next_round() {
    use super::skill_druid::EVENT_ACTIVE_STATE;
    use super::warlock_weapon::MIRROR;
    const FIRE_RESIST: i32 = 39;
    let mut area = area(ESR);
    let row = &mut std::sync::Arc::make_mut(&mut area.st.combat.rules.as_mut().unwrap().skills)[MIRROR as usize];
    // Every formula of the row answers 16.
    (row.srvdofunc, row.aurastate, row.auralencalc, row.param[3]) = (124, 25, row.calc[0], 10);
    (row.aurastat[0], row.aurastatcalc[0]) = (FIRE_RESIST, row.calc[0]);
    let start = area.st.frame;
    let next = |area: &Area| area.timers.pending_delayed(crate::unit_timers::TimerFamily::Player)
        .filter(|(_, t)| t.kind == EVENT_ACTIVE_STATE).map(|(at, t)| (at - start as i32, t.arg2)).collect::<Vec<_>>();
    assert!(area.with_ctx(|ctx| ctx.dispatch_srvdofunc(PLAYER, MIRROR, 1, 124)));
    assert_eq!(next(&area), [(10, 1)]);
    assert!(area.st.units[PLAYER as usize].states.lists.iter().all(|l| l.base(FIRE_RESIST as u32) == 0), "the stats are for its targets");
    area.st.frame += 5;
    area.with_ctx(|ctx| ctx.set_state(PLAYER, 25, false));
    assert!(area.with_ctx(|ctx| ctx.dispatch_srvdofunc(PLAYER, MIRROR, 2, 124)));
    assert_eq!(next(&area), [(10, 2)], "also when the state had just ended");
    assert!(!area.st.combat.do_done.contains(&PLAYER), "whatever the unit does goes on");
}

#[test]
fn an_aura_value_that_became_zero_replaces_the_last_one() {
    const STRENGTH: i32 = 0;
    const DAMAGE: i32 = 25;
    for (profile, damage, strength) in [(VANILLA, 40, 0), (ESR, 0, 7)] {
        area(profile).with_ctx(|ctx| {
            let mut apply = |value| {
                let mut arg = aura::AuraArg { skill: 1, level: 1, delay: 100, state: 25, ..Default::default() };
                (arg.stats[0], arg.calcs[0]) = (DAMAGE, value);
                (arg.stats[1], arg.calcs[1]) = (STRENGTH, 7);
                assert!(ctx.apply_aura_state_to_target(PLAYER, PLAYER, &mut arg));
                let list = &ctx.u(PLAYER).states.lists[arg.list.unwrap()];
                (list.base(DAMAGE as u32), list.base(STRENGTH as u32))
            };
            assert_eq!(apply(40), (40, strength), "{profile}");
            assert_eq!(apply(0), (damage, strength), "{profile}");
        });
    }
}

#[test]
fn a_cleansing_of_zero_cures_nothing() {
    area(ESR).with_ctx(|ctx| {
        ctx.apply_poison(Some(ZOMBIE), 100, 50, PLAYER);
        let left = |ctx: &Ctx<'_>| ctx.u(PLAYER).states.lists[ctx.u(PLAYER).states.by_state(2).unwrap()].timeout - ctx.now() as i32;
        let before = left(ctx);
        for (value, kept, applied) in [(0, before, 0), (50, before / 2, 1)] {
            let mut arg = aura::AuraArg { skill: 1, level: 1, delay: 100, state: 25, ..Default::default() };
            (arg.stats[0], arg.calcs[0]) = (110, value);
            assert!(ctx.apply_aura_state_to_target(PLAYER, PLAYER, &mut arg));
            assert_eq!((left(ctx), arg.applied), (kept, applied), "{value}");
        }
    });
}

/// Resurrected's fifth parameter is the range of Strafe, its sixth the share of the animation between two arrows.
#[test]
fn strafe_goes_back_by_its_sixth_parameter() {
    use super::warlock_weapon::MIRROR;
    let mut area = area(ESR);
    let rows = std::sync::Arc::make_mut(&mut area.st.combat.rules.as_mut().unwrap().skills);
    let row = &mut rows[MIRROR as usize];
    // The formula answers 16.
    row.aurarangecalc = row.calc[7];
    row.srvmissile[1] = 0;
    (row.param[4], row.param[5]) = (35, 60);
    area.with_ctx(|ctx| {
        ctx.st.frame = 100;
        ctx.um(PLAYER).anim.gfx_frame = 90 << 8;
        let first = ctx.u(ZOMBIE).guid as i32;
        ctx.set_skill_params(PLAYER, [2, UNIT_MONSTER as i32, first]);
        ctx.dispatch_srvdofunc(PLAYER, MIRROR, 1, 12);
        // Ten frames in, sixty percent of them back.
        assert_eq!(ctx.u(PLAYER).anim.gfx_frame, 96 << 8);
    });
}

#[test]
fn a_burst_missile_bursts_on_a_wall() {
    const BANE: i32 = 385;
    // Three asks for the damage and the end of the missile.
    for (profile, wall) in [(VANILLA, (Some(2), 0)), (ESR, (Some(3), 4))] {
        area(profile).with_ctx(|ctx| {
            let args = skill_sor::missile_args(0, BANE, 1, Some((104, 100)), (104, 100));
            let guid = ctx.creating_missile(PLAYER, &args).unwrap();
            let row = &mut ctx.st.combat.rules.as_mut().unwrap().missiles[0];
            (row.srv_hit_func, row.hit_par1, row.hit_sub_missile[0]) = (29, 16, 1);
            assert!(ctx.st.combat.flights[&guid].remaining > 0);
            let burst = |ctx: &mut Ctx<'_>, target| {
                let before = ctx.st.combat.flights.len();
                (ctx.missile_hit_function(guid, target), ctx.st.combat.flights.len() - before)
            };
            assert_eq!(burst(ctx, Some(ZOMBIE)), (Some(2), 0), "{profile}: a monster in flight");
            assert_eq!(burst(ctx, None), wall, "{profile}");
        });
    }
}

#[test]
fn poison_made_from_a_hit_lasts_as_long_as_the_skill_says() {
    use super::warlock_weapon::MIRROR;
    for (profile, length) in [(VANILLA, None), (ESR, Some(75))] {
        let mut area = area(profile);
        let rules = area.st.combat.rules.as_mut().unwrap();
        std::sync::Arc::make_mut(&mut rules.skills)[MIRROR as usize].elen = 75;
        area.with_ctx(|ctx| {
            assert_eq!(ctx.skill_poison_length(PLAYER), None, "no skill in use");
            ctx.st.combat.current_skill.insert(PLAYER, MIRROR);
            assert_eq!(ctx.skill_poison_length(PLAYER), length, "{profile}");
        });
    }
}

#[test]
fn gaining_the_reset_state_ends_every_cooldown() {
    const RESET: u32 = 680;
    for (profile, kept) in [(VANILLA, true), (ESR, false)] {
        area(profile).with_ctx(|ctx| {
            ctx.set_timeout_effect(PLAYER, 500);
            let mut list = StatList::new(2, ctx.now() as i32 + 500, UNIT_PLAYER, ctx.u(PLAYER).guid);
            (list.state, list.skill, list.expire) = (STATE_COOLDOWN, 3, Expire::ClearState);
            ctx.um(PLAYER).states.attach(list);
            state(ctx, PLAYER, PLAYER, RESET);
            let running = |ctx: &Ctx<'_>| [STATE_COOLDOWN, STATE_SKILLDELAY].map(|s| ctx.u(PLAYER).states.by_state(s).is_some());
            assert_eq!(running(ctx), [true; 2], "the cast that gave the state may still start its own");
            ctx.reset_cooldowns(PLAYER);
            assert_eq!(running(ctx), [kept; 2], "{profile}");
            assert!(ctx.u(PLAYER).state(RESET));
        });
    }
}

#[test]
fn a_monster_starts_to_regenerate_when_it_gains_regeneration() {
    for (profile, starts) in [(VANILLA, false), (ESR, true)] {
        let mut area = area(profile);
        area.with_ctx(|ctx| {
            ctx.remove_kind(ZOMBIE, EVENT_STAT_REGEN);
            let mut arg = aura::AuraArg { skill: 1, level: 1, delay: 100, state: 25, ..Default::default() };
            (arg.stats[0], arg.calcs[0]) = (stat::HPREGEN as i32, 500);
            assert!(ctx.apply_aura_state_to_target(PLAYER, ZOMBIE, &mut arg));
        });
        assert_eq!(area.timers.pending_frame(crate::unit_timers::TimerFamily::Monster, &ZOMBIE, EVENT_STAT_REGEN) != 0, starts, "{profile}");
    }
}

#[test]
fn a_monster_immune_to_everything_loses_its_drains() {
    const RESISTS: [u32; 6] = [36, 37, 39, 41, 43, 45];
    let drained = |profile, resist: [i32; 6]| {
        let mut area = area(profile);
        area.with_ctx(|ctx| ctx.apply_poison(Some(PLAYER), 100, 50, ZOMBIE));
        for (id, value) in RESISTS.into_iter().zip(resist) {
            area.st.units[ZOMBIE as usize].set(id, value);
        }
        area.with_ctx(|ctx| {
            assert!(ctx.u(ZOMBIE).states.by_state(2).is_some());
            ctx.clear_drains_of_the_immune(ZOMBIE);
            ctx.u(ZOMBIE).states.by_state(2).is_some()
        })
    };
    assert!(!drained(ESR, [100; 6]));
    assert!(drained(ESR, [100, 100, 100, 100, 100, 99]), "one weakness keeps them");
    assert!(drained(VANILLA, [100; 6]));
}

#[test]
fn event_40_absorbs_every_kind_of_damage() {
    use super::warlock_weapon::MIRROR;
    const POOL: i32 = 325;
    const ACTIVE: i32 = 326;
    let absorb = |pool: i32, active: i32, damage: Damage| {
        let mut area = area(ESR);
        let rules = area.st.combat.rules.as_mut().unwrap();
        std::sync::Arc::make_mut(&mut rules.skills)[MIRROR as usize].aurastat[..2].copy_from_slice(&[POOL, ACTIVE]);
        area.with_ctx(|ctx| {
            state(ctx, PLAYER, PLAYER, 25);
            let index = ctx.u(PLAYER).states.by_state(25).unwrap();
            let list = &mut ctx.um(PLAYER).states.lists[index];
            list.set_stat(POOL as u32, pool, 0);
            list.set_stat(ACTIVE as u32, active, 0);
            let event = skill_sor::UnitEvent { kind: 11, skill: MIRROR.into(), level: 1, func: 40, queue: 1, owner: 25 };
            let mut damage = damage;
            let used = ctx.absorb_every_type(PLAYER, &mut damage, event);
            let left = ctx.u(PLAYER).states.by_state(25).map(|i| ctx.u(PLAYER).states.lists[i].base(POOL as u32));
            (used, left, [damage.phys, damage.fire, damage.ltng, damage.cold, damage.mag, damage.pois])
        })
    };
    let hit = Damage { phys: 10, fire: 20, ltng: 30, cold: 40, mag: 50, pois: 2, pois_len: 9, ..Default::default() };
    assert_eq!(absorb(1000, 1, hit.clone()), (true, Some(830), [0; 6]), "poison costs its ten frames");
    assert_eq!(absorb(45, 1, hit.clone()), (true, None, [0, 0, 15, 40, 50, 2]), "an empty pool ends");
    assert_eq!(absorb(161, 1, hit.clone()), (true, None, [0; 6]), "eleven points for two on ten frames end the pool and the poison");
    assert_eq!(absorb(151, 1, hit.clone()), (true, None, [0, 0, 0, 0, 0, 1]));
    assert_eq!(absorb(1000, 0, hit), (false, Some(1000), [10, 20, 30, 40, 50, 2]));
}

#[test]
fn frenzy_saves_frames_until_a_swing_would_be_lost() {
    use super::esr_combat::faster_sequence;
    // ESR's Frenzy: 17 steps, swings on steps 4 and 9.
    let events: Vec<bool> = (0..17).map(|step| step == 4 || step == 9).collect();
    let frames = |rate: i32| (17 * 256 + rate - 1) / rate;
    assert_eq!(frames(256), 17);
    assert_eq!([0, 1, 2, 5, 7, 50].map(|save| frames(faster_sequence(&events, 17 << 8, 256, save))), [17, 15, 13, 7, 3, 3]);
    assert_eq!(frames(faster_sequence(&events, 17 << 8, 256, -1)), 19);
    assert_eq!(faster_sequence(&[false; 17], 17 << 8, 256, 3), 256, "nothing to speed up");
}

#[test]
fn a_life_bonus_stops_at_the_end_of_the_range() {
    use super::umod::increase_monster_hp;
    let mut area = area(ESR);
    let unit = &mut area.st.units[ZOMBIE as usize];
    unit.set(stat::MAXHP, 2_000_000_000);
    unit.set(stat::HITPOINTS, 2_000_000_000);
    increase_monster_hp(unit, 400, 0);
    assert_eq!((unit.stat(stat::MAXHP), unit.stat(stat::HITPOINTS)), (i32::MAX, i32::MAX));
}

/// Energy Shield on the player: `calc1` 100 percent, `calc2` 16, and `mana` to pay with.
fn shielded(ctx: &mut Ctx<'_>, mana: i32) -> skill_sor::UnitEvent {
    use super::warlock_weapon::MIRROR;
    let event = skill_sor::UnitEvent { kind: 16, skill: MIRROR.into(), level: 1, func: 24, queue: 1, owner: 26 };
    ctx.st.combat.sorc.unit_events.insert(PLAYER, vec![event]);
    state(ctx, PLAYER, PLAYER, 26);
    ctx.um(PLAYER).set(cstat::MANA, mana);
    event
}

/// An area whose Mirrored Blades row is an Energy Shield with both formulas answering 16.
fn shield_area(profile: d2_tables::DataProfile) -> Area {
    use super::warlock_weapon::MIRROR;
    let mut area = area(profile);
    let rules = area.st.combat.rules.as_mut().unwrap();
    let row = &mut std::sync::Arc::make_mut(&mut rules.skills)[MIRROR as usize];
    row.aurastate = 26;
    (row.calc[0], row.calc[1]) = (row.calc[7], row.calc[7]);
    area
}

#[test]
fn energy_shield_pays_for_what_resistances_left() {
    for (profile, total, mana) in [(VANILLA, 1000, 5000), (ESR, 840, 4840)] {
        shield_area(profile).with_ctx(|ctx| {
            shielded(ctx, 5000);
            let mut damage = Damage { phys: 600, fire: 400, dmg_total: 1000, ..Default::default() };
            crate::monster::defense::DefenseHost::dispatch_unit_events(ctx, 16, PLAYER, ZOMBIE, &mut damage);
            assert_eq!((damage.dmg_total, ctx.u(PLAYER).stat(cstat::MANA)), (total, mana), "{profile}");
        });
    }
}

#[test]
fn energy_shield_pays_for_poison_and_bleed_only_with_the_stat() {
    const SHIELD_DRAINS: u32 = 1084;
    shield_area(ESR).with_ctx(|ctx| {
        shielded(ctx, 5000);
        ctx.apply_poison(Some(ZOMBIE), 100, 50, PLAYER);
        assert_eq!(ctx.shield_drain(PLAYER), 0);
        ctx.um(PLAYER).set(SHIELD_DRAINS, 1);
        assert_eq!((ctx.shield_drain(PLAYER), ctx.u(PLAYER).stat(cstat::MANA)), (16, 4984));
        ctx.um(PLAYER).set(cstat::MANA, 0);
        assert_eq!(ctx.shield_drain(PLAYER), 0, "no mana left to pay with");
    });
}

#[test]
fn weapon_block_needs_two_claws_two_swords_or_one_big_sword() {
    let held = |types: &[i32], broken: bool| Equipped {
        guid: 1, quality: 2, broken, disabled: false, stats: Default::default(),
        profile: WeaponProfile { types: types.to_vec(), ..Default::default() },
    };
    let (claw, sword, axe) = (held(&[68], false), held(&[30], false), held(&[28], false));
    let class = |name: &str| WEAPON_CLASSES.iter().position(|c| *c == name).unwrap() as u32;
    let cases = [
        (Some(&claw), Some(&claw), "HT2", [true, true]),
        (Some(&sword), Some(&sword), "1SS", [false, true]),
        (Some(&sword), Some(&axe), "1SS", [false, false]),
        (Some(&sword), None, "2HS", [false, true]),
        (Some(&sword), None, "1HS", [false, false]),
        (Some(&claw), None, "HT1", [false, false]),
    ];
    for (right, left, name, expected) in cases {
        for (profile, expected) in [VANILLA, ESR].into_iter().zip(expected) {
            let mut area = area(profile);
            let arms = Arms { weapon: right.cloned(), other: left.cloned(), weapon_anim_class: class(name), ..Default::default() };
            area.st.combat.arms.insert(PLAYER, arms);
            assert_eq!(area.with_ctx(|ctx| ctx.weapon_block_stance(PLAYER)), expected, "{name} {profile}");
        }
    }
}

#[test]
fn phasing_players_pass_monsters_but_not_walls() {
    use crate::path::PLAYER_MOVE_MASK;
    const PHASING: u32 = 530;
    for (profile, through) in [(VANILLA, PLAYER_MOVE_MASK), (ESR, 0x0C09)] {
        let mut area = area(profile);
        area.st.units[PLAYER as usize].client = Some(0);
        let mask = |area: &Area, mut mask: u16| {
            area.phase_through_monsters(0, &mut mask);
            mask
        };
        assert_eq!(mask(&area, PLAYER_MOVE_MASK), PLAYER_MOVE_MASK);
        area.st.units[PLAYER as usize].set(PHASING, 1);
        assert_eq!(mask(&area, PLAYER_MOVE_MASK), through, "{profile}");
        assert_eq!(mask(&area, 0), 0, "a leap keeps its own mask");
        area.st.units[PLAYER as usize].set(PHASING, 0);
        assert_eq!(mask(&area, through), PLAYER_MOVE_MASK);
    }
}

#[test]
fn sksrc_reads_the_unit_an_effect_came_from() {
    use super::warlock_weapon::MIRROR;
    const LEVEL: u8 = 0x10;
    const PASSIVE: u8 = 50;
    let mut area = area(ESR);
    let rules = area.st.combat.rules.as_mut().unwrap();
    let mut code = rules.skill_code.to_vec();
    let own = code.len() as i32;
    code.extend([7, PASSIVE, 7, LEVEL, 1, 3, 0]);
    let source = code.len() as i32;
    code.extend([7, PASSIVE, 7, LEVEL, 1, 7, 0]);
    rules.skill_code = code.into();
    area.st.combat.skill_levels.insert(PLAYER, [(i32::from(PASSIVE), 2)].into());
    area.with_ctx(|ctx| {
        let mut read = |from, offset| ctx.skill_calc_from(ZOMBIE, from, |c| c.calc(offset, MIRROR, 1));
        assert_eq!([read(PLAYER, own), read(PLAYER, source), read(ZOMBIE, source)], [0, 2, 0]);
    });
}

/// Blood Boil's sacrifice is a hit of the caster: a demon it leaves without a whole point dies, and one that could not
/// pay is skipped unless the caster has the stat.
#[test]
fn a_demon_pays_for_blood_boil_with_its_life() {
    const BLOOD_BOIL: i32 = 380;
    const TYPE: usize = 1;
    for (life, lethal, left) in [(100 << 8, 0, 50 << 8), (50 << 8, 0, 50 << 8), (50 << 8, 1, 0), ((50 << 8) + 200, 0, 0)] {
        let mut area = area(ESR);
        summon(&mut area, 742);
        let owner = (UNIT_PLAYER, area.st.units[PLAYER as usize].guid);
        let pet = &mut area.st.units[OTHER as usize];
        let guid = pet.guid;
        let ai = &mut pet.ai.as_mut().unwrap().ai;
        (ai.owner_ex_type, ai.owner_ex_guid) = owner;
        let lists = area.st.combat.summon.pets.entry(PLAYER).or_default();
        lists.resize_with(TYPE + 1, Default::default);
        lists[TYPE].pets.push(guid);
        let rules = area.st.combat.rules.as_mut().unwrap();
        let mut code = rules.skill_code.to_vec();
        let half = code.len() as i32;
        code.extend([7, 50, 0]);
        rules.skill_code = code.into();
        let row = &mut std::sync::Arc::make_mut(&mut rules.skills)[BLOOD_BOIL as usize];
        row.pettype = TYPE as _;
        row.calc = [half, half, half, -1, -1, -1, -1, -1, -1, -1];
        row.aurarangecalc = -1;
        area.with_ctx(|ctx| {
            ctx.um(PLAYER).set(529u32, lethal);
            ctx.um(OTHER).set(stat::MAXHP, 100 << 8);
            ctx.um(OTHER).set(stat::HITPOINTS, life);
            assert_eq!(ctx.demon_do(PLAYER, BLOOD_BOIL, 1, 160), left != life);
            assert_eq!((ctx.u(OTHER).stat(stat::HITPOINTS), ctx.mode_zero_death(OTHER)), (left, left == 0), "{life} {lethal}");
        });
    }
}

#[test]
fn a_charge_goes_on_through_the_monster_it_hit() {
    use super::warlock_weapon::MIRROR;
    for (profile, missiles) in [(VANILLA, 0), (ESR, 3)] {
        let mut area = area(profile);
        let rules = area.st.combat.rules.as_mut().unwrap();
        let mut row = rules.skills[MIRROR as usize];
        (row.srvmissile[1], row.calc[0]) = (1, row.calc[4]);
        std::sync::Arc::make_mut(&mut rules.skills)[MIRROR as usize] = row;
        area.with_ctx(|ctx| {
            ctx.charge_impact(ZOMBIE, PLAYER, MIRROR, 1, &row);
            assert!(ctx.st.combat.flights.is_empty(), "only monsters are passed through");
            ctx.charge_impact(PLAYER, ZOMBIE, MIRROR, 1, &row);
            assert_eq!(ctx.st.combat.flights.len(), missiles, "{profile}");
        });
    }
}

#[test]
fn a_paid_spell_fires_the_cast_event() {
    use super::warlock_weapon::MIRROR;
    const CAST: u32 = 10;
    const ATTACK: u32 = 7;
    const AURA: u32 = 0x20;
    for (unit, profile, mode, aura, fires) in [
        (PLAYER, VANILLA, CAST, false, false), (PLAYER, ESR, CAST, false, true), (PLAYER, ESR, CAST, true, false),
        (PLAYER, ESR, ATTACK, false, false),
        // A monster casts in mode 7 only.
        (ZOMBIE, ESR, 7, false, true), (ZOMBIE, ESR, 9, false, false), (ZOMBIE, ESR, CAST, false, false),
    ] {
        let mut area = area(profile);
        let rules = area.st.combat.rules.as_mut().unwrap();
        let row = &mut std::sync::Arc::make_mut(&mut rules.skills)[MIRROR as usize];
        row.flags |= if aura { AURA } else { 0 };
        area.with_ctx(|ctx| {
            ctx.um(unit).mode = mode;
            let event = skill_sor::UnitEvent { kind: 4, skill: 0, level: 1, func: 20, queue: 1, owner: 0 };
            ctx.st.combat.sorc.add_event(unit, event);
            ctx.st.combat.sorc.log.clear();
            ctx.skill_used_event(unit, MIRROR, true);
            let fired = ctx.st.combat.sorc.log.iter().any(|e| matches!(e, skill_sor::SorcEvent::UnitEvent { kind: 4, .. }));
            assert_eq!(fired, fires, "{profile} unit {unit} mode {mode}");
        });
    }
}

/// With Blood Magic a skill paid on release takes life, and still counts as a cast.
#[test]
fn life_can_pay_for_a_skill_on_release() {
    use super::warlock_weapon::MIRROR;
    const BLOOD_MANA: u32 = 114;
    for (blood, life, payable) in [(false, 1 << 20, false), (true, 1 << 20, true), (true, 1, false)] {
        let mut area = area(ESR);
        let rules = area.st.combat.rules.as_mut().unwrap();
        let row = &mut std::sync::Arc::make_mut(&mut rules.skills)[MIRROR as usize];
        (row.flags_hi, row.mana, row.manashift) = (row.flags_hi | 0x20, 10, 8);
        area.with_ctx(|ctx| {
            assert!(ctx.skill_row(MIRROR).use_mana_on_do());
            ctx.um(PLAYER).set(cstat::MANA, 0);
            ctx.um(PLAYER).set(stat::HITPOINTS, life);
            if blood {
                state(ctx, PLAYER, PLAYER, BLOOD_MANA);
            }
            assert_eq!(ctx.pays_on_release(PLAYER, MIRROR, 1), payable, "{blood} {life}");
        });
    }
}

/// A player in the middle of a Whirlwind from its own cell to the east.
fn whirling(profile: DataProfile) -> Area {
    use super::warlock_weapon::MIRROR;
    let mut area = area(profile);
    let rules = area.st.combat.rules.as_mut().unwrap();
    let row = &mut std::sync::Arc::make_mut(&mut rules.skills)[MIRROR as usize];
    (row.srvdofunc, row.mana, row.lvlmana) = (76, 0, 0);
    area.st.combat.current_skill.insert(PLAYER, MIRROR);
    area.st.combat.right_skill.insert(PLAYER, MIRROR);
    area.with_ctx(|ctx| {
        ctx.begin_player_combat_path(PLAYER);
        let at = ctx.u(PLAYER).pos;
        let spin = ctx.bskill_mut(PLAYER, MIRROR);
        spin.flags = skill_bar::sflag::MOVE;
        (spin.params[0], spin.params[1]) = (at.0 + 1, at.1);
        ctx.spin_started(PLAYER);
    });
    area
}

fn aim(at: (i32, i32)) -> [u8; 5] {
    let (x, y) = ((at.0 as u16).to_le_bytes(), (at.1 as u16).to_le_bytes());
    [0x0C, x[0], x[1], y[0], y[1]]
}

#[test]
fn a_held_whirlwind_goes_where_the_player_aims() {
    use super::warlock_weapon::MIRROR;
    for (profile, steers) in [(VANILLA, false), (ESR, true)] {
        let mut area = whirling(profile);
        let client = area.st.units[PLAYER as usize].client.unwrap();
        let at = area.st.units[PLAYER as usize].pos;
        let goal = (at.0, at.1 + 6);
        assert!(!area.whirlwind_command(client, &aim(goal)), "never goes on to start a new cast");
        area.with_ctx(|ctx| {
            let spin = ctx.bskill(PLAYER, MIRROR);
            assert_eq!((spin.params[0], spin.params[1]) == goal, steers, "{profile}");
        });
    }
}

#[test]
fn a_whirlwind_ends_soon_after_the_button_is_released() {
    use super::warlock_weapon::MIRROR;
    let mut area = whirling(ESR);
    let client = area.st.units[PLAYER as usize].client.unwrap();
    let at = area.st.units[PLAYER as usize].pos;
    let over = |area: &mut Area| area.with_ctx(|ctx| ctx.spin_over(PLAYER, MIRROR));
    area.st.frame += 5;
    assert!(!over(&mut area));
    area.whirlwind_command(client, &aim((at.0, at.1 + 6)));
    area.st.frame += 5;
    assert!(!over(&mut area), "the new aim holds it");
    area.st.frame += 1;
    assert!(over(&mut area));
}

#[test]
fn a_dying_player_stops_whirling() {
    use super::warlock_weapon::MIRROR;
    whirling(ESR).with_ctx(|ctx| {
        assert!(!ctx.spin_over(PLAYER, MIRROR));
        ctx.set_state(PLAYER, STATE_DEATH_DELAY, true);
        assert!(ctx.spin_over(PLAYER, MIRROR));
    });
}

#[test]
fn every_third_whirlwind_hit_counts_as_an_attack() {
    whirling(ESR).with_ctx(|ctx| {
        let start = ctx.u(PLAYER).stat(cstat::PIERCE_IDX);
        let counted = [(); 7].map(|()| {
            ctx.count_spin_hit(PLAYER);
            ctx.u(PLAYER).stat(cstat::PIERCE_IDX) - start
        });
        assert_eq!(counted, [0, 0, 0, 1, 1, 1, 2]);
    });
}

#[test]
fn whirlwind_hits_faster_with_attack_speed_down_to_six_frames() {
    let frames = |rate, ias| esr_whirlwind::hit_interval(7, 256, rate, ias);
    assert_eq!([frames(100, 0), frames(100, 50), frames(200, 0), frames(100, 500)], [11, 7, 7, 6]);
}

/// A zombie in the middle of a charge.
fn charging(profile: DataProfile) -> Area {
    use super::warlock_weapon::MIRROR;
    let mut area = area(profile);
    let rules = area.st.combat.rules.as_mut().unwrap();
    std::sync::Arc::make_mut(&mut rules.skills)[MIRROR as usize].srvdofunc = 67;
    area.st.combat.current_skill.insert(ZOMBIE, MIRROR);
    let params = [UNIT_PLAYER as i32, area.st.units[PLAYER as usize].guid as i32, 0, 7];
    area.st.combat.pal.skills.insert((ZOMBIE, MIRROR), skill_pal::SkillVars { flags: 0x1001, params });
    area
}

#[test]
fn a_charging_monster_passes_its_allies_and_never_runs_out_of_steps() {
    for (profile, charges) in [(VANILLA, false), (ESR, true)] {
        charging(profile).with_ctx(|ctx| {
            let path = ctx.um(ZOMBIE).path.dynamic.as_mut().unwrap();
            (path.dist, path.move_test_mask) = (3, 0x3401);
            let masks = ctx.begin_charge_step(ZOMBIE);
            let path = ctx.u(ZOMBIE).path.dynamic.as_ref().unwrap();
            assert_eq!((path.dist, path.move_test_mask), if charges { (77, 0x2C81) } else { (3, 0x3401) }, "{profile}");
            ctx.leave_charge_mask(ZOMBIE, masks);
            assert_eq!(ctx.u(ZOMBIE).path.dynamic.as_ref().unwrap().move_test_mask, 0x3401);
            assert_eq!(ctx.charge_reach(ZOMBIE, 0), if charges { -2 } else { 0 });
        });
    }
}

/// A Consume that ate Baal: his bonus is on the list.
fn eaten_baal(area: &mut Area, state: u32) {
    let rules = area.st.combat.rules.as_mut().unwrap();
    std::sync::Arc::make_mut(&mut rules.skills)[skill_demons::CONSUME as usize].aurastate = state as i32;
    area.with_ctx(|ctx| {
        let end = ctx.now() as i32 + 3;
        let mut list = crate::monster::states::StatList::new(2, end, UNIT_PLAYER, ctx.u(PLAYER).guid);
        list.state = state;
        list.set_stat(528, 1, 0);
        ctx.um(PLAYER).states.attach(list);
        ctx.set_state(PLAYER, state, true);
    });
}

#[test]
fn consume_lasts_with_the_book_of_the_demon_eaten() {
    const STATE: u32 = 90;
    for (book, lasts) in [(None, false), (Some(523u32), false), (Some(527), true)] {
        let mut area = area(ESR);
        eaten_baal(&mut area, STATE);
        if let Some(stat) = book {
            area.st.units[PLAYER as usize].set(stat, 1);
        }
        let now = area.st.frame as i32;
        area.with_ctx(|ctx| {
            ctx.esr_player_frame();
            let list = ctx.u(PLAYER).states.by_state(STATE).unwrap();
            let left = ctx.u(PLAYER).states.lists[list].timeout - now;
            assert_eq!(left, if lasts { 25 } else { 0 }, "{book:?}");
        });
    }
}

#[test]
fn stances_go_round_while_the_ascendancy_lasts() {
    const STANCE: u32 = 689;
    let mut area = area(ESR);
    area.with_ctx(|ctx| {
        assert_eq!(ctx.next_stance(PLAYER), None, "no ascendancy, no stance");
        let mut list = crate::monster::states::StatList::new(0, 0, UNIT_PLAYER, 1);
        list.set_stat(STANCE, 1, 0);
        ctx.um(PLAYER).states.attach(list);
        assert_eq!([(); 4].map(|()| ctx.next_stance(PLAYER)), [Some(2), Some(3), Some(1), Some(2)]);
        ctx.um(PLAYER).states.lists.clear();
        ctx.esr_player_frame();
        assert_eq!(ctx.u(PLAYER).stat(STANCE), 0);
    });
}

#[test]
fn a_bound_demon_takes_a_summons_stats_and_keeps_what_affixes_added() {
    const BIND_STATE: u32 = 91;
    let mut area = area(ESR);
    let rules = area.st.combat.rules.as_mut().unwrap();
    std::sync::Arc::make_mut(&mut rules.skills)[skill_bind::BIND as usize].aurastate = BIND_STATE as i32;
    let mut shared = area.st.class_rules(ZOMBIE).clone();
    let fire = shared.class.resists[2][0];
    shared.class.id = 1433;
    shared.class.flags[0] |= 1 << crate::monster::tables::flag::NO_RATIO;
    (shared.class.min_hp, shared.class.max_hp) = ([3000; 3], [3000; 3]);
    shared.class.resists[2] = [fire + 40; 3];
    shared.class.mdt[0] = 0;
    area.st.classes.push(shared);
    area.with_ctx(|ctx| {
        ctx.um(PLAYER).set(stat::LEVEL, 5);
        ctx.um(ZOMBIE).set(stat::LEVEL, 30);
        ctx.um(ZOMBIE).set(39u32, i32::from(fire) + 25);
        assert!(!ctx.scaled_demon(ZOMBIE));
        ctx.rebase_demon(PLAYER, ZOMBIE, true);
        let zombie = ctx.u(ZOMBIE);
        assert_eq!([zombie.stat(stat::MAXHP), zombie.stat(39)], [3000 << 8, i32::from(fire) + 65]);
        ctx.set_state(ZOMBIE, BIND_STATE, true);
        assert!(ctx.scaled_demon(ZOMBIE));
        assert_eq!(ctx.stat_rules(ZOMBIE).class.id, 1433);
        assert_ne!(ctx.stat_rules(OTHER).class.id, 1433);
    });
}

/// A shadow warrior waits for its cooldowns, as a player does.
#[test]
fn a_shadow_warrior_waits_for_its_cooldowns() {
    use super::warlock_weapon::{CLEAVE, ECHO, MIRROR};
    for (profile, waits) in [(VANILLA, false), (ESR, true)] {
        let mut area = area(profile);
        for rules in std::iter::once(&mut area.st.rules) {
            rules.ai.ai = 105;
        }
        let rows = std::sync::Arc::make_mut(&mut area.st.combat.rules.as_mut().unwrap().skills);
        // MIRROR has both delays of 2 frames, CLEAVE its own, ECHO none.
        let two = rows[ECHO as usize].calc[4];
        (rows[MIRROR as usize].global_delay, rows[MIRROR as usize].delay) = (two, two);
        rows[CLEAVE as usize].delay = two;
        area.with_ctx(|ctx| {
            assert!(ctx.shadow_may_use(ZOMBIE, MIRROR));
            let row = ctx.skill_row(MIRROR);
            ctx.start_shadow_delays(ZOMBIE, MIRROR, 1, &row);
            assert_eq!(ctx.shadow_may_use(ZOMBIE, MIRROR), !waits, "{profile}");
            assert_eq!(ctx.shadow_may_use(ZOMBIE, CLEAVE), !waits, "the shared delay");
            assert!(ctx.shadow_may_use(ZOMBIE, ECHO), "a skill without a delay");
            assert!(ctx.shadow_may_use(OTHER, MIRROR));
            ctx.st.frame += 2;
            assert!(ctx.shadow_may_use(ZOMBIE, MIRROR));
        });
    }
}

/// A second application that changes the values of a state sends it again.
#[test]
fn a_state_with_new_values_is_sent_again() {
    const STATE: u32 = 30;
    crate::rules::use_esr_settings();
    let mut area = area(ESR);
    area.st.rules.states.stats[stat::STRENGTH as usize].bits = 16;
    area.with_ctx(|ctx| {
        let mut row = ctx.skill_row(0);
        row.aurastat = [-1; 6];
        row.aurastat[0] = stat::STRENGTH as _;
        row.aurastatcalc[0] = ctx.skill_row(super::warlock_weapon::ECHO).calc[4];
        let index = ctx.temp_list(PLAYER, 0);
        ctx.um(PLAYER).states.lists[index].state = STATE;
        ctx.set_state(PLAYER, STATE, true);
        for again in [true, false] {
            ctx.um(PLAYER).states.clear_changes();
            ctx.aura_stats_into(PLAYER, PLAYER, index, 0, 1, &row);
            assert_eq!(ctx.u(PLAYER).states.has_changes(), again, "only new values");
        }
    });
}

#[test]
fn hits_and_spells_of_a_crossbow_skill_deal_more_damage() {
    const CROSSBOW: i32 = 35;
    const BONUS: u32 = 515;
    const COOLDOWN: i32 = 60;
    crate::rules::use_esr_settings();
    let mut area = area(ESR);
    let weapon = Equipped {
        guid: 1, quality: 2, broken: false, disabled: false, stats: Default::default(),
        profile: WeaponProfile { types: vec![CROSSBOW], ..Default::default() },
    };
    area.st.combat.arms.insert(PLAYER, Arms { weapon: Some(weapon), ..Default::default() });
    area.st.units[PLAYER as usize].set(BONUS, 50);
    area.with_ctx(|ctx| {
        let raised = |ctx: &Ctx<'_>| {
            let mut hit = Damage { phys: 100, dmg_total: 100, ..Default::default() };
            ctx.raise_crossbow_hit(PLAYER, &mut hit);
            (hit.phys, hit.dmg_total)
        };
        ctx.st.combat.begin_cast(PLAYER);
        assert_eq!(raised(ctx), (100, 100), "another skill");
        assert!(ctx.fire_bolt(PLAYER, COOLDOWN));
        assert_eq!(raised(ctx), (250, 250), "100% and the stat");
        // A spell of the hit counts, the one of being struck and an aura do not.
        let spell = |ctx: &mut Ctx<'_>| ctx.as_own_cast(PLAYER, |ctx| {
            ctx.mark_crossbow_proc(PLAYER);
            raised(ctx).0
        });
        assert_eq!(ctx.with_crossbow_proc(PLAYER, spell), 250);
        assert_eq!((spell(ctx), raised(ctx).0), (100, 250));
        // The same use costs no second bolt.
        ctx.fire_bolt(PLAYER, COOLDOWN);
        assert_eq!(ctx.st.combat.crossbows.bolts[&PLAYER].ready, 2);
        for _ in 0..3 {
            ctx.st.combat.begin_cast(PLAYER);
            ctx.fire_bolt(PLAYER, COOLDOWN);
        }
        assert_eq!(ctx.st.combat.crossbows.bolts[&PLAYER].ready, 0);
        let mut anim = AnimState::init(AnimRecord { frames: 19, ..AnimRecord::default_record() }, 256);
        ctx.crossbow_timing(PLAYER, pmode::ATTACK1, 0, &mut anim);
        assert_eq!((19 * 256 + anim.speed - 1) / anim.speed, 6, "five frames and the one that ends it");
    });
    assert_eq!(area.st.reload_crossbows().len(), 0, "no client, nothing to send");
}

/// Damage stops at the largest value instead of turning negative (damage-overflow-fix).
#[test]
fn damage_does_not_wrap_past_the_limit() {
    use crate::monster::defense::{apply_defensive_reduction, stat::FIRERESIST};
    const HUGE: i32 = 1_500_000_000;
    for (profile, total, resisted) in [(VANILLA, HUGE.wrapping_mul(2), (HUGE / 100).wrapping_mul(200)), (ESR, i32::MAX, i32::MAX)] {
        area(profile).with_ctx(|ctx| {
            let mut hit = Damage { phys: HUGE, fire: HUGE, result_flags: 1, ..Default::default() };
            apply_defensive_reduction(ctx, PLAYER, ZOMBIE, &mut hit);
            assert_eq!(hit.dmg_total, total, "{profile}");
            ctx.um(ZOMBIE).set(FIRERESIST, -100);
            let mut hit = Damage { fire: HUGE, result_flags: 1, ..Default::default() };
            apply_defensive_reduction(ctx, PLAYER, ZOMBIE, &mut hit);
            assert_eq!(hit.fire, resisted, "{profile}");
        });
    }
}

/// A skill that freezes stops a monster only until the state ends (engine-stability).
#[test]
fn a_monster_frozen_by_a_skill_thinks_again() {
    use crate::monster::live::EVENT_AI_THINK;
    for (profile, thinks) in [(VANILLA, false), (ESR, true)] {
        area(profile).with_ctx(|ctx| {
            state(ctx, PLAYER, ZOMBIE, 1);
            ctx.remove_kind(ZOMBIE, EVENT_AI_THINK);
            let list = ctx.u(ZOMBIE).states.lists.iter().position(|l| l.state == 1).unwrap();
            let list = ctx.u(ZOMBIE).states.lists[list].clone();
            ctx.run_expire(ZOMBIE, &list);
            assert!(!ctx.u(ZOMBIE).state(1));
            assert_eq!(ctx.timers.pending(TimerFamily::Monster, ZOMBIE, EVENT_AI_THINK) > 0, thinks, "{profile}");
        });
    }
}

/// A flag of the hit lets its elements leech too, up to the life the target has left.
#[test]
fn a_hit_can_leech_from_its_elements() {
    let mut area = area(ESR);
    area.st.rules.class.drain = [100; 3];
    area.with_ctx(|ctx| {
        for (hit_flags, fire, healed) in [(0, 40 << 8, 10 << 8), (0x40, 40 << 8, 50 << 8), (0x40, 400 << 8, 100 << 8)] {
            ctx.um(ZOMBIE).set(stat::HITPOINTS, 100 << 8);
            ctx.um(PLAYER).set(stat::HITPOINTS, 1 << 8);
            let mut hit = Damage { phys: 10 << 8, fire, hit_flags, life_leech: 100, ..Default::default() };
            ctx.apply_life_and_mana_leech(ZOMBIE, PLAYER, &mut hit);
            assert_eq!(ctx.u(PLAYER).stat(stat::HITPOINTS) - (1 << 8), healed, "{hit_flags} {fire}");
        }
    });
}

/// Life near the largest number must not wrap below zero when it is healed (monster-life-cap).
#[test]
fn healing_a_huge_life_stops_at_its_maximum() {
    area(ESR).with_ctx(|ctx| {
        ctx.um(ZOMBIE).set(stat::MAXHP, i32::MAX);
        ctx.um(ZOMBIE).set(stat::HITPOINTS, i32::MAX - 100);
        ctx.apply_healing(ZOMBIE, 1000);
        assert_eq!(ctx.u(ZOMBIE).stat(stat::HITPOINTS), i32::MAX);
    });
}

#[test]
fn an_invincible_owner_pays_nothing_for_its_golem() {
    use super::warlock_weapon::MIRROR;
    for (profile, lost) in [(VANILLA, 10 << 8), (ESR, 0)] {
        let mut area = area(profile);
        area.st.rules.class.skills[0] = MIRROR as i16;
        std::sync::Arc::make_mut(&mut area.st.combat.rules.as_mut().unwrap().skills)[MIRROR as usize].param[3] = 50;
        area.with_ctx(|ctx| {
            state(ctx, PLAYER, PLAYER, 679);
            ctx.assign_minion_owner(OTHER, Some(PLAYER), false, false);
            let mut damage = Damage { dmg_total: 20 << 8, ..Default::default() };
            assert_eq!(ctx.blood_golem_share_damage(OTHER, Some(&mut damage)), 1);
            assert_eq!(LIFE - ctx.u(PLAYER).stat(stat::HITPOINTS), lost, "{profile}");
            assert_eq!(damage.dmg_total, 10 << 8, "the golem is relieved all the same");
        });
    }
}

/// calc4 is the number of newer chains that ends a chain (miasma-chains-cap).
#[test]
fn a_new_miasma_chain_ends_the_oldest() {
    use super::warlock_weapon::{ECHO, MIRROR};
    for (profile, alive) in [(VANILLA, [true, true, true]), (ESR, [false, true, true])] {
        let mut area = area(profile);
        let rows = std::sync::Arc::make_mut(&mut area.st.combat.rules.as_mut().unwrap().skills);
        rows[MIRROR as usize].calc[3] = rows[ECHO as usize].calc[4];
        area.with_ctx(|ctx| {
            let mut row = ctx.missile_row(1).unwrap();
            row.srv_do_func = 45;
            let tick = |ctx: &mut Ctx<'_>, guid: u32| {
                let mut flight = ctx.st.combat.flights[&guid].clone();
                ctx.miasma_step(guid, &mut flight, &row);
            };
            let chains = [0; 3].map(|_| {
                let args = skill_sor::missile_args(1, MIRROR, 1, None, (110, 100));
                let guid = ctx.creating_missile(PLAYER, &args).unwrap();
                tick(ctx, guid);
                guid
            });
            chains.iter().for_each(|&guid| if ctx.st.combat.flights.contains_key(&guid) { tick(ctx, guid) });
            assert_eq!(chains.map(|guid| ctx.st.combat.flights.contains_key(&guid)), alive, "{profile}");
        });
    }
}

const LEFT_AURA: i32 = 3;
const RIGHT_AURA: i32 = 4;
const AURA_STATES: [u32; 2] = [110, 111];

/// The player has two auras of level 3 and holds `left` and `right`.
fn with_auras(profile: DataProfile, left: i32, right: i32) -> Area {
    const AURA: u8 = 0x20;
    let mut area = area(profile);
    let rules = area.st.combat.rules.as_mut().unwrap();
    for (skill, state) in [LEFT_AURA, RIGHT_AURA].into_iter().zip(AURA_STATES) {
        let row = &mut std::sync::Arc::make_mut(&mut rules.skills)[skill as usize];
        (row.flags, row.aurastate, row.auratargetstate, row.srvdofunc) = (AURA.into(), state as i32, state as i32, 65);
    }
    area.st.combat.skill_levels.insert(PLAYER, [(LEFT_AURA, 3), (RIGHT_AURA, 3)].into());
    area.st.combat.left_skill.insert(PLAYER, left);
    area.st.combat.right_skill.insert(PLAYER, right);
    area.with_ctx(|ctx| {
        ctx.select_right_aura(PLAYER, None, right);
        ctx.select_left_aura(PLAYER);
    });
    area
}

fn aura_states(ctx: &Ctx<'_>) -> [bool; 2] {
    AURA_STATES.map(|state| ctx.u(PLAYER).state(state))
}

#[test]
fn an_aura_on_the_left_button_runs_beside_the_right_one() {
    for (profile, left) in [(VANILLA, false), (ESR, true)] {
        with_auras(profile, LEFT_AURA, RIGHT_AURA).with_ctx(|ctx| {
            assert_eq!(aura_states(ctx), [left, true], "{profile}");
            ctx.st.combat.right_skill.insert(PLAYER, 0);
            ctx.select_right_aura(PLAYER, Some(RIGHT_AURA), 0);
            assert_eq!(aura_states(ctx), [left, false], "{profile}");
            assert!(!ctx.select_left_aura(PLAYER), "the same aura runs on");
            ctx.st.combat.left_skill.insert(PLAYER, 0);
            assert_eq!(ctx.select_left_aura(PLAYER), left);
            assert_eq!(aura_states(ctx), [false; 2], "{profile}");
        });
    }
}

#[test]
fn the_left_aura_reads_its_level_and_button_at_every_tick() {
    with_auras(ESR, LEFT_AURA, 0).with_ctx(|ctx| {
        let tick = |ctx: &mut Ctx<'_>| {
            ctx.periodic_skills_callback(PLAYER, esr_left_aura::LEFT_TIMER, 0);
            ctx.st.combat.left_aura.get(&PLAYER).copied()
        };
        ctx.st.combat.skill_levels.get_mut(&PLAYER).unwrap().insert(LEFT_AURA, 2);
        assert_eq!(tick(ctx), Some((LEFT_AURA, 2)));
        ctx.st.combat.skill_levels.get_mut(&PLAYER).unwrap().insert(LEFT_AURA, 0);
        assert_eq!(tick(ctx), Some((LEFT_AURA, 2)), "a skill without a level keeps the last one");
        ctx.st.combat.left_skill.insert(PLAYER, 0);
        assert_eq!(tick(ctx), None);
        assert_eq!(aura_states(ctx), [false; 2]);
    });
    with_auras(ESR, LEFT_AURA, 0).with_ctx(|ctx| {
        ctx.um(PLAYER).mode = pmode::DEAD;
        ctx.periodic_skills_callback(PLAYER, esr_left_aura::LEFT_TIMER, 0);
        assert_eq!(ctx.st.combat.left_aura.get(&PLAYER), None, "death ends it");
    });
}

#[test]
fn the_same_aura_on_both_buttons_emanates_once() {
    with_auras(ESR, LEFT_AURA, LEFT_AURA).with_ctx(|ctx| {
        let pulses = |ctx: &mut Ctx<'_>, timer| {
            let before = ctx.st.combat.pal.log.len();
            ctx.periodic_skills_callback(PLAYER, timer, 0);
            ctx.st.combat.pal.log.len() > before
        };
        assert_eq!((pulses(ctx, -1), pulses(ctx, esr_left_aura::LEFT_TIMER)), (true, false));
        ctx.st.combat.right_skill.insert(PLAYER, 0);
        ctx.select_right_aura(PLAYER, Some(LEFT_AURA), 0);
        assert!(aura_states(ctx)[0], "the left button still holds the state");
        assert!(pulses(ctx, esr_left_aura::LEFT_TIMER));
    });
}

#[test]
fn an_aura_that_items_put_back_never_stopped() {
    with_auras(ESR, 0, RIGHT_AURA).with_ctx(|ctx| {
        assert!(ctx.right_aura_survived_items(PLAYER, Some(RIGHT_AURA)));
        assert!(!ctx.right_aura_survived_items(PLAYER, Some(LEFT_AURA)));
        ctx.st.combat.right_skill.insert(PLAYER, 0);
        assert!(!ctx.right_aura_survived_items(PLAYER, Some(RIGHT_AURA)), "its item is gone");
    });
}

#[test]
fn a_stronger_copy_of_an_aura_keeps_the_bonuses() {
    // A bonus of the aura, one of its passives and one that only a rebuild takes away.
    const BONUS: u32 = 25;
    const PASSIVE: u32 = 2;
    const KEPT: u32 = 3;
    for (profile, kept) in [(VANILLA, 0), (ESR, 7)] {
        let mut area = area(profile);
        let rules = area.st.combat.rules.as_mut().unwrap();
        std::sync::Arc::make_mut(&mut rules.skills)[LEFT_AURA as usize].passivestat[0] = PASSIVE as _;
        area.with_ctx(|ctx| {
            let mut apply = |ctx: &mut Ctx<'_>, caster, level| {
                let mut arg = aura::AuraArg { skill: LEFT_AURA, level, delay: 100, state: 25, in_place: profile == ESR, ..Default::default() };
                (arg.stats[0], arg.calcs[0]) = (BONUS as i32, 10 * level);
                ctx.apply_aura_state_to_target(caster, PLAYER, &mut arg).then(|| {
                    let list = &ctx.u(PLAYER).states.lists[arg.list.unwrap()];
                    (list.skill_level, list.owner_guid == ctx.u(PLAYER).guid && caster == PLAYER, [BONUS, PASSIVE, KEPT].map(|s| list.base(s)))
                })
            };
            apply(ctx, PLAYER, 1).unwrap();
            let index = ctx.u(PLAYER).states.by_state(25).unwrap();
            for stat in [PASSIVE, KEPT] {
                ctx.um(PLAYER).states.lists[index].set_stat(stat, 7, 0);
            }
            assert_eq!(apply(ctx, PLAYER, 2), Some((2, true, [20, kept, kept])), "{profile}: the passives stay with their owner");
            assert_eq!(apply(ctx, ZOMBIE, 3), Some((3, false, [30, 0, kept])), "{profile}");
            assert_eq!(apply(ctx, PLAYER, 2), None, "a lower level is refused");
        });
    }
}

/// Fly one missile of the player's from `from` to `to`.
fn launch(ctx: &mut Ctx<'_>, missile: i32, from: (i32, i32), to: (i32, i32)) -> u32 {
    let args = skill_sor::missile_args(missile, 0, 1, Some(from), to);
    ctx.creating_missile(PLAYER, &args).unwrap()
}

/// The skill row of Mirrored Blades, for a test to change. Its `calc[7]` answers 16.
fn plain_skill(area: &mut Area) -> &mut SkillRow {
    let rules = area.st.combat.rules.as_mut().unwrap();
    let row = &mut std::sync::Arc::make_mut(&mut rules.skills)[super::warlock_weapon::MIRROR as usize];
    row.aurastat = [-1; 6];
    row.passivestat = [-1; 5];
    row
}

#[test]
fn monsters_take_the_level_of_their_area_in_normal_too() {
    use crate::monster::live::expansion_area_level;
    for (profile, level) in [(VANILLA, None), (ESR, Some(40))] {
        let mut area = area(profile);
        area.st.rules.expansion = true;
        area.st.combat.rules.as_mut().unwrap().sorc.level_mon_lvl = vec![[[0; 3]; 2], [[1, 2, 3], [40, 50, 60]]];
        let mut rules = area.st.rules.clone();
        assert_eq!(expansion_area_level(&area.st, &rules, Some(1)), level, "{profile}");
        rules.class.flags[0] = 0xFF;
        assert_eq!(expansion_area_level(&area.st, &rules, Some(1)), None, "a boss keeps its own");
    }
}

#[test]
fn a_summon_gets_no_defense_or_accuracy_from_its_level() {
    for (profile, gain) in [(VANILLA, [7, 9]), (ESR, [0, 0])] {
        let mut area = area(profile);
        summon(&mut area, 0);
        area.st.rules.monlvl = vec![crate::monster::tables::MonLvl { ac: [7; 6], th: [9; 6], ..Default::default() }; 4];
        area.with_ctx(|ctx| {
            let read = |ctx: &Ctx<'_>| [stat::ARMORCLASS, stat::TOHIT, stat::LEVEL].map(|id| ctx.u(OTHER).stat(id));
            let before = read(ctx);
            assert!(ctx.set_summon_base_stats(PLAYER, OTHER, 2, 0));
            let after = read(ctx);
            assert_eq!([after[0] - before[0], after[1] - before[1], after[2]], [gain[0], gain[1], 2], "{profile}");
        });
    }
}

#[test]
fn multiple_shots_side_arrows_can_hit_at_once() {
    use super::warlock_weapon::MIRROR;
    for (profile, wait) in [(VANILLA, 16), (ESR, 0)] {
        let mut area = area(profile);
        let row = plain_skill(&mut area);
        row.srvmissile = [-1, 0, -1, -1];
        (row.calc[0], row.calc[1], row.calc[2]) = (row.calc[7], row.calc[7], -1);
        area.with_ctx(|ctx| assert!(ctx.dispatch_srvdofunc(PLAYER, MIRROR, 1, 8)));
        let waits: Vec<_> = area.st.combat.flights.values().map(|flight| flight.remaining - flight.activation).collect();
        assert_eq!(waits, vec![wait; 16], "{profile}");
    }
}

/// `CollisionOverlap`: a missile that starts on a monster hits it before it flies away.
#[test]
fn a_missile_hits_the_monster_it_starts_on() {
    for (profile, overlap, struck) in [(VANILLA, true, false), (ESR, false, false), (ESR, true, true)] {
        let mut area = area(profile);
        area.st.combat.rules.as_mut().unwrap().missiles[0].collision_overlap = overlap;
        area.with_ctx(|ctx| {
            let at = ctx.u(ZOMBIE).pos;
            let guid = launch(ctx, 0, at, (at.0, at.1 - 20));
            let flight = ctx.st.combat.flights[&guid].clone();
            let row = ctx.missile_row(0).unwrap();
            ctx.hit_at_start(guid, &flight, &row);
            let hits = ctx.st.events.iter().filter(|event| matches!(event, Event::Hit { victim: ZOMBIE, .. })).count();
            assert_eq!(hits == 1, struck, "{profile} {overlap}");
        });
    }
}

#[test]
fn a_missile_without_a_target_flies_ahead() {
    for (profile, ahead) in [(VANILLA, None), (ESR, Some((0, 1)))] {
        let mut area = area(profile);
        let player = &mut area.st.units[PLAYER as usize];
        let at = player.pos;
        player.direction = crate::monster::live::direction_to(at, (at.0, at.1 + 1));
        area.st.combat.sorc.cursor.remove(&PLAYER);
        let aim = area.with_ctx(|ctx| ctx.missile_aim(PLAYER));
        assert_eq!(aim, ahead.map_or((0, 0), |step| (at.0 + step.0, at.1 + step.1)), "{profile}");
    }
}

#[test]
fn a_skills_missile_carries_the_weapons_stun() {
    let stat = |id| if id == cstat::STUNLENGTH { 20 } else { 0 };
    for (esr, stun) in [(false, 0), (true, 20)] {
        let skill = Some(SkillDamage { esr, src: 128, ..Default::default() });
        let owner = Owner { stat: &stat, class: 0, weapon: None, other: None, bonus: [0; 3], skill, merc: false };
        let row = MissileRow { native: true, ..Default::default() };
        let damage = evaluate_missile_formula_with(&row, 1, &owner, &mut Seed::from_words(1, 2), None, None, None);
        assert_eq!(damage.stun_len, stun);
    }
}

#[test]
fn a_guided_arrow_outlives_its_archer() {
    for (profile, flies) in [(VANILLA, false), (ESR, true)] {
        area(profile).with_ctx(|ctx| {
            let guid = launch(ctx, 0, (100, 100), (110, 100));
            let row = ctx.missile_row(0).unwrap();
            ctx.guided_missile(guid, &row);
            assert!(ctx.st.combat.flights.contains_key(&guid), "its archer lives");
            ctx.um(PLAYER).mode = pmode::DEATH;
            ctx.guided_missile(guid, &row);
            assert_eq!(ctx.st.combat.flights.contains_key(&guid), flies, "{profile}");
        });
    }
}

#[test]
fn an_empty_energy_shield_waits_for_new_mana() {
    for (profile, stays) in [(VANILLA, false), (ESR, true)] {
        shield_area(profile).with_ctx(|ctx| {
            let event = shielded(ctx, 160);
            let mut damage = Damage { phys: 1000, dmg_total: 1000, ..Default::default() };
            assert_eq!(ctx.sor_aura_mana_absorb(PLAYER, Other::Unit(ZOMBIE), Some(&mut damage), event), 1);
            assert_eq!((ctx.u(PLAYER).stat(cstat::MANA), ctx.u(PLAYER).state(26)), (0, stays), "{profile}");
        });
    }
}

/// An aura that costs all the mana there is, or nothing with none left, still gives its passive stats.
#[test]
fn an_aura_at_its_exact_cost_gives_its_passive_stats() {
    use super::warlock_weapon::MIRROR;
    const PASSIVE: u32 = 2;
    for (profile, spare, value) in [(VANILLA, 0, 0), (VANILLA, 1, 16), (ESR, 0, 16), (ESR, -1, 0)] {
        let mut area = area(profile);
        let row = plain_skill(&mut area);
        (row.srvdofunc, row.aurastate, row.auratargetstate) = (65, 25, -1);
        (row.passivestat[0], row.passivecalc[0]) = (PASSIVE as _, row.calc[7]);
        let cost = skills::mana_cost(row, 1);
        area.with_ctx(|ctx| {
            ctx.um(PLAYER).set(cstat::MANA, cost + spare);
            assert!(ctx.dispatch_srvdofunc(PLAYER, MIRROR, 1, 65));
            let index = ctx.u(PLAYER).states.by_state(25).unwrap();
            assert_eq!(ctx.u(PLAYER).states.lists[index].base(PASSIVE), value, "{profile} {spare}");
        });
    }
}

/// ESR's undead that rise again wait the seventh AI value, not ten times the first.
#[test]
fn a_corpse_rises_after_its_own_time() {
    let mut rules = area(ESR).st.rules.clone();
    rules.ai.aip[0] = [3, 4, 5];
    rules.ai.aip[6] = [50, 60, 70];
    for (difficulty, vanilla, esr) in [(0, 30, 50), (2, 50, 70)] {
        rules.difficulty = difficulty;
        assert_eq!([false, true].map(|mode| umod::revive_wait(&rules, mode)), [vanilla, esr]);
    }
}

#[test]
fn a_rising_monster_can_be_hit() {
    use crate::monster::live::ai_view::unit_flags;
    const TARGET_BITS: u32 = 2 | 4 | 8;
    for (profile, bits) in [(VANILLA, 0), (ESR, TARGET_BITS)] {
        area(profile).with_ctx(|ctx| {
            assert!(ctx.self_resurrect_start(ZOMBIE));
            assert_eq!(unit_flags(ctx, ZOMBIE) & TARGET_BITS, bits, "{profile}");
        });
    }
}
