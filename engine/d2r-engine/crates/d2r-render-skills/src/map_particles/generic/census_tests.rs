//! What the mod's own skills still lack: every skill the data-driven presenter draws, planned from the mod's tables.
//! Run: `D2R_MOD_DIR=<mod> D2R_GAME=<install> D2R_GAME_FILES=<cache> cargo test -p d2r-render-skills --features map-viewer --lib mod_skill_census -- --ignored --nocapture`
use super::*;
use d2r_assets::gamefiles;
use std::path::PathBuf;

/// The mod's files over the installed ones.
pub(crate) fn mount() -> &'static gamefiles::GameFiles {
    let dir = PathBuf::from(std::env::var_os("D2R_MOD_DIR").expect("D2R_MOD_DIR is not set"));
    let manifest = d2_mod::ModManifest::load_from_file(&dir.join("mod.toml")).expect("mod.toml");
    let game = gamefiles::require();
    game.mount_overlays(&d2_mod::resolve_asset_overlays([(dir.as_path(), &manifest)]).expect("overlay roots")).expect("mount overlays");
    game
}

/// Cast functions of the mod's own skills that this presenter leaves out, because another module draws them.
const DRAWN_ELSEWHERE: [&str; 2] = ["Light Fire Boss Mon Uber", "DiabLightUber"];

#[test]
#[ignore = "live: needs D2R_MOD_DIR, D2R_GAME and D2R_GAME_FILES"]
fn mod_skill_census() {
    let game = mount();
    let read = |rel: &str| game.read(rel).map_err(|e| e.0);
    let tables = Tables::read(&read).unwrap();
    let mut refused = Vec::new();
    for row in tables.skills.iter() {
        let Some(id) = int(row, "*Id").and_then(|id| u32::try_from(id).ok()) else { continue };
        let (name, func) = (row.get("skill").map_or("", String::as_str), row.get("cltdofunc").map_or("", String::as_str));
        if crate::skill_identity::retail(id) {
            println!("retail\t{id}\t{name}\t{func}");
            continue;
        }
        GAPS.set(Some(Vec::new()));
        let plan = plan_from(&read, &tables, id, 1);
        let gaps = GAPS.take().unwrap_or_default();
        let missiles = plan.as_ref().map_or_else(|e| format!("not planned: {e}"), |p| p.plans().iter().map(|m| m.missile.as_str()).collect::<Vec<_>>().join(","));
        println!("generic\t{id}\t{name}\t{func}\t{missiles}\t{}", gaps.join(" | "));
        if !DRAWN_ELSEWHERE.contains(&name) {
            refused.extend(gaps.into_iter().filter(|gap| gap.starts_with("cltdofunc")).map(|gap| format!("{name}: {gap}")));
        }
    }
    assert!(refused.is_empty(), "cast functions left out:\n{}", refused.join("\n"));
}

#[test]
#[ignore = "live: needs D2R_MOD_DIR, D2R_GAME and D2R_GAME_FILES"]
fn mod_cast_overlays_resolve() {
    let game = mount();
    let read = |rel: &str| game.read(rel).map_err(|e| e.0);
    let tables = Tables::read(&read).unwrap();
    let mut missing = Vec::new();
    let mut drawn = 0;
    for row in tables.skills.iter().filter(|row| row.get("charclass").is_some_and(|class| !class.is_empty())) {
        let channel = row.get("prgoverlay").filter(|_| int(row, "cltstfunc") == Some(15));
        for overlay in row.get("castoverlay").into_iter().chain(channel).filter(|name| !name.is_empty()) {
            match crate::map_particles::cast::overlay_on_caster(&read, row, overlay) {
                Ok(_) => drawn += 1,
                // The definition itself is empty.
                Err(e) if e.ends_with("no program") => {}
                Err(e) => missing.push(format!("{:?} {overlay}: {e}", row.get("skill"))),
            }
        }
    }
    println!("{drawn} cast overlays");
    assert!(missing.is_empty(), "{}", missing.join("\n"));
}

#[test]
#[ignore = "live: needs D2R_MOD_DIR, D2R_GAME and D2R_GAME_FILES"]
fn mod_heralds_spawner_is_drawn_from_the_installed_files() {
    let game = mount();
    let read = |rel: &str| game.read(rel).map_err(|e| e.0);
    let tables = Tables::read(&read).unwrap();
    let id = tables.missile("heraldspawner").ok().and_then(|row| int(row, "*ID")).unwrap();
    let at = [101.0, 0.0, 101.0];
    let units = event::bolt(&read, &tables, id, 0, 2).unwrap().spawn(&CastInput::at_once(at, at)).unwrap();
    let of = |name: &str| units.iter().filter(|u| u.missile.as_deref() == Some(name)).count();
    assert_eq!((of("heraldmist"), of("heraldbolt"), of("heraldorb")), (125, 6, 1));
    for unit in &units {
        assert!(!unit.program.is_empty() && read(&unit.program).is_ok(), "{:?}: {}", unit.missile, unit.program);
    }
}
