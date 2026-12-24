//! Writes every file below a folder of an installation to an output directory.
//!
//! cargo run --release --example extract -- <installation root> <folder> <output dir>
use casc_reader::Storage;
use std::path::PathBuf;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let root = PathBuf::from(args.next().ok_or("installation root")?);
    let folder = args.next().ok_or("folder")?;
    let out = PathBuf::from(args.next().ok_or("output directory")?);
    let storage = Storage::open(&root)?;
    let mut written = 0;
    for file in storage.list(&folder)?.iter().filter(|f| f.available) {
        let relative = file.path.replace(['\\', ':'], "/");
        let target = out.join(&relative);
        if relative.split('/').any(|part| part == "..") || !target.starts_with(&out) {
            return Err(format!("unsafe path {relative}").into());
        }
        std::fs::create_dir_all(target.parent().ok_or("parent")?)?;
        std::fs::write(target, storage.read(&file.path)?)?;
        written += 1;
    }
    println!("{written} files");
    Ok(())
}
