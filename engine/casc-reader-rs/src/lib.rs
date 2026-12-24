//! Read-only reader for the local CASC storage of an installed game.
//!
//! It reads the active build of an installation (`.build.info`, the build and CDN configuration under
//! `Data/config`), the local indices (`Data/data/*.idx`, `Data/ecache/*.idx`), the ENCODING table and the TVFS
//! manifests, and decodes BLTE-encoded files from the `data.NNN` archives. Nothing is written, nothing is
//! fetched from a network, and encrypted BLTE chunks are not supported.
//!
//! Every read is bounded by [`Limits`]. The metadata read at open is checked against its keys: the
//! configuration files against their file names, the index checksums, the ENCODING pages, and the ENCODING
//! table and TVFS manifests against their encoding and content keys. File bodies are checked against their
//! keys (BLTE header, chunk checksums, content key) when [`Options::verify`] is on; their structure always
//! is. Large files can be streamed into a writer ([`Storage::stream_bounded`]). All file access stays inside
//! the installation root and never follows a symbolic link, junction or other reparse point (see `io.rs`).
//!
//! The formats follow the documentation and code of CascLib and cascette-rs (see `NOTICE.md`).
#![forbid(unsafe_code)]

mod blte;
mod catalogue;
mod config;
mod index;
mod io;
mod lookup3;
mod par;
#[cfg(test)]
mod tests;
mod tvfs;

use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

pub use catalogue::{DirEntry, Entry, EntryKind};

/// A full 16-byte MD5 key (content key or encoding key).
pub type Key = [u8; 16];
/// A SHA-256 digest.
pub type Key32 = [u8; 32];
pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    /// The operating system refused an operation.
    Io(std::io::Error),
    /// The storage contradicts itself or its own keys.
    Corrupt(String),
    /// A valid structure this reader does not handle.
    Unsupported(String),
    /// A configured [`Limits`] bound was reached.
    Limit(&'static str),
    /// `.build.info` differs from the one the storage was opened with.
    ChangedContext,
    /// No file of that path exists in the storage.
    NotFound(String),
    /// The storage names the file, but its data is not installed locally.
    MissingData(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(e) => write!(f, "CASC I/O: {e}"),
            Self::Corrupt(s) => write!(f, "CASC corrupt: {s}"),
            Self::Unsupported(s) => write!(f, "CASC unsupported: {s}"),
            Self::Limit(s) => write!(f, "CASC limit reached: {s}"),
            Self::ChangedContext => write!(f, "CASC installation changed (.build.info differs)"),
            Self::NotFound(s) => write!(f, "CASC file not found: {s}"),
            Self::MissingData(s) => write!(f, "CASC data not installed: {s}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(e) => Some(e),
            _ => None,
        }
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

pub(crate) fn corrupt(s: impl Into<String>) -> Error {
    Error::Corrupt(s.into())
}

pub(crate) fn md5(b: &[u8]) -> Key {
    md5::Md5::digest(b).into()
}

/// Big-endian unsigned integer of up to 8 bytes.
pub(crate) fn be(b: &[u8]) -> u64 {
    b.iter().fold(0, |n, x| (n << 8) | u64::from(*x))
}

pub(crate) fn le32(b: &[u8]) -> u32 {
    u32::from_le_bytes([b[0], b[1], b[2], b[3]])
}

pub(crate) fn slice(b: &[u8], at: usize, len: usize) -> Result<&[u8]> {
    let end = at.checked_add(len).ok_or(Error::Limit("offset overflow"))?;
    b.get(at..end).ok_or_else(|| corrupt("truncated extent"))
}

/// Bounds of one storage. Every count and size the storage declares is checked against these before
/// anything is allocated or read for it.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Largest metadata file (configuration, index, ENCODING, TVFS manifest), decoded.
    pub metadata_file: usize,
    /// All metadata kept in memory together.
    pub metadata_retained: usize,
    /// Number of metadata files read at open.
    pub metadata_files: usize,
    /// TVFS nesting (path table folders and mounted manifests).
    pub depth: usize,
    /// Longest path, in bytes.
    pub path_bytes: usize,
    /// Spans of one file (TVFS allows at most 224).
    pub spans: usize,
    /// Chunks of one BLTE frame (at most 65536).
    pub chunks: usize,
    /// Largest encoded frame of one file.
    pub encoded_span: usize,
    /// Largest decoded file.
    pub output: usize,
    /// Structural work of one operation (table walks, searches, bytes hashed at open).
    pub work: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            metadata_file: 128 << 20,
            metadata_retained: 256 << 20,
            metadata_files: 4096,
            depth: 64,
            path_bytes: 4096,
            spans: 224,
            chunks: 65536,
            encoded_span: 128 << 20,
            output: 512 << 20,
            work: 64_000_000,
        }
    }
}

impl Limits {
    fn validate(self) -> Result<Self> {
        let bad = self.metadata_file == 0
            || self.metadata_retained < self.metadata_file
            || self.metadata_files == 0
            || self.depth == 0
            || self.depth > 64
            || self.path_bytes == 0
            || self.spans == 0
            || self.spans > 224
            || self.chunks == 0
            || self.chunks > 65536
            || self.encoded_span == 0
            || self.output == 0
            || self.work == 0;
        if bad { Err(Error::Limit("invalid limits")) } else { Ok(self) }
    }
}

/// How operations notice that `.build.info` changed since the storage was opened (for example, because the
/// game was updated). The check runs after each [`Storage::read`], [`Storage::read_bounded`],
/// [`Storage::stream_bounded`], [`Storage::contains`], [`Storage::entry`], [`Storage::list`] and
/// [`Storage::list_dir`]: a changed `.build.info` replaces the result (or the error) with
/// [`Error::ChangedContext`] and closes the kept archive files.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ContextCheck {
    /// Operations do not look at `.build.info`; only [`Storage::check_unchanged`] does.
    Never,
    /// `.build.info` is looked up by name (one metadata query, no open, no read) and its metadata compared
    /// with that taken when it was last hashed: length and modification time, and the device and inode
    /// numbers, mode and change time (Unix) or creation time and attributes (Windows). Only when they
    /// differ, or when the file had been modified (on Unix also changed) less than 2 seconds before it was
    /// hashed, is it read and hashed again. On Unix this notices every write and replacement; on Windows a
    /// rewrite of the same length whose writer sets the modification time back is not noticed (see the
    /// README).
    #[default]
    Metadata,
    /// `.build.info` is read and hashed after each operation.
    Full,
}

/// How a storage reads: its [`Limits`], whether file bodies are checked against their keys, how many
/// open archive handles it keeps, and how reads check `.build.info`.
#[derive(Clone, Copy, Debug)]
pub struct Options {
    pub limits: Limits,
    /// Check every file body against its keys: the BLTE header (or a frame without a chunk table) against
    /// the encoding key, every chunk against its MD5 in the chunk table, and the decoded file against its
    /// content key. Off by default: the bytes the local index places for a key are then trusted. The
    /// structural checks (sizes, extents, chunk table, zlib stream ends) always run, and so do the checks
    /// of the metadata read at open.
    pub verify: bool,
    /// Open archive files kept for reuse between reads (0: every read opens its archive).
    pub archive_handles: usize,
    /// How reads check that `.build.info` is unchanged (default [`ContextCheck::Metadata`]).
    pub context_check: ContextCheck,
}

impl Default for Options {
    fn default() -> Self {
        Self { limits: Limits::default(), verify: false, archive_handles: 64, context_check: ContextCheck::Metadata }
    }
}

impl From<Limits> for Options {
    fn from(limits: Limits) -> Self {
        Self { limits, ..Self::default() }
    }
}

/// A countdown of structural work; every step of a walk or search takes from it.
pub(crate) struct Work {
    left: usize,
}

impl Work {
    pub fn new(n: usize) -> Self {
        Self { left: n }
    }
    pub fn add(&mut self, n: usize) -> Result<()> {
        self.left = self.left.checked_sub(n).ok_or(Error::Limit("work"))?;
        Ok(())
    }
}

/// A countdown of metadata files, admitted before any of them is read.
pub(crate) struct MetadataFiles {
    left: usize,
}

impl MetadataFiles {
    fn new(n: usize) -> Self {
        Self { left: n }
    }
    fn admit(&mut self, n: usize) -> Result<()> {
        self.left = self.left.checked_sub(n).ok_or(Error::Limit("metadata files"))?;
        Ok(())
    }
}

/// What an open storage holds and has read.
#[derive(Clone, Debug)]
pub struct Stats {
    /// Metadata bytes kept in memory.
    pub metadata_bytes: usize,
    /// Metadata files read at open.
    pub metadata_files: usize,
    /// Structural work spent at open.
    pub metadata_work: usize,
    /// Local index records.
    pub index_records: usize,
    /// TVFS manifests loaded.
    pub manifests: usize,
    /// Local index families (`idx-v2:data`, `idx-v2:ecache`).
    pub index_families: Vec<String>,
    /// Archive reads per index family.
    pub block_reads: BTreeMap<String, usize>,
    /// Archive files opened so far.
    pub archive_opens: usize,
    /// Open archive files kept for reuse now.
    pub archive_handles: usize,
}

/// An open, read-only CASC storage. Reads take `&self`; the storage can be shared between threads.
pub struct Storage {
    config: config::Config,
    index: index::LocalIndex,
    encoding: index::Encoding,
    roots: BTreeMap<Key, tvfs::Root>,
    limits: Limits,
    options: Options,
    stats: Stats,
    catalogue: OnceLock<Vec<Entry>>,
}

/// The SHA-256 of `.build.info` in an installation root. A game update rewrites that file.
pub fn build_info_sha256(root: &Path) -> Result<Key32> {
    let io = io::InstallIo::new(root)?;
    let bytes = io.read_file(Path::new(".build.info"), 1 << 20, &mut Work::new(1 << 20))?;
    Ok(Sha256::digest(bytes).into())
}

impl Storage {
    /// Opens the active build of the installation at `root` with the default [`Options`].
    pub fn open(root: &Path) -> Result<Self> {
        Self::open_with(root, Options::default())
    }

    /// Opens the active build of the installation at `root` with [`Options`] or just [`Limits`].
    pub fn open_with(root: &Path, options: impl Into<Options>) -> Result<Self> {
        Self::open_impl(root, None, options.into())
    }

    /// Opens the installation at `root` only if its `.build.info` has the SHA-256 `expected`
    /// ([`Error::ChangedContext`] otherwise).
    pub fn open_expecting(root: &Path, expected: Key32, options: impl Into<Options>) -> Result<Self> {
        Self::open_impl(root, Some(expected), options.into())
    }

    fn open_impl(root: &Path, expected: Option<Key32>, options: Options) -> Result<Self> {
        let limits = options.limits.validate()?;
        let mut files = MetadataFiles::new(limits.metadata_files);
        // .build.info and the build and CDN configurations
        files.admit(3)?;
        let mut work = Work::new(limits.work);
        let config = config::Config::open(root, expected, &mut work)?;
        let manifests = config.roots.values().map(|s| s.1).collect::<std::collections::BTreeSet<_>>().len();
        // the manifests and ENCODING
        files.admit(manifests.checked_add(1).ok_or(Error::Limit("metadata count overflow"))?)?;
        let mut budget = config.total_bytes;
        let index = index::LocalIndex::open(
            config.io.clone(),
            limits,
            options.verify,
            options.archive_handles,
            &mut budget,
            &mut work,
            &mut files,
        )?;

        // ENCODING and the TVFS manifests are loaded at once, each against its own count of work and
        // retained bytes; the sums are checked after both.
        let mut parts = [(budget, Work::new(work.left)), (budget, Work::new(work.left))];
        let [(eb, ew), (mb, mw)] = &mut parts;
        let (encoding, roots) = par::join(
            || Self::load_encoding(&config, &index, limits, eb, ew),
            || Self::load_manifests(&config, &index, limits, mb, mw),
        );
        let (encoding, roots) = (encoding?, roots?);
        let (base, left) = (budget, work.left);
        for (spent, w) in &parts {
            work.add(left - w.left)?;
            budget = budget.checked_add(spent - base).ok_or(Error::Limit("metadata arithmetic"))?;
        }
        if budget > limits.metadata_retained {
            return Err(Error::Limit("retained metadata"));
        }
        if !roots.contains_key(&config.root_key) {
            return Err(corrupt("vfs-root manifest absent"));
        }
        let stats = Stats {
            metadata_bytes: budget,
            metadata_files: limits.metadata_files - files.left,
            metadata_work: limits.work - work.left,
            index_records: index.entries.len(),
            manifests: roots.len(),
            index_families: index.families.clone(),
            block_reads: index.usage()?,
            archive_opens: 0,
            archive_handles: 0,
        };
        config.check_fingerprint()?;
        Ok(Self {
            config,
            index,
            encoding,
            roots,
            limits,
            options: Options { limits, ..options },
            stats,
            catalogue: OnceLock::new(),
        })
    }

    /// The ENCODING table; `budget` and `work` count what it retains and costs.
    fn load_encoding(
        config: &config::Config,
        index: &index::LocalIndex,
        limits: Limits,
        budget: &mut usize,
        work: &mut Work,
    ) -> Result<index::Encoding> {
        let (ckey, ekey, size) = config.encoding()?;
        if size > limits.metadata_file || size > limits.output {
            return Err(Error::Limit("ENCODING size"));
        }
        let plan = index.plan_read(&ekey, limits.encoded_span, size, work)?;
        let encoded = index.load_plan(plan)?;
        if encoded.frame().len() != config.encoded_size("encoding")? {
            return Err(corrupt("configured ENCODING encoded size"));
        }
        let decoded =
            blte::decode_metadata(encoded.frame(), &ekey, size, limits.metadata_file, limits, &encoded.credit)?;
        drop(encoded);
        // The content key is checked while the table is read; a wrong one is reported first.
        let (sound, encoding) = par::join_if(
            decoded.len() >= par::LARGE,
            || md5(&decoded) == ckey,
            || index::Encoding::parse(&decoded, limits, budget, work),
        );
        if !sound {
            return Err(corrupt("decoded file differs from its size or content key"));
        }
        encoding
    }

    /// The TVFS manifests by encoding key; `budget` and `work` count what they retain and cost.
    fn load_manifests(
        config: &config::Config,
        index: &index::LocalIndex,
        limits: Limits,
        budget: &mut usize,
        work: &mut Work,
    ) -> Result<BTreeMap<Key, tvfs::Root>> {
        let mut roots = BTreeMap::new();
        for (name, &(ckey, ekey, size)) in &config.roots {
            if roots.contains_key(&ekey) {
                continue;
            }
            *budget = budget.checked_add(size).ok_or(Error::Limit("metadata arithmetic"))?;
            if *budget > limits.metadata_retained {
                return Err(Error::Limit("retained metadata"));
            }
            if size > limits.metadata_file || size > limits.output {
                return Err(Error::Limit("TVFS manifest size"));
            }
            let plan = index.plan_read(&ekey, limits.encoded_span, size, work)?;
            let bytes = index.load_plan(plan)?;
            if bytes.frame().len() != config.encoded_size(name)? {
                return Err(corrupt("configured TVFS encoded size"));
            }
            let data = blte::decode_metadata(bytes.frame(), &ekey, size, limits.metadata_file, limits, &bytes.credit)?;
            drop(bytes);
            roots.insert(ekey, tvfs::Root::parse(data, Some(ckey), limits, work)?);
        }
        Ok(roots)
    }

    /// The canonical installation root.
    pub fn root(&self) -> &Path {
        self.config.io.root()
    }

    /// The SHA-256 of the `.build.info` the storage was opened with.
    pub fn build_info_sha256(&self) -> Key32 {
        self.config.build_sha
    }

    /// The `Version` column of the active build.
    pub fn version(&self) -> &str {
        &self.config.version
    }

    pub fn limits(&self) -> Limits {
        self.limits
    }

    pub fn options(&self) -> Options {
        self.options
    }

    pub fn stats(&self) -> Result<Stats> {
        let mut out = self.stats.clone();
        out.block_reads = self.index.usage()?;
        (out.archive_handles, out.archive_opens) = self.index.archive_counts();
        Ok(out)
    }

    /// [`Error::ChangedContext`] if `.build.info` changed since the storage was opened: it is read and
    /// hashed, whatever [`Options::context_check`] says. A changed context also closes the kept archive files.
    pub fn check_unchanged(&self) -> Result<()> {
        self.config.check().inspect_err(|_| self.index.release_archives())
    }

    /// The check of [`Options::context_check`] after an operation: a changed context replaces its result,
    /// an error too (the change may have caused it), and closes the kept archive files.
    fn checked<T>(&self, result: Result<T>) -> Result<T> {
        let check = match self.options.context_check {
            ContextCheck::Never => return result,
            ContextCheck::Metadata => self.config.check_fingerprint(),
            ContextCheck::Full => self.config.check(),
        };
        match check {
            Err(Error::ChangedContext) => {
                self.index.release_archives();
                Err(Error::ChangedContext)
            }
            // The operation's own error, if any, says more than a failed check.
            Err(e) => result.and(Err(e)),
            Ok(()) => result,
        }
    }

    /// The spans of a file: `None` when the path names no file. `prove`: also prove that the local indices
    /// place the encoded data of every span (a read proves it when it plans the read).
    fn lookup(&self, path: &str, prove: bool, work: &mut Work) -> Result<Option<Vec<tvfs::Span>>> {
        let path = config::original_path(path, self.limits.path_bytes)?;
        let request = format!("data:{path}");
        let mut remaining = request.as_str();
        let mut key = self.config.root_key;
        for _ in 0..self.limits.depth {
            let root = self.roots.get(&key).ok_or_else(|| corrupt("missing referenced TVFS manifest"))?;
            let Some(hit) = root.lookup(remaining, self.limits, work)? else { return Ok(None) };
            if let Some((rest, delimiter)) = hit.remaining {
                if hit.spans.len() != 1 {
                    return Err(corrupt("multi-span directory mount"));
                }
                // A mount names one of the manifests of the build configuration (vfs-N), which need not
                // appear as ordinary rows of ENCODING.
                work.add(self.roots.len())?;
                let ekey = &hit.spans[0].ekey;
                let matches: Vec<_> = self.roots.keys().filter(|k| k.starts_with(ekey)).copied().collect();
                if matches.len() > 1 {
                    return Err(corrupt("ambiguous truncated TVFS mount key"));
                }
                let Some(mount) = matches.first() else {
                    if delimiter == b':' {
                        return Err(Error::MissingData("namespace mount not among the configured manifests".into()));
                    }
                    // A file named like a folder of the request: the request names nothing.
                    let leaf = self.encoding.resolve(ekey, work)?;
                    self.index.verify(&leaf.ekey, work)?;
                    return Ok(None);
                };
                if hit.spans[0].offset != 0 {
                    return Err(Error::Unsupported("nonzero TVFS mount offset".into()));
                }
                let target = self.roots.get(mount).ok_or_else(|| corrupt("mounted manifest unavailable"))?;
                if hit.spans[0].length != target.decoded_len() {
                    return Err(corrupt("mount span differs from the manifest size"));
                }
                key = *mount;
                remaining = rest;
                continue;
            }
            if prove {
                for span in &hit.spans {
                    let full = self.encoding.resolve(&span.ekey, work)?;
                    self.index.verify(&full.ekey, work)?;
                }
            }
            return Ok(Some(hit.spans));
        }
        Err(Error::Limit("TVFS mount nesting"))
    }

    /// Whether `path` names a file of the storage (see [`Storage::read`] for the path form).
    pub fn contains(&self, path: &str) -> Result<bool> {
        self.checked(self.lookup(path, true, &mut Work::new(self.limits.work)).map(|spans| spans.is_some()))
    }

    /// The file `path` as [`Storage::list`] would list it, without listing (see [`Storage::read`] for the
    /// path form): [`Error::NotFound`] if the storage names no such file.
    pub fn entry(&self, path: &str) -> Result<Entry> {
        self.checked(self.entry_impl(path))
    }

    fn entry_impl(&self, path: &str) -> Result<Entry> {
        let mut work = Work::new(self.limits.work);
        let spans = self.lookup(path, false, &mut work)?.ok_or_else(|| Error::NotFound(path.into()))?;
        let (content_key, size, available) = self.describe(&spans, &mut work)?;
        let path = config::original_path(path, self.limits.path_bytes)?;
        Ok(Entry { path, size, content_key, available, spans: spans.len() })
    }

    /// The content key of the first span, the size and the availability of a file's spans (see [`Entry`]).
    fn describe(&self, spans: &[tvfs::Span], work: &mut Work) -> Result<(Key, u64, bool)> {
        let mut size = 0u64;
        let mut available = true;
        let mut ckey = [0; 16];
        for (ordinal, span) in spans.iter().enumerate() {
            size = size.checked_add(span.length as u64).ok_or(Error::Limit("catalogue size"))?;
            let full = match self.encoding.resolve(&span.ekey, work) {
                Ok(full) => full,
                Err(Error::MissingData(_)) => {
                    available = false;
                    continue;
                }
                Err(err) => return Err(err),
            };
            if ordinal == 0 {
                ckey = full.ckey;
            }
            available &= span.offset == 0 && span.length == full.bytes && self.index.has_candidate(&full.ekey, work)?;
        }
        Ok((ckey, size, available))
    }

    /// Reads a whole file. `path` is the storage path of the `data` namespace, with or without its `data:`
    /// prefix: `data:data/global/excel/skills.txt` and `data/global/excel/skills.txt` name the same file.
    /// Case and `\` or `/` separators do not matter.
    pub fn read(&self, path: &str) -> Result<Vec<u8>> {
        self.read_bounded(path, self.limits.output)
    }

    /// [`Storage::read`], refusing a file larger than `max_bytes` before reading it.
    pub fn read_bounded(&self, path: &str, max_bytes: usize) -> Result<Vec<u8>> {
        self.checked(self.read_impl(path, max_bytes))
    }

    fn read_impl(&self, path: &str, max_bytes: usize) -> Result<Vec<u8>> {
        let limit = max_bytes.min(self.limits.output);
        let mut work = Work::new(self.limits.work);
        let (spans, resolved) = self.resolve(path, limit, &mut work)?;
        let total = spans.iter().map(|s| s.length).sum::<usize>();
        let mut payload = blte::AssetPayload::new(self.limits.encoded_span, limit);
        let mut plans = Vec::new();
        plans.try_reserve_exact(spans.len()).map_err(|_| Error::Limit("span plan allocation"))?;
        for (span, (ekey, ckey)) in spans.iter().zip(&resolved) {
            let plan = self.index.plan_asset_read(
                ekey,
                self.limits.encoded_span,
                span.length,
                true,
                &mut work,
                &mut payload,
            )?;
            plans.push((plan, *ekey, *ckey));
        }
        let mut plans = plans.into_iter();
        let result = assemble(&spans, limit, |span| {
            let (plan, ekey, ckey) = plans.next().ok_or_else(|| corrupt("missing span plan"))?;
            self.index.decode_plan(plan, &ekey, ckey, span.length, limit)
        })?;
        if result.len() != total {
            return Err(corrupt("incomplete span output"));
        }
        Ok(result)
    }

    /// Decodes a file into `out` without holding it in memory: chunk by chunk, reading and writing at most
    /// 1 MiB at once. Returns the file size. The file may be larger than [`Limits::output`] and its frames
    /// larger than [`Limits::encoded_span`] (those bound memory); `max_bytes` bounds its size, checked before
    /// anything is written. The path is as for [`Storage::read`].
    ///
    /// On an error, part of the file may already have been written: a damaged chunk, or with
    /// [`Options::verify`] a checksum or content key that differs, is found only after the bytes before it.
    /// Write to a temporary place and keep it only on `Ok`.
    pub fn stream_bounded(&self, path: &str, max_bytes: usize, out: &mut dyn std::io::Write) -> Result<usize> {
        self.checked(self.stream_impl(path, max_bytes, out))
    }

    fn stream_impl(&self, path: &str, max_bytes: usize, out: &mut dyn std::io::Write) -> Result<usize> {
        let mut work = Work::new(self.limits.work);
        let (spans, resolved) = self.resolve(path, max_bytes, &mut work)?;
        let total = spans.iter().map(|s| s.length).sum::<usize>();
        let mut payload = blte::AssetPayload::new(usize::MAX, max_bytes);
        let mut plans = Vec::new();
        plans.try_reserve_exact(spans.len()).map_err(|_| Error::Limit("span plan allocation"))?;
        for (span, (ekey, ckey)) in spans.iter().zip(&resolved) {
            let plan = self.index.plan_asset_read(ekey, usize::MAX, span.length, false, &mut work, &mut payload)?;
            plans.push((plan, *ekey, *ckey, span.length));
        }
        for (plan, ekey, ckey, length) in plans {
            self.index.stream_plan(plan, &ekey, ckey, length, out)?;
        }
        Ok(total)
    }

    /// The spans of the file `path` and their encoding and content keys; their total is at most `limit`.
    #[allow(clippy::type_complexity)]
    fn resolve(&self, path: &str, limit: usize, work: &mut Work) -> Result<(Vec<tvfs::Span>, Vec<(Key, Key)>)> {
        let spans = self.lookup(path, false, work)?.ok_or_else(|| Error::NotFound(path.into()))?;
        let total =
            spans.iter().try_fold(0usize, |n, s| n.checked_add(s.length).ok_or(Error::Limit("span total overflow")))?;
        if total > limit {
            return Err(Error::Limit("requested output"));
        }
        if spans.is_empty() || spans.len() > self.limits.spans {
            return Err(Error::Limit("file spans"));
        }
        let mut resolved = Vec::new();
        resolved.try_reserve_exact(spans.len()).map_err(|_| Error::Limit("span allocation"))?;
        for span in &spans {
            if span.offset != 0 {
                return Err(Error::Unsupported("nonzero TVFS file span offset".into()));
            }
            let full = self.encoding.resolve(&span.ekey, work)?;
            if full.bytes != span.length {
                return Err(corrupt("TVFS span length differs from ENCODING"));
            }
            resolved.push((full.ekey, full.ckey));
        }
        Ok((spans, resolved))
    }
}

/// Joins the decoded spans of one file. The total is checked against `cap` before any span is loaded.
fn assemble(spans: &[tvfs::Span], cap: usize, mut load: impl FnMut(&tvfs::Span) -> Result<Vec<u8>>) -> Result<Vec<u8>> {
    let total = spans.iter().try_fold(0usize, |n, s| n.checked_add(s.length).ok_or(Error::Limit("span sum")))?;
    if spans.is_empty() || spans.len() > 224 || total > cap {
        return Err(Error::Limit("file span output"));
    }
    if let [span] = spans {
        let bytes = load(span)?;
        return if bytes.len() == total { Ok(bytes) } else { Err(corrupt("single span decoded size")) };
    }
    let mut output = Vec::new();
    output.try_reserve_exact(total).map_err(|_| Error::Limit("joined output allocation"))?;
    for span in spans {
        let part = load(span)?;
        if part.len() != span.length {
            return Err(corrupt("incomplete multi-span part"));
        }
        output.extend_from_slice(&part);
    }
    Ok(output)
}
