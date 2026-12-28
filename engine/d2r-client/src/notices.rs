//! What happened around the games: kept for the player to read, because nobody looks at the log file.
use std::collections::VecDeque;
use std::sync::{Mutex, MutexGuard};
use std::time::Instant;

pub use d2r_ui::notice_center::Level;
use d2r_ui::notice_center::{CenterEvent, Notice, NoticeCenter, Rule, SavedFile};
use d2r_ui::ui::Ui;

/// The oldest notices make room.
const KEPT: usize = 200;

struct Entry {
    level: Level,
    text: String,
    at: Instant,
    times: u32,
    unread: bool,
}

#[derive(Default)]
struct Notices(VecDeque<Entry>);

impl Notices {
    fn add(&mut self, level: Level, text: String) {
        // The same notice again moves to the end and counts.
        let before = self.0.iter().position(|e| e.level == level && e.text == text).and_then(|i| self.0.remove(i));
        let times = before.map_or(1, |e| e.times.saturating_add(1));
        self.0.push_back(Entry { level, text, at: Instant::now(), times, unread: true });
        while self.0.len() > KEPT {
            self.0.pop_front();
        }
    }

    fn all(&self) -> Vec<Notice> {
        let shown = |e: &Entry| Notice { level: e.level, text: e.text.clone(), seconds_ago: e.at.elapsed().as_secs(), times: e.times, unread: e.unread };
        self.0.iter().map(shown).collect()
    }
}

static NOTICES: Mutex<Notices> = Mutex::new(Notices(VecDeque::new()));

fn notices() -> MutexGuard<'static, Notices> {
    NOTICES.lock().unwrap_or_else(|e| e.into_inner())
}

/// Tells the player, and the log.
pub fn tell(level: Level, text: impl Into<String>) {
    let text = text.into();
    eprintln!("notice: {text}");
    notices().add(level, text);
}

pub fn all() -> Vec<Notice> {
    notices().all()
}

pub fn mark_read() {
    notices().0.iter_mut().for_each(|e| e.unread = false);
}

/// The rules the running mod decides.
pub fn rules() -> Vec<Rule> {
    if !crate::native_profile::data_profile().is_d2rloader() {
        return Vec::new();
    }
    let by = |mods: Vec<String>| if mods.is_empty() { String::new() } else { format!("set by {}", mods.join(", then by ")) };
    d2_tables::decided::decisions().into_iter().map(|d| (d.rule.to_owned(), d.plain, d.here, by(d.by))).collect()
}

/// Tells the player what changed when a settings file of a mod does.
pub fn watch_settings(mods: Vec<d2_tables::settings::Package>) {
    static WATCHED: std::sync::Once = std::sync::Once::new();
    WATCHED.call_once(|| d2_tables::settings::watch(mods, |read| settings_read(read).into_iter().for_each(|(level, text)| tell(level, text))));
}

fn settings_read(read: Result<d2_tables::settings::Reread, String>) -> Vec<(Level, String)> {
    let read = match read {
        Ok(read) => read,
        Err(why) => return vec![(Level::Warning, format!("The mod's settings were not read again, the old ones count. {why}"))],
    };
    let mut said: Vec<_> = read.problems.into_iter().map(|problem| (Level::Warning, format!("mod settings: {problem}"))).collect();
    said.extend(read.changes.into_iter().map(|c| (Level::Info, format!("The mod changed a setting. {}: {} instead of {}.", c.rule, c.here, c.plain))));
    if read.later {
        said.push((Level::Info, "Other settings of the mod changed too. They count when the game starts again.".into()));
    }
    said
}

/// The tab and, once open, its window. Backups can be put back only where `saves` is given. Returns what to do with one.
pub fn draw(center: &mut NoticeCenter, ui: &mut Ui<'_>, saves: Option<&[SavedFile]>) -> Option<CenterEvent> {
    let all = all();
    ui.with_pointer_blocked(center.is_open(), |ui| center.draw_tab(ui, &all));
    let rules = if center.is_open() { rules() } else { Vec::new() };
    let event = center.draw(ui, &all, &rules, saves);
    if event == Some(CenterEvent::Read) {
        mark_read();
    }
    event
}

/// Closes the window; what it showed is read. True when it was open.
pub fn close(center: &mut NoticeCenter) -> bool {
    let open = center.is_open();
    if open {
        center.toggle();
        mark_read();
    }
    open
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_settings_file_read_again_is_told() {
        let change = d2_tables::decided::Decision { rule: "Console", plain: "off".into(), here: "on".into(), by: Vec::new() };
        let read = d2_tables::settings::Reread { changes: vec![change], later: true, problems: vec!["x".into()] };
        let said: Vec<_> = settings_read(Ok(read)).into_iter().map(|(_, text)| text).collect();
        assert_eq!(said[1], "The mod changed a setting. Console: on instead of off.");
        assert_eq!(said.len(), 3);
        assert_eq!(settings_read(Err("why".into())).len(), 1);
    }

    #[test]
    fn a_repeated_notice_counts_and_the_oldest_make_room() {
        let mut notices = Notices::default();
        notices.add(Level::Warning, "a".into());
        notices.add(Level::Info, "b".into());
        notices.0.iter_mut().for_each(|e| e.unread = false);
        notices.add(Level::Warning, "a".into());
        let shown: Vec<_> = notices.all().into_iter().map(|n| (n.text, n.times, n.unread)).collect();
        assert_eq!(shown, [("b".to_owned(), 1, false), ("a".to_owned(), 2, true)]);
        for i in 0..KEPT + 5 {
            notices.add(Level::Info, i.to_string());
        }
        assert_eq!((notices.0.len(), notices.all()[0].text.as_str()), (KEPT, "5"));
    }
}
