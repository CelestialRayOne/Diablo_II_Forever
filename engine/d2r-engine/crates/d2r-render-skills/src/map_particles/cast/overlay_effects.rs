//! Installed preparations and cast lifecycle for the qualified S2C 0x11 rows.

use super::{CastFx, MissilePlan, Read, Release, STATE, bad, json_of, tsv_rows};
use crate::map_particles::Catalogue;
use crate::map_particles::castapi::monfx::warlock_demon;
use crate::map_particles::castapi::{EffectMotion, EffectUnit};
use crate::map_particles::castapi::castoverlay::{OVERLAY_TXT, overlay_program, overlay_programs};
use crate::map_particles::castapi::diabclip::clip_plan;
use crate::map_particles::castapi::overlay_clock::overlay_clock;
use crate::prepared::packaging::{SimulationHost, EffectSimulation};
use crate::world_frame::unit_overlay::{
    OverlayAsset, MANA_SHRINE_PROGRAM, OPEN_WOUNDS_BLOOD_ID, REDEEMED_GHOST_ID, all_assets,
    is_hold, mana_shrine_context_on, source_skill,
};
use d2r_particles::pvm::{EffectInstance, EffectProgram, InstanceConfig, SeedPolicy, UpdateContext};
use std::sync::Arc;

const BASE: u32 = 0x1100_0000;
/// item 8: seconds recorded per replay of a held shrine overlay (HOST POLICY, the object pack length).
const HOLD_S: f32 = 10.0;

fn connected_assets() -> impl Iterator<Item = &'static OverlayAsset> {
    all_assets().chain(warlock_demon::ground_asset())
}

fn held_asset(asset: &OverlayAsset) -> bool {
    is_hold(asset.id) || warlock_demon::ground_asset() == Some(asset)
}

fn key(id: u16) -> u32 { BASE + u32::from(id) }

pub(super) fn plans(read: Read) -> Vec<(u32, Result<MissilePlan, String>)> {
    // The overlay.txt height terms of these rows (`barbarian_warcries`).
    crate::classfx::barbarian_warcries::install_shared_heights(read);
    let rows = read(OVERLAY_TXT).map(|bytes| tsv_rows(&bytes));
    connected_assets().map(|asset| {
        // item 8: a held shrine overlay ends by a hard kill when its state ends (its definition
        // sets `hardKillOnDestroy`); a one-shot row must not.
        let held = held_asset(asset);
        let plan = (|| {
            if asset.id == REDEEMED_GHOST_ID {
                let def = json_of(read, asset.definition)?;
                let (program, offset, hard_kill) = overlay_program(&def, asset.definition)?;
                if hard_kill || !offset.into_iter().all(f32::is_finite) {
                    return Err(format!("{}: unsupported redemption ghost definition", asset.definition));
                }
                let missiles = read(super::MISSILES_TXT).map(|b| tsv_rows(&b))?;
                let frames = missiles
                    .iter()
                    .find(|r| r.get("Missile").is_some_and(|m| m.eq_ignore_ascii_case(asset.name)))
                    .and_then(|r| r.get("Range").and_then(|v| v.trim().parse::<u32>().ok()))
                    .unwrap_or(18)
                    .max(1);
                let life = frames as f32 / crate::map_particles::diablo::CLASSIC_HZ;
                let mut plan = clip_plan(key(asset.id), asset.name, &program, life);
                plan.entity = asset.definition.into();
                plan.offset = offset;
                return Ok(plan);
            }
            if asset.id == OPEN_WOUNDS_BLOOD_ID {
                let def = json_of(read, asset.definition)?;
                let (program, offset, _) = overlay_program(&def, asset.definition)?;
                if !offset.into_iter().all(f32::is_finite) {
                    return Err(format!("{}: unsupported open wounds blood definition", asset.definition));
                }
                // Replay period ~1.0s (25 frames) matching classic `STATES_CltActive85_OpenWounds` periodic blood spurts.
                let mut plan = clip_plan(key(asset.id), asset.name, &program, 1.0);
                plan.entity = asset.definition.into();
                plan.offset = offset;
                return Ok(plan);
            }
            let rows = rows.as_ref().map_err(Clone::clone)?;
            let row = rows.iter().find(|r| r.get("overlay").is_some_and(|s| s == asset.name)).ok_or("missing overlay row")?;
            if !row.get("version").is_some_and(|s| matches!(s.as_str(), "0" | "100"))
                || !row.get("Character").is_some_and(|class| asset.definition.split('/').nth(3).is_some_and(|dir| dir.eq_ignore_ascii_case(class)))
            {
                return Err(format!("{}: unsupported overlay row", asset.name));
            }
            let def = json_of(read, asset.definition)?;
            let programs = overlay_programs(&def, asset.definition, source_skill(asset.id))?;
            if programs.iter().any(|p| (p.hard_kill && !held) || !p.offset.into_iter().all(f32::is_finite)) {
                return Err(format!("{}: unsupported one-shot definition", asset.definition));
            }
            // item 8: a held row records HOLD_S of its looping program (running throughout) and the host
            // restarts it at its end (HOST POLICY: the replay period; the classic loops its overlay until removed).
            let life = if held { HOLD_S } else { overlay_clock(read, asset.name)?.owner_seconds() };
            // The gleam's play length and overlay.txt LoopWaitTime for its replay host.
            if asset.id == crate::world_frame::unit_overlay::ITEM_GLEAM.id {
                let wait_ms: f32 = row.get("LoopWaitTime").and_then(|v| v.trim().parse().ok()).ok_or("itemgleam: no LoopWaitTime")?;
                crate::world_frame::unit_overlay::set_gleam_clock(life, wait_ms);
            }
            let mut plan = clip_plan(key(asset.id), asset.name, &programs[0].program, life);
            plan.entity = asset.definition.into();
            plan.offset = programs[0].offset;
            // The game spawns every entity of the definition, so all its programs play together.
            if programs.len() > 1 {
                plan.programs = programs;
            }
            Ok(plan)
        })();
        (key(asset.id), plan)
    }).collect()
}

fn plan<'a>(state: &'a super::State, catalogue: &Catalogue, id: u16) -> Option<(&'a MissilePlan, &'static OverlayAsset)> {
    let asset = connected_assets().find(|asset| asset.id == id)?;
    let plan = state.plans.get(&key(id))?.as_ref().ok()?;
    let ready = |program: &String| if state.lazy.is_some() {
        state.has_effect_or_lazy(program)
    } else {
        catalogue.effects.contains_key(program) && state.effects.contains_key(program)
    };
    (ready(&plan.program) && plan.entries().iter().all(|p| ready(&p.program))).then_some((plan, asset))
}

impl CastFx {
    pub fn unit_overlay_ready(catalogue: &Catalogue, id: u16) -> bool {
        STATE.lock().ok().is_some_and(|state| state.as_ref().and_then(|s| plan(s, catalogue, id)).is_some())
    }

    /// The first layer of [`Self::overlay_layers`], for the owners whose overlays have only one.
    pub fn overlay_effects(catalogue: &Catalogue, id: u16, origin: [f32; 3], motion: Arc<dyn EffectMotion>,
        unit: crate::classfx::barbarian_warcries::OverlayHeight) -> crate::Result<Self> {
        Self::overlay_layers(catalogue, id, origin, motion, unit).map(|mut layers| layers.swap_remove(0))
    }

    /// The effects of one overlay, one for each program of its definition.
    /// `unit`: the owner's overlay height column (move: the row's overlay.txt `Yoffset` + height term lifts the
    /// effect; off `D2R_OVERLAY_HEIGHT=0`).
    pub fn overlay_layers(catalogue: &Catalogue, id: u16, origin: [f32; 3], motion: Arc<dyn EffectMotion>,
        unit: crate::classfx::barbarian_warcries::OverlayHeight) -> crate::Result<Vec<Self>> {
        let mut guard = STATE.lock().map_err(|_| bad("cast state poisoned"))?;
        let state = guard.as_mut().ok_or_else(|| bad("cast effects not loaded"))?;
        let (plan, asset) = plan(state, catalogue, id).ok_or_else(|| bad(format!("0x11 row {id} not prepared")))?;
        let mut offset = plan.offset;
        let lift = crate::classfx::barbarian_warcries::shared_heights().map_or(0., |h| h.lift(&plan.program, unit));
        offset[1] += lift;
        if matches!(unit, crate::classfx::barbarian_warcries::OverlayHeight::Other) {
            static SAID: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
            if let Ok(mut said) = SAID.lock() && !said.contains(&plan.program) {
                eprintln!("overlay_effects object owner {} (row {}): shared lift {lift:+.2} HD, plan offset y {:+.2}", plan.program, asset.name, plan.offset[1]);
                said.push(plan.program.clone());
            }
        }
        let held = held_asset(asset);
        // Held shrine overlays loop continuously until
        // hard_kill; passing plan.range_s() (10 s) made cast call set_effect_running(false) every 10 s,
        // fading the shrine/hero icon out and restarting it.
        let live_life = if held { f32::INFINITY } else { plan.range_s() };
        let unit = EffectUnit {
            missile: None,
            program: plan.program.clone(), anchor: origin, delay_s: 0., life_s: live_life, offset,
            track: None, missile_frames: None, motion, running_for_life: true, hide_at_end: false,
            light: true, label: asset.name.into(), host_ints: Vec::new(), seed: None, policies: Vec::new(), model_missile: false,
        };
        let units = if plan.entries().is_empty() { vec![unit] } else {
            // Every entity has its own offset; the owner's height lifts them all.
            plan.effect_units(unit, None).into_iter().map(|mut layer| {
                layer.offset[1] += lift;
                layer
            }).collect()
        };
        let mana_context = plan.program.replace('\\', "/").eq_ignore_ascii_case(MANA_SHRINE_PROGRAM) && mana_shrine_context_on();
        let release = Release { time: 0., bone: String::new(), offset: [0.; 3] };
        let mut layers = Vec::with_capacity(units.len());
        for unit in units {
            let mut fx = Self::fx_of_unit(state, unit, &release, None, 0, 1)?;
            if mana_context {
                fx.inst.set_update_context(UpdateContext::Update);
            }
            // Keep this attachment on its explicit owner and use the visual-only overlay clock.
            fx.overlay = true;
            fx.equipment = true;
            // Bind Paladin aura overlay rows to their aura skill so `paladin_aura::particle_view`
            // (optical-forward ground placement) and `owner_attached_layers` (smooth render-frame rebasing)
            // apply on other players, summons, and Conviction-debuffed monsters just as on `confirmed_aura`.
            if let Some(aura_skill) = paladin_aura_skill_of_overlay(id) {
                fx.report.class_skill = Some(aura_skill);
                fx.report.aura = Some(aura_skill);
            }
            layers.push(fx);
        }
        // S2C 0x11 one-shot overlays whose `overlay.txt` `StartSound` row is not emitted by `unit_overlays`.
        if let Some((skill, missile, sound)) = overlay_hit_sound(id) {
            crate::map_particles::castapi::push_hit(crate::map_particles::castapi::HitEvent {
                skill: skill.into(),
                missile: missile.into(),
                after_cast_s: 0.0,
                world: origin,
                hit_sound: Some(sound.into()),
                wall: false,
            });
        }
        Ok(layers)
    }
}

/// Installed `overlay.txt` `StartSound` cues for one-shot S2C 0x11 overlays routed through `castapi::HitEvent`:
/// - `energyshieldhit0..7` (*ID 87..=94): `sorceress_energyshield_hit_1` (sounds.txt 2405)
/// - `hex_purge_explosion` (*ID 314): `Warlock_Skill_Hex_Purge_Layer` (sounds.txt 6826)
/// - `psychicward_hit0..7` (*ID 316..=323): `Warlock_Skill_Psychic_Ward_03` (sounds.txt 11787)
fn overlay_hit_sound(id: u16) -> Option<(&'static str, &'static str, &'static str)> {
    match id {
        87..=94 => Some(("Energy Shield", "energyshield", "sorceress_energyshield_hit_1")),
        314 => Some(("Hex Purge", "hex_purge_explosion", "Warlock_Skill_Hex_Purge_Layer")),
        316..=323 => Some(("Psychic Ward", "psychicward", "Warlock_Skill_Psychic_Ward_03")),
        _ => None,
    }
}

/// Paladin aura skill ID for an installed `overlay.txt` Paladin aura row in `HOLDS`.
fn paladin_aura_skill_of_overlay(id: u16) -> Option<u32> {
    match id {
        3 => Some(100),   // Resist Fire
        5 => Some(105),   // Resist Cold
        7 => Some(110),   // Resist Lightning
        9 => Some(125),   // Salvation
        12 => Some(98),   // Might
        14 => Some(99),   // Prayer
        15 => Some(102),  // Holy Fire
        19 => Some(103),  // Thorns
        23 => Some(104),  // Defiance
        100 => Some(108), // Blessed Aim
        101 => Some(115), // Vigor
        104 => Some(113), // Concentration
        105 => Some(114), // Holy Freeze
        107 => Some(109), // Cleansing
        108 => Some(118), // Holy Shock
        112 => Some(119), // Sanctuary
        114 => Some(120), // Meditation
        116 => Some(122), // Fanaticism
        119 => Some(124), // Redemption
        120 => Some(123), // Conviction
        _ => None,
    }
}

pub(super) fn pack_host(plan: &MissilePlan, sim: &InstanceConfig) -> Option<SimulationHost> {
    connected_assets().any(|asset| plan.skill == key(asset.id)).then(|| {
        if crate::map_particles::castapi::units::is_hit_program(&plan.program) {
            return crate::map_particles::castapi::units::impact_pack_host();
        }
        let sim = InstanceConfig { missile_frames: None, ..sim.clone() };
        let update_context = plan.program.replace('\\', "/").eq_ignore_ascii_case(MANA_SHRINE_PROGRAM) && mana_shrine_context_on();
        SimulationHost(Arc::new(OneShotOverlay { sim, life_s: plan.range_s(), update_context }))
    })
}

#[derive(Clone, Debug)]
struct OneShotOverlay { sim: InstanceConfig, life_s: f32, update_context: bool }

impl EffectSimulation for OneShotOverlay {
    fn instance(&self, program: Arc<EffectProgram>) -> Result<EffectInstance, String> {
        let mut inst = super::new_instance(program, self.sim.clone()).map_err(|e| e.0)?;
        if self.update_context {
            inst.set_update_context(UpdateContext::Update);
        }
        Ok(inst)
    }

    fn before_frame(&self, inst: &mut EffectInstance, frame: usize) {
        inst.set_owner_pose([0.; 3], [0., 0., 0., 1.]);
        inst.set_effect_running((frame as f32 / 60.) < self.life_s);
    }

    fn label(&self) -> String { format!("connected 0x11 owner clock {:.3}s, sim {:?}", self.life_s, self.sim) }

    fn complete_label(&self) -> bool {
        true // `life_s` and `sim` are both in `label()`
    }

    fn reseeded(&self, root_word: u32) -> Option<SimulationHost> {
        let sim = InstanceConfig { seed: SeedPolicy::Native { root_word }, ..self.sim.clone() };
        Some(SimulationHost(Arc::new(Self { sim, life_s: self.life_s, update_context: self.update_context })))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world_frame::unit_overlay::HOLDS;

    /// Overlay names of the mod's states without an overlay definition, so the game draws nothing either: `null` has no
    /// folder, `conditionalstate_1` no file under its name or key.
    const NO_DEFINITION: [&str; 2] = ["null", "conditionalstate_1"];

    #[test]
    fn a_definition_with_two_programs_plays_both_and_one_without_draws_nothing() {
        let vfx = |name: &str| format!(r#"{{"type":"Entity","name":"{name}","components":[{{"type":"VfxDefinitionComponent","filename":"{name}.particles"}}]}}"#);
        let plan = |entities: String| {
            let asset = HOLDS[0];
            let read = move |rel: &str| match rel {
                OVERLAY_TXT => Ok(format!("overlay\tversion\tCharacter\n{}\t0\t{}\n", asset.name, asset.definition.split('/').nth(3).unwrap()).into_bytes()),
                _ if rel == asset.definition => Ok(format!(r#"{{"entities":[{entities}]}}"#).into_bytes()),
                _ => Err(format!("{rel} missing")),
            };
            plans(&read).into_iter().find(|(k, _)| *k == key(asset.id)).unwrap().1
        };
        let both = plan(format!("{},{}", vfx("ring"), vfx("beam"))).unwrap();
        let programs: Vec<_> = both.entries().iter().map(|p| p.program.as_str()).collect();
        assert_eq!((both.program.as_str(), programs), ("ring.particles", vec!["ring.particles", "beam.particles"]));
        assert!(plan(vfx("ring")).unwrap().entries().is_empty(), "one program stays as it was");
        assert!(plan(r#"{"type":"Entity","name":"entity_root","components":[]}"#.into()).unwrap_err().ends_with(": no program"));
    }

    /// Every overlay the mod's states name has a drawing: held (`overlay1`, `overlay2`, the three of `pgsvoverlay`) and
    /// played once (`castoverlay`, `removerlay`).
    #[test]
    #[ignore = "live: needs D2R_MOD_DIR, D2R_GAME and D2R_GAME_FILES"]
    fn every_overlay_of_the_mods_states_has_a_drawing() {
        use crate::world_frame::unit_overlay::{OVERLAY_ASSETS, mod_overlay, mod_overlay_of_skill};
        let names_no_file = |def: &serde_json::Value| {
            let components = def["entities"].as_array().into_iter().flatten().flat_map(|e| e["components"].as_array().into_iter().flatten());
            components.filter_map(|c| c["filename"].as_str()).all(str::is_empty)
        };
        let game = crate::map_particles::generic::census_tests::mount();
        let read = |rel: &str| game.read(rel).map_err(|e| e.0);
        let plans: std::collections::HashMap<_, _> = plans(&read).into_iter().collect();
        let mut undrawn = std::collections::BTreeMap::new();
        let (mut drawn, mut empty) = (0, 0);
        for (row, state) in tsv_rows(&read("data/global/excel/states.txt").unwrap()).into_iter().enumerate() {
            for (column, held) in [("overlay1", true), ("overlay2", true), ("pgsvoverlay", true), ("castoverlay", false), ("removerlay", false)] {
                let Some(name) = state.get(column).filter(|n| !n.is_empty()) else { continue };
                let known = if held { HOLDS.iter() } else { OVERLAY_ASSETS.iter() }.copied().find(|a| a.name.eq_ignore_ascii_case(name));
                let of_skill = || mod_overlay_of_skill(name, row as u16).filter(|_| column == "castoverlay");
                let why = match known.or_else(of_skill).or_else(|| mod_overlay(name, held)) {
                    None => "no definition".to_owned(),
                    Some(asset) => match &plans[&key(asset.id)] {
                        Ok(_) => { drawn += 1; continue }
                        // Many back or front rows of a pair are empty on purpose: the other one draws both.
                        Err(e) if e.ends_with(": no program") && names_no_file(&json_of(&read, asset.definition).unwrap()) => { empty += 1; continue }
                        Err(e) => e.clone(),
                    },
                };
                if !NO_DEFINITION.iter().any(|n| n.eq_ignore_ascii_case(name)) {
                    undrawn.entry(format!("{name} {}: {why}", if held { "held" } else { "once" })).or_insert_with(Vec::new).push(state["state"].clone());
                }
            }
        }
        println!("{drawn} state overlays drawn, {empty} with an empty definition");
        assert!(undrawn.is_empty(), "{} without a drawing:\n{}", undrawn.len(), undrawn.iter().map(|(k, v)| format!("{k} {v:?}")).collect::<Vec<_>>().join("\n"));
    }

    #[test]
    fn warlock_overlay_hit_sounds_match_tables() {
        for id in 87..=94 {
            assert_eq!(
                overlay_hit_sound(id),
                Some(("Energy Shield", "energyshield", "sorceress_energyshield_hit_1"))
            );
        }
        assert_eq!(
            overlay_hit_sound(314),
            Some(("Hex Purge", "hex_purge_explosion", "Warlock_Skill_Hex_Purge_Layer"))
        );
        for id in 316..=323 {
            assert_eq!(
                overlay_hit_sound(id),
                Some(("Psychic Ward", "psychicward", "Warlock_Skill_Psychic_Ward_03"))
            );
        }
        for id in [296u16, 301, 302, 308, 310, 312] {
            assert_eq!(overlay_hit_sound(id), None, "overlay {id} has no StartSound");
        }
    }

    #[test]
    fn installed_unit_overlay_plans_all_resolve() {
        let game = d2r_assets::casc::CascSource::locate().unwrap_or_else(|e| panic!("the installed game: {}", e.0));
        let game = std::sync::Mutex::new(game);
        let read = |rel: &str| game.lock().unwrap().read_raw(rel).map_err(|e| e.0);
        let built = plans(&read);
        let mut errs = Vec::new();
        for (k, r) in &built {
            if let Err(e) = r {
                errs.push(format!("0x{k:08x}: {e}"));
            }
        }
        assert!(errs.is_empty(), "refused overlay_effects plans: {errs:#?}");
        assert_eq!(built.len(), connected_assets().count());
    }
}
