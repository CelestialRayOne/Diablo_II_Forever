//! The notices of this program, the rules a mod decides and the backups, in one window. A tab at the left edge opens it
//! and counts what is new. A new warning also shows itself for a moment.

use crate::assets::Face;
use crate::draw::Rect;
use crate::text::{HAlign, Style, VAlign};
use crate::ui::{Ui, id};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Info,
    Warning,
    Error,
}

impl Level {
    pub fn name(self) -> &'static str {
        match self {
            Self::Info => "Info",
            Self::Warning => "Warning",
            Self::Error => "Error",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notice {
    pub level: Level,
    pub text: String,
    pub seconds_ago: u64,
    /// How often it came.
    pub times: u32,
    pub unread: bool,
}

/// A rule, its value in the plain game, its value here and who set it.
pub type Rule = (String, String, String, String);

/// A hero or a shared stash and its copies, the newest first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedFile {
    pub name: String,
    pub copies: Vec<SavedCopy>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedCopy {
    pub name: String,
    pub seconds_ago: u64,
}

const SIZE: [f32; 2] = [1900., 1200.];
const HEAD: f32 = 190.;
const LINE: f32 = 40.;
/// How long a new warning shows itself.
const SHOWS_ITSELF_S: u64 = 8;
const BACK: [f32; 4] = [0.05, 0.07, 0.09, 0.97];
const EDGE: [f32; 4] = [0.36, 0.46, 0.50, 1.];
const LIT: [f32; 4] = [0.14, 0.20, 0.23, 1.];
const TEXT: [f32; 4] = [0.86, 0.90, 0.91, 1.];
const QUIET: [f32; 4] = [0.60, 0.68, 0.71, 1.];

fn color(level: Level) -> [f32; 4] {
    match level {
        Level::Info => [0.45, 0.66, 0.72, 1.],
        Level::Warning => [0.90, 0.72, 0.36, 1.],
        Level::Error => [0.90, 0.45, 0.36, 1.],
    }
}

fn ago(seconds: u64) -> String {
    match seconds {
        0..60 => "just now".into(),
        60..3600 => format!("{} min ago", seconds / 60),
        3600..172_800 => format!("{} h ago", seconds / 3600),
        _ => format!("{} days ago", seconds / 86_400),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CenterEvent {
    /// The player saw the notices.
    Read,
    /// The copy takes the place of its file.
    Restore { file: String, copy: String },
    Delete { file: String, copy: String },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Page {
    #[default]
    Notices,
    Rules,
    Backups,
}

#[derive(Default)]
pub struct NoticeCenter {
    open: bool,
    page: Page,
    scroll: usize,
    /// The first file in sight.
    files: usize,
    /// The file whose copies are shown.
    file: String,
    /// The button that waits for a second click: its copy, and whether it deletes.
    asked: Option<(String, bool)>,
}

impl NoticeCenter {
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Opens or closes the window.
    pub fn toggle(&mut self) {
        (self.open, self.scroll, self.asked) = (!self.open, 0, None);
    }

    pub fn shows_backups(&self) -> bool {
        self.open && self.page == Page::Backups
    }

    fn style(size: f32, color: [f32; 4], h: HAlign) -> Style {
        Style::new(Face::Formal, size, color).align(h, VAlign::Center)
    }

    /// The tab at the left edge, with the number of unread notices. Returns its place.
    pub fn draw_tab(&mut self, ui: &mut Ui<'_>, notices: &[Notice]) -> Rect {
        let unread = notices.iter().filter(|n| n.unread).count();
        let at = ui.anchored([0., 0.5], [0., -30.]);
        let tab = Rect::new(at[0], at[1], ui.px(if unread == 0 { 130. } else { 180. }), ui.px(56.));
        let resp = ui.interact(id(&["notice_center/tab"]), tab, true);
        let worst = notices.iter().filter(|n| n.unread).map(|n| n.level).max();
        ui.fill(tab, worst.map_or(EDGE, color));
        ui.fill(Rect::new(tab.x, tab.y + ui.px(2.), tab.w - ui.px(3.), tab.h - ui.px(4.)), if resp.hovered { LIT } else { BACK });
        let label = if unread == 0 { "Notices".to_owned() } else { format!("Notices  {unread}") };
        ui.text(&label, &Self::style(24., TEXT, HAlign::Center), tab);
        if resp.clicked {
            self.toggle();
        }
        tab
    }

    /// The newest unread warning, for a few seconds at the top of the screen.
    pub fn draw_new(&self, ui: &mut Ui<'_>, notices: &[Notice]) {
        let new = |n: &&Notice| n.unread && n.level > Level::Info && n.seconds_ago < SHOWS_ITSELF_S;
        let Some(notice) = notices.iter().rev().find(new).filter(|_| !self.open) else { return };
        let style = Self::style(28., TEXT, HAlign::Center);
        let width = ui.px(1200.);
        let lines = crate::mods_panel::wrap_text_with_measure(&notice.text, width - ui.px(60.), |t| ui.text_width(t, &style));
        let at = ui.anchored([0.5, 0.], [-600., 40.]);
        let row = ui.px(LINE);
        let plate = Rect::new(at[0], at[1], width, row * lines.len() as f32 + ui.px(24.));
        ui.fill(plate, color(notice.level));
        ui.fill(Rect::new(plate.x + ui.px(3.), plate.y + ui.px(3.), plate.w - ui.px(6.), plate.h - ui.px(6.)), BACK);
        for (i, line) in lines.iter().enumerate() {
            ui.text(line, &style, Rect::new(plate.x, plate.y + ui.px(12.) + row * i as f32, width, row));
        }
    }

    /// The window. The wheel scrolls it. Without `saves` there is no page for backups.
    pub fn draw(&mut self, ui: &mut Ui<'_>, notices: &[Notice], rules: &[Rule], saves: Option<&[SavedFile]>) -> Option<CenterEvent> {
        if !self.open {
            return None;
        }
        if saves.is_none() && self.page == Page::Backups {
            self.page = Page::Notices;
        }
        let corner = ui.anchored([0.5, 0.5], [-SIZE[0] / 2., -SIZE[1] / 2.]);
        let part = |ui: &Ui<'_>, x: f32, y: f32, w: f32, h: f32| Rect::new(corner[0] + ui.px(x), corner[1] + ui.px(y), ui.px(w), ui.px(h));
        ui.fill(part(ui, 0., 0., SIZE[0], SIZE[1]), EDGE);
        ui.fill(part(ui, 3., 3., SIZE[0] - 6., SIZE[1] - 6.), BACK);
        for (label, page, x) in [("Notices", Page::Notices, 40.), ("Rules of the mod", Page::Rules, 420.), ("Backups", Page::Backups, 800.)] {
            if page == Page::Backups && saves.is_none() {
                continue;
            }
            let tab = part(ui, x, 40., 360., 70.);
            let resp = ui.interact(id(&["notice_center/page", label]), tab, true);
            ui.fill(tab, if self.page == page { TEXT } else { EDGE });
            ui.fill(part(ui, x + 2., 42., 356., 66.), if resp.hovered || self.page == page { LIT } else { BACK });
            ui.text(label, &Self::style(28., TEXT, HAlign::Center), tab);
            if resp.clicked {
                (self.page, self.scroll, self.asked) = (page, 0, None);
            }
        }
        let close = part(ui, SIZE[0] - 240., 40., 200., 70.);
        let resp = ui.interact(id(&["notice_center/close"]), close, true);
        ui.fill(close, if resp.hovered { LIT } else { EDGE });
        ui.text("Close", &Self::style(28., TEXT, HAlign::Center), close);
        let closed = resp.clicked;
        if let (Page::Backups, Some(saves)) = (self.page, saves) {
            let event = self.draw_backups(ui, corner, saves);
            if closed {
                self.toggle();
            }
            return if closed { Some(CenterEvent::Read) } else { event };
        }

        let fits = ((SIZE[1] - HEAD - 40.) / LINE) as usize;
        let turned = -3 * ui.input.wheel as isize;
        let turn = |at: usize, all: usize| at.saturating_add_signed(turned).min(all.saturating_sub(fits));
        if self.page == Page::Rules && !rules.is_empty() {
            self.scroll = turn(self.scroll, rules.len());
            for (i, (rule, plain, here, by)) in rules.iter().skip(self.scroll).take(fits).enumerate() {
                let y = HEAD - 40. + LINE * i as f32;
                let quiet = Self::style(24., QUIET, HAlign::Left);
                let (name, place) = (Self::style(26., TEXT, HAlign::Left), part(ui, 50., y, 600., LINE));
                let rule = crate::mod_panel::ellipsized(rule, place.w, &|t| ui.text_width(t, &name));
                ui.text(&rule, &name, place);
                ui.text(here, &Self::style(26., TEXT, HAlign::Right), part(ui, 660., y, 220., LINE));
                ui.text(&format!("(plain game: {plain})"), &quiet, part(ui, 900., y, 370., LINE));
                let place = part(ui, 1280., y, SIZE[0] - 1330., LINE);
                let by = crate::mod_panel::ellipsized(by, place.w, &|t| ui.text_width(t, &quiet));
                ui.text(&by, &quiet.align(HAlign::Right, VAlign::Center), place);
            }
            if closed {
                self.toggle();
            }
            return closed.then_some(CenterEvent::Read);
        }

        // Each line: its color, its left and its right text.
        let wide = Self::style(26., TEXT, HAlign::Left);
        let mut lines: Vec<([f32; 4], String, String)> = Vec::new();
        if self.page == Page::Rules {
            lines.push((QUIET, "The rules are those of the plain game.".into(), String::new()));
        } else {
            for notice in notices.iter().rev() {
                let when = if notice.times > 1 { format!("{} times, {}", notice.times, ago(notice.seconds_ago)) } else { ago(notice.seconds_ago) };
                let parts = crate::mods_panel::wrap_text_with_measure(&notice.text, ui.px(SIZE[0] - 420.), |t| ui.text_width(t, &wide));
                let whens = std::iter::once(when).chain(std::iter::repeat(String::new()));
                lines.extend(parts.into_iter().zip(whens).map(|(text, when)| (color(notice.level), text, when)));
            }
            if notices.is_empty() {
                lines.push((QUIET, "Nothing happened yet.".into(), String::new()));
            }
        }
        self.scroll = turn(self.scroll, lines.len());
        for (i, (color, left, right)) in lines.iter().skip(self.scroll).take(fits).enumerate() {
            let y = HEAD - 40. + LINE * i as f32;
            ui.text(left, &wide.color(*color), part(ui, 50., y, SIZE[0] - 400., LINE));
            ui.text(right, &Self::style(24., QUIET, HAlign::Right), part(ui, SIZE[0] - 350., y, 300., LINE));
        }
        if closed {
            self.toggle();
        }
        closed.then_some(CenterEvent::Read)
    }

    /// The files on the left, the copies of the chosen one on the right.
    fn draw_backups(&mut self, ui: &mut Ui<'_>, corner: [f32; 2], saves: &[SavedFile]) -> Option<CenterEvent> {
        const ROW: f32 = 60.;
        let part = |ui: &Ui<'_>, x: f32, y: f32, w: f32| Rect::new(corner[0] + ui.px(x), corner[1] + ui.px(y), ui.px(w), ui.px(ROW - 8.));
        let left = Self::style(26., TEXT, HAlign::Left);
        let button = Self::style(24., TEXT, HAlign::Center);
        let top = HEAD - 40.;
        let Some(chosen) = saves.iter().find(|f| f.name == self.file).or(saves.first()) else {
            ui.text("There is no copy yet. One is made of a hero and of the shared stash before each game.", &left.color(QUIET), part(ui, 50., top, 1400.));
            return None;
        };
        let fits = ((SIZE[1] - HEAD) / ROW) as usize;
        let over_files = ui.input.cursor[0] < corner[0] + ui.px(560.);
        let turn = |at: usize, all: usize| at.saturating_add_signed(-3 * ui.input.wheel as isize).min(all.saturating_sub(fits));
        let (files_from, copies_from) = if over_files { (turn(self.files, saves.len()), self.scroll) } else { (self.files, turn(self.scroll, chosen.copies.len())) };
        (self.files, self.scroll) = (files_from.min(saves.len().saturating_sub(fits)), copies_from.min(chosen.copies.len().saturating_sub(fits)));
        let mut picked = None;
        for (i, file) in saves.iter().skip(self.files).take(fits).enumerate() {
            let row = part(ui, 40., top + ROW * i as f32, 500.);
            let resp = ui.interact(id(&["notice_center/file", &file.name]), row, true);
            ui.fill(row, if resp.hovered || file.name == chosen.name { LIT } else { BACK });
            let place = part(ui, 55., top + ROW * i as f32, 470.);
            let name = crate::mod_panel::ellipsized(&file.name, place.w, &|t| ui.text_width(t, &left));
            ui.text(&name, &left, place);
            picked = picked.or(resp.clicked.then(|| file.name.clone()));
        }
        let mut event = None;
        for (i, copy) in chosen.copies.iter().skip(self.scroll).take(fits).enumerate() {
            let y = top + ROW * i as f32;
            ui.text(&copy.name, &left, part(ui, 590., y, 400.));
            ui.text(&ago(copy.seconds_ago), &left.color(QUIET), part(ui, 1000., y, 300.));
            for (label, deletes, x) in [("Restore", false, SIZE[0] - 430.), ("Delete", true, SIZE[0] - 230.)] {
                let place = part(ui, x, y, 190.);
                let resp = ui.interact(id(&["notice_center/copy", label, &copy.name]), place, true);
                let this = (copy.name.clone(), deletes);
                let asked = self.asked.as_ref() == Some(&this);
                ui.fill(place, if asked { color(Level::Error) } else if resp.hovered { LIT } else { EDGE });
                ui.text(if asked { "Click again" } else { label }, &button, place);
                if resp.clicked && asked {
                    self.asked = None;
                    let (file, copy) = (chosen.name.clone(), copy.name.clone());
                    event = Some(if deletes { CenterEvent::Delete { file, copy } } else { CenterEvent::Restore { file, copy } });
                } else if resp.clicked {
                    self.asked = Some(this);
                }
            }
        }
        if let Some(file) = picked {
            (self.file, self.scroll, self.asked) = (file, 0, None);
        }
        event
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frontend::testing::{dump, installed};
    use crate::ui::{Input, UiState};

    #[test]
    fn the_tab_opens_the_notices_and_closing_marks_them_as_read() {
        let (assets, mut fonts) = installed();
        let notice = |level, text: &str, times| Notice { level, text: text.into(), seconds_ago: 5, times, unread: true };
        let notices = [
            notice(Level::Info, "The router opened 203.0.113.9:4000.", 1),
            notice(Level::Warning, "The router did not renew port 4000: no answer.", 3),
            notice(Level::Error, "The hero could not be copied to the backups: the disk is full.", 1),
        ];
        let rule = |of: [&str; 4]| (of[0].to_owned(), of[1].to_owned(), of[2].to_owned(), of[3].to_owned());
        let by = "set by Eastern Sun Resurrected";
        let rules = [rule(["Block chance kept while running", "33 %", "100 %", by]), rule(["Gold in the personal stash", "2500000", "2000000000", by])];
        let copies = |names: &[&str]| names.iter().map(|n| SavedCopy { name: (*n).into(), seconds_ago: 90_000 }).collect();
        let saves = [
            SavedFile { name: "Amy.d2s".into(), copies: copies(&["20261227-201500", "20261226-190000"]) },
            SavedFile { name: "ModernSharedStash.d2i".into(), copies: copies(&["20261227-201501"]) },
        ];
        let (mut center, mut st) = (NoticeCenter::default(), UiState::default());
        let mut frame = |center: &mut NoticeCenter, cursor: [f32; 2], [down, pressed, released]: [bool; 3], file: &str| {
            let input = Input { cursor, down, pressed, released, ..Default::default() };
            let mut ui = Ui::new(&assets, &mut fonts, &input, &mut st, 1920, 1080);
            center.draw_tab(&mut ui, &notices);
            center.draw_new(&mut ui, &notices);
            let event = center.draw(&mut ui, &notices, &rules, Some(&saves));
            let list = ui.finish().0;
            if !file.is_empty() {
                dump(file, &list, &fonts, 1920, 1080);
            }
            event
        };
        let far = [-9., -9.];
        let (rest, press, release) = ([false; 3], [true, true, false], [false, false, true]);
        frame(&mut center, far, rest, "notice-new.png");
        let at = |x: f32, y: f32| [960. + (x - SIZE[0] / 2.) * 0.5, 540. + (y - SIZE[1] / 2.) * 0.5];
        for (point, open, page) in [([20., 540.], true, Page::Notices), (at(600., 75.), true, Page::Rules), (at(100., 75.), true, Page::Notices)] {
            frame(&mut center, point, press, "");
            assert_eq!(frame(&mut center, point, release, ""), None);
            assert_eq!((center.is_open(), center.page), (open, page));
        }
        frame(&mut center, far, rest, "notice-center.png");
        center.page = Page::Rules;
        frame(&mut center, far, rest, "notice-rules.png");
        center.page = Page::Notices;
        // A copy is put back or deleted only after a second click on the same button.
        let mut click = |center: &mut NoticeCenter, point| {
            frame(center, point, press, "");
            frame(center, point, release, "")
        };
        let (restore, delete) = (at(SIZE[0] - 340., 175.), at(SIZE[0] - 140., 175.));
        assert_eq!(click(&mut center, at(980., 75.)), None);
        assert_eq!(click(&mut center, restore), None);
        assert_eq!(click(&mut center, delete), None, "another button asks anew");
        let (file, copy) = ("Amy.d2s".to_owned(), "20261227-201500".to_owned());
        assert_eq!(click(&mut center, delete), Some(CenterEvent::Delete { file, copy }));
        assert_eq!(click(&mut center, at(100., 235.)), None, "the stash");
        assert_eq!(click(&mut center, restore), None);
        let (file, copy) = ("ModernSharedStash.d2i".to_owned(), "20261227-201501".to_owned());
        assert_eq!(click(&mut center, restore), Some(CenterEvent::Restore { file, copy }));
        frame(&mut center, restore, rest, "notice-backups.png");
        let close = at(SIZE[0] - 100., 75.);
        frame(&mut center, close, press, "");
        assert_eq!(frame(&mut center, close, release, ""), Some(CenterEvent::Read));
        assert!(!center.is_open());
    }
}
