//! A monster to try a hero on: it stands still, does not die, and notes what hits it. A hero can note its hits too.
use std::collections::VecDeque;

use super::ai::{UNIT_PLAYER, UnitId};
use super::damage::Damage;
use super::live::{Ctx, stat};

/// Life in 256ths, far above any hit.
const LIFE: i32 = i32::MAX & !0xFF;
/// The hits a report lists one by one.
const LISTED: usize = 8;
const FRAMES_PER_SECOND: u32 = 25;

/// Everything one unit took.
#[derive(Clone, Debug, Default)]
pub(crate) struct Training {
    /// In 256ths of a life point, lasting damage included.
    total: i64,
    hits: u32,
    first: Option<u32>,
    last: u32,
    recent: VecDeque<Damage>,
}

fn points(value: i64) -> i64 {
    value >> 8
}

impl Training {
    fn note(&mut self, now: u32, lost: i32) {
        self.first.get_or_insert(now);
        self.last = now;
        self.total += i64::from(lost);
    }

    /// The report, one line for the sum and one for each of the last hits.
    fn lines(&self) -> Vec<String> {
        let Some(first) = self.first else { return vec!["Nothing was hit yet.".into()] };
        // A single hit counts as one second.
        let seconds = f64::from((self.last - first).max(FRAMES_PER_SECOND)) / f64::from(FRAMES_PER_SECOND);
        let mut lines = vec![format!(
            "{} hits took {} life in {seconds:.1} s: {:.0} a second.",
            self.hits, points(self.total), points(self.total) as f64 / seconds
        )];
        lines.extend(self.recent.iter().map(|hit| {
            let parts = [("physical", hit.phys), ("fire", hit.fire), ("lightning", hit.ltng), ("cold", hit.cold), ("magic", hit.mag)];
            let parts: Vec<_> = parts.iter().filter(|(_, v)| *v >= 0x100).map(|(name, v)| format!("{name} {}", v >> 8)).collect();
            format!("{}: {}", hit.dmg_total >> 8, parts.join(", "))
        }));
        lines
    }
}

impl Ctx<'_> {
    pub(crate) fn start_training(&mut self, unit: UnitId) {
        let u = self.um(unit);
        u.set(stat::MAXHP, LIFE);
        u.set(stat::HITPOINTS, LIFE);
        u.training = Some(Box::default());
    }

    /// The life a training monster has after a hit: all of it again. What lasting damage took before counts too.
    pub(crate) fn training_hit(&mut self, unit: UnitId, left: i32) -> Option<i32> {
        let now = self.st.frame;
        let training = self.um(unit).training.as_mut()?;
        training.note(now, LIFE.saturating_sub(left));
        Some(LIFE)
    }

    pub(crate) fn note_training_hit(&mut self, unit: UnitId, damage: &Damage) {
        let now = self.st.frame;
        let u = self.um(unit);
        let hero = u.kind == UNIT_PLAYER;
        let Some(training) = u.training.as_mut().filter(|_| damage.dmg_total > 0) else { return };
        if hero {
            training.note(now, damage.dmg_total);
        }
        training.hits += 1;
        training.recent.push_back(damage.clone());
        if training.recent.len() > LISTED {
            training.recent.pop_front();
        }
    }

    /// What hit a hero since it last asked. The first question starts the count.
    pub(crate) fn hits_on_hero(&mut self, unit: UnitId) -> Vec<String> {
        match self.um(unit).training.as_mut() {
            Some(training) => std::mem::take(&mut **training).lines(),
            None => {
                self.um(unit).training = Some(Box::default());
                vec!["From now on the hits on your hero are noted. Ask again to see them.".into()]
            }
        }
    }

    /// The report of the training monster and a new start of its count.
    pub(crate) fn training_report(&mut self, unit: UnitId) -> Option<Vec<String>> {
        let now = self.st.frame;
        let left = self.u(unit).stat(stat::HITPOINTS);
        let training = self.um(unit).training.as_mut()?;
        if left < LIFE {
            training.note(now, LIFE - left);
        }
        let lines = std::mem::take(&mut **training).lines();
        self.um(unit).set(stat::HITPOINTS, LIFE);
        Some(lines)
    }
}
