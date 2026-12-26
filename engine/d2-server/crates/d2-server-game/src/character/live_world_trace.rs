//! What the units of the live area did, for `debug` readers and the server log.
//!
//! The combat code notes everything it does in lists that tests read. A running server empties them every frame:
//! what it cannot do goes to the log once, and a reader that asked for a trace gets the rest as short lines.

use std::collections::{BTreeMap, BTreeSet};

use crate::monster::{
    ai::UnitId,
    live::{Event, State, combat::MissileEvent, stat},
};

use serde_json::{Value, json};

use super::LiveWorld;

/// Lines kept for a reader that does not come back.
const MAX_LINES: usize = 200_000;

#[derive(PartialEq)]
struct Seen {
    /// It stands in a room of the game.
    present: bool,
    /// The level a hero is in.
    area: Option<i32>,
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
    /// The same for the mods that hook `server.events`, sent every frame.
    mods: Option<Reader>,
}

#[derive(Default)]
struct Reader {
    units: BTreeMap<UnitId, Seen>,
    lines: Vec<String>,
}

/// A line of the trace as an event of `server.events`: `event`, `unit` and the fields by name.
fn event_of(line: &str) -> Option<Value> {
    let mut words = line.split(' ').skip(1);
    let event = words.next()?;
    let fields: &[&str] = match event {
        "hit" => &["unit", "target", "result", "damage"],
        "missile" => &["unit", "missile", "x", "y"],
        "unit" => &["unit", "class", "life", "x", "y"],
        "gone" => &["unit"],
        "mode" => &["unit", "mode"],
        "skill" => &["unit", "skill"],
        "life" => &["unit", "before", "life"],
        "state" => &["unit", "state", "frames"],
        "end" => &["unit", "state"],
        "area" => &["unit", "area"],
        _ => return None,
    };
    let mut out = json!({ "event": event });
    for (&field, word) in fields.iter().zip(words) {
        out[field] = match word.split_once(':') {
            Some((kind, id)) => json!([kind.parse::<u32>().ok()?, id.parse::<u32>().ok()?]),
            None if field == "result" => json!(u32::from_str_radix(word, 16).ok()?),
            None => json!(word.parse::<i64>().ok()?),
        };
    }
    Some(out)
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
        let areas: BTreeMap<UnitId, i32> = (0..self.slots.len())
            .filter_map(|index| Some((self.player_unit_id(index)?, self.room_level(self.debug_player_unit(index).ok()?.2 as usize)?)))
            .collect();
        if crate::mod_hooks::heard(crate::mod_hooks::EVENTS) {
            self.trace.mods.get_or_insert_default();
        } else {
            self.trace.mods = None;
        }
        let Trace { reader, mods, .. } = &mut self.trace;
        for reader in [reader.as_mut().filter(|reader| reader.lines.len() < MAX_LINES), mods.as_mut()].into_iter().flatten() {
            Self::note_frame(&self.area.st, self.game.frame, &areas, &events, &launches, reader);
        }
        let lines = mods.as_mut().map(|reader| std::mem::take(&mut reader.lines)).unwrap_or_default();
        if !lines.is_empty() {
            let events: Vec<Value> = lines.iter().filter_map(|line| event_of(line)).collect();
            crate::mod_hooks::tell(crate::mod_hooks::EVENTS, json!({ "frame": self.game.frame, "events": events }));
        }
    }

    fn note_frame(st: &State, frame: u32, areas: &BTreeMap<UnitId, i32>, events: &[Event], launches: &[MissileEvent], reader: &mut Reader) {
        let units = &st.units;
        let name = |id: UnitId| units.get(id as usize).map_or_else(|| "?".into(), |unit| format!("{}:{}", unit.kind, unit.guid));
        for event in events {
            match *event {
                Event::Unported { unit, what, .. } => reader.lines.push(format!("{frame} unported {} {what}", name(unit))),
                Event::Hit { attacker, victim, result, damage, .. } => {
                    reader.lines.push(format!("{frame} hit {} {} {result:x} {damage}", name(attacker), name(victim)));
                }
                _ => {}
            }
        }
        for event in launches {
            if let MissileEvent::Launch { owner, missile, aim, .. } = *event {
                reader.lines.push(format!("{frame} missile {} {missile} {} {}", name(owner), aim.0, aim.1));
            }
        }
        let mut seen = BTreeMap::new();
        for unit in units {
            let now = Seen { present: unit.room.is_some(), area: areas.get(&unit.id).copied(), mode: unit.mode, life: unit.stat(stat::HITPOINTS), skill: st.combat.current_skill.get(&unit.id).copied(), states: unit.states.active_mask().iter().collect() };
            let who = name(unit.id);
            match reader.units.get(&unit.id) {
                None => reader.lines.push(format!("{frame} unit {who} {} {} {} {}", unit.class_id, now.life, unit.pos.0, unit.pos.1)),
                Some(before) => {
                    if before.present && !now.present {
                        reader.lines.push(format!("{frame} gone {who}"));
                    }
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
            if let Some(area) = now.area && reader.units.get(&unit.id).is_none_or(|before| before.area != now.area) {
                reader.lines.push(format!("{frame} area {who} {area}"));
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
