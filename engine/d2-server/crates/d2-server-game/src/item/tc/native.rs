//! Additional monster treasure columns and per-class drop rules in native games.

use std::io;

use crate::item::drop::{DropContext, VictimKind};
use crate::item::tables::{c_str, i16_at, i32_at};
use crate::preset_resources::table_records;

pub(crate) const MONSTATS_EXT: &str = r"data\global\excel\monstats_ext.bin";
pub(crate) const SUPERUNIQUES_EXT: &str = r"data\global\excel\superuniques_ext.bin";
pub(crate) const HERALD_TIER: u32 = 367;

#[derive(Clone, Debug)]
pub(crate) struct MonsterTreasure {
    monsters: Vec<[[i16; 4]; 3]>,
    bosses: Vec<[i16; 3]>,
}

impl MonsterTreasure {
    pub(crate) fn parse(monstats: &[u8], superuniques: &[u8]) -> io::Result<Self> {
        let (_, monsters) = table_records(monstats, MONSTATS_EXT, 0x20)?;
        let (_, bosses) = table_records(superuniques, SUPERUNIQUES_EXT, 6)?;
        let monsters = monsters.chunks_exact(0x20).map(|row| {
            std::array::from_fn(|d| std::array::from_fn(|column| i16_at(row, d * 8 + column * 2)))
        }).collect();
        let bosses = bosses.chunks_exact(6).map(|row| [0, 2, 4].map(|at| i16_at(row, at))).collect();
        Ok(Self { monsters, bosses })
    }

    /// A named boss keeps its own ordinary TC if its alternate is empty.
    /// Only a missing boss row falls through to the monster's unique column.
    pub(crate) fn alternate(&self, class: i32, kind: VictimKind, ctx: &DropContext<'_>) -> Option<u16> {
        let d = usize::from(ctx.difficulty).min(2);
        let source = ctx.conditions;
        if !source.desecrated {
            return None;
        }
        let tc = match kind {
            VictimKind::SuperUnique(Some(_)) => self.bosses.get(source.boss_row?)?[d],
            _ => {
                let columns = self.monsters.get(usize::try_from(class).ok()?)?[d];
                match kind {
                    _ if source.herald && columns[3] > 0 => columns[3],
                    VictimKind::Normal => columns[0],
                    VictimKind::Champion => columns[1],
                    _ => columns[2],
                }
            }
        };
        (tc > 0).then_some(tc as u16)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Order {
    Above,
    AtLeast,
    Below,
    AtMost,
    Equal,
}

impl Order {
    fn holds(self, value: i32, limit: i32) -> bool {
        match self {
            Self::Above => value > limit,
            Self::AtLeast => value >= limit,
            Self::Below => value < limit,
            Self::AtMost => value <= limit,
            Self::Equal => value == limit,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Condition {
    Difficulty(u8),
    Desecrated(bool),
    Herald,
    TierAbove(i32),
    TierBelow(i32),
    /// A stat of the credited player, or of the monster when no player gets the kill.
    Stat(u16, Order, i32),
    Unsupported,
}

impl Condition {
    /// Native treasure conditions multiply boolean terms. Parse this subset
    /// once, rejecting unsupported terms even in a longer product.
    fn parse(text: &[u8]) -> Vec<Self> {
        let key: Vec<u8> = text.iter().copied().filter(|b| !b.is_ascii_whitespace())
            .map(|b| b.to_ascii_lowercase()).collect();
        let Ok(key) = std::str::from_utf8(&key) else { return vec![Self::Unsupported] };
        let key = key.strip_prefix('"').and_then(|s| s.strip_suffix('"')).unwrap_or(key);
        if key.is_empty() {
            return Vec::new();
        }
        key.split('*').map(Self::term).collect()
    }

    fn term(term: &str) -> Self {
        let term = term.strip_prefix('(').and_then(|s| s.strip_suffix(')')).unwrap_or(term);
        if let Some(value) = term.strip_prefix("stat('heraldtier'.accr)>") {
            return value.parse().map_or(Self::Unsupported, Self::TierAbove);
        }
        if let Some(value) = term.strip_prefix("stat('heraldtier'.accr)<") {
            return value.parse().map_or(Self::Unsupported, Self::TierBelow);
        }
        match term {
            "cond('difficulty',normal)" => Self::Difficulty(0),
            "cond('difficulty',nightmare)" => Self::Difficulty(1),
            "cond('difficulty',hell)" => Self::Difficulty(2),
            "cond('desecrated')" => Self::Desecrated(true),
            "cond('desecrated')==0" => Self::Desecrated(false),
            "cond('monstertestelite',herald)" => Self::Herald,
            _ => Self::stat(term).unwrap_or(Self::Unsupported),
        }
    }

    /// The table compiler wrote the stat as `#row`.
    fn stat(term: &str) -> Option<Self> {
        let (stat, test) = term.strip_prefix("stat(#")?.split_once(".accr)")?;
        let tests = [(">=", Order::AtLeast), ("<=", Order::AtMost), ("==", Order::Equal), (">", Order::Above), ("<", Order::Below)];
        let (limit, order) = tests.iter().find_map(|(sign, order)| Some((test.strip_prefix(sign)?, *order)))?;
        Some(Self::Stat(stat.parse().ok()?, order, limit.parse().ok()?))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Rule {
    conditions: Vec<Condition>,
    first_season: i32,
    last_season: i32,
    pub(crate) no_always_spawn: bool,
    quest: [i32; 2],
}

impl Rule {
    pub(super) fn parse(row: &[u8]) -> Self {
        Self {
            conditions: Condition::parse(c_str(row, 0x40, 256)),
            first_season: i32_at(row, 0x140),
            last_season: i32_at(row, 0x144),
            no_always_spawn: i32_at(row, 0x148) != 0,
            quest: [i32_at(row, 0x14c), i32_at(row, 0x150)],
        }
    }

    pub(super) fn stats(&self) -> impl Iterator<Item = u16> {
        self.conditions.iter().filter_map(|term| match term {
            Condition::Stat(stat, ..) => Some(*stat),
            _ => None,
        })
    }

    pub(crate) fn allows(&self, ctx: &DropContext<'_>) -> bool {
        let source = ctx.conditions;
        // Open and TCP/IP hosts admit seasonal rows. On a closed host a
        // negative first season admits ladder characters only.
        if !source.open_host && self.first_season != 0 && self.last_season >= 0
            && (!source.ladder || self.first_season > 0)
        {
            return false;
        }
        let quest = self.quest[usize::from(ctx.expansion)];
        if (1..42).contains(&quest)
            && !source.game_quests.is_some_and(|flags| flags[quest as usize] & ((1 << 15) | (1 << 13) | 1) != 0)
        {
            return false;
        }
        self.conditions.iter().all(|&term| match term {
            Condition::Difficulty(difficulty) => ctx.difficulty == difficulty,
            Condition::Desecrated(required) => source.desecrated == required,
            Condition::Herald => source.herald,
            Condition::TierAbove(n) => source.herald_tier > n,
            Condition::TierBelow(n) => source.herald_tier < n,
            Condition::Stat(stat, order, limit) => {
                order.holds(source.killer_stats.iter().find(|s| s.0 == stat).map_or(0, |s| s.1), limit)
            }
            Condition::Unsupported => false,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::item::drop::DropConditions;

    #[test]
    fn native_treasure_rules_check_game_quests_difficulty_and_herald_tier() {
        let mut row = [0; super::super::NATIVE_TC_STRIDE];
        let condition = b"\"cond('Difficulty', hell)*(cond('Desecrated')==0)\"";
        row[0x40..0x40 + condition.len()].copy_from_slice(condition);
        row[0x150] = 40;
        let rule = Rule::parse(&row);
        for (difficulty, desecrated, bit, allowed) in [
            (2, false, 0, true), (2, false, 13, true), (2, false, 15, true),
            (2, false, 1, false), (2, true, 0, false), (1, false, 0, false),
        ] {
            let mut flags = [0; 48];
            flags[40] = 1 << bit;
            let ctx = DropContext {
                expansion: true, difficulty,
                conditions: DropConditions { desecrated, game_quests: Some(&flags), ..Default::default() },
                ..Default::default()
            };
            assert_eq!(rule.allows(&ctx), allowed);
        }
        let extra = Rule { conditions: Condition::parse(b"(stat('heraldtier'.accr)>2)*(stat('heraldtier'.accr) <5) "), ..Rule::default() };
        let double = Rule { conditions: Condition::parse(b"(stat('heraldtier'.accr) >4)"), ..Rule::default() };
        let mut ctx = DropContext::default();
        for tier in 0..=6 {
            ctx.conditions.herald_tier = tier;
            ctx.conditions.herald = tier > 0;
            assert_eq!(extra.allows(&ctx), (3..=4).contains(&tier));
            assert_eq!(double.allows(&ctx), tier >= 5);
        }
        // A follower has the tier of its Herald without the rank.
        let herald = Rule { conditions: Condition::parse(b"cond('monstertestelite', herald)"), ..Rule::default() };
        assert!(herald.allows(&ctx));
        ctx.conditions.herald = false;
        assert!(!herald.allows(&ctx) && double.allows(&ctx));
        let unknown = Rule { conditions: Condition::parse(b"unknown()"), ..Rule::default() };
        assert!(!unknown.allows(&ctx));
    }

    #[test]
    fn treasure_rules_read_the_credited_player() {
        let rule = |text: &[u8]| Rule { conditions: Condition::parse(text), ..Rule::default() };
        let drops = |text: &[u8], stats: &[(u16, i32)]| {
            let conditions = DropConditions { killer_stats: stats, ..Default::default() };
            rule(text).allows(&DropContext { conditions, ..Default::default() })
        };
        for (text, at) in [
            (&b"(stat(#933.accr)>0)"[..], [false, false, true]), (b"stat(#933.accr) >= 0", [false, true, true]),
            (b"(stat(#933.accr)<1)", [true, true, false]), (b"stat(#933.accr)<=0", [true, true, false]), (b"stat(#933.accr)==1", [false, false, true]),
        ] {
            assert_eq!([-1, 0, 1].map(|v| drops(text, &[(4, 50), (933, v)])), at, "{}", String::from_utf8_lossy(text));
        }
        assert!(!drops(b"(stat(#933.accr)>0)*(stat(#4.accr)>60)", &[(4, 50), (933, 1)]));
        assert_eq!(rule(b"(stat(#933.accr)>0)*(stat(#4.accr)>60)").stats().collect::<Vec<_>>(), [933, 4]);
        for text in [&b"stat('gone'.accr)>0"[..], b"stat(#1.accr)", b"stat(#x.accr)>1"] {
            assert!(!drops(text, &[(1, 5)]));
        }
    }

    #[test]
    fn native_treasure_seasonal_rows_distinguish_open_and_closed_hosts() {
        let mut ctx = DropContext::default();
        let mut rule = Rule { first_season: 2, last_season: 2, ..Rule::default() };
        assert!(!rule.allows(&ctx));
        ctx.conditions.open_host = true;
        assert!(rule.allows(&ctx));
        ctx.conditions.open_host = false;
        ctx.conditions.ladder = true;
        assert!(!rule.allows(&ctx));
        rule.first_season = -1;
        assert!(rule.allows(&ctx));
        ctx.conditions.ladder = false;
        assert!(!rule.allows(&ctx));
        rule.last_season = -1;
        assert!(rule.allows(&ctx));
    }
}
