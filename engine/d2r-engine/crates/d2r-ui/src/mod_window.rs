//! A window drawn from a layout file of a mod, its widgets shown, hidden and filled by name.
//! ESR's specialization and ascendancy windows are such files (`mod_window/`).

use serde_json::Value;

use crate::assets::Assets;
use crate::draw::Rect;
use crate::jsonc::{self, LRect, Profile};
use crate::layout::WidgetNode;
use crate::style::style_of;
use crate::text::Style;
use crate::ui::{Frames, Ui, id};

pub const SPECIALIZATIONS: &str = include_str!("mod_window/specializations.json");
pub const ASCENDANCIES: &str = include_str!("mod_window/ascendancies.json");

#[derive(Clone, Debug)]
enum Kind {
    Group,
    /// Takes the pointer from what is below the window.
    Catcher,
    Image { file: String, frame: u32 },
    Text { text: String, style: Style },
    Button { file: String, frames: Frames, message: String, sound: Option<String>, tip: Option<String>, fields: Value },
    /// A place that reports the pointer.
    Hover,
}

#[derive(Clone, Debug)]
struct Widget {
    path: String,
    parent: Option<usize>,
    /// From the window's anchor, in layout units.
    rect: LRect,
    kind: Kind,
}

/// What the owner of the window says about a widget.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Shown {
    #[default]
    AsIs,
    Hidden,
    Text(String),
}

/// What the pointer did in one frame.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Pointed {
    /// The hover area under the pointer, and the one clicked.
    pub over: Option<String>,
    pub clicked: Option<String>,
    /// The message of the button clicked.
    pub message: Option<String>,
}

#[derive(Clone, Debug)]
pub struct ModWindow {
    name: String,
    anchor: [f32; 2],
    widgets: Vec<Widget>,
}

/// Mods name their strings `@d2r:Key`.
fn text_key(text: &str) -> String {
    text.strip_prefix("@d2r:").map_or_else(|| text.to_owned(), |key| format!("@{key}"))
}

impl ModWindow {
    pub fn parse(text: &str, profile: &Profile) -> Result<Self, String> {
        let tree = jsonc::parse(text)?;
        let root = WidgetNode::from_value(&tree)?;
        let fields = root.resolved_fields(profile).unwrap_or(Value::Null);
        let mut window = Self { name: root.name().unwrap_or_default().to_owned(), anchor: jsonc::xy_of(fields.get("anchor")), widgets: Vec::new() };
        let at = jsonc::rect_of(fields.get("rect"));
        window.add(root, profile, None, [at.x, at.y])?;
        Ok(window)
    }

    /// One widget of a larger layout as a window of its own, in its place.
    pub fn part(assets: &Assets, file: &str, name: &str) -> Result<Self, String> {
        let bytes = assets.read_game_file(file)?;
        let mut window = Self::parse(&String::from_utf8_lossy(&bytes), &assets.profile)?;
        let top = window.widgets.iter().position(|w| w.path == name).ok_or_else(|| format!("{file} has no {name}"))?;
        let end = window.widgets[top + 1..].iter().position(|w| w.parent.is_none()).map_or(window.widgets.len(), |n| top + 1 + n);
        window.widgets.truncate(end);
        window.widgets.drain(..top);
        for w in &mut window.widgets {
            w.parent = w.parent.map(|p| p - top);
        }
        window.name = name.to_owned();
        Ok(window)
    }

    /// How many numbered slots (`L1`, `L2`…) a column has.
    pub fn count(&self, column: &str) -> usize {
        (1..).take_while(|n| self.widgets.iter().any(|w| w.path == format!("{column}/{column}{n}"))).count()
    }

    fn add(&mut self, node: WidgetNode<'_>, profile: &Profile, parent: Option<usize>, origin: [f32; 2]) -> Result<(), String> {
        for child in node.children() {
            let child = child?;
            let name = child.name().unwrap_or_default();
            let path = parent.map_or_else(|| name.to_owned(), |at| format!("{}/{name}", self.widgets[at].path));
            let fields = child.resolved_fields(profile).unwrap_or(Value::Null);
            let text = |key: &str| fields.get(key).and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_owned);
            let number = |key: &str, default: u32| jsonc::num(fields.get(key)).map_or(default, |n| n as u32);
            let mut rect = jsonc::rect_of(fields.get("rect"));
            rect.x += origin[0];
            rect.y += origin[1];
            let kind = match child.kind() {
                "ClickCatcherWidget" => Kind::Catcher,
                "ImageWidget" => Kind::Image { file: text("filename").ok_or_else(|| format!("{path} has no picture"))?, frame: number("frame", 0) },
                "TextBoxWidget" => Kind::Text {
                    text: text("text").map(|t| text_key(&t)).unwrap_or_default(),
                    style: style_of(fields.get("style").unwrap_or(&Value::Null)),
                },
                "ButtonWidget" => {
                    let d = Frames::default();
                    Kind::Button {
                        file: text("filename").ok_or_else(|| format!("{path} has no picture"))?,
                        frames: Frames {
                            normal: number("normalFrame", d.normal),
                            pressed: number("pressedFrame", d.pressed),
                            disabled: number("disabledFrame", d.disabled),
                            hovered: number("hoveredFrame", d.hovered),
                        },
                        message: text("onClickMessage").unwrap_or_default(),
                        sound: text("sound").filter(|s| s != "none"),
                        tip: text("tooltipString").map(|t| text_key(&t)),
                        fields: fields.clone(),
                    }
                }
                "FocusableWidget" => Kind::Hover,
                _ => Kind::Group,
            };
            self.widgets.push(Widget { path, parent, rect, kind });
            let at = self.widgets.len() - 1;
            self.add(child, profile, Some(at), [rect.x, rect.y])?;
        }
        Ok(())
    }

    fn origin(&self, ui: &Ui<'_>) -> [f32; 2] {
        ui.anchored(self.anchor, [0., 0.])
    }

    fn place(&self, ui: &Ui<'_>, r: LRect) -> Rect {
        let o = self.origin(ui);
        Rect::new(o[0] + ui.px(r.x), o[1] + ui.px(r.y), ui.px(r.w), ui.px(r.h))
    }

    /// Where the window takes the pointer.
    pub fn bounds(&self, ui: &Ui<'_>) -> Rect {
        let catcher = self.widgets.iter().find(|w| matches!(w.kind, Kind::Catcher)).or(self.widgets.first()).map(|w| w.rect).unwrap_or_default();
        self.place(ui, catcher)
    }

    /// The lines a text takes in a text box of the window.
    pub fn lines(&self, ui: &Ui<'_>, path: &str, text: &str, width: f32) -> Vec<String> {
        let style = self.widgets.iter().find(|w| w.path == path).and_then(|w| if let Kind::Text { style, .. } = &w.kind { Some(*style) } else { None });
        let Some(mut style) = style else { return vec![text.to_owned()] };
        style.wrap = true;
        text.split('\n').flat_map(|part| ui.wrap_lines(part, &style, ui.px(width)).unwrap_or_else(|| vec![part.to_owned()])).collect()
    }

    /// `state` is asked for every widget by its path; what is inside a hidden one is hidden. The lines of a text
    /// given with line breaks stand `pitch` layout units apart.
    pub fn draw(&self, ui: &mut Ui<'_>, pitch: f32, state: &dyn Fn(&str) -> Shown) -> Pointed {
        let mut out = Pointed::default();
        let mut hidden = Vec::with_capacity(self.widgets.len());
        let mut tips = Vec::new();
        for w in &self.widgets {
            let shown = if w.parent.is_some_and(|p| hidden[p]) { Shown::Hidden } else { state(&w.path) };
            hidden.push(shown == Shown::Hidden);
            if shown == Shown::Hidden {
                continue;
            }
            let r = self.place(ui, w.rect);
            let wid = id(&["mod_window", &self.name, &w.path]);
            match &w.kind {
                Kind::Group => {}
                Kind::Catcher => {
                    ui.interact(wid, r, true);
                }
                Kind::Image { file, frame } => {
                    ui.image(file, *frame, [r.x, r.y], [1.; 4]);
                }
                Kind::Text { text, style } => {
                    let text = match shown {
                        Shown::Text(text) => text,
                        _ if text.is_empty() => continue,
                        _ => ui.assets.text(text),
                    };
                    let step = ui.px(pitch);
                    let one = !text.contains('\n');
                    for (i, line) in text.split('\n').enumerate() {
                        let area = if one { r } else { Rect::new(r.x, r.y + step * i as f32, r.w, step) };
                        ui.text(line, style, area);
                    }
                }
                Kind::Button { file, frames, message, sound, tip, fields } => {
                    let Some(sheet) = ui.sheet(file) else { continue };
                    let (fw, fh) = sheet.frame_size(frames.normal);
                    let r = Rect::new(r.x, r.y, ui.px(fw as f32), ui.px(fh as f32));
                    let resp = ui.interact(wid, r, true);
                    let frame = if resp.held { frames.pressed } else if resp.hovered { frames.hovered } else { frames.normal };
                    ui.image_in(&sheet, frame, r, [1.; 4]);
                    if resp.clicked {
                        ui.sounds.extend(sound.clone());
                        out.message = Some(message.clone());
                    }
                    if let Some(tip) = tip {
                        tips.push((wid, r, ui.assets.text(tip), fields));
                    }
                }
                Kind::Hover => {
                    let resp = ui.interact(wid, r, true);
                    if resp.hovered {
                        out.over = Some(w.path.clone());
                    }
                    if resp.clicked {
                        out.clicked = Some(w.path.clone());
                    }
                }
            }
        }
        for (wid, r, text, fields) in tips {
            let style = crate::options::tip_style(ui, fields);
            ui.tooltip(wid, r, &text, &style);
        }
        out
    }

    /// The pictures the window can show, to load them before it opens.
    pub fn pictures(&self) -> Vec<&str> {
        let mut files: Vec<&str> = self.widgets.iter().filter_map(|w| match &w.kind {
            Kind::Image { file, .. } | Kind::Button { file, .. } => Some(file.as_str()),
            _ => None,
        }).collect();
        files.sort_unstable();
        files.dedup();
        files
    }

    pub fn load(assets: &Assets, text: &str) -> Result<Self, String> {
        Self::parse(text, &assets.profile)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn both_windows_parse_and_children_follow_their_parent() {
        let profile = Profile::from_value(json!({}));
        let window = ModWindow::parse(SPECIALIZATIONS, &profile).unwrap();
        let of = |path: &str| window.widgets.iter().find(|w| w.path == path).unwrap_or_else(|| panic!("{path}"));
        assert_eq!((of("Page4/Icon5_3").parent.is_some(), of("Page1").rect.x), (true, -639.));
        // The hover area lies exactly on the perk's icon.
        for perk in ["1_1", "3_2", "5_3"] {
            let (icon, hover) = (of(&format!("Page2/Icon{perk}")).rect, of(&format!("Hover{perk}")).rect);
            assert_eq!([icon.x, icon.y], [hover.x, hover.y]);
        }
        assert!(window.pictures().contains(&"Specializations\\jeweler"));
        assert!(ModWindow::parse(ASCENDANCIES, &profile).unwrap().pictures().len() > 5);
    }
}
