//! Funciones portadas de las unidades Pascal de SuperCopier2.
use std::path::{Path, PathBuf};

/// SCCommon.PatternRename: <full>, <name>, <ext> y <#>, <##>... (número).
pub fn pattern_rename(path: &Path, pattern: &str) -> PathBuf {
    let text = |v: Option<&std::ffi::OsStr>| v.unwrap_or_default().to_string_lossy().into_owned();
    let (full, name, ext) = (text(path.file_name()), text(path.file_stem()), text(path.extension()));
    let render = |n: u32| {
        let mut out = String::new();
        let mut rest = pattern;
        while let Some(open) = rest.find('<') {
            let Some(len) = rest[open..].find('>') else { break };
            out.push_str(&rest[..open]);
            let tag = &rest[open + 1..open + len];
            match tag {
                "full" => out.push_str(&full),
                "name" => out.push_str(&name),
                "ext" => out.push_str(&ext),
                t if !t.is_empty() && t.chars().all(|c| c == '#') => {
                    out.push_str(&format!("{n:0width$}", width = t.len()));
                }
                _ => {}
            }
            rest = &rest[open + len + 1..];
        }
        out.push_str(rest);
        if ext.is_empty() { out = out.trim_end_matches('.').to_string(); }
        out
    };
    let numbered = pattern.contains("<#");
    let mut n = 1;
    loop {
        let mut file = render(n);
        // Sin número en el patrón, o nombre vacío: evita repetir el mismo.
        if file.is_empty() || (!numbered && n > 1) { file = format!("{n}_{full}"); }
        let candidate = path.with_file_name(file);
        if !candidate.exists() { return candidate; }
        n += 1;
    }
}

/// SCConfig: opciones guardadas entre sesiones.
pub struct Config {
    pub rename_new: String,
    pub destination: String,
    pub moving: bool,
    pub speed_limit: u64,
    pub expanded: bool,
    pub collision: u8,
    pub on_error: u8,
}

fn config_file() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("APPDATA")?).join("SuperCopier2").join("config.ini"))
}

impl Config {
    pub fn load() -> Self {
        let mut c = Config {
            rename_new: "<name>_New<#>.<ext>".to_string(),
            destination: String::new(),
            moving: false,
            speed_limit: 0,
            expanded: true,
            collision: 0,
            on_error: 0,
        };
        let data = config_file().and_then(|f| std::fs::read_to_string(f).ok()).unwrap_or_default();
        for line in data.lines() {
            match line.split_once('=') {
                Some(("RenameNewPattern", v)) => c.rename_new = v.to_string(),
                Some(("Destination", v)) => c.destination = v.to_string(),
                Some(("Move", v)) => c.moving = v == "true",
                Some(("SpeedLimit", v)) => c.speed_limit = v.parse().unwrap_or(0),
                Some(("Expanded", v)) => c.expanded = v == "true",
                Some(("Collision", v)) => c.collision = v.parse().unwrap_or(0),
                Some(("OnError", v)) => c.on_error = v.parse().unwrap_or(0),
                _ => {}
            }
        }
        c
    }

    pub fn save(&self) -> std::io::Result<()> {
        let Some(file) = config_file() else { return Ok(()) };
        if let Some(dir) = file.parent() { std::fs::create_dir_all(dir)?; }
        std::fs::write(file, format!(
            "RenameNewPattern={}\nDestination={}\nMove={}\nSpeedLimit={}\nExpanded={}\nCollision={}\nOnError={}\n",
            self.rename_new, self.destination, self.moving, self.speed_limit, self.expanded, self.collision, self.on_error
        ))
    }
}

/// SCWin32 / SCDiskSpaceForm: espacio libre en el destino.
pub fn free_space(dir: &Path) -> Option<u64> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        #[link(name = "kernel32")]
        extern "system" {
            fn GetDiskFreeSpaceExW(p: *const u16, free: *mut u64, total: *mut u64, all: *mut u64) -> i32;
        }
        let wide: Vec<u16> = dir.as_os_str().encode_wide().chain(Some(0)).collect();
        let (mut free, mut total, mut all) = (0u64, 0u64, 0u64);
        // SAFETY: cadena terminada en cero y punteros a variables válidas.
        let ok = unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut free, &mut total, &mut all) };
        (ok != 0).then_some(free)
    }
    #[cfg(not(windows))]
    {
        let _ = dir;
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rename_pattern() {
        let out = pattern_rename(Path::new("no_existe/foto.jpg"), "<name>_New<##>.<ext>");
        assert_eq!(out.file_name().unwrap(), "foto_New01.jpg");
    }
}
