//! Functions of the program that no row of the game uses. A mod can name them, so its own rows are made here.

use super::*;
use crate::monster::live::combat::skill_sor::{Other, UnitEvent};

const SKILL: i32 = 375;
const PARENT: usize = 1;
const CHILD: usize = 2;
const SECOND: usize = 3;

/// The area with rows as a mod could have them, and the place of each of these formulas in the code of the missiles.
fn modded(combat: &CombatRules, calcs: &[&str], edit: impl FnOnce(&mut SkillRow, &mut Vec<MissileRow>, &[u32])) -> Area {
    let mut area = fixture(combat);
    let rules = area.st.combat.rules.as_mut().unwrap();
    let code = std::sync::Arc::make_mut(&mut rules.miss_code);
    let at: Vec<u32> = calcs.iter().map(|calc| {
        let at = code.len() as u32;
        code.extend(crate::data_tables::compile_bind_calc(calc));
        at
    }).collect();
    let still = |range| MissileRow {
        native: true, range, size: 1, skill: -1, hit_sub_missile: [-1; 4], sub_missile: [-1; 3], clt_calc1: u32::MAX,
        srv_calc1: u32::MAX, dmg_calc1: u32::MAX, s_hit_calc1: u32::MAX, ..Default::default()
    };
    rules.missiles[PARENT] = still(30);
    rules.missiles[CHILD] = still(40);
    rules.missiles[SECOND] = MissileRow { vel: 10, max_vel: 10, ..still(50) };
    let skill = &mut std::sync::Arc::make_mut(&mut rules.skills)[SKILL as usize];
    edit(skill, &mut rules.missiles, &at);
    area
}

fn made(ctx: &Ctx<'_>, missile: usize) -> Vec<u32> {
    ctx.st.combat.flights.iter().filter(|(_, f)| f.missile == missile).map(|(&guid, _)| guid).collect()
}

fn channel(combat: &CombatRules) {
    modded(combat, &[], |skill, _, _| {
        *skill = SkillRow { srvstfunc: 30, srvmissile: { let mut m = skill.srvmissile; m[1] = CHILD as _; m }, ..*skill };
    }).with_ctx(|ctx| {
        let row = ctx.skill_row(SKILL);
        ctx.um(OWNER).target = None;
        assert!(!ctx.channel_start(OWNER, SKILL, 1, &row), "a channel needs a target");
        ctx.um(OWNER).target = Some(ENEMY);
        assert!(ctx.channel_start(OWNER, SKILL, 1, &row));
        assert!(ctx.u(OWNER).state(216));
        let list = ctx.u(OWNER).states.by_state(216).unwrap();
        let links = made(ctx, CHILD);
        assert_eq!(links.len(), 1);
        assert_eq!(ctx.st.combat.flights[&links[0]].target, Some(ENEMY));
        assert_eq!(cell(ctx.st.combat.flights[&links[0]].fixed), ctx.u(ENEMY).pos);
        ctx.st.combat.flights.get_mut(&links[0]).unwrap().remaining = 2;
        assert!(ctx.channel_start(OWNER, SKILL, 1, &row));
        assert_eq!(made(ctx, CHILD), links, "the link goes on");
        assert_eq!(ctx.st.combat.flights[&links[0]].remaining, 7);
        assert_eq!(ctx.u(OWNER).states.lists[list].base(363), 2);
        let other = ctx.spawn_monster_at_room_pos(OWNER, 0, (104, 100), 20, mode::NEUTRAL, 0, 0).unwrap();
        ctx.um(OWNER).target = Some(other);
        assert!(!ctx.channel_start(OWNER, SKILL, 1, &row), "another target ends it");
        assert!(!ctx.u(OWNER).state(216));
    });
}

fn child_once(combat: &CombatRules) {
    modded(combat, &[], |_, missiles, _| {
        missiles[PARENT].srv_do_func = 40;
        missiles[PARENT].sub_missile[0] = CHILD as i32;
    }).with_ctx(|ctx| {
        let guid = ctx.create_missile_at_target(OWNER, PARENT as i32, SKILL, 3, (104, 100)).unwrap();
        assert!(!ctx.st.events.iter().any(|e| matches!(e, Event::Unported { .. })));
        for _ in 0..5 {
            ctx.missile_step(guid);
        }
        let children = made(ctx, CHILD);
        assert_eq!(children.len(), 1);
        let child = &ctx.st.combat.flights[&children[0]];
        assert_eq!((child.level, cell(child.fixed)), (3, (104, 100)));
        assert_eq!(ctx.st.combat.flights[&guid].remaining, 25, "it goes on like any other");
    });
}

fn neighbors(combat: &CombatRules) {
    for (toward, second, count) in [(0, true, 2), (1, true, 1), (0, false, 9)] {
        modded(combat, &[&count.to_string(), "8"], |_, missiles, calcs| {
            let row = &mut missiles[PARENT];
            row.srv_hit_func = 46;
            row.hit_sub_missile[0] = CHILD as i32;
            row.hit_sub_missile[1] = if second { SECOND as i32 } else { -1 };
            (row.hit_par1, row.hit_par2) = (1, toward);
            (row.s_hit_calc1, row.radius_calc) = (calcs[0], Some(calcs[1]));
        }).with_ctx(|ctx| {
            // Three near and one far away.
            let near = [104, 106, 108].map(|x| ctx.spawn_monster_at_room_pos(OWNER, 0, (x, 103), 20, mode::NEUTRAL, 0, 0).unwrap());
            ctx.spawn_monster_at_room_pos(OWNER, 0, (130, 100), 20, mode::NEUTRAL, 0, 0).unwrap();
            let guid = ctx.create_missile_at_target(OWNER, PARENT as i32, SKILL, 1, ctx.u(ENEMY).pos).unwrap();
            assert_eq!(ctx.druid_hit_function(guid, Some(ENEMY)), Some(3));
            let children = made(ctx, CHILD);
            let on_target = children.iter().filter(|c| ctx.st.combat.flights[c].target == Some(ENEMY)).count();
            assert_eq!(on_target, 1, "the first child stays on the unit that was hit");
            let more = if second { made(ctx, SECOND) } else { children.into_iter().skip(1).collect() };
            assert_eq!(more.len(), near.len().min(count as usize));
            for child in more {
                let from = cell(ctx.st.combat.flights[&child].fixed);
                if toward > 0 {
                    assert_eq!(from, ctx.u(ENEMY).pos);
                } else {
                    assert!(near.iter().any(|&id| ctx.u(id).pos == from), "{from:?}");
                }
            }
        });
    }
}

fn explosion(combat: &CombatRules) {
    modded(combat, &[], |skill, _, _| {
        *skill = SkillRow { result_flags: 0, hit_flags: 0, src_dam: 128, ..*skill };
    }).with_ctx(|ctx| {
        let radius = ctx.skill_calc_value(OWNER, ctx.skill_row(SKILL).aurarangecalc, SKILL, 1);
        assert!(radius > 3, "the row has a radius: {radius}");
        let near = ctx.spawn_monster_at_room_pos(OWNER, 0, (102, 100), 20, mode::NEUTRAL, 0, 0).unwrap();
        ctx.um(near).set(stat::MAXHP, 1000 << 8);
        ctx.um(near).set(stat::HITPOINTS, 1000 << 8);
        let event = |kind| UnitEvent { kind, skill: i64::from(SKILL), level: 1, func: 32, queue: 1, owner: 0 };
        for kind in [5, 6] {
            ctx.st.combat.sorc.unit_events.insert(OWNER, vec![event(kind)]);
            let before = ctx.u(near).stat(stat::HITPOINTS);
            let mut none = Damage::default();
            assert_eq!(ctx.dispatch_sorc_events(kind, OWNER, Other::Unit(ENEMY), Some(&mut none)), 0, "only a blow that hurts");
            assert_eq!(ctx.u(near).stat(stat::HITPOINTS), before);
            let mut blow = Damage { phys: 256, ..Damage::default() };
            assert_eq!(ctx.dispatch_sorc_events(kind, OWNER, Other::Unit(ENEMY), Some(&mut blow)), 1);
            if kind == 5 {
                assert!(ctx.u(near).stat(stat::HITPOINTS) < before, "the weapon strikes all around");
            }
        }
    });
}

#[test]
#[ignore = "requires a native installation via D2_SERVER_TEST_DATA_D2R_INSTALL"]
fn native_d2r_functions_only_mods_use() {
    let roots = env::var_os("D2_SERVER_TEST_DATA_D2R_INSTALL").expect("set D2_SERVER_TEST_DATA_D2R_INSTALL");
    for root in env::split_paths(&roots) {
        let mut source = crate::data_source::DataSource::open_native_d2r(&root).unwrap();
        let (combat, _) = crate::world::generated::installed_combat_rules(&mut source, 0).unwrap();
        channel(&combat);
        child_once(&combat);
        neighbors(&combat);
        explosion(&combat);
    }
}
