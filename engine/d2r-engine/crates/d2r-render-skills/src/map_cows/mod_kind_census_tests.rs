use super::*;
use std::path::{Path, PathBuf};

type ReadResult = std::result::Result<Vec<u8>, String>;

/// One census row: how a `monstats.txt` row resolves and loads through `KindActors::load_tier_body_at`.
#[derive(Debug, Default)]
struct Row {
    id: String,
    token: String,
    entity: String,
    status: String,
    state_machine: Option<String>,
    bindings: usize,
    bindings_differing: usize,
    variant_table: Option<String>,
    variant_entry: Option<usize>,
    variant_identity: Option<bool>,
    custom_shift_entries: usize,
    object_effects: usize,
    vfx_defs: usize,
    moved: usize,
}

fn components<'a>(def: &'a Value) -> impl Iterator<Item = &'a Value> {
    def["entities"].as_array().into_iter().flatten().flat_map(|e| e["components"].as_array().into_iter().flatten())
}

fn count_components(def: &Value, ty: &str) -> usize {
    components(def).filter(|c| c["type"] == ty).count()
}

fn first_filename(def: &Value, ty: &str) -> Option<String> {
    components(def).find(|c| c["type"] == ty).and_then(|c| c["filename"].as_str()).map(str::to_owned)
}

/// (bindings, bindings whose first bound clip differs from the state's own mode name).
fn binding_counts(state: &Value) -> (usize, usize) {
    let mut total = 0;
    let mut differing = 0;
    for row in state["states"].as_array().into_iter().flatten() {
        let mode = row["name"].as_str().and_then(|n| n.strip_prefix("State_")).or(row["_name"].as_str()).unwrap_or("");
        for clip in row["animationBindings"].as_object().into_iter().flat_map(|b| b.values()).filter_map(|b| b.as_array()?.first()?.as_str()) {
            total += 1;
            differing += usize::from(!clip.eq_ignore_ascii_case(mode));
        }
    }
    (total, differing)
}

/// The mod overlay mounted over the installed game files: a file the mod dir carries wins.
fn overlay_read(mod_dir: PathBuf) -> impl Fn(&str) -> ReadResult {
    move |rel: &str| {
        let file = mod_dir.join(rel.to_ascii_lowercase());
        if file.is_file() {
            return std::fs::read(&file).map_err(|e| format!("{rel}: {e}"));
        }
        d2r_assets::gamefiles::require().read_io(rel).map_err(|e| format!("{rel}: {e}"))
    }
}

fn token_map(read: &dyn Fn(&str) -> ReadResult) -> BTreeMap<String, String> {
    let mj: Value = serde_json::from_slice(&read("data/hd/character/monsters.json").expect("monsters.json")).expect("monsters.json parses");
    mj.as_object().into_iter().flatten().filter_map(|(k, v)| Some((k.to_ascii_lowercase(), v.as_str()?.to_owned()))).collect()
}

fn census_row(read: &dyn Fn(&str) -> ReadResult, ms: &str, ms2: &str, id: &str, token: &str) -> Row {
    let entity_path = entity_path(token);
    let mut row = Row { id: id.into(), token: token.into(), entity: entity_path.clone(), ..Row::default() };
    let Ok(bytes) = read(&entity_path) else {
        row.status = "WITHHELD: entity not in overlay".into();
        return row;
    };
    let def: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    row.object_effects = count_components(&def, "ObjectEffectDefinitionComponent");
    row.vfx_defs = count_components(&def, "VfxDefinitionComponent");
    row.state_machine = components(&def).find(|c| c["type"] == "UnitRootComponent").and_then(|c| c["state_machine_filename"].as_str()).map(str::to_owned);
    if let Some(sm) = row.state_machine.as_deref().and_then(|p| read(p).ok()).and_then(|b| serde_json::from_slice::<Value>(&b).ok()) {
        (row.bindings, row.bindings_differing) = binding_counts(&sm);
    }
    let (kind, _) = crate::map_monsters::kind_from_tables(UnitKind::blank(id, token), ms, ms2);
    if let Ok(Some((path, entry, identity))) = variant_identity(&bytes, read, kind.trans_lvl) {
        row.variant_table = Some(path);
        row.variant_entry = Some(entry);
        row.variant_identity = Some(identity);
    } else {
        row.variant_table = first_filename(&def, "VariantDefinitionComponent");
    }
    row.custom_shift_entries = row.variant_table.as_deref().and_then(|p| read(p).ok()).and_then(|b| serde_json::from_slice::<Value>(&b).ok()).map_or(0, |t| t["customColorShiftEntries"].as_array().map_or(0, Vec::len));
    row.status = match KindActors::load_tier_body_at(read, kind, 0, true, entity_path) {
        Ok((actors, _)) => {
            row.moved = actors.set.skeleton().moved.len();
            check_moved_parts(id, &actors.set);
            "Ok".into()
        }
        Err(why) => format!("WITHHELD: {}", why.into_reason().chars().take(160).collect::<String>()),
    };
    row
}

/// The bones of every monster are posed as without moved parts, and a moved part is the bone's skin matrix times its own.
fn check_moved_parts(id: &str, set: &ActorSet) {
    let s = set.skeleton();
    let (clip, animation) = &set.clips()[0];
    let pose = set.pose_matrices(clip, animation.duration * 0.5).unwrap();
    let parents: Vec<i32> = s.bones.iter().map(|b| b.parent).collect();
    let inverse: Vec<_> = s.bones.iter().map(|b| b.inverse).collect();
    let plain = d2r_animation::build_pose(&parents, &inverse, &pose.local).unwrap();
    assert!(pose.world == plain.world && pose.skin[..s.bones.len()] == plain.skin[..], "{id}: bones");
    assert_eq!(pose.skin.len(), s.bones.len() + s.moved.len(), "{id}");
    for (moved, skin) in s.moved.iter().zip(&pose.skin[s.bones.len()..]) {
        let want = moved.bone.map_or(moved.part, |bone| d2r_animation::multiply(&plain.skin[bone as usize], &moved.part));
        assert_eq!(*skin, want, "{id}");
    }
}

/// The parts of ESR's monsters take the size and place their entity gives them, with their shadows.
#[test]
#[ignore = "installed game files (D2R_GAME_FILES) and a mod overlay (D2R_MOD_DIR)"]
fn mod_parts_with_a_transform_are_moved() {
    let read = overlay_read(PathBuf::from(std::env::var_os("D2R_MOD_DIR").expect("D2R_MOD_DIR")));
    let load = |token: &str, read: &dyn Fn(&str) -> ReadResult| {
        let (actors, _) = KindActors::load_tier_body(read, UnitKind::blank(token, token), 0, true).unwrap_or_else(|e| panic!("{token}: {e}"));
        let clip = actors.set.clips()[0].0.clone();
        let (_, meshes) = actors.set.skin(&clip, 0.).unwrap();
        let drawn: Vec<_> = meshes.iter().map(|m| (m["mesh"].as_str().unwrap().to_owned(), m["posed_bounds"].clone())).collect();
        (actors, drawn)
    };
    // The same monsters without the transforms of their models.
    let still = |rel: &str| {
        let bytes = read(rel)?;
        if !rel.starts_with("data/hd/character/enemy/") || !rel.ends_with(".json") { return Ok(bytes) }
        let Ok(mut def) = serde_json::from_slice::<Value>(&bytes) else { return Ok(bytes) };
        for entity in def["entities"].as_array_mut().into_iter().flatten() {
            let Some(components) = entity["components"].as_array_mut() else { continue };
            if components.iter().any(|c| c["type"] == "ModelDefinitionComponent") {
                components.retain(|c| c["type"] != "TransformDefinitionComponent");
            }
        }
        Ok(serde_json::to_vec(&def).unwrap())
    };
    let size = |bounds: &Value| {
        let at = |i: usize, axis: usize| bounds[i * 3 + axis].as_f64().unwrap() as f32;
        [0, 1, 2].map(|axis| (at(0, axis), at(1, axis)))
    };
    // The place and size of the one part that differs, then of all others.
    for (token, one, others) in [
        ("treasuregoblin", Some(([-0.5, 2., -0.4], [0.5; 3])), ([0.; 3], [1.15; 3])),
        ("electrocuter", Some(([0.; 3], [1.; 3])), ([0.; 3], [1.8; 3])),
        ("spiderling", None, ([0.; 3], [0.35; 3])),
        ("quillbear1", None, ([0.; 3], [2.2, 2.1, 2.1])),
        // Its models take only its position: the root's 0.8 is taken back out.
        ("doomsdayangel", None, ([0.; 3], [1.; 3])),
    ] {
        let (moved, with) = load(token, &read);
        let (unmoved, without) = load(token, &still);
        assert_eq!(with.len(), without.len(), "{token}");
        assert!(moved.set.raw_decode_error() < 0.01, "{token}: a mesh is scaled twice, {}", moved.set.raw_decode_error());
        assert_eq!(moved.set.do_not_inherit_rotation, token == "doomsdayangel", "{token}");
        // Masked fur has no shadow, moved or not.
        assert!(!moved.set.casters.is_empty() && moved.set.caster_withheld.is_empty(), "{token}: {:?}", moved.set.caster_withheld);
        assert_eq!(moved.set.casters.len(), unmoved.set.casters.len(), "{token}: shadows");
        let mut ones = 0;
        for ((model, a), (_, b)) in with.iter().zip(&without) {
            println!("{token} {model}: {a} was {b}");
            let is = |(at, scale): ([f32; 3], [f32; 3])| size(a).into_iter().zip(size(b)).enumerate().all(|(axis, ((lo, hi), (lo0, hi0)))| {
                let near = |v: f32, v0: f32| (v - (v0 * scale[axis] + at[axis])).abs() < 0.01 * (1. + v.abs());
                near(lo, lo0) && near(hi, hi0)
            });
            ones += usize::from(one.is_some_and(is));
            assert!(is(others) || one.is_some_and(is), "{token} {model}");
        }
        assert_eq!(ones > 0, one.is_some(), "{token}: the part that differs");
    }
}

fn row_json(r: &Row) -> Value {
    json!({
        "id": r.id, "token": r.token, "entity": r.entity, "status": r.status,
        "stateMachine": r.state_machine, "bindings": r.bindings, "bindingsDifferingFromModeName": r.bindings_differing,
        "variantTable": r.variant_table, "variantEntry": r.variant_entry, "variantIdentity": r.variant_identity,
        "customColorShiftEntries": r.custom_shift_entries,
        "movedBones": r.moved, "objectEffectComponents": r.object_effects, "vfxDefinitionComponents": r.vfx_defs,
    })
}

fn out_path() -> PathBuf {
    std::env::var_os("D2R_KIND_CENSUS_OUT").map(PathBuf::from).unwrap_or_else(|| {
        let exe = std::env::current_exe().expect("test exe");
        // <target>/<profile>/deps/<exe>
        exe.ancestors().nth(3).unwrap_or(Path::new(".")).join("kind-census.json")
    })
}

/// Every `monstats.txt` row whose `monsters.json` token resolves in the mod overlay, through `load_tier_body_at`.
#[test]
#[ignore = "installed game files (D2R_GAME_FILES) and a mod overlay (D2R_MOD_DIR)"]
fn mod_kind_census() {
    let mod_dir = PathBuf::from(std::env::var_os("D2R_MOD_DIR").expect("D2R_MOD_DIR"));
    let read = overlay_read(mod_dir.clone());
    let ms = String::from_utf8_lossy(&read("data/global/excel/monstats.txt").unwrap()).into_owned();
    let ms2 = String::from_utf8_lossy(&read("data/global/excel/monstats2.txt").unwrap()).into_owned();
    let tokens = token_map(&read);
    let mut lines = ms.lines();
    let id_col = lines.next().unwrap().split('\t').position(|h| h == "Id").expect("Id column");
    let mut wanted = Vec::new();
    for line in lines {
        let id = line.split('\t').nth(id_col).unwrap_or("").trim();
        if id.is_empty() || id == "Expansion" {
            continue;
        }
        // Without an entry the game takes the Id as it is.
        let token = tokens.get(&id.to_ascii_lowercase()).cloned().unwrap_or_else(|| id.to_ascii_lowercase());
        if read(&entity_path(&token)).is_ok() {
            wanted.push((id.to_owned(), token));
        }
    }
    const WORKERS: usize = 4;
    let mut rows: Vec<Row> = std::thread::scope(|s| {
        let workers: Vec<_> = (0..WORKERS)
            .map(|n| {
                let (wanted, ms, ms2, mod_dir) = (&wanted, &ms, &ms2, mod_dir.clone());
                s.spawn(move || {
                    let read = overlay_read(mod_dir);
                    wanted.iter().skip(n).step_by(WORKERS).map(|(id, token)| census_row(&read, ms, ms2, id, token)).collect::<Vec<_>>()
                })
            })
            .collect();
        workers.into_iter().flat_map(|w| w.join().unwrap()).collect()
    });
    rows.sort_by(|a, b| a.id.cmp(&b.id));
    let ok = rows.iter().filter(|r| r.status == "Ok").count();
    let identity = rows.iter().filter(|r| r.variant_identity == Some(true)).count();
    let non_identity = rows.iter().filter(|r| r.variant_identity == Some(false)).count();
    let summary = json!({
        "rows": rows.len(), "ok": ok, "withheld": rows.len() - ok,
        "distinctTokens": rows.iter().map(|r| r.token.as_str()).collect::<std::collections::BTreeSet<_>>().len(),
        "withStateMachine": rows.iter().filter(|r| r.state_machine.is_some()).count(),
        "variantIdentity": identity, "variantNonIdentity": non_identity,
        "withCustomColorShifts": rows.iter().filter(|r| r.custom_shift_entries > 0).count(),
        "objectEffectComponents": rows.iter().map(|r| r.object_effects).sum::<usize>(),
        "vfxDefinitionComponents": rows.iter().map(|r| r.vfx_defs).sum::<usize>(),
    });
    let report = json!({"summary": summary, "rows": rows.iter().map(row_json).collect::<Vec<_>>()});
    let out = out_path();
    std::fs::write(&out, serde_json::to_vec_pretty(&report).unwrap()).expect("write census report");
    println!("KIND_CENSUS {summary} -> {}", out.display());
    // A kind may only be left out when the game has nothing to draw for it: no effect, and no file for its models.
    let drawable = |row: &&Row| {
        let def: Value = serde_json::from_slice(&read(&row.entity).unwrap()).unwrap();
        components(&def).any(|c| c["filename"].as_str().is_some_and(|file| match c["type"].as_str() {
            Some("ModelDefinitionComponent") => d2r_assets::actor::diagnostic_lod_path(file, 0).is_ok_and(|path| read(&path).is_ok()),
            Some("VfxDefinitionComponent" | "ObjectEffectDefinitionComponent") => !file.is_empty(),
            _ => false,
        }))
    };
    let left_out: Vec<_> = rows.iter().filter(|r| r.status != "Ok").filter(drawable).map(|r| format!("{}: {}", r.id, r.status)).collect();
    assert!(left_out.is_empty(), "left out though the game draws them:\n{}", left_out.join("\n"));
}

/// ESR's Storm Obelisk has no model: the game draws its ball of lightning, two units below the unit's root.
#[test]
#[ignore = "installed game files (D2R_GAME_FILES) and a mod overlay (D2R_MOD_DIR)"]
fn a_monster_that_is_only_an_effect_loads() {
    let read = overlay_read(PathBuf::from(std::env::var_os("D2R_MOD_DIR").expect("D2R_MOD_DIR")));
    let (actors, _) = KindActors::load_tier_body(&read, UnitKind::blank("stormobelisk", "stormobelisk"), 0, true).unwrap();
    assert_eq!((actors.set.mesh_count(), actors.ambient_specs.len()), (0, 1));
    let (attach, bone) = actors.ambient_attach[0].expect("the effect has a place of its own");
    assert_eq!((attach.world(None, &d2r_animation::identity())[13], bone), (-2., None));
    assert!(actors.view_h > 1., "it is seen at the edge of the view: {}", actors.view_h);
    // The flames of a hydra stand on its necks.
    let (hydra, _) = KindActors::load_tier_body(&read, UnitKind::blank("hydra4", "hydra4"), 0, true).unwrap();
    assert!(hydra.ambient_attach.len() >= 4 && hydra.ambient_attach.iter().all(|a| a.is_some_and(|(_, bone)| bone.is_some())));
}
