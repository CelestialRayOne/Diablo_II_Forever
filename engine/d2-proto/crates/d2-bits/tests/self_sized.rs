//! Numbers that store their own size.

use d2_bits::{
    Reader, Writer,
    self_sized::{ID, LIST_END_BITS, OPTIONAL, SIGNED, UNSIGNED, encode},
};

fn trip(value: i64, kind: u32) -> u32 {
    let mut w = Writer::default();
    w.bits(1, 1);
    w.bits_checked(value as u64, kind, "number").unwrap();
    let bits = w.bit_pos() as u32 - 1;
    w.bits(0b101, 3);
    let bytes = w.finish();
    let mut r = Reader::new(&bytes);
    r.bits(1).unwrap();
    assert_eq!(r.bits(kind).unwrap(), value as u64, "{value} as {kind}");
    assert_eq!(r.bits(3).unwrap(), 0b101);
    assert_eq!(encode(value as u64, kind).unwrap().1, bits);
    bits
}

#[test]
fn every_size_reads_back_and_small_numbers_stay_small() {
    for shift in 0..32 {
        for near in [-1, 0, 1] {
            let v = (1i64 << shift) + near;
            trip(v, UNSIGNED);
            trip(v, OPTIONAL);
            trip(v.min(i32::MAX.into()), SIGNED);
            trip((-v).max(i32::MIN.into()), SIGNED);
        }
    }
    trip(u32::MAX.into(), UNSIGNED);
    trip(i32::MIN.into(), SIGNED);
    for id in 0..=0xFFFF {
        trip(id, ID);
    }
    assert_eq!(trip(0, OPTIONAL), 1);
    assert_eq!((trip(7, SIGNED), trip(-8, SIGNED), trip(100, SIGNED)), (7, 7, 11));
    assert_eq!(trip(0xFFFF, ID) as usize, LIST_END_BITS);
    assert_eq!((trip(14, ID), trip(254, ID), trip(1115, ID), trip(32767, ID)), (6, 10, 14, 18));
}

#[test]
fn a_number_past_its_range_is_refused() {
    for (value, kind) in [(1i64 << 32, UNSIGNED), (1 << 32, OPTIONAL), (1 << 31, SIGNED), (-(1 << 31) - 1, SIGNED), (0x1_0000, ID)] {
        assert!(Writer::default().bits_checked(value as u64, kind, "number").is_err(), "{value} as {kind}");
    }
}
