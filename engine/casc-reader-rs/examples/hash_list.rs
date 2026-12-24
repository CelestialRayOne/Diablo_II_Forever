//! Reads every file below a folder on several threads and prints one line per file, sorted by path:
//! `sha256 size content-key available path` (the reference format of the installation tests), then
//! `# entries N` for the number of files in the whole namespace. A file that cannot be read gets
//! `error:<message>` in place of its SHA-256. Two lists of the same installation compare with `cmp`.
//!
//! cargo run --release --example hash_list -- <installation root> [folder] [threads] > list.txt
use casc_reader::{Limits, Options, Storage};
use sha2::{Digest, Sha256};
use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

fn hex(b: &[u8]) -> String {
    b.iter().fold(String::with_capacity(b.len() * 2), |mut s, x| {
        let _ = write!(s, "{x:02x}");
        s
    })
}

fn main() -> Result<(), casc_reader::Error> {
    let mut args = std::env::args().skip(1);
    let root = PathBuf::from(args.next().expect("installation root"));
    let folder = args.next().unwrap_or_default();
    let threads: usize = args.next().map_or(8, |s| s.parse().expect("thread count"));
    let limits = Limits { output: 2 << 30, encoded_span: 2 << 30, ..Limits::default() };
    let storage = Storage::open_with(&root, Options { limits, ..Options::default() })?;
    let all = storage.list("")?.len();
    let files = storage.list(&folder)?;
    let lines: Vec<Mutex<String>> = files.iter().map(|_| Mutex::new(String::new())).collect();
    let next = AtomicUsize::new(0);
    let failed = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..threads.max(1) {
            scope.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(f) = files.get(i) else { return };
                    let sum = match storage.read(&f.path) {
                        Ok(b) if b.len() as u64 == f.size => hex(&Sha256::digest(&b)),
                        Ok(b) => {
                            failed.fetch_add(1, Ordering::Relaxed);
                            format!("error:size-{}", b.len())
                        }
                        Err(e) => {
                            failed.fetch_add(1, Ordering::Relaxed);
                            format!("error:{}", e.to_string().replace(' ', "_"))
                        }
                    };
                    let line = format!("{sum} {} {} {} {}", f.size, hex(&f.content_key), u8::from(f.available), f.path);
                    *lines[i].lock().expect("line lock") = line;
                }
            });
        }
    });
    let mut out: Vec<String> = lines.into_iter().map(|l| l.into_inner().expect("line lock")).collect();
    out.sort_by(|a, b| a.splitn(5, ' ').nth(4).cmp(&b.splitn(5, ' ').nth(4)));
    for line in &out {
        println!("{line}");
    }
    println!("# entries {all}");
    eprintln!("{} files below {folder:?}, {} not read", files.len(), failed.into_inner());
    Ok(())
}
