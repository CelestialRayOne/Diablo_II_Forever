//! The framed monster bar of a mod layout: a name over a bar of one width, life numbers in the bar, and rows of text
//! that close up when one is empty. A layout without these widgets keeps [`crate::monster_target`].

use serde_json::Value;

use crate::assets::Assets;
use crate::draw::Rect;
use crate::jsonc::{self, num, rect_of};
use crate::monster_target::{LAYOUT, MonsterTarget, Rank, TargetLayout, TargetStrings, draw_colored_centered_in_rect, measure_color_stripped};
use crate::style::style_of;
use crate::text::{HAlign, Style, em_px};
use crate::ui::{LAYOUT_HEIGHT, Ui};

const ROWS: [&str; 5] = ["LevelType", "Affixes", "Aura", "Resistances", "Immunities"];
const FRAMES: [&str; 3] = ["NormalMonsterBackground", "UniqueMonsterBackground", "BossMonsterBackground"];
/// A line around a row reaches this far past the text on each side, caps included, and is never shorter than that.
const LINE_PADDING: f32 = 46.;
const LINE_MIN: f32 = 180.;

/// Sizes the mod sets beside its layout, in layout units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BarSizes {
    /// 0 keeps the layout's width.
    pub width: f32,
    pub boss_width: f32,
    pub boss_height: f32,
    pub frame_height: f32,
    pub row_gap: f32,
}

/// What the bar says about one monster, ready to draw. Rows are in the layout's order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BarText {
    pub boss: bool,
    pub life: String,
    pub percent: String,
    pub rows: [String; 5],
}

/// A three-piece image with its caps outside, and an image on its centre.
#[derive(Clone, Debug)]
struct Frame {
    rect: Rect,
    /// Left, middle, right.
    sheets: [String; 3],
    center: Option<(String, [f32; 2])>,
}

#[derive(Clone, Debug)]
struct Row {
    rect: Rect,
    style: Style,
    lines: Vec<Frame>,
}

#[derive(Clone, Debug)]
pub struct BarLayout {
    anchor_x: f32,
    origin: [f32; 2],
    name: Rect,
    health: Rect,
    frames: [Option<Frame>; 3],
    life: (Rect, Style),
    percent: (Rect, Style),
    rows: Vec<Option<Row>>,
}

fn frame(widget: &Value) -> Option<Frame> {
    let name = |key: &str| widget.get(key).and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_owned);
    let rect = rect_of(widget.get("rect"));
    Some(Frame { rect: Rect::new(rect.x, rect.y, rect.w, rect.h), sheets: [name("leftCap/filename")?, name("filename")?, name("rightCap/filename")?], center: None })
}

impl BarLayout {
    /// `None` when the layout has no rows of its own.
    pub fn load(assets: &Assets) -> Option<Self> {
        let get = |name: &str| Some(assets.fields(LAYOUT, name)).filter(|v| v.as_object().is_some_and(|o| !o.is_empty()));
        let rect = |v: &Value| {
            let r = rect_of(v.get("rect"));
            Rect::new(r.x, r.y, r.w, r.h)
        };
        let boxed = |v: &Value| (rect(v), style_of(v.get("style").unwrap_or(&Value::Null)));
        get(ROWS[0])?;
        let layout = assets.layout(LAYOUT);
        let framed = |name: &str, center: &str| {
            let mut frame = frame(&get(name)?)?;
            let inside = jsonc::find(&layout, name).and_then(|node| jsonc::fields(node, assets.profile_for(crate::ui::UiMode::Hd), center));
            frame.center = inside.and_then(|v| {
                let at = rect(&v);
                Some((v.get("filename")?.as_str()?.to_owned(), [at.x, at.y]))
            });
            Some(frame)
        };
        let panel = get("HUDMonsterHealth")?;
        // The controller layouts hold the widgets in a container of their own.
        let area = get("ScreenAnchored").map_or(Rect::new(0., 0., 0., 0.), |v| rect(&v));
        Some(Self {
            anchor_x: num(panel.get("anchor").and_then(|a| a.get("x"))).unwrap_or(0.5),
            origin: [rect(&panel).x + area.x, rect(&panel).y + area.y],
            name: rect(&get("Name")?),
            health: rect(&get("Health")?),
            frames: FRAMES.map(|name| framed(name, "BottomCap")),
            life: boxed(&get("HPValue")?),
            percent: boxed(&get("HPPercent")?),
            rows: ROWS.map(|name| {
                let (rect, style) = boxed(&get(name)?);
                let lines = ["TopLine", "BottomLine"].iter().filter_map(|line| framed(&format!("{name}{line}"), "Center")).collect();
                Some(Row { rect, style, lines })
            }).into(),
        })
    }

    /// The bar and the vertical place of each shown row, in units of the layout.
    fn places(&self, sizes: &BarSizes, text: &BarText) -> (Rect, [Option<f32>; 5]) {
        let boss = text.boss && self.frames[2].is_some();
        let base = if sizes.width > 0. { sizes.width } else { self.health.w };
        let width = if text.boss { (base * sizes.boss_width).round() } else { base };
        let height = if boss { (self.health.h * sizes.boss_height).round() } else { self.health.h };
        let center = self.health.x + self.health.w * 0.5;
        let bar = Rect::new(center - width * 0.5, self.health.y + ((self.health.h - height) * 0.5).floor(), width, height);
        let mut rows = [None; 5];
        let mut y = None;
        for (i, row) in self.rows.iter().enumerate() {
            let Some(row) = row else { continue };
            let at = *y.get_or_insert(row.rect.y + ((height - self.health.h) * 0.5).ceil());
            if !text.rows[i].is_empty() {
                rows[i] = Some(at);
                y = Some(at + row.rect.h + sizes.row_gap);
            }
        }
        (bar, rows)
    }

    /// Draws the title and the rows; returns the bar.
    pub fn draw(&self, ui: &mut Ui, look: &TargetLayout, strings: &TargetStrings, sizes: &BarSizes, target: &MonsterTarget, text: &BarText) -> Rect {
        let scale = ui.scale * (ui.mode.layout_height() / LAYOUT_HEIGHT);
        let view = ui.viewport();
        let origin = [view.x + view.w * self.anchor_x + self.origin[0] * scale, view.y + self.origin[1] * scale];
        let px = |r: Rect| Rect::new(origin[0] + r.x * scale, origin[1] + r.y * scale, r.w * scale, r.h * scale);
        let (bar, places) = self.places(sizes, text);
        let on_screen = px(bar);
        ui.list.push_clip(view);
        ui.list.rect(on_screen, look.background);
        let life = if target.corpse || !target.life.is_finite() { 0. } else { target.life.clamp(0., 1.) };
        if life > 0. {
            ui.list.rect(Rect { w: (on_screen.w * life).max(1.), ..on_screen }, look.fill_color(target));
        }
        let kind = if text.boss && self.frames[2].is_some() { 2 } else { usize::from(!matches!(target.rank, Rank::Normal | Rank::Minion)) };
        if let Some(frame) = &self.frames[kind] {
            let height = sizes.frame_height + (bar.h - self.health.h);
            let middle = self.health.y + (self.health.h * 0.5).floor();
            draw_frame(ui, frame, px(Rect::new(bar.x, middle - (height * 0.5).floor(), bar.w, height)), scale);
        }
        draw_colored_centered_in_rect(&mut ui.list, ui.fonts, &strings.title(target), &look.title_style(target), px(self.name), scale, false);

        // Both numbers together stand in the middle of the bar.
        let parts = [(&self.life, &text.life), (&self.percent, &text.percent)];
        let widths = parts.map(|((_, style), text)| ui.fonts.measure(style.face, em_px(style.size, scale), style.kerning, text));
        let mut x = on_screen.x + (on_screen.w - widths[0] - widths[1]) * 0.5;
        for (((rect, style), text), width) in parts.into_iter().zip(widths) {
            let area = Rect { x, w: width + 2., ..px(*rect) };
            ui.fonts.draw(&mut ui.list, text, &style.align(HAlign::Left, style.v), area, scale);
            x += width;
        }

        for ((row, line), at) in self.rows.iter().zip(&text.rows).zip(places) {
            let (Some(row), Some(y)) = (row, at) else { continue };
            draw_colored_centered_in_rect(&mut ui.list, ui.fonts, line, &row.style, px(Rect { y, ..row.rect }), scale, false);
            if row.lines.is_empty() {
                continue;
            }
            let wide = measure_color_stripped(ui.fonts, row.style.face, em_px(row.style.size, scale), row.style.kerning, line) / scale;
            for frame in &row.lines {
                let cap = |name: &str| ui.sheet(name).map_or(0., |s| s.frame_size(0).0 as f32);
                let w = (wide + 2. * LINE_PADDING).max(LINE_MIN) - cap(&frame.sheets[0]) - cap(&frame.sheets[2]);
                let r = Rect::new(row.rect.x + (row.rect.w - w) * 0.5, frame.rect.y + y - row.rect.y, w, frame.rect.h);
                draw_frame(ui, frame, px(r), scale);
            }
        }
        ui.list.pop_clip();
        on_screen
    }
}

/// `r` is the middle piece; the caps stand outside it.
fn draw_frame(ui: &mut Ui, frame: &Frame, r: Rect, scale: f32) {
    let [left, middle, right] = &frame.sheets;
    let cap = |name: &str| ui.sheet(name).map_or(0., |s| { let (w, h) = s.frame_size(0); w as f32 * r.h / h.max(1) as f32 });
    let (l, rt) = (cap(left), cap(right));
    ui.growable(left, middle, right, 0, Rect::new(r.x - l, r.y, r.w + l + rt, r.h), false);
    if let Some((name, [x, y])) = &frame.center
        && let Some(sheet) = ui.sheet(name)
    {
        let (w, h) = sheet.frame_size(0);
        let at = Rect::new(r.x + r.w * 0.5 + x * scale, r.y + r.h * 0.5 + y * scale, w as f32 * scale, h as f32 * scale);
        ui.image_in(&sheet, 0, at, [1.; 4]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The widgets stand in the panel itself, or in a container inside it.
    #[test]
    fn both_shapes_of_the_layout_load() {
        let at = |y: i32| serde_json::json!({ "rect": { "x": 0, "y": y, "width": 1000, "height": 30 } });
        let widget = |(i, name): (usize, &str)| serde_json::json!({ "type": "TextBoxWidget", "name": name, "fields": at(i as i32 * 30) });
        let widgets: Vec<_> = ["Name", "Health", "HPValue", "HPPercent", "LevelType"].into_iter().enumerate().map(widget).collect();
        let panel = |rect: Value, children: Value| serde_json::json!({
            "type": "MonsterHealthPanel", "name": "HUDMonsterHealth", "fields": { "anchor": { "x": 0.5 }, "rect": rect }, "children": children
        });
        let boxed = serde_json::json!([{ "type": "Widget", "name": "ScreenAnchored", "fields": { "rect": { "x": -500, "y": 5 } }, "children": widgets }]);
        for (layout, origin) in [
            (panel(serde_json::json!({ "x": -500, "y": 40 }), serde_json::json!(widgets)), [-500., 40.]),
            (panel(serde_json::json!({ "y": 40 }), boxed), [-500., 45.]),
        ] {
            let assets = Assets::synthetic(crate::jsonc::Profile::from_value(serde_json::json!({})), Vec::new(), Default::default());
            assets.put_layout(LAYOUT, layout);
            let bar = BarLayout::load(&assets).expect("a layout with rows has the bar");
            assert_eq!((bar.anchor_x, bar.origin, bar.health.y), (0.5, origin, 30.));
        }
    }

    #[test]
    fn rows_close_up_and_a_boss_bar_grows() {
        let row = |y: f32, h: f32| Some(Row { rect: Rect::new(0., y, 1000., h), style: Style::new(crate::assets::Face::of(None), 30., [1.; 4]), lines: Vec::new() });
        let piece = Frame { rect: Rect::new(100., 53., 800., 101.), sheets: Default::default(), center: None };
        let style = Style::new(crate::assets::Face::of(None), 30., [1.; 4]);
        let layout = BarLayout {
            anchor_x: 0.5, origin: [-500., 40.], name: Rect::new(0., 0., 1000., 56.), health: Rect::new(100., 84., 800., 37.),
            frames: [None, None, Some(piece)], life: (Rect::new(0., 84., 700., 37.), style), percent: (Rect::new(0., 84., 300., 37.), style),
            rows: vec![row(158., 44.), row(202., 38.), row(246., 38.), row(290., 58.), row(338., 38.)],
        };
        let sizes = BarSizes { width: 600., boss_width: 2., boss_height: 1.25, frame_height: 101., row_gap: 10. };
        let mut text = BarText { rows: ["a", "", "", "b", "c"].map(str::to_owned), ..Default::default() };
        let (bar, rows) = layout.places(&sizes, &text);
        assert_eq!((bar.x, bar.y, bar.w, bar.h), (200., 84., 600., 37.));
        assert_eq!(rows, [Some(158.), None, None, Some(212.), Some(280.)]);
        text.boss = true;
        let (bar, rows) = layout.places(&sizes, &text);
        assert_eq!((bar.x, bar.y, bar.w, bar.h), (-100., 79., 1200., 46.));
        assert_eq!(rows[0], Some(163.));
    }
}
