# casc-reader

A read-only reader for the **local CASC storage** of an installed game: the `.build.info` file, the
build and CDN configurations, the local `.idx` indices, the ENCODING table, **TVFS** root manifests and
**BLTE**-encoded files in the `data.NNN` archives.

Pure Rust and standard library only. No `unsafe` and no C code. Linux, macOS and Windows share one code
path, apart from a few lines that use the standard library's platform extensions for positional reads
and file metadata (with a portable fallback elsewhere).

The repository is `casc-reader-rs`; the crate is `casc-reader` and its library is `casc_reader`.

```toml
[dependencies]
casc-reader = { git = "https://github.com/5andr0/casc-reader-rs", rev = "<commit>" }
```

## Scope

Supported:

- `.build.info` (active row), build and CDN configuration files (checked against their MD5 names);
- local index files, version 2 (`Data/data/*.idx`, `Data/ecache/*.idx`), newest generation of each
  bucket; header and block checksums (Jenkins lookup3) are checked;
- `data.NNN` archives, both records with a 30-byte header and bare BLTE frames;
- the ENCODING table (content key → encoding key), every page checked by MD5;
- TVFS root manifests, version 1, including mounted manifests (a path naming another manifest) and
  multi-span files;
- BLTE with plain (`N`) and zlib (`Z`) chunks.

**Tested on:** Diablo II: Resurrected installations (TVFS root). Other games use other formats this crate
does not read yet:

- other root formats, such as World of Warcraft's root file, and the install and download manifests;
- encrypted BLTE chunks (`E`), frame-in-frame (`F`) and LZ4 (`4`) chunks: these are reported as
  `Error::Unsupported`;
- CDN or network access, and writing or repairing a storage.

## API

```rust
use casc_reader::{EntryKind, Options, Storage};

let storage = Storage::open("/path/to/install".as_ref())?;   // default Options
let checked = Storage::open_with("/path/to/install".as_ref(), Options { verify: true, ..Options::default() })?;
println!("build {}", storage.version());

let bytes = storage.read("data/global/excel/example.txt")?;   // whole file in memory
let small = storage.read_bounded("data/some/file.bin", 1 << 20)?;
let present = storage.contains("data/some/file.bin")?;

// a large file, decoded into a writer in pieces of at most 1 MiB
let mut out = std::fs::File::create("movie.webm.part")?;
let size = storage.stream_bounded("data/hd/global/video/movie.webm", 1 << 30, &mut out)?;

for entry in storage.list("data/global/excel")? {             // all files below, sorted
    println!("{} {} {} {}", entry.path, entry.size, entry.available, entry.spans);
}
let one = storage.entry("data/global/excel/example.txt")?;     // one file, without the whole listing
for child in storage.list_dir("data/global")? {               // direct children only
    match child.kind {
        EntryKind::Folder => println!("{}/", child.name),
        EntryKind::File { size, .. } => println!("{} {size}", child.name),
    }
}
# Ok::<(), Box<dyn std::error::Error>>(())
```

- Paths are case-insensitive, accept `/` or `\`, and may carry the `data:` namespace prefix
  (`data:data/global/excel/example.txt`). Listings return lower-case `/`-separated paths without the
  prefix. Invalid paths (`..`, `.`, empty components, non-ASCII) are errors, not "not found".
- `Error::NotFound` means the storage names no such file. `Error::MissingData` means it names the file but
  its data is not stored locally (a partial install).
- `Storage` is `Send + Sync`. Reads from several threads are fine.
- `Options` holds the `Limits`, the `verify` switch (see below), `context_check` (see below) and
  `archive_handles`, the number of open archive files kept for reuse between reads (default 64; 0 opens
  the archive on every read). `open_with` and `open_expecting` take `Options` or just `Limits`.
- `entry(path)` returns the `Entry` that `list` would give for one file: lookup-form path, size, content
  key, availability and `spans`, the number of parts the file is stored in.
- `stream_bounded(path, max_bytes, writer)` decodes a file chunk by chunk straight from its archive into
  a `std::io::Write`, reading and writing at most 1 MiB at once; the file never sits in memory, so it may
  be larger than `Limits::output`. `max_bytes` is checked before anything is written. On an error, part
  of the file may already have been written (a damaged chunk, or with `verify` a checksum, is found only
  when the stream reaches it): write to a temporary file and keep it only on `Ok`.
- `Storage::open_expecting(root, sha256, options)` opens only if `.build.info` has the given SHA-256
  (`build_info_sha256(root)`). After that, operations watch `.build.info` for changes (below).
- `Limits` bounds every size and count the storage declares: metadata sizes and file count, TVFS depth,
  path length, spans, BLTE chunks, encoded and decoded sizes, and a work budget for table walks. Each
  bound is checked before memory is allocated or data is read. `stats()` reports metadata use,
  per-index read counts, and the archive files opened and kept.

## A changed installation

The storage reads the build named by `.build.info` at open. When the game is updated, `.build.info`
changes, and so may the archives and indices. After each `read`, `read_bounded`, `stream_bounded`,
`contains`, `entry`, `list` and `list_dir`, the storage checks `.build.info`. If it changed, the result
(or the error) of the operation becomes `Error::ChangedContext` and the kept archive files are closed.
The check runs after the operation, so a result is returned only if `.build.info` was still the opened
one once the operation had read its data. A failed check that is not a change (for example, the file
is missing) is returned as an error unless the operation already failed with its own error.

`Options::context_check` chooses how much each check costs:

- `ContextCheck::Metadata` (default): one metadata query by name, without opening the file. Its
  metadata is compared with that recorded when it was last hashed: length and modification time; on
  Unix also device, inode, mode and change time; on Windows also creation time and attributes. If any
  of these differ, the file is read and hashed again, and only a different SHA-256 is a change. While
  the file's modification time (on Unix also its change time) is less than 2 seconds old, the file is
  read and hashed on every check, so a write within the file system's timestamp resolution is not
  missed.
  - On Unix this notices every write to `.build.info` and every replacement of it, since each one
    moves the change time, which cannot be set back.
  - On Windows a rewrite that keeps the length and whose writer sets the modification time back to
    its old value is not noticed. Neither is a change made through a handle that is still open, if
    the file system has not yet updated the modification time. Use `Full` or `check_unchanged()` where
    that matters.
- `ContextCheck::Full`: `.build.info` is read and hashed after every operation (one open, one read and
  a SHA-256 of about 1 KB).
- `ContextCheck::Never`: no check after operations.

`check_unchanged()` always reads and hashes `.build.info`, whatever the setting.

## Threads and memory

- The archives are read with positional reads (`pread` on Unix, `seek_read` on Windows), so threads
  never wait for one another to move a file position. On Unix one kept file per archive serves every
  thread. A Windows file handle serves one read at a time, so there an archive keeps up to 8 files, as
  many as its reads use at once. A read takes a kept file that no other read is using. While all files
  of an archive are in use, another one is opened and kept if `archive_handles` leaves room, or if
  another archive keeps at least two more (it gives one up). An archive without a kept file always gets
  one; without room, from the archive that keeps the most.
- Each thread keeps one buffer of up to 8 MiB for encoded bytes. It is not allocated and released for
  every read. A frame of up to 8 MiB is read whole into it; a larger one is read and decoded 1 MiB at a
  time, so it never sits in memory encoded. The checks are the same; a chunk larger than 1 MiB has its
  checksum compared once it has been read and decoded, before the read returns.
- Opening a storage, and the first `list` or `list_dir` (which builds the catalogue of all files), use
  short-lived threads (up to 8, through `std::thread::scope`). At open, the indices, ENCODING and the
  TVFS manifests are loaded, checked and parsed at the same time. For the catalogue, its files are
  described in parts. If no thread can be started, the work runs on the calling thread. Reads, streams,
  `contains` and `entry` never start threads.

## What is checked

Always, when the storage is opened:

- each configuration file against its MD5 file name;
- each `.idx` file's header and entry checksums;
- each ENCODING page against its MD5;
- the ENCODING table and the TVFS manifests as file bodies with `verify` on (below).

Always, on every read:

- each archive record's key against the index (a record that names another key is never read);
- the structure of every BLTE frame: the chunk table covers the frame exactly and declares the file's
  size, no chunk is empty, the modes are known, and each zlib chunk decodes to exactly its declared size;
- every size and count against `Limits`, before anything is allocated or read for it.

With `Options::verify` (off by default), also for file bodies:

- each BLTE header (or a whole frame without a chunk table) against its encoding key, including records
  that name only the first 9 bytes of their key;
- each chunk against the MD5 in the chunk table;
- each decoded file against its content key from ENCODING.

Without `verify`, the bytes the local index places for a key are trusted; a damaged file body can be
read as it is, with its declared size. Hashing costs most of the time of a read: about 2 s instead of
0.4 s for a 534 MB file on the test machine.

Ambiguous data (two different index records or ENCODING rows for one key) is an error, not a guess.

The 10 flag and checksum bytes of an archive record header are not checked.

## File access

All file access goes through one module (`src/io.rs`) that keeps it inside the installation root, using
the standard library only:

- A request is a relative path of normal components only.
- Each component is looked up without following links. Symbolic links, and on Windows junctions and other
  name-surrogate reparse points, are refused. This also applies to a link that points back inside the
  root.
- CASC names are matched ignoring ASCII case, as on the case-insensitive file systems the storages come
  from. Two directory entries that differ only in case make a name ambiguous, and the name is refused.
- After the open, the path is checked again. Its canonical form must be the canonical root followed by
  the same components, and the open handle's metadata must match the checked entry.
- A kept archive file is used again only while its type, length and modification time equal those
  checked at open; otherwise the archive is opened and checked again. A kept file goes on reading the
  file that was checked, even if its name was later replaced.

The root itself may be given through a link; it is resolved once, at open.

**Limitation:** the standard library cannot open a file relative to a directory handle, so these checks
work by name. A process that can write inside the installation could still race them: it would have to
swap a component for a link and back between the checks and the open, every time. Point the reader at an
installation that only its owner writes.

## Tests

```sh
cargo test --release -- --test-threads=1
```

The unit tests build synthetic storages in the system temporary directory: configurations, indices,
ENCODING, nested TVFS manifests and BLTE frames. They also damage the storages byte by byte. The lookup3
tests use the reference values from Bob Jenkins' `lookup3.c`.

The installation tests are ignored by default. They read every file below a folder with `verify` off
and on and with and without kept archive files, and stream the largest file below another folder and
compare it with a whole read. To run them:

```sh
CASC_READER_TEST_INSTALL=/path/to/install \
CASC_READER_TEST_REFERENCE=/path/to/reference.txt \
CASC_READER_TEST_PREFIX=data/global/excel/ \
CASC_READER_TEST_STREAM=data/hd/global/video/ \
cargo test --release -- --include-ignored --test-threads=1
```

- `CASC_READER_TEST_INSTALL` (required): the installation root.
- `CASC_READER_TEST_REFERENCE` (optional): a list of the files below the prefix as another reader returned
  them. One file per line, as `sha256 size content-key available path`; a `# entries N` line gives the
  number of files in the whole namespace. The test checks the paths, sizes, keys and SHA-256 of every
  file against it.
- `CASC_READER_TEST_PREFIX` (optional): the folder to read; the default is `data/global/excel/`.
- `CASC_READER_TEST_STREAM` (optional): the folder whose largest file is streamed; the default is
  `data/hd/global/video/`.

`examples/timing.rs` times opening, reading a folder and reading and streaming one large file with each
setting: `cargo run --release --example timing -- <root> [folder] [large file]`.

`examples/throughput.rs` reads every file below a folder from several threads and reports MiB/s and the
archive files opened and kept:
`cargo run --release --example throughput -- <root> [folder] [threads, e.g. 1,8] [rounds]`.

`examples/hash_list.rs` reads every file below a folder from several threads and prints the list format
of `CASC_READER_TEST_REFERENCE`, sorted by path, with `# entries N`; two lists of one installation (for
example from two versions of the reader) compare with `cmp`:
`cargo run --release --example hash_list -- <root> [folder] [threads] > list.txt`.

No game data belongs in this repository.

## License

MIT ([LICENSE](LICENSE)). See [NOTICE.md](NOTICE.md) for the projects whose documentation and code describe
the formats.
