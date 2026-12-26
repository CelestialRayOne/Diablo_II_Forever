//! What happened around the games: kept for the player to read, because nobody looks at the log file.
use std::collections::VecDeque;
use std::sync::{Mutex, MutexGuard};
use std::time::Instant;

pub use d2r_ui::notice_center::Level;
use d2r_ui::notice_center::{CenterEvent, Notice, NoticeCenter, Rule};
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
    let settings = crate::native_profile::data_profile().settings();
    settings.decisions().into_iter().map(|d| (d.rule.to_owned(), d.plain, d.here)).collect()
}

/// The tab and, once open, its window.
pub fn draw(center: &mut NoticeCenter, ui: &mut Ui<'_>) {
    let all = all();
    ui.with_pointer_blocked(center.is_open(), |ui| center.draw_tab(ui, &all));
    let rules = if center.is_open() { rules() } else { Vec::new() };
    if center.draw(ui, &all, &rules) == Some(CenterEvent::Read) {
        mark_read();
    }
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
