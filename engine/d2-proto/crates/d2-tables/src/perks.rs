//! Specializations: perks a character learns with points, one per row, all from one specialization.
//! The server applies these rules and the client's window shows them.

use toml::{Table, Value};

use crate::settings::GameSettings;

/// One specialization. Its perks are stats, row by row.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Specialization {
    pub name: String,
    pub stats: Vec<u16>,
    /// String keys, as many as `stats`, or none.
    pub titles: Vec<String>,
    pub descriptions: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Perks {
    pub points: u16,
    /// What a learned perk's stat holds.
    pub value: i32,
    pub per_row: usize,
    /// The stat that pays for unlearning, and how much one costs.
    pub respec: Option<u16>,
    pub cost: i32,
    pub hint: String,
    pub sounds: [String; 2],
    levels: Vec<i32>,
    first_points: i32,
    unlock: Option<u16>,
    most: i32,
    pub all: Vec<Specialization>,
}

/// Where a perk is: specialization, row and place in the row, from 0.
pub type Place = (usize, usize, usize);

fn stat(value: i64) -> Option<u16> {
    u16::try_from(value).ok()
}

fn texts(table: &Table, key: &str, count: usize) -> Vec<String> {
    let list: Vec<String> = table.get(key).and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect();
    if list.len() == count { list } else { Vec::new() }
}

impl Perks {
    /// `None` without the plugin's settings.
    pub fn read(settings: &GameSettings) -> Option<Self> {
        let main = settings.plugin("specializations", "specializations")?;
        let number = |key: &str, default: i64| main.get(key).and_then(Value::as_integer).unwrap_or(default);
        let text = |key: &str| main.get(key).and_then(Value::as_str).unwrap_or_default().to_owned();
        let small = |key: &str, default: i64, low: i64, high: i64| number(key, default).clamp(low, high) as i32;
        let per_row = small("perks_per_row", 3, 1, 5) as usize;
        let all = settings.plugin("specializations", "")?.get("specialization")?.as_array()?.iter().filter_map(|block| {
            let block = block.as_table()?;
            let stats: Vec<u16> = block.get("stats")?.as_array()?.iter().filter_map(|v| stat(v.as_integer()?)).collect();
            (!stats.is_empty() && stats.len() % per_row == 0).then(|| Specialization {
                name: block.get("name").and_then(Value::as_str).unwrap_or_default().to_owned(),
                titles: texts(block, "titles", stats.len()),
                descriptions: texts(block, "descriptions", stats.len()),
                stats,
            })
        }).collect::<Vec<_>>();
        Some(Self {
            points: stat(main.get("points_stat")?.as_integer()?)?,
            value: small("perk_value", 1, 1, i64::from(i32::MAX)),
            per_row,
            respec: stat(number("respec_stat", -1)),
            cost: small("unlearn_cost", 5, 1, i64::from(i32::MAX)),
            hint: text("unlearn_hint"),
            sounds: [text("learn_sound"), text("unlearn_sound")],
            levels: main.get("point_levels").and_then(Value::as_array).into_iter().flatten().filter_map(|v| i32::try_from(v.as_integer()?).ok()).collect(),
            first_points: small("unlock_points", 1, 0, 1000),
            unlock: stat(number("unlock_stat", -1)),
            most: small("max_points", 5, 0, 1000),
            all,
        }).filter(|perks| !perks.all.is_empty())
    }

    pub fn place(&self, stat: u16) -> Option<Place> {
        self.all.iter().enumerate().find_map(|(s, one)| {
            let at = one.stats.iter().position(|&id| id == stat)?;
            Some((s, at / self.per_row, at % self.per_row))
        })
    }

    /// Whether a change of this stat can change the character's points.
    pub fn watches(&self) -> impl Iterator<Item = u16> + '_ {
        std::iter::once(self.points).chain(self.unlock)
    }

    fn learned_in(&self, one: &Specialization, row: usize, own: &impl Fn(u16) -> i32) -> bool {
        one.stats[row * self.per_row..][..self.per_row].iter().any(|&id| own(id) > 0)
    }

    /// The specialization with a learned perk. `Err` when there are several.
    pub fn chosen(&self, own: &impl Fn(u16) -> i32) -> Result<Option<usize>, ()> {
        let mut with = self.all.iter().enumerate().filter(|(_, one)| one.stats.iter().any(|&id| own(id) > 0)).map(|(at, _)| at);
        let first = with.next();
        if with.next().is_some() { Err(()) } else { Ok(first) }
    }

    /// `own` is a character's own value of a stat, without items.
    pub fn can_learn(&self, stat: u16, own: &impl Fn(u16) -> i32) -> bool {
        let Some((s, row, _)) = self.place(stat) else { return false };
        let one = &self.all[s];
        own(self.points) > 0
            && self.chosen(own).is_ok_and(|chosen| chosen.is_none_or(|at| at == s))
            && !self.learned_in(one, row, own)
            && (0..row).all(|above| self.learned_in(one, above, own))
    }

    /// Only the deepest learned row can be given back.
    pub fn can_unlearn(&self, stat: u16, own: &impl Fn(u16) -> i32) -> bool {
        let Some((s, row, _)) = self.place(stat) else { return false };
        let one = &self.all[s];
        own(stat) > 0
            && self.respec.is_some_and(|respec| own(respec) >= self.cost)
            && (row + 1..one.stats.len() / self.per_row).all(|below| !self.learned_in(one, below, own))
    }

    /// The unspent points the character should have at `level`.
    pub fn points_due(&self, level: i32, own: &impl Fn(u16) -> i32) -> i32 {
        let unspent = own(self.points);
        let learned = self.all.iter().flat_map(|one| &one.stats).filter(|&&id| own(id) > 0).count() as i32;
        let owned = unspent.max(0).saturating_add(learned);
        let unlocked = owned > 0 || self.unlock.is_some_and(|id| own(id) > 0);
        if !unlocked || self.levels.is_empty() {
            return unspent;
        }
        let earned = self.first_points + self.levels.iter().filter(|&&at| level >= at).count() as i32;
        (owned.max(earned).min(self.most) - learned).max(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn perks() -> Perks {
        let one = |first: u16| Specialization { stats: (first..first + 6).collect(), ..Default::default() };
        Perks { points: 1, value: 1, per_row: 3, respec: Some(2), cost: 5, levels: vec![45, 60], first_points: 1, unlock: Some(3), most: 2, all: vec![one(10), one(20)], ..Default::default() }
    }

    #[test]
    fn rows_are_learned_in_order_from_one_specialization() {
        let perks = perks();
        let mut stats = BTreeMap::from([(1, 3), (2, 5)]);
        let own = |stats: &BTreeMap<u16, i32>| { let stats = stats.clone(); move |id: u16| stats.get(&id).copied().unwrap_or(0) };
        assert!(perks.can_learn(10, &own(&stats)) && perks.can_learn(22, &own(&stats)));
        assert!(!perks.can_learn(13, &own(&stats)) && !perks.can_learn(99, &own(&stats)));
        stats.insert(10, 1);
        let now = own(&stats);
        assert!(perks.can_learn(13, &now) && !perks.can_learn(11, &now) && !perks.can_learn(20, &now));
        assert!(perks.can_unlearn(10, &now) && !perks.can_unlearn(11, &now));
        stats.insert(14, 1);
        assert!(!perks.can_unlearn(10, &own(&stats)) && perks.can_unlearn(14, &own(&stats)));
        stats.insert(2, 4);
        assert!(!perks.can_unlearn(14, &own(&stats)), "too few respec points");
        stats.insert(20, 1);
        assert_eq!(perks.chosen(&own(&stats)), Err(()));
        stats.insert(1, 0);
        assert!(!perks.can_learn(23, &own(&stats)));
    }

    #[test]
    fn points_follow_the_level_once_unlocked() {
        let perks = perks();
        let due = |level, stats: &[(u16, i32)]| perks.points_due(level, &|id| stats.iter().find(|s| s.0 == id).map_or(0, |s| s.1));
        assert_eq!(due(99, &[]), 0, "locked");
        assert_eq!(due(1, &[(3, 1)]), 1);
        assert_eq!(due(45, &[(3, 1)]), 2);
        assert_eq!(due(99, &[(1, 9)]), 2, "never above the cap");
        assert_eq!(due(60, &[(10, 1), (3, 1)]), 1);
        assert_eq!(due(60, &[(10, 1), (13, 1)]), 0);
    }
}
