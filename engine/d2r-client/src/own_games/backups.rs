//! Copies of a hero and of the shared stash, one for each play session, in the folder `backups` beside the saves.
//! A session that changed nothing makes no new copy.
use std::io;
use std::path::{Path, PathBuf};

use d2r_ui::notice_center::{SavedCopy, SavedFile};

use crate::diag::breadcrumbs::{format_utc_compact, utc_now};
use crate::notices::{Level, tell};

const FOLDER: &str = "backups";

/// The folder with the copies of the save file `save`.
fn folder(save: &Path) -> Option<PathBuf> {
    Some(save.parent()?.join(FOLDER).join(save.file_name()?))
}

/// The copies of `save`, the oldest first. Their names are the times they were made (UTC).
pub fn list(save: &Path) -> Vec<PathBuf> {
    let Some(entries) = folder(save).and_then(|dir| std::fs::read_dir(dir).ok()) else { return Vec::new() };
    let mut copies: Vec<PathBuf> = entries
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .map(|e| e.path())
        .filter(|p| p.extension() == save.extension())
        .collect();
    copies.sort();
    copies
}

/// Copies `save` as it is now and drops the oldest copies above `keep`. A missing file has nothing to copy.
pub fn keep(save: &Path, keep: usize) -> io::Result<()> {
    if keep == 0 {
        return Ok(());
    }
    let now = match std::fs::read(save) {
        Ok(now) => now,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    let mut copies = list(save);
    if copies.last().is_none_or(|last| std::fs::read(last).ok().as_deref() != Some(&now)) {
        let dir = folder(save).ok_or(io::ErrorKind::InvalidInput)?;
        std::fs::create_dir_all(&dir)?;
        let copy = free_name(&dir, save);
        // A copy that was cut short must not look like a whole one.
        let part = dir.join("part");
        std::fs::write(&part, &now)?;
        std::fs::rename(&part, &copy)?;
        copies.push(copy);
    }
    for old in &copies[..copies.len().saturating_sub(keep)] {
        std::fs::remove_file(old)?;
    }
    Ok(())
}

/// The time, and a number behind the copies of the same second: a name that was dropped must not come back, because
/// the names give the order.
fn free_name(dir: &Path, save: &Path) -> PathBuf {
    let stamp = format_utc_compact(utc_now());
    let ext = save.extension().unwrap_or_default().to_string_lossy();
    let name = |n: u32| dir.join(if n == 0 { format!("{stamp}.{ext}") } else { format!("{stamp}_{n:03}.{ext}") });
    let last = list(save)
        .iter()
        .filter_map(|p| Some(p.file_stem()?.to_str()?.strip_prefix(&stamp)?.trim_start_matches('_').parse().unwrap_or(0)))
        .max();
    name(last.map_or(0, |n: u32| n + 1))
}

fn find(save: &Path, copy: &str) -> io::Result<PathBuf> {
    list(save)
        .into_iter()
        .find(|p| p.file_stem().is_some_and(|s| s == copy) || p.file_name().is_some_and(|n| n == copy))
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("there is no copy {copy}")))
}

pub fn delete(save: &Path, copy: &str) -> io::Result<()> {
    std::fs::remove_file(find(save, copy)?)
}

/// The saves in `folders` that have copies, also those that are gone themselves.
fn with_copies(folders: &[PathBuf]) -> Vec<PathBuf> {
    let mut saves: Vec<PathBuf> = folders
        .iter()
        .filter_map(|dir| Some((dir, std::fs::read_dir(dir.join(FOLDER)).ok()?)))
        .flat_map(|(dir, entries)| entries.flatten().map(move |e| dir.join(e.file_name())))
        .filter(|save| !list(save).is_empty())
        .collect();
    saves.sort_by_key(|save| (save.file_name().map(|name| name.to_ascii_lowercase()), save.clone()));
    // Two of the folders can be the same one.
    saves.dedup();
    saves
}

/// The copies as the window shows them.
#[derive(Default)]
pub struct Shelf {
    saves: Vec<PathBuf>,
    shown: Vec<SavedFile>,
    read: bool,
}

impl Shelf {
    /// Reads the folders when the page opens and after a change, not for every picture.
    pub fn look(&mut self, open: bool, folders: impl FnOnce() -> Vec<PathBuf>) {
        if open && !self.read {
            self.read_from(&folders());
        }
        self.read = open;
    }

    fn read_from(&mut self, folders: &[PathBuf]) {
        self.saves = with_copies(folders);
        let copy = |path: PathBuf| {
            let age = path.metadata().and_then(|m| m.modified()).ok().and_then(|at| at.elapsed().ok());
            SavedCopy { name: path.file_stem().unwrap_or_default().to_string_lossy().into(), seconds_ago: age.map_or(0, |a| a.as_secs()) }
        };
        self.shown = self
            .saves
            .iter()
            .map(|save| SavedFile { name: save.file_name().unwrap_or_default().to_string_lossy().into(), copies: list(save).into_iter().rev().map(copy).collect() })
            .collect();
    }

    pub fn shown(&self) -> &[SavedFile] {
        &self.shown
    }

    fn save(&self, file: &str) -> Option<&Path> {
        self.saves.iter().find(|save| save.file_name().is_some_and(|name| name == file)).map(PathBuf::as_path)
    }

    pub fn restore(&mut self, file: &str, copy: &str) {
        self.read = false;
        let Some(save) = self.save(file) else { return };
        match restore(save, copy) {
            Ok(()) => tell(Level::Info, format!("{file} is again as it was at {copy}. What it replaced is the newest copy.")),
            Err(e) => tell(Level::Error, format!("{file} was not put back: {e}")),
        }
    }

    pub fn delete(&mut self, file: &str, copy: &str) {
        self.read = false;
        let Some(save) = self.save(file) else { return };
        if let Err(e) = delete(save, copy) {
            tell(Level::Error, format!("The copy {copy} of {file} was not deleted: {e}"));
        }
    }
}

/// Puts the copy `copy` (its name, without the folder) back in the place of `save`. What was there becomes a copy itself.
pub fn restore(save: &Path, copy: &str) -> io::Result<()> {
    let bytes = std::fs::read(find(save, copy)?)?;
    keep(save, usize::MAX)?;
    let part = crate::open_game::sibling(save, "restore");
    std::fs::write(&part, bytes)?;
    std::fs::rename(&part, save)
}

/// Before a game: copies of the hero and of the stash it shares. A copy that fails does not stop the game.
pub fn before_game(save: &Path, stash: Option<&Path>) {
    use d2r_ui::options::store::{self, extras};
    let count = store::get_i64(extras::ids::BACKUPS).unwrap_or(10).clamp(0, extras::BACKUPS_MAX) as usize;
    for file in std::iter::once(save).chain(stash) {
        if let Err(e) = keep(file, count) {
            tell(Level::Error, format!("No backup copy of {}: {e}", file.display()));
        }
    }
}

/// `d2r-client backups <save file> [restore|delete <copy>]`: shows the copies of a save, puts one back or deletes it.
pub fn command(args: &[String]) -> Result<(), String> {
    const USAGE: &str = "d2r-client backups <save file> [restore|delete <copy>]";
    let (save, rest) = args.split_first().ok_or(USAGE)?;
    let save = Path::new(save);
    match rest {
        [] => {
            for copy in list(save) {
                println!("{}", copy.file_stem().unwrap_or_default().to_string_lossy());
            }
            Ok(())
        }
        [verb, copy] if verb == "restore" => restore(save, copy).map_err(|e| format!("Nothing was put back: {e}")),
        [verb, copy] if verb == "delete" => delete(save, copy).map_err(|e| format!("Nothing was deleted: {e}")),
        _ => Err(USAGE.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sessions_are_kept_up_to_the_limit_and_one_can_be_put_back() {
        let dir = std::env::temp_dir().join(format!("d2r-backups-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let save = dir.join("Hero.d2s");
        keep(&save, 3).unwrap();
        assert!(list(&save).is_empty(), "no save, no copy");
        for session in 0..5 {
            std::fs::write(&save, format!("session {session}")).unwrap();
            keep(&save, 3).unwrap();
            // Nothing changed since: no second copy.
            keep(&save, 3).unwrap();
        }
        let copies = list(&save);
        let texts: Vec<_> = copies.iter().map(|p| std::fs::read_to_string(p).unwrap()).collect();
        assert_eq!(texts, ["session 2", "session 3", "session 4"]);
        std::fs::write(&save, "session 5").unwrap();
        let oldest = copies[0].file_stem().unwrap().to_str().unwrap();
        restore(&save, oldest).unwrap();
        assert_eq!(std::fs::read_to_string(&save).unwrap(), "session 2");
        // The replaced save is not lost.
        assert_eq!(std::fs::read_to_string(list(&save).last().unwrap()).unwrap(), "session 5");
        assert!(restore(&save, "../Hero").is_err());
        // 0 makes no copies and keeps the old ones.
        std::fs::write(&save, "session 6").unwrap();
        keep(&save, 0).unwrap();
        assert_eq!(list(&save).len(), 4);
        // The copies outlive the hero, and one of them brings it back.
        std::fs::remove_file(&save).unwrap();
        let mut shelf = Shelf::default();
        shelf.read_from(std::slice::from_ref(&dir));
        let [file] = shelf.shown() else { panic!("{:?}", shelf.shown()) };
        let (name, newest) = (file.name.clone(), file.copies[0].name.clone());
        shelf.restore(&name, &newest);
        assert_eq!(std::fs::read_to_string(&save).unwrap(), "session 5");
        shelf.delete(&name, &newest);
        assert_eq!(list(&save).len(), 3);
        assert!(delete(&save, &newest).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
