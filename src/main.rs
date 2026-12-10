//! Interfaz de línea de comandos de SuperCopier2 (port a Rust).
//!
//! La interfaz gráfica original (formularios Delphi, bandeja del sistema, extensión
//! de shell y API entre procesos) no forma parte de este port: ver el README.

use std::fs::File;
use std::io::{self, BufReader, BufWriter, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use supercopier::common::*;
use supercopier::config::Config;
use supercopier::copier::*;
use supercopier::fsops;
use supercopier::lists::*;
use supercopier::loc::Localization;

const HELP: &str = "\
SuperCopier2 (Rust) - copia o mueve ficheros con reanudación y límite de velocidad

USO:
  supercopier [OPCIONES] <ORIGEN>... <DESTINO>
  supercopier [OPCIONES] --load-list <FICHERO.scl>

OPCIONES:
  -m, --move                 Mover en vez de copiar (borra el origen al terminar cada fichero)
      --on-collision <A>     ask | skip | overwrite | resume | if-different |
                             rename-new | rename-old | cancel   (por defecto: ask si hay terminal, si no skip)
      --on-error <A>         ask | skip | retry | cancel | end-of-list (por defecto: ask si hay terminal, si no skip)
      --throttle <KB/S>      Limita la velocidad (KB por segundo)
      --buffer <KB>          Tamaño del bloque de copia en KB
      --attributes           Copiar atributos
      --security             Copiar la seguridad NTFS (propietario/permisos) [solo Windows]
      --resume-no-age        Al reanudar, no comprobar la fecha del fichero
      --keep-unfinished      No borrar las copias incompletas
      --save-list <FICHERO>  Solo construir la lista de copia y guardarla (no copia nada)
      --load-list <FICHERO>  Cargar una lista de copia guardada y ejecutarla
      --config <FICHERO.ini> Fichero de configuración (por defecto: supercopier.ini junto al ejecutable)
      --lang <FICHERO.lng>   Fichero de idioma del SuperCopier2 original
      --write-default-config Escribe la configuración por defecto en --config y sale
  -q, --quiet                Sin barra de progreso
  -h, --help                 Esta ayuda
  -V, --version              Versión
";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Ask<T: Copy + PartialEq> {
    Prompt,
    Fixed(T),
}

struct Cli {
    sources: Vec<PathBuf>,
    dest: Option<PathBuf>,
    is_move: bool,
    collision: Option<String>,
    error: Option<String>,
    throttle: Option<i32>,
    buffer_kb: Option<i32>,
    attributes: bool,
    security: bool,
    resume_no_age: bool,
    keep_unfinished: bool,
    save_list: Option<PathBuf>,
    load_list: Option<PathBuf>,
    config: Option<PathBuf>,
    lang: Option<PathBuf>,
    write_default_config: bool,
    quiet: bool,
}

fn parse_args(args: Vec<String>) -> Result<Option<Cli>, String> {
    let mut cli = Cli {
        sources: vec![],
        dest: None,
        is_move: false,
        collision: None,
        error: None,
        throttle: None,
        buffer_kb: None,
        attributes: false,
        security: false,
        resume_no_age: false,
        keep_unfinished: false,
        save_list: None,
        load_list: None,
        config: None,
        lang: None,
        write_default_config: false,
        quiet: false,
    };
    let mut positional: Vec<String> = vec![];
    let mut it = args.into_iter();
    fn val(it: &mut std::vec::IntoIter<String>, name: &str) -> Result<String, String> {
        it.next().ok_or_else(|| format!("falta el valor de {name}"))
    }
    while let Some(a) = it.next() {
        match a.as_str() {
            "-h" | "--help" => {
                print!("{HELP}");
                return Ok(None);
            }
            "-V" | "--version" => {
                println!("supercopier {}", env!("CARGO_PKG_VERSION"));
                return Ok(None);
            }
            "-m" | "--move" => cli.is_move = true,
            "-q" | "--quiet" => cli.quiet = true,
            "--attributes" => cli.attributes = true,
            "--security" => cli.security = true,
            "--resume-no-age" => cli.resume_no_age = true,
            "--keep-unfinished" => cli.keep_unfinished = true,
            "--write-default-config" => cli.write_default_config = true,
            "--on-collision" => cli.collision = Some(val(&mut it, &a)?),
            "--on-error" => cli.error = Some(val(&mut it, &a)?),
            "--throttle" => {
                let v = val(&mut it, &a)?;
                cli.throttle = Some(
                    v.parse()
                        .map_err(|_| format!("valor no válido para --throttle: {v}"))?,
                );
            }
            "--buffer" => {
                let v = val(&mut it, &a)?;
                cli.buffer_kb = Some(
                    v.parse()
                        .map_err(|_| format!("valor no válido para --buffer: {v}"))?,
                );
            }
            "--save-list" => cli.save_list = Some(val(&mut it, &a)?.into()),
            "--load-list" => cli.load_list = Some(val(&mut it, &a)?.into()),
            "--config" => cli.config = Some(val(&mut it, &a)?.into()),
            "--lang" => cli.lang = Some(val(&mut it, &a)?.into()),
            "--" => positional.extend(it.by_ref()),
            s if s.starts_with('-') && s.len() > 1 => {
                return Err(format!("opción desconocida: {s}"))
            }
            _ => positional.push(a),
        }
    }
    if cli.write_default_config {
        return Ok(Some(cli));
    }
    if cli.load_list.is_some() {
        // con lista cargada, el único posicional posible sería el destino (no se usa)
        if !positional.is_empty() {
            return Err("con --load-list no se indican origen/destino".into());
        }
    } else {
        if positional.len() < 2 {
            return Err("hay que indicar al menos un ORIGEN y un DESTINO (use --help)".into());
        }
        let dest = positional.pop().unwrap();
        cli.dest = Some(dest.into());
        cli.sources = positional.into_iter().map(PathBuf::from).collect();
    }
    Ok(Some(cli))
}

fn parse_collision(s: &str) -> Result<Ask<CollisionAction>, String> {
    Ok(match s {
        "ask" => Ask::Prompt,
        "skip" => Ask::Fixed(CollisionAction::Skip),
        "overwrite" => Ask::Fixed(CollisionAction::Overwrite),
        "resume" => Ask::Fixed(CollisionAction::Resume),
        "if-different" => Ask::Fixed(CollisionAction::OverwriteIfDifferent),
        "rename-new" => Ask::Fixed(CollisionAction::RenameNew),
        "rename-old" => Ask::Fixed(CollisionAction::RenameOld),
        "cancel" => Ask::Fixed(CollisionAction::Cancel),
        _ => return Err(format!("valor no válido para --on-collision: {s}")),
    })
}

fn parse_error(s: &str) -> Result<Ask<CopyErrorAction>, String> {
    Ok(match s {
        "ask" => Ask::Prompt,
        "skip" => Ask::Fixed(CopyErrorAction::Skip),
        "retry" => Ask::Fixed(CopyErrorAction::Retry),
        "cancel" => Ask::Fixed(CopyErrorAction::Cancel),
        "end-of-list" => Ask::Fixed(CopyErrorAction::EndOfList),
        _ => return Err(format!("valor no válido para --on-error: {s}")),
    })
}

fn collision_from_config(a: CollisionAction, tty: bool) -> Ask<CollisionAction> {
    match a {
        CollisionAction::None => {
            if tty {
                Ask::Prompt
            } else {
                Ask::Fixed(CollisionAction::Skip)
            }
        }
        x => Ask::Fixed(x),
    }
}

fn error_from_config(a: CopyErrorAction, tty: bool) -> Ask<CopyErrorAction> {
    match a {
        CopyErrorAction::None => {
            if tty {
                Ask::Prompt
            } else {
                Ask::Fixed(CopyErrorAction::Skip)
            }
        }
        x => Ask::Fixed(x),
    }
}

// ----------------------------------------------------------------- eventos

struct CliEvents {
    collision: Ask<CollisionAction>,
    error: Ask<CopyErrorAction>,
    quiet: bool,
    units: UnitNames,
    unit: SizeUnit,
    errors: u32,
    line_active: bool,
    last_draw: Instant,
    speed_t0: Instant,
    speed_b0: i64,
    speed: f64,
}

impl CliEvents {
    fn new(
        collision: Ask<CollisionAction>,
        error: Ask<CopyErrorAction>,
        quiet: bool,
        units: UnitNames,
        unit: SizeUnit,
    ) -> Self {
        CliEvents {
            collision,
            error,
            quiet,
            units,
            unit,
            errors: 0,
            line_active: false,
            last_draw: Instant::now() - Duration::from_secs(1),
            speed_t0: Instant::now(),
            speed_b0: 0,
            speed: 0.0,
        }
    }

    fn end_line(&mut self) {
        if self.line_active {
            eprintln!();
            self.line_active = false;
        }
    }

    fn ask(&mut self, prompt: &str) -> String {
        self.end_line();
        eprint!("{prompt} ");
        let _ = io::stderr().flush();
        let mut s = String::new();
        if io::stdin().read_line(&mut s).unwrap_or(0) == 0 {
            return String::new(); // EOF
        }
        s.trim().to_string()
    }
}

impl CopyEvents for CliEvents {
    fn on_file_collision(&mut self, info: &CollisionInfo) -> CollisionDecision {
        if let Ask::Fixed(a) = self.collision {
            return CollisionDecision::new(a);
        }
        let units = self.units.clone();
        let unit = self.unit;
        eprintln!("\nYa existe: {}", info.dest.display());
        eprintln!(
            "  origen: {}   destino: {}",
            size_to_string(info.src_size, unit, &units),
            size_to_string(info.dest_size, unit, &units)
        );
        let ans = self.ask(
            "[s]altar [o]sobrescribir [r]eanudar [d]iferentes [n]uevo-nombre [e]xistente-renombrar [c]ancelar (MAYÚSCULA = para todos):",
        );
        let c = ans.chars().next().unwrap_or('c');
        let remember = c.is_ascii_uppercase();
        let a = match c.to_ascii_lowercase() {
            's' => CollisionAction::Skip,
            'o' => CollisionAction::Overwrite,
            'r' => CollisionAction::Resume,
            'd' => CollisionAction::OverwriteIfDifferent,
            'n' => CollisionAction::RenameNew,
            'e' => CollisionAction::RenameOld,
            _ => CollisionAction::Cancel,
        };
        if remember {
            self.collision = Ask::Fixed(a);
        }
        CollisionDecision::new(a)
    }

    fn on_disk_space_warning(&mut self, volumes: &[DiskSpaceWarningVolume]) -> bool {
        self.end_line();
        for v in volumes {
            eprintln!(
                "Aviso: falta espacio en {} ({} libres, faltan {})",
                v.volume,
                size_to_string(v.free_size, self.unit, &self.units),
                size_to_string(v.lack_size, self.unit, &self.units)
            );
        }
        let ans = self.ask("¿Continuar de todos modos? [s/N]:");
        matches!(ans.chars().next(), Some('s' | 'S' | 'y' | 'Y'))
    }

    fn on_copy_error(&mut self, info: &CopyErrorInfo) -> CopyErrorAction {
        self.errors += 1;
        self.end_line();
        eprintln!("Error al copiar {}: {}", info.src.display(), info.text);
        if let Ask::Fixed(a) = self.error {
            return a;
        }
        let ans =
            self.ask("[s]altar [r]eintentar [f]inal-de-lista [c]ancelar (MAYÚSCULA = para todos):");
        let c = ans.chars().next().unwrap_or('c');
        let a = match c.to_ascii_lowercase() {
            's' => CopyErrorAction::Skip,
            'r' => CopyErrorAction::Retry,
            'f' => CopyErrorAction::EndOfList,
            _ => CopyErrorAction::Cancel,
        };
        if c.is_ascii_uppercase() {
            self.error = Ask::Fixed(a);
        }
        a
    }

    fn on_generic_error(&mut self, action: &str, target: &Path, error: &str) {
        self.errors += 1;
        self.end_line();
        eprintln!("Error ({action}) {}: {error}", target.display());
    }

    fn on_recurse_progress(&mut self, dir: &Path) -> bool {
        if !self.quiet && self.last_draw.elapsed() > Duration::from_millis(100) {
            let mut s = dir.display().to_string();
            if s.chars().count() > 70 {
                s = format!(
                    "...{}",
                    s.chars().skip(s.chars().count() - 67).collect::<String>()
                );
            }
            eprint!("\rListando {s:<72}");
            self.line_active = true;
            self.last_draw = Instant::now();
        }
        true
    }

    fn on_file_start(&mut self, _src: &Path, _dest: &Path, _size: i64, _i: u32, _n: u32) {
        self.speed_t0 = Instant::now();
    }

    fn on_copy_progress(&mut self, p: &Progress<'_>) -> bool {
        if self.quiet || self.last_draw.elapsed() < Duration::from_millis(100) {
            return true;
        }
        self.last_draw = Instant::now();

        // velocidad media sobre ~2 s
        let dt = self.speed_t0.elapsed().as_secs_f64();
        if dt >= 2.0 {
            self.speed_t0 = Instant::now();
            self.speed_b0 = p.total_copied;
        } else if dt > 0.2 {
            self.speed = (p.total_copied - self.speed_b0) as f64 / dt;
        }

        let done = p.total_copied + p.total_skipped;
        let pct = if p.total_size > 0 {
            (done as f64 * 100.0 / p.total_size as f64).min(100.0)
        } else {
            100.0
        };
        let name = p
            .src
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let mut name = name;
        if name.chars().count() > 32 {
            name = format!("{}...", name.chars().take(29).collect::<String>());
        }
        eprint!(
            "\r[{:>5.1}%] {}/{} {}/s {:<36}",
            pct,
            (p.files_done + 1).min(p.files_total),
            p.files_total,
            size_to_string(self.speed as i64, SizeUnit::Auto, &self.units),
            name
        );
        self.line_active = true;
        true
    }
}

// ----------------------------------------------------------------- Ctrl+C

static CANCEL: OnceLock<Arc<AtomicBool>> = OnceLock::new();

#[cfg(windows)]
fn install_ctrl_c(flag: Arc<AtomicBool>) {
    use std::sync::atomic::Ordering;
    use windows_sys::Win32::System::Console::SetConsoleCtrlHandler;
    unsafe extern "system" fn handler(_ctrl_type: u32) -> i32 {
        if let Some(f) = CANCEL.get() {
            f.store(true, Ordering::Relaxed);
        }
        1 // manejado: no terminar el proceso, el bucle de copia se cancela solo
    }
    let _ = CANCEL.set(flag);
    // SAFETY: el manejador solo toca un AtomicBool estático.
    unsafe {
        SetConsoleCtrlHandler(Some(handler), 1);
    }
}

#[cfg(not(windows))]
fn install_ctrl_c(flag: Arc<AtomicBool>) {
    let _ = CANCEL.set(flag);
}

// --------------------------------------------------------------------- main

fn default_config_path() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("supercopier.ini")))
        .unwrap_or_else(|| PathBuf::from("supercopier.ini"))
}

fn run() -> Result<ExitCode, String> {
    let cli = match parse_args(std::env::args().skip(1).collect())? {
        Some(c) => c,
        None => return Ok(ExitCode::SUCCESS),
    };

    let cfg_path = cli.config.clone().unwrap_or_else(default_config_path);
    if cli.write_default_config {
        Config::default()
            .save(&cfg_path)
            .map_err(|e| format!("{}: {e}", cfg_path.display()))?;
        println!(
            "Configuración por defecto escrita en {}",
            cfg_path.display()
        );
        return Ok(ExitCode::SUCCESS);
    }
    let mut cfg = Config::load(&cfg_path).map_err(|e| format!("{}: {e}", cfg_path.display()))?;

    // opciones de línea de órdenes sobre la configuración
    if let Some(t) = cli.throttle {
        cfg.throttle_enabled = t > 0;
        cfg.throttle_speed_limit = t.max(1);
    }
    if let Some(b) = cli.buffer_kb {
        cfg.copy_buffer_size = b.max(1).saturating_mul(1024);
    }
    if cli.attributes {
        cfg.save_attributes_on_copy = true;
        cfg.save_attributes_on_move = true;
    }
    if cli.security {
        cfg.save_security_on_copy = true;
        cfg.save_security_on_move = true;
    }
    if cli.resume_no_age {
        cfg.copy_resume_no_age_verification = true;
    }
    if cli.keep_unfinished {
        cfg.delete_unfinished_copies = false;
    }

    // idioma
    let lang_path = cli.lang.clone().or_else(|| {
        if cfg.language.is_empty() {
            None
        } else {
            Some(PathBuf::from(&cfg.language))
        }
    });
    let loc = match &lang_path {
        Some(p) => Localization::load_file(p).map_err(|e| format!("{}: {e}", p.display()))?,
        None => Localization::default(),
    };

    let tty = io::stdin().is_terminal();
    let collision = match &cli.collision {
        Some(s) => parse_collision(s)?,
        None => collision_from_config(cfg.collision_action, tty),
    };
    let error = match &cli.error {
        Some(s) => parse_error(s)?,
        None => error_from_config(cfg.copy_error_action, tty),
    };

    // Privilegio para copiar la seguridad completa y prioridad del proceso
    if cfg.save_security_on_copy || cfg.save_security_on_move {
        let _ = fsops::enable_privilege("SeSecurityPrivilege");
    }
    let _ = fsops::set_process_priority(cfg.priority);

    let events = CliEvents::new(collision, error, cli.quiet, loc.unit_names(), cfg.size_unit);
    let mut copier = Copier::new(events);
    cfg.apply_to(&mut copier, cli.is_move);
    copier.action_names = loc.action_names();
    install_ctrl_c(copier.cancel_handle());

    // construir o cargar la lista
    if let Some(list) = &cli.load_list {
        let f = File::open(list).map_err(|e| format!("{}: {e}", list.display()))?;
        copier
            .load_from_stream(&mut BufReader::new(f))
            .map_err(|e| format!("{}: {e}", list.display()))?;
    } else {
        let dest = cli.dest.clone().unwrap();
        let mut base = BaseList::new();
        for s in &cli.sources {
            if !s.exists() {
                return Err(format!("no existe el origen: {}", s.display()));
            }
            base.push(BaseItem::from_path(s));
        }
        if !copier.add_base_list(base, &dest) {
            return Err("listado cancelado".into());
        }
        if !copier.verify_free_space() {
            return Err("cancelado por falta de espacio en disco".into());
        }
    }
    copier.events.end_line();

    if let Some(out) = &cli.save_list {
        let f = File::create(out).map_err(|e| format!("{}: {e}", out.display()))?;
        let mut w = BufWriter::new(f);
        copier
            .save_to_stream(&mut w)
            .and_then(|_| w.flush())
            .map_err(|e| format!("{}: {e}", out.display()))?;
        println!(
            "Lista guardada en {} ({} ficheros)",
            out.display(),
            copier.file_list.len()
        );
        return Ok(ExitCode::SUCCESS);
    }

    if copier.file_list.is_empty() && copier.dir_list.is_empty() {
        println!("Nada que copiar.");
        return Ok(ExitCode::SUCCESS);
    }

    let total = copier.file_list.total_size;
    let t0 = Instant::now();
    let summary = copier.run();
    copier.events.end_line();

    let secs = t0.elapsed().as_secs_f64().max(0.001);
    let units = loc.unit_names();
    println!(
        "{} {} fichero(s), {} copiados, {} omitidos, de {} en {:.1} s ({}/s){}",
        if cli.is_move { "Movidos:" } else { "Copiados:" },
        summary.copied_count,
        size_to_string(summary.copied_size, cfg.size_unit, &units),
        size_to_string(summary.skipped_size, cfg.size_unit, &units),
        size_to_string(total, cfg.size_unit, &units),
        secs,
        size_to_string(
            (summary.copied_size as f64 / secs) as i64,
            SizeUnit::Auto,
            &units
        ),
        if summary.cancelled {
            " [CANCELADO]"
        } else {
            ""
        }
    );

    Ok(if summary.cancelled || copier.events.errors > 0 {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    })
}

fn main() -> ExitCode {
    match run() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("supercopier: {e}");
            ExitCode::from(2)
        }
    }
}
