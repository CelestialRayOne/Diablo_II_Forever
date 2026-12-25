//! ESR's treasure goblins (treasure-goblin): they run from whoever comes near, and after a while leave through a
//! portal without a death, loot or experience.

use super::ai::{AiHost, AiMonster, AiParam, Think, UnitId, mode, plan_next_ai_move, start_monster_move};

pub(super) const NAMES: &[&str] = &["ThinkTreasureGoblin"];

pub(super) fn think<H: AiHost>(name: &str) -> Option<Think<H>> {
    (name == NAMES[0]).then_some(treasure_goblin::<H> as Think<H>)
}

/// monai.txt row of the goblins.
pub(super) const AI: i16 = 155;
const DIRECTIONS: i32 = 16;
const FRAMES_PER_SECOND: u32 = 25;
/// Subtiles of one run, the shortest run worth it, and how far from the goblin the ground is looked at.
const RUN: i32 = 14;
const SHORTEST_RUN: i32 = 6;
const CLEAR_OF_ITSELF: i32 = 2;
/// The ground a monster cannot walk on: walls, objects, doors, blocked ground and pets.
const BLOCKED: u32 = 0x3c01;
/// A goblin that moved less than this in a second is stuck and turns away for two.
const STUCK: i32 = 3;
const MODE_FLAG_RUN: usize = 15;

/// What a goblin remembers between two decisions.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Goblin {
    pub(crate) guid: u32,
    since: u32,
    checked: (u32, (i32, i32)),
    direction: Option<i32>,
    /// A direction not to take until a frame.
    avoid: Option<(i32, u32)>,
    leaves_at: Option<u32>,
}

/// A goblin about to leave. Its portal opens at the first of `at` with room for it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Escape {
    pub(crate) unit: UnitId,
    pub(crate) guid: u32,
    pub(crate) room: u32,
    pub(crate) at: Vec<[i32; 2]>,
    pub(crate) leaves_at: u32,
    /// The portal and the frame it is fully open.
    pub(crate) portal: Option<(u32, u32)>,
    pub(crate) placed: bool,
}

fn angle(direction: i32) -> f64 {
    f64::from(direction) * std::f64::consts::TAU / f64::from(DIRECTIONS)
}

fn step(from: (i32, i32), direction: i32, length: i32) -> (i32, i32) {
    let (sin, cos) = angle(direction).sin_cos();
    (from.0 + (cos * f64::from(length)).round() as i32, from.1 + (sin * f64::from(length)).round() as i32)
}

fn turns_between(a: i32, b: i32) -> i32 {
    let turns = (a - b).abs() % DIRECTIONS;
    turns.min(DIRECTIONS - turns)
}

/// All directions, the closest to `away` first. Between two as close, the side of the last run.
fn directions(away: (f64, f64), last: Option<i32>) -> Vec<i32> {
    let ideal = away.1.atan2(away.0);
    let off = |direction: i32| {
        let gap = (angle(direction) - ideal).abs() % std::f64::consts::TAU;
        (gap.min(std::f64::consts::TAU - gap) * 1e6).round() as i64
    };
    let mut order: Vec<i32> = (0..DIRECTIONS).collect();
    order.sort_by_key(|&direction| (off(direction), last.map_or(0, |last| turns_between(direction, last))));
    order
}

/// How far the goblin can run in a direction.
fn free_run<H: AiHost>(h: &H, unit: UnitId, from: (i32, i32), direction: i32) -> i32 {
    match h.line_blocked_at(unit, step(from, direction, CLEAR_OF_ITSELF), step(from, direction, RUN), BLOCKED) {
        None => RUN,
        Some((x, y)) => ((x - from.0).abs().max((y - from.1).abs()) - 1).max(0),
    }
}

fn treasure_goblin<H: AiHost>(h: &mut H, m: &mut AiMonster, p: &AiParam) {
    let frame = h.frame();
    let at = h.position(m.id);
    let mut goblin = h.goblin(m.id).unwrap_or(Goblin { since: frame, checked: (frame, at), ..Default::default() });
    if let Some(end) = goblin.leaves_at {
        plan_next_ai_move(h, m, end.saturating_sub(frame).max(1) as i32);
        return;
    }
    let settings = h.mod_settings();
    let seconds = |key| settings.plugin_int("treasure-goblin", "treasure_goblin", key).unwrap_or(0).max(0) as u32 * FRAMES_PER_SECOND;
    let stay = seconds("despawn_seconds");
    if stay != 0 && frame.wrapping_sub(goblin.since) >= stay {
        let wait = seconds("portal_wait_seconds").max(1);
        goblin.leaves_at = Some(frame + wait);
        h.set_goblin(m.id, goblin);
        plan_next_ai_move(h, m, wait as i32);
        let beside = goblin.direction.map(|direction| step(at, direction, 3));
        h.goblin_leaves(m.id, beside.into_iter().chain([at]).map(<[i32; 2]>::from).collect(), frame + wait);
        return;
    }
    let Some(target) = p.target else {
        goblin.direction = None;
        h.set_goblin(m.id, goblin);
        plan_next_ai_move(h, m, 8);
        return;
    };
    if frame.wrapping_sub(goblin.checked.0) >= FRAMES_PER_SECOND {
        let (x, y) = goblin.checked.1;
        if let Some(direction) = goblin.direction.filter(|_| (at.0 - x).abs().max((at.1 - y).abs()) < STUCK) {
            goblin.avoid = Some((direction, frame + 2 * FRAMES_PER_SECOND));
        }
        goblin.checked = (frame, at);
    }
    let threat = h.position(target);
    let mut away = (f64::from(at.0 - threat.0), f64::from(at.1 - threat.1));
    if at == threat {
        let direction = goblin.direction.unwrap_or(m.id as i32 % DIRECTIONS);
        away = (angle(direction).cos(), angle(direction).sin());
    }
    let run = if m.stats.mdt_flag(MODE_FLAG_RUN) { mode::RUN } else { mode::WALK };
    let order = directions(away, goblin.direction);
    let avoided = goblin.avoid.filter(|&(_, until)| frame < until).map(|(direction, _)| direction);
    // The direction it was stuck in comes last.
    let good = order.iter().filter(|&&direction| avoided.is_some_and(|avoid| turns_between(direction, avoid) > 1));
    for &direction in good.chain(&order) {
        let length = free_run(h, m.id, at, direction);
        if length < SHORTEST_RUN {
            continue;
        }
        let (x, y) = step(at, direction, length);
        if start_monster_move(h, m, None, run, x, y, 1, 0) != 0 {
            goblin.direction = Some(direction);
            h.set_goblin(m.id, goblin);
            return;
        }
    }
    goblin.direction = None;
    h.set_goblin(m.id, goblin);
    plan_next_ai_move(h, m, 5);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_goblin_runs_straight_away_and_keeps_its_side_of_a_wall() {
        let order = directions((1.0, 0.0), None);
        assert_eq!(order[0], 0);
        assert_eq!(order[15], 8);
        assert_eq!(directions((1.0, 0.0), Some(3))[..2], [0, 1]);
        assert_eq!(directions((1.0, 0.0), Some(13))[..2], [0, 15]);
    }

    #[test]
    fn steps_and_turns() {
        assert_eq!(step((100, 100), 0, 14), (114, 100));
        assert_eq!(step((100, 100), 4, 14), (100, 114));
        assert_eq!(turns_between(1, 15), 2);
        assert_eq!(turns_between(0, 8), 8);
    }
}
