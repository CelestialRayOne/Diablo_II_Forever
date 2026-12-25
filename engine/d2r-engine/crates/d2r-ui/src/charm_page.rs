//! The panel and the inventory button that a mod authors for its charm inventory (`layouts/charm-inv/`), drawn in
//! place of the plain extra-page panel by [`crate::inventory_tabs::InventoryTabs`].
use crate::assets::{Assets, UiMode};
use crate::draw::Rect;
use crate::inventory_layout::{GridDims, GridLayout, PanelTransform};
use crate::jsonc::{self, LRect};
use crate::style::style_of;
use crate::text::Style;
use crate::ui::{Frames, Ui};
use serde_json::Value;

const PANEL: &str = "charm-inv/CharmInvPanelhd.json";
const BUTTON: &str = "charm-inv/InventoryButtonhd.json";

/// One picture button: its place, scale, sheet, frames, tooltip and sound.
#[derive(Clone, Debug, PartialEq)]
struct Button {
    at: [f32; 2],
    scale: f32,
    sheet: String,
    hovered: u32,
    tip: String,
}

#[derive(Clone, Debug)]
pub struct CharmPanel {
    root: LRect,
    anchor: [f32; 2],
    images: Vec<([f32; 2], String)>,
    title: (LRect, Style, String),
    close: Button,
    grid: GridLayout,
    /// The mold beside the inventory with the button that opens the page.
    toggle: Option<(LRect, String, Button)>,
}

fn text_of(fields: &Value, key: &str) -> Option<String> {
    fields.get(key)?.as_str().map(str::to_owned)
}

fn button_of(assets: &Assets, fields: &Value) -> Option<Button> {
    let rect = fields.get("rect");
    Some(Button {
        at: jsonc::xy_of(rect),
        scale: jsonc::rect_scale(rect),
        sheet: text_of(fields, "filename")?,
        hovered: jsonc::num(fields.get("hoveredFrame")).unwrap_or(0.) as u32,
        tip: text_of(fields, "tooltipString").map(|tip| assets.text(&tip)).unwrap_or_default(),
    })
}

impl CharmPanel {
    /// `None` when the installed files hold no such panel. `button`: the inventory gets the button, too.
    pub fn load(assets: &Assets, dims: GridDims, button: bool) -> Option<Self> {
        let layout = assets.layout(PANEL);
        let widget = |name: &str| jsonc::fields(&layout, assets.profile_for(UiMode::Hd), name);
        let panel = widget("charm-inv/CharmInvPanel")?;
        let title = widget("charm-inv/Title")?;
        let grid = widget("charm-inv/InventoryGrid")?;
        let image = |name: &str| {
            let fields = widget(name)?;
            let at = jsonc::rect_of(fields.get("rect"));
            Some(([at.x, at.y], text_of(&fields, "filename")?))
        };
        let toggle = || {
            let layout = assets.layout(BUTTON);
            let widget = |name: &str| jsonc::fields(&layout, assets.profile_for(UiMode::Hd), name);
            let mold = widget("charm-inv/InventoryButton")?;
            Some((jsonc::rect_of(mold.get("rect")), text_of(&mold, "filename")?, button_of(assets, &widget("charm-inv/ToggleButton")?)?))
        };
        Some(Self {
            root: jsonc::rect_of(panel.get("rect")),
            anchor: jsonc::xy_of(panel.get("anchor")),
            images: ["charm-inv/Background", "charm-inv/LeftHinge"].into_iter().filter_map(image).collect(),
            title: (jsonc::rect_of(title.get("rect")), style_of(title.get("style").unwrap_or(&Value::Null)), assets.text(&text_of(&title, "text")?)),
            close: button_of(assets, &widget("charm-inv/CloseButton")?)?,
            grid: GridLayout::from_widget(jsonc::xy_of(grid.get("rect")), &grid).with_dims(dims),
            toggle: button.then(toggle).flatten(),
        })
    }

    pub fn title(&self) -> &str {
        &self.title.2
    }

    pub fn grid(&self) -> &GridLayout {
        &self.grid
    }

    pub fn transform(&self, extent: [f32; 2]) -> PanelTransform {
        PanelTransform::new(extent, self.anchor, self.root, 1.)
    }

    pub fn bounds(&self, extent: [f32; 2]) -> Rect {
        self.transform(extent).rect(LRect { x: 0., y: 0., w: self.root.w, h: self.root.h })
    }

    /// The pictures, the title and the close button; true when that was clicked.
    pub(crate) fn draw_frame(&self, ui: &mut Ui<'_>, transform: PanelTransform) -> bool {
        for (at, sheet) in &self.images {
            ui.image(sheet, 0, transform.point(*at), [1.; 4]);
        }
        let (rect, style, text) = &self.title;
        ui.text(text, style, transform.rect(*rect));
        draw_button(ui, "charm_page.close", &self.close, transform.point(self.close.at), false, "cursor_close_window_hd")
    }

    /// Where the button's mold covers the inventory panel.
    pub fn toggle_rect(&self, inventory: PanelTransform) -> Option<Rect> {
        self.toggle.as_ref().map(|(mold, ..)| inventory.rect(*mold))
    }

    /// The button at the edge of the inventory; true when clicked.
    pub(crate) fn draw_toggle(&self, ui: &mut Ui<'_>, inventory: PanelTransform, open: bool) -> bool {
        let Some((mold, sheet, button)) = &self.toggle else { return false };
        ui.image(sheet, 0, inventory.point([mold.x, mold.y]), [1.; 4]);
        draw_button(ui, "charm_page.toggle", button, inventory.point([mold.x + button.at[0], mold.y + button.at[1]]), open, "cursor_menu_select_hd")
    }
}

fn draw_button(ui: &mut Ui<'_>, id: &str, button: &Button, at: [f32; 2], lit: bool, sound: &str) -> bool {
    let Some(sheet) = ui.sheet(&button.sheet) else { return false };
    let frames = Frames { hovered: button.hovered.min(sheet.frames.saturating_sub(1)), ..Frames::default() };
    let (width, height) = sheet.frame_size(0);
    let clicked = ui.scaled(button.scale, |ui| {
        let style = Style::new(crate::assets::Face::Exocet, 22., crate::style::WHITE);
        let clicked = ui.button(id, &button.sheet, frames, at, "", &style, true, lit, Some(sound)).clicked;
        (clicked, Rect::new(at[0], at[1], ui.px(width as f32), ui.px(height as f32)))
    });
    crate::inventory_tabs::draw_side_tooltip(ui, crate::ui::id(&[id, "tip"]), clicked.1, &button.tip, [0., 0.]);
    clicked.0
}
