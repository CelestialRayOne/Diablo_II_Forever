//! Ammunition that is never spent (`stackable` 2) and the chance to keep ammunition.

use super::warlock_weapon::{field, synthetic};
use super::*;

const MISSILE_TYPE: i32 = 9;

/// A bow with a quiver of `quantity` arrows in the other hand.
fn archer(unlimited: bool, quantity: i32) -> Area {
    let mut area = field(synthetic(), &[(110, 100)]);
    let arms = area.st.combat.arms.get_mut(&0).unwrap();
    arms.weapon.as_mut().unwrap().profile.types = vec![ITYPE_WEAPON, ITYPE_BOW];
    arms.other = Some(Equipped {
        guid: QUIVER_GUID,
        profile: WeaponProfile { stackable: true, unlimited, max_stack: 500, types: vec![MISSILE_TYPE], ..Default::default() },
        stats: [(cstat::QUANTITY, quantity)].into(),
        ..Default::default()
    });
    area.st.combat.direct.clear();
    area
}

fn left(area: &Area) -> i32 {
    area.st.combat.arms[&0].other.as_ref().unwrap().stat(cstat::QUANTITY)
}

#[test]
fn unlimited_arrows_are_never_spent() {
    let mut area = archer(true, 500);
    let seed = area.st.units[0].seed.clone();
    for _ in 0..2000 {
        assert!(area.with_ctx(|ctx| ctx.check_throwable_ammo(0)));
        assert_eq!(area.with_ctx(|ctx| ctx.remove_quantity_on_use(0)), 501);
    }
    assert_eq!(left(&area), 500);
    assert_eq!(area.st.units[0].seed, seed, "no roll");
    assert!(area.st.combat.direct.is_empty(), "no quantity update");
    assert!(area.st.combat.reloads.is_empty());
}

#[test]
fn an_empty_unlimited_quiver_from_an_old_save_still_shoots() {
    let mut area = archer(true, 0);
    area.with_ctx(|ctx| ctx.check_weapon_quantity(0));
    assert!(area.with_ctx(|ctx| ctx.check_throwable_ammo(0)));
    assert_eq!(area.with_ctx(|ctx| ctx.remove_quantity_on_use(0)), 2);
    assert_eq!(left(&area), 1);
}

#[test]
fn ordinary_arrows_run_out() {
    let mut area = archer(false, 2);
    assert_eq!(area.with_ctx(|ctx| ctx.remove_quantity_on_use(0)), 2);
    assert_eq!(left(&area), 1);
    assert_eq!(area.with_ctx(|ctx| ctx.remove_quantity_on_use(0)), 1);
    assert!(area.st.combat.arms[&0].other.is_none(), "the empty quiver is removed");
}

#[test]
fn a_full_chance_keeps_every_arrow_without_a_roll() {
    let mut area = archer(false, 5);
    area.st.units[0].set(cstat::ITEM_NOCONSUME, 100);
    let seed = area.st.units[0].seed.clone();
    for _ in 0..50 {
        assert_eq!(area.with_ctx(|ctx| ctx.remove_quantity_on_use(0)), 6);
    }
    assert_eq!((left(&area), area.st.units[0].seed == seed), (5, true));
}

#[test]
fn a_partial_chance_adds_the_mastery_of_the_ammunition_type() {
    let mut area = archer(false, 500);
    area.st.units[0].set(cstat::ITEM_NOCONSUME, 20);
    area.st.units[0].set(layer(MISSILE_TYPE, cstat::PASSIVE_MASTERY_NOCONSUME), 30);
    area.st.units[0].set(layer(MISSILE_TYPE + 1, cstat::PASSIVE_MASTERY_NOCONSUME), 90);
    for _ in 0..400 {
        area.with_ctx(|ctx| ctx.remove_quantity_on_use(0));
    }
    let spent = 500 - left(&area);
    assert!((150..=250).contains(&spent), "50 percent of 400 shots: {spent}");
}
