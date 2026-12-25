//! What ESR's stash search finds (`d2r_ui::stash_search` draws it). A name matches when its top line holds the text.
//! Only the rows on screen and the open page are looked for, and a page keeps its names until its items change, so
//! a thousand tabs cost no more than a few.

use std::collections::HashSet;
use std::sync::Arc;

use crate::presentation::{ItemView, SharedBank, Snapshot};
use d2r_ui::stash_panel::StashPanel;
use d2r_ui::stash_search::Glow;
use d2r_ui::stash_tabs::{PERSONAL, SHARED, StashTabs};

/// Where a result lies.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Place {
    tab: usize,
    /// The page of the Shared tab, or the sub-page of a materials tab.
    page: usize,
    glow: Glow,
}

/// A name as the rows show it, and in lower case.
type Name = (String, String);

struct Page {
    items: Arc<Vec<ItemView>>,
    names: Vec<Name>,
}

impl Page {
    fn new(items: &Arc<Vec<ItemView>>) -> Self {
        Self { items: Arc::clone(items), names: items.iter().map(|item| name(&item.label)).collect() }
    }
}

#[derive(Default)]
pub(super) struct Finder {
    /// The personal page, then the shared ones.
    pages: Vec<Page>,
    bank: Option<Arc<SharedBank>>,
    asked: Option<(String, (usize, u16))>,
    results: Vec<Place>,
}

/// The top line of a label without its colours. Labels have their lines from the bottom to the top.
fn name(label: &str) -> Name {
    let shown = label.split('\n').map(|line| d2r_ui::stat_book::plain(line).trim().to_owned()).rfind(|line| !line.is_empty()).unwrap_or_default();
    let lower = shown.to_lowercase();
    (shown, lower)
}

/// The opacity of what does not match, and whether the rows grow upward from the box.
fn settings() -> (f32, bool) {
    let table = crate::native_profile::data_profile().settings().plugin("stash-search", "search");
    let get = |key: &str| table.and_then(|table| table.get(key));
    let opacity = get("dimOpacity").and_then(|v| v.as_float().or_else(|| v.as_integer().map(|v| v as f64)));
    (opacity.unwrap_or(0.3).clamp(0.05, 1.) as f32, get("dropdownOpensUpward").and_then(|v| v.as_bool()).unwrap_or(true))
}

impl Finder {
    /// Answers the text in the box, when it or the stash changed.
    pub(super) fn update(&mut self, snapshot: &Snapshot, panel: &mut StashPanel, rows: usize, label: impl Fn(&str) -> Option<String>) {
        let query = panel.search.query();
        if query.is_empty() {
            if self.asked.take().is_some() {
                self.results.clear();
                panel.search.show(Vec::new(), true, HashSet::new(), HashSet::new(), 1.);
            }
            return;
        }
        let view = (panel.tabs.tab(), panel.tabs.page());
        let personal = snapshot.stash.as_ref().map(|stash| &stash.items);
        let same_bank = match (&self.bank, &snapshot.shared_bank) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (a, b) => a.is_none() && b.is_none(),
        };
        let same_personal = matches!((self.pages.first(), personal), (Some(page), Some(items)) if Arc::ptr_eq(&page.items, items));
        if same_bank && same_personal && self.asked.as_ref().is_some_and(|(q, v)| *q == query && *v == view) {
            return;
        }
        let none = Arc::default();
        let shared = snapshot.shared_bank.iter().flat_map(|bank| bank.pages.iter().map(|page| &page.items));
        let sources = std::iter::once(personal.unwrap_or(&none)).chain(shared);
        let mut count = 0;
        for (index, items) in sources.enumerate() {
            match self.pages.get_mut(index) {
                Some(page) if Arc::ptr_eq(&page.items, items) => {}
                Some(page) => *page = Page::new(items),
                None => self.pages.push(Page::new(items)),
            }
            count = index + 1;
        }
        self.pages.truncate(count);
        self.bank.clone_from(&snapshot.shared_bank);

        let materials = snapshot.shared_bank.as_deref().map_or(&[][..], |bank| &bank.materials);
        let materials: Vec<(&str, Name)> = materials
            .iter()
            .filter(|&&(_, _, count)| count > 0)
            .map(|(code, ..)| (code.trim(), name(&label(code).unwrap_or_else(|| code.clone()))))
            .collect();
        let (results, names) = self.find(&query, rows, &materials, &panel.tabs);
        self.results = results;
        let (opacity, upward) = settings();
        let open = match view {
            (PERSONAL, _) => self.pages.first(),
            (SHARED, page) => self.pages.get(usize::from(page) + 1),
            _ => None,
        };
        let items = open.iter().flat_map(|page| page.items.iter().zip(&page.names));
        let faded_items = items.filter(|(_, (_, lower))| !lower.is_empty() && !lower.contains(&query)).map(|(item, _)| item.id).collect();
        let faded_slots = materials.iter().filter(|(_, (_, lower))| !lower.contains(&query)).map(|(code, _)| code.to_string()).collect();
        panel.search.show(names, upward, faded_items, faded_slots, opacity);
        self.asked = Some((query, view));
    }

    /// The first `rows` results: by tab, page and name.
    fn find(&self, query: &str, rows: usize, materials: &[(&str, Name)], tabs: &StashTabs) -> (Vec<Place>, Vec<String>) {
        let mut found = Vec::new();
        for (index, page) in self.pages.iter().enumerate() {
            let mut hits: Vec<_> = page.items.iter().zip(&page.names).filter(|(_, (_, lower))| lower.contains(query)).collect();
            hits.sort_by_key(|(item, (_, lower))| (lower.as_str(), item.id));
            let (tab, page) = if index == 0 { (PERSONAL, 0) } else { (SHARED, index - 1) };
            found.extend(hits.into_iter().map(|(item, (shown, _))| (Place { tab, page, glow: Glow::Item(item.id) }, shown.clone())));
            if found.len() >= rows {
                break;
            }
        }
        if found.len() < rows {
            let mut hits: Vec<_> = materials
                .iter()
                .filter(|(_, (_, lower))| lower.contains(query))
                .filter_map(|(code, name)| Some((tabs.slot_page(code)?, name, *code)))
                .collect();
            hits.sort_by_key(|&((tab, _), (_, lower), _)| (tab, lower.as_str()));
            found.extend(hits.into_iter().map(|((tab, page), (shown, _), code)| (Place { tab, page, glow: Glow::Slot(code.to_owned()) }, shown.clone())));
        }
        found.truncate(rows);
        found.into_iter().unzip()
    }

    /// Opens the page of a clicked row and lets the item glow there.
    pub(super) fn open(&self, row: usize, panel: &mut StashPanel) {
        let Some(place) = self.results.get(row) else { return };
        if !panel.tabs.select(place.tab) {
            return;
        }
        match place.tab {
            PERSONAL => {}
            SHARED => panel.tabs.set_page(place.page as u16),
            tab => panel.tabs.set_sub_page(tab, place.page),
        }
        panel.search.glow(place.glow.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::presentation::StashView;
    use d2r_ui::search_list::Key;
    use d2r_ui::stash_tabs::StashCaps;

    fn page(labels: &[(u32, &str)]) -> StashView {
        let items = labels.iter().map(|&(id, label)| ItemView {
            id,
            label: label.into(),
            size: [1, 1],
            location: crate::presentation::Location::Bag { column: 0, row: 0 },
            art: None,
            classic_art: None,
            usable: false,
            hover: Default::default(),
        }).collect();
        StashView { size: [10, 10], items: Arc::new(items), ..Default::default() }
    }

    #[test]
    fn a_thousand_tabs_are_searched_and_the_row_opens_its_page() {
        let mut pages: Vec<StashView> = (0..1000u32).map(|n| page(&[(100 + n, "Cap"), (5000 + n, "Long Sword")])).collect();
        pages[999] = page(&[(7, "Ring\n\u{ff}c4The Stone of \u{ff}c1Jordan"), (8, "Amulet")]);
        let mut snapshot = Snapshot::default();
        snapshot.stash = Some(Arc::new(page(&[(1, "Jordan's Cap"), (2, "Ring")])));
        snapshot.shared_bank = Some(Arc::new(SharedBank { pages, ..Default::default() }));
        let mut panel = StashPanel::default();
        panel.set_open(true);
        panel.tabs.set_caps(StashCaps { shared_pages: 1000, ..StashCaps::default() });
        let mut finder = Finder::default();
        panel.search.type_text("JORDAN ");
        finder.update(&snapshot, &mut panel, 8, |_| None);
        assert_eq!(panel.search.results(), ["Jordan's Cap", "The Stone of Jordan"]);
        assert_eq!((panel.search.item_opacity(1), panel.search.item_opacity(2)), (1., 0.3));

        finder.open(1, &mut panel);
        assert_eq!((panel.tabs.tab(), panel.tabs.page()), (SHARED, 999));
        finder.update(&snapshot, &mut panel, 8, |_| None);
        assert_eq!((panel.search.item_opacity(7), panel.search.item_opacity(8)), (1., 0.3), "the open page fades now");

        // Another tab changes: its new item is found, and the other pages keep their names.
        let kept = finder.pages[5].names.as_ptr();
        let bank = Arc::make_mut(snapshot.shared_bank.as_mut().unwrap());
        bank.pages[3] = page(&[(9, "Jordan's Shield")]);
        finder.update(&snapshot, &mut panel, 8, |_| None);
        assert_eq!(panel.search.results(), ["Jordan's Cap", "Jordan's Shield", "The Stone of Jordan"]);
        assert_eq!(finder.pages[5].names.as_ptr(), kept);

        panel.search.type_text("Cap");
        finder.update(&snapshot, &mut panel, 8, |_| None);
        assert_eq!(panel.search.results().len(), 8, "no more than the rows of the layout");

        // Without a text nothing fades.
        assert!(panel.search.key(&Key::SelectAll) && panel.search.key(&Key::Backspace));
        finder.update(&snapshot, &mut panel, 8, |_| None);
        assert_eq!((panel.search.results().len(), panel.search.item_opacity(8)), (0, 1.));
    }
}
