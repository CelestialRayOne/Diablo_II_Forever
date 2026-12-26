//! ESR's Chronicle: taking up an identified item counts as finding it, and drops that are missing in it say so.

use crate::settings::GameSettings;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tracker {
    /// Items that arrive identified count when they are picked up or made in the cube.
    pub on_acquire: bool,
    /// Drops that the Chronicle lacks get a line below their name.
    pub mark_drops: bool,
    /// The color code before that line.
    pub color: String,
}

pub fn read(settings: &GameSettings) -> Option<Tracker> {
    let file = settings.plugin("chronicle-tracker", "chronicle-tracker")?;
    let on = |key: &str| file.get(key).and_then(|v| v.as_bool()).unwrap_or(true);
    Some(Tracker {
        on_acquire: on("complete_on_acquire"),
        mark_drops: on("mark_ground_labels"),
        color: file.get("label_color").and_then(|v| v.as_str()).unwrap_or("ÿc1").to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parts_can_be_turned_off() {
        let parse = |text: &str| read(&GameSettings::parse([("chronicle-tracker".to_owned(), text.to_owned())].into()).unwrap().0);
        assert_eq!(parse("[chronicle-tracker]\n"), Some(Tracker { on_acquire: true, mark_drops: true, color: "ÿc1".into() }));
        assert_eq!(parse("[chronicle-tracker]\ncomplete_on_acquire = false\nlabel_color = \"ÿc4\"\n"), Some(Tracker { on_acquire: false, mark_drops: true, color: "ÿc4".into() }));
        assert!(parse("[chronicle-tracker]\nenabled = false\n").is_none());
    }
}
