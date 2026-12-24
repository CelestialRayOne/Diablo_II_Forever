//! The client's rules for single skills, on tables that put those skills elsewhere.
//!
//! The rules name a skill by its number in the base game. ESR keeps the skills but reorders them, so a skill
//! number from the server goes through [`base`] before it is compared, and [`own`] gives the number to send or
//! look up. Until the game's tables are read, and for the base game, every number stays as it is.

use std::sync::OnceLock;

use d2_tables::{fixed_rows::FixedRows, table::Table};
use d2r_assets::gamefiles;

/// Where this game's tables hold the skills. None for the base game, and until the game files are open.
fn rows() -> Option<&'static FixedRows> {
    static ROWS: OnceLock<Option<FixedRows>> = OnceLock::new();
    if let Some(rows) = ROWS.get() {
        return rows.as_ref();
    }
    let files = gamefiles::active()?;
    ROWS.get_or_init(|| {
        if !files.has_overlays() {
            return None;
        }
        let read = |name: &str| files.read(&format!("data/global/excel/{name}")).map(|bytes| Table::parse(name, &bytes)).ok();
        Some(FixedRows::new(&read("skills.txt")?, &read("missiles.txt")?))
    })
    .as_ref()
}

fn change<T: Copy + TryInto<i32> + TryFrom<i32> + From<u16>>(skill: T, to: impl Fn(&FixedRows, i32) -> i32) -> T {
    let (Some(rows), Ok(id)) = (rows(), skill.try_into()) else { return skill };
    let moved = to(rows, id);
    if moved == id { skill } else { T::try_from(moved).unwrap_or_else(|_| T::from(u16::MAX)) }
}

/// The base number of a skill of this game. A skill that only took over a known number gives 65,535.
pub fn base<T: Copy + TryInto<i32> + TryFrom<i32> + From<u16>>(skill: T) -> T {
    change(skill, FixedRows::base_skill)
}

/// The number this game's tables give base skill `skill`, or 65,535 when they have no such skill.
pub fn own<T: Copy + TryInto<i32> + TryFrom<i32> + From<u16>>(skill: T) -> T {
    change(skill, FixedRows::skill)
}

/// The row that holds base missile `missile`, or 65,535.
pub fn own_missile(missile: u16) -> u16 {
    rows().map_or(missile, |rows| u16::try_from(rows.missile(missile.into())).unwrap_or(u16::MAX))
}
