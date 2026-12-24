//! The damage bonus a skill gives the missiles it creates, and ESR's extensions of it.

use super::warlock_weapon::{field, synthetic};
use super::*;
use d2_tables::DataProfile;

const CALC1: i32 = 3;
const CALC5: i32 = 40;
const FIRST: i32 = 600;
const ARROW: i32 = 0;
const FROM_PARENT: usize = 3;

/// One skill per do function, from `FIRST`, with `calc1` = 3 and `calc5` = 40.
fn area(profile: DataProfile, funcs: &[i32]) -> Area {
    let mut rules = synthetic();
    let mut code = rules.skill_code.to_vec();
    let mut constant = |v: i16| {
        let offset = code.len() as i32;
        code.push(8);
        code.extend(v.to_le_bytes());
        code.push(0);
        offset
    };
    let (calc1, calc5) = (constant(CALC1 as i16), constant(CALC5 as i16));
    let blank = SkillRow { srvstfunc: 0, srvdofunc: 0, srvmissile: [-1; 4], calc: [-1; 10], ..rules.skills[0] };
    let mut skills = rules.skills.to_vec();
    skills.resize(FIRST as usize, blank);
    for &func in funcs {
        let mut row = SkillRow { srvdofunc: func, ..blank };
        row.srvmissile[1] = ARROW;
        row.calc[0] = calc1;
        row.calc[4] = calc5;
        skills.push(row);
    }
    rules.skills = skills.into();
    rules.skill_code = code.into();
    // Its damage comes from the missile that spawns it.
    let child = MissileRow { src_damage: 0, src_miss_dmg: 128, ..rules.missiles[0] };
    rules.missiles.push(child);
    let mut area = field(rules, &[(104, 100)]);
    area.st.rules.runtime_profile = crate::RuntimeProfile::from_data_profile(profile);
    area.st.units[0].target = Some(1);
    area
}

/// The damage percent of every missile in flight, in creation order.
fn bonuses(area: &Area) -> Vec<i32> {
    area.st.combat.flights.values().map(|f| f.stat(cstat::DAMAGEPERCENT)).collect()
}

fn cast(profile: DataProfile, func: i32) -> Area {
    let mut area = area(profile, &[func]);
    area.with_ctx(|ctx| ctx.dispatch_srvdofunc(0, FIRST, 1, func));
    area
}

fn child(area: &mut Area, parent: u32, missile: usize, skill: i32) -> i32 {
    area.st.combat.source_missile = Some(parent);
    let args = MissileArgs { id: missile, skill, level: 1, origin: Some((100, 100)), aim: (104, 100), activate: None, flag2: false, quantity: -1, velocity: None, frames: None, sub_loop: None };
    let guid = area.with_ctx(|ctx| ctx.creating_missile(0, &args)).unwrap();
    area.st.combat.source_missile = None;
    area.st.combat.flights[&guid].stat(cstat::DAMAGEPERCENT)
}

#[test]
fn multiple_shot_adds_calc5_under_every_d2r_rule_set() {
    for profile in [DataProfile::D2r34Vanilla, DataProfile::D2rLoader] {
        assert_eq!(bonuses(&cast(profile, 8)), [CALC5; CALC1 as usize], "{profile}");
    }
}

#[test]
fn guided_arrow_takes_its_bonus_from_calc5_only_in_esr() {
    assert_eq!(bonuses(&cast(DataProfile::D2r34Vanilla, 10)), [CALC1]);
    assert_eq!(bonuses(&cast(DataProfile::D2rLoader, 10)), [CALC5]);
}

#[test]
fn added_functions_run_the_original_with_a_bonus() {
    for (func, count) in [(173, CALC1 as usize), (174, 1), (175, 1), (17, CALC1 as usize)] {
        assert_eq!(bonuses(&cast(DataProfile::D2rLoader, func)), vec![CALC5; count], "function {func}");
    }
    for (func, count) in [(11, CALC1 as usize), (28, 1), (26, 1)] {
        assert_eq!(bonuses(&cast(DataProfile::D2rLoader, func)), vec![0; count], "function {func}");
    }
    assert_eq!(bonuses(&cast(DataProfile::D2r34Vanilla, 17)), [0; CALC1 as usize]);
    for func in [173, 174, 175] {
        let area = cast(DataProfile::D2r34Vanilla, func);
        assert!(bonuses(&area).is_empty() && area.st.events.iter().any(|e| matches!(e, Event::Unported { .. })), "function {func}");
    }
}

#[test]
fn srvmissile_gets_the_bonus_of_the_function_that_ran() {
    let fired = |profile, func, replaced| {
        let mut area = area(profile, &[func]);
        let args = MissileArgs { id: 0, skill: FIRST, level: 1, origin: None, aim: (104, 100), activate: None, flag2: false, quantity: -1, velocity: None, frames: None, sub_loop: None };
        area.with_ctx(|ctx| ctx.create_srvmissile(0, FIRST, 1, func, replaced, &args));
        bonuses(&area)[0]
    };
    for func in [8, 10, 17, 43, 48, 173, 174, 175] {
        assert_eq!(fired(DataProfile::D2rLoader, func, false), CALC5, "function {func}");
        assert_eq!(fired(DataProfile::D2r34Vanilla, func, false), 0, "function {func}");
    }
    assert_eq!(fired(DataProfile::D2rLoader, 28, false), 0);
    assert_eq!((fired(DataProfile::D2rLoader, 173, true), fired(DataProfile::D2rLoader, 8, true)), (0, CALC5));
}

#[test]
fn spawned_missiles_inherit_the_bonus_down_the_chain() {
    for (profile, inherited) in [(DataProfile::D2rLoader, CALC5), (DataProfile::D2r34Vanilla, 0)] {
        let mut area = area(profile, &[8, 11]);
        area.with_ctx(|ctx| ctx.dispatch_srvdofunc(0, FIRST, 1, 8));
        let parent = *area.st.combat.flights.keys().next().unwrap();
        assert_eq!(child(&mut area, parent, 0, FIRST), inherited, "{profile}");
        let first = area.st.combat.missile_counter;
        assert_eq!(child(&mut area, first, 0, FIRST), inherited, "{profile}, second step");
        // The parent's bonus is already in damage taken from the parent, and is still handed on.
        assert_eq!(child(&mut area, parent, FROM_PARENT, FIRST), CALC5, "{profile}, through SrcMissDmg");
        let through = area.st.combat.missile_counter;
        assert_eq!(area.st.combat.flights[&through].bonus, inherited, "{profile}");
        // Another skill cast by the hit is no child.
        assert_eq!(child(&mut area, parent, 0, FIRST + 1), 0, "{profile}, other skill");
        area.st.combat.source_missile = Some(parent);
        let args = MissileArgs { id: 0, skill: FIRST, level: 1, origin: None, aim: (104, 100), activate: None, flag2: false, quantity: -1, velocity: None, frames: None, sub_loop: None };
        let guid = area.with_ctx(|ctx| ctx.without_parent_bonus(|ctx| ctx.creating_missile(0, &args))).unwrap();
        assert_eq!(area.st.combat.flights[&guid].bonus, 0, "{profile}, item effect");
    }
}

#[test]
fn the_swing_of_function_173_uses_calc5() {
    for (profile, start, func, want) in [
        (DataProfile::D2rLoader, 6, 173, CALC5), (DataProfile::D2rLoader, 39, 173, CALC5),
        (DataProfile::D2rLoader, 6, 11, CALC1), (DataProfile::D2rLoader, 7, 173, CALC1),
        (DataProfile::D2r34Vanilla, 6, 173, CALC1),
    ] {
        let mut area = area(profile, &[func]);
        area.with_ctx(|ctx| {
            let row = SkillRow { srvstfunc: start, ..ctx.skill_row(FIRST) };
            let mut damage = Damage::default();
            ctx.skill_hit_bonus(0, &mut damage, FIRST, 1, &row);
            assert_eq!(damage.en_dmg_pct, want, "{profile} start {start} do {func}");
        });
    }
}
