//! ESR's ascendancy window: one page per ascendancy, with the button that chooses or gives it up, and the notice
//! of a new tier on the HUD. The rules are `d2_tables::ascendancies`, the server checks them again.

use std::sync::Arc;
use std::time::{Duration, Instant};

use d2_tables::ascendancies::{Ascendancies as Rules, LICH_KING, ONCE_ASCENDED, Own, TIERS};
use d2r_ui::assets::Assets;
use d2r_ui::character_panel::ModButton;
use d2r_ui::draw::Rect;
use d2r_ui::mod_window::{ASCENDANCIES, ModWindow, Shown};
use d2r_ui::ui::Ui;

use super::mod_windows::{Stats, own, string};

/// Where a line of a tier and of the question end, in layout units.
const LINE_WIDTH: f32 = 764.;
const QUESTION_WIDTH: f32 = 660.;
const QUESTION_LINES: usize = 5;
const MESSAGE: &str = "PanelManager:OpenPanel:Ascendancies";
const HUD: &str = "data/global/ui/layouts/hudpanelhd.json";
/// The character's level. A character without one has not arrived yet.
const LEVEL: u16 = 12;
const LATER_TIERS: i32 = (1 << TIERS) - 2;

/// The text without the marks that point at notes, which this window does not have.
fn plain(text: &str) -> String {
    text.lines().map(|line| line.trim_end_matches(['*', ' '])).collect::<Vec<_>>().join("\n")
}

/// A line and the text box of its slot.
type Line = (&'static str, String);

/// The lines of a page over its slots, in the middle of them. Tiers stand apart if there is room.
fn arrange(tiers: Vec<Vec<Line>>, slots: usize) -> Vec<Option<Line>> {
    let apart = tiers.iter().map(Vec::len).sum::<usize>() + tiers.len().saturating_sub(1) <= slots;
    let mut lines = Vec::new();
    for (at, tier) in tiers.into_iter().enumerate() {
        lines.extend((at > 0 && apart).then_some(None));
        lines.extend(tier.into_iter().map(Some));
    }
    let mut out = vec![None; slots.saturating_sub(lines.len()) / 2];
    out.extend(lines);
    out
}

#[derive(Default)]
pub(super) struct Ascendancies {
    rules: Option<Option<Arc<Rules>>>,
    window: Option<Result<ModWindow, String>>,
    notice: Option<Result<ModWindow, String>>,
    open: bool,
    asking: bool,
    page: usize,
    /// The tiers and the orb the character had in the last frame.
    seen: Option<(i32, i32)>,
    notice_until: Option<Instant>,
    rects: [Option<Rect>; 2],
    pub(super) commands: Vec<String>,
}

impl Ascendancies {
    fn rules(&mut self) -> Option<Arc<Rules>> {
        self.rules.get_or_insert_with(|| Rules::read(crate::native_profile::data_profile().settings()).map(Arc::new)).clone()
    }

    fn of(&mut self, stats: &Stats) -> Option<(Arc<Rules>, Own)> {
        let rules = self.rules()?;
        let now = rules.own(&own(stats));
        Some((rules, now))
    }

    pub(super) fn is_open(&self) -> bool {
        self.open
    }

    pub(super) fn close(&mut self) {
        (self.open, self.asking, self.rects[0]) = (false, false, None);
    }

    pub(super) fn reset(&mut self) {
        self.close();
        (self.page, self.seen, self.notice_until, self.rects) = (0, None, None, [None; 2]);
        self.commands.clear();
    }

    pub(super) fn covers(&self) -> impl Iterator<Item = Rect> {
        self.rects.into_iter().flatten()
    }

    pub(super) fn button(&mut self, stats: &Stats) -> ModButton {
        match self.of(stats) {
            Some((_, own)) if own.can_ascend() => ModButton::Plus,
            Some((_, own)) if own.chosen > 0 || own.progress & ONCE_ASCENDED != 0 => ModButton::Minus,
            _ => ModButton::Hidden,
        }
    }

    pub(super) fn open(&mut self, stats: &Stats) {
        let Some((_, own)) = self.of(stats).filter(|(_, own)| own.unlocked()) else { return };
        if let Some(chosen) = usize::try_from(own.chosen - 1).ok() {
            self.page = chosen;
        }
        (self.open, self.asking, self.notice_until) = (true, false, None);
    }

    /// Notice what changed on the character. Whether the window has to open: the orb was just used.
    pub(super) fn follow(&mut self, stats: &Stats) -> bool {
        if !stats.contains_key(&LEVEL) {
            return false;
        }
        let Some((rules, own)) = self.of(stats) else { return false };
        let tiers = own.progress & LATER_TIERS;
        let (old_tiers, old_orb) = self.seen.replace((tiers, own.orb)).unwrap_or((tiers, own.orb));
        if own.chosen > 0 && tiers & !old_tiers != 0 && rules.notice_seconds > 0 && !self.open {
            self.notice_until = Some(Instant::now() + Duration::from_secs(rules.notice_seconds as u64));
        }
        old_orb < 1 && own.can_ascend() && !self.open
    }

    /// The tiers of a page over the slots of its column.
    fn lines(&self, window: &ModWindow, ui: &Ui<'_>, rules: &Rules, own: Own, column: &str) -> Vec<Option<Line>> {
        let one = &rules.all[self.page];
        let header = string(ui.assets, &rules.tier_header);
        let tiers = one.texts.iter().enumerate().map(|(tier, texts)| {
            let on = own.chosen as usize == self.page + 1 && own.progress & (1 << tier) != 0;
            let mut lines = vec![(if on { "HeadOn" } else { "HeadOff" }, plain(&header.replacen("%d", &(tier + 1).to_string(), 1)))];
            for text in texts {
                let (text, reversed) = text.strip_prefix('^').map_or((text.as_str(), false), |text| (text, true));
                let text = plain(&string(ui.assets, text));
                let mut parts: Vec<&str> = text.trim_matches('\n').split('\n').collect();
                if reversed {
                    parts.reverse();
                }
                let kind = if on { "LineOn" } else { "LineOff" };
                for part in parts {
                    lines.extend(window.lines(ui, &format!("{column}/{column}1/{kind}"), part, LINE_WIDTH).into_iter().map(|line| (kind, line)));
                }
            }
            lines
        }).collect();
        arrange(tiers, window.count(column))
    }

    /// What earns the next tier, or the last bonus.
    fn footer(&self, assets: &Assets, rules: &Rules, own: Own) -> Option<String> {
        if own.chosen as usize != self.page + 1 {
            return None;
        }
        let missing = |tier: &usize| own.progress & (1 << tier) == 0;
        let mut next = (0..TIERS).filter(missing).filter_map(|tier| rules.next_tier.get(tier)).filter(|text| !text.is_empty());
        let text = match next.next() {
            Some(text) => text,
            None if (0..TIERS).any(|tier| missing(&tier)) || own.progress & LICH_KING != 0 || rules.lich_king_tip.is_empty() => return None,
            None => &rules.lich_king_tip,
        };
        Some(plain(&string(assets, text).replacen("%d", &own.soulstones.to_string(), 1)))
    }

    pub(super) fn draw(&mut self, ui: &mut Ui<'_>, stats: &Stats) {
        self.draw_notice(ui, stats);
        if !self.open {
            return;
        }
        let window = self.window.get_or_insert_with(|| ModWindow::load(ui.assets, ASCENDANCIES)).clone();
        let (Some((rules, own)), Ok(window)) = (self.of(stats), window) else { return self.close() };
        self.page %= rules.all.len();
        let one = &rules.all[self.page];
        let mine = own.chosen as usize == self.page + 1;
        self.asking &= mine;
        let column = if one.image_right { "L" } else { "R" };
        let lines = self.lines(&window, ui, &rules, own, column);
        let footer = self.footer(ui.assets, &rules, own);
        let question = if self.asking {
            let text = plain(&string(ui.assets, &rules.labels[2]));
            let wrapped: Vec<_> = window.lines(ui, "Confirm/ConfirmLine1", &text, QUESTION_WIDTH).into_iter().map(|line| ("", line)).collect();
            arrange(vec![wrapped], QUESTION_LINES)
        } else {
            Vec::new()
        };
        let state = |path: &str| {
            let name = path.rsplit('/').next().unwrap_or(path);
            let show = |yes: bool| if yes { Shown::AsIs } else { Shown::Hidden };
            let text = |text: Option<&String>| text.map_or(Shown::Hidden, |text| Shown::Text(text.clone()));
            let number = |prefix: &str| name.strip_prefix(prefix).and_then(|n| n.parse::<usize>().ok()).map(|n| n - 1);
            match name {
                "L" | "R" => return show(name == column),
                "Name" => return Shown::Text(plain(&string(ui.assets, &one.title))),
                "Footer" => return text(footer.as_ref()),
                "Action" => return show((own.can_ascend() || mine) && !self.asking),
                "ActionLabel" if (own.can_ascend() || mine) && !self.asking => {
                    return Shown::Text(plain(&string(ui.assets, &rules.labels[usize::from(!own.can_ascend())])));
                }
                "ActionLabel" => return Shown::Hidden,
                "Confirm" => return show(self.asking),
                _ => {}
            }
            if let Some(at) = number("Portrait") {
                return show(at == self.page);
            }
            if let Some(at) = number("ConfirmLine") {
                return text(question.get(at).and_then(Option::as_ref).map(|(_, line)| line));
            }
            if matches!(name, "HeadOn" | "HeadOff" | "LineOn" | "LineOff") {
                let slot = path.split('/').nth(1).and_then(|slot| slot.get(1..)).and_then(|n| n.parse::<usize>().ok());
                let line = slot.and_then(|slot| lines.get(slot - 1)).and_then(Option::as_ref);
                return text(line.filter(|(kind, _)| *kind == name).map(|(_, line)| line));
            }
            Shown::AsIs
        };
        let scale = ui.mode.layout_height() / d2r_ui::ui::LAYOUT_HEIGHT;
        let (pointed, rect) = ui.scaled(scale, |ui| (window.draw(ui, 0., &state), window.bounds(ui)));
        self.rects[0] = Some(rect);
        let mut send = |command: String, sound: &String| {
            self.commands.push(command);
            ui.sounds.extend((!sound.is_empty()).then(|| sound.clone()));
        };
        let pages = rules.all.len();
        match pointed.message.as_deref().and_then(|m| m.strip_prefix(MESSAGE)) {
            Some("Close") => self.close(),
            Some("Previous") => (self.page, self.asking) = ((self.page + pages - 1) % pages, false),
            Some("Next") => (self.page, self.asking) = ((self.page + 1) % pages, false),
            Some("Action") if own.can_ascend() => send(format!("/ascend {}", self.page + 1), &rules.sounds[0]),
            Some("Action") => self.asking = mine,
            Some("Yes") if self.asking => {
                send("/ascend 0".to_owned(), &rules.sounds[1]);
                self.asking = false;
            }
            Some("No") => self.asking = false,
            _ => {}
        }
    }

    fn draw_notice(&mut self, ui: &mut Ui<'_>, stats: &Stats) {
        self.rects[1] = None;
        if self.open || self.notice_until.is_none_or(|until| Instant::now() >= until) {
            return;
        }
        let Ok(notice) = self.notice.get_or_insert_with(|| ModWindow::part(ui.assets, HUD, "AscendancyNotice")).clone() else { return };
        let scale = ui.mode.layout_height() / d2r_ui::ui::LAYOUT_HEIGHT;
        let (pointed, rect) = ui.scaled(scale, |ui| (notice.draw(ui, 0., &|_| Shown::AsIs), notice.bounds(ui)));
        self.rects[1] = Some(rect);
        if pointed.message.is_some() {
            self.open(stats);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_stands_in_the_middle_of_its_column() {
        let tier = |lines: usize| vec![("LineOn", String::new()); lines];
        let shape = |tiers: &[usize], slots| arrange(tiers.iter().map(|&n| tier(n)).collect(), slots).iter().map(|l| if l.is_some() { 'x' } else { '.' }).collect::<String>();
        assert_eq!(shape(&[2, 1], 8), "..xx.x");
        assert_eq!(shape(&[2, 2], 4), "xxxx", "no gap where it does not fit");
        assert_eq!(plain("Fire **\nIce* "), "Fire\nIce");
    }
}
