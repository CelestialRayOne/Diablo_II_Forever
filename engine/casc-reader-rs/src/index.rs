//! The local indices (`.idx` version 2) that place encoded files in the `data.NNN` archives, and the
//! ENCODING table that maps content keys to encoding keys.
use super::io::{InstallFile, InstallIo, ReadAt};
use super::lookup3::{hashlittle, hashlittle2};
use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, RwLock};

/// One index record: the first 9 bytes of an encoding key and where its record lies.
#[derive(Clone, Debug)]
pub(crate) struct Location {
    prefix: [u8; 9],
    storage: u8,
    archive: u16,
    offset: u64,
    size: u32,
}

/// Open archive files kept for reuse, per index family and archive number. A kept file is shared: reads
/// take it at a position, and several threads read one file at once. Because a Windows file handle serves
/// one read at a time, an archive there keeps up to [`PER_ARCHIVE`] files, as many as its reads use at
/// once. A read takes a kept file that no other read uses. While all files of an archive are in use,
/// another one is opened and kept if there is room, or if another archive keeps at least two more (it
/// gives one up). An archive without a kept file always gets one; without room, from the archive that
/// keeps the most. Reads that find no usable file of an archive open it one after the other, so a read that
/// waited takes the file the read before it kept instead of opening another.
pub(crate) struct ArchivePool {
    /// Files kept at most (0: none).
    capacity: usize,
    /// Files of one archive kept at most.
    per_archive: usize,
    files: RwLock<PoolState>,
    opens: AtomicUsize,
    /// Taken while an archive is opened for the pool: a key takes the lock its storage and archive select.
    turns: [Mutex<()>; 16],
}

#[derive(Default)]
struct PoolState {
    files: BTreeMap<(u8, u16), Vec<Arc<InstallFile>>>,
    held: usize,
}

/// Files of one archive kept at most.
const PER_ARCHIVE: usize = if cfg!(windows) { 8 } else { 1 };

/// Whether no read holds the kept file `f` now: the pool holds each kept file once, and every read that
/// uses it holds it too.
fn idle(f: &Arc<InstallFile>) -> bool {
    Arc::strong_count(f) == 1
}

impl ArchivePool {
    fn new(capacity: usize) -> Self {
        Self::with_per_archive(capacity, PER_ARCHIVE)
    }

    pub(crate) fn with_per_archive(capacity: usize, per_archive: usize) -> Self {
        Self {
            capacity,
            per_archive,
            files: RwLock::new(PoolState::default()),
            opens: AtomicUsize::new(0),
            turns: Default::default(),
        }
    }

    fn read(&self) -> std::sync::RwLockReadGuard<'_, PoolState> {
        self.files.read().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn write(&self) -> std::sync::RwLockWriteGuard<'_, PoolState> {
        self.files.write().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// A kept file of `key` that no read uses; `None` when there is none and another file of `key` would be
    /// kept (the caller opens one); otherwise the kept file of `key` that the fewest reads use.
    pub(crate) fn get(&self, key: (u8, u16)) -> Option<Arc<InstallFile>> {
        let state = self.read();
        let files = state.files.get(&key)?;
        if let Some(file) = files.iter().find(|f| idle(f)) {
            return Some(file.clone());
        }
        if self.may_add(&state, key) {
            return None;
        }
        files.iter().min_by_key(|f| Arc::strong_count(f)).cloned()
    }

    /// Whether one more file of `key` would be kept: fewer than [`Self::per_archive`] are, and `key` keeps
    /// none, or there is room, or another archive keeps at least two more (one of them makes room).
    fn may_add(&self, state: &PoolState, key: (u8, u16)) -> bool {
        let n = state.files.get(&key).map_or(0, Vec::len);
        if self.capacity == 0 || n >= self.per_archive {
            return false;
        }
        n == 0 || state.held < self.capacity || state.files.iter().any(|(k, v)| *k != key && v.len() > n + 1)
    }

    /// Keeps `file` for `key` in place of `stale`, or in addition when [`Self::may_add`] allows it. When the
    /// pool is full, the archive that keeps the most files gives one up (one that no read uses, if any).
    pub(crate) fn put(&self, key: (u8, u16), file: &Arc<InstallFile>, stale: Option<&Arc<InstallFile>>) {
        if self.capacity == 0 {
            return;
        }
        let mut state = self.write();
        if let Some(files) = state.files.get_mut(&key) {
            if let Some(at) = stale.and_then(|old| files.iter().position(|f| Arc::ptr_eq(f, old))) {
                files[at] = file.clone();
                return;
            }
        }
        if !self.may_add(&state, key) {
            return;
        }
        if state.held >= self.capacity {
            let victim = state.files.iter().filter(|(k, _)| **k != key).max_by_key(|(_, v)| v.len()).map(|(k, _)| *k);
            let Some(victim) = victim else { return };
            let files = state.files.get_mut(&victim).expect("a kept archive");
            let at = files.iter().position(idle).unwrap_or(files.len() - 1);
            files.swap_remove(at);
            if files.is_empty() {
                state.files.remove(&victim);
            }
            state.held -= 1;
        }
        state.files.entry(key).or_default().push(file.clone());
        state.held += 1;
    }

    /// The turn to open a file of `key` for the pool; `None` when no file is kept, so no read waits for
    /// another.
    fn turn(&self, key: (u8, u16)) -> Option<MutexGuard<'_, ()>> {
        if self.capacity == 0 {
            return None;
        }
        let at = (usize::from(key.0) * 31 + usize::from(key.1)) % self.turns.len();
        Some(self.turns[at].lock().unwrap_or_else(std::sync::PoisonError::into_inner))
    }

    fn opened(&self) {
        self.opens.fetch_add(1, Ordering::Relaxed);
    }

    /// Closes every kept file (files in use close when their reads end).
    fn clear(&self) {
        let mut state = self.write();
        state.files.clear();
        state.held = 0;
    }

    /// Files kept for `key`.
    #[cfg(test)]
    pub(crate) fn kept(&self, key: (u8, u16)) -> usize {
        self.read().files.get(&key).map_or(0, Vec::len)
    }

    /// (files kept, archive files opened so far)
    pub(crate) fn counts(&self) -> (usize, usize) {
        (self.read().held, self.opens.load(Ordering::Relaxed))
    }
}

/// Bytes of a record read whole: positions are archive offsets, starting at `base`.
struct Loaded<'a> {
    base: u64,
    bytes: &'a [u8],
}

impl ReadAt for Loaded<'_> {
    fn read_exact_at(&self, buf: &mut [u8], at: u64) -> std::io::Result<()> {
        let at = at.checked_sub(self.base).ok_or_else(|| std::io::Error::from(std::io::ErrorKind::UnexpectedEof))?;
        self.bytes.read_exact_at(buf, at)
    }
}

/// Where the bytes of a planned frame come from.
enum Source {
    /// The open archive.
    File(Arc<InstallFile>),
    /// The record, read whole; the frame starts at the given index.
    Loaded(blte::Buffer, usize),
}

pub(crate) struct LocalIndex {
    pub entries: Vec<Location>,
    buckets: Buckets,
    io: Arc<InstallIo>,
    /// The index family folders (`Data/data`, `Data/ecache`), by storage number.
    paths: Vec<PathBuf>,
    pub families: Vec<String>,
    /// Archive reads per index family.
    used: Vec<AtomicUsize>,
    limits: Limits,
    /// Whether file bodies are checked against their keys (metadata always is).
    verify: bool,
    pool: ArchivePool,
}

/// An admitted read of one encoded frame.
pub(crate) struct ReadPlan {
    frame: Frame,
    source: Source,
    credit: blte::Admission,
}

/// An encoded frame in memory.
pub(crate) struct EncodedInput {
    bytes: blte::Buffer,
    start: usize,
    pub credit: blte::Admission,
}

impl EncodedInput {
    pub fn frame(&self) -> &[u8] {
        &self.bytes[self.start..]
    }
}

/// Reads `out.len()` bytes at `relative` inside the record at `start` of `size` bytes, never past its end.
fn record_read<R: ReadAt + ?Sized>(f: &R, start: u64, size: usize, relative: usize, out: &mut [u8]) -> Result<()> {
    if relative.checked_add(out.len()).is_none_or(|n| n > size) {
        return Err(corrupt("read beyond the indexed record"));
    }
    let at = start.checked_add(relative as u64).ok_or(Error::Limit("record offset"))?;
    f.read_exact_at(out, at)?;
    Ok(())
}

/// The 30-byte record header in front of a BLTE frame: the encoding key (byte-reversed), the record size
/// and 10 bytes of flags and checksums.
const RECORD_HEADER: usize = 30;
/// Index records of one key prefix examined at most.
const MAX_CANDIDATES: usize = 16;
const FOREIGN: &str = "index records of this key prefix name another encoding key";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Frame {
    storage: u8,
    archive: u16,
    offset: u64,
    size: usize,
}

impl Location {
    fn frame(&self, leading: usize) -> Frame {
        // `probe_candidate` has checked the record's size and end.
        Frame {
            storage: self.storage,
            archive: self.archive,
            offset: self.offset + leading as u64,
            size: self.size as usize - leading,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Framing {
    /// A record header names the key, then the BLTE frame.
    Header,
    /// The record is the BLTE frame itself; its header hashes to the full key.
    Direct,
    /// A record header that names another key: never a source of bytes.
    Foreign,
}

/// A record that starts with the BLTE frame: its chunk table must hash to the full encoding key and cover
/// the record exactly.
fn authenticate_direct<R: ReadAt + ?Sized>(
    f: &R,
    entry: &Location,
    base: [u8; 8],
    key: &Key,
    limits: Limits,
    check: bool,
    work: &mut Work,
) -> Result<()> {
    let extent = entry.size as usize;
    let header = be(&base[4..]) as usize;
    if header == 0 {
        return Err(Error::Unsupported("direct BLTE frame without a chunk table".into()));
    }
    let max_header = 12 + 24 * limits.chunks;
    if header < 12 || header > extent || header > max_header {
        return Err(corrupt("direct BLTE header size"));
    }
    let mut prefix = [0; 4];
    work.add(4)?;
    record_read(f, entry.offset, extent, 8, &mut prefix)?;
    let count = be(&prefix[1..]) as usize;
    if prefix[0] != 15 || count == 0 || count > limits.chunks || 12 + 24 * count != header {
        return Err(corrupt("direct BLTE chunk table"));
    }
    work.add(header)?;
    let mut table = Vec::new();
    table.try_reserve_exact(header).map_err(|_| Error::Limit("direct BLTE header allocation"))?;
    table.resize(header, 0);
    record_read(f, entry.offset, extent, 0, &mut table)?;
    if table[..8] != base || table[8..12] != prefix {
        return Err(corrupt("direct BLTE header changed during read"));
    }
    if check && md5(&table) != *key {
        return Err(corrupt("direct BLTE header differs from the encoding key"));
    }
    let mut encoded = header;
    let mut decoded = 0usize;
    for chunk in table[12..].chunks_exact(24) {
        let n = be(&chunk[..4]) as usize;
        if n == 0 {
            return Err(corrupt("direct BLTE empty chunk"));
        }
        encoded = encoded.checked_add(n).ok_or(Error::Limit("direct BLTE encoded size"))?;
        decoded = decoded.checked_add(be(&chunk[4..8]) as usize).ok_or(Error::Limit("direct BLTE decoded size"))?;
        if encoded > extent || decoded > limits.output {
            return Err(corrupt("direct BLTE chunk sizes out of bounds"));
        }
    }
    if encoded != extent {
        return Err(corrupt("direct BLTE chunks do not cover the record"));
    }
    Ok(())
}

/// Decides how the record of `entry` frames the encoded file `key`.
#[allow(clippy::too_many_arguments)]
fn probe_candidate<R: ReadAt + ?Sized>(
    f: &R,
    file_len: u64,
    entry: &Location,
    key: &Key,
    limits: Limits,
    cap: usize,
    check: bool,
    w: &mut Work,
) -> Result<(Framing, Frame)> {
    let record_size = entry.size as usize;
    let end = entry.offset.checked_add(u64::from(entry.size)).ok_or(Error::Limit("archive offset overflow"))?;
    if end > file_len || record_size < 8 {
        return Err(corrupt("indexed record outside its archive"));
    }
    let mut base = [0u8; 8];
    w.add(base.len())?;
    record_read(f, entry.offset, record_size, 0, &mut base)?;
    if &base[..4] == b"BLTE" {
        if record_size > cap {
            return Err(Error::Limit("encoded frame size"));
        }
        authenticate_direct(f, entry, base, key, limits, check, w)?;
        return Ok((Framing::Direct, entry.frame(0)));
    }
    if record_size < RECORD_HEADER + 8 {
        return Err(corrupt("indexed record too small"));
    }
    let frame = entry.frame(RECORD_HEADER);
    if frame.size > cap {
        return Err(Error::Limit("encoded frame size"));
    }
    let mut header = [0u8; RECORD_HEADER];
    header[..8].copy_from_slice(&base);
    w.add(RECORD_HEADER)?;
    record_read(f, entry.offset, record_size, 8, &mut header[8..])?;
    record_read(f, frame.offset, frame.size, 0, &mut base)?;
    if &base[..4] != b"BLTE" {
        return Err(corrupt("record without BLTE signature"));
    }
    let actual: Key = std::array::from_fn(|i| header[15 - i]);
    if actual != *key && (actual[..9] != key[..9] || actual[9..].iter().any(|b| *b != 0)) {
        // This record belongs to another key with the same prefix. It is excluded only when another record
        // of the prefix proves this exact frame as a direct frame of `key`.
        return Ok((Framing::Foreign, frame));
    }
    if actual != *key {
        // The header names only the 9-byte prefix: the BLTE chunk table must hash to the full key.
        let size = be(&base[4..8]) as usize;
        if size == 0 {
            return Err(Error::Unsupported("prefix-only record key with a BLTE frame without a chunk table".into()));
        }
        if frame.size < 12 {
            return Err(corrupt("prefix-only record shorter than a BLTE header"));
        }
        w.add(12)?;
        let mut first = [0u8; 12];
        record_read(f, frame.offset, frame.size, 0, &mut first)?;
        let count = be(&first[9..12]) as usize;
        if first[8] != 15
            || count == 0
            || count > 65536
            || count.checked_mul(24).and_then(|n| n.checked_add(12)) != Some(size)
            || size > frame.size
        {
            return Err(corrupt("prefix-only record BLTE header"));
        }
        w.add(size)?;
        let mut table = Vec::new();
        table.try_reserve_exact(size).map_err(|_| Error::Limit("record header allocation"))?;
        table.resize(size, 0);
        record_read(f, frame.offset, frame.size, 0, &mut table)?;
        if check && md5(&table) != *key {
            return Err(corrupt("prefix-only record BLTE header differs from the encoding key"));
        }
    }
    let n = le32(&header[16..20]);
    if n != entry.size && n.checked_add(RECORD_HEADER as u32) != Some(entry.size) {
        return Err(corrupt("record header size differs from the index"));
    }
    Ok((Framing::Header, frame))
}

/// Where the keys of a table sorted by key start, by their first two bytes: the keys that start with the
/// bytes `b` lie at `[starts[b], starts[b + 1])`. A search then only examines that range.
pub(crate) struct Buckets(Vec<u32>);

impl Buckets {
    /// The buckets of the sorted keys `keys` (their first two bytes, big-endian).
    fn new(n: usize, keys: impl Iterator<Item = u16>) -> Result<Self> {
        u32::try_from(n).map_err(|_| Error::Limit("table size"))?;
        let mut starts = vec![0u32; (1 << 16) + 1];
        for k in keys {
            starts[usize::from(k) + 1] += 1;
        }
        for b in 1..starts.len() {
            starts[b] += starts[b - 1];
        }
        Ok(Self(starts))
    }

    /// The range of positions whose keys start like `key` (at least two bytes).
    fn range(&self, key: &[u8]) -> (usize, usize) {
        let b = usize::from(u16::from_be_bytes([key[0], key[1]]));
        (self.0[b] as usize, self.0[b + 1] as usize)
    }

    /// Bytes held.
    fn bytes(&self) -> usize {
        self.0.len() * std::mem::size_of::<u32>()
    }
}

/// Finds the index records of `key` (binary search over the sorted prefixes of its bucket).
fn first_of(entries: &[Location], buckets: &Buckets, prefix: &[u8; 9], w: &mut Work) -> Result<usize> {
    let (mut low, mut high) = buckets.range(prefix);
    while low < high {
        w.add(1)?;
        let mid = low + (high - low) / 2;
        if entries[mid].prefix < *prefix { low = mid + 1 } else { high = mid }
    }
    Ok(low)
}

impl LocalIndex {
    pub fn open(
        io: Arc<InstallIo>,
        l: Limits,
        verify: bool,
        archive_handles: usize,
        budget: &mut usize,
        w: &mut Work,
        files: &mut MetadataFiles,
    ) -> Result<Self> {
        let mut me = Self {
            entries: Vec::new(),
            buckets: Buckets(Vec::new()),
            io,
            paths: Vec::new(),
            families: Vec::new(),
            used: Vec::new(),
            limits: l,
            verify,
            pool: ArchivePool::new(archive_handles),
        };
        let mut planned = Vec::new();
        for (ordinal, sub) in ["data", "ecache"].iter().enumerate() {
            let dir = Path::new("Data").join(sub);
            let rows = match me.io.enumerate(&dir, l.metadata_files) {
                Ok(rows) => rows,
                Err(Error::Io(e)) if ordinal != 0 && e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e),
            };
            let storage = me.paths.len() as u8;
            me.paths.push(dir.clone());
            // The newest generation of each of the 16 buckets: `BBGGGGGGGG.idx`.
            let mut selected = BTreeMap::<u8, (u32, PathBuf)>::new();
            for row in rows {
                let name = row.to_string_lossy().to_ascii_lowercase();
                if !name.is_ascii()
                    || name.len() != 14
                    || !name.ends_with(".idx")
                    || !name[..10].bytes().all(|b| b.is_ascii_hexdigit())
                {
                    continue;
                }
                let bucket = u8::from_str_radix(&name[..2], 16).map_err(|_| corrupt("index bucket"))?;
                let generation = u32::from_str_radix(&name[2..10], 16).map_err(|_| corrupt("index generation"))?;
                if bucket >= 16 {
                    return Err(corrupt("index bucket out of range"));
                }
                if selected.get(&bucket).is_none_or(|(old, _)| generation > *old) {
                    selected.insert(bucket, (generation, dir.join(row)));
                }
            }
            if selected.is_empty() {
                return Err(Error::MissingData(format!("no .idx files in {}", dir.display())));
            }
            for (bucket, (_, path)) in selected {
                planned.push((bucket, path, storage));
            }
            me.families.push(format!("idx-v2:{sub}"));
        }
        me.used = me.families.iter().map(|_| AtomicUsize::new(0)).collect();
        files.admit(planned.len())?;
        // The index files are read on several threads, each part against all the work and retained bytes
        // left; the sums are checked in order, so the first failing part reports.
        let (base, left) = (*budget, w.left);
        let io = &me.io;
        let parts = par::groups(&planned, 1, |part| {
            let (mut spent, mut work, mut entries) = (base, Work::new(left), Vec::new());
            for (bucket, path, storage) in part {
                let bytes = io.read_file(path, l.metadata_file, &mut work)?;
                parse_idx(&bytes, *bucket, *storage, l, &mut spent, &mut entries, &mut work)?;
            }
            Ok::<_, Error>((entries, spent - base, left - work.left))
        });
        for part in parts {
            let (entries, spent, used) = part?;
            w.add(used)?;
            *budget = budget.checked_add(spent).ok_or(Error::Limit("metadata size overflow"))?;
            if *budget > l.metadata_retained {
                return Err(Error::Limit("index metadata"));
            }
            me.entries.try_reserve_exact(entries.len()).map_err(|_| Error::Limit("index allocation"))?;
            me.entries.extend(entries);
        }
        par::sort_by_key(&mut me.entries, |e| e.prefix[0], |e| e.prefix);
        me.buckets =
            Buckets::new(me.entries.len(), me.entries.iter().map(|e| u16::from_be_bytes([e.prefix[0], e.prefix[1]])))?;
        *budget = budget.checked_add(me.buckets.bytes()).ok_or(Error::Limit("metadata size overflow"))?;
        if *budget > l.metadata_retained {
            return Err(Error::Limit("index metadata"));
        }
        Ok(me)
    }

    /// An open archive: a kept file whose metadata is unchanged since it was checked at open, or the
    /// archive opened (and checked) again.
    fn archive(&self, storage: u8, archive: u16) -> Result<Arc<InstallFile>> {
        let key = (storage, archive);
        let usable = |kept: &Option<Arc<InstallFile>>| kept.as_ref().filter(|f| f.unchanged()).cloned();
        let kept = self.pool.get(key);
        if let Some(file) = usable(&kept) {
            return Ok(file);
        }
        // The pool again once it is this read's turn: a read that opened the archive meanwhile kept its file.
        let turn = self.pool.turn(key);
        let kept = if turn.is_some() { self.pool.get(key) } else { kept };
        if let Some(file) = usable(&kept) {
            return Ok(file);
        }
        let path = self.paths[storage as usize].join(format!("data.{archive:03}"));
        let file = Arc::new(self.io.open(&path)?);
        self.pool.opened();
        self.pool.put(key, &file, kept.as_ref());
        Ok(file)
    }

    /// Closes the kept archive files.
    pub fn release_archives(&self) {
        self.pool.clear();
    }

    /// (archive files kept, archive files opened so far)
    pub fn archive_counts(&self) -> (usize, usize) {
        self.pool.counts()
    }

    /// The one frame the index proves for `key`, and where its bytes come from. `check`: hash the BLTE
    /// headers of records that do not name the full key. `whole`: when one record has the key's prefix and it
    /// is at most `cap` and at most `whole` bytes, read the record whole once and take the checks and the
    /// frame from those bytes (0: never).
    fn location(&self, key: &Key, cap: usize, check: bool, whole: usize, w: &mut Work) -> Result<(Frame, Source)> {
        let prefix: [u8; 9] = key[..9].try_into().expect("9 of 16 bytes");
        let start = first_of(&self.entries, &self.buckets, &prefix, w)?;
        if whole > 0 {
            if let Some(found) = self.location_whole(start, &prefix, key, cap.min(whole), check, w)? {
                return Ok(found);
            }
        }
        // One handle per archive: the checks and the bytes come from the same open file.
        let mut archives: Vec<((u8, u16), Arc<InstallFile>)> = Vec::new();
        let mut selected: Option<(Frame, Framing)> = None;
        let mut foreign = Vec::new();
        for (ordinal, entry) in self.entries[start..].iter().enumerate() {
            w.add(1)?;
            if entry.prefix != prefix {
                break;
            }
            if ordinal == MAX_CANDIDATES {
                return Err(Error::Limit("index records of one key"));
            }
            let at = (entry.storage, entry.archive);
            let file = match archives.iter().position(|(k, _)| *k == at) {
                Some(i) => &archives[i].1,
                None => {
                    archives.push((at, self.archive(entry.storage, entry.archive)?));
                    &archives[archives.len() - 1].1
                }
            };
            let (kind, frame) = probe_candidate(&**file, file.len(), entry, key, self.limits, cap, check, w)?;
            if kind == Framing::Foreign {
                foreign.push(frame);
                continue;
            }
            if let Some((prior, _)) = selected {
                if frame != prior {
                    return Err(corrupt("two different indexed frames for one encoding key"));
                }
            }
            if selected.is_none() || kind == Framing::Direct {
                selected = Some((frame, kind));
            }
        }
        let proven_direct =
            |frame: Frame| selected.is_some_and(|(chosen, mode)| mode == Framing::Direct && chosen == frame);
        if foreign.iter().any(|frame| !proven_direct(*frame)) {
            return Err(corrupt(FOREIGN));
        }
        let (frame, _) = selected
            .ok_or_else(|| Error::MissingData(format!("encoding key {} not in the local indices", config::hex(key))))?;
        let file = archives
            .into_iter()
            .find(|(k, _)| *k == (frame.storage, frame.archive))
            .ok_or_else(|| corrupt("selected archive missing"))?
            .1;
        Ok((frame, Source::File(file)))
    }

    /// [`Self::location`] from one read of the whole record, when the key's prefix has exactly one record of
    /// at most `cap` bytes inside its archive (`None` otherwise).
    fn location_whole(
        &self,
        start: usize,
        prefix: &[u8; 9],
        key: &Key,
        cap: usize,
        check: bool,
        w: &mut Work,
    ) -> Result<Option<(Frame, Source)>> {
        let mut records = self.entries[start..].iter().take(2).take_while(|e| e.prefix == *prefix);
        let (Some(entry), None) = (records.next(), records.next()) else { return Ok(None) };
        let size = entry.size as usize;
        if size > cap {
            return Ok(None);
        }
        w.add(2)?;
        let file = self.archive(entry.storage, entry.archive)?;
        let end = entry.offset.checked_add(u64::from(entry.size)).ok_or(Error::Limit("archive offset overflow"))?;
        if end > file.len() {
            return Err(corrupt("indexed record outside its archive"));
        }
        let mut bytes = blte::Buffer::zeroed(size).ok_or(Error::Limit("record allocation"))?;
        file.read_exact_at(&mut bytes, entry.offset)?;
        let record = Loaded { base: entry.offset, bytes: &bytes };
        let (kind, frame) = probe_candidate(&record, file.len(), entry, key, self.limits, cap, check, w)?;
        if kind == Framing::Foreign {
            return Err(corrupt(FOREIGN));
        }
        let at = (frame.offset - entry.offset) as usize;
        Ok(Some((frame, Source::Loaded(bytes, at))))
    }

    /// Whether any index record has the prefix of `key`. A hint only: reads prove the frame.
    pub fn has_candidate(&self, key: &Key, work: &mut Work) -> Result<bool> {
        let prefix: [u8; 9] = key[..9].try_into().expect("9 of 16 bytes");
        let at = first_of(&self.entries, &self.buckets, &prefix, work)?;
        Ok(self.entries.get(at).is_some_and(|entry| entry.prefix == prefix))
    }

    /// Whether the index places a frame for the file body `key` (of any size).
    pub fn verify(&self, key: &Key, w: &mut Work) -> Result<()> {
        self.location(key, usize::MAX, self.verify, 0, w).map(|_| ())
    }

    /// A file body: its encoded and decoded sizes come from the payload budget of the request; its encoded
    /// frame is at most `cap` bytes. `whole`: the frame is going to be decoded with [`Self::decode_plan`]; a
    /// record of up to [`blte::KEEP`] bytes is then read whole (see [`Self::location`]).
    pub fn plan_asset_read(
        &self,
        key: &Key,
        cap: usize,
        expected: usize,
        whole: bool,
        work: &mut Work,
        payload: &mut blte::AssetPayload,
    ) -> Result<ReadPlan> {
        let (frame, source) = self.location(key, cap, self.verify, if whole { blte::KEEP } else { 0 }, work)?;
        let credit = payload.admit(frame.size, expected)?;
        Ok(ReadPlan { frame, source, credit })
    }

    /// A metadata file: its encoded and decoded sizes come from the structural work budget.
    pub fn plan_read(&self, key: &Key, cap: usize, expected: usize, w: &mut Work) -> Result<ReadPlan> {
        let (frame, source) = self.location(key, cap.min(self.limits.encoded_span), true, usize::MAX, w)?;
        let credit = blte::admit(frame.size, expected, w)?;
        Ok(ReadPlan { frame, source, credit })
    }

    pub fn load_plan(&self, plan: ReadPlan) -> Result<EncodedInput> {
        let frame = plan.frame;
        let (bytes, start) = match plan.source {
            Source::Loaded(bytes, start) => (bytes, start),
            Source::File(file) => {
                let mut bytes = blte::Buffer::zeroed(frame.size).ok_or(Error::Limit("encoded frame allocation"))?;
                record_read(&*file, frame.offset, frame.size, 0, &mut bytes)?;
                (bytes, 0)
            }
        };
        if bytes.len().checked_sub(start) != Some(frame.size) {
            return Err(corrupt("loaded frame size"));
        }
        self.count_read(frame)?;
        Ok(EncodedInput { bytes, start, credit: plan.credit })
    }

    /// Decodes a planned file body to exactly `expected` bytes, at most `cap`: from the record read whole, or
    /// from its archive a window at a time (see [`blte::decode_from`]).
    pub fn decode_plan(&self, plan: ReadPlan, ekey: &Key, ckey: Key, expected: usize, cap: usize) -> Result<Vec<u8>> {
        let frame = plan.frame;
        self.count_read(frame)?;
        let (l, verify) = (self.limits, self.verify);
        match &plan.source {
            Source::Loaded(bytes, start) => {
                let input = bytes.get(*start..).filter(|b| b.len() == frame.size);
                let input = input.ok_or_else(|| corrupt("loaded frame size"))?;
                blte::decode_admitted(input, ekey, Some(ckey), expected, cap, l, verify, &plan.credit)
            }
            Source::File(file) => blte::decode_from(
                &**file,
                frame.offset,
                frame.size,
                ekey,
                Some(ckey),
                expected,
                cap,
                l,
                verify,
                &plan.credit,
                blte::WINDOW,
            ),
        }
    }

    /// Decodes a planned frame into `out` straight from its archive (see [`blte::decode_to`]).
    pub fn stream_plan(
        &self,
        plan: ReadPlan,
        ekey: &Key,
        ckey: Key,
        expected: usize,
        out: &mut dyn std::io::Write,
    ) -> Result<()> {
        let frame = plan.frame;
        self.count_read(frame)?;
        let (l, verify) = (self.limits, self.verify);
        match &plan.source {
            Source::File(file) => blte::decode_to(
                &**file,
                frame.offset,
                frame.size,
                ekey,
                ckey,
                expected,
                l,
                verify,
                plan.credit,
                out,
                blte::PIECE,
            ),
            Source::Loaded(bytes, start) => {
                let frame_bytes = bytes.get(*start..).ok_or_else(|| corrupt("loaded frame size"))?;
                blte::decode_to(
                    frame_bytes,
                    0,
                    frame.size,
                    ekey,
                    ckey,
                    expected,
                    l,
                    verify,
                    plan.credit,
                    out,
                    blte::PIECE,
                )
            }
        }
    }

    fn count_read(&self, frame: Frame) -> Result<()> {
        self.used.get(frame.storage as usize).ok_or_else(|| corrupt("index family"))?.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }

    pub fn usage(&self) -> Result<BTreeMap<String, usize>> {
        let mut out = BTreeMap::new();
        for (family, n) in self.families.iter().zip(&self.used) {
            let n = n.load(Ordering::Relaxed);
            if n > 0 {
                *out.entry(family.clone()).or_default() += n;
            }
        }
        Ok(out)
    }
}

/// An `.idx` version 2 file: a guarded 16-byte header, then one guarded block of 18-byte records
/// (9-byte key prefix, 5-byte big-endian archive number and offset, 4-byte little-endian size).
fn parse_idx(
    b: &[u8],
    bucket: u8,
    storage: u8,
    l: Limits,
    budget: &mut usize,
    out: &mut Vec<Location>,
    w: &mut Work,
) -> Result<()> {
    let h = slice(b, 0, 24)?;
    w.add(16)?;
    if le32(&h[..4]) != 16 || hashlittle(&h[8..24], 0) != le32(&h[4..8]) {
        return Err(corrupt("index header size or checksum"));
    }
    if u16::from_le_bytes([h[8], h[9]]) != 7 || h[10] != bucket || h[11] != 0 || h[12..15] != [4, 5, 9] {
        return Err(Error::Unsupported("index header format".into()));
    }
    let bits = h[15];
    if bits == 0 || bits > 39 {
        return Err(corrupt("index offset bits"));
    }
    let block = slice(b, 32, 8)?;
    let size = le32(&block[..4]) as usize;
    if size == 0 || size % 18 != 0 {
        return Err(Error::Unsupported("index record block layout".into()));
    }
    let entries = slice(b, 40, size)?;
    w.add(size)?;
    // The block checksum is the running `hashlittle2` over the records; some writers store the running
    // `hashlittle` instead.
    let (mut high, mut low, mut alternate) = (0, 0, 0);
    for e in entries.chunks_exact(18) {
        hashlittle2(e, &mut high, &mut low);
        alternate = hashlittle(e, alternate);
    }
    if high != le32(&block[4..8]) && alternate != le32(&block[4..8]) {
        return Err(corrupt("index record block checksum"));
    }
    let count = size / 18;
    let charge = count.checked_mul(std::mem::size_of::<Location>()).ok_or(Error::Limit("index size"))?;
    *budget = budget.checked_add(charge).ok_or(Error::Limit("metadata size overflow"))?;
    if *budget > l.metadata_retained {
        return Err(Error::Limit("index metadata"));
    }
    out.try_reserve_exact(count).map_err(|_| Error::Limit("index allocation"))?;
    for e in entries.chunks_exact(18) {
        let packed = be(&e[9..14]);
        let archive = packed >> bits;
        if archive > 1023 {
            return Err(corrupt("archive number"));
        }
        out.push(Location {
            prefix: e[..9].try_into().expect("9 bytes"),
            storage,
            archive: archive as u16,
            offset: packed & ((1u64 << bits) - 1),
            size: le32(&e[14..18]),
        });
    }
    Ok(())
}

/// One ENCODING row: an encoding key, its content key and the decoded size.
#[derive(Clone, Debug)]
pub(crate) struct Encoded {
    pub ekey: Key,
    pub ckey: Key,
    pub bytes: usize,
}

pub(crate) struct Encoding {
    /// Sorted by encoding key.
    entries: Vec<Encoded>,
    buckets: Buckets,
}

impl Encoding {
    /// The ENCODING table: a 22-byte header, the content-key page index and pages, then the encoding-key
    /// page index and pages (every page is checked against its MD5).
    pub fn parse(b: &[u8], l: Limits, budget: &mut usize, w: &mut Work) -> Result<Self> {
        let h = slice(b, 0, 22)?;
        if &h[..2] != b"EN" || h[2] != 1 || h[3] != 16 || h[4] != 16 || h[17] != 0 {
            return Err(Error::Unsupported("ENCODING header".into()));
        }
        let cps = be(&h[5..7]) as usize * 1024;
        let eps = be(&h[7..9]) as usize * 1024;
        let cp = be(&h[9..13]) as usize;
        let ep = be(&h[13..17]) as usize;
        let spec = be(&h[18..22]) as usize;
        if cps == 0 || eps == 0 || cp == 0 || ep == 0 || spec == 0 {
            return Err(corrupt("ENCODING header counts"));
        }
        let over = || Error::Limit("ENCODING offsets");
        let cindex = 22usize.checked_add(spec).ok_or_else(over)?;
        let cdata = cindex.checked_add(cp.checked_mul(32).ok_or_else(over)?).ok_or_else(over)?;
        let eindex = cdata.checked_add(cp.checked_mul(cps).ok_or_else(over)?).ok_or_else(over)?;
        let edata = eindex.checked_add(ep.checked_mul(32).ok_or_else(over)?).ok_or_else(over)?;
        slice(b, edata, ep.checked_mul(eps).ok_or_else(over)?)?;
        w.add(cp.checked_mul(cps).and_then(|n| ep.checked_mul(eps).and_then(|m| n.checked_add(m))).ok_or_else(over)?)?;
        // Every page with its checksum: the content-key pages, then the encoding-key pages.
        let mut pages = Vec::new();
        for page in 0..cp {
            pages.push((slice(b, cdata + page * cps, cps)?, slice(b, cindex + page * 32 + 16, 16)?));
        }
        for page in 0..ep {
            pages.push((slice(b, edata + page * eps, eps)?, slice(b, eindex + page * 32 + 16, 16)?));
        }
        // The checksums are computed on other threads while the rows are read. A page is checked before its
        // rows are read, so the first error in that order is the one reported.
        let (sums, rows) = par::join(
            || par::groups(&pages, 1, |part| part.iter().map(|(bytes, sum)| md5(bytes) == **sum).collect::<Vec<_>>()),
            || Self::rows(&pages[..cp], l, budget),
        );
        let failed = sums.concat().iter().position(|ok| !ok);
        let mut entries = match (rows, failed) {
            (Err((page, e)), failed) if failed.is_none_or(|f| f > page) => return Err(e),
            (_, Some(f)) if f < cp => return Err(corrupt("ENCODING content-key page checksum")),
            (_, Some(_)) => return Err(corrupt("ENCODING encoding-key page checksum")),
            (Err((_, e)), None) => return Err(e),
            (Ok(rows), None) => rows,
        };
        par::sort_by_key(&mut entries, |e| e.ekey[0], |e| e.ekey);
        let buckets = Buckets::new(entries.len(), entries.iter().map(|e| u16::from_be_bytes([e.ekey[0], e.ekey[1]])))?;
        *budget = budget.checked_add(buckets.bytes()).ok_or(Error::Limit("metadata size overflow"))?;
        if *budget > l.metadata_retained {
            return Err(Error::Limit("ENCODING metadata"));
        }
        Ok(Self { entries, buckets })
    }

    /// The rows of the content-key pages; an error with the number of the page it is in.
    fn rows(
        pages: &[(&[u8], &[u8])],
        l: Limits,
        budget: &mut usize,
    ) -> std::result::Result<Vec<Encoded>, (usize, Error)> {
        let mut entries = Vec::new();
        for (page, (bytes, _)) in pages.iter().enumerate() {
            let fail = |e: Error| (page, e);
            let mut pos = 0;
            while pos < bytes.len() {
                let keys = bytes[pos] as usize;
                if keys == 0 {
                    if bytes[pos..].iter().any(|x| *x != 0) {
                        return Err(fail(corrupt("ENCODING page padding")));
                    }
                    break;
                }
                let n = 22usize
                    .checked_add(keys.checked_mul(16).ok_or(Error::Limit("ENCODING key count")).map_err(fail)?)
                    .ok_or(Error::Limit("ENCODING row"))
                    .map_err(fail)?;
                let row = slice(bytes, pos, n).map_err(fail)?;
                let decoded =
                    usize::try_from(be(&row[1..6])).map_err(|_| Error::Limit("ENCODING decoded size")).map_err(fail)?;
                let ckey: Key = row[6..22].try_into().expect("16 bytes");
                let add = keys
                    .checked_mul(std::mem::size_of::<Encoded>())
                    .ok_or(Error::Limit("ENCODING metadata"))
                    .map_err(fail)?;
                *budget = budget.checked_add(add).ok_or(Error::Limit("metadata size overflow")).map_err(fail)?;
                if *budget > l.metadata_retained {
                    return Err(fail(Error::Limit("ENCODING metadata")));
                }
                entries.try_reserve_exact(keys).map_err(|_| fail(Error::Limit("ENCODING allocation")))?;
                for raw in row[22..].chunks_exact(16) {
                    entries.push(Encoded { ekey: raw.try_into().expect("16 bytes"), ckey, bytes: decoded });
                }
                pos += n;
            }
        }
        Ok(entries)
    }

    /// The row of a full (16-byte) or truncated (9-byte) encoding key. Rows of a truncated key that differ
    /// in anything are ambiguous.
    pub fn resolve(&self, key: &[u8], w: &mut Work) -> Result<&Encoded> {
        if !matches!(key.len(), 9 | 16) {
            return Err(corrupt("encoding key width"));
        }
        let (mut low, mut high) = self.buckets.range(key);
        while low < high {
            w.add(1)?;
            let mid = low + (high - low) / 2;
            if self.entries[mid].ekey[..key.len()] < *key { low = mid + 1 } else { high = mid }
        }
        w.add(1)?;
        let first = self
            .entries
            .get(low)
            .filter(|e| e.ekey[..key.len()] == *key)
            .ok_or_else(|| Error::MissingData(format!("encoding key {} not in ENCODING", config::hex(key))))?;
        for e in &self.entries[low + 1..] {
            w.add(1)?;
            if e.ekey[..key.len()] != *key {
                break;
            }
            if e.ekey != first.ekey || e.ckey != first.ckey || e.bytes != first.bytes {
                return Err(corrupt("ambiguous truncated encoding key"));
            }
        }
        Ok(first)
    }
}
