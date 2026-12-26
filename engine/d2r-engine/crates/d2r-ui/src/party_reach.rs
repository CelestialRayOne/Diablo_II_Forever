//! Beside the party screen: how others reach the open game. Every line stays hidden until the player asks for it,
//! so an address is never seen by accident on a stream or a screenshot.

use crate::assets::Face;
use crate::draw::Rect;
use crate::text::{HAlign, Style, VAlign};
use crate::ui::{Ui, id};

const WIDTH: f32 = 640.;
const HEAD: f32 = 70.;
const ROW: f32 = 84.;
const BACK: [f32; 4] = [0.05, 0.07, 0.09, 0.94];
const EDGE: [f32; 4] = [0.36, 0.46, 0.50, 1.];
const LIT: [f32; 4] = [0.14, 0.20, 0.23, 1.];
const TEXT: [f32; 4] = [0.86, 0.90, 0.91, 1.];
const QUIET: [f32; 4] = [0.60, 0.68, 0.71, 1.];

const LIGHT: f32 = 156.;

/// The state of the way into the game.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Colour {
    Green,
    /// Still being looked at.
    Amber,
    Red,
    /// Not known.
    Grey,
}

/// Whether others can reach the game: a colour, and what it means.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Light {
    pub colour: Colour,
    pub text: String,
}

impl Light {
    fn shine(&self) -> [f32; 4] {
        match self.colour {
            Colour::Green => [0.32, 0.80, 0.42, 1.],
            Colour::Amber => [0.90, 0.68, 0.24, 1.],
            Colour::Red => [0.88, 0.30, 0.26, 1.],
            Colour::Grey => [0.55, 0.60, 0.62, 1.],
        }
    }
}

/// One line: what it is, and its text.
pub type Line = (&'static str, String);

#[derive(Default)]
pub struct Reach {
    /// The labels of the lines shown in clear.
    shown: Vec<&'static str>,
}

impl Reach {
    /// Draw the plate to the right of `panel`. A line opens with its first click and is copied with the next ones.
    /// Returns the plate and the text to copy.
    pub fn draw(&mut self, ui: &mut Ui<'_>, panel: Rect, lines: &[Line], light: Option<&Light>) -> (Rect, Option<String>) {
        let at = [panel.x + panel.w + ui.px(12.), panel.y + ui.px(140.)];
        let part = |ui: &Ui<'_>, x: f32, y: f32, w: f32, h: f32| Rect::new(at[0] + ui.px(x), at[1] + ui.px(y), ui.px(w), ui.px(h));
        let head = HEAD + if light.is_some() { LIGHT } else { 0. };
        let height = head + ROW * lines.len() as f32 + 16.;
        let plate = part(ui, 0., 0., WIDTH, height);
        ui.fill(plate, EDGE);
        ui.fill(part(ui, 2., 2., WIDTH - 4., height - 4.), BACK);
        let style = |size, color, h| Style::new(Face::Formal, size, color).align(h, VAlign::Center);
        ui.text("Invite others", &style(30., TEXT, HAlign::Center), part(ui, 0., 8., WIDTH, 50.));
        if let Some(light) = light {
            // A square that differs in place and text too, not in colour alone.
            ui.fill(part(ui, 28., HEAD + 10., 26., 26.), EDGE);
            ui.fill(part(ui, 30., HEAD + 12., 22., 22.), light.shine());
            let text = Style::new(Face::Formal, 20., TEXT).align(HAlign::Left, VAlign::Top);
            crate::frontend::wrapped_text(ui, &light.text, &text, part(ui, 68., HEAD + 8., WIDTH - 96., LIGHT - 12.));
        }
        let mut copy = None;
        for (i, (label, value)) in lines.iter().enumerate() {
            let y = head + ROW * i as f32;
            let row = part(ui, 14., y, WIDTH - 28., ROW - 6.);
            let resp = ui.interact(id(&["party_reach", label]), row, true);
            if resp.hovered {
                ui.fill(row, LIT);
            }
            let open = self.shown.contains(label);
            if resp.clicked {
                if open { copy = Some(value.clone()) } else { self.shown.push(label) }
            }
            ui.text(label, &style(22., QUIET, HAlign::Left), part(ui, 28., y + 4., 370., 30.));
            let hint = if open { "click to copy" } else { "click to show" };
            ui.text(hint, &style(20., QUIET, HAlign::Right), part(ui, 400., y + 4., WIDTH - 428., 30.));
            let text = if open { value.as_str() } else { "- - - - - -" };
            ui.text(text, &style(28., TEXT, HAlign::Left), part(ui, 28., y + 34., WIDTH - 56., 40.));
        }
        (plate, copy)
    }

    /// Hide every line again.
    pub fn hide(&mut self) {
        self.shown.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frontend::testing::{dump, installed};
    use crate::ui::{Input, UiState};

    #[test]
    fn a_line_is_hidden_until_it_is_clicked_and_copied_after_that() {
        let (assets, mut fonts) = installed();
        let lines = [("Join code", "ABCD-EFGH".to_owned()), ("Address on the internet", "203.0.113.9:4000".to_owned()), ("Address in your network", "192.168.1.20:4000".to_owned())];
        let light = Light { colour: Colour::Red, text: "Router: it does not pass port 4000 on. Forward TCP port 4000 to this computer in its settings. (PCP: no answer; UPnP: no router answered)".into() };
        let (mut reach, mut st) = (Reach::default(), UiState::default());
        let panel = Rect::new(0., 0., 581., 800.);
        let mut frame = |reach: &mut Reach, cursor: [f32; 2], down: bool, pressed: bool, released: bool| {
            let input = Input { cursor, down, pressed, released, ..Default::default() };
            let mut ui = Ui::new(&assets, &mut fonts, &input, &mut st, 1920, 1080);
            let (_, copy) = reach.draw(&mut ui, panel, &lines, Some(&light));
            let list = ui.finish().0;
            if cursor[0] < 0. {
                dump("party-reach.png", &list, &fonts, 1920, 1080);
            }
            copy
        };
        let second = [700., 70. + (HEAD + LIGHT + ROW * 1.5) * 0.5];
        for copied in [None, Some("203.0.113.9:4000".to_owned())] {
            frame(&mut reach, second, true, true, false);
            assert_eq!(frame(&mut reach, second, false, false, true), copied);
            assert_eq!(reach.shown, ["Address on the internet"], "the other lines stay hidden");
        }
        frame(&mut reach, [-9., -9.], false, false, false);
        reach.hide();
        assert!(reach.shown.is_empty());
    }
}
