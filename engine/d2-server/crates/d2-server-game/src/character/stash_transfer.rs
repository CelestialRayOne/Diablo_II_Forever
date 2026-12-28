//! Sending everything from the backpack and the cube to the stash at once (ESR's Transfer to Stash).

use std::collections::BTreeMap;

use super::*;

/// Items that stay where they are: the two tomes and the cube itself.
const KEPT: [&[u8; 4]; 3] = [b"tbk ", b"ibk ", b"box "];

/// Where an item goes, addressed by where it lies.
pub(super) struct Trip {
    cube: bool,
    at: (u8, u8),
    /// `None` = its material stack.
    to: Option<(Tab, u8, u8)>,
}

/// The shared tabs the trips go to.
pub(super) fn pages(haul: &[Trip]) -> Vec<usize> {
    let shared = haul.iter().filter_map(|trip| if let Some((Tab::Shared(page), ..)) = trip.to { Some(usize::from(page)) } else { None });
    shared.collect::<BTreeSet<_>>().into_iter().collect()
}

/// Everything in the cube goes to `tab`, except what finds no room there or may not lie there.
pub(super) fn empty_cube(
    tables: &ItemTables,
    filters: &[named_tabs::ItemFilter],
    stash: &Stash,
    personal: (&[Record], (u8, u8)),
    cube: &[Record],
    tab: Tab,
) -> io::Result<Vec<Trip>> {
    let (items, bounds, filter) = match tab {
        Tab::Personal => (personal.0, personal.1, None),
        Tab::Shared(page) => match stash.pages.get(usize::from(page)) {
            Some(saved) if !saved.withdraw_only() => (&saved.items[..], shared_grid_bounds(tables), filters.get(usize::from(page))),
            _ => return Ok(Vec::new()),
        },
        _ => return Ok(Vec::new()),
    };
    let mut grid = Grid::load(tables, items, tab, bounds)?;
    let mut haul = Vec::new();
    for r in cube {
        let id = class(tables, r)?;
        let shared = matches!(tab, Tab::Shared(_));
        if (shared && tables.item(id).is_some_and(|row| row.quest())) || !filter.map_or(Ok(true), |filter| filter.permits_class(tables, id))? {
            continue;
        }
        if let Some((x, y)) = materials::free_cell(&mut grid, shape(tables, r)?, bounds) {
            haul.push(Trip { cube: true, at: position(r)?, to: Some((tab, x, y)) });
        }
    }
    Ok(haul)
}

/// Materials go to their stacks while those have room. With `everything` the others and what found no room there go to
/// the first shared tab that takes them.
pub(super) fn plan(
    tables: &ItemTables,
    filters: &[named_tabs::ItemFilter],
    stash: &Stash,
    [backpack, cube]: [Vec<Record>; 2],
    everything: bool,
) -> io::Result<Vec<Trip>> {
    let mut counts = BTreeMap::new();
    for r in &stash.materials.items {
        counts.insert(class(tables, r)?, stack_count(&r.item)?.unwrap_or(0));
    }
    let most = if stash.materials.withdraw_only() { 0 } else { material_limit(tables) };
    let shared = d2_save::stash::page_limit(stash.materials.version());
    let bounds = shared_grid_bounds(tables);
    let mut grids: Vec<Grid> = Vec::new();
    // Tabs without room for a size have none later either.
    let mut full: BTreeMap<(u8, u8), usize> = BTreeMap::new();
    let mut haul = Vec::new();
    for (from_cube, r) in backpack.iter().map(|r| (false, r)).chain(cube.iter().map(|r| (true, r))) {
        if KEPT.contains(&&item_code(&r.item)?) {
            continue;
        }
        let id = class(tables, r)?;
        let trip = |to| Ok::<_, io::Error>(Trip { cube: from_cube, at: position(r)?, to });
        if material(tables, r)?.is_some() {
            let count = counts.entry(id).or_insert(0);
            if *count < most {
                *count += 1;
                haul.push(trip(None)?);
                continue;
            }
        }
        if !everything || tables.item(id).is_some_and(|row| row.quest()) {
            continue;
        }
        let size = shape(tables, r)?;
        let first = *full.get(&size).unwrap_or(&0);
        let mut skipped = false;
        for page in first..shared {
            while grids.len() <= page {
                let index = grids.len();
                grids.push(match stash.pages.get(index) {
                    Some(tab) => Grid::load(tables, &tab.items, Tab::Shared(index as u16), bounds)?,
                    None => Grid::default(),
                });
            }
            let refused = stash.pages.get(page).is_some_and(|tab| tab.withdraw_only())
                || match filters.get(page) {
                    Some(filter) => !filter.permits_class(tables, id)?,
                    None => false,
                };
            if refused {
                skipped = true;
                continue;
            }
            if let Some((x, y)) = materials::free_cell(&mut grids[page], size, bounds) {
                haul.push(trip(Some((Tab::Shared(page as u16), x, y)))?);
                break;
            }
            if !skipped {
                full.insert(size, page + 1);
            }
        }
    }
    Ok(haul)
}

impl Draft {
    pub(super) fn carry_out(&mut self, tables: &ItemTables, haul: Vec<Trip>) -> io::Result<bool> {
        let moved = !haul.is_empty();
        for trip in haul {
            let items = if trip.cube { &mut self.cube } else { &mut self.backpack };
            let index = items.iter().position(|r| position(r).ok() == Some(trip.at)).ok_or_else(|| invalid("missing transfer item"))?;
            let mut r = items.remove(index);
            if let Some((tab, x, y)) = trip.to {
                place(&mut r, tab, x, y)?;
                self.items(tab).ok_or_else(|| invalid("missing shared tab"))?.push(r);
                continue;
            }
            let id = class(tables, &r)?;
            let stacks = &mut self.stash.materials.items;
            match stacks.iter_mut().find(|e| class(tables, e).ok() == Some(id)) {
                Some(stack) => {
                    let count = stack_count(&stack.item)?.unwrap_or(0) + 1;
                    set_stack_count(&mut stack.item, Some(count))?;
                }
                None => {
                    place(&mut r, Tab::Materials, 0, 0)?;
                    set_stack_count(&mut r.item, Some(1))?;
                    stacks.push(r);
                }
            }
        }
        Ok(moved)
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{fixtures, stored};
    use super::*;

    fn at(code: &[u8; 4], page: u8, x: u8, y: u8) -> Record {
        let mut r = stored(code, page, x);
        r.item.stored.as_mut().unwrap().y = y;
        r
    }

    fn send(tables: &ItemTables, draft: &mut Draft, everything: bool) -> (bool, Vec<usize>) {
        let haul = plan(tables, &[], &draft.stash, [draft.backpack.clone(), draft.cube.clone()], everything).unwrap();
        let pages = pages(&haul);
        (draft.carry_out(tables, haul).unwrap(), pages)
    }

    #[test]
    fn everything_goes_to_its_stack_or_the_first_shared_tab_with_room() {
        let tables = fixtures();
        let mut stash = Stash::empty();
        // The first tab has room for one cap, the second takes nothing, the third is empty.
        stash.pages[0].items = (0..25).filter(|i| *i != 24).map(|i| at(b"cap ", 5, i % 5 * 2, i / 5 * 2)).collect();
        stash.pages[1].items = (0..25).map(|i| at(b"cap ", 5, i % 5 * 2, i / 5 * 2)).collect();
        let mut draft = Draft {
            cube_bounds: (3, 4),
            backpack: vec![at(b"r01 ", 1, 0, 0), at(b"cap ", 1, 1, 0)],
            personal: vec![stored(b"cap ", 5, 0)],
            cube: vec![at(b"r01 ", 4, 0, 0), at(b"cap ", 4, 1, 0), at(b"axe ", 4, 0, 1)],
            backpack_bounds: (10, 4),
            personal_bounds: (10, 10),
            stash,
            local_moves: Vec::new(),
            belt: Vec::new(),
        };
        assert_eq!(send(&tables, &mut draft, false), (true, vec![]));
        assert_eq!(draft.stash.materials.projection().unwrap()[0].count, 2);
        assert_eq!((draft.backpack.len(), draft.cube.len()), (1, 2), "only the materials");
        assert_eq!(send(&tables, &mut draft, false), (false, vec![]));

        assert_eq!(send(&tables, &mut draft, true), (true, vec![0, 2]));
        assert!(draft.backpack.is_empty() && draft.cube.is_empty());
        assert_eq!(draft.stash.pages[0].items.last(), Some(&at(b"cap ", 5, 8, 8)));
        assert_eq!(draft.stash.pages[2].items, [at(b"cap ", 5, 0, 0), at(b"axe ", 5, 0, 2)], "leftmost column first");
        assert_eq!(draft.personal.len(), 1);
    }

    #[test]
    fn the_cube_empties_into_one_tab_and_what_finds_no_room_stays() {
        let tables = fixtures();
        let mut stash = Stash::empty();
        // Room for one cap.
        stash.pages[1].items = (0..24).map(|i| at(b"cap ", 5, i % 5 * 2, i / 5 * 2)).collect();
        let full = stash.pages[1].items.clone();
        let mut draft = Draft {
            cube_bounds: (3, 4),
            backpack: vec![at(b"cap ", 1, 1, 0)],
            personal: full,
            cube: vec![at(b"cap ", 4, 0, 0), at(b"cap ", 4, 0, 2)],
            backpack_bounds: (10, 4),
            personal_bounds: (10, 10),
            stash,
            local_moves: Vec::new(),
            belt: Vec::new(),
        };
        let empty = |draft: &mut Draft, tab| {
            let haul = empty_cube(&tables, &[], &draft.stash, (&draft.personal, draft.personal_bounds), &draft.cube, tab).unwrap();
            let pages = pages(&haul);
            (draft.carry_out(&tables, haul).unwrap(), pages, draft.cube.len())
        };
        assert_eq!(empty(&mut draft, Tab::Shared(1)), (true, vec![1], 1));
        assert_eq!(draft.stash.pages[1].items.last(), Some(&at(b"cap ", 5, 8, 8)));
        assert_eq!(empty(&mut draft, Tab::Shared(1)), (false, vec![], 1), "the tab is full");
        assert_eq!(empty(&mut draft, Tab::Personal), (true, vec![], 0));
        assert_eq!((draft.personal.len(), draft.backpack.len()), (25, 1), "the inventory keeps its items");
        let withdraw = draft.cube.is_empty() && empty(&mut draft, Tab::Materials) == (false, vec![], 0);
        assert!(withdraw);
    }

    #[test]
    fn a_full_stack_sends_its_material_to_the_shared_tabs() {
        let tables = fixtures();
        let mut full = stored(b"r01 ", 5, 0);
        set_stack_count(&mut full.item, Some(material_limit(&tables))).unwrap();
        let mut stash = Stash::empty();
        stash.materials.items.push(full);
        let bag = || [vec![stored(b"r01 ", 1, 3)], Vec::new()];
        assert!(plan(&tables, &[], &stash, bag(), false).unwrap().is_empty());
        assert_eq!(pages(&plan(&tables, &[], &stash, bag(), true).unwrap()), [0]);
    }

    #[test]
    fn tomes_and_the_cube_stay() {
        let mut tables = fixtures();
        for (class, code) in KEPT.into_iter().enumerate() {
            tables.items[class].0[0x80..0x84].copy_from_slice(code);
        }
        let bag = KEPT.iter().zip([0, 3, 6]).map(|(code, x)| stored(code, 1, x)).collect();
        assert!(plan(&tables, &[], &Stash::empty(), [bag, Vec::new()], true).unwrap().is_empty());
        let mut tables = fixtures();
        tables.items[1].0[0x12A] = 5;
        let quest = vec![stored(b"cap ", 1, 0)];
        assert!(plan(&tables, &[], &Stash::empty(), [quest, Vec::new()], true).unwrap().is_empty());
    }
}
