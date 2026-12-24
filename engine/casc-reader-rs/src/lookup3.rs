//! Bob Jenkins' lookup3 hash (`hashlittle`, `hashlittle2`), little-endian byte order, as written in his
//! public-domain `lookup3.c`. The local index files use it for their checksums.

fn mix(a: &mut u32, b: &mut u32, c: &mut u32) {
    *a = a.wrapping_sub(*c);
    *a ^= c.rotate_left(4);
    *c = c.wrapping_add(*b);
    *b = b.wrapping_sub(*a);
    *b ^= a.rotate_left(6);
    *a = a.wrapping_add(*c);
    *c = c.wrapping_sub(*b);
    *c ^= b.rotate_left(8);
    *b = b.wrapping_add(*a);
    *a = a.wrapping_sub(*c);
    *a ^= c.rotate_left(16);
    *c = c.wrapping_add(*b);
    *b = b.wrapping_sub(*a);
    *b ^= a.rotate_left(19);
    *a = a.wrapping_add(*c);
    *c = c.wrapping_sub(*b);
    *c ^= b.rotate_left(4);
    *b = b.wrapping_add(*a);
}

fn final_mix(a: &mut u32, b: &mut u32, c: &mut u32) {
    *c ^= *b;
    *c = c.wrapping_sub(b.rotate_left(14));
    *a ^= *c;
    *a = a.wrapping_sub(c.rotate_left(11));
    *b ^= *a;
    *b = b.wrapping_sub(a.rotate_left(25));
    *c ^= *b;
    *c = c.wrapping_sub(b.rotate_left(16));
    *a ^= *c;
    *a = a.wrapping_sub(c.rotate_left(4));
    *b ^= *a;
    *b = b.wrapping_sub(a.rotate_left(14));
    *c ^= *b;
    *c = c.wrapping_sub(b.rotate_left(24));
}

/// The common body: `(a, b, c)` start values in, `(b, c)` out.
fn hash(key: &[u8], mut a: u32, mut b: u32, mut c: u32) -> (u32, u32) {
    if key.is_empty() {
        return (b, c);
    }
    let word = |k: &[u8], i: usize| u32::from_le_bytes([k[i], k[i + 1], k[i + 2], k[i + 3]]);
    let mut k = key;
    while k.len() > 12 {
        a = a.wrapping_add(word(k, 0));
        b = b.wrapping_add(word(k, 4));
        c = c.wrapping_add(word(k, 8));
        mix(&mut a, &mut b, &mut c);
        k = &k[12..];
    }
    // The last 1 to 12 bytes, zero-padded.
    let mut tail = [0u8; 12];
    tail[..k.len()].copy_from_slice(k);
    a = a.wrapping_add(word(&tail, 0));
    b = b.wrapping_add(word(&tail, 4));
    c = c.wrapping_add(word(&tail, 8));
    final_mix(&mut a, &mut b, &mut c);
    (b, c)
}

/// `hashlittle(key, initval)`.
pub(crate) fn hashlittle(key: &[u8], initval: u32) -> u32 {
    let a = 0xdead_beef_u32.wrapping_add(key.len() as u32).wrapping_add(initval);
    hash(key, a, a, a).1
}

/// `hashlittle2(key, &pc, &pb)`: `pc` and `pb` are the seeds in and the two hashes out.
pub(crate) fn hashlittle2(key: &[u8], pc: &mut u32, pb: &mut u32) {
    let a = 0xdead_beef_u32.wrapping_add(key.len() as u32).wrapping_add(*pc);
    let (b, c) = hash(key, a, a, a.wrapping_add(*pb));
    *pc = c;
    *pb = b;
}
