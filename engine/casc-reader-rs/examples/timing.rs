//! Times opening a storage, reading every file below a folder, and reading and streaming one large file,
//! with body verification off and on and with and without kept archive files.
//!
//! cargo run --release --example timing -- <installation root> [folder] [large file]
use casc_reader::{Limits, Options, Storage};
use std::io::Write;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// Counts the bytes it is given.
struct Count(usize);

impl Write for Count {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0 += b.len();
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

fn main() -> Result<(), casc_reader::Error> {
    let mut args = std::env::args().skip(1);
    let root = PathBuf::from(args.next().expect("installation root"));
    let folder = args.next().unwrap_or_else(|| "data/global/excel".into());
    let large = args.next();
    let limits = Limits { output: 2 << 30, encoded_span: 2 << 30, ..Limits::default() };
    let configs = [(true, 0), (true, 64), (false, 0), (false, 64)];
    // the first round warms the file cache and is not reported
    for round in 0..3 {
        for (verify, archive_handles) in configs {
            let options = Options { limits, verify, archive_handles, ..Options::default() };
            let t = Instant::now();
            let storage = Storage::open_with(&root, options)?;
            let opened = t.elapsed();
            let files = storage.list(&folder)?;
            let t = Instant::now();
            let mut bytes = 0;
            for f in &files {
                bytes += storage.read(&f.path)?.len();
            }
            let read = t.elapsed();
            if round > 0 {
                println!(
                    "verify {verify:5} handles {archive_handles:2}: open {:6.1} ms, read {} files ({bytes} bytes) {:6.1} ms, total {:6.1} ms",
                    ms(opened),
                    files.len(),
                    ms(read),
                    ms(opened + read)
                );
            }
        }
    }
    if let Some(large) = large {
        for round in 0..3 {
            for verify in [false, true] {
                let storage = Storage::open_with(&root, Options { limits, verify, ..Options::default() })?;
                let t = Instant::now();
                let n = storage.read(&large)?.len();
                let read = t.elapsed();
                let t = Instant::now();
                let mut count = Count(0);
                storage.stream_bounded(&large, usize::MAX, &mut count)?;
                let streamed = t.elapsed();
                assert_eq!(count.0, n);
                if round > 0 {
                    println!(
                        "verify {verify:5}: {large} ({n} bytes) read {:6.1} ms, streamed {:6.1} ms",
                        ms(read),
                        ms(streamed)
                    );
                }
            }
        }
    }
    Ok(())
}
