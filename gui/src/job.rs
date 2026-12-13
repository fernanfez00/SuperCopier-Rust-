//! Trabajos de copia: cada uno corre en su propio hilo con el motor `supercopier`
//! y comparte su estado con la interfaz mediante `Arc<Shared>`.

use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use supercopier::common::*;
use supercopier::config::Config;
use supercopier::copier::*;
use supercopier::fsops;
use supercopier::lists::{BaseItem, BaseList};
use supercopier::usb::UsbMode;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Queued,
    Listing,
    Copying,
    Finished,
    Cancelled,
}

#[derive(Clone, Debug)]
pub struct JobSpec {
    pub sources: Vec<PathBuf>,
    pub dest: PathBuf,
    pub is_move: bool,
    /// Lista de copia `.scl` a cargar en lugar de `sources`.
    pub list_file: Option<PathBuf>,
}

impl JobSpec {
    pub fn title(&self) -> String {
        let first = self
            .sources
            .first()
            .or(self.list_file.as_ref())
            .and_then(|p| p.file_name())
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        if self.sources.len() > 1 {
            format!("{} (+{})", first, self.sources.len() - 1)
        } else {
            first
        }
    }
}

#[derive(Clone, Debug)]
pub struct LogEntry {
    /// Tiempo transcurrido desde el inicio, `mm:ss`.
    pub at: String,
    pub action: String,
    pub target: PathBuf,
    pub text: String,
}

#[derive(Clone, Debug)]
pub enum Prompt {
    Collision(CollisionInfo),
    Error(CopyErrorInfo),
    DiskSpace(Vec<DiskSpaceWarningVolume>),
}

#[derive(Clone, Debug)]
pub enum Answer {
    Collision {
        action: CollisionAction,
        new_name: Option<String>,
        all: bool,
    },
    Error {
        action: CopyErrorAction,
        all: bool,
    },
    DiskSpace(bool),
}

/// Políticas que se aplican sin preguntar (se pueden cambiar mientras se copia).
#[derive(Clone, Copy, Debug)]
pub struct Policies {
    /// `None` = preguntar.
    pub collision: CollisionAction,
    /// `None` = preguntar.
    pub error: CopyErrorAction,
}

/// Aviso del resultado de guardar/cargar una lista.
#[derive(Clone, Debug)]
pub struct ListNotice {
    pub saved: bool,
    pub path: PathBuf,
    pub error: Option<String>,
}

/// Órdenes pendientes para el hilo de copia. Al terminar se *cierra*: a partir de ahí ya no
/// acepta nada y quien quiera añadir archivos debe crear una copia nueva.
#[derive(Default)]
pub struct CmdQueue {
    pub items: Vec<QueueCmd>,
    pub closed: bool,
}

/// Estado visible para la interfaz.
#[derive(Debug)]
pub struct Inner {
    pub phase: Phase,
    pub listing_dir: String,
    pub current_src: PathBuf,
    pub current_dest: PathBuf,
    pub file_size: i64,
    pub file_done: i64,
    pub total_size: i64,
    /// Copiado + omitido (reanudado) hasta ahora.
    pub total_done: i64,
    pub files_done: u32,
    pub files_total: u32,
    /// Velocidad media suavizada (bytes/s).
    pub speed: f64,
    pub started: Option<Instant>,
    pub finished: Option<Instant>,
    pub log: Vec<LogEntry>,
    pub prompt: Option<Prompt>,
    pub answer: Option<Answer>,
    pub pending: Vec<PendingItem>,
    pub summary: Option<RunSummary>,
    /// Muestras de velocidad (bytes/s) cada ~500 ms, para la gráfica.
    pub speed_hist: VecDeque<f32>,
    pub peak_speed: f64,
    pub notices: Vec<ListNotice>,
    /// Nombre de la unidad de destino («YUNI 2 (G:)»).
    pub dest_label: String,
}

pub struct Shared {
    pub cancel: Arc<AtomicBool>,
    pub pause: Arc<AtomicBool>,
    pub throttle_on: AtomicBool,
    pub throttle_kb: AtomicI64,
    pub skip: AtomicBool,
    /// Quitar esta copia de la lista al terminar sin errores.
    pub auto_close: AtomicBool,
    pub cmds: Mutex<CmdQueue>,
    pub policies: Mutex<Policies>,
    pub inner: Mutex<Inner>,
    pub cv: Condvar,
}

impl Shared {
    fn new(cfg: &Config) -> Shared {
        let (throttle_on, throttle_kb) = (cfg.throttle_enabled, cfg.throttle_speed_limit as i64);
        Shared {
            skip: AtomicBool::new(false),
            auto_close: AtomicBool::new(false),
            cmds: Mutex::new(CmdQueue::default()),
            policies: Mutex::new(Policies {
                collision: cfg.collision_action,
                error: cfg.copy_error_action,
            }),
            cancel: Arc::new(AtomicBool::new(false)),
            pause: Arc::new(AtomicBool::new(false)),
            throttle_on: AtomicBool::new(throttle_on),
            throttle_kb: AtomicI64::new(throttle_kb.max(1)),
            inner: Mutex::new(Inner {
                phase: Phase::Queued,
                listing_dir: String::new(),
                current_src: PathBuf::new(),
                current_dest: PathBuf::new(),
                file_size: 0,
                file_done: 0,
                total_size: 0,
                total_done: 0,
                files_done: 0,
                files_total: 0,
                speed: 0.0,
                started: None,
                finished: None,
                log: Vec::new(),
                prompt: None,
                answer: None,
                pending: Vec::new(),
                summary: None,
                speed_hist: VecDeque::new(),
                peak_speed: 0.0,
                dest_label: String::new(),
                notices: Vec::new(),
            }),
            cv: Condvar::new(),
        }
    }

    pub fn lock(&self) -> MutexGuard<'_, Inner> {
        // un pánico en otro hilo no debe tumbar la interfaz
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// La interfaz responde a la pregunta pendiente.
    pub fn answer(&self, a: Answer) {
        let mut g = self.lock();
        g.answer = Some(a);
        drop(g);
        self.cv.notify_all();
    }

    /// Encola una orden de edición de la cola (la aplica el hilo de copia).
    pub fn send(&self, cmd: QueueCmd) {
        let _ = self.try_send(cmd);
    }

    /// Como `send`, pero devuelve `false` si la copia ya terminó y no puede aceptar más.
    pub fn try_send(&self, cmd: QueueCmd) -> bool {
        let mut g = self.cmds.lock().unwrap_or_else(|e| e.into_inner());
        if g.closed {
            return false;
        }
        g.items.push(cmd);
        true
    }

    pub fn policies(&self) -> Policies {
        *self.policies.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn set_policies(&self, f: impl FnOnce(&mut Policies)) {
        f(&mut self.policies.lock().unwrap_or_else(|e| e.into_inner()));
    }

    pub fn request_cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
        self.pause.store(false, Ordering::Relaxed);
        self.cv.notify_all();
    }
}

pub struct Job {
    pub id: u64,
    pub spec: JobSpec,
    pub shared: Arc<Shared>,
    pub started: bool,
}

pub type Repaint = Arc<dyn Fn() + Send + Sync>;

fn mmss(d: Duration) -> String {
    let s = d.as_secs();
    format!("{:02}:{:02}", s / 60, s % 60)
}

/// Eventos del motor hacia la interfaz.
struct GuiEvents {
    shared: Arc<Shared>,
    repaint: Repaint,
    last_sample: Instant,
    last_t: Instant,
    last_bytes: i64,
    last_ui: Instant,
}

impl GuiEvents {
    fn log(&self, action: &str, target: &Path, text: &str) {
        let mut g = self.shared.lock();
        let at = g
            .started
            .map(|t| mmss(t.elapsed()))
            .unwrap_or_else(|| "00:00".into());
        g.log.push(LogEntry {
            at,
            action: action.to_string(),
            target: target.to_path_buf(),
            text: text.to_string(),
        });
        drop(g);
        (self.repaint)();
    }

    /// Publica una pregunta y espera la respuesta de la UI (o la cancelación).
    fn ask(&self, p: Prompt) -> Option<Answer> {
        let mut g = self.shared.lock();
        g.prompt = Some(p);
        g.answer = None;
        (self.repaint)();
        loop {
            if let Some(a) = g.answer.take() {
                g.prompt = None;
                return Some(a);
            }
            if self.shared.cancel.load(Ordering::Relaxed) {
                g.prompt = None;
                return None;
            }
            g = self
                .shared
                .cv
                .wait_timeout(g, Duration::from_millis(100))
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }
}

impl CopyEvents for GuiEvents {
    fn on_file_collision(&mut self, info: &CollisionInfo) -> CollisionDecision {
        let preset = self.shared.policies().collision;
        if preset != CollisionAction::None {
            return CollisionDecision::new(preset);
        }
        match self.ask(Prompt::Collision(info.clone())) {
            Some(Answer::Collision {
                action,
                new_name,
                all,
            }) => {
                // "aplicar a todos": se recuerda, salvo un nombre escrito a mano (solo vale para este)
                if all && new_name.is_none() {
                    self.shared.set_policies(|p| p.collision = action);
                }
                CollisionDecision { action, new_name }
            }
            _ => CollisionDecision::new(CollisionAction::Cancel),
        }
    }

    fn on_disk_space_warning(&mut self, volumes: &[DiskSpaceWarningVolume]) -> bool {
        matches!(
            self.ask(Prompt::DiskSpace(volumes.to_vec())),
            Some(Answer::DiskSpace(true))
        )
    }

    fn on_copy_error(&mut self, info: &CopyErrorInfo) -> CopyErrorAction {
        self.log("copy", &info.src, &info.text);
        let preset = self.shared.policies().error;
        if preset != CopyErrorAction::None {
            return preset;
        }
        match self.ask(Prompt::Error(info.clone())) {
            Some(Answer::Error { action, all }) => {
                if all {
                    self.shared.set_policies(|p| p.error = action);
                }
                action
            }
            _ => CopyErrorAction::Cancel,
        }
    }

    fn on_generic_error(&mut self, action: &str, target: &Path, error: &str) {
        self.log(action, target, error);
    }

    fn on_recurse_progress(&mut self, dir: &Path) -> bool {
        if self.last_ui.elapsed() > Duration::from_millis(80) {
            self.last_ui = Instant::now();
            self.shared.lock().listing_dir = dir.to_string_lossy().into_owned();
            (self.repaint)();
        }
        !self.shared.cancel.load(Ordering::Relaxed)
    }

    fn throttle(&mut self) -> Option<(bool, i64)> {
        Some((
            self.shared.throttle_on.load(Ordering::Relaxed),
            self.shared.throttle_kb.load(Ordering::Relaxed),
        ))
    }

    fn wants_pending(&self) -> bool {
        true
    }

    fn on_pending(&mut self, items: &[PendingItem]) {
        self.shared.lock().pending = items.to_vec();
        (self.repaint)();
    }

    fn take_commands(&mut self) -> Vec<QueueCmd> {
        let mut g = self.shared.cmds.lock().unwrap_or_else(|e| e.into_inner());
        std::mem::take(&mut g.items)
    }

    fn skip_current(&mut self) -> bool {
        self.shared.skip.swap(false, Ordering::Relaxed)
    }

    fn on_list_io(&mut self, saved: bool, path: &Path, error: Option<String>) {
        self.shared.lock().notices.push(ListNotice {
            saved,
            path: path.to_path_buf(),
            error,
        });
        (self.repaint)();
    }

    fn on_file_start(&mut self, src: &Path, dest: &Path, size: i64, _index: u32, total: u32) {
        let mut g = self.shared.lock();
        g.current_src = src.to_path_buf();
        g.current_dest = dest.to_path_buf();
        g.file_size = size;
        g.file_done = 0;
        g.files_total = total;
        drop(g);
        (self.repaint)();
    }

    fn on_copy_progress(&mut self, p: &Progress<'_>) -> bool {
        // velocidad: media móvil exponencial sobre intervalos de >= 250 ms
        let dt = self.last_t.elapsed();
        if dt >= Duration::from_millis(250) {
            let delta = (p.total_copied - self.last_bytes).max(0) as f64;
            if dt < Duration::from_secs(2) {
                let inst = delta / dt.as_secs_f64();
                let mut g = self.shared.lock();
                g.speed = if g.speed <= 0.0 {
                    inst
                } else {
                    g.speed * 0.7 + inst * 0.3
                };
            }
            // tras una pausa larga el intervalo no es representativo: solo se reinicia
            self.last_t = Instant::now();
            self.last_bytes = p.total_copied;
        }
        if self.last_sample.elapsed() >= Duration::from_millis(500) {
            self.last_sample = Instant::now();
            let mut g = self.shared.lock();
            let sp = g.speed;
            g.speed_hist.push_back(sp as f32);
            while g.speed_hist.len() > 240 {
                g.speed_hist.pop_front();
            }
            if sp > g.peak_speed {
                g.peak_speed = sp;
            }
        }
        if self.last_ui.elapsed() >= Duration::from_millis(50) {
            self.last_ui = Instant::now();
            let mut g = self.shared.lock();
            g.file_done = p.file_copied + p.file_skipped;
            g.file_size = p.file_size;
            g.total_size = p.total_size;
            g.total_done = p.total_copied + p.total_skipped;
            g.files_done = p.files_done;
            g.files_total = p.files_total;
            drop(g);
            (self.repaint)();
        }
        true
    }
}

/// Parámetros de arranque de un trabajo.
#[derive(Clone)]
pub struct WorkerCfg {
    pub cfg: Config,
    pub actions: ActionNames,
    pub repaint: Repaint,
}

/// Etiqueta de unidad sin tocar el disco (hasta que el hilo de trabajo obtiene la real).
pub fn fallback_drive_label(dest: &Path) -> String {
    use std::path::Component;
    match dest.components().next() {
        Some(Component::Prefix(p)) => p.as_os_str().to_string_lossy().into_owned(),
        _ => dest.to_string_lossy().into_owned(),
    }
}

pub fn new_job(id: u64, spec: JobSpec, cfg: &Config) -> Job {
    let shared = Arc::new(Shared::new(cfg));
    shared.lock().dest_label = fallback_drive_label(&spec.dest);
    Job {
        id,
        spec,
        shared,
        started: false,
    }
}

/// ¿Dos carpetas de destino son la misma? (sin distinguir mayúsculas ni `\`/`/` finales en Windows)
pub fn same_dest(a: &Path, b: &Path) -> bool {
    fn norm(p: &Path) -> String {
        let s = p.to_string_lossy();
        let s = s.trim_end_matches(['\\', '/']);
        if cfg!(windows) {
            s.replace('/', "\\").to_lowercase()
        } else {
            s.to_string()
        }
    }
    norm(a) == norm(b)
}

/// Resultado de pedir una copia nueva.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Added {
    /// Se creó una copia nueva.
    New(u64),
    /// Los archivos se añadieron a la cola de una copia ya existente con el mismo destino.
    Merged(u64),
}

/// Lanza el hilo de trabajo.
pub fn start(job: &mut Job, w: WorkerCfg) {
    job.started = true;
    let shared = job.shared.clone();
    let spec = job.spec.clone();
    let _ = thread::Builder::new()
        .name(format!("sc-job-{}", job.id))
        .spawn(move || run_job(shared, spec, w));
}

fn finish(shared: &Shared, phase: Phase, summary: Option<RunSummary>) {
    let mut g = shared.lock();
    g.phase = phase;
    g.finished = Some(Instant::now());
    g.summary = summary;
    g.prompt = None;
    g.pending.clear();
    g.speed = 0.0;
}

fn run_job(shared: Arc<Shared>, spec: JobSpec, w: WorkerCfg) {
    {
        let mut g = shared.lock();
        g.phase = Phase::Listing;
        g.started = Some(Instant::now());
    }
    (w.repaint)();

    // nombre de la unidad de destino; puede tardar (USB, red), por eso se hace aquí y no en la interfaz
    if spec.list_file.is_none() {
        let label = supercopier::fsops::drive_display_name(&spec.dest);
        shared.lock().dest_label = label;
        (w.repaint)();
    }

    let events = GuiEvents {
        shared: shared.clone(),
        repaint: w.repaint.clone(),
        last_sample: Instant::now(),
        last_t: Instant::now(),
        last_bytes: 0,
        last_ui: Instant::now() - Duration::from_secs(1),
    };
    let mut copier = Copier::new(events);
    w.cfg.apply_to(&mut copier, spec.is_move);
    copier.action_names = w.actions.clone();
    copier.set_handles(shared.cancel.clone(), shared.pause.clone());

    // --- preparar la lista
    let ok = if let Some(list) = &spec.list_file {
        match File::open(list).and_then(|f| copier.load_from_stream(&mut BufReader::new(f))) {
            Ok(()) => true,
            Err(e) => {
                copier.events.log("list", list, &e.to_string());
                false
            }
        }
    } else {
        let mut base = BaseList::new();
        for s in &spec.sources {
            if s.exists() {
                base.push(BaseItem::from_path(s));
            } else {
                copier.events.log("list", s, "no existe / does not exist");
            }
        }
        copier.add_base_list(base, &spec.dest)
    };

    if !ok || shared.cancel.load(Ordering::Relaxed) {
        finish(&shared, Phase::Cancelled, None);
        (w.repaint)();
        return;
    }
    if !copier.verify_free_space() {
        finish(&shared, Phase::Cancelled, None);
        (w.repaint)();
        return;
    }

    {
        let mut g = shared.lock();
        g.total_size = copier.file_list.total_size;
        g.files_total = copier.file_list.total_count;
        g.phase = Phase::Copying;
        g.listing_dir.clear();
    }
    (w.repaint)();

    let mut summary = copier.run();
    // Archivos añadidos mientras terminaba la copia (mismo destino): se atienden antes de cerrar la cola.
    loop {
        let cmds = {
            let mut g = shared.cmds.lock().unwrap_or_else(|e| e.into_inner());
            if g.items.is_empty() || summary.cancelled {
                g.closed = true;
                break;
            }
            std::mem::take(&mut g.items)
        };
        for c in cmds {
            copier.apply(c, false);
        }
        if copier.file_list.is_empty() {
            continue;
        }
        summary = copier.run();
    }
    {
        let mut g = shared.lock();
        g.total_done = g.total_size;
        g.file_done = g.file_size;
        g.files_done = summary.copied_count;
    }
    let phase = if summary.cancelled {
        Phase::Cancelled
    } else {
        Phase::Finished
    };
    finish(&shared, phase, Some(summary));
    (w.repaint)();
}

impl Inner {
    pub fn fraction(&self) -> f32 {
        if self.total_size > 0 {
            (self.total_done as f64 / self.total_size as f64).clamp(0.0, 1.0) as f32
        } else if self.files_total > 0 {
            (self.files_done as f32 / self.files_total as f32).clamp(0.0, 1.0)
        } else if matches!(self.phase, Phase::Finished) {
            1.0
        } else {
            0.0
        }
    }

    /// Tiempo restante estimado.
    pub fn eta(&self) -> Option<Duration> {
        if self.speed < 1.0 || self.phase != Phase::Copying {
            return None;
        }
        let remaining = (self.total_size - self.total_done).max(0) as f64;
        Some(Duration::from_secs_f64(remaining / self.speed))
    }

    pub fn elapsed(&self) -> Duration {
        match (self.started, self.finished) {
            (Some(s), Some(f)) => f.duration_since(s),
            (Some(s), None) => s.elapsed(),
            _ => Duration::ZERO,
        }
    }

    pub fn has_errors(&self) -> bool {
        !self.log.is_empty()
    }
}

/// `1:05:09` / `05:09`.
#[cfg_attr(not(test), allow(dead_code))]
pub fn format_duration(d: Duration) -> String {
    let s = d.as_secs();
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, (s % 3600) / 60, s % 60)
    } else {
        format!("{:02}:{:02}", s / 60, s % 60)
    }
}

/// Gestor de trabajos: cola y lanzamiento según el máximo de copias simultáneas.
#[derive(Default)]
pub struct JobManager {
    pub jobs: Vec<Job>,
    next_id: u64,
    /// Volúmenes ya consultados para saber si son USB (se vacía al quedar la cola sin esperas).
    usb_cache: HashMap<String, bool>,
}

impl JobManager {
    pub fn add(&mut self, spec: JobSpec, cfg: &Config) -> u64 {
        self.next_id += 1;
        let id = self.next_id;
        self.jobs.push(new_job(id, spec, cfg));
        id
    }

    /// Como en el SuperCopier2 original: si ya hay una copia sin terminar hacia el **mismo destino**
    /// (y del mismo tipo, copiar o mover), los archivos nuevos se añaden a su cola en vez de abrir
    /// otra copia.
    pub fn add_or_merge(&mut self, spec: JobSpec, cfg: &Config) -> Added {
        if spec.list_file.is_none() {
            if let Some(j) = self.jobs.iter_mut().find(|j| {
                j.spec.list_file.is_none()
                    && j.spec.is_move == spec.is_move
                    && same_dest(&j.spec.dest, &spec.dest)
                    && !is_done(j)
            }) {
                if !j.started {
                    for s in &spec.sources {
                        if !j.spec.sources.contains(s) {
                            j.spec.sources.push(s.clone());
                        }
                    }
                    return Added::Merged(j.id);
                }
                let cmd = QueueCmd::Add {
                    sources: spec.sources.clone(),
                    dest: j.spec.dest.clone(),
                };
                if j.shared.try_send(cmd) {
                    return Added::Merged(j.id);
                }
                // la cola ya se cerró (justo terminó): se crea una copia nueva
            }
        }
        Added::New(self.add(spec, cfg))
    }

    pub fn running(&self) -> usize {
        self.jobs
            .iter()
            .filter(|j| j.started && !is_done(j))
            .count()
    }

    pub fn queued(&self) -> usize {
        self.jobs.iter().filter(|j| !j.started).count()
    }

    /// Arranca trabajos en cola mientras haya hueco.
    ///
    /// Con las optimizaciones USB activas y "una sola copia por unidad USB" marcada, un trabajo
    /// espera si ya hay otro copiando hacia la misma unidad USB: varias escrituras a la vez en
    /// una memoria flash se estorban y bajan la velocidad total. Los trabajos hacia otras
    /// unidades no se ven afectados.
    pub fn pump(&mut self, max_parallel: usize, w: &WorkerCfg) {
        let mut free = max_parallel.max(1).saturating_sub(self.running());
        if !self.jobs.iter().any(|j| !j.started) {
            self.usb_cache.clear();
            return;
        }
        let serialize = w.cfg.usb_single_job && w.cfg.usb_mode != UsbMode::Off;
        let mut busy: Vec<String> = Vec::new();
        if serialize && free > 0 {
            let running: Vec<PathBuf> = self
                .jobs
                .iter()
                .filter(|j| j.started && !is_done(j))
                .map(|j| j.spec.dest.clone())
                .collect();
            for d in running {
                if let Some(v) = usb_volume(&mut self.usb_cache, &d, w.cfg.usb_mode) {
                    busy.push(v);
                }
            }
        }
        for j in self.jobs.iter_mut().filter(|j| !j.started) {
            if free == 0 {
                break;
            }
            if serialize {
                if let Some(v) = usb_volume(&mut self.usb_cache, &j.spec.dest, w.cfg.usb_mode) {
                    if busy.contains(&v) {
                        continue; // otra copia ya escribe en esta unidad USB
                    }
                    busy.push(v);
                }
            }
            start(j, w.clone());
            free -= 1;
        }
    }

    /// Cancela un trabajo; si aún no había empezado, lo marca como cancelado.
    pub fn cancel(&mut self, id: u64) {
        if let Some(j) = self.jobs.iter_mut().find(|j| j.id == id) {
            if !j.started {
                j.started = true;
                finish(&j.shared, Phase::Cancelled, None);
            } else {
                j.shared.request_cancel();
            }
        }
    }

    pub fn cancel_all(&mut self) {
        let ids: Vec<u64> = self
            .jobs
            .iter()
            .filter(|j| !is_done(j))
            .map(|j| j.id)
            .collect();
        for id in ids {
            self.cancel(id);
        }
    }

    pub fn remove(&mut self, id: u64) {
        self.jobs.retain(|j| j.id != id || !is_done(j));
    }
}

/// Volumen de `dest` si las optimizaciones USB se le aplican (siempre, o solo si es una unidad
/// USB en modo automático). Los trabajos sin destino fijo (listas de copia) no cuentan.
fn usb_volume(cache: &mut HashMap<String, bool>, dest: &Path, mode: UsbMode) -> Option<String> {
    if dest.as_os_str().is_empty() {
        return None;
    }
    let vol = fsops::volume_name(dest);
    let usb = match mode {
        UsbMode::Off => false,
        UsbMode::Always => true,
        UsbMode::Auto => *cache
            .entry(vol.clone())
            .or_insert_with(|| fsops::is_usb_volume(dest)),
    };
    usb.then_some(vol)
}

pub fn is_done(j: &Job) -> bool {
    matches!(j.shared.lock().phase, Phase::Finished | Phase::Cancelled)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn tmp(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("sc2gui_job_{}_{}", std::process::id(), name));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        p
    }

    fn wait_done(j: &Job) {
        let t0 = Instant::now();
        while !is_done(j) {
            assert!(
                t0.elapsed() < Duration::from_secs(20),
                "el trabajo no terminó"
            );
            thread::sleep(Duration::from_millis(20));
        }
    }

    fn wcfg(cfg: Config) -> WorkerCfg {
        WorkerCfg {
            cfg,
            actions: ActionNames::default(),
            repaint: Arc::new(|| {}),
        }
    }

    #[test]
    fn job_copies_and_reports_progress() {
        let d = tmp("copy");
        fs::create_dir_all(d.join("src/sub")).unwrap();
        fs::create_dir_all(d.join("dst")).unwrap();
        fs::write(d.join("src/a.bin"), vec![7u8; 500_000]).unwrap();
        fs::write(d.join("src/sub/b.txt"), b"hi").unwrap();

        let mut m = JobManager::default();
        let cfg = Config::default();
        let spec = JobSpec {
            sources: vec![d.join("src")],
            dest: d.join("dst"),
            is_move: false,
            list_file: None,
        };
        assert_eq!(spec.title(), "src");
        m.add(spec, &cfg);
        m.pump(1, &wcfg(cfg));
        wait_done(&m.jobs[0]);

        let g = m.jobs[0].shared.lock();
        assert_eq!(g.phase, Phase::Finished);
        assert_eq!(g.files_done, 2);
        assert!((g.fraction() - 1.0).abs() < 1e-6);
        assert!(!g.has_errors());
        drop(g);
        assert_eq!(fs::read(d.join("dst/src/a.bin")).unwrap().len(), 500_000);
        let _ = fs::remove_dir_all(d);
    }

    #[test]
    fn collision_prompt_blocks_until_answered() {
        let d = tmp("prompt");
        fs::create_dir_all(d.join("dst")).unwrap();
        fs::write(d.join("f.txt"), b"NEW").unwrap();
        fs::write(d.join("dst/f.txt"), b"OLD").unwrap();

        let mut m = JobManager::default();
        let cfg = Config::default(); // CollisionAction::None = preguntar
        m.add(
            JobSpec {
                sources: vec![d.join("f.txt")],
                dest: d.join("dst"),
                is_move: false,
                list_file: None,
            },
            &cfg,
        );
        m.pump(1, &wcfg(cfg));

        let sh = m.jobs[0].shared.clone();
        let t0 = Instant::now();
        loop {
            if matches!(sh.lock().prompt, Some(Prompt::Collision(_))) {
                break;
            }
            assert!(t0.elapsed() < Duration::from_secs(10));
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            fs::read(d.join("dst/f.txt")).unwrap(),
            b"OLD",
            "no se toca nada hasta responder"
        );
        sh.answer(Answer::Collision {
            action: CollisionAction::Overwrite,
            new_name: None,
            all: false,
        });
        wait_done(&m.jobs[0]);
        assert_eq!(fs::read(d.join("dst/f.txt")).unwrap(), b"NEW");
        let _ = fs::remove_dir_all(d);
    }

    #[test]
    fn cancel_while_prompting_and_queue_limits() {
        let d = tmp("cancel");
        fs::create_dir_all(d.join("dst")).unwrap();
        fs::write(d.join("f.txt"), b"NEW").unwrap();
        fs::write(d.join("dst/f.txt"), b"OLD").unwrap();
        fs::write(d.join("g.txt"), b"G").unwrap();

        let mut m = JobManager::default();
        let cfg = Config::default();
        let a = m.add(
            JobSpec {
                sources: vec![d.join("f.txt")],
                dest: d.join("dst"),
                is_move: false,
                list_file: None,
            },
            &cfg,
        );
        let b = m.add(
            JobSpec {
                sources: vec![d.join("g.txt")],
                dest: d.join("dst"),
                is_move: false,
                list_file: None,
            },
            &cfg,
        );
        m.pump(1, &wcfg(cfg));
        assert_eq!(m.running(), 1);
        assert_eq!(m.queued(), 1, "con máximo 1 la segunda espera");

        let sh = m.jobs[0].shared.clone();
        while sh.lock().prompt.is_none() {
            thread::sleep(Duration::from_millis(10));
        }
        m.cancel(a);
        wait_done(&m.jobs[0]);
        assert_eq!(sh.lock().phase, Phase::Cancelled);
        assert_eq!(fs::read(d.join("dst/f.txt")).unwrap(), b"OLD");

        // ahora sí arranca la segunda
        m.pump(1, &wcfg(Config::default()));
        wait_done(&m.jobs[1]);
        assert_eq!(fs::read(d.join("dst/g.txt")).unwrap(), b"G");
        m.remove(b);
        assert_eq!(m.jobs.len(), 1);
        let _ = fs::remove_dir_all(d);
    }

    #[test]
    fn durations() {
        assert_eq!(format_duration(Duration::from_secs(65)), "01:05");
        assert_eq!(format_duration(Duration::from_secs(3_725)), "1:02:05");
    }

    fn slow_cfg(kb: i32) -> Config {
        Config {
            throttle_enabled: true,
            throttle_speed_limit: kb,
            ..Config::default()
        }
    }

    #[test]
    fn same_destination_merges_into_the_running_copy() {
        let d = tmp("merge_running");
        fs::create_dir_all(d.join("dst")).unwrap();
        fs::write(d.join("a.bin"), vec![1u8; 600_000]).unwrap();
        fs::write(d.join("b.bin"), vec![2u8; 50_000]).unwrap();
        fs::write(d.join("c.bin"), vec![3u8; 50_000]).unwrap();

        let cfg = slow_cfg(300); // ~2 s para a.bin: da tiempo a añadir
        let mut m = JobManager::default();
        let spec = |f: &str| JobSpec {
            sources: vec![d.join(f)],
            dest: d.join("dst"),
            is_move: false,
            list_file: None,
        };
        let first = m.add_or_merge(spec("a.bin"), &cfg);
        assert!(matches!(first, Added::New(_)));
        m.pump(1, &wcfg(cfg.clone()));
        // se espera a que esté copiando
        let t0 = Instant::now();
        while m.jobs[0].shared.lock().phase != Phase::Copying {
            assert!(t0.elapsed() < Duration::from_secs(10));
            thread::sleep(Duration::from_millis(10));
        }
        // mismo destino (con y sin barra final): se suman a la cola de la misma copia
        let second = m.add_or_merge(spec("b.bin"), &cfg);
        let mut sp = spec("c.bin");
        sp.dest = PathBuf::from(format!("{}/", d.join("dst").display()));
        let third = m.add_or_merge(sp, &cfg);
        let id = m.jobs[0].id;
        assert_eq!(second, Added::Merged(id));
        assert_eq!(third, Added::Merged(id));
        assert_eq!(m.jobs.len(), 1, "no se abren copias nuevas");

        m.jobs[0].shared.throttle_on.store(false, Ordering::Relaxed); // acabar rápido
        wait_done(&m.jobs[0]);
        for f in ["a.bin", "b.bin", "c.bin"] {
            assert!(d.join("dst").join(f).exists(), "falta {f}");
        }
        assert_eq!(m.jobs[0].shared.lock().files_done, 3);
        let _ = fs::remove_dir_all(d);
    }

    #[test]
    fn different_destination_or_mode_or_finished_do_not_merge() {
        let d = tmp("merge_not");
        fs::create_dir_all(d.join("dst1")).unwrap();
        fs::create_dir_all(d.join("dst2")).unwrap();
        fs::write(d.join("a.bin"), vec![1u8; 400_000]).unwrap();
        fs::write(d.join("b.bin"), b"b").unwrap();

        let cfg = slow_cfg(200);
        let mut m = JobManager::default();
        let mk = |dst: &str, mv: bool| JobSpec {
            sources: vec![d.join("b.bin")],
            dest: d.join(dst),
            is_move: mv,
            list_file: None,
        };
        let a = m.add_or_merge(
            JobSpec {
                sources: vec![d.join("a.bin")],
                dest: d.join("dst1"),
                is_move: false,
                list_file: None,
            },
            &cfg,
        );
        assert!(matches!(a, Added::New(_)));
        assert!(
            matches!(m.add_or_merge(mk("dst2", false), &cfg), Added::New(_)),
            "otro destino"
        );
        assert!(
            matches!(m.add_or_merge(mk("dst1", true), &cfg), Added::New(_)),
            "mover no se mezcla con copiar"
        );
        assert_eq!(m.jobs.len(), 3);

        // una copia terminada no admite más archivos
        for j in &m.jobs {
            j.shared.request_cancel();
        }
        m.pump(3, &wcfg(cfg.clone()));
        for j in &m.jobs {
            wait_done(j);
        }
        assert!(matches!(
            m.add_or_merge(mk("dst1", false), &cfg),
            Added::New(_)
        ));
        assert_eq!(m.jobs.len(), 4);
        let _ = fs::remove_dir_all(d);
    }

    #[test]
    fn queued_job_absorbs_sources_before_starting() {
        let d = tmp("merge_queued");
        fs::create_dir_all(d.join("dst")).unwrap();
        fs::write(d.join("a.bin"), b"a").unwrap();
        fs::write(d.join("b.bin"), b"b").unwrap();
        let cfg = Config::default();
        let mut m = JobManager::default();
        let mk = |f: &str| JobSpec {
            sources: vec![d.join(f)],
            dest: d.join("dst"),
            is_move: false,
            list_file: None,
        };
        m.add_or_merge(mk("a.bin"), &cfg);
        let r = m.add_or_merge(mk("b.bin"), &cfg);
        assert!(matches!(r, Added::Merged(_)));
        assert_eq!(m.jobs.len(), 1);
        assert_eq!(m.jobs[0].spec.sources.len(), 2);
        m.pump(1, &wcfg(cfg));
        wait_done(&m.jobs[0]);
        assert!(d.join("dst/a.bin").exists() && d.join("dst/b.bin").exists());
        let _ = fs::remove_dir_all(d);
    }

    #[test]
    fn drive_label_is_known_while_copying() {
        let d = tmp("label");
        fs::create_dir_all(d.join("dst")).unwrap();
        fs::write(d.join("a.bin"), b"a").unwrap();
        let cfg = Config::default();
        let mut m = JobManager::default();
        m.add(
            JobSpec {
                sources: vec![d.join("a.bin")],
                dest: d.join("dst"),
                is_move: false,
                list_file: None,
            },
            &cfg,
        );
        assert!(
            !m.jobs[0].shared.lock().dest_label.is_empty(),
            "etiqueta provisional desde el principio"
        );
        m.pump(1, &wcfg(cfg));
        wait_done(&m.jobs[0]);
        assert!(!m.jobs[0].shared.lock().dest_label.is_empty());
        let _ = fs::remove_dir_all(d);
    }
}
