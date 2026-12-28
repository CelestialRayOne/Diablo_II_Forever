//! Other models for a hero. A mod holds packages in `models/<folder>/`: a `d2rlm.json` with the package's id, its name
//! and one unit file for each class it fits, and the files themselves under `data/hd/character/custom/<id>/`. The look
//! is only a look: the server never reads a package, and a client without it draws the class's own model.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use serde_json::Value;

use crate::data_patch::{AssetOverlayRoot, ModManifest};

pub const FOLDER: &str = "models";
const DESCRIPTION: &str = "d2rlm.json";
/// A picture of the hero, for the form that makes one.
pub const PICTURE: &str = "preview.png";
/// The builtin that tells the players of a game who looks like what.
pub const BUILTIN: &str = "hero-models";
/// Where the files of a package live in the game's file tree.
const HOME: &str = "data/hd/character/custom";
pub const ID_MAX: usize = 32;
const NAME_MAX: usize = 32;
const DESCRIPTION_MAX: u64 = 4 << 20;
const PACKAGES_MAX: usize = 1024;
const FILES_MAX: usize = 65_536;
/// The place name that carries a model in a list of worn items, beside `head`, `tors`, `rarm` and `larm`.
pub const WORN_AS: &str = "hero-model";

pub const CLASSES: [&str; 8] = ["amazon", "sorceress", "necromancer", "paladin", "barbarian", "druid", "assassin", "warlock"];
pub const SLOTS: [&str; 5] = ["helmet", "armor", "weapon", "offhand", "shield"];

/// Shows layers of the model while something is worn, or while it is not.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Part {
    pub name: String,
    pub slot: String,
    pub worn: bool,
    pub layer: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HeroModel {
    pub id: String,
    pub name: String,
    /// The package's folder.
    pub dir: PathBuf,
    /// Unit file of the game and of the character screens, by class.
    pub classes: BTreeMap<String, (String, String)>,
    /// Worn things this model does not show.
    pub hide: Vec<String>,
    pub parts: Vec<Part>,
}

impl HeroModel {
    pub fn fits(&self, class: &str) -> bool {
        self.classes.contains_key(&class.to_ascii_lowercase())
    }

    pub fn unit(&self, class: &str, on_screens: bool) -> Option<&str> {
        let (game, screens) = self.classes.get(&class.to_ascii_lowercase())?;
        Some(if on_screens { screens } else { game })
    }

    pub fn hides(&self, slot: &str) -> bool {
        self.hide.iter().any(|s| s == slot)
    }

    /// The layers to add and to take away with these things worn.
    pub fn layers(&self, worn: impl Fn(&str) -> bool) -> (u32, u32) {
        self.parts.iter().fold((0, 0), |(add, drop), part| {
            if worn(&part.slot) == part.worn { (add | part.layer, drop) } else { (add, drop | part.layer) }
        })
    }
}

/// An id is also a folder name and travels to other players, so only these letters.
pub fn valid_id(id: &str) -> bool {
    (1..=ID_MAX).contains(&id.len()) && id.bytes().all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-'))
}

fn files(dir: &Path, under: &str, out: &mut Vec<String>) -> Result<(), String> {
    for entry in std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))? {
        let entry = entry.map_err(|e| e.to_string())?;
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        let kind = entry.file_type().map_err(|e| e.to_string())?;
        let path = if under.is_empty() { name } else { format!("{under}/{name}") };
        if kind.is_symlink() {
            return Err(format!("{path} is a link"));
        } else if kind.is_dir() {
            files(&entry.path(), &path, out)?;
        } else if out.len() >= FILES_MAX {
            return Err(format!("more than {FILES_MAX} files"));
        } else {
            out.push(path);
        }
    }
    Ok(())
}

fn read(dir: &Path) -> Result<(HeroModel, Vec<String>), String> {
    let file = dir.join(DESCRIPTION);
    if std::fs::metadata(&file).map_err(|e| format!("{DESCRIPTION}: {e}"))?.len() > DESCRIPTION_MAX {
        return Err(format!("{DESCRIPTION} is too large"));
    }
    let bytes = std::fs::read(&file).map_err(|e| format!("{DESCRIPTION}: {e}"))?;
    let json: Value = serde_json::from_slice(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes)).map_err(|e| format!("{DESCRIPTION}: {e}"))?;
    if json["format"].as_u64() != Some(1) {
        return Err("only format 1 is known".into());
    }
    let id = json["id"].as_str().filter(|id| valid_id(id)).ok_or("the id needs 1 to 32 of a-z, 0-9, _ and -")?.to_owned();
    let name: String = json["name"].as_str().unwrap_or(&id).chars().filter(|c| !c.is_control()).take(NAME_MAX).collect();
    let mut model = HeroModel { id, name, dir: dir.to_owned(), ..Default::default() };
    let mut problems = Vec::new();

    let mut held = Vec::new();
    files(dir, "", &mut held)?;
    let home = format!("{HOME}/{}/", model.id);
    if json["replaces"].as_bool() != Some(true) {
        let stray = held.iter().find(|f| !f.starts_with(&home) && !matches!(f.as_str(), DESCRIPTION | PICTURE));
        if let Some(stray) = stray {
            return Err(format!("{stray} is outside {home}, and the package does not say that it replaces files"));
        }
    }
    for (class, files) in json["classes"].as_object().into_iter().flatten() {
        let class = class.to_ascii_lowercase();
        if !CLASSES.contains(&class.as_str()) {
            problems.push(format!("there is no class {class}"));
            continue;
        }
        let unit = |on_screens: bool| {
            let mut named = files.as_object().into_iter().flatten().filter(|(key, _)| (key.as_str() == "frontend") == on_screens);
            named.find_map(|(_, v)| v.as_str().filter(|v| v.ends_with(".json")).map(|v| v.replace('\\', "/").to_ascii_lowercase()))
        };
        let game = files.as_str().map(|f| f.replace('\\', "/").to_ascii_lowercase()).or_else(|| unit(false));
        let Some(game) = game.or_else(|| unit(true)) else {
            problems.push(format!("the class {class} names no unit file"));
            continue;
        };
        if !held.contains(&game) {
            problems.push(format!("the unit file {game} of the class {class} is not in the package"));
            continue;
        }
        let screens = unit(true).filter(|f| held.contains(f)).unwrap_or_else(|| game.clone());
        model.classes.insert(class, (game, screens));
    }
    if json["playable"].as_bool() == Some(true) && model.classes.is_empty() {
        return Err(problems.pop().unwrap_or_else(|| "it is meant to be played but fits no class".into()));
    }
    let equipment = &json["equipment"];
    for slot in equipment["hide"].as_array().into_iter().flatten() {
        match slot.as_str().filter(|s| SLOTS.contains(s)) {
            Some(slot) => model.hide.push(slot.to_owned()),
            None => problems.push(format!("{slot} is not one of {SLOTS:?}")),
        }
    }
    for part in equipment["parts"].as_array().into_iter().flatten() {
        let name = part["name"].as_str().unwrap_or_default().to_owned();
        let show = part["show"].as_str().unwrap_or_default();
        let (slot, worn) = show.strip_prefix("no_").map_or((show, true), |slot| (slot, false));
        let layer = part["layer"].as_u64().and_then(|l| u32::try_from(l).ok()).filter(|l| l.is_power_of_two());
        match layer {
            Some(layer) if SLOTS.contains(&slot) => model.parts.push(Part { name, slot: slot.to_owned(), worn, layer }),
            _ => problems.push(format!("the part {name:?} needs one layer bit and one of {SLOTS:?}, or no_ before it")),
        }
    }
    Ok((model, problems))
}

/// The packages of these mods, a later mod's before an earlier one's of the same id, and what is wrong with them.
pub fn read_packages<'a>(mods: impl IntoIterator<Item = &'a Path>) -> (Vec<HeroModel>, Vec<String>) {
    let (mut found, mut problems) = (BTreeMap::new(), Vec::new());
    for package in mods.into_iter().flat_map(package_folders) {
        match read(&package) {
            _ if found.len() >= PACKAGES_MAX => problems.push(format!("{}: more than {PACKAGES_MAX} hero models", package.display())),
            Ok((model, why)) => {
                problems.extend(why.into_iter().map(|why| format!("hero model {}: {why}", model.id)));
                found.insert(model.id.clone(), model);
            }
            Err(why) => problems.push(format!("hero model in {}: {why}", package.display())),
        }
    }
    (found.into_values().collect(), problems)
}

fn package_folders(of_mod: &Path) -> Vec<PathBuf> {
    let entries = std::fs::read_dir(of_mod.join(FOLDER)).into_iter().flatten().flatten();
    let mut dirs: Vec<PathBuf> = entries.map(|e| e.path()).filter(|p| p.is_dir()).collect();
    dirs.sort();
    dirs
}

/// The folders that put the good packages of a mod into the game's file tree.
pub fn overlays(of_mod: &Path) -> Vec<AssetOverlayRoot> {
    let good = package_folders(of_mod).into_iter().filter(|dir| dir.join("data").is_dir() && read(dir).is_ok());
    good.filter_map(|dir| Some(AssetOverlayRoot { dir: format!("{FOLDER}/{}/data", dir.file_name()?.to_str()?), virtual_prefix: "data".into(), priority: 0 }))
        .collect()
}

/// A mod with models uses the builtin without a word in its manifest, so that the others see the models. It says
/// `enabled = false` in `[config.hero-models]` to be left out, and one that runs another builtin keeps that.
pub(crate) fn show_to_others(manifest: &mut ModManifest, dir: &Path) {
    if manifest.builtin_plugin.is_some() || manifest.is_client_only() || manifest.config.get(BUILTIN).is_some_and(|c| c.get("enabled").is_some()) {
        return;
    }
    if !package_folders(dir).iter().any(|package| package.join(DESCRIPTION).is_file()) {
        return;
    }
    // Models alone are a look: who lacks them may still join.
    manifest.required &= manifest.has_server_content();
    manifest.builtin_plugin = Some(BUILTIN.to_owned());
    manifest.config.enable(BUILTIN);
}

static INSTALLED: RwLock<Option<Arc<Vec<HeroModel>>>> = RwLock::new(None);

/// The packages of this process, set once the mods are known.
pub fn install(models: Vec<HeroModel>) {
    *INSTALLED.write().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(models));
}

pub fn installed() -> Arc<Vec<HeroModel>> {
    INSTALLED.read().unwrap_or_else(|e| e.into_inner()).clone().unwrap_or_default()
}

/// The model a list of worn items names, if it is installed and fits the class.
pub fn worn_model(worn: &[(String, String)], class: &str) -> Option<HeroModel> {
    let (id, _) = worn.iter().find(|(_, place)| place == WORN_AS)?;
    installed().iter().find(|m| m.id == *id && m.fits(class)).cloned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn package(root: &Path, folder: &str, json: &str, files: &[&str]) {
        let dir = root.join(FOLDER).join(folder);
        for file in files {
            let path = dir.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, b"{}").unwrap();
        }
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(DESCRIPTION), json).unwrap();
    }

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("hero-models-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_package_names_its_classes_and_what_it_hides() {
        let root = folder("good");
        let unit = "data/hd/character/custom/knight/knight.json";
        let json = format!(
            r#"{{"format":1,"id":"knight","name":"Old Knight","playable":true,"classes":{{"Paladin":{{"unit":"{unit}"}},"Monk":{{}}}},
            "equipment":{{"hide":["shield","tail"],"parts":[{{"name":"hood","show":"no_helmet","layer":64}},{{"name":"x","show":"helmet","layer":3}}]}}}}"#
        );
        package(&root, "a", &json, &[unit]);
        let (models, problems) = read_packages([root.as_path()]);
        assert_eq!((models.len(), problems.len()), (1, 3), "{problems:?}");
        let knight = &models[0];
        assert_eq!((knight.unit("PALADIN", true), knight.unit("Druid", false)), (Some(unit), None));
        assert!(knight.hides("shield") && !knight.hides("helmet"));
        assert_eq!(knight.layers(|_| false), (64, 0));
        assert_eq!(knight.layers(|slot| slot == "helmet"), (0, 64));
        assert_eq!(overlays(&root).len(), 1);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_mod_with_models_shows_them_to_the_others_unasked() {
        let root = folder("shown");
        let load = |more: &str| {
            std::fs::write(root.join("mod.toml"), format!("id = 'm'\nname = 'M'\n{more}")).unwrap();
            let m = ModManifest::load_from_file(&root.join("mod.toml")).unwrap();
            (m.builtin_plugin.clone(), m.config.get_bool("hero-models.enabled"), m.required)
        };
        assert_eq!(load(""), (None, None, true), "no models yet");
        package(&root, "a", "{}", &[]);
        let shown = |required| (Some(BUILTIN.to_owned()), Some(true), required);
        assert_eq!(load(""), shown(false));
        assert_eq!(load("side = 'server'"), shown(true), "what it does on the server still needs both sides");
        assert_eq!(load("client_only = true"), (None, None, true));
        assert_eq!(load("[config.hero-models]\nenabled = false"), (None, Some(false), true));
        assert_eq!(load("builtin_plugin = 'dev-menu'"), (Some("dev-menu".into()), None, true));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_package_may_not_replace_files_unasked_or_name_what_it_lacks() {
        let root = folder("bad");
        let (own, other) = ("data/hd/character/custom/thief/u.json", "data/hd/character/player/paladin.json");
        let class = |more: &str| format!(r#"{{"format":1,"id":"thief","playable":true{more},"classes":{{"paladin":{{"unit":"{own}"}}}}}}"#);
        package(&root, "stray", &class(""), &[own, other]);
        package(&root, "empty", &class(""), &[]);
        package(&root, "name", r#"{"format":1,"id":"../up"}"#, &[]);
        package(&root, "later", r#"{"format":2,"id":"new"}"#, &[]);
        let (models, problems) = read_packages([root.as_path()]);
        assert_eq!((models.len(), problems.len()), (0, 4), "{problems:?}");
        assert!(overlays(&root).is_empty());
        package(&root, "stray", &class(r#","replaces":true"#), &[]);
        assert_eq!(read_packages([root.as_path()]).0.len(), 1);
        std::fs::remove_dir_all(root).unwrap();
    }
}
