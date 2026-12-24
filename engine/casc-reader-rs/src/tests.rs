//! Unit tests on synthetic storages, and the installation tests (ignored unless asked for; see README).
use super::*;
use std::io::Write as _;

pub(crate) mod probe {
    use std::cell::Cell;
    thread_local! {
        static READS: Cell<usize> = const { Cell::new(0) };
        static END: Cell<u64> = const { Cell::new(0) };
    }
    pub fn reset() {
        READS.with(|n| n.set(0));
        END.with(|n| n.set(0));
    }
    pub fn note_read(at: u64, n: usize) {
        READS.with(|x| x.set(x.get() + 1));
        END.with(|x| x.set(x.get().max(at + n as u64)));
    }
    /// (archive and file reads, furthest byte requested)
    pub fn observations() -> (usize, u64) {
        (READS.with(Cell::get), END.with(Cell::get))
    }
}

// ---------------------------------------------------------------------------------------------------------
// Builders

fn temp() -> PathBuf {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static N: AtomicUsize = AtomicUsize::new(0);
    let p = std::env::temp_dir().join(format!(
        "casc-reader-test-{}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
    ));
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn zlib(data: &[u8]) -> Vec<u8> {
    let mut e = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    e.write_all(data).unwrap();
    e.finish().unwrap()
}

/// A headerless frame: one raw or zlib chunk.
fn single(body: &[u8], compressed: bool) -> Vec<u8> {
    let mut b = b"BLTE\0\0\0\0".to_vec();
    if compressed {
        b.push(b'Z');
        b.extend(zlib(body));
    } else {
        b.push(b'N');
        b.extend(body);
    }
    b
}

/// A frame with a chunk table of (mode, decoded bytes) chunks.
fn chunked(parts: &[(u8, &[u8])]) -> Vec<u8> {
    let bodies: Vec<Vec<u8>> = parts
        .iter()
        .map(|(m, d)| {
            let mut c = vec![*m];
            c.extend(if *m == b'Z' { zlib(d) } else { d.to_vec() });
            c
        })
        .collect();
    let header = 12 + 24 * bodies.len();
    let mut out = b"BLTE".to_vec();
    out.extend((header as u32).to_be_bytes());
    out.push(15);
    out.extend(&(bodies.len() as u32).to_be_bytes()[1..]);
    for (b, (_, d)) in bodies.iter().zip(parts) {
        out.extend((b.len() as u32).to_be_bytes());
        out.extend((d.len() as u32).to_be_bytes());
        out.extend(md5(b));
    }
    for b in &bodies {
        out.extend(b);
    }
    out
}

/// The encoding key of a frame: the MD5 of its header, or of the whole frame without a chunk table.
fn ekey_of(frame: &[u8]) -> Key {
    let header = be(&frame[4..8]) as usize;
    if header == 0 { md5(frame) } else { md5(&frame[..header]) }
}

/// A local record: the 30-byte header (key byte-reversed, record size, 10 bytes) and the frame.
fn record(key: Key, frame: &[u8]) -> Vec<u8> {
    let mut rev = key;
    rev.reverse();
    let mut b = rev.to_vec();
    b.extend(((30 + frame.len()) as u32).to_le_bytes());
    b.extend([0; 10]);
    b.extend(frame);
    b
}

/// An `.idx` file of bucket 0 with (key, offset in data.000, record size) rows.
fn idx(rows: &[(Key, u64, u32)]) -> Vec<u8> {
    let mut entries = Vec::new();
    for (key, offset, size) in rows {
        entries.extend(&key[..9]);
        entries.extend(&offset.to_be_bytes()[3..]);
        entries.extend(size.to_le_bytes());
    }
    let mut header = 7u16.to_le_bytes().to_vec();
    header.extend([0, 0, 4, 5, 9, 30]);
    header.extend(0x3fff_ffff_u64.to_le_bytes());
    let mut b = 16u32.to_le_bytes().to_vec();
    b.extend(lookup3::hashlittle(&header, 0).to_le_bytes());
    b.extend(header);
    b.extend([0; 8]);
    b.extend((entries.len() as u32).to_le_bytes());
    let (mut high, mut low) = (0, 0);
    for e in entries.chunks_exact(18) {
        lookup3::hashlittle2(e, &mut high, &mut low);
    }
    b.extend(high.to_le_bytes());
    b.extend(entries);
    b
}

/// An ENCODING table of (encoding key, content key, decoded size) rows, one key per row, 107 rows a page.
fn encoding(rows: &[(Key, Key, usize)]) -> Vec<u8> {
    let mut pages = Vec::new();
    let mut indices = Vec::new();
    for chunk in rows.chunks(107) {
        let mut p = vec![0u8; 4096];
        for (i, (key, ckey, n)) in chunk.iter().enumerate() {
            let at = i * 38;
            p[at] = 1;
            p[at + 1..at + 6].copy_from_slice(&(*n as u64).to_be_bytes()[3..]);
            p[at + 6..at + 22].copy_from_slice(ckey);
            p[at + 22..at + 38].copy_from_slice(key);
        }
        indices.extend(chunk[0].1);
        indices.extend(md5(&p));
        pages.extend(p);
    }
    let epage = vec![0; 1024];
    let mut b = b"EN".to_vec();
    b.extend([1, 16, 16]);
    b.extend(4u16.to_be_bytes());
    b.extend(1u16.to_be_bytes());
    b.extend((rows.len().div_ceil(107) as u32).to_be_bytes());
    b.extend(1u32.to_be_bytes());
    b.push(0);
    b.extend(1u32.to_be_bytes());
    b.push(0);
    b.extend(indices);
    b.extend(pages);
    b.extend([0; 16]);
    b.extend(md5(&epage));
    b.extend(epage);
    b
}

/// A TVFS path-table node.
enum Node {
    /// A name and its spans: (encoding key, decoded length).
    File(&'static str, Vec<(Key, usize)>),
    Folder(&'static str, Vec<Node>),
}

/// A TVFS manifest. `flags` 0x01, 0x02 and 0x04 add the optional container file table fields (and the
/// encoding specifier table) that the reader skips.
fn tvfs(nodes: &[Node], flags: u32) -> Vec<u8> {
    fn keys(nodes: &[Node], out: &mut Vec<[u8; 9]>) {
        for n in nodes {
            match n {
                Node::File(_, spans) => {
                    for (k, _) in spans {
                        let k: [u8; 9] = k[..9].try_into().unwrap();
                        if !out.contains(&k) {
                            out.push(k);
                        }
                    }
                }
                Node::Folder(_, children) => keys(children, out),
            }
        }
    }
    let mut cft_keys = Vec::new();
    keys(nodes, &mut cft_keys);
    let entry = 13
        + if flags & 1 != 0 { 9 } else { 0 }
        + if flags & 2 != 0 { 1 } else { 0 }
        + if flags & 4 != 0 { 1 } else { 0 };
    let mut cft = Vec::new();
    for k in &cft_keys {
        cft.extend(k);
        cft.extend(0u32.to_be_bytes());
        cft.resize(cft.len() + entry - 13, 0xee);
    }
    assert!(cft.len() <= 255, "one-byte container offsets");
    let mut vfs = Vec::new();
    fn path(nodes: &[Node], cft_keys: &[[u8; 9]], entry: usize, vfs: &mut Vec<u8>) -> Vec<u8> {
        let mut out = Vec::new();
        for n in nodes {
            match n {
                Node::File(name, spans) => {
                    out.push(name.len() as u8);
                    out.extend(name.as_bytes());
                    out.push(0xff);
                    out.extend((vfs.len() as u32).to_be_bytes());
                    vfs.push(spans.len() as u8);
                    for (k, len) in spans {
                        let at = cft_keys.iter().position(|c| c[..] == k[..9]).unwrap();
                        vfs.extend(0u32.to_be_bytes());
                        vfs.extend((*len as u32).to_be_bytes());
                        vfs.push((at * entry) as u8);
                    }
                }
                Node::Folder(name, children) => {
                    let inner = path(children, cft_keys, entry, vfs);
                    out.push(name.len() as u8);
                    out.extend(name.as_bytes());
                    out.push(0);
                    out.push(0xff);
                    out.extend((0x8000_0000u32 | (4 + inner.len() as u32)).to_be_bytes());
                    out.extend(inner);
                }
            }
        }
        out
    }
    let paths = path(nodes, &cft_keys, entry, &mut vfs);
    let espec: &[u8] = if flags & 2 != 0 { b"z" } else { b"" };
    let hs: u32 = if flags & 2 != 0 { 46 } else { 38 };
    let p = hs;
    let v = p + paths.len() as u32;
    let c = v + vfs.len() as u32;
    let e = c + cft.len() as u32;
    let mut b = b"TVFS".to_vec();
    b.extend([1, hs as u8, 9, 9]);
    b.extend(flags.to_be_bytes());
    for n in [p, paths.len() as u32, v, vfs.len() as u32, c, cft.len() as u32] {
        b.extend(n.to_be_bytes());
    }
    b.extend(4u16.to_be_bytes());
    if flags & 2 != 0 {
        b.extend(e.to_be_bytes());
        b.extend((espec.len() as u32).to_be_bytes());
    }
    b.extend(paths);
    b.extend(vfs);
    b.extend(cft);
    b.extend(espec);
    b
}

/// A synthetic installation: blobs are appended to `Data/data/data.000` and indexed in one `.idx`.
struct Install {
    dir: PathBuf,
    archive: Vec<u8>,
    idx: Vec<(Key, u64, u32)>,
    enc: Vec<(Key, Key, usize)>,
    build: Vec<String>,
}

impl Install {
    fn new() -> Self {
        Self { dir: temp(), archive: Vec::new(), idx: Vec::new(), enc: Vec::new(), build: Vec::new() }
    }

    /// Stores a frame; returns its encoding key.
    fn blob(&mut self, frame: &[u8], decoded: &[u8]) -> Key {
        let ekey = ekey_of(frame);
        let rec = record(ekey, frame);
        self.idx.push((ekey, self.archive.len() as u64, rec.len() as u32));
        self.archive.extend(rec);
        self.enc.push((ekey, md5(decoded), decoded.len()));
        ekey
    }

    /// Stores `decoded` as a raw frame: (encoding key, length).
    fn raw(&mut self, decoded: &[u8]) -> (Key, usize) {
        (self.blob(&single(decoded, false), decoded), decoded.len())
    }

    /// Stores a metadata file and names it in the build configuration.
    fn configured(&mut self, name: &str, decoded: &[u8]) -> Key {
        let frame = single(decoded, true);
        let ekey = self.blob(&frame, decoded);
        self.build.push(format!("{name} = {} {}", config::hex(&md5(decoded)), config::hex(&ekey)));
        self.build.push(format!("{name}-size = {} {}", decoded.len(), frame.len()));
        ekey
    }

    /// Writes ENCODING, the configuration and `.build.info`; returns the root.
    fn finish(mut self) -> PathBuf {
        let enc = encoding(&self.enc.clone());
        self.configured("encoding", &enc);
        let build = format!("# Build Configuration\n\n{}\n", self.build.join("\n"));
        let cdn = "# CDN Configuration\narchives =\n".to_owned();
        for b in [build.as_bytes(), cdn.as_bytes()] {
            let k = config::hex(&md5(b));
            let p = self.dir.join("Data/config").join(&k[..2]).join(&k[2..4]);
            std::fs::create_dir_all(&p).unwrap();
            std::fs::write(p.join(&k), b).unwrap();
        }
        let info = format!(
            "Branch!STRING:0|Active!DEC:1|Build Key!HEX:16|CDN Key!HEX:16|Version!STRING:0\nxx|0|{}|{}|0.9\nus|1|{}|{}|1.2.3.4\n",
            "00".repeat(16),
            "00".repeat(16),
            config::hex(&md5(build.as_bytes())),
            config::hex(&md5(cdn.as_bytes()))
        );
        std::fs::write(self.dir.join(".build.info"), info).unwrap();
        let data = self.dir.join("Data/data");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(data.join("data.000"), &self.archive).unwrap();
        std::fs::write(data.join("0000000001.idx"), idx(&self.idx)).unwrap();
        // an older generation of the same bucket is ignored
        std::fs::write(data.join("0000000000.idx"), b"stale").unwrap();
        self.dir
    }
}

const A: &[u8] = b"Name\tValue\nalpha\t1\n";
fn big() -> Vec<u8> {
    (0..20000u32).map(|i| (i * 7 % 251) as u8).collect()
}

/// The standard synthetic storage: a root manifest that mounts `data` on a second manifest.
fn standard(flags: u32) -> PathBuf {
    let mut s = Install::new();
    let a = s.raw(A);
    let big = big();
    let z = (s.blob(&single(&big, true), &big), big.len());
    let parts: [(u8, &[u8]); 3] = [(b'N', b"head "), (b'Z', &big[..5000]), (b'N', b"tail")];
    let joined = [b"head ".as_slice(), &big[..5000], b"tail"].concat();
    let c = (s.blob(&chunked(&parts), &joined), joined.len());
    let first = s.raw(b"first half, ");
    let second = s.raw(b"second half");
    let nested = s.raw(b"nested");
    let child = tvfs(
        &[
            Node::File("data/global/excel/a.txt", vec![a]),
            Node::File("data/global/excel/big.bin", vec![z]),
            Node::File("data/global/excel/chunked.txt", vec![c]),
            Node::Folder("data/global/excel/sub", vec![Node::File("deep.txt", vec![nested])]),
            Node::File("data/global/two.txt", vec![first, second]),
            Node::File("data/other.txt", vec![a]),
        ],
        flags,
    );
    let child_key = s.configured("vfs-2", &child);
    let root = tvfs(&[Node::File("data", vec![(child_key, child.len())])], flags);
    s.configured("vfs-root", &root);
    s.finish()
}

// ---------------------------------------------------------------------------------------------------------
// lookup3

#[test]
fn lookup3_reference_vectors() {
    use lookup3::{hashlittle, hashlittle2};
    // the self-test values of lookup3.c
    assert_eq!(hashlittle(b"", 0), 0xdead_beef);
    assert_eq!(hashlittle(b"Four score and seven years ago", 0), 0x1777_0551);
    assert_eq!(hashlittle(b"Four score and seven years ago", 1), 0xcd62_8161);
    let (mut c, mut b) = (0, 0);
    hashlittle2(b"", &mut c, &mut b);
    assert_eq!((c, b), (0xdead_beef, 0xdead_beef));
    let (mut c, mut b) = (0, 0xdead_beef);
    hashlittle2(b"", &mut c, &mut b);
    assert_eq!((c, b), (0xbd5b_7dde, 0xdead_beef));
    let (mut c, mut b) = (0xdead_beef, 0xdead_beef);
    hashlittle2(b"", &mut c, &mut b);
    assert_eq!((c, b), (0x9c09_3ccd, 0xbd5b_7dde));
    let (mut c, mut b) = (0, 0);
    hashlittle2(b"Four score and seven years ago", &mut c, &mut b);
    assert_eq!((c, b), (0x1777_0551, 0xce72_26e6));
    let (mut c, mut b) = (1, 0);
    hashlittle2(b"Four score and seven years ago", &mut c, &mut b);
    assert_eq!((c, b), (0xcd62_8161, 0x6cbe_a4b3));
    // every tail length around the 12-byte blocks
    let text = b"abcdefghijklmnopqrstuvwxyz0123456789";
    let mut seen = std::collections::BTreeSet::new();
    for n in 0..=text.len() {
        let h = hashlittle(&text[..n], 0);
        let (mut c, mut b) = (0, 0);
        hashlittle2(&text[..n], &mut c, &mut b);
        assert_eq!(c, h, "hashlittle2's first value is hashlittle for {n} bytes");
        assert!(seen.insert(h), "distinct for {n} bytes");
    }
}

// ---------------------------------------------------------------------------------------------------------
// Whole storages

#[test]
fn synthetic_storage_opens_reads_and_lists() {
    for flags in [0, 0x0f, 0x08] {
        let root = standard(flags);
        let s = Storage::open(&root).unwrap();
        assert_eq!(s.version(), "1.2.3.4");
        assert_eq!(s.build_info_sha256(), build_info_sha256(&root).unwrap());
        assert_eq!(s.root(), std::fs::canonicalize(&root).unwrap());
        let st = s.stats().unwrap();
        assert_eq!(st.manifests, 2);
        assert_eq!(st.index_families, vec!["idx-v2:data".to_owned()]);
        // the same file under every path form
        for p in [
            "data:data/global/excel/a.txt",
            "data/global/excel/a.txt",
            "DATA/Global/Excel/A.TXT",
            "data\\global\\excel\\a.txt",
        ] {
            assert_eq!(s.read(p).unwrap(), A, "{p}");
            assert!(s.contains(p).unwrap());
        }
        assert_eq!(s.read("data/global/excel/big.bin").unwrap(), big());
        let joined = [b"head ".as_slice(), &big()[..5000], b"tail"].concat();
        assert_eq!(s.read("data/global/excel/chunked.txt").unwrap(), joined);
        assert_eq!(s.read("data/global/excel/sub/deep.txt").unwrap(), b"nested");
        assert_eq!(s.read("data/global/two.txt").unwrap(), b"first half, second half");
        assert_eq!(s.read("data/other.txt").unwrap(), A);
        // absence is NotFound; a file named like a folder of the request names nothing
        assert!(matches!(s.read("data/global/excel/missing.txt"), Err(Error::NotFound(_))));
        assert!(!s.contains("data/global/excel/missing.txt").unwrap());
        assert!(!s.contains("data/global/excel/a.txt/child").unwrap());
        assert!(!s.contains("data/global").unwrap(), "a folder is not a file");
        // bounded reads
        assert!(matches!(s.read_bounded("data/global/excel/big.bin", 19999), Err(Error::Limit(_))));
        assert_eq!(s.read_bounded("data/global/excel/big.bin", 20000).unwrap().len(), 20000);
        // invalid paths are errors, never absence
        for p in ["", "data:", "data/../x", "data//x", "data/./x", "data/x:y", "data/\u{e9}", "data/\u{7f}"] {
            assert!(matches!(s.read(p), Err(Error::Corrupt(_))), "{p:?}");
        }
        // enumeration
        let all = s.list("").unwrap();
        let paths: Vec<_> = all.iter().map(|e| e.path.as_str()).collect();
        assert_eq!(
            paths,
            [
                "data/global/excel/a.txt",
                "data/global/excel/big.bin",
                "data/global/excel/chunked.txt",
                "data/global/excel/sub/deep.txt",
                "data/global/two.txt",
                "data/other.txt"
            ]
        );
        assert_eq!(s.list("data:").unwrap(), all);
        let a = &all[0];
        assert_eq!((a.size, a.content_key, a.available), (A.len() as u64, md5(A), true));
        assert_eq!(all[4].size, 23);
        assert!(all[4].available, "a multi-span file with every span indexed");
        let excel = s.list("data/global/excel").unwrap();
        assert_eq!(excel.len(), 4);
        assert_eq!(s.list("DATA\\Global\\Excel\\").unwrap(), excel);
        assert!(s.list("data/global/exc").unwrap().is_empty(), "a folder prefix is a whole name");
        let dir = s.list_dir("data/global/excel").unwrap();
        let names: Vec<_> = dir.iter().map(|d| (d.name.as_str(), &d.kind)).collect();
        assert_eq!(
            names,
            [
                ("a.txt", &EntryKind::File { size: A.len() as u64, available: true }),
                ("big.bin", &EntryKind::File { size: 20000, available: true }),
                ("chunked.txt", &EntryKind::File { size: joined.len() as u64, available: true }),
                ("sub", &EntryKind::Folder)
            ]
        );
        let top = s.list_dir("").unwrap();
        assert_eq!(top, [DirEntry { name: "data".into(), kind: EntryKind::Folder }]);
        // every listed file reads back to its size and content key
        for e in &all {
            let b = s.read(&e.path).unwrap();
            assert_eq!(b.len() as u64, e.size);
            if e.path != "data/global/two.txt" {
                assert_eq!(md5(&b), e.content_key, "{}", e.path);
            }
        }
        let reads = s.stats().unwrap().block_reads;
        assert!(reads["idx-v2:data"] > 10);
        // readable from several threads
        std::thread::scope(|t| {
            for _ in 0..4 {
                t.spawn(|| assert_eq!(s.read("data/global/excel/a.txt").unwrap(), A));
            }
        });
    }
}

#[test]
fn archive_files_are_kept_checked_and_released() {
    let root = standard(0);
    let paths: Vec<String> = Storage::open(&root).unwrap().list("").unwrap().into_iter().map(|e| e.path).collect();
    // kept: reads open no archive again. ENCODING and the manifests are loaded at once at open: they share
    // one file where a file serves reads at once, and may each take one where it serves one read at a time.
    let s = Storage::open(&root).unwrap();
    let st = s.stats().unwrap();
    let most = if cfg!(windows) { 2 } else { 1 };
    assert_eq!(st.archive_opens, st.archive_handles, "every file opened at open is kept");
    assert!((1..=most).contains(&st.archive_opens), "one archive, opened at most {most} times: {st:?}");
    for _ in 0..3 {
        for p in &paths {
            s.read(p).unwrap();
        }
    }
    std::thread::scope(|t| {
        for _ in 0..4 {
            t.spawn(|| {
                for p in &paths {
                    s.read(p).unwrap();
                }
            });
        }
    });
    let st = s.stats().unwrap();
    assert!(st.archive_opens <= 4, "at most one file per thread: {}", st.archive_opens);
    assert!((1..=4).contains(&st.archive_handles), "{}", st.archive_handles);
    // not kept: every read opens the archive
    let s0 = Storage::open_with(&root, Options { archive_handles: 0, ..Options::default() }).unwrap();
    let before = s0.stats().unwrap().archive_opens;
    for p in &paths {
        s0.read(p).unwrap();
    }
    let st = s0.stats().unwrap();
    assert_eq!(st.archive_handles, 0);
    assert!(st.archive_opens >= before + paths.len(), "{} {before}", st.archive_opens);
    // a kept file whose archive changed is closed, and the archive is opened and checked again
    let s1 = Storage::open_with(&root, Options { archive_handles: 1, ..Options::default() }).unwrap();
    s1.read(&paths[0]).unwrap();
    let opens = s1.stats().unwrap().archive_opens;
    let mut f = std::fs::OpenOptions::new().append(true).open(root.join("Data/data/data.000")).unwrap();
    f.write_all(&[0; 64]).unwrap();
    drop(f);
    assert_eq!(s1.read("data/global/excel/a.txt").unwrap(), A);
    assert_eq!(s1.stats().unwrap().archive_opens, opens + 1);
    assert_eq!(s1.read("data/global/excel/a.txt").unwrap(), A);
    assert_eq!(s1.stats().unwrap().archive_opens, opens + 1, "the new file is kept");
    // a changed .build.info closes the kept files
    let mut info = std::fs::read(root.join(".build.info")).unwrap();
    info.push(b'\n');
    std::fs::write(root.join(".build.info"), &info).unwrap();
    for st in [&s, &s1] {
        assert!(matches!(st.read("data/global/excel/a.txt"), Err(Error::ChangedContext)));
        assert_eq!(st.stats().unwrap().archive_handles, 0);
    }
}

#[test]
fn changed_build_info_stops_reads() {
    let root = standard(0);
    let s = Storage::open(&root).unwrap();
    let sha = s.build_info_sha256();
    let mut info = std::fs::read(root.join(".build.info")).unwrap();
    info.extend(b"\n");
    std::fs::write(root.join(".build.info"), &info).unwrap();
    assert!(matches!(s.read("data/global/excel/a.txt"), Err(Error::ChangedContext)));
    assert!(matches!(s.check_unchanged(), Err(Error::ChangedContext)));
    assert!(matches!(Storage::open_expecting(&root, sha, Limits::default()), Err(Error::ChangedContext)));
    assert!(Storage::open(&root).is_ok(), "the changed build is still a valid build");
}

/// The parallel steps give the results of their one-thread forms.
#[test]
fn parallel_steps_match_one_thread() {
    let mut x = 7u32;
    let mut next = || {
        x = x.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        x
    };
    // keys with a skewed first byte and many duplicates
    let items: Vec<(u8, u32, u32)> = (0..200_000).map(|i| ((next() % 7) as u8 * 30, next() % 5000, i)).collect();
    let mut sorted = items.clone();
    par::sort_by_key(&mut sorted, |t| t.0, |t| (t.0, t.1));
    let mut expected = items.clone();
    expected.sort_by_key(|t| (t.0, t.1));
    assert!(sorted.iter().map(|t| (t.0, t.1)).eq(expected.iter().map(|t| (t.0, t.1))));
    let mut ids: Vec<_> = sorted.iter().map(|t| t.2).collect();
    ids.sort_unstable();
    assert!(ids.into_iter().eq(0..200_000), "every item once");
    let sums = par::groups(&items, 1000, |part| part.iter().map(|t| u64::from(t.1)).sum::<u64>());
    assert!(sums.len() > 1 || std::thread::available_parallelism().map_or(1, |n| n.get()) == 1);
    assert_eq!(sums.iter().sum::<u64>(), items.iter().map(|t| u64::from(t.1)).sum::<u64>());
    let mut doubled = items.clone();
    let counts = par::groups_mut(&mut doubled, 1000, |part| {
        part.iter_mut().for_each(|t| t.1 *= 2);
        part.len()
    });
    assert_eq!(counts.iter().sum::<usize>(), items.len());
    assert!(doubled.iter().zip(&items).all(|(d, i)| d.1 == i.1 * 2 && d.2 == i.2));
    assert_eq!(par::join(|| 1, || 2), (1, 2));
}

/// Reads of `.build.info` and archives on this thread while `f` runs.
fn reads_during(f: impl FnOnce()) -> usize {
    probe::reset();
    f();
    probe::observations().0
}

#[test]
fn context_check_modes() {
    use std::time::{Duration, SystemTime};
    let root = standard(0);
    let info = root.join(".build.info");
    let stamp = |t: SystemTime| std::fs::File::options().write(true).open(&info).unwrap().set_modified(t).unwrap();
    let past = SystemTime::now() - Duration::from_secs(600);
    stamp(past);
    let open = |mode| Storage::open_with(&root, Options { context_check: mode, ..Options::default() }).unwrap();
    let modes = [ContextCheck::Never, ContextCheck::Metadata, ContextCheck::Full];
    let storages = modes.map(open);
    let [never, metadata, full] = &storages;
    assert_eq!(Options::default().context_check, ContextCheck::Metadata);
    let read = |s: &Storage| reads_during(|| assert_eq!(s.read("data/global/excel/a.txt").unwrap(), A));
    for s in &storages {
        read(s);
    }
    let base = read(never);
    // Just changed (setting the time changes the file on Unix): Metadata reads and hashes on every check.
    let recent = usize::from(cfg!(unix));
    assert_eq!(read(metadata), base + recent);
    assert_eq!(read(metadata), base + recent);
    assert_eq!(read(full), base + 1);
    std::thread::sleep(Duration::from_millis(2100));
    // Settled and unchanged: after one more hash, Metadata compares metadata only; Full reads every time.
    read(metadata);
    assert_eq!(read(metadata), base);
    assert_eq!(read(metadata), base);
    assert_eq!(read(full), base + 1);
    assert_eq!(reads_during(|| metadata.check_unchanged().unwrap()), 1, "the explicit check always reads");
    // A touch without a change: read and hashed again, and still the same context.
    stamp(past + Duration::from_secs(1));
    assert_eq!(read(metadata), base + 1);
    stamp(past);
    // A change of the same length with its modification time put back: Full and the explicit check see it.
    let original = std::fs::read(&info).unwrap();
    let text = String::from_utf8(original.clone()).unwrap();
    let changed = text.replacen("|0.9\n", "|0.8\n", 1);
    assert!(changed != text && changed.len() == text.len());
    std::fs::write(&info, &changed).unwrap();
    stamp(past);
    assert!(matches!(full.read("data/global/excel/a.txt"), Err(Error::ChangedContext)));
    assert!(matches!(metadata.check_unchanged(), Err(Error::ChangedContext)));
    assert!(matches!(never.check_unchanged(), Err(Error::ChangedContext)));
    // A change of length: Metadata sees it, Never does not check.
    let mut longer = original.clone();
    longer.push(b'\n');
    std::fs::write(&info, &longer).unwrap();
    stamp(past);
    let fresh = open(ContextCheck::Metadata);
    std::fs::write(&info, &original).unwrap();
    stamp(past);
    assert!(matches!(fresh.read("data/global/excel/a.txt"), Err(Error::ChangedContext)));
    assert!(matches!(fresh.list(""), Err(Error::ChangedContext)));
    assert!(matches!(fresh.entry("data/global/excel/a.txt"), Err(Error::ChangedContext)));
    assert!(matches!(fresh.contains("data/global/excel/a.txt"), Err(Error::ChangedContext)));
    assert_eq!(never.read("data/global/excel/a.txt").unwrap(), A, "Never does not check");
    // A missing file fails the check: no result is returned without it.
    std::fs::remove_file(&info).unwrap();
    for s in [metadata, full] {
        assert!(matches!(s.read("data/global/excel/a.txt"), Err(Error::Io(_))));
        assert!(matches!(s.read("data/global/excel/missing.txt"), Err(Error::NotFound(_))), "its own error first");
    }
    assert!(metadata.check_unchanged().is_err());
    std::fs::write(&info, &original).unwrap();
}

#[test]
fn entries_match_the_listing() {
    let root = standard(0);
    let s = Storage::open(&root).unwrap();
    let all = s.list("").unwrap();
    for e in &all {
        assert_eq!(&s.entry(&e.path).unwrap(), e);
        assert_eq!(&s.entry(&format!("data:{}", e.path.to_uppercase())).unwrap(), e);
    }
    let spans: Vec<_> = all.iter().map(|e| e.spans).collect();
    assert_eq!(spans, [1, 1, 1, 1, 2, 1]);
    assert!(matches!(s.entry("data/global/excel/missing.txt"), Err(Error::NotFound(_))));
    assert!(matches!(s.entry("data/global"), Err(Error::NotFound(_))));
    assert!(matches!(s.entry("data/../x"), Err(Error::Corrupt(_))));
}

/// A storage of thousands of files (in several parts of the parallel steps), listed and looked up alike.
#[test]
fn many_files_list_and_resolve_alike() {
    let mut s = Install::new();
    let a = s.raw(A);
    let b = s.raw(b"other bytes");
    let names: Vec<&'static str> =
        (0..9000).map(|i| &*Box::leak(format!("data/Dir{}/File{i}.TXT", i % 37).into_boxed_str())).collect();
    let files: Vec<Node> =
        names.iter().enumerate().map(|(i, n)| Node::File(n, if i % 5 == 0 { vec![a, b] } else { vec![b] })).collect();
    let child = tvfs(&files, 0);
    let child_key = s.configured("vfs-2", &child);
    let root = tvfs(&[Node::File("data", vec![(child_key, child.len())])], 0);
    s.configured("vfs-root", &root);
    let st = Storage::open(&s.finish()).unwrap();
    let all = st.list("").unwrap();
    assert_eq!(all.len(), names.len());
    let mut expected: Vec<String> = names.iter().map(|n| n.to_ascii_lowercase()).collect();
    expected.sort();
    assert!(all.iter().map(|e| &e.path).eq(expected.iter()));
    for e in all.iter().step_by(7) {
        assert_eq!(&st.entry(&e.path).unwrap(), e);
        let body = st.read(&e.path).unwrap();
        assert_eq!(body.len() as u64, e.size);
        assert_eq!(e.spans, if body.len() == A.len() + 11 { 2 } else { 1 });
    }
    // the manifest alone: every name found by the index and the walk alike, the content key checked
    let l = Limits::default();
    let parsed = tvfs::Root::parse(child.clone(), Some(md5(&child)), l, &mut Work::new(l.work)).unwrap();
    for n in names.iter().step_by(97) {
        assert!(parsed.lookup(n, l, &mut Work::new(l.work)).unwrap().is_some(), "{n}");
    }
    assert!(tvfs::Root::parse(child.clone(), Some(md5(b"other")), l, &mut Work::new(l.work)).is_err());
    assert!(tvfs::Root::parse(child, None, l, &mut Work::new(100)).is_err(), "the work of every part counts");
}

#[test]
fn limits_are_validated_and_counted_before_reads() {
    let root = standard(0);
    let l = Limits { spans: 225, ..Limits::default() };
    assert!(matches!(Storage::open_with(&root, l), Err(Error::Limit("invalid limits"))));
    // .build.info, two configurations, two manifests, ENCODING and one .idx: 7 files
    let mut l = Limits { metadata_files: 6, ..Limits::default() };
    probe::reset();
    let sha = build_info_sha256(&root).unwrap();
    probe::reset();
    assert!(matches!(Storage::open_expecting(&root, sha, l), Err(Error::Limit("metadata files"))));
    assert_eq!(probe::observations().0, 3, "only .build.info and the configurations were read");
    l.metadata_files = 7;
    assert!(Storage::open_with(&root, l).is_ok());
    let l = Limits { output: 19999, ..Limits::default() };
    let s = Storage::open_with(&root, l).unwrap();
    assert!(matches!(s.read("data/global/excel/big.bin"), Err(Error::Limit(_))));
    // the least work that opens the storage; one unit less is refused as work
    let open = |work| Storage::open_with(&root, Limits { work, ..Limits::default() });
    let (mut low, mut high) = (0, Limits::default().work);
    while high - low > 1 {
        let mid = (low + high) / 2;
        if open(mid).is_ok() { high = mid } else { low = mid }
    }
    assert!(high > 1000, "{high}");
    assert!(matches!(open(high - 1), Err(Error::Limit("work"))));
    assert!(open(high).is_ok());
}

#[test]
fn damaged_metadata_refuses_to_open() {
    let root = standard(0);
    let data = root.join("Data/data/data.000");
    let original = std::fs::read(&data).unwrap();
    // every byte of the manifests, ENCODING and their record headers
    let s = Storage::open(&root).unwrap();
    drop(s);
    let mut refused = 0;
    let mut opened = 0;
    for at in (0..original.len()).step_by(7) {
        let mut bad = original.clone();
        bad[at] ^= 0x5a;
        std::fs::write(&data, &bad).unwrap();
        match Storage::open(&root) {
            Ok(s) => {
                // the change hit a file body: reading it fails, nothing else
                opened += 1;
                for e in s.list("").unwrap() {
                    let _ = s.read(&e.path);
                }
            }
            Err(_) => refused += 1,
        }
    }
    std::fs::write(&data, &original).unwrap();
    assert!(refused > 0 && opened > 0, "{refused} {opened}");
    // a damaged body: with verification every byte of its record except the 10 flag and checksum bytes of
    // the record header is refused at read; without it, a changed byte of the raw content is read as it is
    for verify in [true, false] {
        let s = Storage::open_with(&root, Options { verify, ..Options::default() }).unwrap();
        let (mut failures, mut changed) = (0, 0);
        for at in 0..original.len() {
            let mut bad = original.clone();
            bad[at] ^= 0x01;
            std::fs::write(&data, &bad).unwrap();
            match s.read("data/global/excel/a.txt") {
                Err(_) => failures += 1,
                Ok(b) if b == A => {}
                Ok(b) => {
                    assert_eq!(b.len(), A.len());
                    changed += 1;
                }
            }
        }
        std::fs::write(&data, &original).unwrap();
        if verify {
            assert_eq!((failures, changed), (20 + single(A, false).len(), 0));
        } else {
            assert_eq!((failures, changed), (20 + 9, A.len()));
        }
    }
    // a damaged configuration file
    let k = std::fs::read_dir(root.join("Data/config")).unwrap().next().unwrap().unwrap().path();
    let k = std::fs::read_dir(&k).unwrap().next().unwrap().unwrap().path();
    let f = std::fs::read_dir(&k).unwrap().next().unwrap().unwrap().path();
    let mut b = std::fs::read(&f).unwrap();
    b.push(b'\n');
    std::fs::write(&f, b).unwrap();
    assert!(matches!(Storage::open(&root), Err(Error::Corrupt(_))));
}

/// A mount that names no configured manifest is an error, not absence; a mount must start at 0 and cover
/// its manifest exactly.
#[test]
fn mounts_are_checked() {
    for case in 0..3 {
        let mut s = Install::new();
        let x = s.raw(b"abc");
        let child = tvfs(&[Node::File("x", vec![x])], 0);
        let child_key = s.configured("vfs-2", &child);
        let span = match case {
            0 => ([9; 16], child.len()),
            1 => (child_key, child.len() + 1),
            _ => (child_key, child.len()),
        };
        let root = tvfs(&[Node::File("data", vec![span])], 0);
        s.configured("vfs-root", &root);
        let st = Storage::open(&s.finish()).unwrap();
        match case {
            0 => {
                assert!(matches!(st.contains("x"), Err(Error::MissingData(_))));
                assert!(!matches!(st.read("x"), Err(Error::NotFound(_))));
            }
            1 => {
                assert!(st.contains("x").is_err());
                assert!(st.read("x").is_err());
                assert!(st.list("").is_err());
            }
            _ => {
                assert_eq!(st.read("x").unwrap(), b"abc");
                assert!(!st.contains("y").unwrap());
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------------------
// BLTE

fn run(input: &[u8], ekey: &Key, ckey: Key, expected: usize) -> Result<Vec<u8>> {
    blte::decode_impl(input, ekey, Some(ckey), expected, expected, Limits::default(), true)
}

#[test]
fn blte_decodes_and_every_change_is_refused() {
    let a: Vec<u8> = (0..300u32).map(|i| (i * 31 % 251) as u8).collect();
    let b: Vec<u8> = (0..2000u32).map(|i| (i / 7) as u8).collect();
    let frame = chunked(&[(b'N', &a), (b'Z', &b), (b'N', b"x")]);
    let whole = [a, b, b"x".to_vec()].concat();
    let (ekey, ckey, n) = (ekey_of(&frame), md5(&whole), whole.len());
    assert_eq!(run(&frame, &ekey, ckey, n).unwrap(), whole);
    assert!(run(&frame, &ekey, ckey, n + 1).is_err());
    assert!(run(&frame, &ekey, ckey, n - 1).is_err());
    assert!(run(&frame, &ekey, md5(b"other"), n).is_err(), "content key");
    assert!(run(&frame, &md5(b"other"), ckey, n).is_err(), "encoding key");
    for at in 0..frame.len() {
        for x in [0x01u8, 0x80, 0xff] {
            let mut bad = frame.clone();
            bad[at] ^= x;
            assert!(run(&bad, &ekey, ckey, n).is_err(), "change at {at}");
        }
    }
    for len in 0..frame.len() {
        assert!(run(&frame[..len], &ekey, ckey, n).is_err(), "truncated to {len}");
    }
    let mut long = frame.clone();
    long.push(0);
    assert!(run(&long, &ekey, ckey, n).is_err(), "trailing byte");
    // headerless frames
    for compressed in [false, true] {
        let f = single(b"abc", compressed);
        assert_eq!(run(&f, &md5(&f), md5(b"abc"), 3).unwrap(), b"abc");
        assert!(run(&f, &md5(&f), md5(b"abc"), 4).is_err());
    }
}

fn table(count: u32, header: u32, rows: &[(u32, u32)], body: &[u8]) -> Vec<u8> {
    let mut b = b"BLTE".to_vec();
    b.extend(header.to_be_bytes());
    b.push(15);
    b.extend(&count.to_be_bytes()[1..]);
    for (c, d) in rows {
        b.extend(c.to_be_bytes());
        b.extend(d.to_be_bytes());
        b.extend([0u8; 16]);
    }
    b.extend(body);
    b
}

/// Structurally bogus frames are refused before an output larger than declared is allocated; the checks
/// run before the hashes, so these frames carry correct encoding keys.
#[test]
fn blte_bogus_tables_fail_cleanly() {
    let l = Limits::default();
    let check = |input: &[u8], expected: usize| {
        let header = be(&input[4..8]) as usize;
        let k = if header == 0 || header > input.len() { md5(input) } else { md5(&input[..header]) };
        blte::decode_impl(input, &k, None, expected, expected, l, true)
    };
    assert!(check(&table(0xff_ffff, 12 + 24 * 0xff_ffff, &[], &[]), 16).is_err());
    assert!(check(&table(65536, 12 + 24 * 65536, &[(2, 1)], b"Nx"), 1).is_err());
    assert!(matches!(check(&table(0, 12, &[], &[]), 0), Err(Error::Limit(_))));
    for header in [8u32, 11, 12, 35, 37, 60] {
        assert!(check(&table(1, header, &[(2, 1)], b"Nx"), 1).is_err(), "header {header}");
    }
    assert!(check(&table(1, 36, &[(0xffff_ffff, 1)], b"Nx"), 1).is_err());
    assert!(matches!(check(&table(1, 36, &[(2, 0xffff_ffff)], b"Nx"), 1), Err(Error::Limit(_))));
    assert!(check(&table(2, 60, &[(2, 1), (0, 0)], b"Nx"), 1).is_err());
    assert!(check(&table(1, 36, &[(1, 0)], b"Z"), 0).is_err());
    assert!(check(&table(1, 36, &[(3, 1)], b"Nx"), 1).is_err());
    assert!(check(&table(1, 36, &[(2, 1)], b"Nxy"), 1).is_err());
    // modes other than N and Z, with a correct chunk checksum
    let mut e = table(1, 36, &[(2, 1)], b"Ex");
    e[20..36].copy_from_slice(&md5(b"Ex"));
    assert!(matches!(check(&e, 1), Err(Error::Unsupported(_))));
    // a zlib chunk that decodes to more or less than declared, or is not zlib
    for (body, declared) in [(zlib(&[9u8; 5000]), 4999u32), (zlib(&[9u8; 5000]), 5001), (vec![7u8; 200], 5000)] {
        let mut chunk = vec![b'Z'];
        chunk.extend(&body);
        let mut f = table(1, 36, &[(chunk.len() as u32, declared)], &chunk);
        f[20..36].copy_from_slice(&md5(&chunk));
        assert!(check(&f, declared as usize).is_err(), "declared {declared}");
    }
    for bytes in
        [b"".as_slice(), b"B", b"BLT", b"BLTE", b"BLTE\0\0\0", b"BLTX\0\0\0\0Nabc", b"BLTE\0\0\0\0", b"BLTE\0\0\0\0Z"]
    {
        assert!(blte::decode_impl(bytes, &md5(bytes), None, 3, 3, l, true).is_err(), "{bytes:?}");
    }
    assert!(matches!(
        blte::decode_impl(b"BLTE\0\0\0\0N", &[0; 16], None, l.output + 1, usize::MAX, l, true),
        Err(Error::Limit(_))
    ));
    // admission is checked before decoding
    let f = single(b"authored", false);
    assert!(matches!(blte::decode(&f, &md5(&f), None, 8, 8, l, &mut Work::new(1)), Err(Error::Limit("work"))));
}

// ---------------------------------------------------------------------------------------------------------
// Local index and ENCODING

fn index_at(rows: &[(Key, u64, u32)], records: &[u8]) -> index::LocalIndex {
    let root = temp();
    let dir = root.join("Data/data");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("0000000001.idx"), idx(rows)).unwrap();
    std::fs::write(dir.join("data.000"), records).unwrap();
    let l = Limits::default();
    let io = io::InstallIo::new(&root).unwrap();
    index::LocalIndex::open(io, l, true, 8, &mut 0, &mut Work::new(l.work), &mut MetadataFiles::new(16)).unwrap()
}

#[test]
fn index_records_are_proven() {
    let l = Limits::default();
    let frame = single(b"abc", false);
    let key = ekey_of(&frame);
    let good = record(key, &frame);
    // one record
    let index = index_at(&[(key, 0, good.len() as u32)], &good);
    let input = index.load_plan(index.plan_read(&key, 1024, 3, &mut Work::new(l.work)).unwrap()).unwrap();
    assert_eq!(
        blte::decode_admitted(input.frame(), &key, Some(md5(b"abc")), 3, 3, l, true, &input.credit).unwrap(),
        b"abc"
    );
    assert!(matches!(index.verify(&[0xff; 16], &mut Work::new(l.work)), Err(Error::MissingData(_))));
    assert!(matches!(index.verify(&key, &mut Work::new(0)), Err(Error::Limit("work"))));
    // a record of another key with the same 9-byte prefix, in either order: refused
    let mut other = key;
    other[15] ^= 1;
    let bad = record(other, &frame);
    let both = [good.clone(), bad.clone()].concat();
    for offsets in [[0, good.len() as u64], [good.len() as u64, 0]] {
        let index = index_at(&[(key, offsets[0], good.len() as u32), (key, offsets[1], bad.len() as u32)], &both);
        assert!(matches!(index.verify(&key, &mut Work::new(l.work)), Err(Error::Corrupt(_))));
    }
    // two records of one frame: fine
    let index = index_at(&[(key, 0, good.len() as u32), (key, 0, good.len() as u32)], &good);
    assert!(index.verify(&key, &mut Work::new(l.work)).is_ok());
    // a record header whose size differs from the index
    let index = index_at(&[(key, 0, good.len() as u32 - 1)], &good);
    assert!(index.verify(&key, &mut Work::new(l.work)).is_err());
    // a direct frame (no record header) is proven by its chunk table
    let direct = chunked(&[(b'N', b"direct")]);
    let dkey = ekey_of(&direct);
    let index = index_at(&[(dkey, 0, direct.len() as u32)], &direct);
    let input = index.load_plan(index.plan_read(&dkey, 1024, 6, &mut Work::new(l.work)).unwrap()).unwrap();
    assert_eq!(input.frame(), direct);
    let index = index_at(&[(md5(b"x"), 0, direct.len() as u32)], &direct);
    assert!(index.verify(&md5(b"x"), &mut Work::new(l.work)).is_err());
}

/// A record header that names only the 9-byte prefix needs a chunk table that hashes to the full key, and
/// no read leaves the indexed record.
#[test]
fn prefix_only_records() {
    let l = Limits::default();
    let frame = chunked(&[(b'N', b"partial")]);
    let key = ekey_of(&frame);
    let mut partial = key;
    partial[9..].fill(0);
    let rec = record(partial, &frame);
    let index = index_at(&[(key, 0, rec.len() as u32)], &rec);
    assert!(index.verify(&key, &mut Work::new(l.work)).is_ok());
    let mut wrong = key;
    wrong[12] ^= 1;
    let index = index_at(&[(wrong, 0, rec.len() as u32)], &rec);
    assert!(matches!(index.verify(&wrong, &mut Work::new(l.work)), Err(Error::Corrupt(_))));
    // headerless frame under a prefix-only key: unsupported, and nothing past 38 bytes is read
    for size in 38..=41 {
        let key = [1u8; 16];
        let mut p = key;
        p[9..].fill(0);
        p.reverse();
        let mut record = p.to_vec();
        record.extend((size as u32).to_le_bytes());
        record.extend([0; 10]);
        record.extend(b"BLTE\0\0\0\0");
        record.resize(size, 0);
        record.extend([0xaa; 64]);
        let index = index_at(&[(key, 0, size as u32)], &record);
        probe::reset();
        assert!(matches!(index.verify(&key, &mut Work::new(l.work)), Err(Error::Unsupported(_))));
        assert_eq!(probe::observations().1, 38);
    }
    // short records with a chunk-table header: refused without reading past the record
    for size in 38..=41 {
        let key = [1u8; 16];
        let mut p = key;
        p[9..].fill(0);
        p.reverse();
        let mut record = p.to_vec();
        record.extend((size as u32).to_le_bytes());
        record.extend([0; 10]);
        record.extend(b"BLTE");
        record.extend(36u32.to_be_bytes());
        record.resize(size, 0);
        record.extend([0xaa; 64]);
        let index = index_at(&[(key, 0, size as u32)], &record);
        probe::reset();
        assert!(index.verify(&key, &mut Work::new(l.work)).is_err());
        assert!(probe::observations().1 <= size as u64, "read past the record: {:?}", probe::observations());
    }
}

#[test]
fn index_files_are_checked() {
    let frame = single(b"abc", false);
    let key = ekey_of(&frame);
    let rec = record(key, &frame);
    let good = idx(&[(key, 0, rec.len() as u32)]);
    let open = |bytes: &[u8]| {
        let root = temp();
        let dir = root.join("Data/data");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("0000000001.idx"), bytes).unwrap();
        std::fs::write(dir.join("data.000"), &rec).unwrap();
        let l = Limits::default();
        index::LocalIndex::open(
            io::InstallIo::new(&root).unwrap(),
            l,
            true,
            8,
            &mut 0,
            &mut Work::new(l.work),
            &mut MetadataFiles::new(16),
        )
    };
    assert!(open(&good).is_ok());
    for at in 0..good.len() {
        if (24..32).contains(&at) {
            continue; // padding
        }
        let mut bad = good.clone();
        bad[at] ^= 0x20;
        let result = open(&bad);
        // the record's own fields can change without a checksum error only in the block hash; the guard
        // catches all of them
        assert!(result.is_err(), "change at {at}");
    }
    // no index file at all
    let root = temp();
    std::fs::create_dir_all(root.join("Data/data")).unwrap();
    let l = Limits::default();
    let r = index::LocalIndex::open(
        io::InstallIo::new(&root).unwrap(),
        l,
        true,
        8,
        &mut 0,
        &mut Work::new(l.work),
        &mut MetadataFiles::new(16),
    );
    assert!(matches!(r, Err(Error::MissingData(_))));
}

#[test]
fn encoding_rows_resolve_and_ambiguity_is_refused() {
    let l = Limits::default();
    let mut rows = Vec::new();
    for i in 1..=500u64 {
        let mut k = [0x33; 16];
        k[..8].copy_from_slice(&i.to_be_bytes());
        rows.push((k, md5(&k), i as usize));
    }
    let e = index::Encoding::parse(&encoding(&rows), l, &mut 0, &mut Work::new(l.work)).unwrap();
    for (key, ckey, n) in &rows {
        let r = e.resolve(key, &mut Work::new(l.work)).unwrap();
        assert_eq!((r.ckey, r.bytes), (*ckey, *n));
        assert_eq!(e.resolve(&key[..9], &mut Work::new(l.work)).unwrap().ekey, *key);
    }
    assert!(matches!(e.resolve(&[0; 16], &mut Work::new(l.work)), Err(Error::MissingData(_))));
    assert!(e.resolve(&[0; 8], &mut Work::new(l.work)).is_err());
    // duplicate rows take query work; differing rows of one key or one prefix are ambiguous
    let dup =
        index::Encoding::parse(&encoding(&vec![([3; 16], [4; 16], 3); 32]), l, &mut 0, &mut Work::new(l.work)).unwrap();
    assert!(matches!(dup.resolve(&[3; 16], &mut Work::new(16)), Err(Error::Limit("work"))));
    assert!(dup.resolve(&[3; 16], &mut Work::new(l.work)).is_ok());
    for pair in [[([3; 16], [4; 16], 3), ([3; 16], [5; 16], 3)], [([3; 16], [4; 16], 3), ([3; 16], [4; 16], 4)]] {
        let e = index::Encoding::parse(&encoding(&pair), l, &mut 0, &mut Work::new(l.work)).unwrap();
        assert!(matches!(e.resolve(&[3; 16], &mut Work::new(l.work)), Err(Error::Corrupt(_))));
    }
    let mut other = [3; 16];
    other[15] = 4;
    let e = index::Encoding::parse(
        &encoding(&[([3; 16], [4; 16], 3), (other, [4; 16], 3)]),
        l,
        &mut 0,
        &mut Work::new(l.work),
    )
    .unwrap();
    assert!(matches!(e.resolve(&[3; 9], &mut Work::new(l.work)), Err(Error::Corrupt(_))));
    // a changed page byte, and the page work admitted before hashing
    let mut bad = encoding(&rows);
    bad[200] ^= 1;
    assert!(matches!(index::Encoding::parse(&bad, l, &mut 0, &mut Work::new(l.work)), Err(Error::Corrupt(_))));
    assert!(matches!(
        index::Encoding::parse(&encoding(&rows), l, &mut 0, &mut Work::new(0)),
        Err(Error::Limit("work"))
    ));
}

// ---------------------------------------------------------------------------------------------------------
// TVFS

#[test]
fn tvfs_lookup_agrees_with_the_walk_and_rejects_bad_tables() {
    let l = Limits::default();
    let k = |n: u8| ([n; 16], 3usize);
    let bytes = tvfs(
        &[
            Node::File("a", vec![k(1)]),
            Node::File("a/b", vec![k(2)]),
            Node::Folder(
                "dir",
                vec![Node::File("x.txt", vec![k(3)]), Node::Folder("in", vec![Node::File("y", vec![k(4), k(5)])])],
            ),
            Node::File("ns:file", vec![k(6)]),
            Node::File("ns", vec![k(7)]),
            Node::File("Mixed/Case.TXT", vec![k(8)]),
        ],
        0,
    );
    let root = tvfs::Root::parse(bytes.clone(), None, l, &mut Work::new(l.work)).unwrap();
    let ask = |p: &str| {
        root.lookup(p, l, &mut Work::new(l.work))
            .unwrap()
            .map(|h| (h.spans[0].ekey[0], h.spans.len(), h.remaining.map(|(r, d)| (r.to_owned(), d))))
    };
    assert_eq!(ask("a"), Some((1, 1, None)));
    assert_eq!(ask("a/b"), Some((1, 1, Some(("b".into(), b'/')))), "the first name in walk order wins");
    assert_eq!(ask("dir/x.txt"), Some((3, 1, None)));
    assert_eq!(ask("dir/in/y"), Some((4, 2, None)));
    assert_eq!(ask("DIR/IN/Y"), Some((4, 2, None)));
    assert_eq!(ask("ns:file"), Some((6, 1, None)));
    assert_eq!(ask("ns:other"), Some((7, 1, Some(("other".into(), b':')))));
    assert_eq!(ask("mixed/case.txt"), Some((8, 1, None)));
    assert_eq!(ask("dir"), None);
    assert_eq!(ask("dir/x"), None);
    assert_eq!(ask("b"), None);
    let mut names = Vec::new();
    root.visit_files(l, &mut Work::new(l.work), |n, s, _| {
        names.push((n.to_owned(), s.len()));
        Ok(())
    })
    .unwrap();
    assert_eq!(names[2], ("dir/x.txt".to_owned(), 1));
    assert_eq!(names[3], ("dir/in/y".to_owned(), 2));
    // every truncation and many changed bytes give errors, never a panic
    for len in 0..bytes.len() {
        let _ = tvfs::Root::parse(bytes[..len].to_vec(), None, l, &mut Work::new(l.work))
            .map(|r| r.lookup("dir/in/y", l, &mut Work::new(l.work)).ok());
    }
    for len in 0..46 {
        assert!(
            tvfs::Root::parse(bytes[..len.min(bytes.len())].to_vec(), None, l, &mut Work::new(l.work)).is_err()
                || len >= 38
        );
    }
    for at in 0..bytes.len() {
        for x in [0x01u8, 0x80, 0xff] {
            let mut bad = bytes.clone();
            bad[at] ^= x;
            if let Ok(r) = tvfs::Root::parse(bad, None, l, &mut Work::new(l.work)) {
                for p in ["a", "a/b", "dir/in/y", "ns:x", "zzz"] {
                    let _ = r.lookup(p, l, &mut Work::new(l.work));
                }
            }
        }
    }
    let mut bad = bytes.clone();
    bad[4] = 2;
    assert!(matches!(tvfs::Root::parse(bad, None, l, &mut Work::new(l.work)), Err(Error::Unsupported(_))));
    let mut bad = bytes.clone();
    bad[8] = 0x10;
    assert!(matches!(tvfs::Root::parse(bad, None, l, &mut Work::new(l.work)), Err(Error::Unsupported(_))));
    let mut small = l;
    small.depth = 1;
    assert!(tvfs::Root::parse(bytes, None, small, &mut Work::new(l.work)).is_err());
}

// ---------------------------------------------------------------------------------------------------------
// Installation file access

#[test]
fn file_access_stays_inside_the_root() {
    let root = temp();
    std::fs::create_dir_all(root.join("Data/Config")).unwrap();
    std::fs::write(root.join("Data/Config/file"), b"inside").unwrap();
    std::fs::write(root.join("top"), b"top").unwrap();
    let io = io::InstallIo::new(&root).unwrap();
    let w = || Work::new(1 << 20);
    assert_eq!(io.read_file(Path::new("Data/Config/file"), 64, &mut w()).unwrap(), b"inside");
    // ASCII case does not matter
    assert_eq!(io.read_file(Path::new("data/config/FILE"), 64, &mut w()).unwrap(), b"inside");
    assert_eq!(io.read_file(Path::new("TOP"), 64, &mut w()).unwrap(), b"top");
    assert!(matches!(io.read_file(Path::new("top"), 2, &mut w()), Err(Error::Limit(_))));
    assert!(matches!(io.read_file(Path::new("top"), 64, &mut Work::new(2)), Err(Error::Limit("work"))));
    let mut names = io.enumerate(Path::new("data"), 8).unwrap();
    names.sort();
    assert_eq!(names, ["Config"]);
    assert!(matches!(io.enumerate(Path::new("Data"), 0), Err(Error::Limit(_))));
    for bad in ["", ".", "..", "../x", "Data/../top", "/top"] {
        assert!(io.read_file(Path::new(bad), 64, &mut w()).is_err(), "{bad:?}");
    }
    assert!(io.read_file(Path::new("Data"), 64, &mut w()).is_err(), "a directory is not a file");
    assert!(io.enumerate(Path::new("top"), 8).is_err(), "a file is not a directory");
    assert!(
        matches!(io.read_file(Path::new("none"), 64, &mut w()), Err(Error::Io(e)) if e.kind() == std::io::ErrorKind::NotFound)
    );
    // two names that differ only in case, where the file system keeps both
    std::fs::write(root.join("Twice"), b"1").unwrap();
    if std::fs::write(root.join("TWICE"), b"2").is_ok() && std::fs::read(root.join("Twice")).unwrap() == b"1" {
        assert_eq!(io.read_file(Path::new("Twice"), 64, &mut w()).unwrap(), b"1", "an exact name is exact");
        assert!(matches!(io.read_file(Path::new("twice"), 64, &mut w()), Err(Error::Corrupt(_))), "ambiguous");
    }
}

#[cfg(any(unix, windows))]
fn link(target: &Path, link: &Path, dir: bool) -> bool {
    #[cfg(unix)]
    let made = {
        let _ = dir;
        std::os::unix::fs::symlink(target, link)
    };
    #[cfg(windows)]
    let made = if dir {
        std::os::windows::fs::symlink_dir(target, link)
    } else {
        std::os::windows::fs::symlink_file(target, link)
    };
    match made {
        Ok(()) => true,
        Err(e) => {
            // Windows without the symbolic-link privilege
            eprintln!("symbolic link not created ({e}); link checks skipped");
            false
        }
    }
}

#[cfg(any(unix, windows))]
#[test]
fn links_are_never_followed() {
    let parent = temp();
    let root = parent.join("install");
    let outside = parent.join("outside");
    std::fs::create_dir_all(root.join("Data")).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("secret"), b"outside").unwrap();
    std::fs::write(root.join("Data/real"), b"inside").unwrap();
    if !link(&outside, &root.join("Data/escape"), true) {
        return;
    }
    assert!(link(&outside.join("secret"), &root.join("Data/file-link"), false));
    assert!(link(&root.join("Data/real"), &root.join("Data/inner-link"), false));
    let io = io::InstallIo::new(&root).unwrap();
    let w = || Work::new(1 << 20);
    for p in ["Data/escape/secret", "Data/file-link", "Data/inner-link", "DATA/ESCAPE/SECRET", "data/FILE-LINK"] {
        probe::reset();
        assert!(matches!(io.read_file(Path::new(p), 64, &mut w()), Err(Error::Corrupt(_))), "{p}");
        assert_eq!(probe::observations().0, 0, "{p}: nothing read");
    }
    assert!(io.enumerate(Path::new("Data/escape"), 8).is_err());
    assert_eq!(io.read_file(Path::new("Data/real"), 64, &mut w()).unwrap(), b"inside");
    // the root itself may be reached through a link: it is resolved once, at open
    let via = parent.join("via");
    assert!(link(&root, &via, true));
    let io = io::InstallIo::new(&via).unwrap();
    assert_eq!(io.root(), std::fs::canonicalize(&root).unwrap());
    assert_eq!(io.read_file(Path::new("Data/real"), 64, &mut w()).unwrap(), b"inside");
    // a storage whose .build.info or configuration folder is a link does not open
    for directory in [false, true] {
        let parent = temp();
        let root = standard_in(&parent.join("install"));
        if directory {
            let moved = parent.join("outside-config");
            std::fs::rename(root.join("Data/config"), &moved).unwrap();
            assert!(link(&moved, &root.join("Data/config"), true));
        } else {
            let moved = parent.join("outside-info");
            std::fs::rename(root.join(".build.info"), &moved).unwrap();
            assert!(link(&moved, &root.join(".build.info"), false));
        }
        assert!(Storage::open(&root).is_err(), "linked {}", if directory { "config folder" } else { ".build.info" });
    }
    // an archive replaced by a link after open: a new open refuses it; a kept file is the file that was
    // checked at open and is read on
    for handles in [0, 64] {
        let parent = temp();
        let root = standard_in(&parent.join("install"));
        let s = Storage::open_with(&root, Options { archive_handles: handles, ..Options::default() }).unwrap();
        let archive = root.join("Data/data/data.000");
        let moved = parent.join("data.000");
        std::fs::rename(&archive, &moved).unwrap();
        assert!(link(&moved, &archive, false));
        if handles == 0 {
            assert!(s.read("data/global/excel/a.txt").is_err());
        } else {
            assert_eq!(s.read("data/global/excel/a.txt").unwrap(), A);
            // a changed file is not taken from the pool, and opening it again is refused
            let mut f = std::fs::OpenOptions::new().append(true).open(&moved).unwrap();
            f.write_all(b"more").unwrap();
            drop(f);
            assert!(s.read("data/global/excel/a.txt").is_err());
        }
    }
}

/// [`standard`] built at a given (not yet existing) directory.
fn standard_in(dir: &Path) -> PathBuf {
    let built = standard(0);
    std::fs::create_dir_all(dir.parent().unwrap()).unwrap();
    std::fs::rename(&built, dir).unwrap();
    dir.to_path_buf()
}

// ---------------------------------------------------------------------------------------------------------
// Installation tests: `CASC_READER_TEST_INSTALL` names an installation root; `CASC_READER_TEST_REFERENCE`
// optionally names a list of the files below `CASC_READER_TEST_PREFIX` (default `data/global/excel/`) as
// another reader returned them: `sha256 size content-key available path` lines, and `# entries N` for the
// number of files in the whole namespace.

fn install() -> PathBuf {
    PathBuf::from(
        std::env::var_os("CASC_READER_TEST_INSTALL").expect("set CASC_READER_TEST_INSTALL to an installation root"),
    )
}

fn sha256_hex(b: &[u8]) -> String {
    config::hex(&Sha256::digest(b))
}

#[test]
#[ignore = "requires an installation: CASC_READER_TEST_INSTALL"]
fn installation_reads_and_matches_the_reference() {
    let root = install();
    let prefix = std::env::var("CASC_READER_TEST_PREFIX").unwrap_or_else(|_| "data/global/excel/".into());
    let t = std::time::Instant::now();
    let s = Storage::open(&root).unwrap();
    let opened = t.elapsed();
    let st = s.stats().unwrap();
    eprintln!(
        "opened {} version {} in {opened:?}: {} index records, {} manifests, {} metadata files, {} metadata bytes",
        s.root().display(),
        s.version(),
        st.index_records,
        st.manifests,
        st.metadata_files,
        st.metadata_bytes
    );
    let t = std::time::Instant::now();
    let all = s.list("").unwrap();
    eprintln!("catalogue: {} files in {:?}", all.len(), t.elapsed());
    // Test builds check each lookup against a walk of the whole path table, so the entries below the prefix
    // and a sample of the rest are enough.
    let t = std::time::Instant::now();
    let mut checked = 0;
    for (i, e) in all.iter().enumerate() {
        if i % 101 == 0 || e.path.starts_with(prefix.as_str()) {
            assert_eq!(&s.entry(&e.path).unwrap_or_else(|err| panic!("{}: {err}", e.path)), e);
            checked += 1;
        }
    }
    eprintln!("entry() of {checked} files agrees with the catalogue ({:?})", t.elapsed());
    let listed = s.list(&prefix).unwrap();
    assert!(!listed.is_empty(), "no files below {prefix}");
    let t = std::time::Instant::now();
    let mut ours = BTreeMap::new();
    let mut bytes = 0usize;
    for e in &listed {
        let b = s.read(&e.path).unwrap_or_else(|err| panic!("{}: {err}", e.path));
        assert_eq!(b.len() as u64, e.size, "{}", e.path);
        assert_eq!(md5(&b), e.content_key, "{}", e.path);
        bytes += b.len();
        ours.insert(e.path.clone(), (sha256_hex(&b), b.len(), config::hex(&e.content_key), e.available));
    }
    eprintln!("read {} files below {prefix} ({bytes} bytes) in {:?}", listed.len(), t.elapsed());
    let txt = listed.iter().filter(|e| e.path.ends_with(".txt")).count();
    eprintln!("{txt} .txt files");
    // the same files through the folder listing
    let folder = prefix.trim_end_matches('/');
    let dir = s.list_dir(folder).unwrap();
    let direct = listed.iter().filter(|e| !e.path[prefix.len()..].contains('/')).count();
    assert_eq!(dir.iter().filter(|d| matches!(d.kind, EntryKind::File { .. })).count(), direct);
    for d in &dir {
        if let EntryKind::File { size, .. } = d.kind {
            assert_eq!(ours[&format!("{prefix}{}", d.name)].1 as u64, size);
        }
    }
    if let Some(reference) = std::env::var_os("CASC_READER_TEST_REFERENCE") {
        let text = std::fs::read_to_string(&reference).unwrap();
        let mut theirs = BTreeMap::new();
        let mut entries = None;
        for line in text.lines() {
            if let Some(n) = line.strip_prefix("# entries ") {
                entries = Some(n.trim().parse::<usize>().unwrap());
                continue;
            }
            if line.starts_with('#') || line.trim().is_empty() {
                continue;
            }
            let f: Vec<_> = line.splitn(5, ' ').collect();
            assert_eq!(f.len(), 5, "reference line {line:?}");
            theirs.insert(
                f[4].to_owned(),
                (f[0].to_owned(), f[1].parse::<usize>().unwrap(), f[2].to_owned(), f[3] == "1"),
            );
        }
        let only_ours: Vec<_> = ours.keys().filter(|k| !theirs.contains_key(*k)).collect();
        let only_theirs: Vec<_> = theirs.keys().filter(|k| !ours.contains_key(*k)).collect();
        assert!(
            only_ours.is_empty() && only_theirs.is_empty(),
            "listed only here {only_ours:?}, only in the reference {only_theirs:?}"
        );
        let differ: Vec<_> = ours.iter().filter(|(k, v)| theirs[*k] != **v).map(|(k, _)| k).collect();
        assert!(differ.is_empty(), "differ from the reference: {differ:?}");
        if let Some(n) = entries {
            assert_eq!(all.len(), n, "files in the namespace");
        }
        eprintln!("all {} files below {prefix} match the reference ({} files in the namespace)", ours.len(), all.len());
    } else {
        eprintln!("CASC_READER_TEST_REFERENCE not set: no comparison");
    }
}

// ---------------------------------------------------------------------------------------------------------
// Streaming and body verification

/// A writer that keeps what it gets and the largest single write.
#[derive(Default)]
struct Recorder {
    bytes: Vec<u8>,
    largest: usize,
}

impl std::io::Write for Recorder {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.largest = self.largest.max(b.len());
        self.bytes.extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Half compressible, half noise.
fn mixed(n: usize, seed: u32) -> Vec<u8> {
    let mut x = seed;
    (0..n)
        .map(|i| {
            x = x.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            if i % 2 == 0 { (i / 64) as u8 } else { (x >> 16) as u8 }
        })
        .collect()
}

fn stream_to(input: &[u8], ekey: &Key, ckey: Key, expected: usize, piece: usize, verify: bool) -> Result<Recorder> {
    let mut padded = vec![7u8; 5];
    padded.extend_from_slice(input);
    let mut out = Recorder::default();
    let credit = blte::admit(input.len(), expected, &mut Work::new(usize::MAX))?;
    let l = Limits::default();
    blte::decode_to(&padded[..], 5, input.len(), ekey, ckey, expected, l, verify, credit, &mut out, piece)?;
    assert!(out.largest <= piece, "write of {} bytes, piece {piece}", out.largest);
    Ok(out)
}

#[test]
fn blte_streams_like_the_whole_decoder_at_every_piece_size() {
    let (a, b, c) = (mixed(5000, 1), mixed(1, 2), mixed(70_000, 3));
    let input = chunked(&[(b'Z', &a), (b'N', &b), (b'Z', &c), (b'N', &a)]);
    let ekey = ekey_of(&input);
    let whole = [&a[..], &b, &c, &a].concat();
    let ckey = md5(&whole);
    assert_eq!(run(&input, &ekey, ckey, whole.len()).unwrap(), whole);
    for piece in [1, 2, 7, 64, 4096, 1 << 20] {
        for verify in [false, true] {
            assert_eq!(stream_to(&input, &ekey, ckey, whole.len(), piece, verify).unwrap().bytes, whole, "{piece}");
        }
    }
    let flat = single(&c, false);
    assert_eq!(stream_to(&flat, &md5(&flat), md5(&c), c.len(), 3, true).unwrap().bytes, c);
    let flat = single(&c, true);
    assert_eq!(stream_to(&flat, &md5(&flat), md5(&c), c.len(), 5, true).unwrap().bytes, c);
    assert!(stream_to(&flat, &md5(&flat), md5(&c), c.len(), 0, true).is_err());
}

/// With verification, every changed key, chunk byte and checksum is refused, by the whole decoder and the
/// streaming one; without it, the keys are trusted, and every change ends in an error or exactly the
/// declared size, never a panic or a hang.
#[test]
fn blte_verify_on_and_off() {
    let (a, b) = (mixed(700, 4), mixed(3000, 5));
    let input = chunked(&[(b'N', &a), (b'Z', &b), (b'N', &a[..1])]);
    let ekey = ekey_of(&input);
    let whole = [&a[..], &b, &a[..1]].concat();
    let ckey = md5(&whole);
    let other = md5(b"other");
    let l = Limits::default();
    let whole_decode = |f: &[u8], e: &Key, c: Key, n: usize, verify| blte::decode_impl(f, e, Some(c), n, n, l, verify);
    for verify in [false, true] {
        assert_eq!(whole_decode(&input, &ekey, ckey, whole.len(), verify).unwrap(), whole);
        assert!(whole_decode(&input, &ekey, ckey, whole.len() + 1, verify).is_err());
        assert!(stream_to(&input, &ekey, ckey, whole.len() + 1, 64, verify).is_err());
    }
    for (e, c) in [(other, ckey), (ekey, other)] {
        assert!(whole_decode(&input, &e, c, whole.len(), true).is_err());
        assert!(stream_to(&input, &e, c, whole.len(), 64, true).is_err());
        assert_eq!(whole_decode(&input, &e, c, whole.len(), false).unwrap(), whole);
        assert_eq!(stream_to(&input, &e, c, whole.len(), 64, false).unwrap().bytes, whole);
    }
    // a changed byte inside the first raw chunk
    let mut raw = input.clone();
    raw[12 + 24 * 3 + 5] ^= 0x10;
    assert!(whole_decode(&raw, &ekey, ckey, whole.len(), true).is_err());
    assert!(stream_to(&raw, &ekey, ckey, whole.len(), 64, true).is_err());
    let trusted = whole_decode(&raw, &ekey, ckey, whole.len(), false).unwrap();
    assert_ne!(trusted, whole);
    assert_eq!(stream_to(&raw, &ekey, ckey, whole.len(), 64, false).unwrap().bytes, trusted);
    let flat = single(&b, false);
    let t = std::time::Instant::now();
    for (frame, fkey, fckey, n) in [(&input, ekey, ckey, whole.len()), (&flat, md5(&flat), md5(&b), b.len())] {
        for verify in [false, true] {
            for at in 0..frame.len() {
                for x in [0x01u8, 0xff] {
                    let mut bad = frame.clone();
                    bad[at] ^= x;
                    let a = whole_decode(&bad, &fkey, fckey, n, verify);
                    let s = stream_to(&bad, &fkey, fckey, n, 97, verify);
                    assert_eq!(a.is_ok(), s.is_ok(), "change at {at}");
                    if let (Ok(a), Ok(s)) = (a, s) {
                        assert!(!verify, "verified frame accepted a change at {at}");
                        assert_eq!((a.len(), &a), (n, &s.bytes));
                    }
                }
            }
            for len in 0..frame.len() {
                assert!(whole_decode(&frame[..len], &fkey, fckey, n, verify).is_err());
                assert!(stream_to(&frame[..len], &fkey, fckey, n, 97, verify).is_err(), "truncated to {len}");
            }
        }
    }
    assert!(t.elapsed() < std::time::Duration::from_secs(30), "{:?}", t.elapsed());
    // an unsupported mode
    let e = chunked(&[(b'E', &a)]);
    assert!(matches!(stream_to(&e, &ekey_of(&e), md5(&a), a.len(), 64, false), Err(Error::Unsupported(_))));
}

/// The threaded decode of a large metadata frame gives the same bytes, and fails on the same changes, as the
/// decode on one thread.
#[test]
fn blte_threaded_decode_matches() {
    let data: Vec<Vec<u8>> = (0..24).map(|i| mixed(60_000 + 997 * i, 20 + i as u32)).collect();
    let parts: Vec<(u8, &[u8])> =
        data.iter().enumerate().map(|(i, d)| (if i % 3 == 2 { b'Z' } else { b'N' }, &d[..])).collect();
    let input = chunked(&parts);
    assert!(input.len() >= 1 << 20);
    let whole = data.concat();
    let (ekey, ckey, n) = (ekey_of(&input), md5(&whole), whole.len());
    let l = Limits::default();
    let decode = |f: &[u8], verify, threads| blte::decode_with(f, &ekey, Some(ckey), n, n, l, verify, threads);
    assert_eq!(decode(&input, true, true).unwrap(), whole);
    assert_eq!(decode(&input, false, true).unwrap(), whole);
    let header = 12 + 24 * parts.len();
    let mut at: Vec<usize> = (0..header).step_by(5).collect();
    // every chunk's mode byte, second, middle and last byte
    let mut chunk = header;
    for i in 0..parts.len() {
        let size = be(&input[12 + 24 * i..16 + 24 * i]) as usize;
        at.extend([chunk, chunk + 1, chunk + size / 2, chunk + size - 1]);
        chunk += size;
    }
    at.sort_unstable();
    at.dedup();
    for &at in &at {
        for x in [0x01u8, 0xff] {
            let mut bad = input.clone();
            bad[at] ^= x;
            for verify in [false, true] {
                let (one, many) = (decode(&bad, verify, false), decode(&bad, verify, true));
                match (one, many) {
                    (Ok(a), Ok(b)) => {
                        assert!(!verify, "verified frame accepted a change at {at}");
                        assert_eq!(a, b, "change at {at}");
                    }
                    (Err(a), Err(b)) => {
                        assert_eq!(std::mem::discriminant(&a), std::mem::discriminant(&b), "change at {at}: {a} / {b}")
                    }
                    (a, b) => panic!("change at {at}: {:?} / {:?}", a.map(|_| ()), b.map(|_| ())),
                }
            }
        }
    }
    for len in [input.len() - 1, input.len() / 2, header + 1] {
        assert!(decode(&input[..len], false, true).is_err());
    }
}

/// A storage with files larger than the 1 MiB piece: a chunked file with large raw and zlib chunks, and a
/// file of two large spans.
fn large_install() -> (PathBuf, Vec<u8>, Vec<u8>) {
    let mut s = Install::new();
    let (r, z) = (mixed(2_500_000, 7), mixed(3_000_000, 8));
    let parts: [(u8, &[u8]); 4] = [(b'N', &r), (b'Z', &z), (b'N', b"x"), (b'Z', b"tail")];
    let movie = [&r[..], &z, b"x", b"tail"].concat();
    let m = (s.blob(&chunked(&parts), &movie), movie.len());
    let (p, q) = (mixed(1_500_000, 9), mixed(1_200_000, 10));
    let first = (s.blob(&single(&p, true), &p), p.len());
    let second = (s.blob(&chunked(&[(b'Z', &q)]), &q), q.len());
    let small = s.raw(A);
    let child = tvfs(
        &[
            Node::File("data/a.txt", vec![small]),
            Node::File("data/movie.webm", vec![m]),
            Node::File("data/spans.bin", vec![first, second]),
        ],
        0,
    );
    let child_key = s.configured("vfs-2", &child);
    let root = tvfs(&[Node::File("data", vec![(child_key, child.len())])], 0);
    s.configured("vfs-root", &root);
    (s.finish(), movie, [p, q].concat())
}

#[test]
fn files_stream_in_pieces() {
    let (root, movie, spans) = large_install();
    for verify in [false, true] {
        let s = Storage::open_with(&root, Options { verify, ..Options::default() }).unwrap();
        for (path, want) in [("data/movie.webm", &movie), ("data/spans.bin", &spans), ("data/a.txt", &A.to_vec())] {
            let mut out = Recorder::default();
            assert_eq!(s.stream_bounded(path, usize::MAX, &mut out).unwrap(), want.len());
            assert!(out.largest <= 1 << 20, "{path}: a write of {} bytes", out.largest);
            assert_eq!(&out.bytes, want, "{path}");
            assert_eq!(&s.read(path).unwrap(), want);
        }
        // the size bound is checked before anything is written
        let mut out = Recorder::default();
        assert!(matches!(s.stream_bounded("data/movie.webm", movie.len() - 1, &mut out), Err(Error::Limit(_))));
        assert!(out.bytes.is_empty());
        assert!(matches!(s.stream_bounded("data/none", usize::MAX, &mut out), Err(Error::NotFound(_))));
    }
    // memory limits bound whole reads, not streams
    let small = Limits { output: 1 << 20, encoded_span: 1 << 20, ..Limits::default() };
    let s = Storage::open_with(&root, small).unwrap();
    assert!(matches!(s.read("data/movie.webm"), Err(Error::Limit(_))));
    let mut out = Recorder::default();
    s.stream_bounded("data/movie.webm", usize::MAX, &mut out).unwrap();
    assert_eq!(out.bytes, movie);
    // a changed byte in a raw chunk of the movie: refused with verification, streamed as it is without
    let data = root.join("Data/data/data.000");
    let mut bytes = std::fs::read(&data).unwrap();
    let at = bytes.windows(64).position(|w| w == &movie[1000..1064]).unwrap();
    bytes[at] ^= 0x40;
    std::fs::write(&data, &bytes).unwrap();
    for verify in [false, true] {
        let s = Storage::open_with(&root, Options { verify, ..Options::default() }).unwrap();
        let mut out = Recorder::default();
        let streamed = s.stream_bounded("data/movie.webm", usize::MAX, &mut out);
        let read = s.read("data/movie.webm");
        if verify {
            assert!(streamed.is_err() && read.is_err());
        } else {
            assert_eq!(streamed.unwrap(), movie.len());
            let read = read.unwrap();
            assert_eq!(out.bytes, read);
            assert_eq!(read.iter().zip(&movie).filter(|(a, b)| a != b).count(), 1);
        }
    }
}

/// A writer that only hashes.
#[derive(Default)]
struct Sha256Writer {
    hash: Sha256,
    largest: usize,
}

impl std::io::Write for Sha256Writer {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.largest = self.largest.max(b.len());
        self.hash.update(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Every file below the prefix with verification off and on, with and without kept archive files (all
/// equal); the largest file below `CASC_READER_TEST_STREAM` (default `data/hd/global/video/`) streamed and
/// read whole with verification off and on (all equal). Prints the times.
#[test]
#[ignore = "requires an installation: CASC_READER_TEST_INSTALL"]
fn installation_verify_pool_and_streaming() {
    let root = install();
    let prefix = std::env::var("CASC_READER_TEST_PREFIX").unwrap_or_else(|_| "data/global/excel/".into());
    let videos = std::env::var("CASC_READER_TEST_STREAM").unwrap_or_else(|_| "data/hd/global/video/".into());
    let ms = |d: std::time::Duration| d.as_secs_f64() * 1000.0;
    let mut reference: Option<Vec<(String, String)>> = None;
    // the first round warms the file cache and is not reported
    for round in 0..2 {
        for (verify, handles) in [(true, 0), (true, 64), (false, 0), (false, 64)] {
            let t = std::time::Instant::now();
            let s =
                Storage::open_with(&root, Options { verify, archive_handles: handles, ..Options::default() }).unwrap();
            let opened = t.elapsed();
            let listed = s.list(&prefix).unwrap();
            let t = std::time::Instant::now();
            let hashes: Vec<(String, String)> =
                listed.iter().map(|e| (e.path.clone(), sha256_hex(&s.read(&e.path).unwrap()))).collect();
            let read = t.elapsed();
            match &reference {
                None => reference = Some(hashes),
                Some(r) => assert!(*r == hashes, "verify {verify} handles {handles}"),
            }
            let st = s.stats().unwrap();
            if round == 1 {
                eprintln!(
                    "verify {verify:5} handles {handles:2}: open {:7.1} ms, read {} files {:7.1} ms, open+read {:7.1} ms, archive opens {}",
                    ms(opened),
                    listed.len(),
                    ms(read),
                    ms(opened + read),
                    st.archive_opens
                );
            }
        }
    }
    let limits = Limits { output: 2 << 30, encoded_span: 2 << 30, ..Limits::default() };
    let s = Storage::open_with(&root, limits).unwrap();
    let movies = s.list(&videos).unwrap();
    let largest = movies.iter().max_by_key(|e| e.size).unwrap_or_else(|| panic!("no files below {videos}"));
    eprintln!("{} files below {videos}; largest {} ({} bytes)", movies.len(), largest.path, largest.size);
    let mut expected = None;
    for verify in [false, true] {
        let s = Storage::open_with(&root, Options { limits, verify, ..Options::default() }).unwrap();
        for round in 0..2 {
            let t = std::time::Instant::now();
            let mut w = Sha256Writer::default();
            let n = s.stream_bounded(&largest.path, usize::MAX, &mut w).unwrap();
            let streamed = t.elapsed();
            assert!(w.largest <= 1 << 20);
            assert_eq!(n as u64, largest.size);
            let sha_streamed = config::hex(&w.hash.finalize());
            let t = std::time::Instant::now();
            let whole = s.read(&largest.path).unwrap();
            let read = t.elapsed();
            let sha_read = sha256_hex(&whole);
            drop(whole);
            assert_eq!(sha_streamed, sha_read);
            assert_eq!(*expected.get_or_insert_with(|| sha_read.clone()), sha_read);
            if round == 1 {
                eprintln!(
                    "verify {verify:5}: {} streamed {:7.1} ms, read whole {:7.1} ms, sha256 {sha_read}",
                    largest.path,
                    ms(streamed),
                    ms(read)
                );
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------------------
// Decoding from the archive a window at a time

fn decode_from_window(input: &[u8], ekey: &Key, ckey: Key, n: usize, window: usize, verify: bool) -> Result<Vec<u8>> {
    let mut padded = vec![7u8; 5];
    padded.extend_from_slice(input);
    let credit = blte::admit(input.len(), n, &mut Work::new(usize::MAX))?;
    let l = Limits::default();
    blte::decode_from(&padded[..], 5, input.len(), ekey, Some(ckey), n, n, l, verify, &credit, window)
}

/// A frame decoded from its archive a window at a time gives the bytes of the whole decoder, and fails on the
/// same changes and truncations, whether its chunks fit the window or not.
#[test]
fn blte_decodes_from_the_archive_like_the_whole_decoder() {
    let (a, b, c) = (mixed(700, 4), mixed(3000, 5), mixed(9, 6));
    let input = chunked(&[(b'N', &a), (b'Z', &b), (b'N', &c), (b'Z', &c), (b'N', &a[..1])]);
    let whole = [&a[..], &b, &c, &c, &a[..1]].concat();
    let (ekey, ckey) = (ekey_of(&input), md5(&whole));
    let l = Limits::default();
    let whole_decode = |f: &[u8], e: &Key, c: Key, n: usize, verify| blte::decode_impl(f, e, Some(c), n, n, l, verify);
    for window in [1, 2, 97, 4096, 1 << 20] {
        for verify in [false, true] {
            assert_eq!(decode_from_window(&input, &ekey, ckey, whole.len(), window, verify).unwrap(), whole);
            assert!(decode_from_window(&input, &ekey, ckey, whole.len() + 1, window, verify).is_err());
            assert!(decode_from_window(&input, &ekey, ckey, whole.len() - 1, window, verify).is_err());
        }
    }
    assert!(decode_from_window(&input, &ekey, ckey, whole.len(), 0, false).is_err());
    let flat_z = single(&b, true);
    let flat_n = single(&a, false);
    let t = std::time::Instant::now();
    for (frame, n, content) in [(&input, whole.len(), &whole), (&flat_z, b.len(), &b), (&flat_n, a.len(), &a)] {
        let (fkey, fckey) = (ekey_of(frame), md5(content));
        for window in [1, 97, 1 << 20] {
            for verify in [false, true] {
                assert_eq!(decode_from_window(frame, &fkey, fckey, n, window, verify).unwrap(), *content);
                assert!(decode_from_window(frame, &md5(b"other"), fckey, n, window, true).is_err());
                assert!(decode_from_window(frame, &fkey, md5(b"other"), n, window, true).is_err());
                for at in 0..frame.len() {
                    for x in [0x01u8, 0xff] {
                        let mut bad = frame.clone();
                        bad[at] ^= x;
                        let w = whole_decode(&bad, &fkey, fckey, n, verify);
                        let d = decode_from_window(&bad, &fkey, fckey, n, window, verify);
                        assert_eq!(w.is_ok(), d.is_ok(), "change at {at}, window {window}, verify {verify}");
                        if let (Ok(w), Ok(d)) = (w, d) {
                            assert!(!verify, "verified frame accepted a change at {at}");
                            assert_eq!(w, d);
                        }
                    }
                }
                for len in 0..frame.len() {
                    assert!(decode_from_window(&frame[..len], &fkey, fckey, n, window, verify).is_err(), "{len}");
                }
            }
        }
    }
    assert!(t.elapsed() < std::time::Duration::from_secs(60), "{:?}", t.elapsed());
    let e = chunked(&[(b'N', &a), (b'E', &a)]);
    for window in [1, 1 << 20] {
        let r = decode_from_window(&e, &ekey_of(&e), md5(&[&a[..], &a].concat()), 2 * a.len(), window, false);
        assert!(matches!(r, Err(Error::Unsupported(_))));
    }
}

/// A file whose frame is larger than the buffer a thread keeps is decoded from the archive, and reads,
/// streams and verifies like any other.
#[test]
fn large_frames_are_read_from_the_archive() {
    let mut s = Install::new();
    let small = s.raw(A);
    // chunks below and above the read window, raw and zlib, a frame of more than 8 MiB
    let parts: Vec<Vec<u8>> = (0..12).map(|i| mixed([1_100_000, 2_500_000, 17][i % 3] + i, 40 + i as u32)).collect();
    let modes: Vec<(u8, &[u8])> =
        parts.iter().enumerate().map(|(i, p)| (if i % 2 == 0 { b'N' } else { b'Z' }, &p[..])).collect();
    let frame = chunked(&modes);
    let joined = parts.concat();
    assert!(frame.len() > 8 << 20 && joined.len() > 8 << 20);
    let large = (s.blob(&frame, &joined), joined.len());
    let child =
        tvfs(&[Node::File("data/global/a.txt", vec![small]), Node::File("data/global/large.bin", vec![large])], 0);
    let child_key = s.configured("vfs-2", &child);
    let root = tvfs(&[Node::File("data", vec![(child_key, child.len())])], 0);
    s.configured("vfs-root", &root);
    let root = s.finish();
    for verify in [false, true] {
        for handles in [0, 64] {
            let st =
                Storage::open_with(&root, Options { verify, archive_handles: handles, ..Options::default() }).unwrap();
            assert_eq!(st.read("data/global/large.bin").unwrap(), joined, "verify {verify} handles {handles}");
            assert_eq!(st.read("data/global/a.txt").unwrap(), A);
            let mut out = Vec::new();
            assert_eq!(st.stream_bounded("data/global/large.bin", usize::MAX, &mut out).unwrap(), joined.len());
            assert_eq!(out, joined);
            assert!(matches!(
                st.read_bounded("data/global/large.bin", joined.len() - 1),
                Err(Error::Limit("requested output"))
            ));
        }
    }
}

/// Kept archive files go where reads need them: an idle file first, another file while an archive's files
/// are all in use and that leaves every archive with one, and room taken from the archive that keeps most.
#[test]
fn archive_pool_spreads_files_over_archives() {
    let dir = temp();
    std::fs::write(dir.join("f"), b"x").unwrap();
    let io = io::InstallIo::new(&dir).unwrap();
    let open = || Arc::new(io.open(Path::new("f")).unwrap());
    let pool = index::ArchivePool::with_per_archive(6, 4);
    let keys: Vec<(u8, u16)> = (0..5).map(|i| (0, i)).collect();
    for &k in &keys[..4] {
        assert!(pool.get(k).is_none());
        pool.put(k, &open(), None);
        assert!(pool.get(k).is_some(), "kept");
    }
    // archive 0 in use by three reads: two more files are kept for it (the pool is then full)
    let mut busy = vec![pool.get(keys[0]).unwrap()];
    for _ in 0..2 {
        assert!(pool.get(keys[0]).is_none(), "another file while all are in use");
        pool.put(keys[0], &open(), None);
        let file = pool.get(keys[0]).unwrap();
        assert!(busy.iter().all(|b| !Arc::ptr_eq(b, &file)), "the idle file");
        busy.push(file);
    }
    assert_eq!(pool.kept(keys[0]), 3);
    assert_eq!(pool.counts().0, 6);
    // full: a fourth read of archive 0 shares one of its files
    let shared = pool.get(keys[0]).expect("a shared file");
    assert!(busy.iter().any(|b| Arc::ptr_eq(b, &shared)));
    drop(shared);
    // a new archive takes a file from archive 0, which keeps the most
    assert!(pool.get(keys[4]).is_none());
    pool.put(keys[4], &open(), None);
    assert_eq!((pool.kept(keys[0]), pool.kept(keys[4]), pool.counts().0), (2, 1, 6));
    // archive 1 in use: no file is moved to it while no archive keeps two more than it
    let one = pool.get(keys[1]).unwrap();
    let again = pool.get(keys[1]).expect("shared, not opened again");
    assert!(Arc::ptr_eq(&one, &again));
    // a stale file is replaced in place
    let fresh = open();
    pool.put(keys[1], &fresh, Some(&one));
    drop((one, again));
    assert!(Arc::ptr_eq(&pool.get(keys[1]).unwrap(), &fresh));
    assert_eq!(pool.counts().0, 6);
    // one file per archive at most
    let single = index::ArchivePool::with_per_archive(2, 1);
    single.put(keys[0], &open(), None);
    let held = single.get(keys[0]).unwrap();
    assert!(Arc::ptr_eq(&single.get(keys[0]).unwrap(), &held), "shared while in use");
    single.put(keys[0], &open(), None);
    assert_eq!(single.kept(keys[0]), 1);
    // more archives than room: a new archive replaces a kept one
    single.put(keys[1], &open(), None);
    single.put(keys[2], &open(), None);
    assert_eq!((single.counts().0, single.kept(keys[2])), (2, 1));
    // nothing is kept without room
    let none = index::ArchivePool::with_per_archive(0, 8);
    none.put(keys[0], &open(), None);
    assert!(none.get(keys[0]).is_none());
}
