//! The fixed header of the unit state messages 0xA7 to 0xAA, read with the catalogue decode. The catalogue keeps the
//! stat list as bytes, so the header of a well-framed message reads even when its stat list cannot be read with the
//! known send widths. The D2RLoader profile has its own headers with 16-bit state ids (`d2_gs::d2rloader_frames`).

use d2_gs::d2gs_messages::ServerMessage;
use d2_gs::d2rloader_frames::{SET_STATE_HEADER, STATE_FRAME_LEN};
use d2_tables::DataProfile;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StateHeader {
    pub opcode: u8,
    pub unit_type: u8,
    pub unit_id: u32,
    /// The single state of 0xA7, 0xA8 and 0xA9; `None` for the 0xAA state list.
    pub state: Option<u16>,
}

impl StateHeader {
    pub fn unit(&self) -> (u8, u32) {
        (self.unit_type, self.unit_id)
    }
}

/// `None` when the frame is not a complete unit state message.
pub fn state_header(frame: &[u8]) -> Option<StateHeader> {
    state_header_for_profile(frame, crate::native_profile::data_profile())
}

fn state_header_for_profile(frame: &[u8], profile: DataProfile) -> Option<StateHeader> {
    if profile.is_d2rloader() {
        return wide_state_header(frame);
    }
    let (opcode, unit_type, unit_id, state) = match ServerMessage::decode(frame).ok()? {
        ServerMessage::DelayedState(m) => (0xA7, m.unit_type, m.unit_id, Some(u16::from(m.state))),
        ServerMessage::SetState(m) => (0xA8, m.unit_type, m.unit_id, Some(u16::from(m.state))),
        ServerMessage::EndState(m) => (0xA9, m.unit_type, m.unit_id, Some(u16::from(m.state))),
        ServerMessage::AddState(m) => (0xAA, m.unit_type, m.unit_id, None),
        _ => return None,
    };
    Some(StateHeader { opcode, unit_type, unit_id, state })
}

/// A 0xAA event also holds the 0xA8 frames it announces; those are not read here.
fn wide_state_header(frame: &[u8]) -> Option<StateHeader> {
    let word = |at: usize| Some(u16::from_le_bytes([*frame.get(at)?, *frame.get(at + 1)?]));
    let id = |at: usize| Some(u32::from(word(at)?) | u32::from(word(at + 2)?) << 16);
    let opcode = *frame.first()?;
    let (unit_id, state) = match opcode {
        0xA8 if frame.len() >= SET_STATE_HEADER && frame.len() == usize::from(frame[2]) => (id(5)?, Some(word(3)?)),
        0xA9 if frame.len() == STATE_FRAME_LEN => (id(2)?, Some(word(6)?)),
        0xAA if frame.len() >= STATE_FRAME_LEN => (id(2)?, None),
        _ => return None,
    };
    Some(StateHeader { opcode, unit_type: frame[1], unit_id, state })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headers_of_the_four_state_messages() {
        let on = [0xA7, 0, 4, 3, 2, 1, 18];
        assert_eq!(state_header(&on), Some(StateHeader { opcode: 0xA7, unit_type: 0, unit_id: 0x0102_0304, state: Some(18) }));
        let off = [0xA9, 1, 9, 0, 0, 0, 174];
        assert_eq!(state_header(&off), Some(StateHeader { opcode: 0xA9, unit_type: 1, unit_id: 9, state: Some(174) }));
        // The stat bytes stay unread: an unknown stat id still gives the header.
        let set = [0xA8, 0, 7, 0, 0, 0, 10, 174, 0xFE, 0xFF];
        assert_eq!(state_header(&set), Some(StateHeader { opcode: 0xA8, unit_type: 0, unit_id: 7, state: Some(174) }));
        let all = [0xAA, 0, 7, 0, 0, 0, 8, 0xFF];
        assert_eq!(state_header(&all).map(|h| (h.opcode, h.unit(), h.state)), Some((0xAA, (0, 7), None)));
    }

    #[test]
    fn headers_of_the_d2rloader_profile() {
        use d2_gs::unit_states::{SendWidth, StateMessage as M, StateStat};
        let width = |_| Some(SendWidth { bits: 8, param_bits: 0, signed: false });
        let (unit_type, unit_id) = (1, 0x0102_0304);
        let stats = vec![StateStat { stat: 0x7FFF, param: 0, value: 5 }];
        for (message, opcode, state) in [
            (M::On { unit_type, unit_id, state: 300 }, 0xA8, Some(300)),
            (M::Set { unit_type, unit_id, state: 0x7FFF, stats: stats.clone() }, 0xA8, Some(0x7FFF)),
            (M::Off { unit_type, unit_id, state: 0x7FFF }, 0xA9, Some(0x7FFF)),
            (M::All { unit_type, unit_id, states: vec![] }, 0xAA, None),
            (M::All { unit_type, unit_id, states: vec![(300, None), (0x7FFF, Some(stats))] }, 0xAA, None),
        ] {
            let bytes = message.to_frames(DataProfile::D2rLoader, width).unwrap().concat();
            let read = |bytes: &[u8]| state_header_for_profile(bytes, DataProfile::D2rLoader);
            assert_eq!(read(&bytes), Some(StateHeader { opcode, unit_type, unit_id, state }));
            assert_eq!(read(&bytes[..7]), None);
        }
    }

    #[test]
    fn short_or_misframed_messages_have_no_header() {
        assert_eq!(state_header(&[0xA7, 0, 1, 0, 0]), None, "shorter than the header");
        assert_eq!(state_header(&[0xA8, 0, 7, 0, 0, 0, 12, 174]), None, "length byte above the frame");
        assert_eq!(state_header(&[0xA8, 0, 7, 0, 0, 0, 7]), None, "0xA8 without its state byte");
        assert_eq!(state_header(&[0x0A, 1, 7, 0, 0, 0]), None, "not a state message");
    }
}
