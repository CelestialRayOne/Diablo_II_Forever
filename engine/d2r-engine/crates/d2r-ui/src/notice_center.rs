//! The notices of this program and the rules a mod decides, in one window. A tab at the left edge opens it and counts
//! what is new. A new warning also shows itself for a moment.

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

const SIZE: [f32; 2] = [1500., 1200.];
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
        _ => format!("{} h ago", seconds / 3600),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CenterEvent {
    /// The player saw the notices.
    Read,
}

#[derive(Default)]
pub struct NoticeCenter {
    open: bool,
    rules: bool,
    scroll: usize,
}

impl NoticeCenter {
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Opens or closes the window.
    pub fn toggle(&mut self) {
        (self.open, self.scroll) = (!self.open, 0);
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

    /// The window. The wheel scrolls it.
    pub fn draw(&mut self, ui: &mut Ui<'_>, notices: &[Notice], rules: &[Rule]) -> Option<CenterEvent> {
        if !self.open {
            return None;
        }
        let corner = ui.anchored([0.5, 0.5], [-SIZE[0] / 2., -SIZE[1] / 2.]);
        let part = |ui: &Ui<'_>, x: f32, y: f32, w: f32, h: f32| Rect::new(corner[0] + ui.px(x), corner[1] + ui.px(y), ui.px(w), ui.px(h));
        ui.fill(part(ui, 0., 0., SIZE[0], SIZE[1]), EDGE);
        ui.fill(part(ui, 3., 3., SIZE[0] - 6., SIZE[1] - 6.), BACK);
        for (label, rules_tab, x) in [("Notices", false, 40.), ("Rules of the mod", true, 420.)] {
            let tab = part(ui, x, 40., 360., 70.);
            let resp = ui.interact(id(&["notice_center/page", label]), tab, true);
            ui.fill(tab, if self.rules == rules_tab { TEXT } else { EDGE });
            ui.fill(part(ui, x + 2., 42., 356., 66.), if resp.hovered || self.rules == rules_tab { LIT } else { BACK });
            ui.text(label, &Self::style(28., TEXT, HAlign::Center), tab);
            if resp.clicked {
                (self.rules, self.scroll) = (rules_tab, 0);
            }
        }
        let close = part(ui, SIZE[0] - 240., 40., 200., 70.);
        let resp = ui.interact(id(&["notice_center/close"]), close, true);
        ui.fill(close, if resp.hovered { LIT } else { EDGE });
        ui.text("Close", &Self::style(28., TEXT, HAlign::Center), close);
        let closed = resp.clicked;

        // Each line: its color, its left and its right text.
        let wide = Self::style(26., TEXT, HAlign::Left);
        let mut lines: Vec<([f32; 4], String, String)> = Vec::new();
        if self.rules {
            lines.extend(rules.iter().map(|(rule, plain, here, by)| (TEXT, rule.clone(), format!("{here}   (plain game: {plain})   {by}"))));
            if rules.is_empty() {
                lines.push((QUIET, "The rules are those of the plain game.".into(), String::new()));
            }
        } else {
            for notice in notices.iter().rev() {
                let when = if notice.times > 1 { format!("{} times, {}", notice.times, ago(notice.seconds_ago)) } else { ago(notice.seconds_ago) };
                let parts = crate::mods_panel::wrap_text_with_measure(&notice.text, ui.px(1080.), |t| ui.text_width(t, &wide));
                let whens = std::iter::once(when).chain(std::iter::repeat(String::new()));
                lines.extend(parts.into_iter().zip(whens).map(|(text, when)| (color(notice.level), text, when)));
            }
            if notices.is_empty() {
                lines.push((QUIET, "Nothing happened yet.".into(), String::new()));
            }
        }
        let fits = ((SIZE[1] - HEAD - 40.) / LINE) as usize;
        self.scroll = self.scroll.saturating_add_signed(-3 * ui.input.wheel as isize).min(lines.len().saturating_sub(fits));
        for (i, (color, left, right)) in lines.iter().skip(self.scroll).take(fits).enumerate() {
            let y = HEAD - 40. + LINE * i as f32;
            ui.text(left, &wide.color(*color), part(ui, 50., y, 1100., LINE));
            ui.text(right, &Self::style(24., QUIET, HAlign::Right), part(ui, 850., y, SIZE[0] - 900., LINE));
        }
        if closed {
            self.toggle();
        }
        closed.then_some(CenterEvent::Read)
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
        let rules = [("Highest chance to hit".to_owned(), "95 %".to_owned(), "100 %".to_owned(), "set by A".to_owned())];
        let (mut center, mut st) = (NoticeCenter::default(), UiState::default());
        let mut frame = |center: &mut NoticeCenter, cursor: [f32; 2], [down, pressed, released]: [bool; 3], file: &str| {
            let input = Input { cursor, down, pressed, released, ..Default::default() };
            let mut ui = Ui::new(&assets, &mut fonts, &input, &mut st, 1920, 1080);
            center.draw_tab(&mut ui, &notices);
            center.draw_new(&mut ui, &notices);
            let event = center.draw(&mut ui, &notices, &rules);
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
        for (point, open, rules_page) in [([20., 540.], true, false), (at(600., 75.), true, true), (at(100., 75.), true, false)] {
            frame(&mut center, point, press, "");
            assert_eq!(frame(&mut center, point, release, ""), None);
            assert_eq!((center.is_open(), center.rules), (open, rules_page));
        }
        frame(&mut center, far, rest, "notice-center.png");
        let close = at(SIZE[0] - 100., 75.);
        frame(&mut center, close, press, "");
        assert_eq!(frame(&mut center, close, release, ""), Some(CenterEvent::Read));
        assert!(!center.is_open());
    }
}
