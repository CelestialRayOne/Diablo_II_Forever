//! Which other model each player's hero has, on the `hero-models` channel. A frame is one byte for the kind and then:
//! - `1`, client to server: the id of the own hero's model, empty for the class's own.
//! - `2`, server to client: the unit id of a player (4 bytes, low byte first) and that player's model id.
//! - `3`, client to server, for a hero whose save the server keeps: like `1`, but a choice in that save goes first.
//! - `4`, server to client: the answer to `3`, the id of the own hero's model.

use crate::hero_models::valid_id;

const CHOOSE: u8 = 1;
const WEARS: u8 = 2;
const WISH: u8 = 3;
const YOURS: u8 = 4;

pub fn encode_choice(model: Option<&str>) -> Vec<u8> {
    [&[CHOOSE], model.unwrap_or_default().as_bytes()].concat()
}

/// `None` for a frame that is not a choice, `Some(None)` for the class's own model.
pub fn decode_choice(frame: &[u8]) -> Option<Option<String>> {
    model(frame.strip_prefix(&[CHOOSE])?)
}

pub fn encode_wish(model: Option<&str>) -> Vec<u8> {
    [&[WISH], model.unwrap_or_default().as_bytes()].concat()
}

pub fn decode_wish(frame: &[u8]) -> Option<Option<String>> {
    model(frame.strip_prefix(&[WISH])?)
}

pub fn encode_yours(model: Option<&str>) -> Vec<u8> {
    [&[YOURS], model.unwrap_or_default().as_bytes()].concat()
}

pub fn decode_yours(frame: &[u8]) -> Option<Option<String>> {
    model(frame.strip_prefix(&[YOURS])?)
}

pub fn encode_wears(unit: u32, model: Option<&str>) -> Vec<u8> {
    [&[WEARS], &unit.to_le_bytes()[..], model.unwrap_or_default().as_bytes()].concat()
}

pub fn decode_wears(frame: &[u8]) -> Option<(u32, Option<String>)> {
    let (unit, id) = frame.strip_prefix(&[WEARS])?.split_first_chunk()?;
    Some((u32::from_le_bytes(*unit), model(id)?))
}

fn model(id: &[u8]) -> Option<Option<String>> {
    if id.is_empty() {
        return Some(None);
    }
    std::str::from_utf8(id).ok().filter(|id| valid_id(id)).map(|id| Some(id.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choices_come_back_and_bad_ids_do_not() {
        for id in [None, Some("old_knight-2")] {
            assert_eq!(decode_choice(&encode_choice(id)), Some(id.map(str::to_owned)));
            assert_eq!(decode_wish(&encode_wish(id)), Some(id.map(str::to_owned)));
            assert_eq!(decode_yours(&encode_yours(id)), Some(id.map(str::to_owned)));
            assert_eq!(decode_yours(&encode_wish(id)), None);
            assert_eq!(decode_wears(&encode_wears(70_000, id)), Some((70_000, id.map(str::to_owned))));
        }
        for bad in [&b""[..], b"\x02", b"\x01../x", b"\x01\xff", &[&[1], &[b'a'; 33][..]].concat()] {
            assert_eq!(decode_choice(bad), None, "{bad:?}");
        }
        assert_eq!(decode_wears(&[2, 1, 0, 0]), None);
    }
}
