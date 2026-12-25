//! Ascendancies: one of several classes above the class, whose five tiers each give bonuses.
//! The server applies these rules and the client's window shows them.

use toml::{Table, Value};

use crate::settings::GameSettings;

pub const TIERS: usize = 5;
/// Bits of the progress stat after the five tiers.
pub const LICH_KING: i32 = 1 << 5;
pub const ONCE_ASCENDED: i32 = 1 << 6;

/// One property with the values of its modifier.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Modifier {
    pub code: String,
    pub param: i32,
    pub min: i32,
    pub max: i32,
}

impl Modifier {
    /// `code=value`, `code[param]=value` or either with `min..max`.
    fn parse(text: &str) -> Option<Self> {
        let (name, value) = text.split_once('=')?;
        let number = |text: &str| text.trim().parse::<i32>().ok();
        let (min, max) = match value.split_once("..") {
            Some((min, max)) => (number(min)?, number(max)?),
            None => (number(value)?, number(value)?),
        };
        let (code, param) = match name.trim().strip_suffix(']').and_then(|name| name.split_once('[')) {
            Some((code, param)) => (code, number(param)?),
            None => (name.trim(), 0),
        };
        Some(Self { code: code.to_owned(), param, min, max })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Ascendancy {
    pub name: String,
    pub title: String,
    /// The side of the portrait. The text takes the other one.
    pub image_right: bool,
    pub tiers: [Vec<Modifier>; TIERS],
    pub texts: [Vec<String>; TIERS],
}

/// Bosses whose death gives everyone in their level a tier.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Trigger {
    /// The bit of the progress stat.
    pub gives: i32,
    pub monsters: Vec<i32>,
    pub difficulty: Option<u8>,
    /// All of `monsters` have to die within so many frames.
    pub all_within: Option<i32>,
    pub above_life: i32,
}

/// Bosses whose death marks everyone in their level for a while.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Credit {
    pub monsters: Vec<i32>,
    pub difficulty: Option<u8>,
    pub skill: u32,
    pub level: i32,
    pub state: u32,
    pub value: i32,
    /// The value for a boss with more life than this, in 256ths.
    pub above: Option<(i32, i32)>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Ascendancies {
    pub chosen: u16,
    pub progress: u16,
    pub soulstones: u16,
    pub orb: u16,
    /// The state that holds the bonuses.
    pub state: u32,
    pub soulstone_item: String,
    pub soulstone_cap: i32,
    pub soulstone_tier: Option<usize>,
    pub renounce_clears: [bool; 2],
    pub class_skills: Vec<String>,
    pub lich_king: Vec<Modifier>,
    pub credit_stat: u32,
    pub credit_frames: i32,
    pub tier_header: String,
    pub next_tier: Vec<String>,
    pub lich_king_tip: String,
    /// Ascend, renounce and the question before renouncing.
    pub labels: [String; 3],
    pub notice_seconds: i32,
    pub sounds: [String; 2],
    pub all: Vec<Ascendancy>,
    pub triggers: Vec<Trigger>,
    pub credits: Vec<Credit>,
}

/// The four saved values of a character.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Own {
    /// Counted from 1. 0 is none.
    pub chosen: i32,
    pub progress: i32,
    pub soulstones: i32,
    pub orb: i32,
}

fn list(table: &Table, key: &str) -> Vec<String> {
    table.get(key).and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect()
}

fn text(table: &Table, key: &str) -> String {
    table.get(key).and_then(Value::as_str).unwrap_or_default().to_owned()
}

fn number(table: &Table, key: &str) -> Option<i32> {
    table.get(key)?.as_integer().and_then(|v| i32::try_from(v).ok())
}

fn monsters(table: &Table) -> Vec<i32> {
    table.get("monsters").and_then(Value::as_array).into_iter().flatten().filter_map(|v| i32::try_from(v.as_integer()?).ok()).collect()
}

fn modifiers(table: &Table, key: &str) -> Vec<Modifier> {
    list(table, key).iter().filter_map(|text| Modifier::parse(text)).collect()
}

fn difficulty(table: &Table) -> Option<u8> {
    number(table, "difficulty").and_then(|v| u8::try_from(v).ok())
}

impl Ascendancies {
    /// `None` without the plugin's settings.
    pub fn read(settings: &GameSettings) -> Option<Self> {
        let main = settings.plugin("ascendancies", "ascendancies")?;
        let file = settings.plugin("ascendancies", "")?;
        let blocks = |key: &str| file.get(key).and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_table);
        let stat = |key: &str| number(main, key).and_then(|v| u16::try_from(v).ok());
        let yes = |key: &str| main.get(key).and_then(Value::as_bool).unwrap_or(true);
        let tier = |table: &Table, key: &str| number(table, key).and_then(|v| usize::try_from(v).ok()).filter(|v| (1..=TIERS).contains(v));
        let all: Vec<Ascendancy> = blocks("ascendancy").map(|block| Ascendancy {
            name: text(block, "name"),
            title: text(block, "title"),
            image_right: text(block, "image_side") != "left",
            tiers: std::array::from_fn(|t| modifiers(block, &format!("tier{}", t + 1))),
            texts: std::array::from_fn(|t| list(block, &format!("text{}", t + 1))),
        }).collect();
        let triggers = blocks("trigger").filter_map(|block| {
            let lich_king = block.get("lich_king").and_then(Value::as_bool) == Some(true);
            Some(Trigger {
                gives: if lich_king { LICH_KING } else { 1 << (tier(block, "tier")? - 1) },
                monsters: monsters(block),
                difficulty: difficulty(block),
                all_within: number(block, "all_within_frames").filter(|&v| v > 0),
                above_life: number(block, "min_maxhp").unwrap_or(-1),
            })
        }).collect();
        let credits = blocks("kill_credit").filter_map(|block| Some(Credit {
            monsters: monsters(block),
            difficulty: difficulty(block),
            skill: u32::try_from(number(block, "skill")?).ok()?,
            level: number(block, "level").unwrap_or(1),
            state: u32::try_from(number(block, "state")?).ok()?,
            value: number(block, "value")?,
            above: number(block, "maxhp_above").filter(|&v| v > 0).zip(number(block, "value_above")),
        })).collect();
        Some(Self {
            chosen: stat("ascendancy_stat")?,
            progress: stat("progress_stat")?,
            soulstones: stat("soulstone_stat")?,
            orb: stat("orb_stat")?,
            state: u32::try_from(number(main, "bonus_state")?).ok()?,
            soulstone_item: text(main, "soulstone_item"),
            soulstone_cap: number(main, "soulstone_cap").unwrap_or(10),
            soulstone_tier: tier(main, "soulstone_tier"),
            renounce_clears: ["renounce_clears_soulstones", "renounce_clears_lich_king"].map(yes),
            class_skills: list(main, "class_skill_properties"),
            lich_king: modifiers(main, "lich_king"),
            credit_stat: number(main, "kill_check_stat").and_then(|v| u32::try_from(v).ok()).unwrap_or(508),
            credit_frames: number(main, "kill_credit_frames").unwrap_or(1500),
            tier_header: text(main, "tier_header"),
            next_tier: list(main, "next_tier"),
            lich_king_tip: text(main, "lich_king_tip"),
            labels: ["ascend_label", "renounce_label", "confirm_text"].map(|key| text(main, key)),
            notice_seconds: number(main, "notice_seconds").unwrap_or(5),
            sounds: ["ascend_sound", "renounce_sound"].map(|key| text(main, key)),
            all,
            triggers,
            credits,
        }).filter(|all| !all.all.is_empty())
    }

    /// `own` is a character's own value of a stat, without items.
    pub fn own(&self, own: &impl Fn(u16) -> i32) -> Own {
        let chosen = own(self.chosen);
        Own {
            chosen: if usize::try_from(chosen).is_ok_and(|at| at <= self.all.len()) { chosen } else { 0 },
            progress: own(self.progress),
            soulstones: own(self.soulstones),
            orb: own(self.orb),
        }
    }

    /// The bonuses of the tiers a character has. `class` picks the property for its own skills.
    pub fn bonuses(&self, own: Own, class: usize) -> Vec<Modifier> {
        let Some(one) = usize::try_from(own.chosen - 1).ok().and_then(|at| self.all.get(at)) else { return Vec::new() };
        let tiers = one.tiers.iter().enumerate().filter(|(t, _)| own.progress & (1 << t) != 0).flat_map(|(_, list)| list);
        let king = self.lich_king.iter().filter(|_| own.progress & LICH_KING != 0);
        tiers.chain(king).filter_map(|one| {
            let mut one = one.clone();
            if one.code == "class-skills" {
                one.code = self.class_skills.get(class)?.clone();
            }
            Some(one)
        }).collect()
    }

    fn with_soulstone_tier(&self, mut own: Own) -> Own {
        if let Some(tier) = self.soulstone_tier.filter(|_| own.chosen > 0 && own.soulstones >= self.soulstone_cap) {
            own.progress |= 1 << (tier - 1);
        }
        own
    }

    pub fn ascend(&self, own: Own, at: usize) -> Option<Own> {
        let tiers = (1 << TIERS) - 1;
        (own.can_ascend() && at < self.all.len())
            .then(|| self.with_soulstone_tier(Own { chosen: at as i32 + 1, progress: own.progress & !tiers | 1 | ONCE_ASCENDED, ..own }))
    }

    pub fn renounce(&self, own: Own) -> Option<Own> {
        let [stones, king] = self.renounce_clears;
        (own.chosen > 0).then(|| Own {
            chosen: 0,
            progress: ONCE_ASCENDED | if king { 0 } else { own.progress & LICH_KING },
            soulstones: if stones { 0 } else { own.soulstones },
            orb: 0,
        })
    }

    /// What `found` soulstones change, and how many of them are taken.
    pub fn collect(&self, own: Own, found: i32) -> (Own, i32) {
        let taken = found.clamp(0, (self.soulstone_cap - own.soulstones).max(0));
        (self.with_soulstone_tier(Own { soulstones: own.soulstones + taken, ..own }), taken)
    }
}

impl Own {
    pub fn can_ascend(self) -> bool {
        self.orb >= 1 && self.chosen == 0
    }

    /// Whether the character has anything to see in the window.
    pub fn unlocked(self) -> bool {
        self.orb >= 1 || self.chosen > 0 || self.progress & ONCE_ASCENDED != 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modifiers_read_values_ranges_and_parameters() {
        let of = |code: &str, param, min, max| Some(Modifier { code: code.into(), param, min, max });
        assert_eq!(Modifier::parse("red-dmg%=20"), of("red-dmg%", 0, 20, 20));
        assert_eq!(Modifier::parse("hit-skill[127]=15..20"), of("hit-skill", 127, 15, 20));
        assert_eq!(Modifier::parse("dmg-norm=-4..5"), of("dmg-norm", 0, -4, 5));
        assert_eq!((Modifier::parse("str"), Modifier::parse("str=x")), (None, None));
    }

    #[test]
    fn an_ascendancy_is_chosen_once_grows_and_can_be_given_up() {
        let all = Ascendancies {
            soulstone_cap: 10,
            soulstone_tier: Some(4),
            renounce_clears: [true, true],
            class_skills: vec!["ama".into(), "sor".into()],
            lich_king: vec![Modifier { code: "king".into(), ..Default::default() }],
            all: vec![Ascendancy { tiers: std::array::from_fn(|t| vec![Modifier { code: if t == 0 { "class-skills".into() } else { t.to_string() }, ..Default::default() }]), ..Default::default() }],
            ..Default::default()
        };
        let codes = |own| all.bonuses(own, 1).into_iter().map(|m| m.code).collect::<Vec<_>>();
        assert_eq!(all.ascend(Own::default(), 0), None, "the orb comes first");
        let own = Own { orb: 1, soulstones: 4, ..Default::default() };
        let own = all.ascend(own, 0).unwrap();
        assert_eq!((own.chosen, codes(own), all.ascend(own, 0)), (1, vec!["sor".to_string()], None));
        let (own, taken) = all.collect(own, 9);
        assert_eq!((taken, own.soulstones, codes(own)), (6, 10, vec!["sor".to_string(), "3".into()]));
        assert_eq!(codes(Own { progress: own.progress | LICH_KING, ..own }).last().unwrap(), "king");
        let own = all.renounce(own).unwrap();
        assert_eq!((own, own.unlocked(), own.can_ascend()), (Own { progress: ONCE_ASCENDED, ..Default::default() }, true, false));
    }
}
