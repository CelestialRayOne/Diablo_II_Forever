//! The other models of heroes: which one the own hero has, kept in a small file beside his save, and which ones the
//! other players of the game have, over the mod channel of the `hero-models` package.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use d2_mod::hero_models::{WORN_AS, installed, valid_id};
use d2_mod::net::builtin_wire::hero_models::{decode_wears, encode_choice};
use d2_mod::{HookFlow, LifecycleWorldEnter, LifecycleWorldLeave, ModContext, ModNetSender, ModNetTarget, ModPlugin, ModResult, Phase, PluginMetadata};

use super::package::PackageId;

/// The file beside a save. Not `with_extension`: a name may hold a dot.
fn beside(save: &Path) -> PathBuf {
    let mut name = save.as_os_str().to_owned();
    name.push(".model");
    name.into()
}

/// Built-in plugin name shared with the server side of the package.
pub const MOD_ID: &str = "hero-models";
/// Players remembered in one game.
const PLAYERS_MAX: usize = 256;

#[derive(Default)]
struct State {
    /// The save of the hero in the game, and his model.
    save: Option<PathBuf>,
    own: Option<String>,
    others: BTreeMap<u32, String>,
    sender: Option<Arc<dyn ModNetSender>>,
}

static STATE: Mutex<State> = Mutex::new(State { save: None, own: None, others: BTreeMap::new(), sender: None });

fn state() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(PoisonError::into_inner)
}

impl State {
    fn tell(&self) {
        let Some(sender) = &self.sender else { return };
        let Some(channel) = sender.channel_for_mod(MOD_ID) else { return };
        if let Err(why) = sender.send_mod_message(ModNetTarget::Server, channel, &encode_choice(self.own.as_deref())) {
            eprintln!("hero models: the own model was not sent: {why}");
        }
    }

    fn heard(&mut self, frame: &[u8]) {
        match decode_wears(frame) {
            Some((unit, Some(model))) if self.others.len() < PLAYERS_MAX || self.others.contains_key(&unit) => {
                self.others.insert(unit, model);
            }
            Some((unit, None)) => drop(self.others.remove(&unit)),
            _ => {}
        }
    }
}

/// The model kept beside `save`.
pub fn kept(save: &Path) -> Option<String> {
    let text = std::fs::read_to_string(beside(save)).ok()?;
    Some(text.trim()).filter(|id| valid_id(id)).map(str::to_owned)
}

/// Keeps a hero's model beside his save. The class's own model needs no file.
pub fn keep(save: &Path, model: Option<&str>) {
    let file = beside(save);
    let done = match model {
        Some(id) => std::fs::write(&file, id),
        None => std::fs::remove_file(&file).or_else(|e| if e.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(e) }),
    };
    if let Err(e) = done {
        crate::notices::tell(crate::notices::Level::Warning, format!("The hero's model was not kept in {}: {e}", file.display()));
    }
}

/// The hero in `save` goes into a game.
pub fn plays(save: &Path) {
    let mut state = state();
    state.own = kept(save);
    state.save = Some(save.to_owned());
    #[cfg(d2r_world_host)]
    d2r_render::world_host::client::set_other_model(state.own.as_deref().is_some_and(|id| installed().iter().any(|m| m.id == id)));
}

/// `(id, name)` of the models that fit a class.
pub fn fitting(class: &str) -> Vec<(String, String)> {
    installed().iter().filter(|m| m.fits(class)).map(|m| (m.id.clone(), m.name.clone())).collect()
}

/// Adds a hero's model to what he wears, for the drawing.
pub fn dress(worn: &mut Vec<(String, String)>, model: Option<String>) {
    worn.extend(model.map(|id| (id, WORN_AS.to_owned())));
}

/// The model of another player's unit.
pub fn of_unit(unit: u32) -> Option<String> {
    state().others.get(&unit).cloned()
}

pub fn own() -> Option<String> {
    state().own.clone()
}

/// `/model <id>` or `/model off` in a game: changes the own hero's model and keeps it. Without a word it lists them.
pub fn command(words: &str) -> String {
    let models = installed();
    let wanted = words.trim().to_ascii_lowercase();
    if wanted.is_empty() {
        let ids: Vec<_> = models.iter().map(|m| m.id.as_str()).collect();
        return if ids.is_empty() { "No hero models are installed.".into() } else { format!("Hero models: {}. /model off for your own.", ids.join(", ")) };
    }
    let model = match wanted.as_str() {
        "off" => None,
        id => match models.iter().find(|m| m.id == id) {
            Some(model) => Some(model),
            None => return format!("There is no hero model {id}."),
        },
    };
    let mut state = state();
    state.own = model.map(|m| m.id.clone());
    if let Some(save) = &state.save {
        keep(save, state.own.as_deref());
    }
    state.tell();
    match model {
        Some(m) => format!("Your hero looks like {} now. A Sorceress changes in the next game.", m.name),
        None => "Your hero has the look of the class again.".into(),
    }
}

struct HeroModels {
    package: PackageId,
}

pub fn plugin() -> Box<dyn ModPlugin> {
    Box::new(HeroModels { package: PackageId::default() })
}

impl ModPlugin for HeroModels {
    fn metadata(&self) -> PluginMetadata {
        PluginMetadata::new(MOD_ID, MOD_ID, "1.0.0")
    }

    fn on_enable(&mut self, ctx: &mut ModContext) -> ModResult<()> {
        self.package.bind(ctx);
        let sender = ctx.net_sender().map(|sender| self.package.sender(MOD_ID, sender));
        ctx.register_hook::<LifecycleWorldEnter, _>(Phase::After, 0, move |_| {
            let mut state = state();
            state.sender = sender.clone();
            state.tell();
            HookFlow::Continue
        });
        ctx.register_hook::<LifecycleWorldLeave, _>(Phase::After, 0, |_| {
            let mut state = state();
            state.sender = None;
            state.others.clear();
            HookFlow::Continue
        });
        Ok(())
    }

    fn on_disable(&mut self, _ctx: &mut ModContext) -> ModResult<()> {
        self.package.unbind();
        let mut state = state();
        state.sender = None;
        state.others.clear();
        Ok(())
    }

    fn on_net_message(&mut self, _ctx: &mut ModContext, _sender: u32, _channel: u16, frame: &[u8]) -> ModResult<()> {
        state().heard(frame);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use d2_mod::net::builtin_wire::hero_models::encode_wears;

    #[test]
    fn a_model_is_kept_beside_the_save_and_goes_with_it() {
        let dir = std::env::temp_dir().join(format!("hero-model-kept-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let save = dir.join("Hero.d2s");
        assert_eq!(kept(&save), None);
        keep(&save, Some("knight"));
        assert_eq!(kept(&save).as_deref(), Some("knight"));
        std::fs::write(beside(&save), "../up").unwrap();
        assert_eq!(kept(&save), None);
        keep(&save, None);
        keep(&save, None);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        std::fs::remove_dir(&dir).unwrap();
    }

    #[test]
    fn the_server_tells_who_wears_what() {
        let mut state = State::default();
        state.heard(&encode_wears(7, Some("knight")));
        state.heard(&encode_wears(8, Some("thief")));
        state.heard(&encode_wears(8, None));
        state.heard(b"\x02junk");
        assert_eq!(state.others, [(7, "knight".to_owned())].into());
        for unit in 0..1000 {
            state.heard(&encode_wears(unit, Some("knight")));
        }
        assert_eq!(state.others.len(), PLAYERS_MAX);
    }

    /// A hero with another model, made here out of the installed game's own files: only the light armour, and a head
    /// of its own under the package's folder.
    #[cfg(d2r_world_host)]
    #[test]
    #[ignore = "mounts files for the whole process; run it alone, with the installed game"]
    fn another_model_loads_and_a_missing_one_leaves_the_own() {
        use d2_mod::hero_models as installed_models;
        use d2r_render::world_host::others::prepare;

        d2r_assets::gamefiles::init_from_env().expect("installed game data");
        let root = std::env::var_os("D2R_ROOT").map_or_else(|| ".".into(), PathBuf::from);
        let files = d2r_assets::gamefiles::active().unwrap();
        let mod_dir = std::env::temp_dir().join(format!("hero-model-installed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&mod_dir);
        let home = "data/hd/character/custom/test_knight";
        let package = mod_dir.join("models/knight");
        std::fs::create_dir_all(package.join(home)).unwrap();
        let mut unit: serde_json::Value = serde_json::from_slice(&files.read("data/hd/character/player/paladin.json").unwrap()).unwrap();
        let parts = unit["entities"].as_array_mut().unwrap();
        parts.retain(|p| !p["name"].as_str().is_some_and(|n| n.ends_with("_med") || n.ends_with("_hvy")));
        let mut components = parts.iter_mut().flat_map(|p| p["components"].as_array_mut().unwrap());
        let head = components.find(|c| c["filename"].as_str().is_some_and(|f| f.ends_with("/head.model"))).unwrap();
        let from = head["filename"].as_str().unwrap().to_owned();
        let to = format!("{home}/face.model");
        head["filename"] = to.as_str().into();
        for lod in 0..5 {
            let level = |path: &str| path.replace(".model", &format!("_lod{lod}.model"));
            if let Ok(bytes) = files.read(&level(&from)) {
                std::fs::write(package.join(level(&to)), bytes).unwrap();
            }
        }
        std::fs::write(package.join(home).join("paladin.json"), serde_json::to_vec(&unit).unwrap()).unwrap();
        let description = format!(
            r#"{{"format":1,"id":"test_knight","playable":true,"classes":{{"paladin":{{"unit":"{home}/paladin.json"}}}},"equipment":{{"hide":["shield"]}}}}"#
        );
        std::fs::write(package.join("d2rlm.json"), description).unwrap();

        let (models, problems) = installed_models::read_packages([mod_dir.as_path()]);
        assert!(models.len() == 1 && problems.is_empty(), "{problems:?}");
        installed_models::install(models);
        let mut manifest = d2_mod::ModManifest::parse_toml("id = 'm'\nname = 'M'").unwrap();
        manifest.asset_overlays = installed_models::overlays(&mod_dir);
        files.mount_overlays(&d2_mod::resolve_asset_overlays([(mod_dir.as_path(), &manifest)]).unwrap()).unwrap();

        let worn = |model: Option<&str>| {
            let items = [("plt", "tors"), ("ssd", "rarm"), ("buc", "larm")].into_iter().chain(model.map(|m| (m, WORN_AS)));
            items.map(|(a, b)| (a.to_owned(), b.to_owned())).collect::<Vec<_>>()
        };
        let paladin = 3;
        let looks = [(paladin, None), (paladin, Some("test_knight")), (paladin, Some("nobody")), (1, Some("test_knight"))];
        let looks = prepare(&root, &looks.map(|(class, model)| (class, worn(model)))).unwrap();
        println!("{}", looks.join("\n"));
        assert!(looks[0].contains("items 2 "));
        assert!(looks[1].contains("model test_knight") && looks[1].contains("items 1 "), "its shield is hidden");
        assert_eq!(looks[2], looks[0], "a model nobody has is the class's own");
        assert!(!looks[3].contains("test_knight"), "it fits no sorceress");

        // The character screen dresses him from the same list.
        use d2r_render::world_host::frontend::specs::stage_specs_lobby_confirmed;
        let live = ("Knight".to_owned(), "Paladin".to_owned(), [0xff; 11], [0xff; 11], Vec::new(), 1);
        for (model, shown) in [(None, false), (Some("test_knight"), true)] {
            let kept = vec![model.map(|m: &str| (m.to_owned(), WORN_AS.to_owned())).into_iter().collect()];
            let (stages, _) = stage_specs_lobby_confirmed(&root, true, false, false, std::slice::from_ref(&live), &kept).unwrap();
            let entity = &stages.iter().flat_map(|s| &s.heroes).next().unwrap().hero.entity;
            assert_eq!(entity.contains("/custom/test_knight/"), shown, "{entity}");
        }

        // A package whose files are gone after the start still leaves a hero to see.
        std::fs::remove_file(package.join(home).join("paladin.json")).unwrap();
        let looks = prepare(&root, &[(paladin, worn(Some("test_knight")))]).unwrap();
        assert!(!looks[0].contains("test_knight"));
        std::fs::remove_dir_all(&mod_dir).unwrap();
    }
}
