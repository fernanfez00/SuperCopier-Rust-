use std::fs::{self, File, FileTimes, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq)]
pub enum Collision { Cancel, Skip, Resume, Overwrite, OverwriteIfDifferent, RenameNew, RenameOld }

#[derive(Clone, Copy, PartialEq)]
pub enum OnError { Cancel, Skip, Retry, EndOfList }

/// Estado compartido con la interfaz: pausa, cancelación y progreso.
#[derive(Default)]
pub struct Control {
    pub paused: AtomicBool,
    pub cancel: AtomicBool,
    pub total: AtomicU64,
    pub done: AtomicU64,
    pub skip: AtomicBool,
    pub limit: AtomicU64,
    pub file_total: AtomicU64,
    pub file_done: AtomicU64,
    pub files_done: AtomicU64,
    /// (origen, destino) de cada archivo.
    pub items: Mutex<Vec<(PathBuf, PathBuf)>>,
    pub current: Mutex<String>,
    pub errors: Mutex<Vec<String>>,
}

pub struct Options {
    pub control: Arc<Control>,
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
            Collision::Skip => { o.control.done.fetch_add(meta.len(), Relaxed); return Ok(false); }
            Collision::Resume => {
                if old.len() == meta.len() { o.control.done.fetch_add(meta.len(), Relaxed); return Ok(false); }
                if old.len() < meta.len() { offset = old.len(); }
            }
            Collision::Overwrite => {}
            Collision::OverwriteIfDifferent => {
                if old.len() == meta.len() && old.modified()? == meta.modified()? { o.control.done.fetch_add(meta.len(), Relaxed); return Ok(false); }
            }
            Collision::RenameNew => dst = free_name(&dst, "New"),
            Collision::RenameOld => fs::rename(&dst, free_name(&dst, "Old"))?,
        }
    }
    let mut input = File::open(&item.src)?;
    let mut output = OpenOptions::new().write(true).create(true).truncate(offset == 0).open(&dst)?;
    input.seek(SeekFrom::Start(offset))?;
    output.seek(SeekFrom::Start(offset))?;
    let mut buf = vec![0u8; 256 * 1024];
    let mut start = Instant::now();
    o.control.done.fetch_add(offset, Relaxed);
    o.control.file_done.store(offset, Relaxed);
    let mut limit = o.control.limit.load(Relaxed);
    let mut done = 0u64;
    let copied = (|| -> io::Result<()> { loop {
        let pause = Instant::now();
        while o.control.paused.load(Relaxed) && !o.control.cancel.load(Relaxed) {
            thread::sleep(Duration::from_millis(100));
        }
        start += pause.elapsed();
        if o.control.cancel.load(Relaxed) {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelado"));
        }
        if o.control.skip.load(Relaxed) {
            return Err(io::Error::new(io::ErrorKind::Other, "omitido"));
        }
        let n = input.read(&mut buf)?;
        if n == 0 { return Ok(()); }
        output.write_all(&buf[..n])?;
        o.control.done.fetch_add(n as u64, Relaxed);
        done += n as u64;
        o.control.file_done.fetch_add(n as u64, Relaxed);
        let now = o.control.limit.load(Relaxed);
        if now != limit { limit = now; done = 0; start = Instant::now(); }
        if limit > 0 {
            let wanted = Duration::from_secs_f64(done as f64 / limit as f64);
            if let Some(wait) = wanted.checked_sub(start.elapsed()) { thread::sleep(wait); }
        }
    }})();
    if let Err(err) = copied {
        // No dejar archivos a medias (salvo al reanudar).
        drop(output);
        if offset == 0 { let _ = fs::remove_file(&dst); }
        if o.control.skip.swap(false, Relaxed) {
            let rest = meta.len().saturating_sub(o.control.file_done.load(Relaxed));
            o.control.done.fetch_add(rest, Relaxed);
            return Ok(false);
        }
        return Err(err);
    }
    output.set_times(FileTimes::new().set_modified(meta.modified()?))?;
    output.sync_all()?;
    drop(output);
    fs::set_permissions(&dst, meta.permissions())?;
    if o.moving { fs::remove_file(&item.src)?; }
    Ok(true)
}

fn report(o: &Options, item: &Item, e: &io::Error) {
    let msg = format!("Error en {}: {e}", item.src.display());
    eprintln!("{msg}");
    if let Ok(mut list) = o.control.errors.lock() { list.push(msg); }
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
    let bytes: u64 = files.iter().filter_map(|f| fs::metadata(&f.src).ok()).map(|m| m.len()).sum();
    o.control.total.store(bytes, Relaxed);
    o.control.limit.store(o.limit, Relaxed);
    if let Ok(mut list) = o.control.items.lock() {
        *list = files.iter().map(|f| (f.src.clone(), f.dst.clone())).collect();
    }
    for (i, item) in files.into_iter().enumerate() {
        println!("[{}/{}] {}", i + 1, total, item.src.display());
        if let Ok(mut c) = o.control.current.lock() { *c = item.src.display().to_string(); }
        o.control.skip.store(false, Relaxed);
        o.control.file_done.store(0, Relaxed);
        o.control.file_total.store(fs::metadata(&item.src).map(|m| m.len()).unwrap_or(0), Relaxed);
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
            report(o, &item, &e);
            if o.on_error == OnError::EndOfList { later.push(item); } else { failed += 1; }
        }
        o.control.files_done.store(i as u64 + 1, Relaxed);
    }
    for item in later {
        if let Err(e) = copy_file(&item, o) {
            if o.control.cancel.load(Relaxed) { return Err(e); }
            report(o, &item, &e);
            failed += 1;
        }
    }
    if o.moving {
        // Solo borra carpetas que quedaron vacías.
        for dir in dirs.iter().rev() { let _ = fs::remove_dir(dir); }
    }
    Ok(failed)
}
