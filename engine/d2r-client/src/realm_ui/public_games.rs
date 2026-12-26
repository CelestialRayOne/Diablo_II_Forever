//! The public games of the player's game list, opened from the join panel of the TCP/IP game.
use d2_mod::game_list::{Filter, Listed};
use d2r_ui::frontend::game_browser::{BrowserEvent, GameBrowser, GameRow};
use d2r_ui::frontend::text_input::TextKey;
use d2r_ui::ui::Ui;

use crate::own_games::{game_list::Search, origin};

/// The hero that wants to join.
#[derive(Clone, Copy, Debug)]
pub(super) struct Hero {
    pub level: u8,
    pub hardcore: bool,
}

pub(super) struct PublicGames {
    browser: GameBrowser,
    search: Option<Search>,
    hero: Hero,
    mod_name: String,
}

/// What the player decided.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Decision {
    /// Join the game at this address; `locked`: it wants a password first.
    Join { address: String, locked: bool },
    Close,
}

/// Why the hero cannot join, as far as the list tells.
fn against(one: &Listed, hero: Hero, mod_name: &str) -> String {
    let game = &one.game;
    if !game.mod_name.eq_ignore_ascii_case(mod_name) {
        "This game runs another mod than yours. Both need the same.".into()
    } else if game.hardcore != hero.hardcore {
        format!("This game is for {} heroes.", if game.hardcore { "hardcore" } else { "softcore" })
    } else if !game.takes(hero.level) {
        let (low, high) = (game.level.saturating_sub(game.levels_apart).max(1), game.level.saturating_add(game.levels_apart));
        format!("Your hero has level {}, and this game takes levels {low} to {high}.", hero.level)
    } else if game.players >= game.seats {
        "This game is full.".into()
    } else {
        String::new()
    }
}

fn row(one: Listed, hero: Hero, mod_name: &str) -> GameRow {
    let against = against(&one, hero, mod_name);
    let Listed { address, minutes, game } = one;
    GameRow {
        address: address.to_string(), host: game.host, level: game.level, description: game.description, mod_name: game.mod_name,
        version: game.version, difficulty: game.difficulty, hardcore: game.hardcore, locked: game.locked, levels_apart: game.levels_apart,
        players: game.players, seats: game.seats, minutes, against,
    }
}

impl PublicGames {
    pub fn open(server: &str, hero: Hero) -> Self {
        let mut games = Self { browser: GameBrowser::new(server), search: None, hero, mod_name: origin::playing().0 };
        games.look();
        games
    }

    /// Asks the list with what the player chose.
    fn look(&mut self) {
        let server = self.browser.server();
        if server.is_empty() {
            self.browser.note = "Type the address of a game list. Nothing is asked without one.".into();
            return;
        }
        let chosen = self.browser.filters;
        let filter = Filter {
            text: self.browser.text().to_owned(),
            mod_name: chosen.same_mod.then(|| self.mod_name.clone()),
            difficulty: chosen.difficulty,
            hardcore: Some(self.hero.hardcore),
            free: chosen.free,
            open: chosen.open,
            level: if chosen.my_level { self.hero.level } else { 0 },
        };
        self.browser.note = "Reading the list.".into();
        // An earlier question still under way is forgotten.
        self.search = Some(Search::start(server, filter));
    }

    /// The address to keep for the next time.
    pub fn server(&self) -> String {
        self.browser.server()
    }

    pub fn draw(&mut self, ui: &mut Ui<'_>, keys: &[TextKey]) -> Option<Decision> {
        if let Some(found) = self.search.as_ref().and_then(Search::take) {
            self.search = None;
            match found {
                Ok((games, total)) => {
                    let shown = games.len();
                    let rows = games.into_iter().map(|one| row(one, self.hero, &self.mod_name)).collect();
                    let note = match (shown, total as usize) {
                        (0, _) => "No game fits.".into(),
                        (1, 1) => "1 game".into(),
                        (shown, total) if total > shown => format!("{shown} of {total} games. A filter shows the others."),
                        (shown, _) => format!("{shown} games"),
                    };
                    self.browser.show(rows, note);
                }
                Err(why) => self.browser.show(Vec::new(), why),
            }
        }
        match self.browser.draw(ui, keys)? {
            BrowserEvent::Search => {
                self.look();
                None
            }
            BrowserEvent::Join(row) => Some(Decision::Join { address: row.address, locked: row.locked }),
            BrowserEvent::Close => Some(Decision::Close),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use d2_mod::game_list::Game;

    #[test]
    fn a_game_the_hero_cannot_join_says_why() {
        let game = Game { host: "Aria".into(), level: 40, levels_apart: 10, mod_name: "ESR".into(), players: 1, seats: 8, ..Game::default() };
        let hero = Hero { level: 45, hardcore: false };
        let why = |game: Game, hero| against(&Listed { address: "192.0.2.1:4000".parse().unwrap(), minutes: 0, game }, hero, "esr");
        assert_eq!(why(game.clone(), hero), "");
        assert!(why(game.clone(), Hero { level: 80, ..hero }).ends_with("takes levels 30 to 50."));
        assert!(why(game.clone(), Hero { hardcore: true, ..hero }).contains("softcore"));
        assert!(why(Game { mod_name: "Other".into(), ..game.clone() }, hero).contains("another mod"));
        assert!(why(Game { players: 8, ..game }, hero).contains("full"));
    }
}
