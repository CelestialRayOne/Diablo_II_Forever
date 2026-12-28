//! What the server knows of the places around a player, as lines for a debug drawing.

use d2_gs::d2r::DebugLines;

use super::inactive::UNIT_FREED;
use super::{Area, UNIT_PLAYER, UnitId, size_x};
use crate::path::{CollisionMap, PLAYER_MOVE_MASK, RoomGrid};

/// Subtiles to each side.
const REACH: i32 = 60;
/// Subtiles of one tile.
const TILE: i32 = 5;

struct Lines {
    at: (i32, i32),
    lines: Vec<[i8; 4]>,
}

impl Lines {
    /// From one point to another, in half subtiles. Points out of reach are moved to its edge.
    fn half(&mut self, a: (i32, i32), b: (i32, i32)) {
        let near = |v: i32, at: i32| v - 2 * at;
        let (a, b) = ((near(a.0, self.at.0), near(a.1, self.at.1)), (near(b.0, self.at.0), near(b.1, self.at.1)));
        let edge = 2 * REACH;
        let outside = |p: i32, q: i32| p.min(q) > edge || p.max(q) < -edge;
        if !outside(a.0, b.0) && !outside(a.1, b.1) {
            self.lines.push([a.0, a.1, b.0, b.1].map(|v| v.clamp(-edge, edge) as i8));
        }
    }

    /// From the middle of a subtile to the middle of another.
    fn line(&mut self, a: (i32, i32), b: (i32, i32)) {
        self.half((2 * a.0 + 1, 2 * a.1 + 1), (2 * b.0 + 1, 2 * b.1 + 1));
    }

    /// The edges of `width` by `height` subtiles from the corner of the first.
    fn around(&mut self, (x, y): (i32, i32), width: i32, height: i32) {
        let (left, top, right, bottom) = (2 * x, 2 * y, 2 * (x + width), 2 * (y + height));
        self.half((left, top), (right, top));
        self.half((right, top), (right, bottom));
        self.half((right, bottom), (left, bottom));
        self.half((left, bottom), (left, top));
    }

    fn way(&mut self, from: (i32, i32), points: impl IntoIterator<Item = (i32, i32)>) {
        let mut last = from;
        for point in points {
            self.line(last, point);
            last = point;
        }
    }
}

fn tiles(lines: &mut Lines, grid: &RoomGrid) {
    for x in (grid.x0..grid.x0 + grid.width).step_by(TILE as usize) {
        lines.half((2 * x, 2 * grid.y0), (2 * x, 2 * (grid.y0 + grid.height)));
    }
    for y in (grid.y0..grid.y0 + grid.height).step_by(TILE as usize) {
        lines.half((2 * grid.x0, 2 * y), (2 * (grid.x0 + grid.width), 2 * y));
    }
}

/// One line through each row of subtiles where nobody can walk.
fn blocked(lines: &mut Lines, map: &CollisionMap, room: Option<usize>) {
    let (cx, cy) = lines.at;
    for y in cy - REACH / 2..=cy + REACH / 2 {
        let mut start = None;
        for x in cx - REACH / 2..=cx + REACH / 2 + 1 {
            let wall = x <= cx + REACH / 2 && map.cell(room, x, y).or_else(|| map.cell_at(x, y)).is_some_and(|cell| cell & PLAYER_MOVE_MASK != 0);
            match (wall, start) {
                (true, None) => start = Some(x),
                (false, Some(from)) => {
                    lines.half((2 * from, 2 * y + 1), (2 * x, 2 * y + 1));
                    start = None;
                }
                _ => {}
            }
        }
    }
}

impl Area {
    /// The drawing `kind` of [`DebugLines::KINDS`] around a player.
    pub(crate) fn debug_lines(&mut self, player: UnitId, kind: u8) -> Option<DebugLines> {
        let (at, room) = (self.st.units[player as usize].pos, self.st.units[player as usize].room);
        let act = room.map(|room| self.st.map.room_act(room as usize));
        let here = |room: Option<usize>| room.is_some_and(|room| Some(self.st.map.room_act(room)) == act);
        let mut lines = Lines { at, lines: Vec::new() };
        let rooms = self.st.map.rooms.iter().enumerate().filter(|&(id, _)| here(Some(id))).map(|(_, grid)| grid);
        match *DebugLines::KINDS.get(usize::from(kind))? {
            "rooms" => rooms.for_each(|grid| lines.around((grid.x0, grid.y0), grid.width, grid.height)),
            "tiles" => rooms.for_each(|grid| tiles(&mut lines, grid)),
            "blocked" => {
                let previous = std::mem::replace(&mut self.st.map.active_act, act);
                blocked(&mut lines, &self.st.map, room.map(|room| room as usize));
                self.st.map.active_act = previous;
            }
            "missiles" => {
                let rules = self.st.combat.rules.as_ref()?;
                for flight in self.st.combat.flights.values().filter(|flight| here(flight.room)) {
                    let (at, size, radius, way) = flight.reach(rules);
                    lines.around((at.0 - size / 2, at.1 - size / 2), size.max(1), size.max(1));
                    if radius > 0 {
                        lines.around((at.0 - radius, at.1 - radius), 2 * radius + 1, 2 * radius + 1);
                    }
                    lines.way(at, way);
                }
            }
            units_or_paths => {
                for unit in self.st.units.iter().filter(|unit| unit.kind != UNIT_FREED && here(unit.room.map(|room| room as usize))) {
                    if units_or_paths == "units" {
                        let size = size_x(&self.st, unit).max(1);
                        lines.around((unit.pos.0 - size / 2, unit.pos.1 - size / 2), size, size);
                        continue;
                    }
                    let point = |[x, y]: [u16; 2]| (i32::from(x), i32::from(y));
                    if let Some(path) = unit.path.dynamic.as_ref().or(unit.path.host_path.as_ref()) {
                        let left = path.point_index.max(0) as usize..(path.points.max(0) as usize).min(path.path_points.len());
                        lines.way(unit.pos, path.path_points.get(left).into_iter().flatten().copied().map(point));
                    } else if unit.kind == UNIT_PLAYER && unit.path.walk_target != [0; 2] {
                        lines.way(unit.pos, [point(unit.path.walk_target)]);
                    }
                }
            }
        }
        lines.lines.truncate(DebugLines::MOST);
        Some(DebugLines { kind, at: [at.0 as u16, at.1 as u16], lines: lines.lines })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_are_half_subtiles_around_the_player_and_end_at_the_reach() {
        let mut map = CollisionMap::default();
        let mut grid = RoomGrid::new(100, 200, 10, 5, false);
        grid.cells[11..14].fill(1);
        map.add_room(grid.clone());
        let mut lines = Lines { at: (100, 200), lines: Vec::new() };
        blocked(&mut lines, &map, Some(0));
        assert_eq!(lines.lines, [[2, 3, 8, 3]], "three subtiles of the second row");
        lines.lines.clear();
        tiles(&mut lines, &grid);
        assert_eq!(lines.lines, [[0, 0, 0, 10], [10, 0, 10, 10], [0, 0, 20, 0]]);
        lines.lines.clear();
        lines.around((500, 200), 1, 1);
        assert!(lines.lines.is_empty(), "too far");
        lines.way((100, 200), [(102, 200), (300, 200)]);
        assert_eq!(lines.lines, [[1, 1, 5, 1], [5, 1, 120, 1]]);
    }
}
