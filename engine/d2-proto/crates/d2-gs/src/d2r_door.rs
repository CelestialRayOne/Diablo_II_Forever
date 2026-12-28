//! Who may join a hosted game: its password and how far the levels may be apart. The host states them after its rule
//! files (0xF0), the guest answers (0xF1). The password itself is never sent.

use std::hash::{BuildHasher, RandomState};
use std::io::{self, Error, ErrorKind, Read};
use std::sync::Mutex;

use sha2::{Digest, Sha256};

use crate::layout::{d2r_door as wire, d2r_door_key as wire_key};

/// What the host of the open game chose.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Host {
    pub description: String,
    /// Empty: everyone may join.
    pub password: String,
    /// The level of the host's hero. 0: not known.
    pub level: u16,
    /// 0: any level.
    pub levels_apart: u16,
}

/// What this player brings to the game they join.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Guest {
    pub password: String,
    pub level: u16,
}

static HOST: Mutex<Option<Host>> = Mutex::new(None);
static GUEST: Mutex<Option<Guest>> = Mutex::new(None);
static DESCRIPTION: Mutex<String> = Mutex::new(String::new());

fn set<T>(place: &Mutex<T>, value: T) {
    *place.lock().unwrap_or_else(|e| e.into_inner()) = value;
}

fn get<T: Clone>(place: &Mutex<T>) -> T {
    place.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// The choices for the game this process hosts next.
pub fn open(host: Host) {
    set(&HOST, Some(host));
}

/// The player's part for the next join.
pub fn bring(guest: Guest) {
    set(&GUEST, Some(guest));
}

/// The description of the game joined last.
pub fn description() -> String {
    get(&DESCRIPTION)
}

pub(crate) fn host() -> Host {
    get(&HOST).unwrap_or_default()
}

pub(crate) fn guest() -> Guest {
    get(&GUEST).unwrap_or_default()
}

fn key(salt: &[u8], password: &str) -> Vec<u8> {
    Sha256::new().chain_update(salt).chain_update(password).finalize().to_vec()
}

/// The host's frame and the salt it carries.
pub(crate) fn ask(host: &Host) -> (Vec<u8>, [u8; 16]) {
    let mut salt = [0; 16];
    for half in salt.chunks_exact_mut(8) {
        half.copy_from_slice(&RandomState::new().hash_one(0).to_le_bytes());
    }
    let mut end = host.description.len().min(u8::MAX.into());
    while !host.description.is_char_boundary(end) {
        end -= 1;
    }
    let description = host.description.as_bytes()[..end].to_vec();
    let frame = wire::D2rDoor {
        locked: u8::from(!host.password.is_empty()),
        salt: salt.to_vec(),
        description_len: description.len() as u8,
        description,
        trailing: Vec::new(),
    };
    (frame.encode(), salt)
}

/// Reads the host's frame and gives the guest's answer.
pub(crate) fn answer(stream: &mut impl Read, guest: &Guest) -> io::Result<Vec<u8>> {
    let (description, answer) = read_and_answer(stream, guest)?;
    set(&DESCRIPTION, description);
    Ok(answer)
}

/// The description in the host's frame and the guest's answer.
fn read_and_answer(stream: &mut impl Read, guest: &Guest) -> io::Result<(String, Vec<u8>)> {
    let mut raw = vec![0; 19];
    stream.read_exact(&mut raw)?;
    let start = raw.len();
    raw.resize(start + usize::from(raw[18]), 0);
    stream.read_exact(&mut raw[start..])?;
    let door = wire::D2rDoor::decode(&raw).map_err(|e| Error::new(ErrorKind::InvalidData, e.to_string()))?;
    let answer = wire_key::D2rDoorKey { level: guest.level, key: key(&door.salt, &guest.password), trailing: Vec::new() }.encode();
    Ok((String::from_utf8_lossy(&door.description).into_owned(), answer))
}

/// Reads the guest's answer. Why this guest may not join, in words for the player.
pub(crate) fn refusal(stream: &mut impl Read, host: &Host, salt: &[u8]) -> io::Result<Option<String>> {
    let mut raw = [0; 35];
    stream.read_exact(&mut raw)?;
    let answer = wire_key::D2rDoorKey::decode(&raw).map_err(|e| Error::new(ErrorKind::InvalidData, e.to_string()))?;
    let why = if !host.password.is_empty() && answer.key != key(salt, &host.password) {
        "This game needs a password. Type it after the address, with a space between.".to_owned()
    } else if host.levels_apart > 0 && host.level > 0 && answer.level > 0 && answer.level.abs_diff(host.level) > host.levels_apart {
        format!("This game is for heroes up to {} levels from its host, who has level {}.", host.levels_apart, host.level)
    } else {
        return Ok(None);
    };
    Ok(Some(if host.description.is_empty() { why } else { format!("{why}\n\"{}\"", host.description) }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn joins(host: &Host, guest: &Guest) -> Option<String> {
        let (frame, salt) = ask(host);
        let answer = answer(&mut frame.as_slice(), guest).unwrap();
        assert!(host.password.is_empty() || !frame.windows(host.password.len()).any(|w| w == host.password.as_bytes()));
        refusal(&mut answer.as_slice(), host, &salt).unwrap()
    }

    #[test]
    fn a_game_with_a_password_or_a_level_range_lets_only_the_right_guests_in() {
        let guest = |password: &str, level| Guest { password: password.into(), level };
        let open = Host { level: 30, ..Default::default() };
        assert_eq!(joins(&open, &guest("whatever", 90)), None);
        let locked = Host { password: "tristram".into(), description: "Cow runs".into(), ..open.clone() };
        assert_eq!(joins(&locked, &guest("tristram", 1)), None);
        let refused = joins(&locked, &guest("", 30)).unwrap();
        assert!(refused.contains("password") && refused.ends_with("\"Cow runs\""), "{refused}");
        // `description()` belongs to the whole process, and other tests join games at the same time.
        assert_eq!(read_and_answer(&mut ask(&locked).0.as_slice(), &guest("", 30)).unwrap().0, "Cow runs");
        let near = Host { levels_apart: 10, ..open };
        assert_eq!((joins(&near, &guest("", 40)), joins(&near, &guest("", 0))), (None, None));
        assert!(joins(&near, &guest("", 41)).unwrap().contains("up to 10 levels"));
    }
}
