//! What the game says about terror zones: the areas that calm down, the areas struck, and a Herald on the hunt.

use crate::wire::TerrorNews;
use d2r_map::generation::automap::{TerrorEntry, TerrorNames};

/// A line of the game takes at most this many bytes of area names (exe `1413aeda0`).
const LINE: usize = 0x200;
/// One of these sounds with a group whose levelgroups.txt `Effect` is 1, the Moo Moo Farm (exe `1400d93d0`).
const EFFECT_SOUNDS: [&str; 3] = ["moo_attack_1", "moo_hit_1", "moo_death_1"];

pub fn load_names() -> Option<TerrorNames> {
    let files = d2r_assets::gamefiles::active()?;
    let read = |path: &str| files.read(path).map_err(|e| e.to_string());
    let names = read("data/global/excel/levels.txt")
        .and_then(|levels| TerrorNames::from_tables(&levels, &read("data/global/excel/levelgroups.txt")?));
    names.inspect_err(|e| eprintln!("terror zones: no level names ({e}); no announcement")).ok()
}

/// The chat lines of `news`, and the sound of a special group in it. `draw` picks one of so many.
pub fn tell(news: &TerrorNews, names: &TerrorNames, text: &dyn Fn(&str) -> String, draw: impl FnOnce(usize) -> usize)
    -> (Vec<String>, Option<&'static str>)
{
    let gone: Vec<u32>;
    let told: Vec<(&str, &[u32])> = match news {
        TerrorNews::Zones { before, now } => {
            gone = before.iter().copied().filter(|level| !now.contains(level)).collect();
            vec![("BaseRemoveDesecratedFormat", &gone), ("BaseDesecratedFormat", now)]
        }
        TerrorNews::Herald(level) if names.entries(&[*level]).iter().all(|&e| names.key(e).is_empty()) => {
            return (vec![text("DesecratedZoneUniqueSpawned")], None);
        }
        TerrorNews::Herald(level) => vec![("DesecratedZoneUniqueSpawnedLevel", std::slice::from_ref(level))],
    };
    let mut lines = Vec::new();
    let mut special = false;
    for (format, levels) in told {
        let entries: Vec<TerrorEntry> = names.entries(levels).into_iter().filter(|&e| !names.key(e).is_empty()).collect();
        if entries.is_empty() {
            continue;
        }
        special |= matches!(news, TerrorNews::Zones { .. }) && entries.iter().any(|&e| names.special(e));
        let areas = list(&entries.iter().map(|&e| text(names.key(e))).collect::<Vec<_>>(), text);
        lines.extend(text(format).replacen("%s", &areas, 1).split('\n').map(str::to_owned));
    }
    (lines, special.then(|| EFFECT_SOUNDS[draw(EFFECT_SOUNDS.len())]))
}

/// The areas as one text, with a line break where a line is full.
fn list(areas: &[String], text: &dyn Fn(&str) -> String) -> String {
    match areas {
        [one] => text("DesecratedSingleLevelFormat").replacen("%s", one, 1),
        [one, two] => text("DesecratedTwoLevelsFormat").replacen("%s", one, 1).replacen("%s", two, 1),
        _ => {
            let (mut out, mut line) = (String::new(), 0);
            for (i, area) in areas.iter().enumerate() {
                let last = i + 1 == areas.len();
                let format = if last { "DesecratedManyLevelsListLastFormat" } else { "DesecratedManyLevelsListEntryFormat" };
                let mut entry = text(format).replacen("%s", area, 1);
                if i + 2 < areas.len() {
                    entry += &text("DesecratedManyLevelsListDivider");
                }
                if line + entry.len() >= LINE {
                    out.push('\n');
                    line = 0;
                }
                line += entry.len();
                out += &entry;
            }
            out
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(key: &str) -> String {
        match key {
            "BaseDesecratedFormat" => "strike %s!",
            "BaseRemoveDesecratedFormat" => "fade from %s.",
            "DesecratedZoneUniqueSpawnedLevel" => "hunted in %s!",
            "DesecratedSingleLevelFormat" | "DesecratedManyLevelsListEntryFormat" => "<%s>",
            "DesecratedTwoLevelsFormat" => "<%s> and <%s>",
            "DesecratedManyLevelsListLastFormat" => ", and <%s>",
            "DesecratedManyLevelsListDivider" => ", ",
            name => name,
        }
        .to_owned()
    }

    fn names() -> TerrorNames {
        let groups = b"LevelGroupId\tParentLevelGroupId\tCompleteThreshold\tEffect\tNameString\nNull\t\t\t\t\nCow\t\t100\t1\tFarm\nCave\t\t100\t\tCave\n";
        let mut levels = "Name\tId\tLevelName\tLevelGroup\nNull\t0\t\t\nCows\t1\tCows\tCow\nCave 1\t2\tCave 1\tCave\nCave 2\t3\tCave 2\tCave\n".to_owned();
        for id in 4..40 {
            levels += &format!("Field\t{id}\tLong Field Name {id}\t\n");
        }
        TerrorNames::from_tables(levels.as_bytes(), groups).unwrap()
    }

    fn lines(news: TerrorNews) -> Vec<String> {
        tell(&news, &names(), &text, |_| 0).0
    }

    #[test]
    fn a_rotation_names_what_calms_and_what_is_struck() {
        let zones = |before: &[u32], now: &[u32]| lines(TerrorNews::Zones { before: before.to_vec(), now: now.to_vec() });
        assert_eq!(zones(&[], &[2, 3]), ["strike <Cave>!"]);
        assert_eq!(zones(&[2, 3], &[3, 4]), ["fade from <Cave 1>.", "strike <Cave 2> and <Long Field Name 4>!"]);
        assert_eq!(zones(&[4], &[4, 5, 6, 7]),
            ["strike <Long Field Name 4>, <Long Field Name 5>, <Long Field Name 6>, and <Long Field Name 7>!"]);
        assert_eq!(zones(&[4], &[]), ["fade from <Long Field Name 4>."]);
        let long = zones(&[], &(4..40).collect::<Vec<_>>());
        assert_eq!(long.len(), 2, "a full line breaks");
        assert!(long[0].starts_with("strike <Long Field Name 4>, ") && long[1].ends_with(", and <Long Field Name 39>!"));
        assert_eq!(lines(TerrorNews::Herald(2)), ["hunted in <Cave 1>!"]);
        assert_eq!(lines(TerrorNews::Herald(99)), ["DesecratedZoneUniqueSpawned"], "a level without a name");
    }

    #[test]
    fn only_a_group_with_an_effect_sounds() {
        let sound = |now: &[u32]| tell(&TerrorNews::Zones { before: vec![], now: now.to_vec() }, &names(), &text, |of| of - 1).1;
        assert_eq!(sound(&[1, 4]), Some("moo_death_1"));
        assert_eq!(sound(&[2, 3]), None);
    }

    #[test]
    #[ignore = "needs the installed game files"]
    fn esr_has_the_words_and_the_sounds() {
        d2r_assets::gamefiles::require();
        let strings = crate::wire::strings::ClassicStrings::installed();
        let names = load_names().unwrap();
        let text = |key: &str| strings.key(key).unwrap_or_else(|| panic!("no text {key}")).to_owned();
        let (lines, sound) = tell(&TerrorNews::Zones { before: vec![2, 3, 4], now: vec![39] }, &names, &text, |_| 0);
        assert_eq!((lines.len(), sound), (2, Some("moo_attack_1")), "{lines:?}");
        // ESR's name for the cow level.
        assert!(lines[1].contains("a non-existent level"), "{lines:?}");
        assert!(tell(&TerrorNews::Herald(2), &names, &text, |_| 0).0[0].contains("Blood Moor"));
        let sounds = d2r_assets::gamefiles::active().unwrap().read("data/global/excel/sounds.txt").unwrap();
        let sounds = String::from_utf8_lossy(&sounds).into_owned();
        assert!(EFFECT_SOUNDS.iter().all(|name| sounds.lines().any(|row| row.split('\t').next() == Some(name))));
    }
}
