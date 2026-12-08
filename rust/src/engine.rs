use std::fs::{self, File, FileTimes, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq)]
pub enum Collision { Cancel, Skip, Resume, Overwrite, OverwriteIfDifferent, RenameNew, RenameOld }

#[derive(Clone, Copy, PartialEq)]
pub enum OnError { Cancel, Skip, Retry, EndOfList }

pub struct Options {
    pub moving: bool,
    pub collision: Collision,
    pub on_error: OnError,
    /// Bytes por segundo; 0 = sin límite.
    pub limit: u64,
}

struct Item { src: PathBuf, dst: PathBuf }

fn invalid(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, msg)
}

/// Patrón original: <name>_New<#>.<ext>
fn free_name(path: &Path, tag: &str) -> PathBuf {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    let ext = path.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    let mut n = 1u32;
    loop {
        let candidate = path.with_file_name(format!("{stem}_{tag}{n}{ext}"));
        if !candidate.exists() { return candidate; }
        n += 1;
    }
}

fn scan(src: &Path, dst: &Path, files: &mut Vec<Item>, dirs: &mut Vec<PathBuf>) -> io::Result<()> {
    let meta = fs::symlink_metadata(src)?;
    if meta.file_type().is_symlink() {
        eprintln!("Enlace omitido: {}", src.display());
    } else if meta.is_dir() {
        fs::create_dir_all(dst)?;
        dirs.push(src.to_path_buf());
        for entry in fs::read_dir(src)? {
            let entry = entry?;
            scan(&entry.path(), &dst.join(entry.file_name()), files, dirs)?;
        }
    } else {
        files.push(Item { src: src.to_path_buf(), dst: dst.to_path_buf() });
    }
    Ok(())
}

/// Devuelve false si el archivo se omitió.
fn copy_file(item: &Item, o: &Options) -> io::Result<bool> {
    let meta = fs::metadata(&item.src)?;
    let mut dst = item.dst.clone();
    let mut offset = 0;
    if let Ok(old) = fs::metadata(&dst) {
        if fs::canonicalize(&item.src)? == fs::canonicalize(&dst)? && o.collision != Collision::RenameNew {
            return Err(invalid("origen y destino son el mismo archivo"));
        }
        match o.collision {
            Collision::Cancel => return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelado por colisión")),
            Collision::Skip => return Ok(false),
            Collision::Resume => {
                if old.len() == meta.len() { return Ok(false); }
                if old.len() < meta.len() { offset = old.len(); }
            }
            Collision::Overwrite => {}
            Collision::OverwriteIfDifferent => {
                if old.len() == meta.len() && old.modified()? == meta.modified()? { return Ok(false); }
            }
            Collision::RenameNew => dst = free_name(&dst, "New"),
            Collision::RenameOld => fs::rename(&dst, free_name(&dst, "Old"))?,
        }
    }
    let mut input = File::open(&item.src)?;
    let mut output = OpenOptions::new().write(true).create(true).truncate(offset == 0).open(&dst)?;
    input.seek(SeekFrom::Start(offset))?;
    output.seek(SeekFrom::Start(offset))?;
    let mut buf = vec![0u8; if o.limit > 0 { 64 * 1024 } else { 1024 * 1024 }];
    let start = Instant::now();
    let mut done = 0u64;
    loop {
        let n = input.read(&mut buf)?;
        if n == 0 { break; }
        output.write_all(&buf[..n])?;
        done += n as u64;
        if o.limit > 0 {
            let wanted = Duration::from_secs_f64(done as f64 / o.limit as f64);
            if let Some(wait) = wanted.checked_sub(start.elapsed()) { thread::sleep(wait); }
        }
    }
    output.set_times(FileTimes::new().set_modified(meta.modified()?))?;
    output.sync_all()?;
    drop(output);
    fs::set_permissions(&dst, meta.permissions())?;
    if o.moving { fs::remove_file(&item.src)?; }
    Ok(true)
}

/// Devuelve la cantidad de archivos fallidos.
pub fn run(sources: &[PathBuf], dest: &Path, o: &Options) -> io::Result<usize> {
    fs::create_dir_all(dest)?;
    let root = fs::canonicalize(dest)?;
    let mut files = Vec::new();
    let mut dirs = Vec::new();
    for src in sources {
        let full = fs::canonicalize(src)?;
        if full.is_dir() && root.starts_with(&full) {
            return Err(invalid("el destino está dentro del origen"));
        }
        let name = full.file_name().ok_or_else(|| invalid("origen sin nombre"))?;
        scan(src, &dest.join(name), &mut files, &mut dirs)?;
    }
    let mut failed = 0;
    let mut later = Vec::new();
    let total = files.len();
    for (i, item) in files.into_iter().enumerate() {
        println!("[{}/{}] {}", i + 1, total, item.src.display());
        let mut result = copy_file(&item, o);
        if o.on_error == OnError::Retry {
            for _ in 0..3 {
                if result.is_ok() { break; }
                thread::sleep(Duration::from_secs(1));
                result = copy_file(&item, o);
            }
        }
        if let Err(e) = result {
            if e.kind() == io::ErrorKind::Interrupted || o.on_error == OnError::Cancel { return Err(e); }
            eprintln!("Error en {}: {e}", item.src.display());
            if o.on_error == OnError::EndOfList { later.push(item); } else { failed += 1; }
        }
    }
    for item in later {
        if let Err(e) = copy_file(&item, o) {
            eprintln!("Error en {}: {e}", item.src.display());
            failed += 1;
        }
    }
    if o.moving {
        // Solo borra carpetas que quedaron vacías.
        for dir in dirs.iter().rev() { let _ = fs::remove_dir(dir); }
    }
    Ok(failed)
}
