//! The public games of a game list: filters, one line per game, and everything known about the chosen one.

use super::text_input::{TextEvent, TextInput, TextKey};
use crate::assets::Face;
use crate::draw::Rect;
use crate::text::{HAlign, Style, VAlign};
use crate::ui::{Ui, id};

const SIZE: [f32; 2] = [2200., 1500.];
const ROWS: usize = 14;
const ROW: f32 = 58.;
const TOP: f32 = 360.;
const BACK: [f32; 4] = [0.05, 0.07, 0.09, 0.97];
const EDGE: [f32; 4] = [0.36, 0.46, 0.50, 1.];
const FIELD: [f32; 4] = [0.02, 0.03, 0.04, 1.];
const LIT: [f32; 4] = [0.14, 0.20, 0.23, 1.];
const CHOSEN: [f32; 4] = [0.17, 0.30, 0.34, 1.];
const TEXT: [f32; 4] = [0.86, 0.90, 0.91, 1.];
const QUIET: [f32; 4] = [0.60, 0.68, 0.71, 1.];
const WARN: [f32; 4] = [0.90, 0.68, 0.24, 1.];
const DIFFICULTIES: [&str; 3] = ["Normal", "Nightmare", "Hell"];
/// The columns: title, left edge, width.
const COLUMNS: [(&str, f32, f32); 6] =
    [("Host", 60., 330.), ("Description", 400., 640.), ("Difficulty", 1050., 330.), ("Players", 1390., 150.), ("Mod", 1550., 410.), ("Password", 1970., 150.)];

/// One game of the list.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GameRow {
    pub address: String,
    pub host: String,
    pub level: u8,
    pub description: String,
    pub mod_name: String,
    pub version: String,
    /// 0 to 2.
    pub difficulty: u8,
    pub hardcore: bool,
    pub locked: bool,
    /// 0: any level.
    pub levels_apart: u8,
    pub players: u8,
    pub seats: u8,
    pub minutes: u32,
    /// Why the chosen hero cannot join, as far as the list tells. Empty: nothing is known against it.
    pub against: String,
}

/// What the player wants to see.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Filters {
    pub difficulty: Option<u8>,
    pub free: bool,
    pub open: bool,
    pub same_mod: bool,
    pub my_level: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BrowserEvent {
    /// Ask the list again, with [`GameBrowser::filters`] and [`GameBrowser::text`].
    Search,
    /// Join this game.
    Join(GameRow),
    Close,
}

#[derive(Clone, Debug)]
pub struct GameBrowser {
    server: TextInput,
    search: TextInput,
    /// The search field has the keys, not the address.
    searching: bool,
    pub filters: Filters,
    pub rows: Vec<GameRow>,
    /// What the list says about itself: an error, or that it is being read.
    pub note: String,
    chosen: Option<usize>,
    first: usize,
}

impl GameBrowser {
    pub fn new(server: &str) -> Self {
        let mut address = TextInput::new(super::host_panel::LIST_MAX, false);
        address.set_text(server);
        Self {
            server: address, search: TextInput::new(40, false), searching: !server.is_empty(),
            filters: Filters { free: true, same_mod: true, ..Filters::default() },
            rows: Vec::new(), note: String::new(), chosen: None, first: 0,
        }
    }

    pub fn server(&self) -> String {
        self.server.text().split_whitespace().collect()
    }

    pub fn text(&self) -> &str {
        self.search.text().trim()
    }

    /// The answer of the list. The chosen game stays chosen while it is listed.
    pub fn show(&mut self, rows: Vec<GameRow>, note: String) {
        let address = self.chosen.and_then(|i| self.rows.get(i)).map(|row| row.address.clone());
        self.chosen = address.and_then(|address| rows.iter().position(|row| row.address == address));
        (self.rows, self.note, self.first) = (rows, note, 0);
    }

    fn step(&mut self, by: isize) {
        let last = self.rows.len().saturating_sub(1);
        let to = self.chosen.map_or(0, |at| at.saturating_add_signed(by).min(last));
        if to < self.rows.len() {
            self.chosen = Some(to);
            self.first = self.first.clamp((to + 1).saturating_sub(ROWS), to);
        }
    }

    fn join(&self) -> Option<BrowserEvent> {
        self.chosen.and_then(|i| self.rows.get(i)).cloned().map(BrowserEvent::Join)
    }

    pub fn draw(&mut self, ui: &mut Ui<'_>, keys: &[TextKey]) -> Option<BrowserEvent> {
        let mut out = None;
        for &key in keys {
            match key {
                TextKey::Up => self.step(-1),
                TextKey::Down => self.step(1),
                key => {
                    let input = if self.searching { &mut self.search } else { &mut self.server };
                    match input.apply(key, &[]) {
                        Some(TextEvent::Submit) => out = Some(BrowserEvent::Search),
                        Some(TextEvent::Escape) => out = Some(BrowserEvent::Close),
                        Some(TextEvent::Next | TextEvent::Previous) => self.searching = !self.searching,
                        None => {}
                    }
                }
            }
        }
        let corner = ui.anchored([0.5, 0.5], [-SIZE[0] / 2., -SIZE[1] / 2.]);
        let part = |ui: &Ui<'_>, x: f32, y: f32, w: f32, h: f32| Rect::new(corner[0] + ui.px(x), corner[1] + ui.px(y), ui.px(w), ui.px(h));
        let window = part(ui, 0., 0., SIZE[0], SIZE[1]);
        ui.fill(window, EDGE);
        ui.fill(part(ui, 3., 3., SIZE[0] - 6., SIZE[1] - 6.), BACK);
        let style = |size, color, h| Style::new(Face::Formal, size, color).align(h, VAlign::Center);
        ui.text("Public games", &style(42., TEXT, HAlign::Center), part(ui, 40., 20., SIZE[0] - 80., 60.));

        for (search, label, x, w) in [(false, "Address of the game list", 60., 1000.), (true, "Search", 1140., 1000.)] {
            ui.text(label, &style(26., QUIET, HAlign::Left), part(ui, x, 90., w, 36.));
            let resp = ui.interact(id(&["frontend/game_browser/field", label]), part(ui, x, 130., w, 58.), true);
            if resp.clicked {
                self.searching = search;
            }
            let focused = self.searching == search;
            ui.fill(part(ui, x, 130., w, 58.), if focused { TEXT } else { EDGE });
            ui.fill(part(ui, x + 2., 132., w - 4., 54.), FIELD);
            let input = if search { &mut self.search } else { &mut self.server };
            input.draw(ui, part(ui, x + 16., 132., w - 32., 54.), &style(28., TEXT, HAlign::Left), focused, QUIET, &[]);
        }

        let button = |ui: &mut Ui<'_>, label: &str, at: [f32; 4], on: bool, enabled: bool| {
            let [x, y, w, h] = at;
            let place = part(ui, x, y, w, h);
            let resp = ui.interact(id(&["frontend/game_browser/button", label.split(':').next().unwrap_or(label)]), place, enabled);
            ui.fill(place, EDGE);
            ui.fill(part(ui, x + 2., y + 2., w - 4., h - 4.), if on { CHOSEN } else if resp.hovered && enabled { LIT } else { BACK });
            ui.text(label, &style(26., if enabled { TEXT } else { QUIET }, HAlign::Center), place);
            resp.clicked && enabled
        };
        let f = &mut self.filters;
        let before = *f;
        let difficulty = f.difficulty.and_then(|d| DIFFICULTIES.get(usize::from(d))).unwrap_or(&"all");
        if button(ui, &format!("Difficulty: {difficulty}"), [60., 212., 400., 56.], f.difficulty.is_some(), true) {
            f.difficulty = match f.difficulty {
                None => Some(0),
                Some(d) if d < 2 => Some(d + 1),
                Some(_) => None,
            };
        }
        let flags = [("Free seat", &mut f.free), ("No password", &mut f.open), ("Same mod", &mut f.same_mod), ("Takes my level", &mut f.my_level)];
        for (i, (label, flag)) in flags.into_iter().enumerate() {
            if button(ui, label, [480. + 340. * i as f32, 212., 320., 56.], *flag, true) {
                *flag = !*flag;
            }
        }
        if button(ui, "Refresh", [1840., 212., 300., 56.], false, true) || *f != before {
            out = Some(BrowserEvent::Search);
        }

        for (title, x, w) in COLUMNS {
            ui.text(title, &style(24., QUIET, HAlign::Left), part(ui, x, TOP - 60., w, 40.));
        }
        ui.fill(part(ui, 50., TOP - 14., SIZE[0] - 100., 2.), EDGE);
        let table = part(ui, 50., TOP, SIZE[0] - 100., ROW * ROWS as f32);
        let last = self.rows.len().saturating_sub(ROWS);
        if ui.over(table) && ui.input.wheel != 0 {
            self.first = self.first.saturating_add_signed(-ui.input.wheel as isize * 3);
        }
        self.first = self.first.min(last);
        for (line, row) in self.rows.iter().skip(self.first).take(ROWS).enumerate() {
            let y = TOP + ROW * line as f32;
            let place = part(ui, 50., y, SIZE[0] - 100., ROW - 4.);
            let resp = ui.interact(id(&["frontend/game_browser/row", &line.to_string()]), place, true);
            let at = self.first + line;
            if resp.clicked {
                self.chosen = Some(at);
            }
            if self.chosen == Some(at) {
                ui.fill(place, CHOSEN);
            } else if resp.hovered {
                ui.fill(place, LIT);
            }
            let color = if row.against.is_empty() { TEXT } else { QUIET };
            let cells = [
                row.host.clone(), row.description.clone(), mode(row), format!("{} / {}", row.players, row.seats), row.mod_name.clone(),
                if row.locked { "yes" } else { "" }.to_owned(),
            ];
            for ((_, x, w), text) in COLUMNS.into_iter().zip(cells) {
                let text = cut(ui, &text, &style(26., color, HAlign::Left), w - 16.);
                ui.text(&text, &style(26., color, HAlign::Left), part(ui, x, y, w - 10., ROW - 4.));
            }
        }
        if last > 0 {
            let all = ROW * ROWS as f32;
            let (h, y) = (all * ROWS as f32 / self.rows.len() as f32, all * self.first as f32 / self.rows.len() as f32);
            ui.fill(part(ui, SIZE[0] - 46., TOP, 10., all), FIELD);
            ui.fill(part(ui, SIZE[0] - 46., TOP + y, 10., h.max(20.)), EDGE);
        }
        let below = TOP + ROW * ROWS as f32 + 14.;
        ui.fill(part(ui, 50., below, SIZE[0] - 100., 2.), EDGE);
        let chosen = self.chosen.and_then(|i| self.rows.get(i));
        let lines = chosen.map_or_else(|| ["Choose a game.".to_owned(), String::new()], about);
        for (i, line) in lines.iter().enumerate() {
            ui.text(line, &style(26., TEXT, HAlign::Left), part(ui, 60., below + 14. + 40. * i as f32, SIZE[0] - 120., 40.));
        }
        if let Some(row) = chosen {
            ui.text(&row.against, &style(26., WARN, HAlign::Left), part(ui, 60., below + 94., SIZE[0] - 120., 40.));
        }
        ui.text(&self.note, &style(24., QUIET, HAlign::Left), part(ui, 60., SIZE[1] - 86., 1300., 56.));
        if button(ui, "Join", [1480., SIZE[1] - 92., 320., 64.], false, chosen.is_some()) {
            out = self.join();
        }
        if button(ui, "Close", [1820., SIZE[1] - 92., 320., 64.], false, true) {
            out = Some(BrowserEvent::Close);
        }
        if ui.input.pressed {
            ui.consumed = true;
        }
        out
    }
}

fn mode(row: &GameRow) -> String {
    let name = DIFFICULTIES.get(usize::from(row.difficulty)).unwrap_or(&"");
    if row.hardcore { format!("{name}, hardcore") } else { (*name).to_owned() }
}

fn about(row: &GameRow) -> [String; 2] {
    let level = if row.level > 0 { format!(", level {}", row.level) } else { String::new() };
    let levels = if row.levels_apart > 0 { format!("for heroes up to {} levels from the host", row.levels_apart) } else { "for heroes of every level".to_owned() };
    let password = if row.locked { ", with a password" } else { "" };
    let version = if row.version.is_empty() { String::new() } else { format!(" {}", row.version) };
    [
        format!("{}{level}: {}, {} of {} players, {levels}{password}", row.host, mode(row), row.players, row.seats),
        format!("{}{version}   listed for {} min   {}", row.mod_name, row.minutes, row.address),
    ]
}

/// `text` as far as it fits.
fn cut(ui: &Ui<'_>, text: &str, style: &Style, width: f32) -> String {
    let width = ui.px(width);
    if ui.text_width(text, style) <= width {
        return text.to_owned();
    }
    let mut kept = text.to_owned();
    while kept.pop().is_some() && ui.text_width(&format!("{kept}..."), style) > width {}
    format!("{}...", kept.trim_end())
}

#[cfg(test)]
mod tests {
    use super::super::testing::{dump, installed};
    use super::*;
    use crate::ui::{Input, UiState};

    fn row(n: usize) -> GameRow {
        GameRow {
            address: format!("203.0.113.{n}:4000"), host: format!("Hero{n}"), level: 40, description: "Cows and runes until the server falls over, everyone welcome".into(),
            mod_name: "Eastern Sun Resurrected".into(), version: "3.10".into(), difficulty: (n % 3) as u8, hardcore: n % 4 == 0, locked: n % 5 == 0,
            levels_apart: 10, players: 3, seats: 8, minutes: 12, against: if n == 2 { "Your hero is level 80; this game takes levels 30 to 50.".into() } else { String::new() },
        }
    }

    #[test]
    fn games_are_filtered_scrolled_chosen_and_joined() {
        let (assets, mut fonts) = installed();
        let (mut browser, mut st) = (GameBrowser::new("games.example"), UiState::default());
        browser.show((0..60).map(row).collect(), "60 games".into());
        let mut frame = |browser: &mut GameBrowser, keys: &[TextKey], cursor: [f32; 2], button: [bool; 3], wheel: i32| {
            let input = Input { cursor, down: button[0], pressed: button[1], released: button[2], wheel, ..Default::default() };
            let mut ui = Ui::new(&assets, &mut fonts, &input, &mut st, 1920, 1080);
            let event = browser.draw(&mut ui, keys);
            let list = ui.finish().0;
            if cursor[0] < 0. {
                dump("game-browser.png", &list, &fonts, 1920, 1080);
            }
            event
        };
        let at = |x: f32, y: f32| [960. + (x - SIZE[0] / 2.) * 0.5, 540. + (y - SIZE[1] / 2.) * 0.5];
        let mut click = |browser: &mut GameBrowser, point: [f32; 2]| {
            frame(browser, &[], point, [true, true, false], 0);
            frame(browser, &[], point, [false, false, true], 0)
        };
        assert_eq!(click(&mut browser, at(1500., SIZE[1] - 60.)), None, "nothing is chosen yet");
        assert_eq!(click(&mut browser, at(200., TOP + ROW * 2.5)), None);
        assert_eq!(click(&mut browser, at(1500., SIZE[1] - 60.)), Some(BrowserEvent::Join(row(2))));
        // The filters ask again; the difficulty goes round.
        for wanted in [Some(0), Some(1), Some(2), None] {
            assert_eq!(click(&mut browser, at(200., 240.)), Some(BrowserEvent::Search));
            assert_eq!(browser.filters.difficulty, wanted);
        }
        assert_eq!(click(&mut browser, at(900., 240.)), Some(BrowserEvent::Search));
        assert!(browser.filters.open && browser.filters.free);
        // The wheel moves the lines, the keys the choice, and both stop at the end.
        frame(&mut browser, &[], at(200., TOP + 20.), [false; 3], -100);
        assert_eq!(browser.first, 60 - ROWS);
        frame(&mut browser, &[TextKey::Up], at(200., 60.), [false; 3], 0);
        assert_eq!((browser.chosen, browser.first), (Some(1), 1));
        assert_eq!(frame(&mut browser, &[TextKey::Char('x'), TextKey::Enter], at(200., 60.), [false; 3], 0), Some(BrowserEvent::Search));
        assert_eq!((browser.text(), browser.server().as_str()), ("x", "games.example"));
        frame(&mut browser, &[TextKey::Down], [-9., -9.], [false; 3], 0);
        // A shorter answer keeps the chosen game, a list without it nothing.
        browser.show(vec![row(2)], String::new());
        assert_eq!(browser.chosen, Some(0));
        browser.show(vec![row(5)], String::new());
        assert_eq!(browser.chosen, None);
        assert_eq!(frame(&mut browser, &[TextKey::Escape], at(0., 0.), [false; 3], 0), Some(BrowserEvent::Close));
    }
}
