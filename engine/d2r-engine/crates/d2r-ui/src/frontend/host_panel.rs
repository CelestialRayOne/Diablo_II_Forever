//! Asks what a public game tells its guests: a description and a password, and whether strangers may find it in a
//! public list. It opens when the game is made public.

use super::text_input::{TextEvent, TextInput, TextKey};
use crate::assets::Face;
use crate::draw::Rect;
use crate::text::{HAlign, Style, VAlign};
use crate::ui::{Ui, id};

pub const DESCRIPTION_MAX: usize = 60;
/// The address entry of the guest holds the address and the password.
pub const PASSWORD_MAX: usize = 32;
pub const LIST_MAX: usize = 80;

const SIZE: [f32; 2] = [1240., 840.];
/// The fields from top to bottom.
const FIELDS: [(&str, f32); 3] = [("Description (optional)", 110.), ("Password (optional)", 250.), ("Address of a game list (optional)", 430.)];
const BACK: [f32; 4] = [0.05, 0.07, 0.09, 0.96];
const EDGE: [f32; 4] = [0.36, 0.46, 0.50, 1.];
const FIELD: [f32; 4] = [0.02, 0.03, 0.04, 1.];
const LIT: [f32; 4] = [0.14, 0.20, 0.23, 1.];
const TEXT: [f32; 4] = [0.86, 0.90, 0.91, 1.];
const QUIET: [f32; 4] = [0.60, 0.68, 0.71, 1.];
const WARN: [f32; 4] = [0.90, 0.68, 0.24, 1.];

#[derive(Clone, Debug)]
pub struct HostPanel {
    /// In the order of [`FIELDS`].
    inputs: [TextInput; 3],
    /// The field that has the keys.
    at: usize,
    listed: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostEvent {
    Save { description: String, password: String, list: String, listed: bool },
    Cancel,
}

impl HostPanel {
    pub fn new(description: &str, password: &str, list: &str, listed: bool) -> Self {
        let filled = |max, text: &str| {
            let mut input = TextInput::new(max, false);
            input.set_text(text);
            input
        };
        let inputs = [filled(DESCRIPTION_MAX, description), filled(PASSWORD_MAX, password), filled(LIST_MAX, list)];
        Self { inputs, at: 0, listed }
    }

    fn save(&self) -> HostEvent {
        // The guest types the password after the address and a space.
        let whole = |at: usize| self.inputs[at].text().split_whitespace().collect::<String>();
        let list = whole(2);
        HostEvent::Save { description: self.inputs[0].text().trim().to_owned(), password: whole(1), listed: self.listed && !list.is_empty(), list }
    }

    pub fn draw(&mut self, ui: &mut Ui<'_>, keys: &[TextKey]) -> Option<HostEvent> {
        let mut out = None;
        for &key in keys {
            match self.inputs[self.at].apply(key, &[]) {
                Some(TextEvent::Submit) => out = Some(self.save()),
                Some(TextEvent::Escape) => out = Some(HostEvent::Cancel),
                Some(TextEvent::Next) => self.at = (self.at + 1) % FIELDS.len(),
                Some(TextEvent::Previous) => self.at = (self.at + FIELDS.len() - 1) % FIELDS.len(),
                _ => {}
            }
        }
        let corner = ui.anchored([0.5, 0.5], [-SIZE[0] / 2., -SIZE[1] / 2.]);
        let part = |ui: &Ui<'_>, x: f32, y: f32, w: f32, h: f32| Rect::new(corner[0] + ui.px(x), corner[1] + ui.px(y), ui.px(w), ui.px(h));
        let window = part(ui, 0., 0., SIZE[0], SIZE[1]);
        ui.fill(window, EDGE);
        ui.fill(part(ui, 3., 3., SIZE[0] - 6., SIZE[1] - 6.), BACK);
        let style = |size, color, h| Style::new(Face::Formal, size, color).align(h, VAlign::Center);
        ui.text("Your public game", &style(40., TEXT, HAlign::Center), part(ui, 40., 26., 1160., 60.));
        for (at, (label, y)) in FIELDS.into_iter().enumerate() {
            ui.text(label, &style(28., QUIET, HAlign::Left), part(ui, 60., y, 1120., 40.));
            let field = part(ui, 60., y + 46., 1120., 62.);
            let resp = ui.interact(id(&["frontend/host_panel/field", label]), field, true);
            if resp.clicked {
                self.at = at;
            }
            let focused = self.at == at;
            ui.fill(field, if focused { TEXT } else { EDGE });
            ui.fill(part(ui, 62., y + 48., 1116., 58.), FIELD);
            self.inputs[at].draw(ui, part(ui, 78., y + 48., 1084., 58.), &style(30., TEXT, HAlign::Left), focused, QUIET, &[]);
        }
        let hint = "Guests type: address, space, password.";
        ui.text(hint, &style(24., QUIET, HAlign::Left), part(ui, 60., 372., 1120., 40.));
        let about = "The list tells you whether players can reach your game from outside.";
        ui.text(about, &style(24., QUIET, HAlign::Left), part(ui, 60., 544., 1120., 40.));
        let row = part(ui, 60., 596., 1120., 50.);
        if ui.interact(id(&["frontend/host_panel/listed"]), row, true).clicked {
            self.listed = !self.listed;
        }
        ui.fill(part(ui, 60., 602., 38., 38.), EDGE);
        ui.fill(part(ui, 62., 604., 34., 34.), FIELD);
        if self.listed {
            ui.fill(part(ui, 69., 611., 20., 20.), TEXT);
        }
        ui.text("Show my game in this list", &style(28., TEXT, HAlign::Left), part(ui, 118., 596., 1060., 50.));
        let warning = "Everyone who reads the list then sees your internet address.";
        ui.text(warning, &style(24., if self.listed { WARN } else { QUIET }, HAlign::Left), part(ui, 118., 640., 1060., 40.));
        for (label, x) in [("Save", 280.), ("Cancel", 660.)] {
            let button = part(ui, x, 730., 300., 70.);
            let resp = ui.interact(id(&["frontend/host_panel/button", label]), button, true);
            ui.fill(button, EDGE);
            ui.fill(part(ui, x + 2., 732., 296., 66.), if resp.hovered { LIT } else { BACK });
            ui.text(label, &style(30., TEXT, HAlign::Center), button);
            if resp.clicked {
                out = Some(if x < 600. { self.save() } else { HostEvent::Cancel });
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
        let mut panel = HostPanel::new("Old", "", "", true);
        let mut st = UiState::default();
        let mut frame = |panel: &mut HostPanel, keys: &[TextKey], cursor: [f32; 2], down: bool, pressed: bool, released: bool| {
            let input = Input { cursor, down, pressed, released, ..Default::default() };
            let mut ui = Ui::new(&assets, &mut fonts, &input, &mut st, 1920, 1080);
            let event = panel.draw(&mut ui, keys);
            (event, ui.finish().0)
        };
        let far = [-9., -9.];
        let save = |description: &str, list: &str, listed| HostEvent::Save { description: description.into(), password: "ab".into(), list: list.into(), listed };
        assert_eq!(frame(&mut panel, &[TextKey::Backspace, TextKey::Char('x'), TextKey::Tab, TextKey::Char('a'), TextKey::Char(' '), TextKey::Char('b')], far, false, false, false).0, None);
        let (event, _) = frame(&mut panel, &[TextKey::Enter], far, false, false, false);
        assert_eq!(event, Some(save("Olx", "", false)), "a password has no spaces, and without an address nothing is listed");
        assert_eq!(frame(&mut panel, &[TextKey::Escape], far, false, false, false).0, Some(HostEvent::Cancel));
        // The first field again, by a click, then the left button.
        let at = |x: f32, y: f32| [960. + (x - SIZE[0] / 2.) * 0.5, 540. + (y - SIZE[1] / 2.) * 0.5];
        for (point, typed) in [(at(300., 180.), Some(TextKey::Char('y'))), (at(300., 760.), None)] {
            frame(&mut panel, &[], point, true, true, false);
            let (event, _) = frame(&mut panel, &[], point, false, false, true);
            match typed {
                Some(key) => assert_eq!(frame(&mut panel, &[key], far, false, false, false).0, None),
                None => assert_eq!(event, Some(save("Olxy", "", false))),
            }
        }
        // Two fields on, the address of the list; a click takes the game off it.
        let typed: Vec<_> = [TextKey::Tab, TextKey::Tab].into_iter().chain("a.b:1".chars().map(TextKey::Char)).chain([TextKey::Enter]).collect();
        assert_eq!(frame(&mut panel, &typed, far, false, false, false).0, Some(save("Olxy", "a.b:1", true)));
        let (_, list) = frame(&mut panel, &[], far, false, false, false);
        frame(&mut panel, &[], at(80., 620.), true, true, false);
        frame(&mut panel, &[], at(80., 620.), false, false, true);
        assert_eq!(frame(&mut panel, &[TextKey::Enter], far, false, false, false).0, Some(save("Olxy", "a.b:1", false)));
        dump("host-panel.png", &list, &fonts, 1920, 1080);
    }
}
