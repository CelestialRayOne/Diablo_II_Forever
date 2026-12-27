//! Retail-row identity of skills: whether a skill id still names the installed game's skill under the mounted overlays.
//! Presenters keyed by a literal skill id use [`retail`] so a repurposed id never triggers the retail presentation.
//!
//! A mod may also keep a skill and give it another number. The renderer therefore has its own numbering: a skill that
//! still looks like the installed game's has its installed number there, and the skill that took that number gets a
//! free one. [`look`] turns a game number into the renderer's, and [`drawn`] does the same for a whole skills.txt.
//! Without overlays both numberings are the same.
use crate::gamefiles::{self, GameFiles};
use crate::Result;
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

const SKILLS: &str = "data/global/excel/skills.txt";
const MISSILES: &str = "data/global/excel/missiles.txt";
const STATES: &str = "data/global/excel/states.txt";

/// skills.txt columns that decide a skill's presentation.
const SKILL_COLUMNS: [&str; 13] = [
    "skill", "cltdofunc", "cltstfunc", "srvmissile", "srvmissilea", "srvmissileb", "srvmissilec", "cltmissile", "cltmissilea",
    "cltmissileb", "cltmissilec", "cltmissiled", "anim",
];
/// skills.txt columns that name a missiles.txt row.
const MISSILE_NAME_COLUMNS: [&str; 9] =
    ["srvmissile", "srvmissilea", "srvmissileb", "srvmissilec", "cltmissile", "cltmissilea", "cltmissileb", "cltmissilec", "cltmissiled"];
/// missiles.txt columns that decide how a missile looks.
const MISSILE_COLUMNS: [&str; 2] = ["pcltdofunc", "pclthitfunc"];

static VANILLA: SkillIdentity = SkillIdentity { retail: Retail::All, moved: None, missiles: None };

#[derive(Debug)]
enum Retail {
    All,
    None,
    Ids(HashSet<u32>),
}

/// The renderer's numbering of the skills, and which numbers hold a skill whose skills.txt row (and the missile rows
/// it names) equal the installed game's.
#[derive(Debug)]
pub struct SkillIdentity {
    retail: Retail,
    /// Game number to renderer number, for the skills where they differ. None: they never differ.
    moved: Option<HashMap<u32, u32>>,
    /// (game number, installed number) of every missile both games name. None: the same everywhere.
    missiles: Option<Vec<(u16, u16)>>,
}

impl SkillIdentity {
    /// Every id is retail (no overlay mounted).
    pub fn vanilla() -> Self {
        Self { retail: Retail::All, moved: None, missiles: None }
    }

    pub(crate) fn vanilla_ref() -> &'static Self {
        &VANILLA
    }

    /// No id is retail (the tables could not be compared).
    pub fn none_retail() -> Self {
        Self { retail: Retail::None, moved: None, missiles: None }
    }

    /// Compares the active tables with the installed ones of `gf`; every id is retail while no overlay is mounted.
    pub fn from_game_files(gf: &GameFiles) -> Result<Self> {
        if !gf.has_overlays() {
            return Ok(Self::vanilla());
        }
        Ok(Self::from_tables(&gf.read(SKILLS)?, &gf.read_base(SKILLS)?, &gf.read(MISSILES)?, &gf.read_base(MISSILES)?))
    }

    /// Compares an active skills.txt / missiles.txt pair with the installed pair.
    pub fn from_tables(active_skills: &[u8], base_skills: &[u8], active_missiles: &[u8], base_missiles: &[u8]) -> Self {
        let (skills, base, missiles, base_missiles) =
            (Table::parse(active_skills), Table::parse(base_skills), Table::parse(active_missiles), Table::parse(base_missiles));
        let base_by_name = base.by_name("skill");
        let active_missile_rows = missiles.by_name("missile");
        let base_missile_rows = base_missiles.by_name("missile");
        let missile_id = |t: &Table, i: usize| t.cell(i, "*id").parse().ok();
        let numbers = active_missile_rows.iter().filter_map(|(name, &a)| Some((missile_id(&missiles, a)?, missile_id(&base_missiles, *base_missile_rows.get(name)?)?))).collect();
        let mut seen = HashSet::new();
        let active: Vec<(u32, usize)> = (0..skills.rows.len()).filter_map(|i| Some((skills.id(i)?, i))).filter(|(id, _)| seen.insert(*id)).collect();
        // (game number, installed number) of every skill that still looks the same
        let mut taken = HashSet::new();
        let kept: Vec<(u32, u32)> = active.iter().filter_map(|&(id, i)| {
            let &b = base_by_name.get(installed_name(&skills.cell(i, "skill").to_ascii_lowercase()))?;
            let same = SKILL_COLUMNS[1..].iter().all(|c| skills.cell(i, c).eq_ignore_ascii_case(base.cell(b, c)))
                && MISSILE_NAME_COLUMNS.iter().map(|c| skills.cell(i, c)).filter(|n| !n.is_empty()).all(|name| {
                    let key = name.to_ascii_lowercase();
                    match (active_missile_rows.get(&key), base_missile_rows.get(&key)) {
                        (Some(&a), Some(&b)) => MISSILE_COLUMNS.iter().all(|c| missiles.cell(a, c) == base_missiles.cell(b, c)),
                        _ => false,
                    }
                });
            let to = base.id(b).filter(|to| same && taken.insert(*to))?;
            Some((id, to))
        }).collect();
        // The skills that sit on those installed numbers move to the numbers left behind.
        let from: HashSet<u32> = kept.iter().map(|k| k.0).collect();
        let mut free: Vec<u32> = from.difference(&taken).copied().collect();
        free.sort_unstable();
        let mut moved: HashMap<u32, u32> = kept.into_iter().filter(|(id, to)| id != to).collect();
        for (id, _) in active.iter().filter(|(id, _)| taken.contains(id) && !from.contains(id)) {
            moved.extend(free.pop().map(|to| (*id, to)));
        }
        Self { retail: Retail::Ids(taken), moved: (!moved.is_empty()).then_some(moved), missiles: Some(numbers) }
    }

    /// The renderer's number of the skill the game calls `id`.
    pub fn look(&self, id: u32) -> u32 {
        self.moved.as_ref().and_then(|m| m.get(&id)).copied().unwrap_or(id)
    }

    /// The installed number of the missile the game calls `id`; 65,535 when the installed game has no such missile.
    /// Missiles keep their own numbers in the tables, because monster chains count on neighbouring rows.
    pub fn installed_missile(&self, id: u16) -> u16 {
        self.missiles.as_ref().map_or(id, |m| m.iter().find(|p| p.0 == id).map_or(u16::MAX, |p| p.1))
    }

    /// The number the game gives installed missile `id`, or 65,535.
    pub fn game_missile(&self, id: u16) -> u16 {
        self.missiles.as_ref().map_or(id, |m| m.iter().find(|p| p.1 == id).map_or(u16::MAX, |p| p.0))
    }

    /// `table` in the renderer's numbering when it is a skills.txt; any other table as it is.
    pub fn drawn<'a>(&self, table: &'a [u8]) -> Cow<'a, [u8]> {
        let Some(moved) = &self.moved else { return Cow::Borrowed(table) };
        let head = &table[..table.iter().position(|&b| b == b'\n').unwrap_or(table.len())];
        let mut cells = head.split(|&b| b == b'\t').map(|c| c.trim_ascii());
        if !cells.next().is_some_and(|c| c.eq_ignore_ascii_case(b"skill")) {
            return Cow::Borrowed(table);
        }
        let Some(column) = cells.position(|c| c.eq_ignore_ascii_case(b"*id")).map(|i| i + 1) else { return Cow::Borrowed(table) };
        let mut out = Vec::with_capacity(table.len());
        for (n, line) in table.split_inclusive(|&b| b == b'\n').enumerate() {
            let mut start = 0;
            for _ in 0..column {
                start += line[start..].iter().position(|&b| b == b'\t').map_or(line.len() - start, |i| i + 1);
            }
            let end = line[start..].iter().position(|b| matches!(b, b'\t' | b'\r' | b'\n')).map_or(line.len(), |i| start + i);
            let to = (n > 0).then(|| std::str::from_utf8(&line[start..end]).ok()?.trim().parse().ok()).flatten().and_then(|id: u32| moved.get(&id));
            match to {
                Some(to) => {
                    out.extend_from_slice(&line[..start]);
                    out.extend_from_slice(to.to_string().as_bytes());
                    out.extend_from_slice(&line[end..]);
                }
                None => out.extend_from_slice(line),
            }
        }
        Cow::Owned(out)
    }

    /// A unit's state machine with the skills of its states in the renderer's numbering.
    pub fn drawn_states(&self, mut machine: serde_json::Value) -> serde_json::Value {
        for state in machine["states"].as_array_mut().into_iter().flatten() {
            if let Some(id) = state["skillIndex"].as_u64().and_then(|id| id.try_into().ok()) {
                state["skillIndex"] = self.look(id).into();
            }
        }
        machine
    }

    /// Whether renderer number `id` holds the installed game's skill.
    pub fn is_retail(&self, id: u32) -> bool {
        match &self.retail {
            Retail::All => true,
            Retail::Ids(ids) => ids.contains(&id),
            Retail::None => false,
        }
    }
}

/// Whether renderer number `id` holds the installed game's skill (true without overlays or game files).
pub fn retail(id: u32) -> bool {
    gamefiles::active().is_none_or(|gf| gf.skill_identity().is_retail(id))
}

/// The renderer's number of the skill the game calls `id`. The client uses it on every skill it hands to the renderer.
pub fn look(id: u32) -> u32 {
    gamefiles::active().map_or(id, |gf| gf.skill_identity().look(id))
}

/// [`SkillIdentity::installed_missile`] of the active game files.
pub fn installed_missile(id: u16) -> u16 {
    gamefiles::active().map_or(id, |gf| gf.skill_identity().installed_missile(id))
}

/// [`SkillIdentity::game_missile`] of the active game files.
pub fn game_missile(id: u16) -> u16 {
    gamefiles::active().map_or(id, |gf| gf.skill_identity().game_missile(id))
}

/// Whether states.txt row `state` still names the installed game's state. Code that knows a state by its number asks this:
/// a mod may put another state in the row.
pub fn installed_state(state: u16) -> bool {
    static MOVED: std::sync::OnceLock<HashSet<u16>> = std::sync::OnceLock::new();
    let Some(files) = gamefiles::active().filter(|f| f.has_overlays()) else { return true };
    let moved = MOVED.get_or_init(|| match (files.read(STATES), files.read_base(STATES)) {
        (Ok(active), Ok(base)) => moved_rows(&active, &base, "state"),
        _ => HashSet::new(),
    });
    !moved.contains(&state)
}

/// The rows whose `column` names something else in `active` than in `base`.
fn moved_rows(active: &[u8], base: &[u8], column: &str) -> HashSet<u16> {
    let (active, base) = (Table::parse(active), Table::parse(base));
    let name = |t: &Table, i: usize| (i < t.rows.len()).then(|| t.cell(i, column).to_ascii_lowercase());
    (0..base.rows.len()).filter(|&i| name(&active, i) != name(&base, i)).filter_map(|i| u16::try_from(i).ok()).collect()
}

/// [`look`] for the 16-bit numbers of the wire.
pub fn look16(id: u16) -> u16 {
    u16::try_from(look(id.into())).unwrap_or(id)
}

/// `table` as the renderer reads it: a skills.txt in the renderer's numbering, any other table unchanged.
pub fn drawn(table: &[u8]) -> Cow<'_, [u8]> {
    gamefiles::active().map_or(Cow::Borrowed(table), |gf| gf.skill_identity().drawn(table))
}

/// [`SkillIdentity::drawn_states`] of the active game files.
pub fn drawn_states(machine: serde_json::Value) -> serde_json::Value {
    match gamefiles::active() {
        Some(gf) => gf.skill_identity().drawn_states(machine),
        None => machine,
    }
}

struct Table {
    columns: HashMap<String, usize>,
    rows: Vec<Vec<String>>,
}

impl Table {
    fn parse(bytes: &[u8]) -> Self {
        let text = String::from_utf8_lossy(bytes);
        let mut lines = text.lines();
        let mut columns = HashMap::new();
        for (i, h) in lines.next().unwrap_or("").split('\t').enumerate() {
            columns.entry(h.trim().to_ascii_lowercase()).or_insert(i);
        }
        let rows = lines.filter(|l| !l.trim().is_empty()).map(|l| l.split('\t').map(|c| c.trim().to_owned()).collect()).collect();
        Self { columns, rows }
    }

    /// Trimmed cell of row `row` in column `column` (lower case); empty when the column or cell is absent.
    fn cell(&self, row: usize, column: &str) -> &str {
        self.columns.get(column).and_then(|&c| self.rows[row].get(c)).map_or("", String::as_str)
    }

    /// The `*Id` of a skills row (None for a row without one, such as the `Expansion` separator).
    fn id(&self, row: usize) -> Option<u32> {
        self.cell(row, "*id").parse().ok()
    }

    /// First row of each non-empty lower-cased `column` value.
    fn by_name(&self, column: &str) -> HashMap<String, usize> {
        let mut map = HashMap::new();
        for i in 0..self.rows.len() {
            let name = self.cell(i, column);
            if !name.is_empty() {
                map.entry(name.to_ascii_lowercase()).or_insert(i);
            }
        }
        map
    }
}

/// The installed name (lower case) of a skill that a mod spells differently.
fn installed_name(name: &str) -> &str {
    match name {
        "werewolf" => "wearwolf",
        "werebear" => "wearbear",
        "townportal oskill" => "townportal o skill",
        name => name,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_row_a_mod_gave_to_another_state_is_no_installed_state() {
        let moved = moved_rows(b"State\t*ID\nshout\t0\nothertaunt\t1\nextra\t2\n", b"State\t*ID\nShout\t0\ntaunt\t1\n", "state");
        assert_eq!(moved, HashSet::from([1]));
    }

    #[test]
    fn a_skill_with_corrected_spelling_keeps_its_look() {
        let skills = |name: &str, id: u32| format!("skill\t*Id\n{name}\t{id}\n").into_bytes();
        let missiles = b"Missile\t*ID\n";
        let identity = SkillIdentity::from_tables(&skills("Werewolf", 595), &skills("Wearwolf", 223), missiles, missiles);
        assert_eq!(identity.look(595), 223);
    }

    #[test]
    fn a_state_machine_follows_the_renderers_numbers() {
        let skills = |id: &str| format!("skill\t*Id\nWhirl\t{id}\nOther\t9\n").into_bytes();
        let missiles = b"Missile\t*ID\n";
        let identity = SkillIdentity::from_tables(&skills("590"), &skills("151"), missiles, missiles);
        let machine = identity.drawn_states(serde_json::json!({"states": [{"skillIndex": 590}, {"skillIndex": -1}, {"skillIndex": 9}]}));
        assert_eq!(machine, serde_json::json!({"states": [{"skillIndex": 151}, {"skillIndex": -1}, {"skillIndex": 9}]}));
    }

    const SKILL_HEAD: &str = "skill\t*Id\tsrvdofunc\tcltdofunc\tsrvstfunc\tcltstfunc\tsrvmissile\tsrvmissilea\tsrvmissileb\tsrvmissilec\tcltmissile\tcltmissilea\tcltmissileb\tcltmissilec\tcltmissiled\tanim\tcalc1";
    const MISSILE_HEAD: &str = "Missile\t*Id\tpSrvDoFunc\tpCltDoFunc\tpSrvHitFunc\tpCltHitFunc\tVel";

    fn skill(name: &str, id: u32, srv: &str, clt: &str, missile: &str, anim: &str) -> String {
        format!("{name}\t{id}\t{srv}\t{clt}\t\t\t{missile}\t\t\t\t{missile}\t\t\t\t\t{anim}\t")
    }

    fn skills(rows: &[String]) -> String {
        let mut text = format!("{SKILL_HEAD}\n");
        for r in rows {
            text += r;
            text.push('\n');
        }
        text
    }

    fn missile(name: &str, srv: &str, clt: &str, srv_hit: &str, clt_hit: &str) -> String {
        format!("{name}\t1\t{srv}\t{clt}\t{srv_hit}\t{clt_hit}\t10")
    }

    fn missiles(rows: &[String]) -> String {
        let mut text = format!("{MISSILE_HEAD}\n");
        for r in rows {
            text += r;
            text.push('\n');
        }
        text
    }

    fn base_skills() -> Vec<String> {
        vec![
            skill("Attack", 0, "1", "1", "", "A1"),
            skill("Fire Bolt", 36, "3", "4", "firebolt", "SC"),
            skill("Teleport", 54, "5", "6", "", "SC"),
            "Expansion\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t".to_owned(),
        ]
    }

    fn base_missiles() -> Vec<String> {
        vec![missile("firebolt", "1", "2", "3", "4"), missile("unused", "9", "9", "9", "9")]
    }

    fn compare(active_skills: &[String], active_missiles: &[String]) -> SkillIdentity {
        SkillIdentity::from_tables(
            skills(active_skills).as_bytes(),
            skills(&base_skills()).as_bytes(),
            missiles(active_missiles).as_bytes(),
            missiles(&base_missiles()).as_bytes(),
        )
    }

    #[test]
    fn vanilla_and_unchanged_tables_are_retail() {
        assert!(SkillIdentity::vanilla().is_retail(u32::MAX));
        let same = compare(&base_skills(), &base_missiles());
        assert!([0, 36, 54].iter().all(|&id| same.is_retail(id)));
        assert!(!same.is_retail(7), "an id with no row is not retail");
    }

    #[test]
    fn none_retail_rejects_every_id() {
        assert!(!SkillIdentity::none_retail().is_retail(0));
    }

    #[test]
    fn a_changed_skill_row_is_not_retail_and_neighbours_stay() {
        let edits: [(&str, String); 4] = [
            ("name", skill("Other Bolt", 36, "3", "4", "firebolt", "SC")),
            ("cltdofunc", skill("Fire Bolt", 36, "3", "8", "firebolt", "SC")),
            ("srvmissile", skill("Fire Bolt", 36, "3", "4", "unused", "SC")),
            ("anim", skill("Fire Bolt", 36, "3", "4", "firebolt", "S1")),
        ];
        for (what, row) in edits {
            let mut active = base_skills();
            active[1] = row;
            let id = compare(&active, &base_missiles());
            assert!(!id.is_retail(36), "{what}");
            assert!(id.is_retail(0) && id.is_retail(54), "{what}: other rows keep their identity");
        }
    }

    #[test]
    fn every_named_column_is_compared() {
        let base = base_skills();
        for (col, name) in SKILL_COLUMNS.iter().enumerate() {
            let mut cells: Vec<String> = base[1].split('\t').map(str::to_owned).collect();
            let at = SKILL_HEAD.split('\t').position(|h| h.eq_ignore_ascii_case(name)).unwrap();
            cells[at].push('x');
            let mut active = base.clone();
            active[1] = cells.join("\t");
            assert!(!compare(&active, &base_missiles()).is_retail(36), "column {col} {name}");
        }
    }

    #[test]
    fn a_changed_missile_row_taints_the_skills_naming_it() {
        for (what, row) in [
            ("clt do", missile("firebolt", "1", "7", "3", "4")),
            ("clt hit", missile("firebolt", "1", "2", "3", "7")),
        ] {
            let id = compare(&base_skills(), &[row, base_missiles()[1].clone()]);
            assert!(!id.is_retail(36), "{what}");
            assert!(id.is_retail(0) && id.is_retail(54), "{what}: skills without that missile stay retail");
        }
        let velocity = compare(&base_skills(), &[format!("{}0", base_missiles()[0]), base_missiles()[1].clone()]);
        assert!(velocity.is_retail(36), "a column outside the compared set does not change identity");
        let removed = compare(&base_skills(), &[base_missiles()[1].clone()]);
        assert!(!removed.is_retail(36), "a named missile missing from the active table");
    }

    #[test]
    fn a_renumbered_skill_keeps_its_looks_under_the_installed_number() {
        // Fire Bolt moved to 453, and a new skill took its 36.
        let active = [skill("Attack", 0, "1", "1", "", "A1"), skill("New", 36, "9", "9", "", "S1"), skill("Teleport", 54, "5", "6", "", "SC"), skill("Fire Bolt", 453, "8", "4", "firebolt", "SC")];
        let id = compare(&active, &base_missiles());
        assert_eq!([0, 36, 54, 453].map(|n| id.look(n)), [0, 453, 54, 36], "one number each");
        assert!(id.is_retail(36) && !id.is_retail(453), "asked in the renderer's numbering");
        let text = skills(&active);
        let drawn = String::from_utf8(id.drawn(text.as_bytes()).into_owned()).unwrap();
        assert_eq!(drawn, text.replace("New\t36", "New\t453").replace("Fire Bolt\t453", "Fire Bolt\t36"));
        let other = missiles(&base_missiles());
        let far = compare(&base_skills(), &[base_missiles()[0].replace("firebolt\t1\t", "firebolt\t900\t")]);
        assert_eq!((far.installed_missile(900), far.game_missile(1), far.installed_missile(1)), (1, 900, u16::MAX));
        assert!(matches!(id.drawn(other.as_bytes()), Cow::Borrowed(_)), "other tables stay");
        assert!(matches!(SkillIdentity::vanilla().drawn(text.as_bytes()), Cow::Borrowed(_)));
    }

    #[test]
    fn missile_names_match_case_insensitively() {
        let mut active = base_skills();
        active[1] = skill("Fire Bolt", 36, "3", "4", "FireBolt", "SC");
        let mut base = base_skills();
        base[1] = skill("Fire Bolt", 36, "3", "4", "FireBolt", "SC");
        let id = SkillIdentity::from_tables(skills(&active).as_bytes(), skills(&base).as_bytes(), missiles(&base_missiles()).as_bytes(), missiles(&base_missiles()).as_bytes());
        assert!(id.is_retail(36));
    }

    #[test]
    fn an_id_absent_from_the_base_is_not_retail() {
        let mut active = base_skills();
        active.push(skill("Mod Skill", 400, "1", "1", "", "SC"));
        let id = compare(&active, &base_missiles());
        assert!(!id.is_retail(400));
        assert!(id.is_retail(36));
    }

    #[test]
    fn ids_follow_the_id_column_not_the_row_position() {
        let mut active = base_skills();
        active.swap(0, 2);
        let id = compare(&active, &base_missiles());
        assert!(id.is_retail(0) && id.is_retail(36) && id.is_retail(54));
    }

    #[test]
    fn headers_and_cells_compare_trimmed_and_case_insensitive_by_header() {
        let active = skills(&base_skills()).replace("srvdofunc", "SrvDoFunc").replace("\t3\t4\t", "\t 3 \t4 \t");
        let id = SkillIdentity::from_tables(active.as_bytes(), skills(&base_skills()).as_bytes(), missiles(&base_missiles()).as_bytes(), missiles(&base_missiles()).as_bytes());
        assert!(id.is_retail(36));
    }

    #[test]
    fn installed_tables_are_retail_against_themselves() {
        let Ok(Some(gf)) = gamefiles::init_from_env() else { return };
        let (skills, missiles) = (gf.read_base(SKILLS).unwrap(), gf.read_base(MISSILES).unwrap());
        let id = SkillIdentity::from_tables(&skills, &skills, &missiles, &missiles);
        let table = Table::parse(&skills);
        let ids: Vec<u32> = (0..table.rows.len()).filter_map(|i| table.id(i)).collect();
        assert!(ids.len() > 200, "installed skills.txt has {} ids", ids.len());
        assert!(ids.iter().all(|&i| id.is_retail(i)));
        assert!(!id.is_retail(u32::MAX));
        assert!(retail(36), "no overlay mounted: retail");
        assert_eq!(look(590), 590);
    }
}
