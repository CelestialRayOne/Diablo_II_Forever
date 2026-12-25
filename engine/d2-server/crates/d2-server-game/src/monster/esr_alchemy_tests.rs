use super::*;
use crate::monster::live::Damage;
use crate::monster::live::combat::tests::warlock_weapon::{field, synthetic};
use crate::monster::states::StatList;
use d2_tables::DataProfile;

const PLAYER: UnitId = 0;
const ZOMBIE: UnitId = 1;
const LIFE: i32 = 100 << 8;
const SAVED: u32 = 677;
const COOLDOWN: u16 = 945;

fn rules() -> Alchemy {
    Alchemy {
        perks: Perks { compounded_synergy: 935, ..Default::default() },
        blessed_reduction: 5,
        synergy_percent: 5,
        savvy_chance: 25,
        serendipity_chance: 15,
        shrines: Vec::new(),
        groups: BTreeMap::new(),
        effects: vec![(u32::from(STATE_HEALTHPOT), vec![HPREGEN]), (300, vec![0, 2]), (301, vec![0])],
        reincarnation: vec![Reincarnation { state: SAVED, cooldown_stat: Some(COOLDOWN), cooldown_seconds: 300, invulnerable_frames: 25 }],
        finds: Vec::new(),
    }
}

fn area() -> Area {
    crate::rules::use_esr_settings();
    let mut area = field(synthetic(), &[(104, 100), (106, 100)]);
    area.st.rules.runtime_profile = crate::RuntimeProfile::from_data_profile(DataProfile::D2rLoader);
    area.st.rules.states.flags.resize(700, 0);
    area.st.rules.states.stats.resize(1100, Default::default());
    for unit in &mut area.st.units {
        unit.esr = true;
        unit.set(stat::MAXHP, LIFE);
        unit.set(stat::HITPOINTS, LIFE);
    }
    area.st.units[PLAYER as usize].set(cstat::MAXMANA, LIFE);
    area.st.combat.alchemy = Some(Some(Arc::new(rules())));
    area
}

fn effect(area: &mut Area, state: u32, stats: &[(u32, i32)]) {
    let mut list = StatList::new(0, 0, UNIT_PLAYER, 1);
    list.state = state;
    for &(stat, value) in stats {
        list.set_stat(stat, value, 0);
    }
    let unit = &mut area.st.units[PLAYER as usize];
    unit.states.attach(list);
    unit.states.set(&area.st.rules.states, state, true);
}

/// A deadly hit fills life and mana, ends the state and starts the cooldown. Nothing hurts for a second, and a new
/// state does not save again before the cooldown is over.
#[test]
fn a_state_saves_from_one_deadly_hit() {
    let mut area = area();
    effect(&mut area, SAVED, &[(944, 1)]);
    let hit = |ctx: &mut Ctx<'_>| {
        let mut damage = Damage { phys: 10 * LIFE, result_flags: 1, ..Default::default() };
        ctx.apply_damage_to_unit(ZOMBIE, PLAYER, &mut damage, true);
        (ctx.u(PLAYER).stat(stat::HITPOINTS), damage.result_flags & 2 != 0)
    };
    area.with_ctx(|ctx| {
        assert_eq!(hit(ctx), (LIFE, false));
        let player = ctx.u(PLAYER);
        assert_eq!([player.stat(cstat::MANA), player.stat(u32::from(COOLDOWN)), player.stat(944u32)], [LIFE, 300, 0]);
        assert!(!player.state(SAVED));
        assert_eq!(hit(ctx), (LIFE, false), "invulnerable");
        ctx.st.frame += 25;
    });
    effect(&mut area, SAVED, &[(944, 1)]);
    area.with_ctx(|ctx| {
        assert_eq!(hit(ctx), (0, true));
        assert!(ctx.u(PLAYER).state(SAVED));
    });
}

/// Five percent for each running effect, always from the potion's own value.
#[test]
fn running_potions_strengthen_each_other() {
    let mut area = area();
    let rules = rules();
    let mut vitals = PlayerVitals::default();
    let values = |area: &Area| {
        let lists = &area.st.units[PLAYER as usize].states;
        [(300, 0), (300, 2), (301, 0)].map(|(state, stat)| lists.by_state(state).map_or(0, |at| lists.lists[at].base(stat)))
    };
    effect(&mut area, 300, &[(0, 100), (2, 200)]);
    area.st.scale_potions(&rules, &mut vitals, PLAYER);
    assert_eq!(values(&area), [100, 200, 0], "not learned");
    area.st.units[PLAYER as usize].set(935u32, 1);
    area.st.scale_potions(&rules, &mut vitals, PLAYER);
    assert_eq!(values(&area), [105, 210, 0]);
    effect(&mut area, 301, &[(0, 1000)]);
    for _ in 0..3 {
        area.st.scale_potions(&rules, &mut vitals, PLAYER);
        assert_eq!(values(&area), [110, 220, 1100]);
    }
    area.st.unscale_potions(&mut vitals, PLAYER);
    assert_eq!(values(&area), [100, 200, 1000]);
    area.st.scale_potions(&rules, &mut vitals, PLAYER);
    area.st.units[PLAYER as usize].set(935u32, 0);
    area.st.scale_potions(&rules, &mut vitals, PLAYER);
    assert_eq!(values(&area), [100, 200, 1000], "forgotten");
}
