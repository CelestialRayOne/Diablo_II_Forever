//! ESR's plugin rules through the live combat code, each beside the vanilla behaviour it replaces.

use super::warlock_weapon::{field, synthetic};
use super::*;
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
