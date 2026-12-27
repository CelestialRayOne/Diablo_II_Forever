//! The map of a hero's own games. The game keeps the map of the difficulty played last; a player can also keep one map
//! for each difficulty, or get a new one each time. The maps are in a small file beside the save, so that a visit to
//! somebody else's game does not replace them. A save without that file gives the map in its own header.
use std::path::{Path, PathBuf};

use crate::open_game::sibling;
use d2r_ui::options::store::extras;

/// The maps a hero has.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Kept {
    /// One for each difficulty.
    maps: [Option<u32>; 3],
    last: Option<u8>,
}

impl Kept {
    fn file(save: &Path) -> PathBuf {
        sibling(save, "maps")
    }

    /// `last map0 map1 map2`, with `-` for none.
    fn parse(text: &str) -> Option<Self> {
        let mut words = text.split_whitespace().map(|w| if w == "-" { Some(None) } else { w.parse::<u32>().ok().map(Some) });
        let last = words.next()??.and_then(|d| u8::try_from(d).ok()).filter(|d| *d < 3);
        let maps = [words.next()??, words.next()??, words.next()??];
        words.next().is_none().then_some(Self { maps, last })
    }

    fn text(&self) -> String {
        let word = |v: Option<u32>| v.map_or("-".to_owned(), |v| v.to_string());
        let [a, b, c] = self.maps.map(word);
        format!("{} {a} {b} {c}\n", word(self.last.map(u32::from)))
    }

    fn of_header(bytes: &[u8]) -> Option<Self> {
        use d2_save::layout::d2r_head::{D2rHead, Params, Reader};
        let header = D2rHead::read(&mut Reader::new(bytes), &Params::default()).ok()?.header;
        let last = header.town.iter().position(|town| town & 0x80 != 0).filter(|d| *d < 3)?;
        let mut kept = Self { last: Some(last as u8), ..Self::default() };
        kept.maps[last] = Some(header.map_seed).filter(|&seed| usable(seed));
        Some(kept)
    }
}

/// The server takes every number but the last; a new hero's header has 0.
fn usable(seed: u32) -> bool {
    seed != 0 && seed != u32::MAX
}

fn choose(mode: &str, kept: Kept, difficulty: u8, new: u32) -> u32 {
    let old = kept.maps[usize::from(difficulty.min(2))];
    match mode {
        "each" => old,
        "last" => old.filter(|_| kept.last == Some(difficulty)),
        _ => None,
    }
    .unwrap_or(new)
}

/// The map the player asked for in the next own game (`seed` in the console).
#[cfg(not(test))]
static ASKED: std::sync::Mutex<Option<u32>> = std::sync::Mutex::new(None);
// Tests run beside each other.
#[cfg(test)]
thread_local!(static ASKED_HERE: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) });

fn swap_asked(map: Option<u32>) -> Option<u32> {
    #[cfg(not(test))]
    return std::mem::replace(&mut ASKED.lock().unwrap_or_else(|e| e.into_inner()), map);
    #[cfg(test)]
    ASKED_HERE.replace(map)
}

/// False: no map has this number.
pub fn ask(seed: u32) -> bool {
    let known = usable(seed);
    if known {
        swap_asked(Some(seed));
    }
    known
}

/// The map of the hero's next own game in `difficulty`. None: the server picks a new one.
pub fn of_next_game(save: &Path, bytes: &[u8], difficulty: u8) -> Option<u32> {
    let mode = extras::word(extras::ids::MAPS);
    if let Some(map) = swap_asked(None) {
        // A player who gets a new map each time does not keep this one either.
        return Some(if mode == "new" { map } else { keep(save, bytes, difficulty, |_| map) });
    }
    if mode == "new" {
        return None;
    }
    Some(next(&mode, save, bytes, difficulty))
}

fn next(mode: &str, save: &Path, bytes: &[u8], difficulty: u8) -> u32 {
    let new = d2_bnet::session::random_u32();
    keep(save, bytes, difficulty, |kept| choose(mode, kept, difficulty, if usable(new) { new } else { 1 }))
}

fn keep(save: &Path, bytes: &[u8], difficulty: u8, map: impl FnOnce(Kept) -> u32) -> u32 {
    let file = Kept::file(save);
    let written = std::fs::read_to_string(&file).ok().and_then(|text| Kept::parse(&text));
    let mut kept = written.or_else(|| Kept::of_header(bytes)).unwrap_or_default();
    let map = map(kept);
    kept.maps[usize::from(difficulty.min(2))] = Some(map);
    kept.last = Some(difficulty.min(2));
    if written != Some(kept) && let Err(e) = std::fs::write(&file, kept.text()) {
        crate::notices::tell(crate::notices::Level::Warning, format!("The map was not kept in {}: {e}", file.display()));
    }
    map
}

/// The maps go with their hero.
pub fn forget(save: &Path) {
    let _ = std::fs::remove_file(Kept::file(save));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hero_keeps_the_maps_the_player_asked_for() {
        let dir = std::env::temp_dir().join(format!("d2r-maps-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let save = dir.join("Hero.d2s");
        let play = |mode: &str, difficulty| next(mode, &save, b"no save", difficulty);
        let normal = play("last", 0);
        assert_eq!(play("last", 0), normal);
        // Another difficulty is another map, and the first one is gone.
        let hell = play("last", 2);
        assert_ne!(hell, normal);
        assert_ne!(play("last", 0), normal);
        // With one map each, both stay.
        let normal = play("each", 0);
        assert_eq!((play("each", 2), play("each", 0), play("each", 2)), (hell, normal, hell));
        // A map the player asks for is the next one, and only the next with new maps each time.
        assert!(!ask(0) && !ask(u32::MAX) && ask(77));
        assert_eq!(of_next_game(&save, b"no save", 0), Some(77));
        assert_eq!(swap_asked(None), None);
        forget(&save);
        assert_ne!(play("each", 0), normal);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_map_file_reads_back_and_refuses_anything_else() {
        let kept = Kept { maps: [Some(7), None, Some(4_294_967_294)], last: Some(2) };
        assert_eq!(Kept::parse(&kept.text()), Some(kept));
        for bad in ["", "0 1 2", "0 1 2 x", "0 1 2 3 4"] {
            assert_eq!(Kept::parse(bad), None, "{bad}");
        }
    }
}
