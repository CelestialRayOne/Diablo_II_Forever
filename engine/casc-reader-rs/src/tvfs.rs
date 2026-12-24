//! TVFS manifests: a header, a path table (a prefix tree of names), a VFS table (the spans of each file)
//! and a container file table (the encoding key and encoded size of each span).
use super::*;

/// One span of a file: `length` decoded bytes at `offset` of the encoded file `ekey` (a 9-byte prefix).
#[derive(Debug, Clone)]
pub(crate) struct Span {
    pub ekey: [u8; 9],
    pub offset: usize,
    pub length: usize,
}

pub(crate) struct Hit<'a> {
    pub spans: Vec<Span>,
    /// When the match is a prefix of the request: the rest after the delimiter, and the delimiter.
    pub remaining: Option<(&'a str, u8)>,
}

/// Header flag: an encoding specifier table follows; the header is 46 bytes. The other known flags (content
/// keys and patch references in the container file table, 0x01 and 0x04) add fields this reader does not read.
const FLAG_ESPEC_TABLE: u32 = 0x02;
const KNOWN_FLAGS: u32 = 0x0f;

/// The fields of the header this reader uses (all big-endian).
#[derive(Clone, Debug)]
struct Header {
    header_size: u8,
    path_table: (u32, u32),
    vfs_table: (u32, u32),
    cft_table: (u32, u32),
    espec_table: Option<(u32, u32)>,
    max_depth: u16,
}

fn be32(b: &[u8], at: usize) -> u32 {
    u32::from_be_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

/// Bytes of an offset into a table of `size` bytes.
fn offset_width(size: u32) -> usize {
    match size {
        0..=0xff => 1,
        0x100..=0xffff => 2,
        0x1_0000..=0xff_ffff => 3,
        _ => 4,
    }
}

impl Header {
    fn parse(b: &[u8]) -> Result<Self> {
        let h = slice(b, 0, 38)?;
        if &h[..4] != b"TVFS" {
            return Err(corrupt("TVFS signature"));
        }
        if h[4] != 1 {
            return Err(Error::Unsupported(format!("TVFS version {}", h[4])));
        }
        let flags = be32(h, 8);
        if flags & !KNOWN_FLAGS != 0 {
            return Err(Error::Unsupported(format!("TVFS flags {flags:#010x}")));
        }
        let header_size = h[5];
        let expected = if flags & FLAG_ESPEC_TABLE != 0 { 46 } else { 38 };
        if header_size != expected {
            return Err(corrupt("TVFS header size"));
        }
        if h[6] != 9 || h[7] != 9 {
            return Err(Error::Unsupported("TVFS key sizes other than 9".into()));
        }
        let espec_table = if flags & FLAG_ESPEC_TABLE != 0 {
            let e = slice(b, 38, 8)?;
            Some((be32(e, 0), be32(e, 4)))
        } else {
            None
        };
        Ok(Self {
            header_size,
            path_table: (be32(h, 12), be32(h, 16)),
            vfs_table: (be32(h, 20), be32(h, 24)),
            cft_table: (be32(h, 28), be32(h, 32)),
            espec_table,
            max_depth: u16::from_be_bytes([h[36], h[37]]),
        })
    }
}

/// A file name -> (its place in the path-table walk, its VFS offset) index: the first 16 bytes of the
/// SHA-256 of the lower-case name.
/// The first file of each name key: (walk order, VFS offset), in shards by the key's first byte, so that
/// the shards can be filled at once.
struct NameIndex(Vec<std::collections::HashMap<[u8; 16], (u32, u32)>>);

impl NameIndex {
    const SHARDS: usize = 16;

    fn get(&self, key: &[u8; 16]) -> Option<&(u32, u32)> {
        self.0.get(usize::from(key[0]) % Self::SHARDS)?.get(key)
    }
}

pub(crate) struct Root {
    bytes: Vec<u8>,
    header: Header,
    names: NameIndex,
}

/// The VFS entry at `offset` of the manifest `bytes`, in place of what `out` held: a span count (1 to 224),
/// then per span the file offset and length (4 bytes each) and the offset of its container file table entry.
fn spans_in(bytes: &[u8], header: &Header, offset: u32, l: Limits, w: &mut Work, out: &mut Vec<Span>) -> Result<()> {
    out.clear();
    let vfs = slice(bytes, header.vfs_table.0 as usize, header.vfs_table.1 as usize)?;
    let at = offset as usize;
    let count = usize::from(*vfs.get(at).ok_or_else(|| corrupt("VFS offset"))?);
    if count == 0 || count > l.spans || count > 224 {
        return Err(corrupt("TVFS span count"));
    }
    w.add(count)?;
    let width = offset_width(header.cft_table.1);
    let row = 8 + width;
    let entries = slice(vfs, at + 1, count * row)?;
    let cft = slice(bytes, header.cft_table.0 as usize, header.cft_table.1 as usize)?;
    out.reserve(count);
    for span in entries.chunks_exact(row) {
        let cft_at = be(&span[8..]) as usize;
        // Only the leading encoding key of the entry is used; the encoded size and the optional fields
        // after it are not (the local index decides the encoded size).
        let c = slice(cft, cft_at, 13).map_err(|_| corrupt("TVFS container file table offset"))?;
        out.push(Span {
            ekey: c[..9].try_into().expect("9 bytes"),
            offset: be32(span, 0) as usize,
            length: be32(span, 4) as usize,
        });
    }
    Ok(())
}

fn name_key(name: &[u8]) -> [u8; 16] {
    let mut h = Sha256::new();
    for chunk in name.chunks(64) {
        let mut b = [0u8; 64];
        let part = &mut b[..chunk.len()];
        part.copy_from_slice(chunk);
        part.make_ascii_lowercase();
        h.update(&*part);
    }
    let d = h.finalize();
    let mut key = [0u8; 16];
    key.copy_from_slice(&d[..16]);
    key
}

impl Root {
    /// The manifest `bytes`; when `ckey` is given, they must hash to it (checked on another thread while the
    /// manifest is read; a wrong content key is reported before any other fault).
    pub fn parse(bytes: Vec<u8>, ckey: Option<Key>, l: Limits, w: &mut Work) -> Result<Self> {
        if bytes.len() > l.metadata_file {
            return Err(Error::Limit("TVFS manifest size"));
        }
        let (sound, parsed) = par::join_if(
            bytes.len() >= par::LARGE,
            || ckey.is_none_or(|k| md5(&bytes) == k),
            || Self::read(&bytes, l, w),
        );
        if !sound {
            return Err(corrupt("decoded file differs from its size or content key"));
        }
        let (header, names) = parsed?;
        Ok(Self { bytes, header, names })
    }

    /// The header and name index of the manifest `bytes`, every file's spans checked.
    fn read(bytes: &[u8], l: Limits, w: &mut Work) -> Result<(Header, NameIndex)> {
        let h = Header::parse(bytes)?;
        if h.max_depth as usize > l.depth {
            return Err(Error::Limit("TVFS declared depth"));
        }
        let mut ranges = vec![h.path_table, h.vfs_table, h.cft_table];
        if let Some(e) = h.espec_table {
            ranges.push(e);
        }
        for &(a, n) in &ranges {
            if a < u32::from(h.header_size) {
                return Err(corrupt("TVFS table overlaps the header"));
            }
            slice(bytes, a as usize, n as usize)?;
        }
        ranges.sort_by_key(|r| r.0);
        for pair in ranges.windows(2) {
            if u64::from(pair[0].0) + u64::from(pair[0].1) > u64::from(pair[1].0) {
                return Err(corrupt("TVFS tables overlap"));
            }
        }
        // One walk collects the names. Each file's spans and name key are then computed on several threads,
        // each part of the files counted against all the work left; a part's error is reported only when every
        // part before it is sound and within the work.
        let mut text = Vec::new();
        let mut files: Vec<(usize, usize, u32)> = Vec::new();
        {
            let paths = slice(bytes, h.path_table.0 as usize, h.path_table.1 as usize)?;
            let mut buffer = String::with_capacity(l.path_bytes);
            walk(paths, 0, paths.len(), &mut buffer, 0, l, w, &mut |name, offset, _| {
                if files.len() >= u32::MAX as usize {
                    return Err(Error::Limit("TVFS path count"));
                }
                files.push((text.len(), name.len(), offset));
                text.extend_from_slice(name.as_bytes());
                Ok(false)
            })?;
        }
        let left = w.left;
        let parts = par::groups(&files, 4096, |part| {
            let mut work = Work::new(left);
            let mut spans = Vec::new();
            let keys = part
                .iter()
                .map(|&(at, n, offset)| {
                    spans_in(bytes, &h, offset, l, &mut work, &mut spans)?;
                    Ok(name_key(&text[at..at + n]))
                })
                .collect::<Result<Vec<_>>>();
            (keys, left - work.left)
        });
        let mut keys = Vec::with_capacity(files.len());
        for (part, used) in parts {
            keys.extend(part?);
            w.add(used)?;
        }
        drop(text);
        let shards = (0..NameIndex::SHARDS).collect::<Vec<_>>();
        let shards = par::groups(&shards, 1, |mine| {
            let mut maps: Vec<_> = mine
                .iter()
                .map(|_| std::collections::HashMap::with_capacity(keys.len() / NameIndex::SHARDS * 9 / 8))
                .collect();
            for (order, (key, &(_, _, offset))) in keys.iter().zip(&files).enumerate() {
                let shard = usize::from(key[0]) % NameIndex::SHARDS;
                if let Some(i) = shard.checked_sub(mine[0]).filter(|&i| i < mine.len()) {
                    maps[i].entry(*key).or_insert((order as u32, offset));
                }
            }
            maps
        });
        let names = NameIndex(shards.into_iter().flatten().collect());
        Ok((h, names))
    }

    fn path_table(&self) -> Result<&[u8]> {
        slice(&self.bytes, self.header.path_table.0 as usize, self.header.path_table.1 as usize)
    }

    pub fn decoded_len(&self) -> usize {
        self.bytes.len()
    }

    /// Calls `visit` with every file name and its spans, in path-table order.
    pub fn visit_files(
        &self,
        limits: Limits,
        work: &mut Work,
        mut visit: impl FnMut(&str, &[Span], &mut Work) -> Result<()>,
    ) -> Result<()> {
        let table = self.path_table()?;
        let mut path = String::new();
        let mut spans = Vec::new();
        walk(table, 0, table.len(), &mut path, 0, limits, work, &mut |name, offset, work| {
            self.spans_into(offset, limits, work, &mut spans)?;
            visit(name, &spans, work)?;
            Ok(false)
        })?;
        Ok(())
    }

    /// The VFS entry at `offset` (see [`Self::spans_into`]).
    fn spans(&self, offset: u32, l: Limits, w: &mut Work) -> Result<Vec<Span>> {
        let mut out = Vec::new();
        self.spans_into(offset, l, w, &mut out)?;
        Ok(out)
    }

    /// The VFS entry at `offset` (see [`spans_in`]).
    fn spans_into(&self, offset: u32, l: Limits, w: &mut Work, out: &mut Vec<Span>) -> Result<()> {
        spans_in(&self.bytes, &self.header, offset, l, w, out)
    }

    pub fn lookup<'a>(&self, path: &'a str, l: Limits, w: &mut Work) -> Result<Option<Hit<'a>>> {
        let found = self.find_indexed(path, w)?;
        #[cfg(test)]
        {
            if found != self.find_walked(path, l, w)? {
                return Err(corrupt("TVFS name index and path-table walk disagree"));
            }
        }
        let Some((offset, end)) = found else { return Ok(None) };
        let b = path.as_bytes();
        let remaining = (end < b.len()).then(|| (&path[end + 1..], b[end]));
        Ok(Some(Hit { spans: self.spans(offset, l, w)?, remaining }))
    }

    /// The first file in walk order whose name is `path` or a prefix of it ending before a `/` or `:`:
    /// (VFS offset, length of the name).
    fn find_indexed(&self, path: &str, w: &mut Work) -> Result<Option<(u32, usize)>> {
        let b = path.as_bytes();
        let mut first: Option<(u32, u32, usize)> = None;
        for end in 0..=b.len() {
            if end < b.len() && !matches!(b[end], b'/' | b':') {
                continue;
            }
            w.add(1)?;
            if let Some(&(order, offset)) = self.names.get(&name_key(&b[..end])) {
                if first.is_none_or(|f| order < f.0) {
                    first = Some((order, offset, end));
                }
            }
        }
        Ok(first.map(|(_, offset, end)| (offset, end)))
    }

    /// [`Self::find_indexed`] by walking the path table.
    #[cfg(test)]
    fn find_walked(&self, path: &str, l: Limits, w: &mut Work) -> Result<Option<(u32, usize)>> {
        let mut found = None;
        let bytes = self.path_table()?;
        let mut buffer = String::with_capacity(l.path_bytes);
        walk(bytes, 0, bytes.len(), &mut buffer, 0, l, w, &mut |name, offset, _| {
            let whole = name.eq_ignore_ascii_case(path);
            let prefix = path.get(..name.len()).is_some_and(|p| p.eq_ignore_ascii_case(name))
                && matches!(path.as_bytes().get(name.len()), Some(b'/' | b':'));
            if !whole && !prefix {
                return Ok(false);
            }
            found = Some((offset, name.len()));
            Ok(true)
        })?;
        Ok(found)
    }
}

fn append(buffer: &mut String, bytes: &[u8], l: Limits) -> Result<()> {
    if !bytes.is_ascii() || bytes.iter().any(|b| *b < 32 || *b == 127) {
        return Err(corrupt("TVFS name is not printable ASCII"));
    }
    if buffer.len().checked_add(bytes.len()).is_none_or(|n| n > l.path_bytes) {
        return Err(Error::Limit("TVFS path length"));
    }
    buffer.push_str(std::str::from_utf8(bytes).map_err(|_| corrupt("TVFS name"))?);
    Ok(())
}

/// Walks the path table between `at` and `end`. A node is an optional `0` (separator before), a name
/// fragment (length byte, bytes) unless the byte is `0xff`, an optional `0` (separator after), then either
/// more fragments or `0xff` and a 4-byte value: a folder (top bit set, its size including the value) or a
/// file (its VFS offset). `visit` returns `true` to stop the walk.
#[allow(clippy::too_many_arguments)]
fn walk(
    b: &[u8],
    mut at: usize,
    end: usize,
    path: &mut String,
    depth: usize,
    l: Limits,
    w: &mut Work,
    visit: &mut impl FnMut(&str, u32, &mut Work) -> Result<bool>,
) -> Result<bool> {
    if depth > l.depth || end > b.len() {
        return Err(Error::Limit("TVFS depth or range"));
    }
    let base = path.len();
    let mut unfinished = false;
    while at < end {
        w.add(1)?;
        if b[at] == 0 {
            append(path, b"/", l)?;
            at += 1;
        }
        let first = *b.get(at).filter(|_| at < end).ok_or_else(|| corrupt("TVFS truncated path"))?;
        if first != 255 {
            let n = usize::from(first);
            at += 1;
            let name = slice(b, at, n)?;
            if at + n > end {
                return Err(corrupt("TVFS name extent"));
            }
            w.add(n)?;
            append(path, name, l)?;
            at += n;
        }
        if at < end && b[at] == 0 {
            append(path, b"/", l)?;
            at += 1;
        }
        if at >= end {
            return Err(corrupt("TVFS path without node value"));
        }
        if b[at] != 255 {
            append(path, b"/", l)?;
            unfinished = true;
            continue;
        }
        at += 1;
        let n = be(slice(b, at, 4)?) as u32;
        if at + 4 > end {
            return Err(corrupt("TVFS node value extent"));
        }
        at += 4;
        unfinished = false;
        if n & 0x8000_0000 != 0 {
            let size = (n & 0x7fff_ffff) as usize;
            if size < 4 {
                return Err(corrupt("TVFS folder size"));
            }
            let next = at.checked_add(size - 4).ok_or(Error::Limit("TVFS folder overflow"))?;
            if next > end {
                return Err(corrupt("TVFS folder extent"));
            }
            if walk(b, at, next, path, depth + 1, l, w, visit)? {
                return Ok(true);
            }
            at = next;
        } else if visit(path, n, w)? {
            return Ok(true);
        }
        path.truncate(base);
    }
    if unfinished {
        return Err(corrupt("unfinished TVFS path fragments"));
    }
    Ok(false)
}
