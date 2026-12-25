//! The server frames whose header differs under [`DataProfile::D2rLoader`]: item packets with a 16-bit length, and
//! the unit state messages ([`crate::unit_states`]).
//!
//! - 0x9C / 0x9D `[op, action, length u16, component, ...]`: the typed messages with one more length byte. A wide item
//!   can pass the 255 bytes that the 8-bit length holds.
//! - 0xA8 `[op, unit type, length u8, state u16, unit id u32, stats]`: one active state, also without stats.
//! - 0xA9 `[op, unit type, unit id u32, state u16]`: a state ended.
//! - 0xAA `[op, unit type, unit id u32, count u16]`: forget the unit's states; `count` 0xA8 messages follow.
//! - 0xA7 `[op, orders u16, x u16, y u16]`: the hero stands still at this point and the server has run `orders` of the
//!   client's action commands ([`is_order`]). The game itself never says that a walk ended early ([`Settled`]).
//!
//! The vitals messages 0x18, 0x95 and 0x96 have 15-bit life, mana and stamina, and a character of this profile passes
//! 32,767. Here they are byte aligned with 24 bits for each ([`WideVitals`]), enough for the whole points of a 32-bit
//! stat in 256ths. This format is this server's own, not D2RLoader's.

#[cfg(any(feature = "client", feature = "server"))]
use crate::d2gs_messages::{DecodeError, ServerMessage, s2c};
use crate::d2gs_messages::FrameLen;
#[cfg(any(feature = "client", feature = "server"))]
use d2_tables::DataProfile;

/// Bytes of a 0xA8 before its stat list, and the longest 0xA8.
pub const SET_STATE_HEADER: usize = 9;
pub const SET_STATE_MAX_LEN: usize = 253;
/// Bytes of a 0xA9 and of a 0xAA.
pub const STATE_FRAME_LEN: usize = 8;

/// Bytes of a 0xA7.
pub const SETTLED_LEN: usize = 7;

/// The client commands that can start or end a walk: moves, casts and interactions. Both sides count them, so that a
/// [`Settled`] tells whether the client has sent something newer.
pub const fn is_order(opcode: u8) -> bool {
    matches!(opcode, 0x01..=0x13)
}

/// The server's 0xA7: where the hero stands after the client's first `orders` action commands (wrapping).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settled {
    pub orders: u16,
    pub x: u16,
    pub y: u16,
}

impl Settled {
    pub fn frame(&self) -> Vec<u8> {
        let mut out = vec![0xA7];
        for value in [self.orders, self.x, self.y] {
            out.extend_from_slice(&value.to_le_bytes());
        }
        out
    }

    pub fn from_frame(frame: &[u8]) -> Option<Self> {
        let &[0xA7, a, b, c, d, e, f] = frame else { return None };
        Some(Self { orders: u16::from_le_bytes([a, b]), x: u16::from_le_bytes([c, d]), y: u16::from_le_bytes([e, f]) })
    }
}

/// 0x18, 0x95 and 0x96 under this profile: `[op, life u24, mana u24, stamina u24, potion life u8, potion mana u8, x u16,
/// y u16, offset x u8, offset y u8]`. 0x95 has no potion percents; 0x96 has no life and mana either.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WideVitals {
    pub life: u32,
    pub mana: u32,
    pub stamina: u32,
    pub potion_life: u8,
    pub potion_mana: u8,
    pub x: u16,
    pub y: u16,
    pub offset_x: u8,
    pub offset_y: u8,
}

impl WideVitals {
    pub const MAX: u32 = 0xFF_FFFF;

    /// The frame length of a vitals message; `None` for any other opcode.
    pub const fn frame_len(opcode: u8) -> Option<usize> {
        match opcode {
            0x18 => Some(18),
            0x95 => Some(16),
            0x96 => Some(10),
            _ => None,
        }
    }

    /// The frame of `opcode`, without the fields it does not carry; `None` when it is not a vitals message. A larger
    /// value than [`Self::MAX`] is sent as the maximum.
    pub fn frame(&self, opcode: u8) -> Option<Vec<u8>> {
        let mut out = Vec::with_capacity(Self::frame_len(opcode)?);
        out.push(opcode);
        let pools = [self.life, self.mana, self.stamina];
        for value in &pools[if opcode == 0x96 { 2 } else { 0 }..] {
            out.extend_from_slice(&(*value).min(Self::MAX).to_le_bytes()[..3]);
        }
        if opcode == 0x18 {
            out.extend_from_slice(&[self.potion_life, self.potion_mana]);
        }
        out.extend_from_slice(&self.x.to_le_bytes());
        out.extend_from_slice(&self.y.to_le_bytes());
        out.extend_from_slice(&[self.offset_x, self.offset_y]);
        Some(out)
    }

    /// The fields of one whole frame; those its opcode does not carry are 0.
    pub fn from_frame(frame: &[u8]) -> Option<Self> {
        let (&opcode, mut rest) = frame.split_first()?;
        if Self::frame_len(opcode)? != frame.len() {
            return None;
        }
        let mut take = |n: usize| {
            let (head, tail) = rest.split_at(n);
            rest = tail;
            head.iter().rev().fold(0u32, |v, &b| v << 8 | u32::from(b))
        };
        let mut out = Self::default();
        if opcode != 0x96 {
            (out.life, out.mana) = (take(3), take(3));
        }
        out.stamina = take(3);
        if opcode == 0x18 {
            (out.potion_life, out.potion_mana) = (take(1) as u8, take(1) as u8);
        }
        (out.x, out.y) = (take(2) as u16, take(2) as u16);
        (out.offset_x, out.offset_y) = (take(1) as u8, take(1) as u8);
        Some(out)
    }
}

#[cfg(any(feature = "client", feature = "server"))]
impl From<&s2c::VitalsPrediction> for WideVitals {
    fn from(v: &s2c::VitalsPrediction) -> Self {
        Self {
            life: v.life.into(),
            mana: v.mana.into(),
            stamina: v.stamina.into(),
            potion_life: v.potion_life,
            potion_mana: v.potion_mana,
            x: v.x,
            y: v.y,
            offset_x: v.offset_x,
            offset_y: v.offset_y,
        }
    }
}

/// The length of a frame this profile sizes differently; `None`: the 1.14d sizer applies.
pub(crate) fn frame_len(data: &[u8]) -> Option<FrameLen> {
    Some(match *data.first()? {
        op @ (0x18 | 0x95 | 0x96) => FrameLen::Complete(WideVitals::frame_len(op)?),
        0x9C | 0x9D => match data.get(2..4) {
            Some(&[low, high]) => FrameLen::Complete(usize::from(u16::from_le_bytes([low, high]))),
            _ => FrameLen::Incomplete,
        },
        0xA7 => FrameLen::Complete(SETTLED_LEN),
        0xA8 => data.get(2).map_or(FrameLen::Incomplete, |&n| FrameLen::Complete(usize::from(n))),
        0xA9 | 0xAA => FrameLen::Complete(STATE_FRAME_LEN),
        _ => return None,
    })
}

/// Bytes of the 0xAA at `data[0]` with its `count` 0xA8 frames; `None`: more bytes must arrive. A group that another
/// frame interrupts ends before that frame, and [`crate::unit_states::decode_state_group`] refuses it.
#[cfg(feature = "client")]
pub(crate) fn state_group_len(data: &[u8]) -> Option<usize> {
    let head = data.get(..STATE_FRAME_LEN)?;
    let mut end = STATE_FRAME_LEN;
    for _ in 0..u16::from_le_bytes([head[6], head[7]]) {
        let rest = &data[end..];
        if *rest.first()? != 0xA8 {
            return Some(end);
        }
        let length = usize::from(*rest.get(2)?);
        if !(SET_STATE_HEADER + 1..=SET_STATE_MAX_LEN).contains(&length) {
            return Some(end);
        }
        let frame = rest.get(..length)?;
        if (frame[1], &frame[5..9]) != (head[1], &head[2..6]) {
            return Some(end);
        }
        end += length;
    }
    Some(end)
}

#[cfg(any(feature = "client", feature = "server"))]
impl ServerMessage {
    /// [`Self::frame`] for a data profile. `None`: the message has no form in that profile (the typed state messages
    /// carry 8-bit state ids; see [`crate::unit_states::StateMessage::to_frames`]) or is too long for its length field.
    pub fn frame_for_profile(&self, profile: DataProfile) -> Option<Vec<u8>> {
        match self {
            Self::ItemWorld(_) | Self::ItemOwned(_) => {
                let frame = self.frame();
                if !profile.is_d2rloader() {
                    return (frame.len() <= usize::from(u8::MAX)).then_some(frame);
                }
                let length = frame.len() + 1;
                if length > d2_items::items::D2RLOADER_MAX_ITEM_PACKET_LEN {
                    return None;
                }
                let mut out = Vec::with_capacity(length);
                out.extend_from_slice(&frame[..2]);
                out.extend_from_slice(&(length as u16).to_le_bytes());
                out.extend_from_slice(&frame[3..]);
                Some(out)
            }
            Self::VitalsPrediction(v) if profile.is_d2rloader() => WideVitals::from(v).frame(0x18),
            Self::Vitals(v) if profile.is_d2rloader() => WideVitals {
                life: v.life.into(),
                mana: v.mana.into(),
                stamina: v.stamina.into(),
                x: v.x,
                y: v.y,
                offset_x: v.offset_x,
                offset_y: v.offset_y,
                ..WideVitals::default()
            }
            .frame(0x95),
            Self::WalkVerify(v) if profile.is_d2rloader() => WideVitals {
                stamina: v.stamina.into(),
                x: v.x,
                y: v.y,
                offset_x: v.offset_x,
                offset_y: v.offset_y,
                ..WideVitals::default()
            }
            .frame(0x96),
            Self::DelayedState(_) | Self::SetState(_) | Self::EndState(_) | Self::AddState(_) if profile.is_d2rloader() => None,
            _ => Some(self.frame()),
        }
    }

    /// [`Self::decode`] for a data profile; the inverse of [`Self::frame_for_profile`], except that the state and vitals
    /// messages of the D2RLoader profile have no typed form ([`crate::unit_states`], [`WideVitals`]).
    pub fn decode_for_profile(frame: &[u8], profile: DataProfile) -> Result<Self, DecodeError> {
        let opcode = *frame.first().ok_or(DecodeError::Empty)?;
        if !profile.is_d2rloader() || !matches!(opcode, 0x18 | 0x95 | 0x96 | 0x9C | 0x9D | 0xA7..=0xAA) {
            return Self::decode(frame);
        }
        let expected = match frame_len(frame) {
            Some(FrameLen::Complete(n)) => Some(n),
            _ => None,
        };
        let header = match opcode {
            0x9C => 9,
            0x9D => 14,
            _ => return Err(DecodeError::Unknown(opcode)),
        };
        if expected != Some(frame.len()) || frame.len() < header {
            return Err(DecodeError::Length { opcode, expected, actual: frame.len() });
        }
        let u32_at = |at: usize| u32::from_le_bytes([frame[at], frame[at + 1], frame[at + 2], frame[at + 3]]);
        let (action, component, item_id, bits) = (frame[1], frame[4], u32_at(5), frame[header..].to_vec());
        Ok(if opcode == 0x9C {
            Self::ItemWorld(s2c::ItemWorld { action, component, item_id, bits })
        } else {
            Self::ItemOwned(s2c::ItemOwned { action, component, item_id, owner_type: frame[9], owner_id: u32_at(10), bits })
        })
    }
}
