//! What the game says about terror zones: the areas that calm down, the areas struck, and a Herald on the hunt.

use crate::wire::TerrorNews;
use d2r_map::generation::automap::{TerrorEntry, TerrorNames};

/// A line of the game takes at most this many bytes of area names (exe `1413aeda0`).
const LINE: usize = 0x200;
/// One of these sounds with a group whose levelgroups.txt `Effect` is 1, the Moo Moo Farm (exe `1400d93d0`).
const EFFECT_SOUNDS: [&str; 3] = ["moo_attack_1", "moo_hit_1", "moo_death_1"];

/// The hints that a zone ends soon: seconds before its end and the tier of the text, from desecratedzones.json.
#[derive(Default)]
pub struct Warnings {
    rows: Vec<(u64, u64)>,
    /// The end of the zone and the time when it was last looked at.
    seen: Option<(u64, u64)>,
}

impl Warnings {
    pub fn load() -> Self {
        let rows = d2r_assets::gamefiles::active()
            .and_then(|files| files.read("data/hd/global/excel/desecratedzones.json").ok())
            .map_or_else(Vec::new, |bytes| Self::rows(&bytes));
        Self { rows, seen: None }
    }

    fn rows(bytes: &[u8]) -> Vec<(u64, u64)> {
        let json: serde_json::Value = serde_json::from_slice(bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes)).unwrap_or_default();
        json["desecrated_zones"][0]["warnings"].as_array().into_iter().flatten()
            .filter_map(|row| Some((row["announce_time_minutes"].as_u64()? * 60, row["tier"].as_u64()?)))
            .collect()
    }

    /// The text due at `now` (exe `140093a00`, `1413b2940`). One who comes later than a hint does not get it.
    pub fn due(&mut self, zone_ends: u64, now: u64) -> Option<String> {
        let (_, before) = self.seen.replace((zone_ends, now)).filter(|seen| seen.0 == zone_ends)?;
        let at = |row: &&(u64, u64)| zone_ends.saturating_sub(row.0);
        let (_, tier) = self.rows.iter().filter(|row| at(row) > before && at(row) <= now).max_by_key(at)?;
        // The other text, for a break between zones, has no use: a zone follows at once.
        (1..=3).contains(tier).then(|| format!("DesecratedWarningDeactivatingTier{tier}"))
    }
}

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
    fn a_zone_warns_three_times_before_it_ends() {
        let json = br#"{"desecrated_zones": [{"warnings": [{"announce_time_minutes": 10, "tier": 1}, {"announce_time_minutes": 5, "tier": 2},
            {"announce_time_minutes": 1, "tier": 3}, {"announce_time_minutes": 0, "tier": 0}]}]}"#;
        let told = |from: u64, step: usize| {
            let mut warnings = Warnings { rows: Warnings::rows(json), seen: None };
            (from..=3700).step_by(step).filter_map(|now| Some((now, warnings.due(3600, now)?.pop()?))).collect::<Vec<_>>()
        };
        assert_eq!(told(0, 1), [(3000, '1'), (3300, '2'), (3540, '3')]);
        assert_eq!(told(3100, 1), [(3300, '2'), (3540, '3')], "one who comes later");
        assert_eq!(told(2900, 650), [(3550, '3')], "only the last one after a pause");
        let mut warnings = Warnings { rows: Warnings::rows(json), seen: None };
        assert_eq!((warnings.due(3600, 2999), warnings.due(7200, 6700)), (None, None), "the next zone starts anew");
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
        let mut warnings = Warnings::load();
        let hints: Vec<_> = (0..=3600).filter_map(|now| warnings.due(3600, now)).map(|key| text(&key)).collect();
        assert_eq!(hints.len(), 3, "{hints:?}");
        let sounds = d2r_assets::gamefiles::active().unwrap().read("data/global/excel/sounds.txt").unwrap();
        let sounds = String::from_utf8_lossy(&sounds).into_owned();
        assert!(EFFECT_SOUNDS.iter().all(|name| sounds.lines().any(|row| row.split('\t').next() == Some(name))));
    }
}
