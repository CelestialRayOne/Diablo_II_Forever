use super::*;
use crate::monster::live::Area;
use crate::monster::live::combat::tests::warlock_weapon::{field, synthetic};
use d2_tables::DataProfile;

/// Each opened container counts for fifteen seconds, and only while the perk is held.
#[test]
fn opened_containers_raise_damage_for_a_while() {
    const PLAYER: UnitId = 0;
    const CONTAINERS: u32 = 976;
    const MASS_DIG: u32 = 989;
    crate::rules::use_esr_settings();
    let mut area: Area = field(synthetic(), &[(104, 100)]);
    area.st.rules.runtime_profile = crate::RuntimeProfile::from_data_profile(DataProfile::D2rLoader);
    if area.st.dig_rules().is_none() {
        return;
    }
    area.st.rules.states.flags.resize(700, 0);
    area.st.units[PLAYER as usize].client = Some(0);
    let st = &mut area.st;
    let bonus = |st: &State| st.units[PLAYER as usize].finds.iter().find(|(key, _)| key.stat() == 398).map(|&(_, value)| value);
    st.container_opened(0);
    assert_eq!(st.settle_finds(PLAYER), None);
    st.units[PLAYER as usize].set(CONTAINERS, 1);
    assert_eq!(st.settle_finds(PLAYER), None, "opened before the perk");
    st.container_opened(0);
    assert_eq!(st.settle_finds(PLAYER).map(|changed| changed.len()), Some(7));
    st.frame += 100;
    st.container_opened(0);
    st.settle_finds(PLAYER);
    assert_eq!(bonus(st), Some(10));
    st.frame += 275;
    st.settle_finds(PLAYER);
    assert_eq!(bonus(st), Some(5));
    st.units[PLAYER as usize].set(CONTAINERS, 0);
    st.units[PLAYER as usize].set(MASS_DIG, 1);
    st.settle_finds(PLAYER);
    assert_eq!(st.units[PLAYER as usize].finds, [(StatKey::new(97, 1566), 1)]);
}
