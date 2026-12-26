//! ESR's added levels, built from its real tables.

use crate::{item::esr_data_tests::source, preset_resources::act45::COLOSSAL_SUMMIT};

use super::generated::WorldSource;

/// ESR's maps, its Goblin Realm and its extra dungeons stand in Act V on every map seed.
#[test]
#[ignore = "needs D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_data_act_five_has_every_added_level() {
    let mut data = source();
    for seed in [1, 20, 4711, 0x7fff_0001] {
        let started = std::time::Instant::now();
        let (source, stage) = WorldSource::generate_act5_for_difficulty(&mut data, seed, 2).unwrap();
        let levels: Vec<i32> = source.wild_levels.iter().map(|level| level.id).filter(|&id| id > COLOSSAL_SUMMIT).collect();
        eprintln!("seed {seed}: {} rooms in {:?}", stage.rooms.len(), started.elapsed());
        // ESR took the map of the Colossal Summit away.
        assert_eq!(source.plains_error.as_deref(), Some("level 137: lvlprest.bin has no row for LevelId 0x89"), "seed {seed}");
        assert_eq!(levels, (COLOSSAL_SUMMIT + 1..=214).collect::<Vec<_>>(), "seed {seed}");
    }
}
