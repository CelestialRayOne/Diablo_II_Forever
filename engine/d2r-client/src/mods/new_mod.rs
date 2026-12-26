//! `new-mod <id> [name]`: makes the folder of a new mod with what every mod needs.

use std::path::{Path, PathBuf};

const FOLDERS: [&str; 3] = ["data/global/excel", "data/local/lng/strings", "d2rloader/config"];

const SETTINGS: &str = "# Rules, limits and developer options of this mod. A value that is not here keeps its default.

[d2rcore.game_rules]

[d2rloader.developer.logs]
# One line for every table and text file that is read.
enabled = true
excel_files = true
json_resources = true
";

/// Makes `<mods>/<id>`. A folder that exists is left alone.
pub fn create(mods: &Path, id: &str, name: &str) -> Result<PathBuf, String> {
    d2_mod::PluginId::new(id).map_err(|_| format!("{id:?} is no id: use letters, digits, '-', '_' and '.'."))?;
    if id.starts_with('.') || id.ends_with('.') {
        return Err(format!("{id:?} is no name for a folder."));
    }
    let dir = mods.join(id);
    if dir.exists() {
        return Err(format!("{} exists already.", dir.display()));
    }
    let failed = |e: std::io::Error| format!("{}: {e}", dir.display());
    for folder in FOLDERS {
        std::fs::create_dir_all(dir.join(folder)).map_err(failed)?;
    }
    let manifest = format!(
        "id = {id:?}\nname = {name:?}\nversion = \"0.1.0\"\ndata_profile = \"d2rloader\"\n\n\
         # Files under data replace the game's files of the same path.\n[[asset_overlays]]\ndir = \"data\"\nvirtual_prefix = \"data\"\n"
    );
    std::fs::write(dir.join("mod.toml"), manifest).map_err(failed)?;
    std::fs::write(dir.join("d2rloader/config/d2rloader.toml"), SETTINGS).map_err(failed)?;
    Ok(dir)
}

pub fn command(mods: Option<PathBuf>, args: &[String]) -> Result<(), String> {
    let (id, name) = match args {
        [id] => (id, id),
        [id, name] => (id, name),
        _ => return Err("d2r-client new-mod <id> [name] [--mods-dir <folder>]".into()),
    };
    let dir = create(&mods.ok_or("There is no mods folder; name one with --mods-dir.")?, id, name)?;
    println!("Made {}. Put changed tables in data/global/excel.", dir.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_mod_loads_and_is_never_written_over() {
        let mods = std::env::temp_dir().join(format!("d2r-new-mod-{}", std::process::id()));
        let dir = create(&mods, "my-mod", "My \"first\" mod").unwrap();
        let manifest = d2_mod::ModManifest::load_from_file(&dir.join("mod.toml")).unwrap();
        assert_eq!((manifest.id.as_str(), manifest.name.as_str(), manifest.enabled), ("my-mod", "My \"first\" mod", true));
        assert_eq!(manifest.data_profile, Some(d2_tables::DataProfile::D2rLoader));
        let (settings, problems) = d2_tables::GameSettings::read(&dir).unwrap().unwrap();
        assert!(problems.is_empty() && settings.logs.on(d2_tables::logs::Subject::Tables), "{problems:?}");
        assert!(create(&mods, "my-mod", "Again").is_err());
        assert!(create(&mods, "../out", "Out").is_err() && create(&mods, "..", "Up").is_err());
        std::fs::remove_dir_all(&mods).unwrap();
    }
}
