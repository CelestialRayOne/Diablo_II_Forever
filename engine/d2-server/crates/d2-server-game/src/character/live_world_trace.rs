//! What the units of the live area did, for `debug` readers and the server log.
//!
//! The combat code notes everything it does in lists that tests read. A running server empties them every frame:
//! what it cannot do goes to the log once, and a reader that asked for a trace gets the rest as short lines.

use std::collections::{BTreeMap, BTreeSet};

use crate::monster::{
    ai::UnitId,
    live::{Event, combat::MissileEvent, stat},
};

use super::LiveWorld;

/// Lines kept for a reader that does not come back.
const MAX_LINES: usize = 200_000;

#[derive(PartialEq)]
struct Seen {
    mode: u32,
    life: i32,
    skill: Option<i32>,
    states: BTreeSet<u32>,
}

#[derive(Default)]
pub(super) struct Trace {
    /// What the server could not do, each reported once.
    reported: BTreeSet<&'static str>,
    reader: Option<Reader>,
}

#[derive(Default)]
struct Reader {
    units: BTreeMap<UnitId, Seen>,
    lines: Vec<String>,
}

impl LiveWorld {
    /// Empties the lists of this frame.
    pub(super) fn drain_history(&mut self) {
        let combat = &mut self.area.st.combat;
        combat.clear_skill_logs();
        let launches = std::mem::take(&mut combat.events);
        let events = std::mem::take(&mut self.area.st.events);
        for event in &events {
            if let Event::Unported { unit, what, .. } = *event && self.trace.reported.insert(what) {
                let class = self.area.st.units.get(unit as usize).map(|unit| (unit.kind, unit.class_id));
                eprintln!("live world: not handled for unit {class:?}: {what}");
            }
        }
        let Some(reader) = self.trace.reader.as_mut().filter(|reader| reader.lines.len() < MAX_LINES) else { return };
        let units = &self.area.st.units;
        let name = |id: UnitId| units.get(id as usize).map_or_else(|| "?".into(), |unit| format!("{}:{}", unit.kind, unit.guid));
        let frame = self.game.frame;
        for event in events {
            match event {
                Event::Unported { unit, what, .. } => reader.lines.push(format!("{frame} unported {} {what}", name(unit))),
                Event::Hit { attacker, victim, result, damage, .. } => {
                    reader.lines.push(format!("{frame} hit {} {} {result:x} {damage}", name(attacker), name(victim)));
                }
                _ => {}
            }
        }
        for event in launches {
            if let MissileEvent::Launch { owner, missile, aim, .. } = event {
                reader.lines.push(format!("{frame} missile {} {missile} {} {}", name(owner), aim.0, aim.1));
            }
        }
        let mut seen = BTreeMap::new();
        for unit in units {
            let now = Seen { mode: unit.mode, life: unit.stat(stat::HITPOINTS), skill: self.area.st.combat.current_skill.get(&unit.id).copied(), states: unit.states.active_mask().iter().collect() };
            let who = name(unit.id);
            match reader.units.get(&unit.id) {
                None => reader.lines.push(format!("{frame} unit {who} {} {} {} {}", unit.class_id, now.life, unit.pos.0, unit.pos.1)),
                Some(before) => {
                    if before.mode != now.mode {
                        reader.lines.push(format!("{frame} mode {who} {}", now.mode));
                    }
                    if let Some(skill) = now.skill && (before.skill != now.skill || before.mode != now.mode) {
                        reader.lines.push(format!("{frame} skill {who} {skill}"));
                    }
                    if before.life != now.life {
                        reader.lines.push(format!("{frame} life {who} {} {}", before.life, now.life));
                    }
                }
            }
            let none = BTreeSet::new();
            let old = reader.units.get(&unit.id).map_or(&none, |before| &before.states);
            for state in now.states.difference(old) {
                // The frames it lasts; 0 without an end.
                let timed = unit.states.lists.iter().rev().find(|list| list.state == *state).filter(|list| list.flags & 2 != 0);
                let left = timed.map_or(0, |list| list.timeout.wrapping_sub(frame as i32));
                reader.lines.push(format!("{frame} state {who} {state} {left}"));
            }
            reader.lines.extend(old.difference(&now.states).map(|state| format!("{frame} end {who} {state}")));
            seen.insert(unit.id, now);
        }
        reader.units = seen;
    }

    /// The lines since the last call. The first call starts the trace.
    pub(super) fn read_trace(&mut self) -> Vec<String> {
        std::mem::take(&mut self.trace.reader.get_or_insert_default().lines)
    }
}
