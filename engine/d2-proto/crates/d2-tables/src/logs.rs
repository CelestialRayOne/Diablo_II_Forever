//! What a mod asks to see in the logs: `[d2rloader.developer.logs]` of its `d2rloader.toml`.
//!
//! Four of D2RLoader's switches are not read. Hosting is always logged. The others have no subject here: the messages
//! of Blizzard's own code, the check of compiled tables (tables are read as text), the choice of archives to download.

use toml::Table;

/// What a log line is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Subject {
    Tables,
    Json,
    /// The layout of a panel is read when the panel is made.
    Panels,
    Fonts,
    Sprites,
    Models,
    /// Every file the game reads.
    Files,
    /// Which mods replace files.
    Mounts,
    Mods,
    Characters,
    Chat,
}

impl Subject {
    pub const ALL: [(&'static str, Self); 11] = [
        ("excel_files", Self::Tables),
        ("json_resources", Self::Json),
        ("widget_panels", Self::Panels),
        ("fonts", Self::Fonts),
        ("sprites", Self::Sprites),
        ("models", Self::Models),
        ("casc_files", Self::Files),
        ("archive_mounts", Self::Mounts),
        ("extension_details", Self::Mods),
        ("character_environment", Self::Characters),
        ("chat_messages", Self::Chat),
    ];
}

/// The subjects that are logged.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Logs(u16);

impl Logs {
    pub const NONE: Self = Self(0);

    pub fn on(self, subject: Subject) -> bool {
        self.0 & (1 << subject as u16) != 0
    }

    /// The switches of `table`, and each value that is neither true nor false.
    pub(crate) fn read(table: &Table) -> (Self, Vec<String>) {
        let mut wrong = Vec::new();
        let mut switch = |name: &str, default: bool| match table.get(name) {
            None => default,
            Some(value) => value.as_bool().unwrap_or_else(|| {
                wrong.push(format!("d2rloader.toml [logs] {name} = {value}: not true or false"));
                default
            }),
        };
        let mut logs = Self::NONE;
        if switch("enabled", false) {
            for (name, subject) in Subject::ALL {
                logs.0 |= u16::from(switch(name, false)) << subject as u16;
            }
        }
        (logs, wrong)
    }
}

/// Whether the enabled mod asks for lines about `subject`.
pub fn on(subject: Subject) -> bool {
    crate::settings::installed().is_some_and(|settings| settings.logs.on(subject))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_switch_turns_all_others_off() {
        let read = |text: &str| Logs::read(&text.parse().unwrap());
        let (logs, wrong) = read("enabled = true\nexcel_files = true\nfonts = false\nsprites = 1\n");
        assert!(logs.on(Subject::Tables) && !logs.on(Subject::Fonts) && !logs.on(Subject::Sprites) && !logs.on(Subject::Chat));
        assert_eq!(wrong.len(), 1, "{wrong:?}");
        assert_eq!(read("enabled = false\nexcel_files = true\n").0, Logs::NONE);
        assert_eq!(read("excel_files = true\n").0, Logs::NONE);
        let all: String = Subject::ALL.iter().map(|(name, _)| format!("{name} = true\n")).collect();
        let (logs, _) = read(&format!("enabled = true\n{all}"));
        assert!(Subject::ALL.iter().all(|&(_, subject)| logs.on(subject)));
    }
}
