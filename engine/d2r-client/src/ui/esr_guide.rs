//! ESR's guide and its cube recipes as two reference panels. The player's own ESR files hold the text; without them the
//! panels are not there. Nothing is loaded from the web.

use std::path::{Path, PathBuf};

use d2_mod::data_patch::{KeybindDecl, ReferencePanelDecl};

use super::ref_panel_host::Toggle;

/// Where ESR's package keeps the files.
const FOLDER: &str = "d2rloader/plugins/esr-wiki-overlay";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Guide {
    World,
    Recipes,
}

impl Guide {
    pub const ALL: [Self; 2] = [Self::World, Self::Recipes];

    /// Also the word that opens it in the console, and with a slash in the chat.
    pub fn id(self) -> &'static str {
        match self {
            Self::World => "wiki",
            Self::Recipes => "recipes",
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::World => "Guide to Eastern Sun Resurrected",
            Self::Recipes => "Cube Recipes",
        }
    }

    fn file(self) -> &'static str {
        match self {
            Self::World => "wiki-data.txt",
            Self::Recipes => "cube-wiki-data.txt",
        }
    }

    /// Opens or closes it, and says why it cannot.
    pub fn toggle(self) -> Option<String> {
        let id = format!("{}/{}", super::esr_keys::PACKAGE, self.id());
        match crate::mods::with_reference_panels(|host| host.toggle_by_id(&id)) {
            Toggle::Opened | Toggle::Closed | Toggle::Loading => None,
            Toggle::Failed(why) => Some(format!("{} could not be read: {why}.", self.title())),
            Toggle::Unknown => Some(format!("{} is not here: the installed ESR has no {FOLDER}/{}.", self.title(), self.file())),
        }
    }
}

/// Their rows in Controls, Mods. As in ESR they have no key of their own.
pub fn rows() -> impl Iterator<Item = KeybindDecl> {
    Guide::ALL.into_iter().map(|guide| KeybindDecl {
        id: guide.id().into(),
        label: format!("Open {}", guide.title()),
        default: None,
        secondary_default: None,
    })
}

pub fn held(keys: &super::mod_keys::ModKeys) -> [bool; 2] {
    Guide::ALL.map(|guide| keys.is_held(super::esr_keys::PACKAGE, guide.id()))
}

/// The panels, and the folder their files are in: the package's own copy, else the ESR installed in the game's folder.
pub fn panels(package: &Path, game: &Path) -> Option<(PathBuf, Vec<ReferencePanelDecl>)> {
    let installed = ["Mods", "mods"].into_iter().filter_map(|mods| std::fs::read_dir(game.join(mods)).ok()).flatten();
    let folder = std::iter::once(package.to_path_buf())
        .chain(installed.flatten().map(|entry| entry.path()))
        .map(|root| root.join(FOLDER))
        .find(|folder| Guide::ALL.iter().any(|guide| folder.join(guide.file()).is_file()))?;
    let there = Guide::ALL.into_iter().filter(|guide| folder.join(guide.file()).is_file());
    let decls = there.map(|guide| ReferencePanelDecl { id: guide.id().into(), title: guide.title().into(), file: guide.file().into(), key: None }).collect();
    Some((folder, decls))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_package_comes_before_the_installed_game() {
        let root = std::env::temp_dir().join(format!("d2r_client_esr_guide_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (package, game) = (root.join("package"), root.join("game"));
        std::fs::create_dir_all(&package).unwrap();
        assert_eq!(panels(&package, &game), None);
        let put = |mod_root: PathBuf, file: &str| {
            std::fs::create_dir_all(mod_root.join(FOLDER)).unwrap();
            std::fs::write(mod_root.join(FOLDER).join(file), "").unwrap();
            mod_root.join(FOLDER)
        };
        std::fs::create_dir_all(game.join("Mods/Another")).unwrap();
        let installed = put(game.join("Mods/Any Name"), "cube-wiki-data.txt");
        let ids = |found: Option<(PathBuf, Vec<ReferencePanelDecl>)>| found.map(|(folder, decls)| (folder, decls.into_iter().map(|d| d.id).collect::<Vec<_>>())).unwrap();
        assert_eq!(ids(panels(&package, &game)), (installed, vec!["recipes".to_owned()]), "only the file that is there");
        let own = put(package.clone(), "wiki-data.txt");
        assert_eq!(ids(panels(&package, &game)), (own, vec!["wiki".to_owned()]));
        let _ = std::fs::remove_dir_all(root);
    }
}
