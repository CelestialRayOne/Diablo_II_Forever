//! ESR's stash search: the box and result rows of the bank layout, the fade of what does not match and the glow of a
//! chosen item. The host knows the items: it reads [`StashSearch::query`], answers with [`StashSearch::show`] and
//! opens the tab of a chosen row.

use std::collections::HashSet;

use serde_json::Value;

use crate::draw::Rect;
use crate::inventory_layout::{ButtonLayout, ImageLayout, PanelTransform, TextLayout};
use crate::jsonc::{self, LRect};
use crate::search_list::{Key, KeyOutcome, SearchBox, SearchTheme};
use crate::text::{HAlign, Style, VAlign};
use crate::ui::Ui;

/// The layout parks its result rows this far to the right, so they stay out of sight without a search.
const PARKED: f32 = 100_000.;
const CLEAR: [f32; 4] = [0.; 4];

/// One pulse of the glow in seconds, and how often it pulses.
const PULSE: f64 = 1.2;
const PULSES: f64 = 2.;

#[derive(Clone, Debug)]
struct Row {
    at: [f32; 2],
    background: Option<ImageLayout>,
    text: TextLayout,
    button: ButtonLayout,
}

/// The search widgets of a bank layout.
#[derive(Clone, Debug)]
pub struct SearchLayout {
    input: LRect,
    style: Style,
    hint: String,
    hint_color: [f32; 4],
    max_chars: usize,
    rows: Vec<Row>,
    /// They follow the first and the last shown row.
    frame_top: Option<ImageLayout>,
    frame_bottom: Option<ImageLayout>,
}

impl SearchLayout {
    pub(crate) fn from_tree(tree: &Value, profile: &jsonc::Profile) -> Option<Self> {
        let fields = |name: &str| jsonc::fields(tree, profile, name);
        let string = |f: &Value, key: &str| f.get(key).and_then(Value::as_str).map(str::to_owned);
        let input = fields("StashSearchInput")?;
        let parked = fields("StashSearchDropdown").map_or([0.; 2], |f| jsonc::xy_of(f.get("rect")));
        let shift = [if parked[0] >= PARKED { parked[0] - PARKED } else { parked[0] }, parked[1]];
        let place = |at: [f32; 2]| [at[0] + shift[0], at[1] + shift[1]];
        let image = |f: Value| Some(ImageLayout {
            at: place(jsonc::xy_of(f.get("rect"))),
            sheet: string(&f, "filename")?,
            frame: jsonc::num(f.get("frame")).unwrap_or(0.) as u32,
        });
        let row = |index: usize| {
            let node = jsonc::find(tree, &format!("StashSearchRow{index}"))?;
            let own = profile.resolve(node.get("fields")?);
            let at = place(jsonc::xy_of(own.get("rect")));
            let child = |name: &str| jsonc::fields(node, profile, name);
            let (text, button) = (child("Text")?, child("Button")?);
            Some(Row {
                at,
                background: child("Background").and_then(|f| Some(ImageLayout {
                    at: jsonc::xy_of(f.get("rect")),
                    sheet: string(&f, "filename")?,
                    frame: 0,
                })),
                text: TextLayout {
                    rect: jsonc::rect_of(text.get("rect")),
                    style: crate::style::style_of(text.get("style").unwrap_or(&Value::Null)),
                    text: String::new(),
                },
                button: ButtonLayout {
                    at: jsonc::xy_of(button.get("rect")),
                    sheet: string(&button, "filename")?,
                    hovered_frame: 3,
                    tooltip: String::new(),
                    sound: string(&button, "sound"),
                    message: String::new(),
                    fields: button,
                },
            })
        };
        let hint = input.get("hint").cloned().unwrap_or_default();
        Some(Self {
            input: jsonc::rect_of(input.get("rect")),
            style: crate::style::style_of(input.get("fontStyle").unwrap_or(&Value::Null)),
            hint: string(&hint, "text").unwrap_or_default(),
            hint_color: jsonc::color_of(hint.pointer("/style/fontColor")).unwrap_or(SearchTheme::default().hint),
            max_chars: jsonc::num(input.get("maxStringLength")).map_or(crate::search_list::DEFAULT_MAX_CHARS, |n| n as usize),
            rows: (0..).map_while(row).collect(),
            frame_top: fields("StashSearchFrameTop").and_then(image),
            frame_bottom: fields("StashSearchFrameBottom").and_then(image),
        })
    }

    /// How many results fit.
    pub fn rows(&self) -> usize {
        self.rows.len()
    }

    pub(crate) fn sheets(&self) -> impl Iterator<Item = &str> {
        let rows = self.rows.iter().flat_map(|r| r.background.iter().map(|b| b.sheet.as_str()).chain([r.button.sheet.as_str()]));
        rows.chain([&self.frame_top, &self.frame_bottom].into_iter().flatten().map(|f| f.sheet.as_str()))
    }
}

/// A chosen item on the open page: an item of a grid, or the slot of a material.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Glow {
    Item(u32),
    Slot(String),
}

#[derive(Default)]
pub struct StashSearch {
    input: Option<SearchBox>,
    /// A click elsewhere closed the rows. Typing or a click into the box brings them back.
    dismissed: bool,
    results: Vec<String>,
    upward: bool,
    fade: f32,
    faded_items: HashSet<u32>,
    faded_slots: HashSet<String>,
    glow: Option<(Glow, Option<f64>)>,
    chosen: Option<usize>,
    /// Where the rows were drawn last.
    covered: Option<Rect>,
}

impl StashSearch {
    /// The text searched for: trimmed, in lower case. Empty without a search.
    pub fn query(&self) -> String {
        self.input.as_ref().map(|input| input.text().trim().to_lowercase()).unwrap_or_default()
    }

    pub fn captures_keyboard(&self) -> bool {
        self.input.as_ref().is_some_and(SearchBox::is_focused)
    }

    /// While the box has the focus it takes every key but Escape, which closes the stash as usual.
    pub fn key(&mut self, key: &Key) -> bool {
        let Some(input) = self.input.as_mut().filter(|input| input.is_focused() && *key != Key::Escape) else { return false };
        let KeyOutcome { changed, .. } = input.key(key);
        if changed {
            self.dismissed = false;
        }
        true
    }

    /// Replaces the text, as typing it would.
    pub fn type_text(&mut self, text: &str) {
        let input = self.input.get_or_insert_with(SearchBox::default);
        input.focus();
        input.set_text(text);
        self.dismissed = false;
    }

    pub fn results(&self) -> &[String] {
        &self.results
    }

    /// The names of the first results, and what fades on the open page. `fade` is the opacity left to it.
    pub fn show(&mut self, results: Vec<String>, upward: bool, faded_items: HashSet<u32>, faded_slots: HashSet<String>, fade: f32) {
        (self.results, self.upward, self.fade) = (results, upward, fade);
        (self.faded_items, self.faded_slots) = (faded_items, faded_slots);
    }

    /// The result row clicked in the last drawn frame, once.
    pub fn take_chosen(&mut self) -> Option<usize> {
        self.chosen.take()
    }

    /// Lets the chosen item glow, now that its page is open.
    pub fn glow(&mut self, what: Glow) {
        self.glow = Some((what, None));
    }

    /// The stash closed: the next one starts without a search.
    pub(crate) fn close(&mut self) {
        *self = Self::default();
    }

    /// Whether the rows lie over the grid at `point`.
    pub(crate) fn covers(&self, point: [f32; 2]) -> bool {
        self.covered.is_some_and(|area| area.contains(point))
    }

    pub fn item_opacity(&self, id: u32) -> f32 {
        if self.faded_items.contains(&id) { self.fade } else { 1. }
    }

    pub fn slot_opacity(&self, code: &str) -> f32 {
        if self.faded_slots.contains(code.trim()) { self.fade } else { 1. }
    }

    /// Three gold bands around the chosen item, the inner one the brightest.
    pub(crate) fn draw_glow(&mut self, ui: &mut Ui<'_>, what: &Glow, area: Rect) {
        let now = ui.st.time;
        let Some((_, start)) = self.glow.as_mut().filter(|(chosen, _)| chosen == what) else { return };
        let elapsed = now - *start.get_or_insert(now);
        if elapsed >= PULSE * PULSES {
            self.glow = None;
            return;
        }
        let peak = 0.85 * (std::f64::consts::PI * elapsed / PULSE).sin().powi(2) as f32;
        let band = (area.w.min(area.h) / 20.).round().max(2.);
        for (ring, falloff) in [1., 0.55, 0.25].into_iter().enumerate() {
            let (inner, outer) = (ring as f32 * band, (ring + 1) as f32 * band);
            let color = [1., 200. / 255., 70. / 255., peak * falloff];
            let wide = area.w + 2. * outer;
            for side in [
                Rect::new(area.x - outer, area.y - outer, wide, band),
                Rect::new(area.x - outer, area.bottom() + inner, wide, band),
                Rect::new(area.x - outer, area.y - inner, band, area.h + 2. * inner),
                Rect::new(area.right() + inner, area.y - inner, band, area.h + 2. * inner),
            ] {
                ui.fill(side, color);
            }
        }
    }

    pub(crate) fn draw(&mut self, ui: &mut Ui<'_>, layout: &SearchLayout, transform: PanelTransform) {
        let input = self.input.get_or_insert_with(|| SearchBox::new(layout.max_chars));
        let area = transform.rect(layout.input);
        let cursor = ui.input.cursor;
        // The input takes its press from the panel's own click catcher.
        ui.interact(crate::ui::id(&["stash", "search"]), area, true);
        if ui.input.pressed && !ui.blocked {
            let inside = area.contains(cursor);
            let x = cursor[0] - SearchBox::inner(area).x + input.scroll_px();
            let style = layout.style;
            if inside || !self.covered.is_some_and(|rows| rows.contains(cursor)) {
                input.press(inside, ui.st.time, x, |text| ui.text_width(text, &style));
                self.dismissed = !inside;
            }
        }
        let theme = SearchTheme { fill: CLEAR, border: CLEAR, border_focused: CLEAR, hint: layout.hint_color, ..SearchTheme::default() };
        input.draw(ui, area, &layout.style, &ui.assets.text(&layout.hint), &theme);

        self.covered = None;
        let shown = self.results.len().min(layout.rows.len());
        if shown == 0 || self.dismissed || input.text().trim().is_empty() {
            return;
        }
        let first = if self.upward { layout.rows.len() - shown } else { 0 };
        let rows = &layout.rows[first..first + shown];
        let mut covered = Rect::new(f32::MAX, f32::MAX, 0., 0.);
        let (mut right, mut bottom) = (0f32, 0f32);
        let mut cover = |r: Rect| {
            (covered.x, covered.y) = (covered.x.min(r.x), covered.y.min(r.y));
            (right, bottom) = (right.max(r.right()), bottom.max(r.bottom()));
        };
        for (index, row) in rows.iter().enumerate() {
            let at = |own: [f32; 2]| transform.point([row.at[0] + own[0], row.at[1] + own[1]]);
            if let Some(b) = &row.background {
                cover(ui.image(&b.sheet, b.frame, at(b.at), [1.; 4]));
            }
            let wid = format!("stash/search/{index}");
            if crate::inventory::button_enabled(ui, &wid, &row.button, at(row.button.at), true) {
                self.chosen = Some(index);
                self.dismissed = true;
                if let Some(input) = &mut self.input {
                    input.blur();
                }
            }
            let own = row.text.rect;
            let text = transform.rect(LRect { x: row.at[0] + own.x, y: row.at[1] + own.y, ..own });
            let style = row.text.style.align(HAlign::Left, VAlign::Center);
            let name = crate::bestiary::fit(ui, &self.results[index], &style, text.w);
            ui.text(&name, &style, text);
        }
        // Each piece keeps the distance the layout gives it from the outermost row.
        let pieces = [(&layout.frame_top, &layout.rows[0], &rows[0]), (&layout.frame_bottom, &layout.rows[layout.rows.len() - 1], &rows[shown - 1])];
        for (piece, outermost, row) in pieces {
            if let Some(p) = piece {
                cover(ui.image(&p.sheet, p.frame, transform.point([p.at[0], p.at[1] + row.at[1] - outermost.at[1]]), [1.; 4]));
            }
        }
        (covered.w, covered.h) = (right - covered.x, bottom - covered.y);
        self.covered = Some(covered);
    }
}
