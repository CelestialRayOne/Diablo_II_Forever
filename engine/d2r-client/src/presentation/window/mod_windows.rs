//! The windows of ESR's plugins, and its specialization window: tabs of perks, learned with points. The rules are `d2_tables::perks`, the server
//! checks them again.

use std::collections::BTreeMap;
use std::sync::Arc;

use d2_tables::perks::Perks;
use d2r_ui::assets::Assets;
use d2r_ui::character_panel::ModButton;
use d2r_ui::draw::Rect;
use d2r_ui::mod_window::{ModWindow, SPECIALIZATIONS, Shown};
use d2r_ui::ui::Ui;

use super::ascendancies::Ascendancies;

/// Units between two lines of a description, and where a line ends.
const LINE: f32 = 42.;
const LINE_WIDTH: f32 = 640.;
const MOST_LINES: usize = 14;
const MESSAGE: &str = "PanelManager:OpenPanel:Specializations";

/// The own stats of the character.
pub(super) type Stats = BTreeMap<u16, u32>;

pub(super) fn own(stats: &Stats) -> impl Fn(u16) -> i32 + '_ {
    |id| stats.get(&id).map_or(0, |&value| value as i32)
}

/// `@d2r:Key` in the settings is a string of the mod.
pub(super) fn string(assets: &Assets, text: &str) -> String {
    text.strip_prefix("@d2r:").map_or_else(|| text.replace("\\n", "\n"), |key| assets.text(&format!("@{key}")))
}

/// `Glow3_2` is ("Glow", 3, 2) and `Tab4` ("Tab", 4, 0), counted from 1.
fn numbered(name: &str) -> Option<(&str, usize, usize)> {
    let at = name.find(|c: char| c.is_ascii_digit())?;
    let (kind, numbers) = name.split_at(at);
    let (first, second) = numbers.split_once('_').unwrap_or((numbers, "0"));
    Some((kind, first.parse().ok()?, second.parse().ok()?))
}

/// The lines of a perk's tooltip.
struct Tip {
    title: String,
    text: Vec<String>,
    hint: Vec<String>,
}

impl Tip {
    /// The line the hint starts on.
    fn hint_line(&self) -> usize {
        self.text.len() + 1
    }

    fn lines(&self) -> usize {
        (self.text.len() + if self.hint.is_empty() { 0 } else { 1 + self.hint.len() }).clamp(1, MOST_LINES)
    }
}

/// The windows of ESR's plugins. One is open at a time.
#[derive(Default)]
pub(super) struct ModWindows {
    specializations: Specializations,
    ascendancies: Ascendancies,
}

impl ModWindows {
    pub(super) fn is_open(&self) -> bool {
        self.specializations.is_open() || self.ascendancies.is_open()
    }

    pub(super) fn close(&mut self) {
        self.specializations.close();
        self.ascendancies.close();
    }

    pub(super) fn reset(&mut self) {
        self.specializations.reset();
        self.ascendancies.reset();
    }

    /// The places the windows had in the last frame.
    pub(super) fn covers(&self) -> impl Iterator<Item = Rect> {
        self.specializations.covers().into_iter().chain(self.ascendancies.covers())
    }

    /// The buttons on the character sheet.
    pub(super) fn buttons(&mut self, stats: &Stats) -> [ModButton; 2] {
        [self.specializations.button(stats), self.ascendancies.button(stats)]
    }

    pub(super) fn alert(&mut self, stats: &Stats, sheet_open: bool) -> bool {
        self.specializations.alert(stats, sheet_open)
    }

    /// `window` counts like [`Self::buttons`].
    pub(super) fn toggle(&mut self, window: usize, stats: &Stats) {
        let was_open = [self.specializations.is_open(), self.ascendancies.is_open()].get(window).copied().unwrap_or(true);
        self.close();
        match window {
            _ if was_open => {}
            0 => self.specializations.toggle(stats),
            _ => self.ascendancies.open(stats),
        }
    }

    pub(super) fn draw(&mut self, ui: &mut Ui<'_>, stats: &Stats, shift: bool) {
        if self.ascendancies.follow(stats) {
            self.toggle(1, stats);
        }
        self.specializations.draw(ui, stats, shift);
        self.ascendancies.draw(ui, stats);
    }

    /// What the clicks ask the server.
    pub(super) fn take_commands(&mut self) -> Vec<String> {
        let mut commands = std::mem::take(&mut self.specializations.commands);
        commands.append(&mut self.ascendancies.commands);
        commands
    }
}

#[derive(Default)]
struct Specializations {
    perks: Option<Option<Arc<Perks>>>,
    window: Option<Result<ModWindow, String>>,
    open: bool,
    page: usize,
    /// The perk under the pointer, as (row, place) from 1.
    hover: Option<(usize, usize)>,
    /// The points the character had when the window was last open.
    seen: i32,
    rect: Option<Rect>,
    commands: Vec<String>,
}

impl Specializations {
    fn perks(&mut self) -> Option<Arc<Perks>> {
        self.perks.get_or_insert_with(|| Perks::read(crate::native_profile::data_profile().settings()).map(Arc::new)).clone()
    }

    pub(super) fn is_open(&self) -> bool {
        self.open
    }

    pub(super) fn close(&mut self) {
        (self.open, self.hover, self.rect) = (false, None, None);
    }

    /// Another character: its points are new.
    pub(super) fn reset(&mut self) {
        self.close();
        (self.seen, self.page) = (0, 0);
        self.commands.clear();
    }

    /// The place the window had in the last frame.
    pub(super) fn covers(&self) -> Option<Rect> {
        self.rect.filter(|_| self.open)
    }

    pub(super) fn button(&mut self, stats: &Stats) -> ModButton {
        let Some(perks) = self.perks() else { return ModButton::Hidden };
        let own = own(stats);
        if own(perks.points) > 0 {
            ModButton::Plus
        } else if perks.chosen(&own) != Ok(None) {
            ModButton::Minus
        } else {
            ModButton::Hidden
        }
    }

    /// The alert on the HUD: points came since the window was last open.
    pub(super) fn alert(&mut self, stats: &Stats, sheet_open: bool) -> bool {
        let Some(perks) = self.perks() else { return false };
        let points = own(stats)(perks.points);
        self.seen = if self.open { points } else { self.seen.min(points) };
        points > self.seen && !self.open && !sheet_open
    }

    pub(super) fn toggle(&mut self, stats: &Stats) {
        if self.open {
            return self.close();
        }
        if self.button(stats) == ModButton::Hidden {
            return;
        }
        if let Some(Ok(Some(chosen))) = self.perks().map(|perks| perks.chosen(&own(stats))) {
            self.page = chosen;
        }
        self.open = true;
    }

    fn tip(&self, window: &ModWindow, ui: &Ui<'_>, perks: &Perks, (row, place): (usize, usize)) -> Option<Tip> {
        let one = &perks.all[self.page];
        let at = (row - 1) * perks.per_row + place - 1;
        let path = format!("Tip{row}_{place}/TipText");
        let lines = |text: &str| window.lines(ui, &path, text, LINE_WIDTH);
        let hint = if perks.respec.is_some() { string(ui.assets, &perks.hint).replace("%d", &perks.cost.to_string()) } else { String::new() };
        let hint = match hint.split_once(". ") {
            _ if hint.is_empty() => Vec::new(),
            Some((first, rest)) if lines(&hint).len() > 1 => vec![format!("{first}."), rest.to_owned()],
            _ => vec![hint],
        };
        Some(Tip { title: string(ui.assets, one.titles.get(at)?), text: lines(&string(ui.assets, one.descriptions.get(at)?)), hint })
    }

    pub(super) fn draw(&mut self, ui: &mut Ui<'_>, stats: &Stats, shift: bool) {
        if !self.open {
            return;
        }
        let window = self.window.get_or_insert_with(|| ModWindow::load(ui.assets, SPECIALIZATIONS)).clone();
        let (Some(perks), Ok(window)) = (self.perks(), window) else { return self.close() };
        let own = own(stats);
        let chosen = perks.chosen(&own);
        self.page = self.page.min(perks.all.len() - 1);
        let page = &perks.all[self.page];
        let stat = |row: usize, place: usize| (place <= perks.per_row).then(|| page.stats.get((row - 1) * perks.per_row + place - 1).copied()).flatten();
        let tip = self.hover.and_then(|at| Some((at, self.tip(&window, ui, &perks, at)?)));
        let points = ui.assets.text("@SpecializationsPointsAvailable").replace("%d", &own(perks.points).to_string());
        let show = |yes: bool| if yes { Shown::AsIs } else { Shown::Hidden };
        let state = |path: &str| {
            let name = path.rsplit('/').next().unwrap_or(path);
            if name == "PointsAvailable" {
                return Shown::Text(points.clone());
            }
            if let (Some((_, tip)), true) = (&tip, path.starts_with("Tip") && path.contains('/')) {
                return match numbered(name) {
                    Some(("TipBack", lines, _)) => show(lines == tip.lines()),
                    Some(("TipHint", line, _)) if line == tip.hint_line() && !tip.hint.is_empty() => Shown::Text(tip.hint.join("\n")),
                    Some(("TipHint", ..)) => Shown::Hidden,
                    _ if name == "TipTitle" => Shown::Text(tip.title.clone()),
                    _ => Shown::Text(tip.text.join("\n")),
                };
            }
            match numbered(name) {
                Some(("Tab" | "TabLabel", tab, _)) => show(tab <= perks.all.len()),
                Some(("Page" | "TabActive", tab, _)) => show(tab == self.page + 1),
                Some(("TabChosen", tab, _)) => show(perks.all.get(tab - 1).is_some_and(|one| one.stats.iter().any(|&id| own(id) > 0))),
                Some(("TabLocked", tab, _)) => show(tab <= perks.all.len() && chosen != Ok(None) && chosen != Ok(Some(tab - 1))),
                Some(("Glow", row, place)) => show(stat(row, place).is_some_and(|id| perks.can_learn(id, &own))),
                Some(("Learned", row, place)) => show(stat(row, place).is_some_and(|id| own(id) > 0)),
                Some(("Locked", row, place)) => show(stat(row, place).is_some_and(|id| own(id) <= 0 && !perks.can_learn(id, &own))),
                Some(("Hover" | "Icon" | "Socket", row, place)) => show(stat(row, place).is_some()),
                Some(("Tip", row, place)) => show(tip.as_ref().is_some_and(|(at, _)| *at == (row, place))),
                _ => Shown::AsIs,
            }
        };
        // The game's layouts are 2160 units high, the old look's 600.
        let scale = ui.mode.layout_height() / d2r_ui::ui::LAYOUT_HEIGHT;
        let (pointed, rect) = ui.scaled(scale, |ui| (window.draw(ui, LINE, &state), window.bounds(ui)));
        self.rect = Some(rect);
        let place = |path: &str| numbered(path).map(|(_, row, place)| (row, place));
        self.hover = pointed.over.as_deref().and_then(place);
        if let Some(id) = pointed.clicked.as_deref().and_then(place).and_then(|(row, place)| stat(row, place)) {
            let command = if shift { perks.can_unlearn(id, &own).then(|| format!("/perk -{id}")) } else { perks.can_learn(id, &own).then(|| format!("/perk {id}")) };
            if let Some(command) = command {
                self.commands.push(command);
                let sound = &perks.sounds[usize::from(shift)];
                ui.sounds.extend((!sound.is_empty()).then(|| sound.clone()));
            }
        }
        match pointed.message.as_deref().and_then(|m| m.strip_prefix(MESSAGE)) {
            Some("Close") => self.close(),
            Some(tab) => {
                if let Some(tab) = tab.strip_prefix("Tab").and_then(|n| n.parse::<usize>().ok()).filter(|&n| n > 0 && n <= perks.all.len()) {
                    self.page = tab - 1;
                }
            }
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn widget_names_carry_their_place() {
        assert_eq!([numbered("Glow3_2"), numbered("TabActive4"), numbered("Title")], [Some(("Glow", 3, 2)), Some(("TabActive", 4, 0)), None]);
        let tip = |text: usize, hint: usize| Tip { title: String::new(), text: vec![String::new(); text], hint: vec![String::new(); hint] };
        assert_eq!((tip(2, 1).lines(), tip(2, 1).hint_line(), tip(3, 0).lines(), tip(20, 2).lines()), (4, 3, 3, 14));
    }
}
