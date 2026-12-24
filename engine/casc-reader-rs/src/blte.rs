//! BLTE frames: `BLTE`, a 4-byte header size, then either one headerless chunk or a chunk table (flags byte
//! 0x0f, 3-byte count, and per chunk the encoded size, the decoded size and the MD5 of the encoded chunk).
//! A chunk is a mode byte and its data: `N` raw, `Z` zlib. Other modes (encrypted, recursive, LZ4) are
//! refused.
use super::io::ReadAt;
use super::*;
use flate2::{Decompress, FlushDecompress, Status};
use md5::Md5;
use std::cell::Cell;
use std::io::Write;

/// Bytes of the buffer each thread keeps for the next encoded frame at most.
pub(crate) const KEEP: usize = 8 << 20;

thread_local! {
    static SPARE: Cell<Vec<u8>> = const { Cell::new(Vec::new()) };
}

/// A buffer for an encoded frame. Each thread keeps one buffer of up to [`KEEP`] bytes between reads, so
/// that a read does not allocate (and fault in) fresh memory each time.
pub(crate) struct Buffer(Vec<u8>);

impl Buffer {
    /// `n` bytes; `None` if they cannot be allocated.
    pub fn zeroed(n: usize) -> Option<Self> {
        let mut v = if n <= KEEP { SPARE.try_with(Cell::take).unwrap_or_default() } else { Vec::new() };
        if v.capacity() < n {
            v = Vec::new();
            v.try_reserve_exact(n).ok()?;
        }
        // Only bytes beyond the previous length are written here; every byte is overwritten by the read.
        v.resize(n, 0);
        Some(Self(v))
    }
}

impl Drop for Buffer {
    fn drop(&mut self) {
        let v = std::mem::take(&mut self.0);
        if v.capacity() <= KEEP {
            let _ = SPARE.try_with(|spare| {
                let other = spare.take();
                spare.set(if other.capacity() > v.capacity() { other } else { v });
            });
        }
    }
}

impl std::ops::Deref for Buffer {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        &self.0
    }
}

impl std::ops::DerefMut for Buffer {
    fn deref_mut(&mut self) -> &mut [u8] {
        &mut self.0
    }
}

/// Encoded and decoded bytes admitted for one decode, before anything is allocated for it.
pub(crate) struct Admission {
    input: usize,
    output: usize,
}

/// Admits a metadata decode against the structural work budget.
pub(crate) fn admit(input: usize, output: usize, w: &mut Work) -> Result<Admission> {
    w.add(input.checked_add(output).ok_or(Error::Limit("read and decode size overflow"))?)?;
    Ok(Admission { input, output })
}

/// The encoded and decoded byte budgets of one file read (shared by its spans).
pub(crate) struct AssetPayload {
    encoded_left: usize,
    decoded_left: usize,
}

impl AssetPayload {
    pub fn new(encoded_limit: usize, decoded_limit: usize) -> Self {
        Self { encoded_left: encoded_limit, decoded_left: decoded_limit }
    }

    pub fn admit(&mut self, input: usize, output: usize) -> Result<Admission> {
        let encoded_left = self.encoded_left.checked_sub(input).ok_or(Error::Limit("encoded bytes of one read"))?;
        let decoded_left = self.decoded_left.checked_sub(output).ok_or(Error::Limit("decoded bytes of one read"))?;
        self.encoded_left = encoded_left;
        self.decoded_left = decoded_left;
        Ok(Admission { input, output })
    }
}

/// Decodes an admitted frame.
#[allow(clippy::too_many_arguments)]
pub(crate) fn decode_admitted(
    input: &[u8],
    ekey: &Key,
    ckey: Option<Key>,
    expected: usize,
    cap: usize,
    l: Limits,
    verify: bool,
    credit: &Admission,
) -> Result<Vec<u8>> {
    if credit.input != input.len() || credit.output != expected {
        return Err(corrupt("decode differs from its admission"));
    }
    decode_impl(input, ekey, ckey, expected, cap, l, verify)
}

/// Decodes an admitted metadata frame with every check, the chunks of a large frame on several threads. The
/// content key is left to the caller.
pub(crate) fn decode_metadata(
    input: &[u8],
    ekey: &Key,
    expected: usize,
    cap: usize,
    l: Limits,
    credit: &Admission,
) -> Result<Vec<u8>> {
    if credit.input != input.len() || credit.output != expected {
        return Err(corrupt("decode differs from its admission"));
    }
    decode_with(input, ekey, None, expected, cap, l, true, true)
}

/// Admits and decodes a frame.
#[cfg(test)]
pub(crate) fn decode(
    input: &[u8],
    ekey: &Key,
    ckey: Option<Key>,
    expected: usize,
    cap: usize,
    l: Limits,
    w: &mut Work,
) -> Result<Vec<u8>> {
    if input.len() > l.encoded_span || expected > cap || expected > l.output {
        return Err(Error::Limit("BLTE input or output"));
    }
    let credit = admit(input.len(), expected, w)?;
    decode_admitted(input, ekey, ckey, expected, cap, l, true, &credit)
}

/// Decodes `input` to exactly `expected` bytes. Before any output is allocated, the chunk table must cover
/// the input exactly and declare `expected` decoded bytes, and every chunk must have a known mode. Each zlib
/// chunk must end exactly at its declared size. With `verify`, the header (or the whole headerless frame)
/// must also hash to `ekey`, every chunk must match its MD5 and the output must hash to `ckey`.
pub(crate) fn decode_impl(
    input: &[u8],
    ekey: &Key,
    ckey: Option<Key>,
    expected: usize,
    cap: usize,
    l: Limits,
    verify: bool,
) -> Result<Vec<u8>> {
    decode_with(input, ekey, ckey, expected, cap, l, verify, false)
}

/// [`decode_impl`]; with `threads`, the chunks of a large frame are checked and decoded on several threads
/// (the result and the first error are the same).
#[allow(clippy::too_many_arguments)]
pub(crate) fn decode_with(
    input: &[u8],
    ekey: &Key,
    ckey: Option<Key>,
    expected: usize,
    cap: usize,
    l: Limits,
    verify: bool,
    threads: bool,
) -> Result<Vec<u8>> {
    if input.len() > l.encoded_span || expected > cap || expected > l.output {
        return Err(Error::Limit("BLTE input or output"));
    }
    if slice(input, 0, 4)? != b"BLTE" {
        return Err(corrupt("BLTE signature"));
    }
    let header = be(slice(input, 4, 4)?) as usize;
    let hashed = if header == 0 { input } else { slice(input, 0, header)? };
    if verify && md5(hashed) != *ekey {
        return Err(corrupt("BLTE frame differs from its encoding key"));
    }
    let chunks = chunk_table(hashed, input.len(), expected, cap, l)?;
    let threads = threads && input.len() >= par::LARGE && chunks.len() > 1;
    // The chunk checksums are computed on several threads first.
    let sums: Option<Vec<bool>> = (verify && threads).then(|| {
        let min = (chunks.len() * par::LARGE / 4 / input.len()).max(1);
        let sum = |&(at, n, _, checksum): &(usize, usize, usize, Option<Key>)| {
            checksum.is_none_or(|h| input.get(at..at + n).is_some_and(|data| md5(data) == h))
        };
        par::groups(&chunks, min, |part| part.iter().map(sum).collect::<Vec<_>>()).concat()
    });
    for (i, &(at, n, out, checksum)) in chunks.iter().enumerate() {
        let data = slice(input, at, n)?;
        let sound = match &sums {
            Some(sums) => sums[i],
            None => !verify || checksum.is_none_or(|h| md5(data) == h),
        };
        if !sound {
            return Err(corrupt("BLTE chunk checksum"));
        }
        check_mode(data.first().copied(), n, out)?;
    }
    if threads {
        return decode_chunks(input, &chunks, expected, ckey.filter(|_| verify));
    }
    // Every chunk decodes straight into its place at the end of the output, without filling the output
    // first. The output has room for one byte more than the file: a zlib chunk may write past its declared
    // size (into the room of the chunks after it, or the spare byte), so a stream that decodes to more is
    // detected without a separate buffer.
    let room = expected.checked_add(1).ok_or(Error::Limit("BLTE output size overflow"))?;
    let mut output = Vec::new();
    output.try_reserve_exact(room).map_err(|_| Error::Limit("BLTE output allocation"))?;
    let mut z = Decompress::new(true);
    for (at, n, out, _) in chunks {
        let data = slice(input, at, n)?;
        let end = output.len() + out;
        if data[0] == b'N' {
            output.extend_from_slice(&data[1..]);
        } else {
            z.reset(true);
            let status = z
                .decompress_vec(&data[1..], &mut output, FlushDecompress::Finish)
                .map_err(|e| corrupt(format!("zlib: {e}")))?;
            if status != Status::StreamEnd
                || z.total_out() != out as u64
                || z.total_in() != data.len() as u64 - 1
                || output.len() != end
            {
                return Err(corrupt("zlib chunk differs from its declared size"));
            }
        }
    }
    if output.len() != expected || (verify && ckey.is_some_and(|k| md5(&output) != k)) {
        return Err(corrupt("decoded file differs from its size or content key"));
    }
    Ok(output)
}

/// One chunk of a frame: its start in the frame, its encoded and decoded sizes and, from a chunk table, the
/// MD5 of its encoded bytes.
type Chunk = (usize, usize, usize, Option<Key>);

/// The chunks of a frame of `len` bytes. `head` is the start of the frame: its first 8 bytes for a frame
/// without a chunk table, the whole chunk table otherwise. The chunks must cover the frame exactly and
/// declare `expected` decoded bytes, at most `cap`.
fn chunk_table(head: &[u8], len: usize, expected: usize, cap: usize, l: Limits) -> Result<Vec<Chunk>> {
    let header = be(slice(head, 4, 4)?) as usize;
    let mut chunks = Vec::new();
    if header == 0 {
        chunks.push((8, len.checked_sub(8).ok_or_else(|| corrupt("BLTE size"))?, expected, None));
        return Ok(chunks);
    }
    if slice(head, 8, 1)? != [15] {
        return Err(corrupt("BLTE chunk table flags"));
    }
    let count = be(slice(head, 9, 3)?) as usize;
    if count == 0 || count > l.chunks {
        return Err(Error::Limit("BLTE chunk count"));
    }
    if count.checked_mul(24).and_then(|n| n.checked_add(12)) != Some(header) {
        return Err(corrupt("BLTE header size differs from its chunk count"));
    }
    let mut at = header;
    let mut decoded = 0usize;
    chunks.try_reserve_exact(count).map_err(|_| Error::Limit("BLTE chunk table allocation"))?;
    for i in 0..count {
        let row = slice(head, 12 + i * 24, 24)?;
        let compressed = be(&row[..4]) as usize;
        let output = be(&row[4..8]) as usize;
        if compressed == 0 {
            return Err(corrupt("empty BLTE chunk"));
        }
        if at.checked_add(compressed).ok_or(Error::Limit("offset overflow"))? > len {
            return Err(corrupt("truncated extent"));
        }
        decoded = decoded.checked_add(output).ok_or(Error::Limit("BLTE decoded size overflow"))?;
        if decoded > cap || decoded > expected {
            return Err(Error::Limit("BLTE declared output"));
        }
        let hash: Key = row[8..24].try_into().expect("16 bytes");
        chunks.push((at, compressed, output, Some(hash)));
        at = at.checked_add(compressed).ok_or(Error::Limit("BLTE encoded size overflow"))?;
    }
    if at != len || decoded != expected {
        return Err(corrupt("BLTE chunks do not cover the frame or the decoded size"));
    }
    Ok(chunks)
}

/// The mode of a chunk of `n` encoded and `out` decoded bytes: raw (`N`, one byte more than it decodes to)
/// or zlib (`Z`).
fn check_mode(mode: Option<u8>, n: usize, out: usize) -> Result<()> {
    match mode {
        Some(b'N') if n - 1 != out => Err(corrupt("raw BLTE chunk size")),
        Some(b'N' | b'Z') => Ok(()),
        Some(mode) => Err(Error::Unsupported(format!("BLTE chunk mode {mode:#04x}"))),
        None => Err(corrupt("BLTE chunk without mode")),
    }
}

/// Bytes of an archive read at once when a frame is decoded from its archive ([`decode_from`]).
pub(crate) const WINDOW: usize = 1 << 20;

/// Decodes the admitted frame of `size` bytes at `start` of `f` to exactly `expected` bytes, like
/// [`decode_impl`], without holding the whole frame: the frame is read `window` bytes at a time into the
/// thread's buffer (see [`Buffer`]), and the chunks are decoded from there into the output.
///
/// The checks are those of [`decode_impl`]. The chunk table is checked before the output is allocated;
/// each chunk's mode (and with `verify` its checksum) before it is decoded. A chunk larger than `window`
/// is decoded as it is read, so its checksum is compared after it was decoded, and the encoding key of a
/// frame without a chunk table after the frame was decoded; either way, a frame that fails a check
/// returns only the error.
#[allow(clippy::too_many_arguments)]
pub(crate) fn decode_from<R: ReadAt + ?Sized>(
    f: &R,
    start: u64,
    size: usize,
    ekey: &Key,
    ckey: Option<Key>,
    expected: usize,
    cap: usize,
    l: Limits,
    verify: bool,
    credit: &Admission,
    window: usize,
) -> Result<Vec<u8>> {
    if credit.input != size || credit.output != expected {
        return Err(corrupt("decode differs from its admission"));
    }
    if size > l.encoded_span || expected > cap || expected > l.output {
        return Err(Error::Limit("BLTE input or output"));
    }
    if window == 0 {
        return Err(Error::Limit("window size"));
    }
    if size < 8 {
        return Err(corrupt("truncated extent"));
    }
    let mut base = [0u8; 8];
    read_at(f, start, 0, &mut base)?;
    if &base[..4] != b"BLTE" {
        return Err(corrupt("BLTE signature"));
    }
    let header = be(&base[4..8]) as usize;
    // A frame without a chunk table hashes whole to its encoding key.
    let mut frame = (verify && header == 0).then(|| {
        let mut m = Md5::new();
        m.update(base);
        m
    });
    let chunks = if header == 0 {
        chunk_table(&base, size, expected, cap, l)?
    } else {
        if header < 12 || header > size {
            return Err(corrupt("truncated extent"));
        }
        if header > 12 + 24 * l.chunks {
            return Err(Error::Limit("BLTE chunk count"));
        }
        let mut table = Vec::new();
        table.try_reserve_exact(header).map_err(|_| Error::Limit("BLTE chunk table allocation"))?;
        table.resize(header, 0);
        read_at(f, start, 0, &mut table)?;
        if table[..8] != base {
            return Err(corrupt("BLTE header changed during read"));
        }
        if verify && md5(&table) != *ekey {
            return Err(corrupt("BLTE frame differs from its encoding key"));
        }
        chunk_table(&table, size, expected, cap, l)?
    };
    // As in `decode_impl`: one byte of room more than the file, so a stream that decodes to more is seen.
    let room = expected.checked_add(1).ok_or(Error::Limit("BLTE output size overflow"))?;
    let mut output = Vec::new();
    output.try_reserve_exact(room).map_err(|_| Error::Limit("BLTE output allocation"))?;
    let mut z = Decompress::new(true);
    let mut buf = Buffer::zeroed(window.min(size)).ok_or(Error::Limit("window allocation"))?;
    // The frame bytes in `buf`: from `held.0`, `held.1` of them.
    let mut held = (0usize, 0usize);
    for (at, n, out, checksum) in chunks {
        let end = output.len() + out;
        if n <= buf.len() {
            // The whole chunk, from the window; the window moves to the chunk when it does not hold it.
            if at < held.0 || at + n > held.0 + held.1 {
                let k = buf.len().min(size - at);
                read_at(f, start, at, &mut buf[..k])?;
                held = (at, k);
            }
            let data = &buf[at - held.0..at - held.0 + n];
            if let Some(m) = frame.as_mut() {
                m.update(data);
            }
            if verify && checksum.is_some_and(|h| md5(data) != h) {
                return Err(corrupt("BLTE chunk checksum"));
            }
            check_mode(data.first().copied(), n, out)?;
            if data[0] == b'N' {
                output.extend_from_slice(&data[1..]);
            } else {
                z.reset(true);
                let status = z
                    .decompress_vec(&data[1..], &mut output, FlushDecompress::Finish)
                    .map_err(|e| corrupt(format!("zlib: {e}")))?;
                if status != Status::StreamEnd
                    || z.total_out() != out as u64
                    || z.total_in() != data.len() as u64 - 1
                    || output.len() != end
                {
                    return Err(corrupt("zlib chunk differs from its declared size"));
                }
            }
            continue;
        }
        // A chunk larger than the window, decoded piece by piece.
        let mut sum = (verify && checksum.is_some()).then(Md5::new);
        let (mut done, mut mode, mut ended) = (0usize, 0u8, false);
        z.reset(true);
        while done < n {
            let k = buf.len().min(n - done);
            read_at(f, start, at + done, &mut buf[..k])?;
            held = (at + done, k);
            let mut piece = &buf[..k];
            if let Some(m) = frame.as_mut() {
                m.update(piece);
            }
            if let Some(m) = sum.as_mut() {
                m.update(piece);
            }
            if done == 0 {
                check_mode(piece.first().copied(), n, out)?;
                mode = piece[0];
                piece = &piece[1..];
            }
            done += k;
            if mode == b'N' {
                output.extend_from_slice(piece);
                continue;
            }
            if ended {
                return Err(corrupt("zlib chunk differs from its declared size"));
            }
            let flush = if done == n { FlushDecompress::Finish } else { FlushDecompress::None };
            loop {
                let (i0, o0) = (z.total_in(), z.total_out());
                let status = z.decompress_vec(piece, &mut output, flush).map_err(|e| corrupt(format!("zlib: {e}")))?;
                piece = &piece[(z.total_in() - i0) as usize..];
                if output.len() > end {
                    return Err(corrupt("zlib chunk differs from its declared size"));
                }
                if status == Status::StreamEnd {
                    ended = true;
                    break;
                }
                if piece.is_empty() || (z.total_in() == i0 && z.total_out() == o0) {
                    break;
                }
            }
            if ended && !piece.is_empty() {
                return Err(corrupt("zlib chunk differs from its declared size"));
            }
        }
        if mode == b'Z'
            && (!ended || z.total_out() != out as u64 || z.total_in() != n as u64 - 1 || output.len() != end)
        {
            return Err(corrupt("zlib chunk differs from its declared size"));
        }
        if sum.is_some_and(|m| checksum.is_some_and(|h| <[u8; 16]>::from(m.finalize()) != h)) {
            return Err(corrupt("BLTE chunk checksum"));
        }
    }
    if frame.is_some_and(|m| <[u8; 16]>::from(m.finalize()) != *ekey) {
        return Err(corrupt("BLTE frame differs from its encoding key"));
    }
    if output.len() != expected || (verify && ckey.is_some_and(|k| md5(&output) != k)) {
        return Err(corrupt("decoded file differs from its size or content key"));
    }
    Ok(output)
}

/// The checked `chunks` of `input` decoded on several threads, each into its own part of the output.
fn decode_chunks(
    input: &[u8],
    chunks: &[(usize, usize, usize, Option<Key>)],
    expected: usize,
    ckey: Option<Key>,
) -> Result<Vec<u8>> {
    let mut output = Vec::new();
    output.try_reserve_exact(expected).map_err(|_| Error::Limit("BLTE output allocation"))?;
    output.resize(expected, 0);
    let mut parts = Vec::with_capacity(chunks.len());
    let mut rest = &mut output[..];
    for &(at, n, out, _) in chunks {
        let (part, tail) = std::mem::take(&mut rest).split_at_mut(out);
        parts.push((slice(input, at, n)?, part));
        rest = tail;
    }
    let min = (parts.len() * par::LARGE / 4 / input.len()).max(1);
    let decoded = par::groups_mut(&mut parts, min, |group| {
        let mut z = Decompress::new(true);
        for (data, part) in group.iter_mut() {
            if data[0] == b'N' {
                part.copy_from_slice(&data[1..]);
                continue;
            }
            // A stream that decodes to more than its part fills it without ending.
            z.reset(true);
            let status =
                z.decompress(&data[1..], part, FlushDecompress::Finish).map_err(|e| corrupt(format!("zlib: {e}")))?;
            if status != Status::StreamEnd
                || z.total_out() != part.len() as u64
                || z.total_in() != data.len() as u64 - 1
            {
                return Err(corrupt("zlib chunk differs from its declared size"));
            }
        }
        Ok(())
    });
    decoded.into_iter().collect::<Result<()>>()?;
    if ckey.is_some_and(|k| md5(&output) != k) {
        return Err(corrupt("decoded file differs from its size or content key"));
    }
    Ok(output)
}

/// The most bytes read from an archive or written to the output at once by a streaming decode.
pub(crate) const PIECE: usize = 1 << 20;

fn read_at<R: ReadAt + ?Sized>(f: &R, start: u64, at: usize, out: &mut [u8]) -> Result<()> {
    f.read_exact_at(out, start.checked_add(at as u64).ok_or(Error::Limit("record offset"))?)?;
    Ok(())
}

/// A sequential reader over positional reads.
struct Cursor<'a, R: ReadAt + ?Sized> {
    f: &'a R,
    at: u64,
}

impl<R: ReadAt + ?Sized> Cursor<'_, R> {
    fn read_exact(&mut self, out: &mut [u8]) -> Result<()> {
        self.f.read_exact_at(out, self.at)?;
        self.at = self.at.checked_add(out.len() as u64).ok_or(Error::Limit("record offset"))?;
        Ok(())
    }
}

/// Decodes the admitted frame of `size` bytes at `start` of `f` into `out`, chunk by chunk, reading and
/// writing at most `piece` bytes at once. The structural checks of [`decode_impl`] hold, except that the
/// output size is bounded by the admission instead of [`Limits::output`]; the chunk table is checked
/// before any output. A chunk's checksum, the content key and a zlib stream that ends early are known only
/// after the bytes before them were written.
#[allow(clippy::too_many_arguments)]
pub(crate) fn decode_to<R: ReadAt + ?Sized>(
    f: &R,
    start: u64,
    size: usize,
    ekey: &Key,
    ckey: Key,
    expected: usize,
    l: Limits,
    verify: bool,
    credit: Admission,
    out: &mut dyn Write,
    piece: usize,
) -> Result<()> {
    if credit.input != size || credit.output != expected {
        return Err(corrupt("decode differs from its admission"));
    }
    if piece == 0 {
        return Err(Error::Limit("piece size"));
    }
    if size < 8 {
        return Err(corrupt("truncated extent"));
    }
    let mut base = [0u8; 8];
    read_at(f, start, 0, &mut base)?;
    if &base[..4] != b"BLTE" {
        return Err(corrupt("BLTE signature"));
    }
    let header = be(&base[4..8]) as usize;
    let mut content = verify.then(Md5::new);
    let mut sink = Sink { out, content: content.as_mut(), written: 0 };
    if header == 0 {
        // one chunk; a frame without a chunk table hashes whole to its encoding key
        let mut frame = verify.then(|| {
            let mut m = Md5::new();
            m.update(base);
            m
        });
        let mut cursor = Cursor { f, at: start.checked_add(8).ok_or(Error::Limit("record offset"))? };
        chunk(&mut cursor, size - 8, expected, frame.as_mut(), &mut sink, piece)?;
        if frame.is_some_and(|m| <[u8; 16]>::from(m.finalize()) != *ekey) {
            return Err(corrupt("BLTE frame differs from its encoding key"));
        }
    } else {
        if header < 12 || header > size || header > 12 + 24 * l.chunks {
            return Err(corrupt("BLTE header size"));
        }
        let mut table = Vec::new();
        table.try_reserve_exact(header).map_err(|_| Error::Limit("BLTE chunk table allocation"))?;
        table.resize(header, 0);
        read_at(f, start, 0, &mut table)?;
        if table[..8] != base {
            return Err(corrupt("BLTE header changed during read"));
        }
        if verify && md5(&table) != *ekey {
            return Err(corrupt("BLTE frame differs from its encoding key"));
        }
        if table[8] != 15 {
            return Err(corrupt("BLTE chunk table flags"));
        }
        let count = be(&table[9..12]) as usize;
        if count == 0 || count > l.chunks {
            return Err(Error::Limit("BLTE chunk count"));
        }
        if count.checked_mul(24).and_then(|n| n.checked_add(12)) != Some(header) {
            return Err(corrupt("BLTE header size differs from its chunk count"));
        }
        let (mut at, mut decoded) = (header, 0usize);
        for row in table[12..].chunks_exact(24) {
            let n = be(&row[..4]) as usize;
            if n == 0 {
                return Err(corrupt("empty BLTE chunk"));
            }
            at = at.checked_add(n).ok_or(Error::Limit("BLTE encoded size overflow"))?;
            decoded = decoded.checked_add(be(&row[4..8]) as usize).ok_or(Error::Limit("BLTE decoded size overflow"))?;
            if at > size || decoded > expected {
                return Err(Error::Limit("BLTE declared output"));
            }
        }
        if at != size || decoded != expected {
            return Err(corrupt("BLTE chunks do not cover the frame or the decoded size"));
        }
        let mut cursor = Cursor { f, at: start.checked_add(header as u64).ok_or(Error::Limit("record offset"))? };
        for row in table[12..].chunks_exact(24) {
            let mut hash = verify.then(Md5::new);
            chunk(&mut cursor, be(&row[..4]) as usize, be(&row[4..8]) as usize, hash.as_mut(), &mut sink, piece)?;
            if hash.is_some_and(|m| <[u8; 16]>::from(m.finalize()) != row[8..24]) {
                return Err(corrupt("BLTE chunk checksum"));
            }
        }
    }
    if sink.written != expected {
        return Err(corrupt("decoded file differs from its size"));
    }
    if content.is_some_and(|m| <[u8; 16]>::from(m.finalize()) != ckey) {
        return Err(corrupt("decoded file differs from its content key"));
    }
    Ok(())
}

/// The output of a streaming decode.
struct Sink<'a, 'b> {
    out: &'a mut dyn Write,
    content: Option<&'b mut Md5>,
    written: usize,
}

impl Sink<'_, '_> {
    fn emit(&mut self, b: &[u8]) -> Result<()> {
        if let Some(c) = self.content.as_deref_mut() {
            c.update(b);
        }
        self.out.write_all(b)?;
        self.written += b.len();
        Ok(())
    }
}

/// One chunk of `n` encoded bytes (mode byte first) at the reader's position, `decoded` bytes out. `hash`
/// takes the encoded bytes.
fn chunk<R: ReadAt + ?Sized>(
    f: &mut Cursor<'_, R>,
    n: usize,
    decoded: usize,
    mut hash: Option<&mut Md5>,
    sink: &mut Sink,
    piece: usize,
) -> Result<()> {
    if n == 0 {
        return Err(corrupt("BLTE chunk without mode"));
    }
    let mut mode = [0u8; 1];
    f.read_exact(&mut mode)?;
    if let Some(h) = hash.as_deref_mut() {
        h.update(mode);
    }
    let mut left = n - 1;
    let mut input = vec![0u8; piece.min(left).max(1)];
    match mode[0] {
        b'N' => {
            if left != decoded {
                return Err(corrupt("raw BLTE chunk size"));
            }
            while left > 0 {
                let k = left.min(input.len());
                f.read_exact(&mut input[..k])?;
                if let Some(h) = hash.as_deref_mut() {
                    h.update(&input[..k]);
                }
                sink.emit(&input[..k])?;
                left -= k;
            }
        }
        b'Z' => {
            let mut z = Decompress::new(true);
            let mut output = vec![0u8; piece.min(decoded.max(1))];
            let (mut produced, mut ended) = (0usize, false);
            while left > 0 {
                let k = left.min(input.len());
                f.read_exact(&mut input[..k])?;
                if let Some(h) = hash.as_deref_mut() {
                    h.update(&input[..k]);
                }
                left -= k;
                let flush = if left == 0 { FlushDecompress::Finish } else { FlushDecompress::None };
                let mut rest = &input[..k];
                loop {
                    let (i0, o0) = (z.total_in(), z.total_out());
                    let status = z.decompress(rest, &mut output, flush).map_err(|e| corrupt(format!("zlib: {e}")))?;
                    let used = (z.total_in() - i0) as usize;
                    let made = (z.total_out() - o0) as usize;
                    rest = &rest[used..];
                    produced += made;
                    if produced > decoded {
                        return Err(corrupt("zlib chunk differs from its declared size"));
                    }
                    sink.emit(&output[..made])?;
                    if status == Status::StreamEnd {
                        ended = true;
                        break;
                    }
                    // more input is needed, or nothing moved
                    if (rest.is_empty() && made < output.len()) || (used == 0 && made == 0) {
                        break;
                    }
                }
                if ended && (left > 0 || !rest.is_empty()) {
                    return Err(corrupt("zlib chunk differs from its declared size"));
                }
            }
            if !ended || produced != decoded || z.total_in() != (n - 1) as u64 {
                return Err(corrupt("zlib chunk differs from its declared size"));
            }
        }
        m => return Err(Error::Unsupported(format!("BLTE chunk mode {m:#04x}"))),
    }
    Ok(())
}
