//! What the enabled mods decide about a game: a digest of each of their rule tables and settings files. A host tells
//! its guests, and a guest whose files differ learns which ones before it joins.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// One file with rules: `skills`, `base/skills` or `whirlwind.toml`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Part {
    pub name: String,
    pub digest: u64,
}

/// Tables a player only sees or hears.
const PRESENTATION_TABLES: &[&str] = &["monsounds", "overlay", "skilldesc", "soundenviron", "sounds"];
/// Settings that change nothing in a game: the screen, the sound, or repairs of the original program.
const PRESENTATION_SETTINGS: &[&str] = &[
    "bad-item-log-fix", "client-unit-loop", "descfunc-seconds", "engine-improvements", "engine-stability", "loot-filter",
    "model-texture-remap", "monster-display", "monsterdisplay", "performance-improvements", "room-unit-index",
    "sampling-profiler", "skill-line-merge", "skill-name-params", "snapshot-sounds-fix", "spelldesc-decimals",
    "summon-resist-diag", "tooltip-color-scope", "translation-queue", "transmute-hotkey", "vfx-restart-fix",
];
/// The sections of the loader's own file that hold rules.
const RULE_SECTIONS: &[&str] = &["game_rules", "gold", "player", "shop", "stash"];

/// A 64-bit digest that is the same on every computer. Not a protection against somebody who wants to cheat.
pub fn digest(seed: u64, bytes: &[u8]) -> u64 {
    let mix = |hash: u64, word: u64| {
        let hash = (hash ^ word).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        hash ^ (hash >> 29)
    };
    let (words, rest) = bytes.as_chunks::<8>();
    let hash = words.iter().fold(mix(seed, bytes.len() as u64), |hash, word| mix(hash, u64::from_le_bytes(*word)));
    let mut last = [0; 8];
    last[..rest.len()].copy_from_slice(rest);
    mix(hash, u64::from_le_bytes(last))
}

/// The digest of a text, whatever its line ends.
fn text_digest(bytes: &[u8]) -> u64 {
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    let lines = bytes.split(|&b| b == b'\n').map(|line| line.strip_suffix(b"\r").unwrap_or(line));
    lines.filter(|line| !line.is_empty()).fold(0, digest)
}

fn files(dir: &Path, extension: &str) -> Vec<(String, PathBuf)> {
    let entries = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|entry| entry.path());
    let mut files: Vec<_> = entries
        .filter(|path| path.extension().is_some_and(|e| e.eq_ignore_ascii_case(extension)))
        .filter_map(|path| Some((path.file_stem()?.to_str()?.to_ascii_lowercase(), path)))
        .collect();
    files.sort();
    files
}

/// Comments and the order of the keys do not count.
fn settings_digest(name: &str, text: &str) -> u64 {
    let Ok(mut table) = text.trim_start_matches('\u{feff}').parse::<toml::Table>() else { return digest(0, text.as_bytes()) };
    if name == crate::settings::LOADER_FILE {
        let core = table.remove("d2rcore").and_then(|core| core.try_into::<toml::Table>().ok()).unwrap_or_default();
        table = core.into_iter().filter(|(section, _)| RULE_SECTIONS.contains(&section.as_str())).collect();
    }
    let sorted: BTreeMap<_, _> = table.iter().map(|(key, value)| (key, sorted_text(value))).collect();
    digest(0, format!("{sorted:?}").as_bytes())
}

fn sorted_text(value: &toml::Value) -> String {
    match value {
        toml::Value::Table(table) => {
            let sorted: BTreeMap<_, _> = table.iter().map(|(key, value)| (key, sorted_text(value))).collect();
            format!("{sorted:?}")
        }
        toml::Value::Array(values) => format!("{:?}", values.iter().map(sorted_text).collect::<Vec<_>>()),
        value => value.to_string(),
    }
}

/// The rules of `packages`, by name.
pub fn of_packages(packages: &[PathBuf]) -> Vec<Part> {
    let mut parts = BTreeMap::<String, u64>::new();
    let mut add = |name: String, value: u64| {
        let part = parts.entry(name).or_default();
        *part = digest(*part, &value.to_le_bytes());
    };
    for package in packages {
        let excel = package.join("data/global/excel");
        for (prefix, dir) in [("", excel.clone()), ("base/", excel.join("base"))] {
            for (name, path) in files(&dir, "txt") {
                if !PRESENTATION_TABLES.contains(&name.as_str()) && let Ok(bytes) = std::fs::read(path) {
                    add(format!("{prefix}{name}"), text_digest(&bytes));
                }
            }
        }
        for (name, path) in files(&package.join("d2rloader/config"), "toml") {
            let name = name.strip_prefix(crate::settings::AUTHOR).unwrap_or(&name);
            if !PRESENTATION_SETTINGS.contains(&name) && let Ok(text) = std::fs::read_to_string(path) {
                add(format!("{name}.toml"), settings_digest(name, &text));
            }
        }
    }
    parts.into_iter().map(|(name, digest)| Part { name, digest }).collect()
}

/// The names of the parts that only one side has or that differ.
pub fn differences(ours: &[Part], theirs: &[Part]) -> Vec<String> {
    let find = |parts: &[Part], name: &str| parts.iter().find(|p| p.name == name).map(|p| p.digest);
    let mut names: Vec<_> = ours.iter().chain(theirs).map(|p| &p.name).collect();
    names.sort();
    names.dedup();
    names.into_iter().filter(|name| find(ours, name) != find(theirs, name)).cloned().collect()
}

static PACKAGES: OnceLock<Vec<PathBuf>> = OnceLock::new();

/// Names the enabled mods of this process and starts reading them.
pub fn set_packages(packages: Vec<PathBuf>) {
    if !packages.is_empty() && PACKAGES.set(packages).is_ok() {
        std::thread::spawn(installed);
    }
}

/// The rules of the enabled mods. Empty when nobody named any.
pub fn installed() -> &'static [Part] {
    static PARTS: OnceLock<Vec<Part>> = OnceLock::new();
    PACKAGES.get().map_or(&[], |packages| PARTS.get_or_init(|| of_packages(packages)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn package(name: &str, files: &[(&str, &str)]) -> PathBuf {
        let root = std::env::temp_dir().join(format!("d2-environment-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for (file, text) in files {
            let path = root.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        root
    }

    #[test]
    fn only_a_changed_rule_is_a_difference() {
        const SKILLS: &str = "data/global/excel/skills.txt";
        const WHIRLWIND: &str = "d2rloader/config/celestialrayone.whirlwind.toml";
        const LOADER: &str = "d2rloader/config/d2rloader.toml";
        const SOUNDS: &str = "data/global/excel/sounds.txt";
        let own = package("own", &[
            (SKILLS, "skill\tId\r\nAttack\t0\r\n"),
            (SOUNDS, "a"),
            (WHIRLWIND, "speed = 1\nturn = 2"),
            (LOADER, "[d2rcore.automap]\nshow_area_name = true\n[d2rcore.gold]\nenabled = true"),
        ]);
        let same = package("same", &[
            (SKILLS, "skill\tId\nAttack\t0\n"),
            (SOUNDS, "b"),
            (WHIRLWIND, "# a comment\nturn = 2\nspeed = 1"),
            (LOADER, "[d2rcore.automap]\nshow_area_name = false\n[d2rcore.gold]\nenabled = true"),
        ]);
        let other = package("other", &[
            (SKILLS, "skill\tId\nAttack\t1\n"),
            (WHIRLWIND, "speed = 1\nturn = 3"),
            (LOADER, "[d2rcore.gold]\nenabled = false"),
            ("data/global/excel/base/skills.txt", "skill"),
        ]);
        let parts = |root: &PathBuf| of_packages(std::slice::from_ref(root));
        assert_eq!(parts(&own).len(), 3);
        assert_eq!(differences(&parts(&own), &parts(&same)), Vec::<String>::new());
        assert_eq!(differences(&parts(&own), &parts(&other)), ["base/skills", "d2rloader.toml", "skills", "whirlwind.toml"]);
        for root in [own, same, other] {
            std::fs::remove_dir_all(root).unwrap();
        }
    }
}
