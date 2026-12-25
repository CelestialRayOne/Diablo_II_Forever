//! The cooldowns ESR shows over item icons: skill scrolls (archaeology) and items with a life-saving state (alchemy).

use std::sync::OnceLock;
use std::time::{Duration, Instant};

use d2_gs::skill_casts::CastPacket;
use d2_items::items::ItemQuality;
use d2_tables::cooldown_sweeps::SweepItems;
use d2r_assets::item_catalog::WireRow;

use crate::live_items::LiveItems;

/// How long an item still cools down.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Left {
    Until(Instant),
    Seconds(u32),
}

/// An item that cools down, and its whole cooldown.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cooling {
    pub item: u32,
    pub left: Left,
    pub total: Duration,
}

impl Cooling {
    /// The share still to go, none once it is over.
    pub fn share(&self, now: Instant) -> Option<f32> {
        let left = match self.left {
            Left::Until(end) => end.saturating_duration_since(now),
            Left::Seconds(seconds) => Duration::from_secs(seconds.into()),
        };
        let share = left.as_secs_f32() / self.total.as_secs_f32();
        (share.is_finite() && share > 0.).then_some(share.min(1.))
    }
}

/// Items whose icon shows the seconds in a stat of the character, with the rows of their uniques.
fn savers() -> &'static [(SweepItems, Vec<u16>)] {
    static SAVERS: OnceLock<Vec<(SweepItems, Vec<u16>)>> = OnceLock::new();
    SAVERS.get_or_init(|| {
        let found = d2_tables::cooldown_sweeps::read(crate::native_profile::data_profile().settings());
        if found.is_empty() {
            return Vec::new();
        }
        let bytes = d2r_assets::gamefiles::active().and_then(|files| files.read("data/global/excel/uniqueitems.txt").ok()).unwrap_or_default();
        let rows = unique_rows(&String::from_utf8_lossy(&bytes));
        let row = |name: &String| rows.iter().find(|(row, _)| row == name).map(|&(_, at)| at);
        found.into_iter().map(|saver| { let rows = saver.uniques.iter().filter_map(row).collect(); (saver, rows) }).collect()
    })
}

/// The names of uniqueitems.txt with their row numbers.
fn unique_rows(text: &str) -> Vec<(String, u16)> {
    let mut lines = text.trim_start_matches('\u{feff}').lines().map(|line| line.split('\t').map(str::trim).collect::<Vec<_>>());
    let header = lines.next().unwrap_or_default();
    let Some(id) = header.iter().position(|name| *name == "*ID") else { return Vec::new() };
    lines.filter_map(|cells| Some((cells.first()?.to_string(), cells.get(id)?.parse().ok()?))).collect()
}

/// The running cooldowns of the local player.
#[derive(Clone, Debug, Default)]
pub struct ItemCooldowns {
    /// Per scroll entry: its end and its length.
    scrolls: Vec<(usize, Instant, Duration)>,
}

impl ItemCooldowns {
    /// A cast came from the server. One by an item of the player `me` starts the cooldown of its scroll.
    pub fn on_cast(&mut self, cast: &CastPacket, me: Option<u32>, now: Instant) {
        let (unit, skill) = match cast {
            CastPacket::OnUnit { queued: true, unit_type: 0, unit_id, skill, .. } => (*unit_id, u32::from(*skill)),
            CastPacket::AtPoint { queued: true, unit_type: 0, unit_id, skill, .. } => (*unit_id, *skill),
            _ => return,
        };
        let Some(rules) = &crate::native_profile::data_profile().settings().dig_perks else { return };
        let Some(entry) = rules.scrolls.iter().position(|scroll| scroll.skill == skill).filter(|_| Some(unit) == me) else { return };
        const TICK: Duration = Duration::from_millis(40);
        let ticks = crate::casts::active_skill_costs().map_or(0, |costs| costs.row(skill as u16).map_or(0, |row| row.delay_ticks));
        self.scrolls.retain(|&(at, ..)| at != entry);
        if ticks > 0 {
            self.scrolls.push((entry, now + TICK * ticks, TICK * ticks));
        }
    }

    pub fn clear(&mut self) {
        self.scrolls.clear();
    }

    /// The items that cool down now. `own` is a stat of the character itself.
    pub fn items(&mut self, items: &LiveItems, own: impl Fn(u16) -> u32, now: Instant) -> Vec<Cooling> {
        self.scrolls.retain(|&(_, end, _)| end > now);
        let savers: Vec<_> = savers().iter().map(|(saver, rows)| (saver, rows, own(saver.stat))).filter(|&(.., seconds)| seconds > 0).collect();
        if self.scrolls.is_empty() && savers.is_empty() {
            return Vec::new();
        }
        let scrolls = crate::native_profile::data_profile().settings().dig_perks.as_ref().map_or(&[][..], |rules| &rules.scrolls);
        items.items().filter_map(|item| {
            let code = item.code.as_ref()?.as_str();
            let unique = match item.quality_row {
                WireRow::Row(row) if item.quality == Some(ItemQuality::Unique) => Some(row),
                _ => None,
            };
            let saver = savers.iter().find(|(saver, rows, _)| unique.is_some_and(|row| rows.contains(&row)) || saver.codes.iter().any(|one| one == code));
            if let Some(&(saver, _, seconds)) = saver {
                return Some(Cooling { item: item.id, left: Left::Seconds(seconds), total: Duration::from_secs(saver.seconds.into()) });
            }
            let &(_, end, total) = self.scrolls.iter().find(|&&(entry, ..)| scrolls.get(entry).is_some_and(|scroll| scroll.code == code))?;
            Some(Cooling { item: item.id, left: Left::Until(end), total })
        }).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shares_run_out() {
        assert_eq!(unique_rows("index\t*ID\nThe Gnasher\t0\nExpansion\nGuardian Angel\t100"), [("The Gnasher".to_owned(), 0), ("Guardian Angel".to_owned(), 100)]);
        let now = Instant::now();
        let cooling = |left| Cooling { item: 1, left, total: Duration::from_secs(300) }.share(now);
        assert_eq!(cooling(Left::Seconds(150)), Some(0.5));
        assert_eq!(cooling(Left::Until(now + Duration::from_secs(75))), Some(0.25));
        assert_eq!([cooling(Left::Until(now)), cooling(Left::Seconds(0))], [None, None]);
    }
}
