//! Asks what a public game tells its guests: a description and a password. It opens when the game is made public.

use super::text_input::{TextEvent, TextInput, TextKey};
use crate::assets::Face;
use crate::draw::Rect;
use crate::text::{HAlign, Style, VAlign};
use crate::ui::{Ui, id};

pub const DESCRIPTION_MAX: usize = 60;
/// The address entry of the guest holds the address and the password.
pub const PASSWORD_MAX: usize = 32;

const SIZE: [f32; 2] = [1040., 560.];
const BACK: [f32; 4] = [0.05, 0.07, 0.09, 0.96];
const EDGE: [f32; 4] = [0.36, 0.46, 0.50, 1.];
const FIELD: [f32; 4] = [0.02, 0.03, 0.04, 1.];
const LIT: [f32; 4] = [0.14, 0.20, 0.23, 1.];
const TEXT: [f32; 4] = [0.86, 0.90, 0.91, 1.];
const QUIET: [f32; 4] = [0.60, 0.68, 0.71, 1.];

#[derive(Clone, Debug)]
pub struct HostPanel {
    description: TextInput,
    password: TextInput,
    /// The password field has the keys.
    second: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostEvent {
    Save { description: String, password: String },
    Cancel,
}

impl HostPanel {
    pub fn new(description: &str, password: &str) -> Self {
        let filled = |max, text: &str| {
            let mut input = TextInput::new(max, false);
            input.set_text(text);
            input
        };
        Self { description: filled(DESCRIPTION_MAX, description), password: filled(PASSWORD_MAX, password), second: false }
    }

    fn save(&self) -> HostEvent {
        // The guest types the password after the address and a space.
        let password = self.password.text().split_whitespace().collect();
        HostEvent::Save { description: self.description.text().trim().to_owned(), password }
    }

    pub fn draw(&mut self, ui: &mut Ui<'_>, keys: &[TextKey]) -> Option<HostEvent> {
        let mut out = None;
        for &key in keys {
            let input = if self.second { &mut self.password } else { &mut self.description };
            match input.apply(key, &[]) {
                Some(TextEvent::Submit) => out = Some(self.save()),
                Some(TextEvent::Escape) => out = Some(HostEvent::Cancel),
                Some(TextEvent::Next | TextEvent::Previous) => self.second = !self.second,
                _ => {}
            }
        }
        let corner = ui.anchored([0.5, 0.5], [-SIZE[0] / 2., -SIZE[1] / 2.]);
        let part = |ui: &Ui<'_>, x: f32, y: f32, w: f32, h: f32| Rect::new(corner[0] + ui.px(x), corner[1] + ui.px(y), ui.px(w), ui.px(h));
        let window = part(ui, 0., 0., SIZE[0], SIZE[1]);
        ui.fill(window, EDGE);
        ui.fill(part(ui, 3., 3., SIZE[0] - 6., SIZE[1] - 6.), BACK);
        let style = |size, color, h| Style::new(Face::Formal, size, color).align(h, VAlign::Center);
        ui.text("Your public game", &style(40., TEXT, HAlign::Center), part(ui, 40., 26., 960., 60.));
        for (second, label, y) in [(false, "Description (optional)", 110.), (true, "Password (optional)", 250.)] {
            ui.text(label, &style(28., QUIET, HAlign::Left), part(ui, 60., y, 920., 40.));
            let field = part(ui, 60., y + 46., 920., 62.);
            let resp = ui.interact(id(&["frontend/host_panel/field", label]), field, true);
            if resp.clicked {
                self.second = second;
            }
            let focused = self.second == second;
            ui.fill(field, if focused { TEXT } else { EDGE });
            ui.fill(part(ui, 62., y + 48., 916., 58.), FIELD);
            let input = if second { &mut self.password } else { &mut self.description };
            input.draw(ui, part(ui, 78., y + 48., 884., 58.), &style(30., TEXT, HAlign::Left), focused, QUIET, &[]);
        }
        let hint = "Guests type: address, space, password.";
        ui.text(hint, &style(24., QUIET, HAlign::Left), part(ui, 60., 372., 920., 40.));
        for (label, x) in [("Save", 180.), ("Cancel", 560.)] {
            let button = part(ui, x, 450., 300., 70.);
            let resp = ui.interact(id(&["frontend/host_panel/button", label]), button, true);
            ui.fill(button, EDGE);
            ui.fill(part(ui, x + 2., 452., 296., 66.), if resp.hovered { LIT } else { BACK });
            ui.text(label, &style(30., TEXT, HAlign::Center), button);
            if resp.clicked {
                out = Some(if x < 500. { self.save() } else { HostEvent::Cancel });
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::{dump, installed};
    use super::*;
    use crate::ui::{Input, UiState};

    #[test]
    fn typing_tab_and_enter_fill_both_fields() {
        let (assets, mut fonts) = installed();
        let mut panel = HostPanel::new("Old", "");
        let mut st = UiState::default();
        let mut frame = |panel: &mut HostPanel, keys: &[TextKey], cursor: [f32; 2], down: bool, pressed: bool, released: bool| {
            let input = Input { cursor, down, pressed, released, ..Default::default() };
            let mut ui = Ui::new(&assets, &mut fonts, &input, &mut st, 1920, 1080);
            let event = panel.draw(&mut ui, keys);
            (event, ui.finish().0)
        };
        let far = [-9., -9.];
        assert_eq!(frame(&mut panel, &[TextKey::Backspace, TextKey::Char('x'), TextKey::Tab, TextKey::Char('a'), TextKey::Char(' '), TextKey::Char('b')], far, false, false, false).0, None);
        let (event, _) = frame(&mut panel, &[TextKey::Enter], far, false, false, false);
        assert_eq!(event, Some(HostEvent::Save { description: "Olx".into(), password: "ab".into() }), "a password has no spaces");
        assert_eq!(frame(&mut panel, &[TextKey::Escape], far, false, false, false).0, Some(HostEvent::Cancel));
        // The first field again, by a click, then the left button.
        let at = |x: f32, y: f32| [960. + (x - SIZE[0] / 2.) * 0.5, 540. + (y - SIZE[1] / 2.) * 0.5];
        for (point, typed) in [(at(300., 180.), Some(TextKey::Char('y'))), (at(300., 480.), None)] {
            frame(&mut panel, &[], point, true, true, false);
            let (event, _) = frame(&mut panel, &[], point, false, false, true);
            match typed {
                Some(key) => assert_eq!(frame(&mut panel, &[key], far, false, false, false).0, None),
                None => assert_eq!(event, Some(HostEvent::Save { description: "Olxy".into(), password: "ab".into() })),
            }
        }
        let (_, list) = frame(&mut panel, &[], far, false, false, false);
        dump("host-panel.png", &list, &fonts, 1920, 1080);
    }
}
