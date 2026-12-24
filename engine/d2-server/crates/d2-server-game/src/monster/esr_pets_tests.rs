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
