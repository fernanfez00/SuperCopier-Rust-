mod engine;

use engine::{run, Collision, OnError, Options};
use std::path::PathBuf;
use std::process::exit;

const HELP: &str = "uso: supercopier2-rs copy|move [opciones] ORIGEN... CARPETA_DESTINO
  --collision=skip|cancel|resume|overwrite|different|rename-new|rename-old
  --on-error=skip|cancel|retry|end
  --limit=KB_POR_SEGUNDO";

fn usage() -> ! {
    eprintln!("{HELP}");
    exit(2)
}

fn main() {
    let mut args = std::env::args_os().skip(1);
    let moving = match args.next().as_ref().and_then(|a| a.to_str()) {
        Some("copy") => false,
        Some("move") => true,
        _ => usage(),
    };
    let mut o = Options { moving, collision: Collision::Skip, on_error: OnError::Skip, limit: 0 };
    let mut paths: Vec<PathBuf> = Vec::new();
    for arg in args {
        match arg.to_str() {
            Some(s) if s.starts_with("--") => match s.split_once('=') {
                Some(("--collision", v)) => o.collision = match v {
                    "skip" => Collision::Skip,
                    "cancel" => Collision::Cancel,
                    "resume" => Collision::Resume,
                    "overwrite" => Collision::Overwrite,
                    "different" => Collision::OverwriteIfDifferent,
                    "rename-new" => Collision::RenameNew,
                    "rename-old" => Collision::RenameOld,
                    _ => usage(),
                },
                Some(("--on-error", v)) => o.on_error = match v {
                    "skip" => OnError::Skip,
                    "cancel" => OnError::Cancel,
                    "retry" => OnError::Retry,
                    "end" => OnError::EndOfList,
                    _ => usage(),
                },
                Some(("--limit", v)) => o.limit = v.parse::<u64>().unwrap_or_else(|_| usage()).saturating_mul(1024),
                _ => usage(),
            },
            _ => paths.push(PathBuf::from(arg)),
        }
    }
    if paths.len() < 2 { usage(); }
    let dest = paths.pop().unwrap_or_else(|| usage());
    match run(&paths, &dest, &o) {
        Ok(0) => {}
        Ok(n) => { eprintln!("{n} archivo(s) con error"); exit(1) }
        Err(e) => { eprintln!("{e}"); exit(1) }
    }
}
