//! What hosts, players and the game list of a gateway say to each other: one line of JSON each way, then the
//! connection ends. Everything here may come from a stranger, so sizes are limited and texts are cleaned on both sides.
use std::io::{self, Read};
use std::net::SocketAddrV4;

use serde::{Deserialize, Serialize};

pub const DEFAULT_PORT: u16 = 6114;
/// The longest question, in bytes.
pub const ASK_MAX: usize = 4096;
/// The longest answer: a full list.
pub const ANSWER_MAX: usize = 4 << 20;
/// The most games one answer lists.
pub const LIST_MAX: usize = 4096;
/// A host repeats its offer this often; without it the game leaves the list after [`EXPIRY_S`].
pub const REPEAT_S: u64 = 60;
pub const EXPIRY_S: u64 = 150;

/// What a host says about its game. The address is not part of it: the list takes it from the connection.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Game {
    /// The hero of the host.
    pub host: String,
    pub level: u8,
    pub description: String,
    /// The mod and the version of the game: both sides need the same.
    pub mod_name: String,
    pub version: String,
    /// 0 to 2.
    pub difficulty: u8,
    pub hardcore: bool,
    pub locked: bool,
    /// 0: any level.
    pub levels_apart: u8,
    pub players: u8,
    pub seats: u8,
}

/// One line of the list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Listed {
    pub address: SocketAddrV4,
    /// How long the game has been listed.
    pub minutes: u32,
    #[serde(flatten)]
    pub game: Game,
}

/// Which games a player wants to see.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Filter {
    /// Part of the host's name, the description or the mod.
    pub text: String,
    /// Only this mod.
    pub mod_name: Option<String>,
    pub difficulty: Option<u8>,
    pub hardcore: Option<bool>,
    /// Only games with a free seat.
    pub free: bool,
    /// Only games without a password.
    pub open: bool,
    /// Only games that take a hero of this level. 0: all.
    pub level: u8,
}

/// The right to change or remove a listed game.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ticket {
    pub id: u64,
    pub key: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "ask", rename_all = "kebab-case")]
pub enum Ask {
    /// Try to reach the asker's own address at this port.
    Reach { port: u16 },
    /// List the game at this port of the asker's address, or renew it.
    Offer { port: u16, game: Game, ticket: Option<Ticket> },
    Withdraw { ticket: Ticket },
    List { filter: Filter },
}

/// How the attempt to reach a host went.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Reach {
    Reached,
    /// Something answered that nothing listens there.
    Refused,
    /// No answer at all.
    Silent,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "answer", rename_all = "kebab-case")]
pub enum Answer {
    /// The address the list sees the asker at.
    Reach { reach: Reach, address: SocketAddrV4 },
    Offered { ticket: Ticket, address: SocketAddrV4 },
    Withdrawn,
    /// `total`: how many fit the filter, more than `games` holds when the list is cut.
    Games { games: Vec<Listed>, total: u32 },
    Refused { why: String },
}

/// `text` without anything that could change how a list looks: control characters, colour codes of the game, marks
/// that turn the reading direction and runs of spaces; at most `max` characters.
pub fn clean(text: &str, max: usize) -> String {
    let mut out = String::new();
    let mut chars = text.chars();
    let mut left = max;
    while let Some(c) = chars.next().filter(|_| left > 0) {
        match c {
            '\u{ff}' => {
                // The colour code: a c and the colour follow.
                chars.next();
                chars.next();
                continue;
            }
            '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}' => continue,
            c if c.is_control() || c.is_whitespace() => {
                if out.is_empty() || out.ends_with(' ') {
                    continue;
                }
                out.push(' ');
            }
            c => out.push(c),
        }
        left -= 1;
    }
    out.truncate(out.trim_end().len());
    out
}

impl Game {
    /// The game with limited texts and sane numbers. Err: what is missing.
    pub fn checked(self) -> Result<Self, &'static str> {
        let game = Self {
            host: clean(&self.host, 24),
            description: clean(&self.description, 60),
            mod_name: clean(&self.mod_name, 40),
            version: clean(&self.version, 24),
            seats: self.seats.max(1),
            ..self
        };
        if game.host.is_empty() {
            Err("the game has no host")
        } else if game.difficulty > 2 || game.players > game.seats {
            Err("the numbers of the game make no sense")
        } else {
            Ok(game)
        }
    }

    pub fn takes(&self, level: u8) -> bool {
        self.levels_apart == 0 || self.level == 0 || level == 0 || self.level.abs_diff(level) <= self.levels_apart
    }
}

impl Filter {
    pub fn checked(self) -> Self {
        Self { text: clean(&self.text, 40).to_lowercase(), mod_name: self.mod_name.map(|name| clean(&name, 40)), ..self }
    }

    /// `self` is [`Filter::checked`].
    pub fn fits(&self, game: &Game) -> bool {
        let named = || [&game.host, &game.description, &game.mod_name].iter().any(|text| text.to_lowercase().contains(&self.text));
        self.difficulty.is_none_or(|d| d == game.difficulty)
            && self.hardcore.is_none_or(|h| h == game.hardcore)
            && !(self.free && game.players >= game.seats)
            && !(self.open && game.locked)
            && self.mod_name.as_ref().is_none_or(|name| name.eq_ignore_ascii_case(&game.mod_name))
            && game.takes(self.level)
            && (self.text.is_empty() || named())
    }
}

/// Reads one line of at most `max` bytes. The caller limits the time through the timeouts of the stream and `go_on`,
/// asked between two parts, so that nobody can hold a connection open with single bytes.
pub fn read_line(stream: &mut impl Read, max: usize, go_on: impl Fn() -> bool) -> io::Result<String> {
    let mut line = Vec::new();
    let mut part = [0; 8192];
    loop {
        if !go_on() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        let n = stream.read(&mut part)?;
        let end = part[..n].iter().position(|&b| b == b'\n');
        line.extend_from_slice(&part[..end.unwrap_or(n)]);
        if line.len() > max {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "the line is too long"));
        }
        if end.is_some() {
            return String::from_utf8(line).map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "the line is not text"));
        }
        if n == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game() -> Game {
        Game { host: "Aria".into(), level: 40, mod_name: "Eastern Sun".into(), players: 1, seats: 8, ..Game::default() }
    }

    #[test]
    fn texts_of_strangers_are_cleaned_and_cut() {
        assert_eq!(clean("  \u{ff}c1Red\u{202e} \t\n sun\u{7} ", 60), "Red sun");
        assert_eq!(clean(&"é".repeat(100), 24).chars().count(), 24);
        assert_eq!(clean("\u{ff}", 5), "");
        let long = Game { description: "x".repeat(9000), ..game() }.checked().unwrap();
        assert_eq!(long.description.len(), 60);
        assert!(Game { host: "\u{ff}c1".into(), ..game() }.checked().is_err());
        assert!(Game { players: 9, ..game() }.checked().is_err());
        assert!(Game { difficulty: 3, ..game() }.checked().is_err());
    }

    #[test]
    fn a_filter_keeps_the_games_that_fit() {
        let fits = |filter: Filter, game: &Game| filter.checked().fits(game);
        let (open, full) = (game(), Game { players: 8, locked: true, levels_apart: 5, difficulty: 2, ..game() });
        assert!(fits(Filter::default(), &full));
        assert!(fits(Filter { text: " SUN ".into(), ..Filter::default() }, &open));
        assert!(!fits(Filter { text: "moon".into(), ..Filter::default() }, &open));
        assert!(!fits(Filter { free: true, ..Filter::default() }, &full) && fits(Filter { free: true, ..Filter::default() }, &open));
        assert!(!fits(Filter { open: true, ..Filter::default() }, &full));
        assert!(!fits(Filter { difficulty: Some(0), ..Filter::default() }, &full));
        assert!(!fits(Filter { level: 46, ..Filter::default() }, &full) && fits(Filter { level: 45, ..Filter::default() }, &full));
        assert!(!fits(Filter { mod_name: Some("Other".into()), ..Filter::default() }, &open));
    }

    #[test]
    fn a_line_has_an_end_a_size_and_a_time() {
        let read = |text: &str, max| read_line(&mut text.as_bytes(), max, || true).map_err(|e| e.kind());
        assert_eq!(read("abc\nrest", 3).unwrap(), "abc");
        assert_eq!(read("abcd\n", 3), Err(io::ErrorKind::InvalidData));
        assert_eq!(read("abc", 3), Err(io::ErrorKind::UnexpectedEof));
        assert_eq!(read_line(&mut "abc\n".as_bytes(), 3, || false).unwrap_err().kind(), io::ErrorKind::TimedOut);
        let ask = Ask::Offer { port: 4000, game: game(), ticket: None };
        assert_eq!(serde_json::from_str::<Ask>(&serde_json::to_string(&ask).unwrap()).unwrap(), ask);
        let listed = Listed { address: "192.0.2.1:4000".parse().unwrap(), minutes: 3, game: game() };
        let answer = Answer::Games { games: vec![listed], total: 1 };
        assert_eq!(serde_json::from_str::<Answer>(&serde_json::to_string(&answer).unwrap()).unwrap(), answer);
    }
}
