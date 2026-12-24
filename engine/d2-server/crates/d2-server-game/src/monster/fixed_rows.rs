//! Where this game's tables hold the skills and missiles that have rules of their own.

use std::io;

pub(crate) use d2_tables::fixed_rows::FixedRows;
use d2_tables::table::Table;

pub(crate) fn load(archives: &mut crate::data_source::DataSource) -> io::Result<FixedRows> {
    let mut read = |name: &str| -> io::Result<Option<Table>> {
        let member = archives.read(&format!(r"data\global\excel\{name}")).map_err(io::Error::other)?;
        Ok(member.map(|member| Table::parse(name, &member.bytes)))
    };
    Ok(match (read("skills.txt")?, read("missiles.txt")?) {
        (Some(skills), Some(missiles)) => FixedRows::new(&skills, &missiles),
        _ => FixedRows::default(),
    })
}
