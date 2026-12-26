//! One line per file the game reads, for the kinds of files a mod's settings name.

use std::sync::atomic::{AtomicU8, Ordering};

/// The kinds of files that get a line. `all` covers the rest too.
#[derive(Clone, Copy, Debug, Default)]
pub struct Kinds {
    pub all: bool,
    pub json: bool,
    pub panels: bool,
    pub fonts: bool,
    pub sprites: bool,
    pub models: bool,
}

static WANTED: AtomicU8 = AtomicU8::new(0);

pub fn set(kinds: Kinds) {
    let Kinds { all, json, panels, fonts, sprites, models } = kinds;
    let bits = [all, json, panels, fonts, sprites, models].iter().rev().fold(0, |bits, &on| bits << 1 | u8::from(on));
    WANTED.store(bits, Ordering::Relaxed);
}

/// The bits that ask for the file `rel`.
fn kinds_of(rel: &str) -> u8 {
    let rel = rel.replace('\\', "/").to_ascii_lowercase();
    let kind = match rel.rsplit('.').next() {
        Some("json") if rel.contains("/layouts/") => 0b110,
        Some("json") => 0b10,
        Some("ttf" | "otf") => 0b1000,
        Some("sprite") => 0b1_0000,
        Some("model") => 0b10_0000,
        _ => 0,
    };
    kind | 1
}

/// Reports a read of `rel`. `by`: the mod whose file replaces the game's.
pub(crate) fn note(rel: &str, by: Option<&str>, size: Result<usize, &std::io::Error>) {
    let wanted = WANTED.load(Ordering::Relaxed);
    if wanted == 0 || wanted & kinds_of(rel) == 0 {
        return;
    }
    match size {
        Ok(size) => eprintln!("file read: {rel}, {size} bytes from {}", by.unwrap_or("the game")),
        Err(e) => eprintln!("file read: {rel} failed: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_belongs_to_the_switches_of_its_kind() {
        for (rel, kinds) in [
            ("data/global/ui/layouts/pausemenuhd.json", 0b111),
            ("data\\local\\lng\\strings\\skills.JSON", 0b11),
            ("data/hd/ui/fonts/exocet.ttf", 0b1001),
            ("data/hd/global/ui/panel/a.sprite", 0b1_0001),
            ("data/hd/character/a.model", 0b10_0001),
            ("data/global/excel/skills.txt", 1),
        ] {
            assert_eq!(kinds_of(rel), kinds, "{rel}");
        }
    }
}
