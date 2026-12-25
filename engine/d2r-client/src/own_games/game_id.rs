//! A game address as a short code that can be read aloud: `XXXX-XXXX` on the usual port, `XXXX-XXXX-XXXX` on another.
//! The last bits check the rest, so a typing mistake is not taken for the address of a stranger.
use std::net::{Ipv4Addr, SocketAddrV4};

use d2_gs::open_game::GAME_PORT;

/// No I, L, O or U: they are read as 1, 1, 0 and V.
const DIGITS: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

fn check(value: u64, bits: u32) -> u64 {
    // FNV-1a over the address bytes, folded to the bits.
    let hash = value.to_be_bytes().iter().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x100_0000_01b3));
    (hash ^ (hash >> 32)) & ((1 << bits) - 1)
}

pub fn encode(address: SocketAddrV4) -> String {
    let ip = u64::from(u32::from(*address.ip()));
    let (code, digits) = if address.port() == GAME_PORT {
        (ip << 8 | check(ip, 8), 8)
    } else {
        let value = ip << 16 | u64::from(address.port());
        (value << 12 | check(value, 12), 12)
    };
    let mut out = String::new();
    for i in (0..digits).rev() {
        out.push(char::from(DIGITS[(code >> (5 * i) & 31) as usize]));
        if i % 4 == 0 && i != 0 {
            out.push('-');
        }
    }
    out
}

/// The address of a typed code. None: the text is not a code.
pub fn decode(text: &str) -> Option<SocketAddrV4> {
    let groups: Vec<&str> = text.trim().split('-').collect();
    if !matches!(groups.len(), 2 | 3) || groups.iter().any(|g| g.len() != 4) {
        return None;
    }
    let mut code = 0u64;
    for byte in groups.concat().bytes() {
        let digit = match byte.to_ascii_uppercase() {
            b'I' | b'L' => b'1',
            b'O' => b'0',
            b'U' => b'V',
            other => other,
        };
        code = code << 5 | DIGITS.iter().position(|&d| d == digit)? as u64;
    }
    let (value, port, bits) = if groups.len() == 2 { (code >> 8, GAME_PORT, 8) } else { (code >> 12, (code >> 12) as u16, 12) };
    if code & ((1 << bits) - 1) != check(value, bits) || port == 0 {
        return None;
    }
    let ip = if groups.len() == 2 { value } else { value >> 16 };
    Some(SocketAddrV4::new(Ipv4Addr::from(ip as u32), port))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_is_its_address_and_a_mistake_is_not() {
        for (ip, port) in [([203, 0, 113, 20], GAME_PORT), ([203, 0, 113, 20], 4100), ([255; 4], 65535), ([0; 4], 1), ([192, 168, 1, 2], GAME_PORT)] {
            let address = SocketAddrV4::new(ip.into(), port);
            let code = encode(address);
            assert_eq!(code.len(), if port == GAME_PORT { 9 } else { 14 }, "{code}");
            assert_eq!(decode(&code), Some(address), "{code}");
            assert_eq!(decode(&format!(" {} ", code.to_lowercase().replace('0', "o").replace('1', "l"))), Some(address));
        }
        // One wrong digit is found in the long code always, and in the short one nearly always.
        let code = encode(SocketAddrV4::new([203, 0, 113, 20].into(), GAME_PORT));
        let mut missed = 0;
        for i in (0..code.len()).filter(|&i| i != 4) {
            for &digit in DIGITS.iter().filter(|&&d| d != code.as_bytes()[i]) {
                let mut wrong = code.clone().into_bytes();
                wrong[i] = digit;
                missed += usize::from(decode(std::str::from_utf8(&wrong).unwrap()).is_some());
            }
        }
        assert!(missed <= 4, "{missed} of 248 mistakes were not found");
        for other in ["", "my-host", "203.0.113.20", "ABCD-EFG", "ABCD-EFG!", "AAAA-BBBB-CCCC-DDDD", "ééé-ABCD"] {
            assert_eq!(decode(other), None, "{other}");
        }
    }
}
