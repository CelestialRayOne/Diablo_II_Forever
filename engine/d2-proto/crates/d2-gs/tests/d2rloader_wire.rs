//! The D2RLoader profile on the wire. Expected bytes come from the format description (D2RLoader 1.4.2 test vectors
//! P1-P10) or are written by hand here.

#![cfg(all(feature = "client", feature = "server"))]

use d2_gs::d2gs::{WorldEvent, decode_world_for_profile, decode_world_typed_for_profile};
use d2_gs::d2gs_messages::{FrameLen, ServerMessage, s2c, s2c_frame_len_for_profile};
use d2_gs::d2r::{
    CAP_D2RLOADER, CAP_WIDE_STATS, D2RLOADER_CAPABILITIES, D2RLOADER_STASH_CAPABILITIES, EXTENDED_CAPABILITIES, Profile,
    REQUIRED_CAPABILITIES,
};
use d2_gs::item_commands::{ItemGuid, ItemStat, encode_item_stat_for_profile, parse_item_stat_for_profile};
use d2_gs::unit_states::{
    SendWidth, StateError, StateMessage, StateStat, UnitStates, decode_state_group, decode_state_message_for_profile,
};
use d2_tables::DataProfile::{self, D2r34Extended, D2r34Vanilla, D2rLoader, Legacy114d};

const fn w(bits: u8, param_bits: u8, signed: bool) -> Option<SendWidth> {
    Some(SendWidth { bits, param_bits, signed })
}

fn width(stat: u16) -> Option<SendWidth> {
    match stat {
        0 => w(8, 0, false),
        1 => w(4, 0, true),
        2 => w(7, 0, false),
        195 => w(7, 20, false),
        32767 => w(32, 1, true),
        _ => None,
    }
}

fn stat(stat: u16, param: u32, value: i32) -> StateStat {
    StateStat { stat, param, value }
}

fn set(state: u16, stats: Vec<StateStat>) -> StateMessage {
    StateMessage::Set { unit_type: 1, unit_id: 7, state, stats }
}

fn frames(message: &StateMessage) -> Vec<Vec<u8>> {
    message.to_frames(D2rLoader, width).unwrap()
}

fn decode(frame: &[u8]) -> Result<(StateMessage, usize), StateError> {
    decode_state_message_for_profile(frame, D2rLoader, width)
}

#[test]
fn item_stat_updates_match_the_reference_vectors() {
    // P1: item 5 at bits 1..9, flag at 9, stat 72 at 10..26, value 40 at 27..35 (bits 30 and 32 set), layer at 35..67.
    let frame = encode_item_stat_for_profile(ItemGuid(5), true, 72, 40, 0, D2rLoader).unwrap();
    assert_eq!(frame, [62, 11, 0x0A, 0x22, 0x01, 0x40, 0x01, 0, 0, 0, 0]);
    let expected = ItemStat { item: ItemGuid(5), stat: 72, value: 40, layer: 0 };
    assert_eq!(parse_item_stat_for_profile(&frame, D2rLoader), Some(expected));
    // P3: a padding bit set. P4: the length byte is not the frame's length.
    let mut bad = frame.clone();
    bad[10] |= 0x80;
    assert_eq!(parse_item_stat_for_profile(&bad, D2rLoader), None);
    let mut bad = frame.clone();
    bad[1] = 12;
    assert_eq!(parse_item_stat_for_profile(&bad, D2rLoader), None);
    // P5: the first stat id that is too large. P2: a 32-bit unit id. Charges: skill 1500, level 63 as a wide layer.
    assert_eq!(encode_item_stat_for_profile(ItemGuid(5), true, 32768, 1, 0, D2rLoader), None);
    for (item, stat, value, layer) in [(70_000, 72, 40, 0), (u32::MAX, 32767, u32::MAX, u32::MAX), (300, 204, 5, 1500 << 6 | 63)] {
        let frame = encode_item_stat_for_profile(ItemGuid(item), false, stat, value, layer, D2rLoader).unwrap();
        assert!(frame.len() <= 32);
        let want = ItemStat { item: ItemGuid(item), stat, value, layer };
        assert_eq!(parse_item_stat_for_profile(&frame, D2rLoader), Some(want));
        for cut in 0..frame.len() {
            assert_eq!(parse_item_stat_for_profile(&frame[..cut], D2rLoader), None);
        }
    }
    // The other profiles keep their 16-bit layer and refuse a wider one.
    for profile in [Legacy114d, D2r34Vanilla, D2r34Extended] {
        assert!(encode_item_stat_for_profile(ItemGuid(5), true, 204, 1, 0xFFFF, profile).is_some());
        assert_eq!(encode_item_stat_for_profile(ItemGuid(5), true, 204, 1, 0x1_0000, profile), None);
    }
}

#[test]
fn state_messages_match_the_reference_vectors() {
    // Stat 0 in 6 bits, no parameter in 1, the value 5 in 7 and the list end in 6.
    let p7 = [0xA8, 1, 12, 9, 0, 7, 0, 0, 0, 0x04, 0x28, 0];
    let message = set(9, vec![stat(0, 0, 5)]);
    assert_eq!(frames(&message), [p7.to_vec()]);
    assert_eq!(decode(&p7), Ok((message, 12)));
    // No width of the table applies: a value past its 4 bits and a stat without a row arrive whole.
    let unclamped = set(9, vec![stat(1, 0, -20), stat(500, 3, 70_000)]);
    assert_eq!(decode(&frames(&unclamped)[0]).unwrap().0, unclamped);
    // A set padding bit after 20 bits.
    let mut p10 = frames(&set(9, vec![stat(2, 0, 5)])).remove(0);
    assert_eq!(p10.len(), 12);
    assert!(decode(&p10).is_ok());
    p10[11] |= 0x80;
    assert_eq!(decode(&p10), Err(StateError::TrailingData));

    // Every limit at once: state 32767, stat 32767, a parameter of 32 bits although the table declares one bit.
    let top = set(32767, vec![stat(195, 1500 << 6 | 20, 100), stat(32767, u32::MAX, i32::MIN)]);
    assert_eq!(decode(&frames(&top)[0]).unwrap().0, top);
    assert_eq!(set(32768, vec![]).to_frames(D2rLoader, width), Err(StateError::StateOutOfRange(32768)));
    assert_eq!(set(9, vec![stat(32768, 0, 0)]).to_frames(D2rLoader, width), Err(StateError::InvalidStat(32768)));
    let mut bad = frames(&set(9, vec![])).remove(0);
    bad[4] = 0x80;
    assert_eq!(decode(&bad), Err(StateError::StateOutOfRange(0x8009)));

    // A state without stats is an empty list; a state that ended has its own 8-byte form.
    let on = StateMessage::On { unit_type: 1, unit_id: 7, state: 300 };
    assert_eq!(frames(&on), [vec![0xA8, 1, 10, 44, 1, 7, 0, 0, 0, 0]]);
    assert_eq!(decode(&frames(&on)[0]).unwrap().0, set(300, vec![]));
    let off = StateMessage::Off { unit_type: 1, unit_id: 7, state: 300 };
    assert_eq!(frames(&off), [vec![0xA9, 1, 7, 0, 0, 0, 44, 1]]);
    assert_eq!(decode(&frames(&off)[0]), Ok((off, 8)));

    // The longest list has 244 bytes; one stat more does not fit.
    let list = |n: usize| set(1, vec![stat(0, 0, 1); n]).to_frames(D2rLoader, width);
    assert_eq!(list(139).unwrap()[0].len(), 9 + (139 * 14 + 6) / 8);
    assert_eq!(list(140), Err(StateError::PacketTooLong));

    // The other profiles refuse a state id that their byte cannot hold.
    for profile in [Legacy114d, D2r34Vanilla, D2r34Extended] {
        assert_eq!(on.to_frames(profile, width), Err(StateError::StateOutOfRange(300)));
    }
    assert!(set(9, vec![]).to_server_message_for_profile(D2rLoader, width).is_err());
}

#[test]
fn a_unit_with_every_state_is_announced_and_tracked() {
    let states: Vec<_> = (0..733u16).map(|s| (s, (s % 2 == 0).then(|| vec![stat(0, 0, 1)]))).collect();
    let all = StateMessage::All { unit_type: 1, unit_id: 7, states };
    let sent = frames(&all);
    assert_eq!(sent.len(), 734);
    assert_eq!(sent[0], [0xAA, 1, 7, 0, 0, 0, 0xDD, 2]);

    let mut unit = UnitStates::new(1, 7);
    unit.apply(&set(9000, vec![]));
    assert_eq!(unit.stats(), None);
    for (i, frame) in sent.iter().enumerate() {
        assert_eq!(unit.stats(), None, "complete only after the last of {i}");
        unit.apply(&decode(frame).unwrap().0);
    }
    assert_eq!(unit.stats().unwrap().len(), 367);
    assert!(unit.has(732) && !unit.has(9000));
    unit.apply(&StateMessage::Off { unit_type: 1, unit_id: 7, state: 732 });
    assert_eq!(unit.observe_state(732), Some(None));
    unit.apply(&StateMessage::Reset { unit_type: 1, unit_id: 7, count: 0 });
    assert_eq!(unit.stats(), Some(vec![]));
}

#[test]
fn the_stream_decoder_delivers_all_states_of_a_unit_as_one_event() {
    let states: Vec<_> = (0..733u16).map(|s| (s, (s % 2 == 0).then(|| vec![stat(0, 0, 1)]))).collect();
    let all = StateMessage::All { unit_type: 1, unit_id: 7, states };
    let group = frames(&all).concat();
    let mut stream = group.clone();
    stream.push(0x04);
    for decode in [decode_world_for_profile, decode_world_typed_for_profile] {
        let (event, used) = decode(&stream, D2rLoader).unwrap().unwrap();
        assert_eq!((&event, used), (&WorldEvent::UnitState(group.clone()), group.len()));
        for cut in (0..group.len()).step_by(7).chain([group.len() - 1]) {
            assert_eq!(decode(&group[..cut], D2rLoader).unwrap(), None, "cut {cut}");
        }
    }
    assert_eq!(decode_state_group(&group, D2rLoader, width), Ok((all, group.len())));

    // A frame of something else inside the group ends it: the rest of the stream stays readable, the states are lost.
    let reset = frames(&StateMessage::Reset { unit_type: 1, unit_id: 7, count: 2 }).remove(0);
    let one = frames(&set(9, vec![])).remove(0);
    let other = StateMessage::Set { unit_type: 1, unit_id: 8, state: 9, stats: vec![] };
    let off = StateMessage::Off { unit_type: 1, unit_id: 7, state: 9 };
    for next in [vec![0x04], frames(&other).remove(0), frames(&off).remove(0)] {
        let stream = [reset.clone(), one.clone(), next].concat();
        let (event, used) = decode_world_for_profile(&stream, D2rLoader).unwrap().unwrap();
        assert_eq!((event, used), (WorldEvent::UnitState(stream[..used].to_vec()), reset.len() + one.len()));
        assert_eq!(decode_state_group(&stream[..used], D2rLoader, width), Err(StateError::Truncated));
        assert!(decode_world_for_profile(&stream[used..], D2rLoader).unwrap().is_some());
    }
}

/// The stream decoder cuts each frame at its own end, and waits for the rest of a partial one.
fn check_stream(frame: &[u8], profile: DataProfile, check: impl Fn(&WorldEvent)) {
    let mut stream = frame.to_vec();
    stream.push(0x04);
    assert_eq!(s2c_frame_len_for_profile(&stream, profile), FrameLen::Complete(frame.len()));
    for decode in [decode_world_for_profile, decode_world_typed_for_profile] {
        let (event, used) = decode(&stream, profile).unwrap().unwrap();
        assert_eq!(used, frame.len());
        check(&event);
        assert_eq!(decode(&stream[used..], profile).unwrap(), Some((WorldEvent::LoadComplete, 1)));
        for cut in 0..frame.len() {
            assert_eq!(decode(&frame[..cut], profile).unwrap(), None, "cut {cut}");
        }
    }
}

#[test]
fn the_stream_decoder_frames_wide_states_and_items() {
    for message in [
        set(733, vec![stat(195, 1500 << 6, 3)]),
        StateMessage::Off { unit_type: 1, unit_id: 7, state: 733 },
        StateMessage::Reset { unit_type: 1, unit_id: 7, count: 0 },
    ] {
        let frame = frames(&message).remove(0);
        check_stream(&frame, D2rLoader, |event| assert_eq!(*event, WorldEvent::UnitState(frame.clone())));
    }
    let settled = d2_gs::d2rloader_frames::Settled { orders: 0x1234, x: 5150, y: 4443 };
    check_stream(&settled.frame(), D2rLoader, |event| {
        assert_eq!(*event, WorldEvent::Settled { orders: 0x1234, position: d2_gs::d2gs::Position { x: 5150, y: 4443 } });
    });
    for bad in [&[0xA8, 0, 9, 1, 0, 1, 0, 0, 0][..], &[0xA8, 0, 254, 1][..]] {
        assert!(decode_world_for_profile(bad, D2rLoader).is_err());
    }

    // An item packet above 255 bytes: identified unique axe, row 40000, then 600 stream bytes the header decoder skips.
    let mut bits = d2_bits::Writer::default();
    for (value, width) in [
        (0x10, 32), (101, 10), (3, 3), (100, 16), (200, 16), (u64::from(u32::from_le_bytes(*b"hax ")), 32),
        (0, 3), (99, 7), (7, 4), (0, 1), (1, 1), (0x8000, 16), (40_000, 16),
    ] {
        bits.bits(value, width);
    }
    let mut bits = bits.finish();
    bits.resize(600, 0);
    let world = ServerMessage::ItemWorld(s2c::ItemWorld { action: 0, component: 5, item_id: 9, bits: bits.clone() });
    let owned = ServerMessage::ItemOwned(s2c::ItemOwned {
        action: 6, component: 5, item_id: 9, owner_type: 0, owner_id: 77, bits,
    });
    for (message, header) in [(world, 9), (owned, 14)] {
        let frame = message.frame_for_profile(D2rLoader).unwrap();
        assert_eq!(frame.len(), header + 600);
        assert_eq!(usize::from(u16::from_le_bytes([frame[2], frame[3]])), frame.len());
        assert_eq!(ServerMessage::decode_for_profile(&frame, D2rLoader).unwrap(), message);
        assert_eq!(message.frame_for_profile(D2r34Vanilla), None, "too long for an 8-bit length");
        check_stream(&frame, D2rLoader, |event| {
            let WorldEvent::Item(packet) = event else { panic!("{event:?}") };
            assert_eq!((usize::from(packet.length), packet.component, packet.item_id), (frame.len(), 5, 9));
            assert_eq!(packet.owner.map(|o| o.unit_id), (header == 14).then_some(77));
            let header = packet.item.complete.as_ref().unwrap();
            assert_eq!((header.item_level, header.auto_affix), (99, Some(0x8000)));
            let row = packet.item.quality_data.as_ref().unwrap().quality_row().unwrap();
            assert_eq!(row.row(), Some(40_000));
        });
    }
    let long = ServerMessage::ItemWorld(s2c::ItemWorld { bits: vec![0; d2_items::items::D2RLOADER_MAX_ITEM_PACKET_LEN], ..Default::default() });
    assert_eq!(long.frame_for_profile(D2rLoader), None, "larger than a hosted item may be");
}

#[test]
fn vitals_above_15_bits_reach_the_client_whole() {
    use d2_gs::d2gs::Position;
    use d2_gs::d2gs_send::vitals_for_profile;
    use d2_gs::d2rloader_frames::WideVitals;
    let v = WideVitals {
        life: 338_933,
        mana: 0x7F_FFFF,
        stamina: 40_000,
        potion_life: 100,
        potion_mana: 7,
        x: 0x1234,
        y: 0x5678,
        offset_x: 0xFF,
        offset_y: 2,
    };
    let send = |op| vitals_for_profile(D2rLoader, op, &v).unwrap();
    assert_eq!(send(0x18), [0x18, 0xF5, 0x2B, 5, 0xFF, 0xFF, 0x7F, 0x40, 0x9C, 0, 100, 7, 0x34, 0x12, 0x78, 0x56, 0xFF, 2]);
    assert_eq!(send(0x95), [0x95, 0xF5, 0x2B, 5, 0xFF, 0xFF, 0x7F, 0x40, 0x9C, 0, 0x34, 0x12, 0x78, 0x56, 0xFF, 2]);
    assert_eq!(send(0x96), [0x96, 0x40, 0x9C, 0, 0x34, 0x12, 0x78, 0x56, 0xFF, 2]);
    let position = Position { x: 0x1234, y: 0x5678 };
    check_stream(&send(0x18), D2rLoader, |e| assert_eq!(e, &WorldEvent::WideVitalsPrediction(v)));
    check_stream(&send(0x95), D2rLoader, |e| {
        assert_eq!(e, &WorldEvent::Vitals { life: 338_933, mana: 0x7F_FFFF, stamina: 40_000, position });
    });
    check_stream(&send(0x96), D2rLoader, |e| {
        assert_eq!(e, &WorldEvent::WalkVerified { position, stamina: 40_000, target_offset: [-1, 2] });
    });
    // The typed messages take the same form in this profile, and keep the 15-bit one in the others.
    let typed = [
        ServerMessage::VitalsPrediction(s2c::VitalsPrediction { life: 5, mana: 6, stamina: 7, potion_life: 8, x: 9, ..Default::default() }),
        ServerMessage::Vitals(s2c::Vitals { life: 5, mana: 6, stamina: 7, y: 9, ..Default::default() }),
        ServerMessage::WalkVerify(s2c::WalkVerify { stamina: 7, x: 9, offset_y: 3, ..Default::default() }),
    ];
    for message in typed {
        let frame = message.frame_for_profile(D2rLoader).unwrap();
        let wide = WideVitals::from_frame(&frame).unwrap();
        assert_eq!(wide.stamina, 7);
        assert_eq!(wide.frame(frame[0]).unwrap(), frame);
        for profile in [Legacy114d, D2r34Vanilla, D2r34Extended] {
            assert_eq!(message.frame_for_profile(profile).unwrap(), message.encode());
            assert_eq!(vitals_for_profile(profile, frame[0], &wide).unwrap(), message.encode());
        }
    }
    assert_eq!(WideVitals::from_frame(&send(0x95)[..15]), None);
    assert_eq!(v.frame(0x97), None);
}

#[test]
fn the_capability_bit_selects_the_profile_and_needs_wide_stats() {
    assert_eq!(CAP_D2RLOADER, 4096);
    for capabilities in [D2RLOADER_CAPABILITIES, D2RLOADER_STASH_CAPABILITIES] {
        let profile = Profile::new(95032, capabilities);
        assert!(profile.validate().is_ok());
        assert_eq!(profile.data_profile(), D2rLoader);
        assert_eq!((profile.stat_id_bits(), profile.stat_id_terminator()), (16, 0xFFFF));
        assert_eq!(profile.shared_stash(), capabilities == D2RLOADER_STASH_CAPABILITIES);
        for data_profile in [D2r34Vanilla, D2r34Extended, D2rLoader] {
            assert_eq!(profile.with_data_profile(data_profile).data_profile(), data_profile);
            assert_eq!(profile.with_data_profile(data_profile).with_data_profile(D2rLoader), profile);
        }
    }
    assert_eq!(Profile::new(95032, EXTENDED_CAPABILITIES).data_profile(), D2r34Extended);
    assert!(Profile::new(95032, REQUIRED_CAPABILITIES | CAP_D2RLOADER).validate().is_err());
    assert!(Profile::new(95032, REQUIRED_CAPABILITIES | CAP_D2RLOADER | CAP_WIDE_STATS).validate().is_ok());
}

/// Mods see and rewrite the wide packets in both of their forms.
#[cfg(feature = "serde")]
#[test]
fn mod_packets_round_trip_wide_states_and_long_items() {
    use d2_gs::mod_packets::{
        ModPacketTables, binary, decode_s2c_frame_to_json_with_tables, encode_s2c_bytes_from_json_with_tables,
    };

    struct Tables;
    impl ModPacketTables for Tables {
        fn state_stat_width(&self, stat: u16) -> Option<SendWidth> {
            width(stat)
        }
        fn data_profile(&self) -> DataProfile {
            D2rLoader
        }
    }
    let item = ServerMessage::ItemOwned(s2c::ItemOwned { action: 6, item_id: 9, bits: vec![0xA5; 700], ..Default::default() });
    let mut all: Vec<Vec<u8>> = vec![item.frame_for_profile(D2rLoader).unwrap()];
    for message in [
        set(700, vec![stat(195, 1500 << 6 | 20, 100), stat(32767, 7, -3)]),
        set(700, vec![]),
        StateMessage::Off { unit_type: 1, unit_id: 7, state: 700 },
        StateMessage::Reset { unit_type: 1, unit_id: 7, count: 733 },
    ] {
        all.extend(frames(&message));
    }
    let vitals = d2_gs::d2rloader_frames::WideVitals { life: 338_933, mana: 70_000, stamina: 9, potion_mana: 4, ..Default::default() };
    all.extend([0x18, 0x95, 0x96].map(|op| vitals.frame(op).unwrap()));
    for frame in &all {
        let (op, json) = decode_s2c_frame_to_json_with_tables(frame, Some(&Tables)).unwrap();
        assert_eq!(encode_s2c_bytes_from_json_with_tables(&json, Some(&Tables)).unwrap(), (op, frame.clone()));
        let (op, bin) = binary::decode_s2c_frame_to_bin_with_tables(frame, Some(&Tables)).unwrap();
        assert_eq!(binary::encode_s2c_bytes_from_bin_with_tables(&bin, Some(&Tables)).unwrap(), (op, frame.clone()));
    }
    let (_, mut json) = decode_s2c_frame_to_json_with_tables(&all[1], Some(&Tables)).unwrap();
    assert_eq!(json["SetState"]["state"], 700);
    json["SetState"]["state"] = 32768.into();
    assert!(encode_s2c_bytes_from_json_with_tables(&json, Some(&Tables)).is_err());
}
