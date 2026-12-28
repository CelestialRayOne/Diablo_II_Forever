//! Server events for sessions that opt in to D2R gameplay.

use std::io::{self, Error, ErrorKind};

use crate::d2r_mods::{MAX_MOD_MESSAGE_PAYLOAD, MOD_MESSAGE};
use crate::layout::{
    d2r_cheat_right as cheat_right, d2r_debug_lines as debug_lines, d2r_difficulty_scaling as difficulty_scaling, d2r_hireling_speeds as hireling_speeds,
    d2r_mod_message as mod_message, d2r_monster_details as details, d2r_monster_status as status, d2r_new_game as new_game, d2r_sheet_hands as hands,
    d2r_terror_zone as zone,
    d2r_warlock_skill_success as success, d2r_warlock_state as warlock,
};
pub use zone::TerrorLevel;

pub const TERROR_ZONE: u8 = 0xe0;
pub const WARLOCK_STATE: u8 = 0xe1;
pub const WARLOCK_SKILL_SUCCESS: u8 = 0xe2;
pub const MONSTER_STATUS: u8 = 0xe3;
/// Only on a session with [`crate::d2r::CAP_D2RLOADER`].
pub const MONSTER_DETAILS: u8 = 0xe4;
pub const HIRELING_SPEEDS: u8 = 0xe7;
pub const DIFFICULTY_SCALING: u8 = 0xe8;
/// Only on a session with [`crate::d2r::CAP_D2RLOADER`].
pub const SHEET_HANDS: u8 = 0xee;
/// Only on a session with [`crate::d2r::CAP_D2RLOADER`].
pub const NEW_GAME: u8 = 0xf2;
/// Only on a session with [`crate::d2r::CAP_D2RLOADER`].
pub const CHEAT_RIGHT: u8 = 0xf3;
/// Only on a session with [`crate::d2r::CAP_D2RLOADER`].
pub const DEBUG_LINES: u8 = 0xf4;

/// One kind of debug drawing around a place. The lines go from point to point, in half subtiles from `at`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DebugLines {
    pub kind: u8,
    pub at: [u16; 2],
    pub lines: Vec<[i8; 4]>,
}

impl DebugLines {
    /// The kinds, by the word a player types. The number is the place in this list.
    pub const KINDS: [&str; 6] = ["rooms", "tiles", "blocked", "paths", "units", "missiles"];
    /// The most lines of one frame.
    pub const MOST: usize = 4096;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    TerrorZone(TerrorZone),
    WarlockState(WarlockState),
    /// A successful skill use on a session with CAP_WARLOCK.
    WarlockSkillSuccess {
        owner_id: u32,
        skill_id: u16,
        /// Starts at one.
        serial: u32,
        /// The target unit ID, or u32::MAX when unknown.
        target_id: u32,
    },
    /// Full status for one observer on monster assignment or when either value changes.
    MonsterStatus {
        unit_id: u32,
        /// Zero is a valid level.
        level: u8,
        /// Bits 0 through 5 are physical, magic, fire, lightning, cold and poison, in order.
        immunities: u8,
    },
    /// The numbers of one monster as this observer's hits meet them.
    MonsterDetails(MonsterDetails),
    SheetHands(SheetHands),
    /// The host starts another game with the same players; `yours`: the recipient is the host.
    NewGame { yours: bool },
    /// Whether the recipient may cheat, sent on join and when it changes.
    CheatRight { allowed: bool },
    DebugLines(DebugLines),
    /// Base hireling animation speeds (base + equipped items, excluding buffs) sent after
    /// assignment and whenever either value changes.
    HirelingSpeeds {
        unit_id: u32,
        /// Base attack animation speed percent (`100 - WSM + diminished(gear IAS)`), clamped to `u8`.
        attack_speed: u8,
        /// Base cast animation speed percent (`100 + diminished(gear FCR)`, `100..=175`) for Act III
        /// Iron Wolf hirelings; always `0` for all other hireling types.
        cast_speed: u8,
    },
    /// Active monster difficulty scaling mode and effective player count, broadcast on join and
    /// whenever either value changes.
    DifficultyScaling {
        /// `None` = Auto (scale by actual player count), `Some(1..=8)` = Custom scaling.
        custom: Option<u8>,
        /// Active effective player count (`1..=8`).
        effective_players: u8,
    },
    /// Bidirectional mod-channel payload (`0xEC`), routed by the session-scoped `u16` channel ID
    /// assigned in `ModManifest` (`0xE9`).
    ModMessage {
        channel_id: u16,
        payload: Vec<u8>,
    },
}

/// One active skill with the weapon in use, or with the shield it hits with.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SheetHand {
    pub rating: u32,
    /// Minimum and maximum physical damage before percentages, in 256ths.
    pub physical: [u32; 2],
    /// What each of the two gains, in percent; a weapon skill adds its own.
    pub percent: [i32; 2],
}

/// The player's two active skills, for the character panel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SheetHands {
    /// Left and right.
    pub sides: [SheetHand; 2],
    /// The elemental damage of a hit, without poison.
    pub elements: [u32; 2],
    /// The two skills with the weapon in the other hand, when there is one in each.
    pub other: Option<[SheetHand; 2]>,
}

impl SheetHand {
    fn from_wire(hand: hands::Hand) -> Self {
        Self { rating: hand.rating, physical: [hand.min, hand.max], percent: [hand.min_percent, hand.max_percent] }
    }

    fn wire(self) -> hands::Hand {
        let Self { rating, physical: [min, max], percent: [min_percent, max_percent] } = self;
        hands::Hand { rating, min, max, min_percent, max_percent }
    }
}

/// Life and resistances of one monster, for the bar over it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MonsterDetails {
    pub unit_id: u32,
    /// Whole points: current and highest.
    pub life: [u32; 2],
    /// Fire, lightning, cold, poison, magic and physical, in percent.
    pub resistances: [i16; 6],
    /// What the observer's melee attack rating is measured against.
    pub defense: u32,
    /// The monster's chance to hit the observer, and the observer's to block, in percent.
    pub hits_you: u8,
    pub block: u8,
    /// Skill and level of the auras its modifiers gave it, at most four.
    pub auras: Vec<(u16, u8)>,
}

/// Replaces the active zone and all of its levels.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TerrorZone {
    pub enabled: bool,
    pub zone_id: u32,
    /// Absolute Unix time in seconds (UTC), or zero for no rotation.
    pub expires_at: u64,
    /// Up to 128 entries. An empty list clears all active levels.
    pub levels: Vec<TerrorLevel>,
}

/// Replaces the owner's entire list of up to 32 minions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WarlockState {
    pub owner_id: u32,
    pub minions: Vec<WarlockMinion>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WarlockMinion {
    pub unit_id: u32,
    pub class_id: u16,
    pub skill_id: u16,
    pub skill_level: u8,
    pub bound: bool,
}

fn invalid(error: d2_bits::Error) -> Error {
    Error::new(ErrorKind::InvalidData, error)
}

// The generated header readers check the count before either loop. Scan without
// allocating the list or copying any bytes belonging to the next frame.
fn scan(data: &[u8]) -> Result<usize, d2_bits::Error> {
    let mut reader = d2_bits::Reader::new(data);
    match data[0] {
        TERROR_ZONE => {
            let params = zone::Params::default();
            let header = zone::Header::read(&mut reader, &params)?;
            for _ in 0..header.count {
                zone::TerrorLevel::read(&mut reader, &params)?;
            }
        }
        WARLOCK_STATE => {
            let params = warlock::Params::default();
            let header = warlock::Header::read(&mut reader, &params)?;
            for _ in 0..header.count {
                warlock::Minion::read(&mut reader, &params)?;
            }
        }
        WARLOCK_SKILL_SUCCESS => {
            success::D2rWarlockSkillSuccess::read(&mut reader, &success::Params::default())?;
        }
        MONSTER_STATUS => {
            status::D2rMonsterStatus::read(&mut reader, &status::Params::default())?;
        }
        MONSTER_DETAILS => {
            let params = details::Params::default();
            let header = details::Header::read(&mut reader, &params)?;
            for _ in 0..header.count {
                details::Aura::read(&mut reader, &params)?;
            }
        }
        SHEET_HANDS => {
            hands::D2rSheetHands::read(&mut reader, &hands::Params::default())?;
        }
        NEW_GAME => {
            new_game::D2rNewGame::read(&mut reader, &new_game::Params::default())?;
        }
        CHEAT_RIGHT => {
            cheat_right::D2rCheatRight::read(&mut reader, &cheat_right::Params::default())?;
        }
        DEBUG_LINES => {
            debug_lines::D2rDebugLines::read(&mut reader, &debug_lines::Params::default())?;
        }
        HIRELING_SPEEDS => {
            hireling_speeds::D2rHirelingSpeeds::read(&mut reader, &hireling_speeds::Params::default())?;
        }
        DIFFICULTY_SCALING => {
            difficulty_scaling::D2rDifficultyScaling::read(&mut reader, &difficulty_scaling::Params::default())?;
        }
        MOD_MESSAGE => {
            let params = mod_message::Params::default();
            let header = mod_message::Header::read(&mut reader, &params)?;
            let _ = reader.sub(i64::from(header.length), "payload")?;
        }
        _ => return Err(d2_bits::Error::new(d2_bits::ErrorKind::Invalid, "unknown D2R event")),
    }
    Ok(reader.pos())
}

/// Returns the first complete event's length, or None for a valid incomplete prefix.
pub fn frame_len(data: &[u8]) -> io::Result<Option<usize>> {
    if data.is_empty() {
        return Ok(None);
    }
    match scan(data) {
        Ok(len) => Ok(Some(len)),
        Err(e) if e.kind == d2_bits::ErrorKind::Eof => Ok(None),
        Err(e) => Err(invalid(e)),
    }
}

impl Event {
    /// Decodes exactly one event, rejecting incomplete frames and trailing bytes.
    pub fn decode(data: &[u8]) -> io::Result<Self> {
        let Some(len) = frame_len(data)? else {
            return Err(Error::new(ErrorKind::UnexpectedEof, "incomplete D2R event"));
        };
        if len != data.len() {
            return Err(Error::new(ErrorKind::InvalidData, "trailing bytes after D2R event"));
        }
        match data[0] {
            TERROR_ZONE => {
                let wire = zone::D2rTerrorZone::decode(data).map_err(invalid)?;
                Ok(Self::TerrorZone(TerrorZone {
                    enabled: wire.header.enabled != 0,
                    zone_id: wire.header.zone_id,
                    expires_at: wire.header.expires_at,
                    levels: wire.levels,
                }))
            }
            WARLOCK_STATE => {
                let wire = warlock::D2rWarlockState::decode(data).map_err(invalid)?;
                Ok(Self::WarlockState(WarlockState {
                    owner_id: wire.header.owner_id,
                    minions: wire.minions.into_iter().map(|m| WarlockMinion {
                        unit_id: m.unit_id,
                        class_id: m.class_id,
                        skill_id: m.skill_id,
                        skill_level: m.skill_level,
                        bound: m.bound != 0,
                    }).collect(),
                }))
            }
            WARLOCK_SKILL_SUCCESS => {
                let wire = success::D2rWarlockSkillSuccess::decode(data).map_err(invalid)?;
                Ok(Self::WarlockSkillSuccess {
                    owner_id: wire.owner_id,
                    skill_id: wire.skill_id,
                    serial: wire.serial,
                    target_id: wire.target_id,
                })
            }
            MONSTER_STATUS => {
                let wire = status::D2rMonsterStatus::decode(data).map_err(invalid)?;
                Ok(Self::MonsterStatus {
                    unit_id: wire.unit_id,
                    level: wire.level,
                    immunities: wire.immunities,
                })
            }
            MONSTER_DETAILS => {
                let details::D2rMonsterDetails { header: h, auras, .. } = details::D2rMonsterDetails::decode(data).map_err(invalid)?;
                Ok(Self::MonsterDetails(MonsterDetails {
                    unit_id: h.unit_id,
                    life: [h.life, h.max_life],
                    resistances: [h.fire, h.lightning, h.cold, h.poison, h.magic, h.physical],
                    defense: h.defense,
                    hits_you: h.hits_you,
                    block: h.block,
                    auras: auras.into_iter().map(|a| (a.skill, a.level)).collect(),
                }))
            }
            SHEET_HANDS => {
                let wire = hands::D2rSheetHands::decode(data).map_err(invalid)?;
                Ok(Self::SheetHands(SheetHands {
                    sides: [wire.left, wire.right].map(SheetHand::from_wire),
                    elements: [wire.min_element, wire.max_element],
                    other: Some([wire.left_other, wire.right_other].map(SheetHand::from_wire)).filter(|other| *other != [SheetHand::default(); 2]),
                }))
            }
            NEW_GAME => Ok(Self::NewGame { yours: new_game::D2rNewGame::decode(data).map_err(invalid)?.yours != 0 }),
            CHEAT_RIGHT => Ok(Self::CheatRight { allowed: cheat_right::D2rCheatRight::decode(data).map_err(invalid)?.allowed != 0 }),
            DEBUG_LINES => {
                let wire = debug_lines::D2rDebugLines::decode(data).map_err(invalid)?;
                let (lines, rest) = wire.lines.as_chunks::<4>();
                if !rest.is_empty() {
                    return Err(Error::new(ErrorKind::InvalidData, "a debug line has four bytes"));
                }
                let lines = lines.iter().map(|line| line.map(|byte| byte as i8)).collect();
                Ok(Self::DebugLines(DebugLines { kind: wire.header.kind, at: [wire.header.x, wire.header.y], lines }))
            }
            HIRELING_SPEEDS => {
                let wire = hireling_speeds::D2rHirelingSpeeds::decode(data).map_err(invalid)?;
                Ok(Self::HirelingSpeeds {
                    unit_id: wire.unit_id,
                    attack_speed: wire.attack_speed,
                    cast_speed: wire.cast_speed,
                })
            }
            DIFFICULTY_SCALING => {
                let wire = difficulty_scaling::D2rDifficultyScaling::decode(data).map_err(invalid)?;
                if !(1..=8).contains(&wire.effective_players) {
                    return Err(Error::new(ErrorKind::InvalidData, "invalid effective player count"));
                }
                let custom = if wire.requested == 0 { None } else { Some(wire.requested) };
                Ok(Self::DifficultyScaling { custom, effective_players: wire.effective_players })
            }
            MOD_MESSAGE => {
                let wire = mod_message::D2rModMessage::decode(data).map_err(invalid)?;
                Ok(Self::ModMessage {
                    channel_id: wire.header.channel_id,
                    payload: wire.payload,
                })
            }
            _ => unreachable!("frame_len accepted an unknown event"),
        }
    }

    /// Encodes one event, rejecting out-of-range fields and oversized lists.
    pub fn encode(&self) -> io::Result<Vec<u8>> {
        match self {
            Self::TerrorZone(z) => {
                if z.levels.len() > 128 {
                    return Err(Error::new(ErrorKind::InvalidInput, "more than 128 terror levels"));
                }
                Ok(zone::D2rTerrorZone {
                    header: zone::Header {
                        enabled: u8::from(z.enabled),
                        zone_id: z.zone_id,
                        expires_at: z.expires_at,
                        count: z.levels.len() as u8,
                    },
                    levels: z.levels.clone(),
                    trailing: Vec::new(),
                }.encode())
            }
            Self::WarlockState(w) => {
                if w.minions.len() > 32 {
                    return Err(Error::new(ErrorKind::InvalidInput, "more than 32 Warlock minions"));
                }
                Ok(warlock::D2rWarlockState {
                    header: warlock::Header {
                        owner_id: w.owner_id,
                        count: w.minions.len() as u8,
                    },
                    minions: w.minions.iter().map(|m| warlock::Minion {
                        unit_id: m.unit_id,
                        class_id: m.class_id,
                        skill_id: m.skill_id,
                        skill_level: m.skill_level,
                        bound: u8::from(m.bound),
                    }).collect(),
                    trailing: Vec::new(),
                }.encode())
            }
            Self::WarlockSkillSuccess { owner_id, skill_id, serial, target_id } => {
                if success::skill::name(i64::from(*skill_id)).is_none() {
                    return Err(Error::new(ErrorKind::InvalidInput, "unsupported Warlock skill ID"));
                }
                if *serial == 0 {
                    return Err(Error::new(ErrorKind::InvalidInput, "zero Warlock skill serial"));
                }
                Ok(success::D2rWarlockSkillSuccess {
                    owner_id: *owner_id,
                    skill_id: *skill_id,
                    serial: *serial,
                    target_id: *target_id,
                    trailing: Vec::new(),
                }.encode())
            }
            Self::MonsterStatus { unit_id, level, immunities } => {
                if *immunities > 0x3f {
                    return Err(Error::new(ErrorKind::InvalidInput, "unknown monster immunity bits"));
                }
                Ok(status::D2rMonsterStatus {
                    unit_id: *unit_id,
                    level: *level,
                    immunities: *immunities,
                    trailing: Vec::new(),
                }.encode())
            }
            Self::MonsterDetails(m) => {
                if m.auras.len() > 4 {
                    return Err(Error::new(ErrorKind::InvalidInput, "more than four auras"));
                }
                let [fire, lightning, cold, poison, magic, physical] = m.resistances;
                Ok(details::D2rMonsterDetails {
                    header: details::Header {
                        unit_id: m.unit_id,
                        life: m.life[0],
                        max_life: m.life[1],
                        fire, lightning, cold, poison, magic, physical,
                        defense: m.defense,
                        hits_you: m.hits_you,
                        block: m.block,
                        count: m.auras.len() as u8,
                    },
                    auras: m.auras.iter().map(|&(skill, level)| details::Aura { skill, level }).collect(),
                    trailing: Vec::new(),
                }.encode())
            }
            Self::SheetHands(SheetHands { sides, elements, other }) => {
                let [left, right] = sides.map(SheetHand::wire);
                let [left_other, right_other] = other.unwrap_or_default().map(SheetHand::wire);
                Ok(hands::D2rSheetHands {
                    left,
                    right,
                    min_element: elements[0],
                    max_element: elements[1],
                    left_other,
                    right_other,
                    trailing: Vec::new(),
                }.encode())
            }
            Self::NewGame { yours } => Ok(new_game::D2rNewGame { yours: u8::from(*yours), trailing: Vec::new() }.encode()),
            Self::CheatRight { allowed } => Ok(cheat_right::D2rCheatRight { allowed: u8::from(*allowed), trailing: Vec::new() }.encode()),
            Self::DebugLines(DebugLines { kind, at, lines }) => {
                let lines: Vec<u8> = lines.iter().take(DebugLines::MOST).flatten().map(|&byte| byte as u8).collect();
                let header = debug_lines::Header { kind: *kind, length: lines.len() as u16, x: at[0], y: at[1] };
                Ok(debug_lines::D2rDebugLines { header, lines, trailing: Vec::new() }.encode())
            }
            Self::HirelingSpeeds { unit_id, attack_speed, cast_speed } => {
                Ok(hireling_speeds::D2rHirelingSpeeds {
                    unit_id: *unit_id,
                    attack_speed: *attack_speed,
                    cast_speed: *cast_speed,
                    trailing: Vec::new(),
                }.encode())
            }
            Self::DifficultyScaling { custom, effective_players } => {
                let requested = match *custom {
                    None => 0,
                    Some(n @ 1..=8) => n,
                    Some(_) => return Err(Error::new(ErrorKind::InvalidInput, "custom player count must be 1..=8")),
                };
                if !(1..=8).contains(effective_players) {
                    return Err(Error::new(ErrorKind::InvalidInput, "effective player count must be 1..=8"));
                }
                Ok(difficulty_scaling::D2rDifficultyScaling {
                    requested,
                    effective_players: *effective_players,
                    trailing: Vec::new(),
                }.encode())
            }
            Self::ModMessage { channel_id, payload } => encode_mod_message(*channel_id, payload),
        }
    }
}

/// Encode a bidirectional `0xEC` mod-channel message frame (`channel_id >= 1`, `payload.len() <= 16384`).
pub fn encode_mod_message(channel_id: u16, payload: &[u8]) -> io::Result<Vec<u8>> {
    if channel_id == 0 {
        return Err(Error::new(ErrorKind::InvalidInput, "mod message channel_id must be non-zero"));
    }
    if payload.len() > MAX_MOD_MESSAGE_PAYLOAD {
        return Err(Error::new(
            ErrorKind::InvalidInput,
            format!("mod message payload exceeds {MAX_MOD_MESSAGE_PAYLOAD} bytes"),
        ));
    }
    Ok(mod_message::D2rModMessage {
        header: mod_message::Header {
            channel_id,
            length: payload.len() as u16,
        },
        payload: payload.to_vec(),
        trailing: Vec::new(),
    }
    .encode())
}

/// Decode a complete `0xEC` mod-channel message frame into `(channel_id, payload)`.
pub fn decode_mod_message(data: &[u8]) -> io::Result<(u16, Vec<u8>)> {
    let Some(len) = frame_len(data)? else {
        return Err(Error::new(ErrorKind::UnexpectedEof, "incomplete mod message frame"));
    };
    if len != data.len() {
        return Err(Error::new(ErrorKind::InvalidData, "trailing bytes after mod message frame"));
    }
    if data[0] != MOD_MESSAGE {
        return Err(Error::new(ErrorKind::InvalidData, "unexpected mod message opcode"));
    }
    let wire = mod_message::D2rModMessage::decode(data).map_err(invalid)?;
    Ok((wire.header.channel_id, wire.payload))
}

/// Encode a client-to-server difficulty scaling request (`None` = Auto, `Some(1..=8)` = Custom).
pub fn encode_difficulty_scaling_request(custom: Option<u8>) -> io::Result<[u8; 3]> {
    let requested = match custom {
        None => 0,
        Some(n @ 1..=8) => n,
        Some(_) => return Err(Error::new(ErrorKind::InvalidInput, "custom player count must be 1..=8")),
    };
    let bytes = difficulty_scaling::D2rDifficultyScaling {
        requested,
        effective_players: 0,
        trailing: Vec::new(),
    }.encode();
    bytes.try_into().map_err(|_| Error::new(ErrorKind::InvalidData, "unexpected difficulty scaling length"))
}

/// Decode a client-to-server difficulty scaling request (`None` = Auto, `Some(1..=8)` = Custom).
pub fn decode_difficulty_scaling_request(data: &[u8]) -> io::Result<Option<u8>> {
    let Some(len) = frame_len(data)? else {
        return Err(Error::new(ErrorKind::UnexpectedEof, "incomplete difficulty scaling request"));
    };
    if len != data.len() {
        return Err(Error::new(ErrorKind::InvalidData, "trailing bytes after difficulty scaling request"));
    }
    if data[0] != DIFFICULTY_SCALING {
        return Err(Error::new(ErrorKind::InvalidData, "unexpected difficulty scaling opcode"));
    }
    let wire = difficulty_scaling::D2rDifficultyScaling::decode(data).map_err(invalid)?;
    if wire.effective_players != 0 {
        return Err(Error::new(ErrorKind::InvalidData, "non-zero effective_players in C2S difficulty scaling request"));
    }
    Ok(if wire.requested == 0 { None } else { Some(wire.requested) })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check_frame(event: Event, bytes: &[u8]) {
        assert_eq!(event.encode().unwrap(), bytes);
        assert_eq!(Event::decode(bytes).unwrap(), event);
        assert_eq!(frame_len(bytes).unwrap(), Some(bytes.len()));
        for end in 0..bytes.len() {
            assert_eq!(frame_len(&bytes[..end]).unwrap(), None);
            assert_eq!(Event::decode(&bytes[..end]).unwrap_err().kind(), ErrorKind::UnexpectedEof);
        }
        let pair = [bytes, bytes].concat();
        assert_eq!(frame_len(&pair).unwrap(), Some(bytes.len()));
        assert_eq!(Event::decode(&pair).unwrap_err().kind(), ErrorKind::InvalidData);
    }

    #[test]
    fn terror_zone_replacement_and_clear() {
        check_frame(
            Event::TerrorZone(TerrorZone {
                enabled: true,
                zone_id: 0x1234_5678,
                expires_at: 0xfedc_ba98_7654_3210,
                levels: vec![
                    TerrorLevel { level_id: 0x1234, terror_level: 90 },
                    TerrorLevel { level_id: 7, terror_level: 91 },
                ],
            }),
            &[
                0xe0, 1, 0x78, 0x56, 0x34, 0x12, 0x10, 0x32, 0x54, 0x76, 0x98, 0xba, 0xdc, 0xfe,
                2, 0x34, 0x12, 90, 7, 0, 91,
            ],
        );
        check_frame(
            Event::TerrorZone(TerrorZone { enabled: false, zone_id: 0, expires_at: 0, levels: vec![] }),
            &[0xe0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
        );
    }

    #[test]
    fn warlock_replacement_and_clear() {
        check_frame(
            Event::WarlockState(WarlockState {
                owner_id: 0x1234_5678,
                minions: vec![
                    WarlockMinion { unit_id: 0x8765_4321, class_id: 0x345, skill_id: 0x678, skill_level: 9, bound: true },
                    WarlockMinion { unit_id: 3, class_id: 4, skill_id: 5, skill_level: 6, bound: false },
                ],
            }),
            &[
                0xe1, 0x78, 0x56, 0x34, 0x12, 2,
                0x21, 0x43, 0x65, 0x87, 0x45, 3, 0x78, 6, 9, 1,
                3, 0, 0, 0, 4, 0, 5, 0, 6, 0,
            ],
        );
        check_frame(
            Event::WarlockState(WarlockState { owner_id: 42, minions: vec![] }),
            &[0xe1, 42, 0, 0, 0, 0],
        );
    }

    #[test]
    fn warlock_skill_success_frames() {
        for (skill_id, low) in [(379, 0x7b), (380, 0x7c), (381, 0x7d), (382, 0x7e)] {
            check_frame(
                Event::WarlockSkillSuccess {
                    owner_id: 0x1234_5678,
                    skill_id,
                    serial: 0x8765_4321,
                    target_id: 0xabcd_ef01,
                },
                &[
                    0xe2, 0x78, 0x56, 0x34, 0x12, low, 1,
                    0x21, 0x43, 0x65, 0x87, 1, 0xef, 0xcd, 0xab,
                ],
            );
        }
        check_frame(
            Event::WarlockSkillSuccess { owner_id: 42, skill_id: 379, serial: 1, target_id: u32::MAX },
            &[0xe2, 42, 0, 0, 0, 0x7b, 1, 1, 0, 0, 0, 0xff, 0xff, 0xff, 0xff],
        );
    }

    #[test]
    fn warlock_skill_success_rejects_invalid_skills_and_zero_serial() {
        for (skill_id, serial, end) in [(378, 1, 7), (383, 1, 7), (381, 0, 11)] {
            let event = Event::WarlockSkillSuccess { owner_id: 1, skill_id, serial, target_id: 2 };
            assert_eq!(event.encode().unwrap_err().kind(), ErrorKind::InvalidInput);

            let mut bytes = [0xe2, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0];
            bytes[5..7].copy_from_slice(&skill_id.to_le_bytes());
            bytes[7..11].copy_from_slice(&serial.to_le_bytes());
            assert_eq!(frame_len(&bytes[..end]).unwrap_err().kind(), ErrorKind::InvalidData);
            assert_eq!(Event::decode(&bytes).unwrap_err().kind(), ErrorKind::InvalidData);
        }
    }

    #[test]
    fn monster_details_frames() {
        for auras in [vec![], vec![(532, 7), (98, 255)]] {
            let event = Event::MonsterDetails(MonsterDetails {
                unit_id: 0x1234_5678, life: [70_000, 90_000], resistances: [-100, 0, 95, 110, 32_000, 50],
                defense: 100_000, hits_you: 50, block: 75, auras,
            });
            let raw = event.encode().unwrap();
            assert_eq!(raw[..5], [MONSTER_DETAILS, 0x78, 0x56, 0x34, 0x12]);
            assert_eq!(frame_len(&raw[..raw.len() - 1]).unwrap(), None);
            assert_eq!(Event::decode(&raw).unwrap(), event);
        }
        let hands = Event::SheetHands(SheetHands {
            sides: [SheetHand { rating: 1, physical: [256, 512], percent: [-90, 300] }, SheetHand { rating: 2, ..Default::default() }],
            elements: [3, 4],
            other: None,
        });
        let Event::SheetHands(one) = hands else { unreachable!() };
        let two = Event::SheetHands(SheetHands { other: Some([one.sides[1], one.sides[0]]), ..one });
        for hands in [hands, two] {
            let raw = hands.encode().unwrap();
            assert_eq!((raw[0], raw.len()), (SHEET_HANDS, 89));
            assert_eq!(Event::decode(&raw).unwrap(), hands);
        }
        let many = Event::MonsterDetails(MonsterDetails { auras: vec![(1, 1); 5], ..Default::default() });
        assert!(many.encode().is_err());
    }

    #[test]
    fn monster_status_frames() {
        for (level, immunities) in [(0, 0), (91, 0x24), (255, 0x3f)] {
            check_frame(
                Event::MonsterStatus { unit_id: 0x1234_5678, level, immunities },
                &[0xe3, 0x78, 0x56, 0x34, 0x12, level, immunities],
            );
        }
    }

    #[test]
    fn monster_status_rejects_reserved_immunity_bits() {
        for immunities in [0x40, 0x80, 0xff] {
            let event = Event::MonsterStatus { unit_id: 42, level: 0, immunities };
            assert_eq!(event.encode().unwrap_err().kind(), ErrorKind::InvalidInput);
            let bytes = [0xe3, 42, 0, 0, 0, 0, immunities];
            assert_eq!(frame_len(&bytes).unwrap_err().kind(), ErrorKind::InvalidData);
            assert_eq!(Event::decode(&bytes).unwrap_err().kind(), ErrorKind::InvalidData);
        }
    }

    #[test]
    fn a_new_game_is_announced_to_its_host_and_to_the_others() {
        check_frame(Event::NewGame { yours: true }, &[0xf2, 1]);
        check_frame(Event::NewGame { yours: false }, &[0xf2, 0]);
        check_frame(Event::CheatRight { allowed: true }, &[0xf3, 1]);
        check_frame(Event::CheatRight { allowed: false }, &[0xf3, 0]);
        let lines = DebugLines { kind: 2, at: [5000, 6001], lines: vec![[-1, 0, 127, -128]] };
        check_frame(Event::DebugLines(lines), &[0xf4, 2, 4, 0, 0x88, 0x13, 0x71, 0x17, 0xff, 0, 0x7f, 0x80]);
        let many = DebugLines { lines: vec![[1; 4]; DebugLines::MOST + 1], ..Default::default() };
        assert_eq!(Event::DebugLines(many).encode().unwrap().len(), 8 + 4 * DebugLines::MOST);
    }

    #[test]
    fn hireling_speeds_frames() {
        for (attack_speed, cast_speed) in [(100u8, 0u8), (142, 0), (100, 100), (117, 127), (249, 175), (0, 255)] {
            let expected = [0xe7, 0x78, 0x56, 0x34, 0x12, attack_speed, cast_speed];
            check_frame(
                Event::HirelingSpeeds { unit_id: 0x1234_5678, attack_speed, cast_speed },
                &expected,
            );
        }
    }

    #[test]
    fn difficulty_scaling_events_and_requests() {
        for (custom, effective) in [(None, 1u8), (None, 4), (Some(1), 1), (Some(5), 5), (Some(8), 8)] {
            let expected = [0xe8, custom.unwrap_or(0), effective];
            check_frame(Event::DifficultyScaling { custom, effective_players: effective }, &expected);
        }
        for bad in [
            Event::DifficultyScaling { custom: Some(0), effective_players: 1 },
            Event::DifficultyScaling { custom: Some(9), effective_players: 1 },
            Event::DifficultyScaling { custom: None, effective_players: 0 },
            Event::DifficultyScaling { custom: None, effective_players: 9 },
        ] {
            assert_eq!(bad.encode().unwrap_err().kind(), ErrorKind::InvalidInput);
        }
        assert_eq!(Event::decode(&[0xe8, 0, 0]).unwrap_err().kind(), ErrorKind::InvalidData);
        assert_eq!(Event::decode(&[0xe8, 9, 1]).unwrap_err().kind(), ErrorKind::InvalidData);
        assert_eq!(Event::decode(&[0xe8, 0, 9]).unwrap_err().kind(), ErrorKind::InvalidData);

        for custom in [None, Some(1), Some(3), Some(8)] {
            let req = encode_difficulty_scaling_request(custom).unwrap();
            assert_eq!(req, [0xe8, custom.unwrap_or(0), 0]);
            assert_eq!(decode_difficulty_scaling_request(&req).unwrap(), custom);
        }
        assert_eq!(encode_difficulty_scaling_request(Some(0)).unwrap_err().kind(), ErrorKind::InvalidInput);
        assert_eq!(encode_difficulty_scaling_request(Some(9)).unwrap_err().kind(), ErrorKind::InvalidInput);
        assert_eq!(decode_difficulty_scaling_request(&[0xe8, 1, 1]).unwrap_err().kind(), ErrorKind::InvalidData);
        assert_eq!(decode_difficulty_scaling_request(&[0xe8, 9, 0]).unwrap_err().kind(), ErrorKind::InvalidData);
    }

    #[test]
    fn mod_message_frames_and_bounds() {
        check_frame(
            Event::ModMessage { channel_id: 1, payload: Vec::new() },
            &[0xec, 1, 0, 0, 0],
        );
        check_frame(
            Event::ModMessage { channel_id: 0x1234, payload: b"hello".to_vec() },
            &[0xec, 0x34, 0x12, 5, 0, b'h', b'e', b'l', b'l', b'o'],
        );
        let max_payload = vec![0xAB; MAX_MOD_MESSAGE_PAYLOAD];
        let encoded = encode_mod_message(42, &max_payload).unwrap();
        assert_eq!(encoded.len(), 5 + MAX_MOD_MESSAGE_PAYLOAD);
        assert_eq!(decode_mod_message(&encoded).unwrap(), (42, max_payload));
        assert_eq!(
            encode_mod_message(0, b"hi").unwrap_err().kind(),
            ErrorKind::InvalidInput
        );
        assert_eq!(
            encode_mod_message(1, &vec![0u8; MAX_MOD_MESSAGE_PAYLOAD + 1]).unwrap_err().kind(),
            ErrorKind::InvalidInput
        );
        assert_eq!(
            frame_len(&[0xec, 0, 0, 0, 0]).unwrap_err().kind(),
            ErrorKind::InvalidData
        );
        assert_eq!(
            frame_len(&[0xec, 1, 0, 0x01, 0x40]).unwrap_err().kind(),
            ErrorKind::InvalidData
        );
    }

    #[test]
    fn count_limits_are_inclusive_and_checked_before_narrowing() {
        let zone = |n| Event::TerrorZone(TerrorZone {
            enabled: true,
            zone_id: 1,
            expires_at: 0,
            levels: vec![TerrorLevel { level_id: 7, terror_level: 8 }; n],
        });
        let state = |n| Event::WarlockState(WarlockState {
            owner_id: 1,
            minions: vec![WarlockMinion { unit_id: 2, class_id: 3, skill_id: 4, skill_level: 5, bound: true }; n],
        });
        for (event, len) in [(zone(128), 399), (state(32), 326)] {
            let bytes = event.encode().unwrap();
            assert_eq!(bytes.len(), len);
            check_frame(event, &bytes);
        }
        for event in [zone(129), state(33), zone(256), state(256)] {
            assert_eq!(event.encode().unwrap_err().kind(), ErrorKind::InvalidInput);
        }
    }

    #[test]
    fn invalid_opcode_counts_and_flags_fail_as_soon_as_known() {
        for bytes in [
            &[0xdf][..],
            &[0xe0, 2],
            &[0xe0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 129],
            &[0xe1, 1, 0, 0, 0, 33],
            &[0xe1, 1, 0, 0, 0, 2, 3, 0, 0, 0, 4, 0, 5, 0, 6, 0xff],
        ] {
            assert_eq!(frame_len(bytes).unwrap_err().kind(), ErrorKind::InvalidData);
            assert_eq!(Event::decode(bytes).unwrap_err().kind(), ErrorKind::InvalidData);
        }
    }
}
