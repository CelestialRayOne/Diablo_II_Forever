//! The choice of another model for a new hero, in the forms that make one.

use d2r_ui::{
    draw::Rect,
    frontend::{CLASS_KEYS, Layouts, tree},
    ui::Ui,
};

const SCOPE: &str = "native/create/model";
/// The list, from the list of editions: above its title.
const AT: [f32; 2] = [0., -190.];

#[derive(Default)]
pub(super) struct ModelChoice {
    /// `None` is the class's own.
    pub(super) model: Option<String>,
    class: Option<u8>,
}

impl ModelChoice {
    fn of_class(&mut self, class: Option<u8>) {
        if self.class != class {
            *self = Self { model: None, class };
        }
    }

    /// The models that fit the class, in a list like the one of the editions, and the picture of the chosen one over
    /// it. Nothing without any.
    pub(super) fn draw(&mut self, ui: &mut Ui<'_>, layouts: &Layouts, class: Option<u8>, enabled: bool) {
        self.of_class(class);
        let Some(key) = class.and_then(|class| CLASS_KEYS.get(usize::from(class))) else { return };
        let models = crate::mods::hero_models::fitting(key);
        let Some(node) = layouts.create.get("GameVersionDropdown").filter(|_| !models.is_empty()) else { return };
        let list = tree::rect(ui, node, AT);
        if let Some(picture) = self.model.as_deref().and_then(crate::mods::hero_models::picture) {
            ui.image_in(&picture, 0, picture_at(list, [picture.frame_w as f32, picture.h as f32]), [1.; 4]);
        }
        let names: Vec<String> = std::iter::once("Own look".to_owned()).chain(models.iter().map(|(_, name)| name.clone())).collect();
        let mut index = self.model.as_ref().and_then(|id| models.iter().position(|(known, _)| known == id)).map_or(0, |i| i + 1);
        if tree::dropdown(ui, SCOPE, node, AT, &mut index, &names, enabled) {
            self.model = index.checked_sub(1).map(|i| models[i].0.clone());
        }
    }
}

/// As wide as the list and at most half as high again, on its upper edge, whole and with its own proportions.
fn picture_at(list: Rect, [w, h]: [f32; 2]) -> Rect {
    let scale = (list.w / w).min(list.w * 1.5 / h);
    let (w, h) = (w * scale, h * scale);
    Rect::new(list.x + (list.w - w) / 2., list.y - h - list.h / 4., w, h)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_stays_over_the_list_whatever_its_shape() {
        let list = Rect::new(1460., 812., 405., 48.);
        for size in [[400., 500.], [100., 2000.], [2000., 100.], [8., 8.]] {
            let r = picture_at(list, size);
            assert!(r.x >= list.x && r.right() <= list.right() + 0.01 && r.bottom() < list.y && r.y > 180., "{size:?}: {r:?}");
            assert!((r.w / r.h - size[0] / size[1]).abs() < 0.01);
        }
    }

    #[test]
    fn another_class_starts_with_its_own_look() {
        let mut choice = ModelChoice { model: Some("knight".into()), class: Some(3) };
        choice.of_class(Some(3));
        assert_eq!(choice.model.as_deref(), Some("knight"));
        choice.of_class(Some(4));
        assert_eq!(choice.model, None);
    }
}
