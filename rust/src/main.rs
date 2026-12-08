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

fn ask(question: &str) -> String {
    println!("{question}");
    let mut line = String::new();
    // Sin entrada (EOF) no se puede continuar.
    if std::io::stdin().read_line(&mut line).unwrap_or(0) == 0 { exit(1); }
    line.trim().trim_matches('"').to_string()
}

/// Modo con preguntas, para abrir el programa con doble clic.
fn interactive() {
    println!("SuperCopier2 (Rust)\n");
    loop {
        let moving = match ask("1 = Copiar, 2 = Mover, 0 = Salir").as_str() {
            "1" => false,
            "2" => true,
            "0" => return,
            _ => continue,
        };
        let source = PathBuf::from(ask("Arrastra aquí el archivo o carpeta de origen y pulsa Enter:"));
        let dest = PathBuf::from(ask("Arrastra aquí la carpeta de destino y pulsa Enter:"));
        let collision = match ask("Si ya existe: 1 = Omitir, 2 = Sobrescribir, 3 = Reanudar, 4 = Si es distinto, 5 = Renombrar nuevo, 6 = Renombrar viejo").as_str() {
            "2" => Collision::Overwrite,
            "3" => Collision::Resume,
            "4" => Collision::OverwriteIfDifferent,
            "5" => Collision::RenameNew,
            "6" => Collision::RenameOld,
            _ => Collision::Skip,
        };
        let o = Options { control: Default::default(), moving, collision, on_error: OnError::Skip, limit: 0 };
        match run(&[source], &dest, &o) {
            Ok(0) => println!("Terminado.\n"),
            Ok(n) => println!("Terminado con {n} error(es).\n"),
            Err(e) => println!("Error: {e}\n"),
        }
    }
}

fn main() {
    if std::env::args_os().len() == 1 {
        interactive();
        return;
    }
    let mut args = std::env::args_os().skip(1);
    let moving = match args.next().as_ref().and_then(|a| a.to_str()) {
        Some("copy") => false,
        Some("move") => true,
        _ => usage(),
    };
    let mut o = Options { control: Default::default(), moving, collision: Collision::Skip, on_error: OnError::Skip, limit: 0 };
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
