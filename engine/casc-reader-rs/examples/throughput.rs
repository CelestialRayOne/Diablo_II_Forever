//! Reads every file below a folder with several threads and reports the throughput, after timing the open
//! and the listing, and the archive files opened and kept. The storage is opened with the default
//! `Options` (larger `Limits::output` and `Limits::encoded_span`, so that large files are read whole).
//!
//! cargo run --release --example throughput -- <installation root> [folder] [threads,...] [rounds]
//!
//! The folder defaults to the whole namespace (`""`), the thread counts to `1,8`, the rounds to 2; the first
//! round warms the file cache and is not reported.
use casc_reader::{Limits, Options, Storage};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

fn main() -> Result<(), casc_reader::Error> {
    let mut args = std::env::args().skip(1);
    let root = PathBuf::from(args.next().expect("installation root"));
    let folder = args.next().unwrap_or_default();
    let threads: Vec<usize> = args
        .next()
        .unwrap_or_else(|| "1,8".into())
        .split(',')
        .map(|s| s.trim().parse().expect("thread count"))
        .collect();
    let rounds: usize = args.next().map_or(2, |s| s.parse().expect("rounds"));
    let limits = Limits { output: 2 << 30, encoded_span: 2 << 30, ..Limits::default() };
    let options = Options { limits, ..Options::default() };
    for round in 0..rounds {
        let t = Instant::now();
        let storage = Storage::open_with(&root, options)?;
        let opened = t.elapsed();
        let t = Instant::now();
        let files = storage.list(&folder)?;
        let listed = t.elapsed();
        if round > 0 || rounds == 1 {
            println!("open {:7.1} ms, list {:7.1} ms: {} files below {folder:?}", ms(opened), ms(listed), files.len());
        }
        for &n in &threads {
            let next = AtomicUsize::new(0);
            let bytes = AtomicUsize::new(0);
            let t = Instant::now();
            std::thread::scope(|scope| {
                let workers: Vec<_> = (0..n.max(1))
                    .map(|_| {
                        scope.spawn(|| -> Result<(), casc_reader::Error> {
                            loop {
                                let i = next.fetch_add(1, Ordering::Relaxed);
                                let Some(f) = files.get(i) else { return Ok(()) };
                                let b = storage.read(&f.path)?;
                                bytes.fetch_add(b.len(), Ordering::Relaxed);
                            }
                        })
                    })
                    .collect();
                workers.into_iter().try_for_each(|w| w.join().expect("worker panicked"))
            })?;
            let took = t.elapsed();
            let bytes = bytes.into_inner();
            if round > 0 || rounds == 1 {
                println!(
                    "{n:2} threads: {} files, {:9.1} MiB in {:9.1} ms: {:7.1} MiB/s",
                    files.len(),
                    bytes as f64 / (1 << 20) as f64,
                    ms(took),
                    bytes as f64 / (1 << 20) as f64 / took.as_secs_f64()
                );
                let stats = storage.stats()?;
                println!("            archive files opened {}, kept {}", stats.archive_opens, stats.archive_handles);
            }
        }
    }
    Ok(())
}
