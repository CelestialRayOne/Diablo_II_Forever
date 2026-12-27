//! Skills and missiles the engine knows by name.
//!
//! The rules name a row by its position in the base game. A mod can put the same row elsewhere, so the names are
//! looked up when the tables load. Without a change the numbers stay as they are.

use std::collections::{BTreeMap, BTreeSet};

use crate::table::Table;

/// Base number and name. A second name after `|` is what a mod calls the same skill.
const SKILLS: &[(i32, &str)] = &[
    (6, "Magic Arrow"),
    (10, "Jab"),
    (12, "Multiple Shot"),
    (13, "Dodge"),
    (14, "Power Strike"),
    (18, "Avoid"),
    (19, "Impale"),
    (22, "Guided Arrow"),
    (24, "Charged Strike"),
    (26, "Strafe"),
    (27, "Immolation Arrow"),
    (29, "Evade"),
    (30, "Fend"),
    (34, "Lightning Strike"),
    (36, "Fire Bolt"),
    (38, "Charged Bolt"),
    (41, "Inferno"),
    (43, "Telekinesis"),
    (44, "Frost Nova"),
    (47, "Fire Ball"),
    (49, "Lightning"),
    (51, "Fire Wall"),
    (52, "Enchant"),
    (53, "Chain Lightning"),
    (54, "Teleport"),
    (55, "Glacial Spike"),
    (56, "Meteor|Meteor Shower"),
    (57, "Thunder Storm"),
    (59, "Blizzard"),
    (60, "Chilling Armor"),
    (64, "Frozen Orb"),
    (69, "Skeleton Mastery"),
    (71, "Dim Vision"),
    (77, "Terror"),
    (83, "Poison Explosion"),
    (90, "IronGolem|Iron Golem"),
    (96, "Sacrifice"),
    (97, "Smite"),
    (106, "Zeal"),
    (107, "Charge"),
    (111, "Vengeance"),
    (112, "Blessed Hammer"),
    (116, "Conversion"),
    (121, "Fist of the Heavens"),
    (124, "Redemption"),
    (126, "Bash"),
    (130, "Howl"),
    (132, "Leap"),
    (133, "Double Swing"),
    (138, "Shout"),
    (139, "Stun"),
    (140, "Double Throw"),
    (143, "Leap Attack"),
    (144, "Concentrate"),
    (145, "Iron Skin"),
    (146, "Battle Cry"),
    (147, "Frenzy"),
    (149, "Battle Orders"),
    (150, "Grim Ward"),
    (151, "Whirlwind"),
    (152, "Berserk"),
    (154, "War Cry"),
    (155, "Battle Command"),
    (164, "AndrialSpray"),
    (170, "VampireFirewall"),
    (188, "PrimeFirewall"),
    (197, "DiabWall"),
    (199, "DiabPrison"),
    (203, "DesertTurret"),
    (215, "MonFrenzy"),
    (221, "Raven"),
    (222, "Plague Poppy"),
    (223, "Wearwolf|Werewolf"),
    (224, "Shape Shifting"),
    (225, "Firestorm"),
    (226, "Oak Sage"),
    (227, "Summon Spirit Wolf"),
    (228, "Wearbear|Werebear"),
    (229, "Molten Boulder"),
    (230, "Arctic Blast"),
    (231, "Cycle of Life"),
    (232, "Feral Rage"),
    (233, "Maul"),
    (234, "Eruption"),
    (235, "Cyclone Armor"),
    (236, "Heart of Wolverine"),
    (237, "Summon Fenris"),
    (238, "Rabies"),
    (239, "Fire Claws"),
    (240, "Twister"),
    (241, "Vines"),
    (242, "Hunger"),
    (243, "Shock Wave"),
    (244, "Volcano"),
    (245, "Tornado"),
    (246, "Spirit of Barbs"),
    (247, "Summon Grizzly"),
    (248, "Fury"),
    (249, "Armageddon"),
    (250, "Hurricane"),
    (251, "Fire Trauma"),
    (252, "Claw Mastery"),
    (253, "Psychic Hammer"),
    (254, "Tiger Strike"),
    (255, "Dragon Talon"),
    (256, "Shock Field"),
    (257, "Blade Sentinel"),
    (258, "Quickness"),
    (259, "Fists of Fire"),
    (260, "Dragon Claw"),
    (261, "Charged Bolt Sentry"),
    (262, "Wake of Fire Sentry"),
    (263, "Weapon Block"),
    (264, "Cloak of Shadows"),
    (265, "Cobra Strike"),
    (266, "Blade Fury"),
    (267, "Fade"),
    (268, "Shadow Warrior"),
    (269, "Claws of Thunder"),
    (270, "Dragon Tail"),
    (271, "Lightning Sentry"),
    (272, "Inferno Sentry"),
    (273, "Mind Blast"),
    (274, "Blades of Ice"),
    (275, "Dragon Flight"),
    (276, "Death Sentry"),
    (277, "Blade Shield"),
    (278, "Venom"),
    (279, "Shadow Master"),
    (280, "Royal Strike|Phoenix Strike"),
    (281, "Wake Of Destruction Sentry"),
    (292, "Teleport 2"),
    (306, "BoltSentry"),
    (311, "mon inferno sentry"),
    (312, "mon death sentry"),
    (313, "sentry lightning"),
    (318, "Baal Cold Missiles"),
    (321, "CountessFirewall"),
    (324, "death sentry ltng"),
    (328, "BloodLordFrenzy"),
    (330, "Imp Teleport"),
    (338, "NecromageMissile"),
    (373, "Summon Goatman"),
    (374, "Demonic Mastery"),
    (375, "Death Mark"),
    (376, "Summon Tainted"),
    (377, "Summon Defiler"),
    (378, "Blood Oath"),
    (379, "Engorge"),
    (380, "Blood Boil"),
    (381, "Consume"),
    (382, "Bind Demon"),
    (383, "Levitate"),
    (384, "Eldritch Blast"),
    (385, "Hex Bane"),
    (386, "Hex Siphon"),
    (387, "Psychic Ward"),
    (388, "Echoing Strike"),
    (389, "Hex Purge"),
    (390, "Blade Warp"),
    (391, "Cleave"),
    (392, "Mirrored Blades"),
    (393, "Sigil Lethargy"),
    (394, "Ring of Fire"),
    (395, "Miasma Bolt"),
    (396, "Sigil Rancor"),
    (397, "Enhanced Entropy"),
    (398, "Flame Wave"),
    (399, "Miasma Chains"),
    (400, "Sigil Death"),
    (401, "Apocalypse"),
    (402, "Abyss"),
    (403, "Sigil Death Explosion"),
    (404, "Hex Purge Explosion"),
    (405, "Health Link"),
    (406, "Cold Fissure"),
    (407, "Korlic's Leap Attack"),
    (408, "Cold Enchant"),
    (409, "Lightning Enchant"),
    (410, "Talic's Whirlwind"),
    (411, "Townportal O Skill|Townportal Oskill"),
    (412, "Fire Twisters"),
    (413, "Colossal Volcano"),
    (414, "Colossal Thunder Storm"),
    (415, "UberAncientsHeal"),
    (416, "Goatman Stun"),
    (417, "Goatman Frenzy|Frenzy Goat"),
    (418, "Goatman Berserk|Berserk Goat"),
    (419, "Cleave Goat|Goatman Cleave"),
    (420, "Tainted Resist Fire"),
    (421, "Tainted Fire Bolt"),
    (422, "Tainted Fire Ball|Fire Ball Tainted"),
    (423, "Talic's Fire Pierce"),
];

/// These functions act the same under any name. `srvdofunc` and the base skill that has it.
const MOVES: &[(i32, i32)] = &[(27, 54), (52, 275), (67, 107), (76, 151), (77, 132), (78, 143), (164, 391)];

const MISSILES: &[(i32, &str)] = &[
    (689, "ringoffire"),
    (690, "flamewave"),
    (696, "miasmachainscloud"),
    (697, "miasmabolt"),
    (705, "miasmaboltcloud"),
    (708, "flamewaveunveiling"),
    (711, "miasmachainsmaker"),
    (712, "miasmachains"),
    (713, "miasmachainscloudmaker"),
    (722, "apocalypse"),
    (723, "binddemonchannelmaker"),
    (724, "binddemonchannel"),
    (726, "ice crack 1"),
];

/// One table's moves. A row that is not listed keeps its number.
#[derive(Clone, Debug, Default)]
struct Moves {
    /// Base number to the row that has the name now. -1 when no row has it.
    now: BTreeMap<i32, i32>,
    /// Row now to base number.
    base: BTreeMap<i32, i32>,
    /// Base numbers whose row is something else now.
    taken: BTreeSet<i32>,
}

impl Moves {
    fn new<'a>(known: &[(i32, &str)], names: impl Iterator<Item = &'a str>) -> Self {
        let mut rows = BTreeMap::new();
        for (row, name) in names.enumerate() {
            rows.entry(name.trim().to_ascii_lowercase()).or_insert(row as i32);
        }
        let mut out = Self::default();
        for &(base, name) in known {
            let now = name.split('|').find_map(|name| rows.get(&name.to_ascii_lowercase()).copied()).unwrap_or(-1);
            if now == base {
                continue;
            }
            out.now.insert(base, now);
            out.taken.insert(base);
            if now >= 0 {
                out.base.insert(now, base);
            }
        }
        out
    }

    fn now(&self, base: i32) -> i32 {
        self.now.get(&base).copied().unwrap_or(base)
    }

    fn base(&self, row: i32) -> i32 {
        match self.base.get(&row) {
            Some(&base) => base,
            None if self.taken.contains(&row) => -1,
            None => row,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct FixedRows {
    skills: Moves,
    missiles: Moves,
}

impl FixedRows {
    /// A table where only these skills moved: base number and row.
    pub fn moved(skills: &[(i32, i32)]) -> Self {
        let mut out = Self::default();
        for &(base, now) in skills {
            out.skills.now.insert(base, now);
            out.skills.base.insert(now, base);
            out.skills.taken.insert(base);
        }
        out
    }

    pub fn new(skills: &Table, missiles: &Table) -> Self {
        let mut out = Self {
            skills: Moves::new(SKILLS, skills.records().into_iter().map(|row| skills.get(row, "skill"))),
            missiles: Moves::new(MISSILES, missiles.records().into_iter().map(|row| missiles.get(row, "Missile"))),
        };
        if out.skills.now.is_empty() {
            return out;
        }
        for (id, row) in skills.records().into_iter().enumerate() {
            let func = skills.get(row, "srvdofunc").trim().parse().unwrap_or(0);
            if let Some(&(_, base)) = MOVES.iter().find(|&&(known, _)| known == func) {
                out.skills.base.entry(id as i32).or_insert(base);
            }
        }
        out
    }

    /// The row that holds base skill `base` now, or -1.
    pub fn skill(&self, base: i32) -> i32 {
        self.skills.now(base)
    }

    /// The base number of skill row `row`, or -1 for a row that only took over a known number.
    pub fn base_skill(&self, row: i32) -> i32 {
        self.skills.base(row)
    }

    pub fn missile(&self, base: usize) -> usize {
        usize::try_from(self.missiles.now(base as i32)).unwrap_or(usize::MAX)
    }

    pub fn base_missile(&self, row: usize) -> usize {
        i32::try_from(row).ok().and_then(|row| usize::try_from(self.missiles.base(row)).ok()).unwrap_or(usize::MAX)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_moved_row_is_found_by_name_and_its_old_number_is_not_mistaken_for_it() {
        let known = [(1, "Cleave"), (2, "Abyss"), (3, "Ring of Fire")];
        let rows = Moves::new(&known, ["Attack", "Cold Enchant", "Abyss", "Other", "cleave"].into_iter());
        assert_eq!([1, 2, 3, 0].map(|base| rows.now(base)), [4, 2, -1, 0]);
        assert_eq!([4, 2, 1, 3, 0].map(|row| rows.base(row)), [1, 2, -1, -1, 0]);
    }

    #[test]
    fn without_tables_every_number_stays() {
        let rows = FixedRows::default();
        assert_eq!((rows.skill(382), rows.base_skill(382), rows.missile(722), rows.base_missile(722)), (382, 382, 722, 722));
    }

    #[test]
    #[ignore = "requires D2_SERVER_ESR_MODS_DIR"]
    fn esr_rows_are_found() {
        let excel = std::path::PathBuf::from(std::env::var_os("D2_SERVER_ESR_MODS_DIR").unwrap()).join("esr/data/global/excel");
        let read = |name: &str| Table::parse(name, &std::fs::read(excel.join(name)).unwrap());
        let rows = FixedRows::new(&read("skills.txt"), &read("missiles.txt"));
        let skills = [(54, 479), (90, 510), (107, 536), (132, 560), (151, 590), (280, 660), (382, 692), (391, 669), (392, 693), (405, 1487), (417, 1481), (419, 1480)];
        for (base, now) in skills {
            assert_eq!((rows.skill(base), rows.base_skill(now)), (now, base));
        }
        assert_eq!((rows.missile(723), rows.missile(724), rows.missile(722)), (3900, 3901, 3927));
        // Rows with the old numbers are other skills in ESR.
        for row in [54, 107, 151, 373, 382, 391, 405] {
            assert_eq!(rows.base_skill(row), -1);
        }
    }
}
