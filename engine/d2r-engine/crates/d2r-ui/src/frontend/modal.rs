//! The realm screens' confirmation modal: `confirmationmodalhd.json` (Frame `Panel\Modals\Modal_No_Title_BG`, Prompt,
//! Confirm and Dismiss `Panel\Modals\ModalButton`) and `deletecharactermodalhd.json` based on it.
//!
//! SOURCE: `strdeletecharmessage` reads "Press and hold to permanently delete all versions of this character.", so
//! the delete modal's Confirm is a press-and-hold button.
//! SOURCE (retail D2R capture): idle buttons read YES (`@strdeletecharok`) / NO (`@strdeletecharnot`); holding YES
//! counts down 5 -> 4 -> 3 -> 2 -> 1 in place of the YES label over 5.0 seconds, resets to YES if released early,
//! and deletes only after the full 5.0 seconds.
//! HYPOTHESIS: messages (realm errors) and the Convert to Expansion question use the same modal; the original's
//! convert modal layout was not read. With one button, Dismiss is hidden.

use super::tree::{self, Tree};
use crate::draw::Rect;
use crate::ui::Ui;

pub const CONFIRM_FILE: &str = "confirmationmodalhd.json";
pub const DELETE_FILE: &str = "deletecharactermodalhd.json";
pub const HOLD_S: f32 = 5.0;

#[derive(Clone, Debug, PartialEq)]
pub struct Modal {
    pub prompt: String,
    /// label keys or text (`@` keys resolve)
    pub confirm: String,
    pub dismiss: Option<String>,
    /// seconds Confirm must be held; None: a click
    pub hold_s: Option<f32>,
    held: f32,
}

impl Modal {
    pub fn new(prompt: impl Into<String>, confirm: &str, dismiss: Option<&str>) -> Self {
        Self { prompt: prompt.into(), confirm: confirm.into(), dismiss: dismiss.map(str::to_string), hold_s: None, held: 0. }
    }

    /// The delete modal with its installed labels.
    pub fn delete(tree: &Tree) -> Self {
        let text = |name: &str, key: &str, d: &str| tree.get(name).and_then(|n| n.str(key)).unwrap_or(d).to_string();
        Self {
            prompt: text("Prompt", "text", "@strdeletecharmessage"),
            confirm: text("Confirm", "textString", "@strdeletecharok"),
            dismiss: Some(text("Dismiss", "textString", "@strdeletecharnot")),
            hold_s: Some(HOLD_S),
            held: 0.,
        }
    }

    /// A message with one OK button.
    pub fn message(text: impl Into<String>) -> Self {
        Self::new(text, "@strOk", None)
    }

    /// Draws the modal; Some(true) on Confirm (or Enter), Some(false) on Dismiss (or Escape).
    pub fn draw(&mut self, ui: &mut Ui<'_>, tree: &Tree, enter: bool, escape: bool) -> Option<bool> {
        // the modal takes the whole screen's clicks (HYPOTHESIS: the original dims nothing; ClickCatcher covers the
        // frame only, the panels below are blocked by the host while the modal is open)
        let mut out = None;
        let more = self.more_height(ui, tree);
        // the buttons keep their distance to the lower edge
        let (up, down) = ([0., -more / 2.], [0., more / 2.]);
        for n in &tree.nodes {
            match n.name.as_str() {
                "Frame" if more > 0. => draw_higher(ui, n, up, more),
                "Prompt" => {
                    let text = ui.assets.text(&self.prompt);
                    let mut r = tree::rect(ui, n, up);
                    r.h += ui.px(more);
                    draw_wrapped_prompt(ui, &text, &prompt_style(n), r);
                }
                "Confirm" => {
                    let sheet = n.str("filename").unwrap_or("");
                    let at = tree::origin(ui, n, down);
                    let style = crate::style::button_text(&n.fields).align(crate::text::HAlign::Center, crate::text::VAlign::Center);
                    match self.hold_s {
                        Some(need) => {
                            let resp = ui.button("frontend/modal/confirm", sheet, n.frames(), at, "", &style, true, false, None);
                            let mut shown = ui.assets.text(&self.confirm);
                            if resp.held {
                                let dt = if ui.input.dt.is_finite() && ui.input.dt > 0. { ui.input.dt } else { 0. };
                                self.held += dt;
                                if self.held >= need {
                                    self.held = 0.;
                                    out = Some(true);
                                } else {
                                    shown = format!("{}", hold_countdown_seconds(need, self.held));
                                }
                            } else {
                                self.held = 0.;
                            }
                            if let Some(s) = ui.sheet(sheet) {
                                let r = Rect::new(at[0], at[1], ui.px(s.frame_w as f32), ui.px(s.h as f32));
                                ui.text(&shown, &style, r);
                            }
                        }
                        None => {
                            let label = ui.assets.text(&self.confirm);
                            if ui.button("frontend/modal/confirm", sheet, n.frames(), at, &label, &style, true, false, None).clicked {
                                out = Some(true);
                            }
                        }
                    }
                }
                "Dismiss" => {
                    let Some(key) = &self.dismiss else { continue };
                    let label = ui.assets.text(key);
                    let at = tree::origin(ui, n, down);
                    let style = crate::style::button_text(&n.fields).align(crate::text::HAlign::Center, crate::text::VAlign::Center);
                    if ui.button("frontend/modal/dismiss", n.str("filename").unwrap_or(""), n.frames(), at, &label, &style, true, false, None).clicked {
                        out = Some(false);
                    }
                }
                _ => tree::draw_static(ui, n, [0., 0.]),
            }
        }
        if enter && self.hold_s.is_none() {
            out = Some(true);
        }
        if escape {
            out = Some(false);
        }
        // the frame and everything outside it swallow the click
        if ui.input.pressed {
            ui.consumed = true;
        }
        out
    }

    /// What the prompt needs beyond its place, in layout units.
    fn more_height(&self, ui: &Ui<'_>, tree: &Tree) -> f32 {
        let Some(n) = tree.get("Prompt") else { return 0. };
        let (style, r) = (prompt_style(n), tree::rect(ui, n, [0., 0.]));
        let lines = wrapped(ui, &ui.assets.text(&self.prompt), &style, r.w);
        ((line_height(ui, &style) * lines.len() as f32 - r.h) / ui.px(1.)).clamp(0., MORE_MAX)
    }

    /// The frame rect (for tests and click routing).
    pub fn frame_rect(ui: &Ui<'_>, tree: &Tree) -> Option<Rect> {
        tree.get("Frame").map(|n| tree::rect(ui, n, [0., 0.]))
    }
}

/// Displayed integer countdown seconds while holding a hold-to-confirm button (e.g. 5 -> 4 -> 3 -> 2 -> 1).
pub fn hold_countdown_seconds(need: f32, held: f32) -> u32 {
    let max_sec = (need.ceil() as u32).max(1);
    ((need - held).ceil() as u32).clamp(1, max_sec)
}

/// The window stays on the screen.
const MORE_MAX: f32 = 1400.;

fn prompt_style(n: &tree::Node) -> crate::text::Style {
    let style = n.style("style");
    let v = style.v;
    style.align(crate::text::HAlign::Center, v)
}

fn line_height(ui: &Ui<'_>, style: &crate::text::Style) -> f32 {
    ui.px(style.size * crate::text::PX_PER_POINT * 1.2)
}

/// The frame's picture with `more` layout units put into its middle, repeated from the part between its corners.
fn draw_higher(ui: &mut Ui<'_>, n: &tree::Node, off: [f32; 2], more: f32) {
    let Some(s) = n.str("filename").and_then(|f| ui.sheet(f)) else { return };
    let (w, h) = s.frame_size(0);
    let (w, half) = (w as f32, (h / 2) as f32);
    let [x, y] = tree::origin(ui, n, off);
    let (wide, middle, high) = (ui.px(w), ui.px(half), ui.px(more));
    ui.image_part(&s, 0, [0., 0., w, half], Rect::new(x, y, wide, middle), [1.; 4]);
    ui.image_tiled(&s, 0, [0., half - h as f32 / 6., w, h as f32 / 6.], Rect::new(x, y + middle, wide, high), false);
    ui.image_part(&s, 0, [0., half, w, h as f32 - half], Rect::new(x, y + middle + high, wide, ui.px(h as f32 - half)), [1.; 4]);
}

/// Also breaks words wider than the line: file paths, and languages without spaces.
fn wrapped(ui: &Ui<'_>, text: &str, style: &crate::text::Style, width: f32) -> Vec<String> {
    crate::mods_panel::wrap_text_with_measure(text, width, |t| ui.text_width(t, style))
}

/// Draws the prompt and clips it to `r`.
fn draw_wrapped_prompt(ui: &mut Ui<'_>, text: &str, style: &crate::text::Style, r: Rect) {
    if r.w <= 0. || (!text.contains('\n') && ui.text_width(text, style) <= r.w) {
        ui.push_clip(r);
        ui.text(text, style, r);
        ui.pop_clip();
        return;
    }
    let lines = wrapped(ui, text, style, r.w);
    let line_h = line_height(ui, style);
    let total_h = line_h * lines.len() as f32;
    let top = match style.v {
        crate::text::VAlign::Center if total_h <= r.h => r.y + (r.h - total_h) * 0.5,
        _ => r.y,
    };
    let one = style.clone().align(style.h, crate::text::VAlign::Center);
    ui.push_clip(r);
    for (k, line) in lines.iter().enumerate() {
        if !line.is_empty() {
            ui.text(line, &one, Rect::new(r.x, top + line_h * k as f32, r.w, line_h));
        }
    }
    ui.pop_clip();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delete_hold_countdown_runs_five_to_one() {
        assert_eq!(HOLD_S, 5.0);
        assert_eq!(hold_countdown_seconds(HOLD_S, 0.01), 5);
        assert_eq!(hold_countdown_seconds(HOLD_S, 0.99), 5);
        assert_eq!(hold_countdown_seconds(HOLD_S, 1.01), 4);
        assert_eq!(hold_countdown_seconds(HOLD_S, 2.01), 3);
        assert_eq!(hold_countdown_seconds(HOLD_S, 3.01), 2);
        assert_eq!(hold_countdown_seconds(HOLD_S, 4.01), 1);
        assert_eq!(hold_countdown_seconds(HOLD_S, 4.99), 1);
    }

    #[test]
    fn installed_modal_enter_escape_and_hold_safety() {
        use crate::frontend::testing::{frames, idle, installed};
        use crate::ui::UiState;

        let (assets, mut fonts) = installed();
        let confirm_tree = Tree::load(&assets, CONFIRM_FILE).expect("confirm modal layout");
        let delete_tree = Tree::load(&assets, DELETE_FILE).expect("delete modal layout");
        let mut st = UiState::default();

        // Single-button error modal dismisses on both Enter (true) and Escape (false), preserving newlines.
        let mut err_modal = Modal::message("Failed to join game.\nThe game name was not found.");
        let mut res = None;
        frames(&assets, &mut fonts, &mut st, &[idle()], 1920, 1080, |ui, _| {
            res = err_modal.draw(ui, &confirm_tree, true, false);
        });
        assert_eq!(res, Some(true));

        let mut res = None;
        frames(&assets, &mut fonts, &mut st, &[idle()], 1920, 1080, |ui, _| {
            res = err_modal.draw(ui, &confirm_tree, false, true);
        });
        assert_eq!(res, Some(false));

        // A long message has all its lines inside a higher window, with the button below them.
        let text = (1..=9).map(|i| format!("Line {i} of a long message")).collect::<Vec<_>>().join("\n");
        let mut long = Modal::message(text);
        let mut places = Vec::new();
        for modal in [&mut err_modal, &mut long] {
            frames(&assets, &mut fonts, &mut st, &[idle()], 1920, 1080, |ui, _| {
                let more = modal.more_height(ui, &confirm_tree);
                modal.draw(ui, &confirm_tree, false, false);
                let prompt = tree::rect(ui, confirm_tree.get("Prompt").unwrap(), [0., -more / 2.]);
                let button = tree::origin(ui, confirm_tree.get("Confirm").unwrap(), [0., more / 2.]);
                places.push((more, button[1] - prompt.y));
            });
        }
        assert_eq!(places[0].0, 0., "a short one keeps the installed window");
        let style = prompt_style(confirm_tree.get("Prompt").unwrap());

        // The game's own question fits in each language and window: the text above the buttons, the labels on them.
        d2r_assets::gamefiles::require();
        let strings = d2r_assets::gamefiles::active().unwrap().read("data/local/lng/strings/ui.json").unwrap();
        let strings: serde_json::Value = serde_json::from_slice(strings.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&strings)).unwrap();
        let entry = |key: &str| strings.as_array().unwrap().iter().find(|e| e["Key"] == key).unwrap();
        for (language, _) in d2r_assets::language::LANGUAGES {
            for (w, h) in [(1024, 768), (1280, 720), (1920, 1080), (3440, 1440), (3840, 2160)] {
                let text = |key: &str| entry(key)[*language].as_str().unwrap().to_owned();
                let question = Modal::new(text("SettingsChangedPrompt"), &text("SettingsChangedConfirmationApply"), Some(&text("SettingsChangedConfirmationDiscard")));
                frames(&assets, &mut fonts, &mut st, &[idle()], w, h, |ui, _| {
                    let r = tree::rect(ui, confirm_tree.get("Prompt").unwrap(), [0., 0.]);
                    let lines = wrapped(ui, &question.prompt, &style, r.w);
                    let high = line_height(ui, &style) * lines.len() as f32;
                    assert!(high <= r.h + ui.px(question.more_height(ui, &confirm_tree)) + 1., "{language} {w}x{h}");
                    assert!(lines.iter().all(|l| ui.text_width(l, &style) <= r.w + 1.), "{language} {w}x{h}: {lines:?}");
                    for (name, label) in [("Confirm", Some(&question.confirm)), ("Dismiss", question.dismiss.as_ref())] {
                        let n = confirm_tree.get(name).unwrap();
                        let wide = ui.text_width(label.unwrap(), &crate::style::button_text(&n.fields));
                        assert!(wide <= tree::rect(ui, n, [0., 0.]).w, "{language} {w}x{h}: {label:?}");
                    }
                });
            }
        }
        assert!(places[1].1 > 9. * style.size * crate::text::PX_PER_POINT * 1.2 * 0.5, "{places:?}");
        let list = frames(&assets, &mut fonts, &mut st, &[idle()], 1920, 1080, |ui, _| {
            long.draw(ui, &confirm_tree, false, false);
        });
        crate::frontend::testing::dump("modal-long.png", &list, &fonts, 1920, 1080);

        // Hold-to-confirm delete modal never confirms on Enter, but cancels cleanly on Escape.
        let mut del_modal = Modal::delete(&delete_tree);
        let mut res = None;
        frames(&assets, &mut fonts, &mut st, &[idle()], 1920, 1080, |ui, _| {
            res = del_modal.draw(ui, &delete_tree, true, false);
        });
        assert_eq!(res, None, "Enter must never bypass 5-second delete hold");

        let mut res = None;
        frames(&assets, &mut fonts, &mut st, &[idle()], 1920, 1080, |ui, _| {
            res = del_modal.draw(ui, &delete_tree, false, true);
        });
        assert_eq!(res, Some(false), "Escape cancels hold modal");
    }
}
