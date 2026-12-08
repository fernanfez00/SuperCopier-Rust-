#![windows_subsystem = "windows"]
//! ============================================================================
//! SUPERCOPIER 2 - MOTOR DE COPIA DE ALTO RENDIMIENTO (MIGRACIÓN A RUST)
//! ============================================================================
//! Arquitectura inspirada en los módulos originales de SuperCopier2:
//! - SCFileList / SCDirList   -> Escaneo recursivo y cola de tareas (FileQueue)
//! - SCWideUnbufferedCopier   -> Búferes alineados en memoria (Page-Aligned I/O)
//! - SCCopyThread             -> Motor de ejecución asíncrono/multihilo con
//!                               pausa, throttling, colisiones y telemetría.
//! ============================================================================

#[path = "../pascal.rs"]
mod pascal;
#[path = "../filelist.rs"]
mod filelist;
#[path = "../capture.rs"]
mod capture;
#[path = "../multi.rs"]
mod multi;

use std::alloc::{alloc_zeroed, dealloc, Layout};
use std::collections::VecDeque;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, Color32, CornerRadius, FontId, Frame, Layout as EguiLayout, Margin, Pos2, Rect,
    RichText, Sense, Stroke, StrokeKind, Vec2,
};

// Constantes de rendimiento de E/S
const DEFAULT_BUFFER_SIZE: usize = 4 * 1024 * 1024; // 4 MB por bloque (óptimo para SSD/NVMe y HDD)
const PAGE_ALIGNMENT: usize = 4096;                 // Alineación de 4KB para Direct I/O / Unbuffered

// ============================================================================
// 1. GESTIÓN DE BÚFER ALINEADO EN MEMORIA (Equivalente a SCWideUnbufferedCopier)
// ============================================================================

/// Búfer de memoria alineado a límites de página del sistema operativo (4096 bytes).
/// Permite operaciones de lectura/escritura de alto rendimiento evitando copias
/// intermedias innecesarias en el kernel (Direct I/O / Unbuffered I/O).
pub struct AlignedBuffer {
    ptr: *mut u8,
    layout: Layout,
    capacity: usize,
}

// Seguro enviar entre hilos ya que la propiedad del puntero es exclusiva
unsafe impl Send for AlignedBuffer {}

impl AlignedBuffer {
    /// Asigna un bloque de memoria alineado a `PAGE_ALIGNMENT`.
    pub fn new(capacity: usize) -> io::Result<Self> {
        let aligned_cap = (capacity + PAGE_ALIGNMENT - 1) & !(PAGE_ALIGNMENT - 1);
        let layout = Layout::from_size_align(aligned_cap, PAGE_ALIGNMENT)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;

        let ptr = unsafe { alloc_zeroed(layout) };
        if ptr.is_null() {
            return Err(io::Error::new(
                io::ErrorKind::OutOfMemory,
                "Fallo al asignar búfer alineado en memoria",
            ));
        }

        Ok(Self {
            ptr,
            layout,
            capacity: aligned_cap,
        })
    }

    /// Devuelve una vista mutable del búfer como slice de bytes.
    #[inline(always)]
    pub fn as_mut_slice(&mut self) -> &mut [u8] {
        unsafe { std::slice::from_raw_parts_mut(self.ptr, self.capacity) }
    }
}

impl Drop for AlignedBuffer {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            unsafe {
                dealloc(self.ptr, self.layout);
            }
        }
    }
}

// ============================================================================
// 2. ESTRUCTURAS DE COLA Y POLÍTICAS (SCFileList, SCDirList, SCCollisionForm)
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyMode {
    Copy,
    Move,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CollisionPolicy {
    Ask,               // Preguntar a la UI mediante evento
    Overwrite,         // Sobrescribir siempre
    OverwriteIfNewer,  // Sobrescribir solo si el origen es más reciente
    Skip,              // Omitir archivo
    AutoRename,        // Renombrar automáticamente (ej. "archivo (1).txt")
    Resume,            // Completar un destino parcial
    RenameOld,         // Renombrar el archivo existente
    OverwriteIfDifferent, // Si cambia el tamaño o la fecha
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorPolicy {
    Ask,
    Skip,
    Retry,
    Abort,
}

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EngineState {
    Idle = 0,
    Scanning = 1,
    Running = 2,
    Paused = 3,
    Completed = 4,
    Cancelled = 5,
}

/// Representa un elemento individual en la cola de transferencia (`TFileItem`).
#[derive(Debug, Clone)]
pub struct FileTask {
    pub source: PathBuf,
    pub destination: PathBuf,
    pub size: u64,
    pub is_dir: bool,
}

/// Eventos enviados desde el motor hacia la interfaz gráfica (UI / CLI).
#[derive(Debug, Clone)]
pub enum EngineEvent {
    ScanStarted,
    ScanProgress { files_found: usize, total_bytes: u64 },
    ScanCompleted { total_files: usize, total_bytes: u64 },
    FileStarted { source: PathBuf, destination: PathBuf, size: u64 },
    CollisionDetected {
        source: PathBuf,
        destination: PathBuf,
        responder: Sender<CollisionPolicy>,
    },
    ErrorOccurred {
        source: PathBuf,
        error_msg: String,
        responder: Sender<ErrorPolicy>,
    },
    Finished {
        copied_files: usize,
        skipped_files: usize,
        total_bytes: u64,
        elapsed: Duration,
    },
}

// ============================================================================
// 3. TELEMETRÍA ATÓMICA EN TIEMPO REAL (Sin bloqueos / Lock-Free)
// ============================================================================

pub struct TransferStats {
    pub total_bytes: AtomicU64,
    pub bytes_transferred: AtomicU64,
    pub current_file_size: AtomicU64,
    pub current_file_bytes: AtomicU64,
    pub total_files: AtomicU64,
    pub files_processed: AtomicU64,
    pub speed_bytes_per_sec: AtomicU64,
    pub state: AtomicU8,
}

impl TransferStats {
    pub fn new() -> Self {
        Self {
            total_bytes: AtomicU64::new(0),
            bytes_transferred: AtomicU64::new(0),
            current_file_size: AtomicU64::new(0),
            current_file_bytes: AtomicU64::new(0),
            total_files: AtomicU64::new(0),
            files_processed: AtomicU64::new(0),
            speed_bytes_per_sec: AtomicU64::new(0),
            state: AtomicU8::new(EngineState::Idle as u8),
        }
    }

    pub fn set_state(&self, state: EngineState) {
        self.state.store(state as u8, Ordering::SeqCst);
    }

    pub fn get_state(&self) -> EngineState {
        match self.state.load(Ordering::SeqCst) {
            1 => EngineState::Scanning,
            2 => EngineState::Running,
            3 => EngineState::Paused,
            4 => EngineState::Completed,
            5 => EngineState::Cancelled,
            _ => EngineState::Idle,
        }
    }

    /// Calcula el porcentaje global completado (0.0 a 100.0).
    pub fn global_progress(&self) -> f64 {
        let total = self.total_bytes.load(Ordering::Relaxed);
        if total == 0 {
            return 0.0;
        }
        let done = self.bytes_transferred.load(Ordering::Relaxed);
        (done as f64 / total as f64) * 100.0
    }

    /// Calcula el tiempo restante estimado (ETA) en segundos.
    pub fn eta_seconds(&self) -> Option<u64> {
        let speed = self.speed_bytes_per_sec.load(Ordering::Relaxed);
        if speed == 0 {
            return None;
        }
        let total = self.total_bytes.load(Ordering::Relaxed);
        let done = self.bytes_transferred.load(Ordering::Relaxed);
        let remaining = total.saturating_sub(done);
        Some(remaining / speed)
    }
}

// ============================================================================
// 4. CONTROLADOR DE FLUJO (Pausa, Cancelación y Límite de Velocidad)
// ============================================================================

struct FlowControl {
    paused: Mutex<bool>,
    pause_cvar: Condvar,
    cancelled: AtomicBool,
    skip: AtomicBool,
    speed_limit_bps: AtomicU64, // 0 = Ilimitado
}

impl FlowControl {
    fn new() -> Self {
        Self {
            paused: Mutex::new(false),
            pause_cvar: Condvar::new(),
            cancelled: AtomicBool::new(false),
            skip: AtomicBool::new(false),
            speed_limit_bps: AtomicU64::new(0),
        }
    }

    /// Bloquea el hilo trabajador de forma eficiente (0% CPU) mientras esté en pausa.
    fn wait_if_paused(&self, stats: &TransferStats) -> bool {
        if self.cancelled.load(Ordering::SeqCst) {
            return false;
        }
        let mut paused = self.paused.lock().unwrap();
        while *paused {
            stats.set_state(EngineState::Paused);
            paused = self.pause_cvar.wait(paused).unwrap();
            if self.cancelled.load(Ordering::SeqCst) {
                return false;
            }
        }
        if !self.cancelled.load(Ordering::SeqCst) {
            stats.set_state(EngineState::Running);
            true
        } else {
            false
        }
    }
}

// ============================================================================
// 5. MOTOR PRINCIPAL DE COPIA (SCCopyThread)
// ============================================================================

pub struct SuperCopierEngine {
    /// Respuesta "siempre" elegida para esta copia.
    pub always: Arc<Mutex<Option<CollisionPolicy>>>,
    pub queue: Arc<Mutex<VecDeque<FileTask>>>,
    pub stats: Arc<TransferStats>,
    flow: Arc<FlowControl>,
    buffer_size: usize,
    mode: CopyMode,
    default_collision: CollisionPolicy,
    default_error: ErrorPolicy,
}

impl SuperCopierEngine {
    pub fn new(mode: CopyMode) -> Self {
        Self {
            queue: Arc::default(),
            always: Arc::default(),
            stats: Arc::new(TransferStats::new()),
            flow: Arc::new(FlowControl::new()),
            buffer_size: DEFAULT_BUFFER_SIZE,
            mode,
            default_collision: CollisionPolicy::AutoRename,
            default_error: ErrorPolicy::Ask,
        }
    }

    pub fn with_buffer_size(mut self, bytes: usize) -> Self {
        self.buffer_size = bytes.max(PAGE_ALIGNMENT);
        self
    }

    pub fn with_collision_policy(mut self, policy: CollisionPolicy) -> Self {
        self.default_collision = policy;
        self
    }

    pub fn with_error_policy(mut self, policy: ErrorPolicy) -> Self {
        self.default_error = policy;
        self
    }

    /// Pausa la transferencia instantáneamente.
    pub fn pause(&self) {
        let mut paused = self.flow.paused.lock().unwrap();
        *paused = true;
    }

    /// Reanuda la transferencia.
    pub fn resume(&self) {
        let mut paused = self.flow.paused.lock().unwrap();
        *paused = false;
        self.flow.pause_cvar.notify_all();
    }

    /// Cancela toda la operación y limpia el estado.
    pub fn cancel(&self) {
        self.flow.cancelled.store(true, Ordering::SeqCst);
        self.stats.set_state(EngineState::Cancelled);
        self.resume(); // Despierta el hilo si estaba pausado
    }

    /// Establece un límite máximo de velocidad en Bytes/seg (0 = sin límite).
    pub fn set_speed_limit(&self, bytes_per_sec: u64) {
        self.flow.speed_limit_bps.store(bytes_per_sec, Ordering::Relaxed);
    }

    /// Salta el archivo actual en curso.
    pub fn skip_current(&self) {
        self.flow.skip.store(true, Ordering::SeqCst);
    }

    /// Inicia la operación de copia/movimiento en un hilo dedicado de alto rendimiento.
    /// Devuelve un receptor de eventos para actualizar la UI.
    pub fn start(
        &self,
        sources: Vec<PathBuf>,
        dest_dir: PathBuf,
    ) -> Receiver<EngineEvent> {
        let (event_tx, event_rx) = mpsc::channel();
        let shared = Arc::clone(&self.queue);
        let always = Arc::clone(&self.always);
        // Ocupado desde ya, para no lanzar dos motores seguidos.
        self.stats.set_state(EngineState::Scanning);
        let stats = Arc::clone(&self.stats);
        let flow = Arc::clone(&self.flow);
        let buffer_size = self.buffer_size;
        let mode = self.mode;
        let collision_policy = self.default_collision;
        let error_policy = self.default_error;

        thread::spawn(move || {
            let start_time = Instant::now();
            stats.set_state(EngineState::Scanning);
            let _ = event_tx.send(EngineEvent::ScanStarted);

            // FASE 1: Escaneo recursivo de archivos y directorios (SCDirList + SCFileList)
            let mut queue: VecDeque<FileTask> = VecDeque::new();
            let mut dirs_to_cleanup: Vec<PathBuf> = Vec::new();
            let mut total_bytes = 0u64;
            let mut total_files = 0usize;

            for src in sources {
                if flow.cancelled.load(Ordering::SeqCst) {
                    return;
                }
                let base_name = match src.file_name() {
                    Some(name) => name,
                    None => continue,
                };
                let target = dest_dir.join(base_name);
                let _ = fs::create_dir_all(&dest_dir);
                if let (Ok(a), Ok(b)) = (fs::canonicalize(&src), fs::canonicalize(&dest_dir)) {
                    if a.is_dir() && b.starts_with(&a) { continue; }
                }

                if let Err(e) = Self::scan_recursive(
                    &src,
                    &target,
                    &mut queue,
                    &mut dirs_to_cleanup,
                    &mut total_files,
                    &mut total_bytes,
                    &event_tx,
                    &flow,
                ) {
                    eprintln!("Error durante escaneo en {:?}: {}", src, e);
                }
            }

            {
                let mut list = shared.lock().unwrap();
                list.extend(queue);
                total_bytes = list.iter().map(|t| t.size).sum();
                total_files = list.iter().filter(|t| !t.is_dir).count();
            }
            stats.total_bytes.store(total_bytes, Ordering::SeqCst);
            stats.total_files.store(total_files as u64, Ordering::SeqCst);
            let _ = event_tx.send(EngineEvent::ScanCompleted {
                total_files,
                total_bytes,
            });

            if flow.cancelled.load(Ordering::SeqCst) {
                return;
            }

            if let Some(free) = pascal::free_space(&dest_dir) {
                let force = total_bytes <= free
                    || rfd::MessageDialog::new()
                        .set_title("Espacio insuficiente")
                        .set_description(format!("Se necesitan {} y hay {} libres. ¿Continuar de todos modos?", format_bytes(total_bytes), format_bytes(free)))
                        .set_buttons(rfd::MessageButtons::YesNo)
                        .show() == rfd::MessageDialogResult::Yes;
                if !force {
                    stats.set_state(EngineState::Cancelled);
                    return;
                }
            }

            // FASE 2: Asignación de búfer alineado y procesamiento de cola
            stats.set_state(EngineState::Running);
            let mut buffer = match AlignedBuffer::new(buffer_size) {
                Ok(buf) => buf,
                Err(e) => {
                    eprintln!("Fallo crítico de memoria: {}", e);
                    stats.set_state(EngineState::Cancelled);
                    return;
                }
            };

            let mut copied_files = 0usize;
            let mut skipped_files = 0usize;

            // Variables para cálculo de velocidad instantánea (ventana móvil de 250ms)
            let mut last_speed_check = Instant::now();
            let mut bytes_since_last_check = 0u64;

            loop {
                // El candado se suelta antes de copiar para poder editar la lista.
                let next = shared.lock().unwrap().pop_front();
                let Some(task) = next else { break };
                if !flow.wait_if_paused(&stats) {
                    break;
                }

                // Si es un directorio vacío o estructura de carpetas, crearlo
                if task.is_dir {
                    let _ = fs::create_dir_all(&task.destination);
                    continue;
                }

                // Optimización: Si es CopyMode::Move en el mismo sistema de archivos,
                // intentar rename atómico O(1) antes de copiar byte a byte.
                if mode == CopyMode::Move && !task.destination.exists() {
                    if let Some(parent) = task.destination.parent() {
                        let _ = fs::create_dir_all(parent);
                    }
                    if fs::rename(&task.source, &task.destination).is_ok() {
                        stats.bytes_transferred.fetch_add(task.size, Ordering::Relaxed);
                        stats.files_processed.fetch_add(1, Ordering::Relaxed);
                        copied_files += 1;
                        continue;
                    }
                }

                // Resolución de colisiones si el destino ya existe
                let chosen = *always.lock().unwrap();
                let (final_dest, mut resume) = match Self::resolve_collision(
                    &task.source,
                    &task.destination,
                    // La elección "siempre" manda sobre la opción general.
                    chosen.unwrap_or(collision_policy),
                    &event_tx,
                ) {
                    Some(path) => path,
                    None => {
                        // Usuario o política decidió omitir (Skip)
                        stats.bytes_transferred.fetch_add(task.size, Ordering::Relaxed);
                        stats.files_processed.fetch_add(1, Ordering::Relaxed);
                        skipped_files += 1;
                        continue;
                    }
                };

                flow.skip.store(false, Ordering::SeqCst);
                if matches!((fs::canonicalize(&task.source), fs::canonicalize(&final_dest)), (Ok(a), Ok(b)) if a == b) {
                    stats.bytes_transferred.fetch_add(task.size, Ordering::Relaxed);
                    stats.files_processed.fetch_add(1, Ordering::Relaxed);
                    skipped_files += 1;
                    continue;
                }
                let mut part = final_dest.clone().into_os_string();
                part.push(".sc2part");
                let part = PathBuf::from(part);

                stats.current_file_size.store(task.size, Ordering::Relaxed);
                stats.current_file_bytes.store(0, Ordering::Relaxed);
                let _ = event_tx.send(EngineEvent::FileStarted {
                    source: task.source.clone(),
                    destination: final_dest.clone(),
                    size: task.size,
                });

                // Bucle de reintento por archivo en caso de error de E/S
                let mut attempts = 0;
                // Se reanuda sobre una copia: el destino no se toca hasta terminar.
                if resume && fs::copy(&final_dest, &part).is_err() {
                    resume = false;
                }
                loop {
                    match Self::transfer_single_file(
                        &task.source,
                        &part,
                        &mut buffer,
                        &stats,
                        &flow,
                        &mut last_speed_check,
                        &mut bytes_since_last_check,
                        resume,
                    )
                    .and_then(|done| {
                        if done { fs::rename(&part, &final_dest)?; }
                        Ok(done)
                    }) {
                        Ok(true) => {
                            if mode == CopyMode::Move {
                                let _ = fs::remove_file(&task.source);
                            }
                            stats.files_processed.fetch_add(1, Ordering::Relaxed);
                            copied_files += 1;
                            break;
                        }
                        Ok(false) => {
                            let _ = fs::remove_file(&part);
                            if flow.skip.swap(false, Ordering::SeqCst) {
                                let rest = task.size.saturating_sub(stats.current_file_bytes.load(Ordering::Relaxed));
                                stats.bytes_transferred.fetch_add(rest, Ordering::Relaxed);
                                stats.files_processed.fetch_add(1, Ordering::Relaxed);
                                skipped_files += 1;
                            }
                            break;
                        }
                        Err(err) => {
                            let action = Self::handle_error(
                                &task.source,
                                &err.to_string(),
                                error_policy,
                                &event_tx,
                            );
                            match action {
                                ErrorPolicy::Retry => {
                                    attempts += 1;
                                    if attempts > 3 || flow.cancelled.load(Ordering::SeqCst) {
                                        let _ = fs::remove_file(&part);
                                        skipped_files += 1;
                                        break;
                                    }
                                    thread::sleep(Duration::from_secs(1));
                                    // Reintentar desde el principio del archivo
                                    let prev = stats.current_file_bytes.swap(0, Ordering::Relaxed);
                                    stats.bytes_transferred.fetch_sub(prev, Ordering::Relaxed);
                                    continue;
                                }
                                ErrorPolicy::Skip => {
                                    let _ = fs::remove_file(&part);
                                    skipped_files += 1;
                                    break;
                                }
                                ErrorPolicy::Abort | ErrorPolicy::Ask => {
                                    let _ = fs::remove_file(&part);
                                    flow.cancelled.store(true, Ordering::SeqCst);
                                    break;
                                }
                            }
                        }
                    }
                }
            }

            // Limpieza de carpetas origen vacías si fue CopyMode::Move
            if mode == CopyMode::Move && !flow.cancelled.load(Ordering::SeqCst) {
                for dir in dirs_to_cleanup.into_iter().rev() {
                    let _ = fs::remove_dir(dir);
                }
            }

            if !flow.cancelled.load(Ordering::SeqCst) {
                stats.set_state(EngineState::Completed);
                stats.speed_bytes_per_sec.store(0, Ordering::Relaxed);
                let _ = event_tx.send(EngineEvent::Finished {
                    copied_files,
                    skipped_files,
                    total_bytes: stats.bytes_transferred.load(Ordering::Relaxed),
                    elapsed: start_time.elapsed(),
                });
            }
        });

        event_rx
    }

    /// Escaneo recursivo de árboles de directorios.
    fn scan_recursive(
        src: &Path,
        dst: &Path,
        queue: &mut VecDeque<FileTask>,
        dirs_to_cleanup: &mut Vec<PathBuf>,
        total_files: &mut usize,
        total_bytes: &mut u64,
        event_tx: &Sender<EngineEvent>,
        flow: &FlowControl,
    ) -> io::Result<()> {
        if flow.cancelled.load(Ordering::SeqCst) {
            return Ok(());
        }

        let meta = fs::symlink_metadata(src)?;
        if meta.is_dir() {
            queue.push_back(FileTask {
                source: src.to_path_buf(),
                destination: dst.to_path_buf(),
                size: 0,
                is_dir: true,
            });
            dirs_to_cleanup.push(src.to_path_buf());

            for entry in fs::read_dir(src)? {
                let entry = entry?;
                let child_src = entry.path();
                let child_dst = dst.join(entry.file_name());
                Self::scan_recursive(
                    &child_src,
                    &child_dst,
                    queue,
                    dirs_to_cleanup,
                    total_files,
                    total_bytes,
                    event_tx,
                    flow,
                )?;
            }
        } else {
            let size = meta.len();
            *total_files += 1;
            *total_bytes += size;

            queue.push_back(FileTask {
                source: src.to_path_buf(),
                destination: dst.to_path_buf(),
                size,
                is_dir: false,
            });

            if *total_files % 100 == 0 {
                let _ = event_tx.send(EngineEvent::ScanProgress {
                    files_found: *total_files,
                    total_bytes: *total_bytes,
                });
            }
        }
        Ok(())
    }

    /// Transfiere un único archivo usando el búfer alineado, preservando metadatos
    /// y aplicando control de velocidad (throttling) y pausa.
    fn transfer_single_file(
        src: &Path,
        dst: &Path,
        buffer: &mut AlignedBuffer,
        stats: &TransferStats,
        flow: &FlowControl,
        last_speed_check: &mut Instant,
        bytes_since_last_check: &mut u64,
        resume: bool,
    ) -> io::Result<bool> {
        if let Some(parent) = dst.parent() {
            fs::create_dir_all(parent)?;
        }

        let src_file = File::open(src)?;
        let src_meta = src_file.metadata()?;
        let file_len = src_meta.len();

        // Pre-asignación de espacio en disco (evita fragmentación en NTFS/ext4/APFS)
        let mut dst_file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(!resume)
            .open(dst)?;

        // Al reanudar no se preasigna: el tamaño indica lo ya copiado.
        if file_len > 0 && !resume {
            let _ = dst_file.set_len(file_len);
        }

        let mut reader = src_file;
        if resume {
            let offset = dst_file.metadata()?.len().min(file_len);
            io::Seek::seek(&mut reader, io::SeekFrom::Start(offset))?;
            io::Seek::seek(&mut dst_file, io::SeekFrom::Start(offset))?;
            stats.current_file_bytes.fetch_add(offset, Ordering::Relaxed);
            stats.bytes_transferred.fetch_add(offset, Ordering::Relaxed);
        }
        let slice = buffer.as_mut_slice();
        let mut throttle_window_start = Instant::now();
        let mut throttle_bytes_sent = 0u64;

        loop {
            if !flow.wait_if_paused(stats) {
                return Ok(false); // Cancelado
            }

            if flow.skip.load(Ordering::SeqCst) {
                return Ok(false);
            }
            let bytes_read = reader.read(slice)?;
            if bytes_read == 0 {
                break; // EOF alcanzado
            }

            dst_file.write_all(&slice[..bytes_read])?;

            // Actualización atómica de estadísticas
            let n = bytes_read as u64;
            stats.current_file_bytes.fetch_add(n, Ordering::Relaxed);
            stats.bytes_transferred.fetch_add(n, Ordering::Relaxed);
            *bytes_since_last_check += n;

            // Cálculo de velocidad cada 250 ms
            let elapsed = last_speed_check.elapsed();
            if elapsed >= Duration::from_millis(250) {
                let bps = (*bytes_since_last_check as f64 / elapsed.as_secs_f64()) as u64;
                stats.speed_bytes_per_sec.store(bps, Ordering::Relaxed);
                *bytes_since_last_check = 0;
                *last_speed_check = Instant::now();
            }

            // Control de límite de velocidad (Throttling)
            let limit = flow.speed_limit_bps.load(Ordering::Relaxed);
            if limit > 0 {
                throttle_bytes_sent += n;
                let expected_duration =
                    Duration::from_secs_f64(throttle_bytes_sent as f64 / limit as f64);
                let actual_duration = throttle_window_start.elapsed();
                if expected_duration > actual_duration {
                    thread::sleep(expected_duration - actual_duration);
                }
                if throttle_window_start.elapsed() >= Duration::from_secs(1) {
                    throttle_window_start = Instant::now();
                    throttle_bytes_sent = 0;
                }
            }
        }

        dst_file.sync_all()?;
        dst_file.set_times(fs::FileTimes::new().set_modified(src_meta.modified()?))?;
        // Preservar permisos y atributos básicos
        let _ = dst_file.set_permissions(src_meta.permissions());

        Ok(true)
    }

    /// Resuelve conflictos cuando el archivo de destino ya existe (`SCCollisionForm`).
    fn resolve_collision(
        src: &Path,
        dst: &Path,
        policy: CollisionPolicy,
        event_tx: &Sender<EngineEvent>,
    ) -> Option<(PathBuf, bool)> {
        if !dst.exists() {
            return Some((dst.to_path_buf(), false));
        }

        let effective_policy = match policy {
            CollisionPolicy::Ask => {
                let (resp_tx, resp_rx) = mpsc::channel();
                if event_tx
                    .send(EngineEvent::CollisionDetected {
                        source: src.to_path_buf(),
                        destination: dst.to_path_buf(),
                        responder: resp_tx,
                    })
                    .is_ok()
                {
                    resp_rx.recv().unwrap_or(CollisionPolicy::Skip)
                } else {
                    CollisionPolicy::Skip
                }
            }
            other => other,
        };

        match effective_policy {
            CollisionPolicy::Overwrite => Some((dst.to_path_buf(), false)),
            CollisionPolicy::Skip | CollisionPolicy::Ask => None,
            CollisionPolicy::OverwriteIfNewer => {
                let src_mod = fs::metadata(src).and_then(|m| m.modified()).ok();
                let dst_mod = fs::metadata(dst).and_then(|m| m.modified()).ok();
                match (src_mod, dst_mod) {
                    (Some(s), Some(d)) if s > d => Some((dst.to_path_buf(), false)),
                    _ => None,
                }
            }
            CollisionPolicy::AutoRename => Some((pascal::pattern_rename(dst, &pascal::Config::load().rename_new), false)),
            CollisionPolicy::Resume => {
                let have = fs::metadata(dst).ok()?.len();
                let need = fs::metadata(src).ok()?.len();
                if have == need { None } else { Some((dst.to_path_buf(), have < need)) }
            }
            CollisionPolicy::OverwriteIfDifferent => {
                let a = fs::metadata(src).ok()?;
                let b = fs::metadata(dst).ok()?;
                if a.len() == b.len() && a.modified().ok()? == b.modified().ok()? { None }
                else { Some((dst.to_path_buf(), false)) }
            }
            CollisionPolicy::RenameOld => {
                // Nunca renombrar el propio origen.
                if fs::canonicalize(src).ok()? == fs::canonicalize(dst).ok()? { return None; }
                fs::rename(dst, pascal::pattern_rename(dst, "<name>_Old<#>.<ext>")).ok()?;
                Some((dst.to_path_buf(), false))
            }
        }
    }

    /// Maneja errores de lectura/escritura (`SCCopyErrorForm`).
    fn handle_error(
        src: &Path,
        err_msg: &str,
        policy: ErrorPolicy,
        event_tx: &Sender<EngineEvent>,
    ) -> ErrorPolicy {
        if policy != ErrorPolicy::Ask {
            return policy;
        }
        let (resp_tx, resp_rx) = mpsc::channel();
        if event_tx
            .send(EngineEvent::ErrorOccurred {
                source: src.to_path_buf(),
                error_msg: err_msg.to_string(),
                responder: resp_tx,
            })
            .is_ok()
        {
            resp_rx.recv().unwrap_or(ErrorPolicy::Abort)
        } else {
            ErrorPolicy::Abort
        }
    }
}

// ============================================================================
// 6. UTILIDADES DE FORMATO Y EJEMPLO DE EJECUCIÓN (CLI / DEMO)
// ============================================================================
// 6. UTILIDADES DE FORMATO Y DISEÑO FLUENT DARK (INSPIRADO EN CAPTURAS)
// ============================================================================

fn hidden(program: &str) -> std::process::Command {
    #[allow(unused_mut)]
    let mut c = std::process::Command::new(program);
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut c, 0x0800_0000);
    c
}

fn check(ok: std::io::Result<std::process::ExitStatus>) -> std::io::Result<()> {
    if ok?.success() { return Ok(()); }
    Err(std::io::Error::new(std::io::ErrorKind::Other, "Windows rechazó el cambio"))
}

/// Menú contextual y "Enviar a", solo para el usuario actual (sin administrador).
fn integrate(add: bool) -> std::io::Result<()> {
    let exe = std::env::current_exe()?;
    let command = format!("\"{}\" \"%1\"", exe.display());
    for class in ["*", "Directory"] {
        let key = format!(r"HKCU\Software\Classes\{class}\shell\SuperCopier2");
        if add {
            check(hidden("reg").args(["add", key.as_str(), "/ve", "/d", "Copiar con SuperCopier2", "/f"]).status())?;
            let sub = format!(r"{key}\command");
            check(hidden("reg").args(["add", sub.as_str(), "/ve", "/d", command.as_str(), "/f"]).status())?;
        } else {
            // Si la clave no existe no hay nada que quitar.
            hidden("reg").args(["delete", key.as_str(), "/f"]).status()?;
        }
    }
    let action = if add {
        "$s=(New-Object -ComObject WScript.Shell).CreateShortcut($p);$s.TargetPath=$env:SC2_EXE;$s.Save()"
    } else {
        "if(Test-Path $p){Remove-Item $p}"
    };
    let script = format!(r"$p=[Environment]::GetFolderPath('SendTo')+'\SuperCopier2.lnk';{action}");
    check(hidden("powershell").args(["-NoProfile", "-Command", script.as_str()]).env("SC2_EXE", &exe).status())
}

fn powershell(script: &str, arg: &str) {
    let _ = hidden("powershell").args(["-NoProfile", "-Command", script]).env("SC2_ARG", arg).spawn();
}

fn keep_awake(on: bool) {
    #[cfg(windows)]
    {
        #[link(name = "kernel32")]
        extern "system" { fn SetThreadExecutionState(flags: u32) -> u32; }
        // Solo reinicia el temporizador de reposo; no deja el estado fijado.
        if on { unsafe { SetThreadExecutionState(0x0000_0001); } }
    }
    #[cfg(not(windows))]
    let _ = on;
}

/// Opciones elegidas en la ventana de configuración.
fn policies() -> (CollisionPolicy, ErrorPolicy) {
    let c = pascal::Config::load();
    let collision = match c.collision {
        1 => CollisionPolicy::Overwrite,
        2 => CollisionPolicy::OverwriteIfNewer,
        3 => CollisionPolicy::Skip,
        4 => CollisionPolicy::AutoRename,
        5 => CollisionPolicy::Resume,
        6 => CollisionPolicy::RenameOld,
        7 => CollisionPolicy::OverwriteIfDifferent,
        _ => CollisionPolicy::Ask,
    };
    let error = match c.on_error {
        1 => ErrorPolicy::Retry,
        2 => ErrorPolicy::Abort,
        _ => ErrorPolicy::Skip,
    };
    (collision, error)
}

fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut size = bytes as f64;
    let mut unit = 0;
    while size >= 1024.0 && unit < UNITS.len() - 1 {
        size /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{} B", bytes)
    } else {
        format!("{:.1} {}", size, UNITS[unit])
    }
}

fn format_duration_hms(secs: u64) -> String {
    let h = secs / 3600;
    let m = (secs % 3600) / 60;
    let s = secs % 60;
    if h > 0 {
        format!("{:02}h {:02}m {:02}s", h, m, s)
    } else {
        format!("{:02}m {:02}s", m, s)
    }
}

// Paleta de colores inspirada en Windows 11 Mica / Fluent Dark
struct FluentPalette;
impl FluentPalette {
    const BG_WINDOW: Color32 = Color32::from_rgb(20, 25, 34);       // #141922 Fondo principal
    const BG_CARD: Color32 = Color32::from_rgb(28, 35, 47);         // #1C232F Tarjetas y paneles
    const BG_ELEVATED: Color32 = Color32::from_rgb(36, 44, 58);     // #242C3A Botones / Inputs
    const BG_CONFLICT: Color32 = Color32::from_rgb(56, 46, 30);     // #382E1E Fila de conflicto
    const BORDER_SUBTLE: Color32 = Color32::from_rgb(48, 58, 75);   // #303A4B Bordes finos
    const TEXT_PRIMARY: Color32 = Color32::from_rgb(241, 245, 249); // #F1F5F9 Blanco suave
    const TEXT_SECONDARY: Color32 = Color32::from_rgb(148, 163, 184); // #94A3B8 Gris azulado
    const ACCENT_BLUE: Color32 = Color32::from_rgb(56, 152, 236);   // #3898EC Azul Windows 11
    const ACCENT_CYAN: Color32 = Color32::from_rgb(45, 212, 191);   // #2DD4BF Turquesa brillo barra
    const ACCENT_GREEN: Color32 = Color32::from_rgb(52, 211, 153);  // #34D399 Verde gráfica velocidad
    const ACCENT_AMBER: Color32 = Color32::from_rgb(251, 191, 36);  // #FBBF24 Alerta conflicto
    const ACCENT_RED: Color32 = Color32::from_rgb(248, 113, 113);   // #F87171 Cancelar
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BottomTab {
    Queue,
    Completed,
    Conflicts,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SpeedLimitOption {
    Unlimited,
    Mb50,
    Mb100,
    Mb250,
}

impl SpeedLimitOption {
    fn label(&self) -> &'static str {
        match self {
            Self::Unlimited => "Sin límite",
            Self::Mb50 => "50 MB/s (USB 2.0/Hub)",
            Self::Mb100 => "100 MB/s (Red/HDD)",
            Self::Mb250 => "250 MB/s (USB 3.0)",
        }
    }

    fn bytes_per_sec(&self) -> u64 {
        match self {
            Self::Unlimited => 0,
            Self::Mb50 => 50 * 1024 * 1024,
            Self::Mb100 => 100 * 1024 * 1024,
            Self::Mb250 => 250 * 1024 * 1024,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DoneAction {
    KeepAwake,
    EjectDrive,
    PlaySound,
    CloseWindow,
}

impl DoneAction {
    fn label(&self) -> &'static str {
        match self {
            Self::KeepAwake => "Mantener activo",
            Self::EjectDrive => "Expulsar unidad USB",
            Self::PlaySound => "Notificar con sonido",
            Self::CloseWindow => "Cerrar al terminar",
        }
    }
}

struct ActiveConflict {
    file_name: String,
    source: PathBuf,
    destination: PathBuf,
    responder: Sender<CollisionPolicy>,
}

struct QueueItemDisplay {
    name: String,
    size: u64,
    status: String,
}

/// Representa una sesión independiente de copia (1 por cliente / memoria USB).
pub struct CopySession {
    pub id: usize,
    pub client_ticket_name: String,
    pub engine: Arc<SuperCopierEngine>,
    pub event_rx: Option<Receiver<EngineEvent>>,
    pub copy_mode: CopyMode,

    // Rutas y metadatos
    pub pending_sources: Vec<PathBuf>,
    pub source_folder_display: String,
    pub dest_folder_input: String,
    pub dest_drive_label: String,
    pub current_file_name: String,
    pub current_file_src: String,
    pub current_file_dst: String,

    // Historial y métricas
    pub start_time: Instant,
    pub speed_history: VecDeque<f64>,
    pub peak_speed_bps: u64,
    pub speed_sum_samples: f64,
    pub speed_sample_count: u64,
    pub last_sample_time: Instant,

    // Listas para pestañas inferiores
    pub queued_items: Vec<QueueItemDisplay>,
    pub completed_items: Vec<QueueItemDisplay>,
    pub conflicts: Vec<ActiveConflict>,

    // Controles de negocio
    pub speed_limit: SpeedLimitOption,
    pub done_action: DoneAction,
    was_running: bool,
    detached: bool,
    from_paste: bool,
}

impl CopySession {
    /// Crea una nueva sesión lista para recibir archivos vía Drag & Drop.
    pub fn new_empty(id: usize, ticket_name: String, default_dest: &str) -> Self {
        let engine = Arc::new(
            SuperCopierEngine::new(CopyMode::Copy)
                .with_buffer_size(DEFAULT_BUFFER_SIZE)
                .with_collision_policy(policies().0)
                .with_error_policy(policies().1),
        );

        let mut speed_history = VecDeque::with_capacity(60);
        for _ in 0..45 {
            speed_history.push_back(0.0);
        }

        Self {
            id,
            client_ticket_name: ticket_name,
            engine,
            event_rx: None,
            copy_mode: CopyMode::Copy,
            pending_sources: Vec::new(),
            source_folder_display: "Arrastra carpetas o archivos aquí...".to_string(),
            dest_folder_input: default_dest.to_string(),
            dest_drive_label: default_dest.to_string(),
            current_file_name: "En espera de archivos (Drag & Drop)".to_string(),
            current_file_src: String::new(),
            current_file_dst: String::new(),
            start_time: Instant::now(),
            speed_history,
            peak_speed_bps: 0,
            speed_sum_samples: 0.0,
            speed_sample_count: 0,
            last_sample_time: Instant::now(),
            queued_items: Vec::new(),
            completed_items: Vec::new(),
            conflicts: Vec::new(),
            speed_limit: SpeedLimitOption::Unlimited,
            done_action: DoneAction::KeepAwake,
            was_running: false,
            detached: false,
            from_paste: false,
        }
    }

    fn is_busy(&self) -> bool {
        matches!(self.engine.stats.get_state(), EngineState::Scanning | EngineState::Running | EngineState::Paused)
    }

    /// Añade archivos arrastrados (Drag & Drop) y arranca el motor si estaba inactivo.
    pub fn enqueue_dropped_paths(&mut self, paths: Vec<PathBuf>) {
        if paths.is_empty() {
            return;
        }
        if self.dest_folder_input.trim().is_empty() {
            self.pending_sources.extend(paths);
            self.source_folder_display = format!("{} elemento(s)", self.pending_sources.len());
            self.current_file_name = "En espera: elige destino y pulsa Iniciar".to_string();
            return;
        }

        for p in &paths {
            let name = p
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("Elemento")
                .to_string();
            let size = fs::metadata(p).map(|m| m.len()).unwrap_or(0);
            self.queued_items.push(QueueItemDisplay {
                name,
                size,
                status: "En cola".to_string(),
            });
        }

        if paths.len() == 1 {
            self.source_folder_display = paths[0].to_string_lossy().to_string();
        } else {
            self.source_folder_display = format!("{} elementos seleccionados", paths.len());
        }

        let state = self.engine.stats.get_state();
        if state == EngineState::Idle
            || state == EngineState::Completed
            || state == EngineState::Cancelled
        {
            // Reiniciar motor para esta nueva tanda
            let new_engine = Arc::new(
                SuperCopierEngine::new(self.copy_mode)
                    .with_buffer_size(DEFAULT_BUFFER_SIZE)
                    .with_collision_policy(policies().0)
                    .with_error_policy(policies().1),
            );
            new_engine.set_speed_limit(self.speed_limit.bytes_per_sec());

            let dest = PathBuf::from(self.dest_folder_input.trim());
            self.dest_drive_label = dest
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(&self.dest_folder_input)
                .to_string();

            self.start_time = Instant::now();
            self.current_file_name = "Escaneando elementos arrastrados...".to_string();
            let rx = new_engine.start(paths, dest);
            self.engine = new_engine;
            self.event_rx = Some(rx);
        } else {
            // Si ya estaba copiando, guardamos para encadenar al finalizar
            self.pending_sources.extend(paths);
        }
    }

    /// Procesa eventos asíncronos provenientes del hilo de este motor.
    pub fn poll_events(&mut self) {
        let mut finished_batch = false;

        if let Some(rx) = &self.event_rx {
            while let Ok(event) = rx.try_recv() {
                match event {
                    EngineEvent::FileStarted {
                        source,
                        destination,
                        size,
                    } => {
                        let fname = source
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or("Archivo")
                            .to_string();

                        if !self.current_file_name.starts_with("Preparando")
                            && !self.current_file_name.starts_with("Escaneando")
                            && !self.current_file_name.starts_with("En espera")
                        {
                            self.completed_items.insert(
                                0,
                                QueueItemDisplay {
                                    name: self.current_file_name.clone(),
                                    size,
                                    status: "Completado".to_string(),
                                },
                            );
                        }

                        self.queued_items.retain(|item| item.name != fname);
                        self.current_file_name = fname;
                        self.current_file_src = source.to_string_lossy().to_string();
                        self.current_file_dst = destination.to_string_lossy().to_string();
                    }
                    EngineEvent::CollisionDetected {
                        source,
                        destination,
                        responder,
                    } => {
                        let file_name = destination
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or("archivo")
                            .to_string();
                        self.conflicts.push(ActiveConflict {
                            file_name,
                            source,
                            destination,
                            responder,
                        });
                    }
                    EngineEvent::Finished { .. } => {
                        if !self.current_file_name.starts_with("Preparando")
                            && !self.current_file_name.starts_with("Escaneando")
                        {
                            self.completed_items.insert(
                                0,
                                QueueItemDisplay {
                                    name: self.current_file_name.clone(),
                                    size: self.engine.stats.current_file_size.load(Ordering::Relaxed),
                                    status: "Completado".to_string(),
                                },
                            );
                        }
                        self.queued_items.clear();
                        self.current_file_name = "Transferencia finalizada con éxito".to_string();
                        finished_batch = true;
                    }
                    _ => {}
                }
            }
        }

        // Si el usuario arrastró más carpetas mientras copiaba, arrancar la siguiente tanda
        if finished_batch && !self.pending_sources.is_empty() {
            let next_batch = std::mem::take(&mut self.pending_sources);
            self.enqueue_dropped_paths(next_batch);
        }

        // Actualizar sparkline de velocidad cada 150ms
        let state = self.engine.stats.get_state();
        if state == EngineState::Running
            && self.last_sample_time.elapsed() >= Duration::from_millis(150)
        {
            let current_bps = self.engine.stats.speed_bytes_per_sec.load(Ordering::Relaxed);
            if current_bps > self.peak_speed_bps {
                self.peak_speed_bps = current_bps;
            }
            if current_bps > 0 {
                self.speed_sum_samples += current_bps as f64;
                self.speed_sample_count += 1;
            }
            if self.speed_history.len() >= 45 {
                self.speed_history.pop_front();
            }
            self.speed_history.push_back(current_bps as f64);
            self.last_sample_time = Instant::now();
        }
    }
}

pub struct SuperCopierApp {
    settings: Option<pascal::Config>,
    sessions: Vec<CopySession>,
    active_session_idx: usize,
    next_session_id: usize,
    expanded_view: bool,
    active_tab: BottomTab,
}

impl SuperCopierApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let mut visuals = egui::Visuals::dark();
        visuals.window_fill = FluentPalette::BG_WINDOW;
        visuals.panel_fill = FluentPalette::BG_WINDOW;
        visuals.widgets.noninteractive.bg_fill = FluentPalette::BG_CARD;
        visuals.widgets.inactive.bg_fill = FluentPalette::BG_ELEVATED;
        visuals.widgets.hovered.bg_fill = Color32::from_rgb(48, 59, 77);
        visuals.widgets.active.bg_fill = FluentPalette::ACCENT_BLUE;
        visuals.widgets.inactive.corner_radius = CornerRadius::same(8);
        visuals.widgets.hovered.corner_radius = CornerRadius::same(8);
        visuals.widgets.active.corner_radius = CornerRadius::same(8);
        cc.egui_ctx.set_visuals(visuals);

        multi::claim();
        // Si la captura está activada, asegura que el capturador siga en marcha.
        if capture::is_on() { let _ = capture::set(true); }
        let config = pascal::Config::load();
        let mut first = CopySession::new_empty(1, "Cliente #01".to_string(), &config.destination);
        first.copy_mode = if config.moving { CopyMode::Move } else { CopyMode::Copy };
        for option in [SpeedLimitOption::Mb50, SpeedLimitOption::Mb100, SpeedLimitOption::Mb250] {
            if option.bytes_per_sec() == config.speed_limit { first.speed_limit = option; }
        }
        let args: Vec<_> = std::env::args_os().skip(1).collect();
        if args.first().map_or(false, |a| a.to_str() == Some("--paste")) {
            if let Some(list) = args.get(1) {
                let text = fs::read_to_string(list).unwrap_or_default();
                let _ = fs::remove_file(list);
                let mut lines = text.trim_start_matches('\u{feff}').lines();
                first.dest_folder_input = lines.next().unwrap_or("").to_string();
                first.copy_mode = if lines.next() == Some("1") { CopyMode::Move } else { CopyMode::Copy };
                first.enqueue_dropped_paths(lines.map(PathBuf::from).collect());
            }
        } else if !args.is_empty() {
            // Desde el menú del Explorador nunca se empieza solo.
            first.dest_folder_input.clear();
            first.enqueue_dropped_paths(args.into_iter().map(PathBuf::from).collect());
        }

        Self {
            sessions: vec![first],
            active_session_idx: 0,
            next_session_id: 2,
            expanded_view: config.expanded,
            settings: None,
            active_tab: BottomTab::Queue,
        }
    }

    /// Dibuja la barra de progreso con degradado azul -> cian y punto brillante.
    fn draw_fluent_progress_bar(ui: &mut egui::Ui, progress: f32, height: f32, glow: bool) {
        let progress = progress.clamp(0.0, 1.0);
        let desired_size = Vec2::new(ui.available_width(), height);
        let (rect, _response) = ui.allocate_exact_size(desired_size, Sense::hover());

        if ui.is_rect_visible(rect) {
            let painter = ui.painter();
            let radius = CornerRadius::same((height / 2.0) as u8);

            // Fondo de la pista
            painter.rect_filled(rect, radius, Color32::from_rgb(38, 47, 63));

            if progress > 0.0 {
                let fill_width = (rect.width() * progress).max(height);
                let fill_rect = Rect::from_min_size(rect.min, Vec2::new(fill_width, height));

                // Malla con degradado horizontal estilo Windows 11
                let mut mesh = egui::Mesh::default();
                let left_color = FluentPalette::ACCENT_BLUE;
                let right_color = FluentPalette::ACCENT_CYAN;

                let idx = mesh.vertices.len() as u32;
                mesh.vertices.push(egui::epaint::Vertex {
                    pos: fill_rect.left_top(),
                    uv: egui::epaint::WHITE_UV,
                    color: left_color,
                });
                mesh.vertices.push(egui::epaint::Vertex {
                    pos: fill_rect.right_top(),
                    uv: egui::epaint::WHITE_UV,
                    color: right_color,
                });
                mesh.vertices.push(egui::epaint::Vertex {
                    pos: fill_rect.right_bottom(),
                    uv: egui::epaint::WHITE_UV,
                    color: right_color,
                });
                mesh.vertices.push(egui::epaint::Vertex {
                    pos: fill_rect.left_bottom(),
                    uv: egui::epaint::WHITE_UV,
                    color: left_color,
                });
                mesh.add_triangle(idx, idx + 1, idx + 2);
                mesh.add_triangle(idx, idx + 2, idx + 3);
                painter.add(egui::Shape::mesh(mesh));

                // Resplandor en la punta de avance
                if glow {
                    let tip_center = Pos2::new(fill_rect.right() - 2.0, fill_rect.center().y);
                    painter.circle_filled(
                        tip_center,
                        height * 0.95,
                        Color32::from_rgba_unmultiplied(45, 212, 191, 65),
                    );
                    painter.circle_filled(tip_center, height * 0.45, Color32::WHITE);
                }
            }
        }
    }

    /// Dibuja la minigráfica de velocidad (Sparkline verde esmeralda con área translúcida).
    fn draw_speed_sparkline(history: &VecDeque<f64>, ui: &mut egui::Ui, size: Vec2) {
        let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
        if !ui.is_rect_visible(rect) || history.len() < 2 {
            return;
        }

        let painter = ui.painter();
        let max_val = history
            .iter()
            .cloned()
            .fold(1.0_f64, f64::max)
            .max(1024.0 * 1024.0);

        let count = history.len();
        let step_x = rect.width() / (count - 1) as f32;

        let mut points = Vec::with_capacity(count);
        for (i, &val) in history.iter().enumerate() {
            let norm = (val / max_val) as f32;
            let x = rect.left() + i as f32 * step_x;
            let y = rect.bottom() - (norm * (rect.height() - 4.0)) - 2.0;
            points.push(Pos2::new(x, y));
        }

        // Relleno suave bajo la curva
        let mut fill_mesh = egui::Mesh::default();
        let top_col = Color32::from_rgba_unmultiplied(52, 211, 153, 55);
        let bot_col = Color32::from_rgba_unmultiplied(52, 211, 153, 0);

        for i in 0..points.len() - 1 {
            let p1 = points[i];
            let p2 = points[i + 1];
            let b1 = Pos2::new(p1.x, rect.bottom());
            let b2 = Pos2::new(p2.x, rect.bottom());
            let idx = fill_mesh.vertices.len() as u32;

            fill_mesh.vertices.push(egui::epaint::Vertex {
                pos: p1,
                uv: egui::epaint::WHITE_UV,
                color: top_col,
            });
            fill_mesh.vertices.push(egui::epaint::Vertex {
                pos: p2,
                uv: egui::epaint::WHITE_UV,
                color: top_col,
            });
            fill_mesh.vertices.push(egui::epaint::Vertex {
                pos: b2,
                uv: egui::epaint::WHITE_UV,
                color: bot_col,
            });
            fill_mesh.vertices.push(egui::epaint::Vertex {
                pos: b1,
                uv: egui::epaint::WHITE_UV,
                color: bot_col,
            });
            fill_mesh.add_triangle(idx, idx + 1, idx + 2);
            fill_mesh.add_triangle(idx, idx + 2, idx + 3);
        }
        painter.add(egui::Shape::mesh(fill_mesh));

        // Línea principal brillante
        painter.add(egui::Shape::line(
            points,
            Stroke::new(2.0, FluentPalette::ACCENT_GREEN),
        ));
    }

    /// Renderiza los botones de acción principales (Pausar, Omitir, Cancelar) y selectores.
    fn render_controls_bar(&mut self, ui: &mut egui::Ui) {
        let session = &mut self.sessions[self.active_session_idx];
        let state = session.engine.stats.get_state();
        let is_paused = state == EngineState::Paused;

        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;

            let pause_label = if is_paused { "▶ Reanudar" } else { "⏸ Pausar" };
            let pause_btn = egui::Button::new(
                RichText::new(pause_label)
                    .color(Color32::WHITE)
                    .strong()
                    .size(13.5),
            )
            .fill(FluentPalette::ACCENT_BLUE)
            .corner_radius(CornerRadius::same(7))
            .min_size(Vec2::new(96.0, 32.0));

            if ui.add(pause_btn).clicked() {
                if is_paused {
                    session.engine.resume();
                } else {
                    session.engine.pause();
                }
            }

            let skip_btn = egui::Button::new(
                RichText::new("⏭ Omitir")
                    .color(FluentPalette::TEXT_PRIMARY)
                    .size(13.5),
            )
            .fill(FluentPalette::BG_ELEVATED)
            .stroke(Stroke::new(1.0, FluentPalette::BORDER_SUBTLE))
            .corner_radius(CornerRadius::same(7))
            .min_size(Vec2::new(82.0, 32.0));

            if ui.add(skip_btn).clicked() {
                session.engine.skip_current();
            }

            let cancel_btn = egui::Button::new(
                RichText::new("✕ Cancelar")
                    .color(FluentPalette::ACCENT_RED)
                    .size(13.5),
            )
            .fill(Color32::from_rgb(42, 30, 37))
            .stroke(Stroke::new(1.0, Color32::from_rgb(127, 55, 62)))
            .corner_radius(CornerRadius::same(7))
            .min_size(Vec2::new(92.0, 32.0));

            if ui.add(cancel_btn).clicked() {
                session.engine.cancel();
                session.conflicts.clear();
            }

            ui.with_layout(EguiLayout::right_to_left(Align::Center), |ui| {
                let toggle_txt = if self.expanded_view {
                    "▲ Compacto"
                } else {
                    "▼ Más detalles"
                };
                if ui
                    .add(
                        egui::Button::new(
                            RichText::new(toggle_txt)
                                .color(FluentPalette::TEXT_SECONDARY)
                                .size(12.5),
                        )
                        .fill(FluentPalette::BG_ELEVATED)
                        .stroke(Stroke::new(1.0, FluentPalette::BORDER_SUBTLE))
                        .min_size(Vec2::new(105.0, 30.0)),
                    )
                    .clicked()
                {
                    self.expanded_view = !self.expanded_view;
                }

                if self.expanded_view {
                    egui::ComboBox::from_id_salt(("done_action", session.id))
                        .selected_text(
                            RichText::new(session.done_action.label())
                                .size(12.5)
                                .color(FluentPalette::TEXT_PRIMARY),
                        )
                        .width(145.0)
                        .show_ui(ui, |ui| {
                            for opt in [
                                DoneAction::KeepAwake,
                                DoneAction::EjectDrive,
                                DoneAction::PlaySound,
                                DoneAction::CloseWindow,
                            ] {
                                ui.selectable_value(&mut session.done_action, opt, opt.label());
                            }
                        });
                    ui.label(
                        RichText::new("Al terminar:")
                            .color(FluentPalette::TEXT_SECONDARY)
                            .size(12.5),
                    );
                }

                let prev_limit = session.speed_limit;
                egui::ComboBox::from_id_salt(("speed_limit", session.id))
                    .selected_text(
                        RichText::new(session.speed_limit.label())
                            .size(12.5)
                            .color(FluentPalette::TEXT_PRIMARY),
                    )
                    .width(135.0)
                    .show_ui(ui, |ui| {
                        for opt in [
                            SpeedLimitOption::Unlimited,
                            SpeedLimitOption::Mb50,
                            SpeedLimitOption::Mb100,
                            SpeedLimitOption::Mb250,
                        ] {
                            ui.selectable_value(&mut session.speed_limit, opt, opt.label());
                        }
                    });
                if prev_limit != session.speed_limit {
                    session
                        .engine
                        .set_speed_limit(session.speed_limit.bytes_per_sec());
                }
                ui.label(
                    RichText::new("Limitador:")
                        .color(FluentPalette::TEXT_SECONDARY)
                        .size(12.5),
                );
            });
        });
    }
}

impl Drop for SuperCopierApp {
    fn drop(&mut self) {
        let pasted = std::env::args_os().nth(1).map_or(false, |a| a.to_str() == Some("--paste"));
        if let Some(s) = self.sessions.get(self.active_session_idx).filter(|s| !pasted && !s.from_paste) {
            let mut config = pascal::Config::load();
            config.destination = s.dest_folder_input.clone();
            config.moving = s.copy_mode == CopyMode::Move;
            config.speed_limit = s.speed_limit.bytes_per_sec();
            config.expanded = self.expanded_view;
            let _ = config.save();
        }
        for s in &self.sessions {
            s.engine.cancel();
        }
    }
}

impl eframe::App for SuperCopierApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // 1. Actualizar eventos de TODAS las sesiones simultáneas en segundo plano
        let mut any_active = false;
        for session in &mut self.sessions {
            session.poll_events();
            let st = session.engine.stats.get_state();
            if st == EngineState::Running || st == EngineState::Scanning {
                any_active = true;
            }
        }

        let new = multi::take_new(&mut self.next_session_id);
        self.sessions.extend(new);
        for s in self.sessions.iter_mut().filter(|s| s.detached) {
            multi::floating(ctx, s);
        }
        ctx.request_repaint_after(Duration::from_millis(500));
        if !self.sessions[self.active_session_idx].conflicts.is_empty() {
            self.expanded_view = true;
        }
        for s in &mut self.sessions {
            let state = s.engine.stats.get_state();
            let running = matches!(state, EngineState::Running | EngineState::Scanning | EngineState::Paused);
            keep_awake(running && s.done_action == DoneAction::KeepAwake);
            if running { s.was_running = true; }
            if state == EngineState::Completed && s.was_running && s.pending_sources.is_empty() {
                s.was_running = false;
                match s.done_action {
                    DoneAction::KeepAwake => {}
                    DoneAction::PlaySound => powershell("[console]::beep(880,600)", ""),
                    DoneAction::EjectDrive => powershell("(New-Object -ComObject Shell.Application).NameSpace(17).ParseName($env:SC2_ARG).InvokeVerb('Eject');Start-Sleep 3", s.dest_folder_input.get(..2).unwrap_or("")),
                    DoneAction::CloseWindow => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
                }
            }
        }
        if let Some(c) = &mut self.settings {
            let (mut open, mut close) = (true, false);
            egui::Window::new("Configuración").open(&mut open).collapsible(false).show(ctx, |ui| {
                ui.label("Si el archivo ya existe:");
                for (i, text) in ["Preguntar", "Sobrescribir", "Si es más nuevo", "Omitir", "Renombrar", "Reanudar", "Renombrar viejo", "Reemplazar si es diferente"].iter().enumerate() {
                    ui.radio_value(&mut c.collision, i as u8, *text);
                }
                ui.label("Si hay un error:");
                for (i, text) in ["Omitir", "Reintentar (3 veces)", "Cancelar"].iter().enumerate() {
                    ui.radio_value(&mut c.on_error, i as u8, *text);
                }
                ui.label("Patrón de renombrado:");
                ui.text_edit_singleline(&mut c.rename_new);
                if ui.button("Guardar").clicked() { close = c.save().is_ok(); }
                ui.separator();
                ui.weak("SuperCopier2 en Rust • Licencia GPL");
                ui.weak("Se aplica a las próximas copias.");
            });
            if !open || close { self.settings = None; }
        }
        if any_active {
            ctx.request_repaint_after(Duration::from_millis(16));
        }

        // 2. Detección nativa de Drag & Drop (Archivos/Carpetas soltados en la ventana)
        let dropped_files = ctx.input(|i| i.raw.dropped_files.clone());
        if !dropped_files.is_empty() {
            let paths: Vec<PathBuf> = dropped_files
                .into_iter()
                .filter_map(|f| f.path)
                .collect();
            if !paths.is_empty() {
                self.sessions[self.active_session_idx].enqueue_dropped_paths(paths);
            }
        }
        let is_hovering_files = ctx.input(|i| !i.raw.hovered_files.is_empty());

        // Extracción de métricas de la sesión activa
        let (
            total_bytes,
            done_bytes,
            cur_size,
            cur_done,
            total_files,
            files_done,
            speed_bps,
            eta_secs,
            elapsed_secs,
        ) = {
            let s = &self.sessions[self.active_session_idx];
            (
                s.engine.stats.total_bytes.load(Ordering::Relaxed),
                s.engine.stats.bytes_transferred.load(Ordering::Relaxed),
                s.engine.stats.current_file_size.load(Ordering::Relaxed),
                s.engine.stats.current_file_bytes.load(Ordering::Relaxed),
                s.engine.stats.total_files.load(Ordering::Relaxed),
                s.engine.stats.files_processed.load(Ordering::Relaxed),
                s.engine.stats.speed_bytes_per_sec.load(Ordering::Relaxed),
                s.engine.stats.eta_seconds().unwrap_or(0),
                s.start_time.elapsed().as_secs(),
            )
        };

        let global_pct = if total_bytes > 0 {
            (done_bytes as f32 / total_bytes as f32).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let file_pct = if cur_size > 0 {
            (cur_done as f32 / cur_size as f32).clamp(0.0, 1.0)
        } else {
            0.0
        };

        egui::CentralPanel::default()
            .frame(
                Frame::new()
                    .fill(FluentPalette::BG_WINDOW)
                    .inner_margin(Margin::same(8)),
            )
            .show(ctx, |ui| {
                // ============================================================
                // BARRA DE PESTAÑAS MULTI-CLIENTE (Estación de Trabajo)
                // ============================================================
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    let mut session_to_close: Option<usize> = None;

                    for (idx, sess) in self.sessions.iter().enumerate() {
                        let is_selected = idx == self.active_session_idx;
                        let s_pct = (sess.engine.stats.global_progress()) as u32;
                        let s_state = sess.engine.stats.get_state();

                        let status_dot = match s_state {
                            EngineState::Running => "🟢",
                            EngineState::Paused => "🟡",
                            EngineState::Completed => "🔵",
                            _ => "⚪",
                        };

                        let bg = if is_selected {
                            FluentPalette::BG_CARD
                        } else {
                            Color32::from_rgb(16, 20, 28)
                        };
                        let border = if is_selected {
                            FluentPalette::ACCENT_BLUE
                        } else {
                            FluentPalette::BORDER_SUBTLE
                        };

                        Frame::new()
                            .fill(bg)
                            .stroke(Stroke::new(1.0, border))
                            .corner_radius(CornerRadius::same(8))
                            .inner_margin(Margin::symmetric(10, 5))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    let tab_text =
                                        format!("{} {} ({}%)", status_dot, sess.client_ticket_name, s_pct);
                                    if ui
                                        .add(
                                            egui::Button::new(
                                                RichText::new(tab_text)
                                                    .color(if is_selected {
                                                        FluentPalette::TEXT_PRIMARY
                                                    } else {
                                                        FluentPalette::TEXT_SECONDARY
                                                    })
                                                    .size(12.0)
                                                    .strong(),
                                            )
                                            .frame(false),
                                        )
                                        .clicked()
                                    {
                                        self.active_session_idx = idx;
                                    }

                                    if self.sessions.len() > 1
                                        && ui
                                            .add(
                                                egui::Button::new(
                                                    RichText::new("✕")
                                                        .size(10.5)
                                                        .color(FluentPalette::TEXT_SECONDARY),
                                                )
                                                .frame(false),
                                            )
                                            .clicked()
                                    {
                                        session_to_close = Some(idx);
                                    }
                                });
                            });
                    }

                    // Botón "+ Nueva Sesión" para atender otro cliente
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("+ Nuevo Cliente")
                                    .color(FluentPalette::ACCENT_CYAN)
                                    .size(12.0)
                                    .strong(),
                            )
                            .fill(FluentPalette::BG_ELEVATED)
                            .stroke(Stroke::new(1.0, FluentPalette::BORDER_SUBTLE))
                            .corner_radius(CornerRadius::same(8))
                            .min_size(Vec2::new(105.0, 28.0)),
                        )
                        .clicked()
                    {
                        let id = self.next_session_id;
                        self.next_session_id += 1;
                        let dest_str = String::new();
                        self.sessions.push(CopySession::new_empty(
                            id,
                            format!("Cliente #{:02} • USB", id),
                            &dest_str,
                        ));
                        self.active_session_idx = self.sessions.len() - 1;
                    }

                    if let Some(close_idx) = session_to_close {
                        self.sessions[close_idx].engine.cancel();
                        self.sessions.remove(close_idx);
                        if self.active_session_idx >= self.sessions.len() {
                            self.active_session_idx = self.sessions.len().saturating_sub(1);
                        }
                    }
                });

                ui.add_space(3.0);

                // ============================================================
                // CABECERA SUPERIOR (Estado + Destino Editable + Ticket)
                // ============================================================
                ui.horizontal(|ui| {
                    let s = &mut self.sessions[self.active_session_idx];

                    Frame::new()
                        .fill(FluentPalette::ACCENT_BLUE)
                        .corner_radius(CornerRadius::same(6))
                        .inner_margin(Margin::symmetric(7, 4))
                        .show(ui, |ui| {
                            ui.label(RichText::new("⚡").color(Color32::WHITE).strong());
                        });

                    ui.label(
                        RichText::new(format!(
                            "SuperCopier • {} — {:.0}%",
                            s.dest_drive_label,
                            global_pct * 100.0
                        ))
                        .color(FluentPalette::TEXT_PRIMARY)
                        .size(14.5)
                        .strong(),
                    );

                    ui.with_layout(EguiLayout::right_to_left(Align::Center), |ui| {
                        // Ticket editable del cliente
                        Frame::new()
                            .fill(FluentPalette::BG_ELEVATED)
                            .stroke(Stroke::new(1.0, FluentPalette::BORDER_SUBTLE))
                            .corner_radius(CornerRadius::same(6))
                            .inner_margin(Margin::symmetric(8, 3))
                            .show(ui, |ui| {
                                ui.add(
                                    egui::TextEdit::singleline(&mut s.client_ticket_name)
                                        .desired_width(155.0)
                                        .frame(false)
                                        .font(FontId::proportional(12.0)),
                                );
                            });

                        // Selector Copiar / Mover
                        egui::ComboBox::from_id_salt(("copy_mode", s.id))
                            .selected_text(
                                RichText::new(if s.copy_mode == CopyMode::Copy {
                                    "📋 Copiar"
                                } else {
                                    "✂ Mover"
                                })
                                .size(12.0),
                            )
                            .width(85.0)
                            .show_ui(ui, |ui| {
                                ui.selectable_value(&mut s.copy_mode, CopyMode::Copy, "📋 Copiar");
                                ui.selectable_value(&mut s.copy_mode, CopyMode::Move, "✂ Mover");
                            });
                    });
                });

                ui.add_space(3.0);

                let mut join_all = false;
                ui.horizontal_wrapped(|ui| {
                    let s = &mut self.sessions[self.active_session_idx];
                    if ui.button("+ Archivos").clicked() {
                        if let Some(f) = rfd::FileDialog::new().pick_files() { s.enqueue_dropped_paths(f); }
                    }
                    if ui.button("+ Carpeta").clicked() {
                        if let Some(f) = rfd::FileDialog::new().pick_folder() { s.enqueue_dropped_paths(vec![f]); }
                    }
                    if ui.button("Destino…").clicked() {
                        if let Some(d) = rfd::FileDialog::new().pick_folder() { s.dest_folder_input = d.display().to_string(); }
                    }
                    let busy = matches!(s.engine.stats.get_state(), EngineState::Running | EngineState::Scanning | EngineState::Paused);
                    let ready = !busy && !s.pending_sources.is_empty() && !s.dest_folder_input.trim().is_empty();
                    if ui.add_enabled(ready, egui::Button::new("▶ Iniciar")).clicked() {
                        let paths = std::mem::take(&mut s.pending_sources);
                        s.enqueue_dropped_paths(paths);
                    }
                    if ui.button("Separar").clicked() { s.detached = true; }
                    if ui.button("Juntar todas").clicked() { join_all = true; }
                    let on = capture::is_on();
                    if ui.selectable_label(on, "Capturar Ctrl+V").clicked() {
                        if let Err(e) = capture::set(!on) { s.source_folder_display = e.to_string(); }
                    }
                    if ui.button("⚙ Opciones").clicked() { self.settings = Some(pascal::Config::load()); }
                    for (text, add) in [("Integrar", true), ("Quitar integración", false)] {
                        if ui.button(text).clicked() {
                            s.source_folder_display = match integrate(add) {
                                Ok(()) => "Explorador actualizado".to_string(),
                                Err(e) => e.to_string(),
                            };
                        }
                    }
                });

                if join_all {
                    for s in &mut self.sessions { s.detached = false; }
                }

                if self.expanded_view {
                    // ========================================================
                    // MODO EXPANDIDO (Inspirado en Imagen 1)
                    // ========================================================
                    ui.horizontal(|ui| {
                        let s = &mut self.sessions[self.active_session_idx];
                        ui.label(
                            RichText::new(format!("Copiando {} elementos a:", total_files))
                                .color(FluentPalette::TEXT_PRIMARY)
                                .size(17.5)
                                .strong(),
                        );
                        Frame::new()
                            .fill(FluentPalette::BG_ELEVATED)
                            .stroke(Stroke::new(1.0, FluentPalette::BORDER_SUBTLE))
                            .corner_radius(CornerRadius::same(6))
                            .inner_margin(Margin::symmetric(8, 3))
                            .show(ui, |ui| {
                                ui.add(
                                    egui::TextEdit::singleline(&mut s.dest_folder_input)
                                        .desired_width(240.0)
                                        .frame(false)
                                        .font(FontId::monospace(12.5)),
                                );
                            });
                    });

                    {
                        let s = &self.sessions[self.active_session_idx];
                        ui.label(
                            RichText::new(format!(
                                "Origen: {}  (💡 Arrastra carpetas o archivos sobre esta ventana para añadirlos)",
                                s.source_folder_display
                            ))
                            .color(FluentPalette::TEXT_SECONDARY)
                            .size(12.0),
                        );
                    }

                    ui.add_space(3.0);

                    // Tarjeta del archivo actual y doble barra de progreso
                    Frame::new()
                        .fill(FluentPalette::BG_CARD)
                        .stroke(Stroke::new(1.0, FluentPalette::BORDER_SUBTLE))
                        .corner_radius(CornerRadius::same(10))
                        .inner_margin(Margin::same(7))
                        .show(ui, |ui| {
                            let s = &self.sessions[self.active_session_idx];
                            ui.horizontal(|ui| {
                                Frame::new()
                                    .fill(Color32::from_rgb(56, 48, 86))
                                    .corner_radius(CornerRadius::same(6))
                                    .inner_margin(Margin::symmetric(8, 6))
                                    .show(ui, |ui| {
                                        ui.label(RichText::new("🎬").size(16.0));
                                    });
                                ui.vertical(|ui| {
                                    ui.label(
                                        RichText::new(&s.current_file_name)
                                            .color(FluentPalette::TEXT_PRIMARY)
                                            .size(14.5)
                                            .strong(),
                                    );
                                    ui.label(
                                        RichText::new(format!(
                                            "{}  →  {}",
                                            s.current_file_src, s.current_file_dst
                                        ))
                                        .color(FluentPalette::TEXT_SECONDARY)
                                        .size(11.5),
                                    );
                                });
                            });

                            ui.add_space(3.0);
                            Self::draw_fluent_progress_bar(ui, global_pct, 9.0, true);
                            ui.add_space(1.0);
                            Self::draw_fluent_progress_bar(ui, file_pct, 4.0, false);
                            ui.add_space(2.0);

                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(format!(
                                        "Progreso Total: {:.0}% ({} de {})",
                                        global_pct * 100.0,
                                        format_bytes(done_bytes),
                                        format_bytes(total_bytes)
                                    ))
                                    .color(FluentPalette::TEXT_PRIMARY)
                                    .size(12.5),
                                );
                                ui.with_layout(EguiLayout::right_to_left(Align::Center), |ui| {
                                    ui.label(
                                        RichText::new(format!(
                                            "Archivo Actual: {:.0}% ({} de {})",
                                            file_pct * 100.0,
                                            format_bytes(cur_done),
                                            format_bytes(cur_size)
                                        ))
                                        .color(FluentPalette::TEXT_SECONDARY)
                                        .size(12.5),
                                    );
                                });
                            });
                        });

                    ui.add_space(3.0);

                    // Fila de 3 Tarjetas de Métricas
                    ui.columns(3, |cols| {
                        let s = &self.sessions[self.active_session_idx];

                        Frame::new()
                            .fill(FluentPalette::BG_CARD)
                            .stroke(Stroke::new(1.0, FluentPalette::BORDER_SUBTLE))
                            .corner_radius(CornerRadius::same(10))
                            .inner_margin(Margin::same(6))
                            .show(&mut cols[0], |ui| {
                                ui.set_min_height(72.0);
                                ui.label(
                                    RichText::new(format!("{}/s", format_bytes(speed_bps)))
                                        .color(FluentPalette::TEXT_PRIMARY)
                                        .size(20.0)
                                        .strong(),
                                );
                                Self::draw_speed_sparkline(
                                    &s.speed_history,
                                    ui,
                                    Vec2::new(ui.available_width(), 24.0),
                                );
                                let avg_bps = if s.speed_sample_count > 0 {
                                    (s.speed_sum_samples / s.speed_sample_count as f64) as u64
                                } else {
                                    speed_bps
                                };
                                ui.label(
                                    RichText::new(format!(
                                        "Media: {}/s • Pico: {}/s",
                                        format_bytes(avg_bps),
                                        format_bytes(s.peak_speed_bps)
                                    ))
                                    .color(FluentPalette::TEXT_SECONDARY)
                                    .size(11.0),
                                );
                            });

                        Frame::new()
                            .fill(FluentPalette::BG_CARD)
                            .stroke(Stroke::new(1.0, FluentPalette::BORDER_SUBTLE))
                            .corner_radius(CornerRadius::same(10))
                            .inner_margin(Margin::same(6))
                            .show(&mut cols[1], |ui| {
                                ui.set_min_height(72.0);
                                ui.label(
                                    RichText::new(format_duration_hms(eta_secs))
                                        .color(FluentPalette::TEXT_PRIMARY)
                                        .size(20.0)
                                        .strong(),
                                );
                                ui.add_space(4.0);
                                ui.label(
                                    RichText::new(format!(
                                        "Transcurrido: {} • Total: ~{}",
                                        format_duration_hms(elapsed_secs),
                                        format_duration_hms(elapsed_secs + eta_secs)
                                    ))
                                    .color(FluentPalette::TEXT_SECONDARY)
                                    .size(11.0),
                                );
                            });

                        Frame::new()
                            .fill(FluentPalette::BG_CARD)
                            .stroke(Stroke::new(1.0, FluentPalette::BORDER_SUBTLE))
                            .corner_radius(CornerRadius::same(10))
                            .inner_margin(Margin::same(6))
                            .show(&mut cols[2], |ui| {
                                ui.set_min_height(72.0);
                                ui.label(
                                    RichText::new(format!("{} / {} archivos", files_done, total_files))
                                        .color(FluentPalette::TEXT_PRIMARY)
                                        .size(20.0)
                                        .strong(),
                                );
                                ui.add_space(4.0);
                                let rem_files = total_files.saturating_sub(files_done);
                                let rem_bytes = total_bytes.saturating_sub(done_bytes);
                                ui.label(
                                    RichText::new(format!(
                                        "Restantes: {} • Cola: {}",
                                        rem_files,
                                        format_bytes(rem_bytes)
                                    ))
                                    .color(FluentPalette::TEXT_SECONDARY)
                                    .size(11.0),
                                );
                            });
                    });

                    ui.add_space(3.0);
                    self.render_controls_bar(ui);
                    ui.add_space(3.0);

                    // ========================================================
                    // PANEL INFERIOR CON PESTAÑAS (Cola / Completados / Conflictos)
                    // ========================================================
                    Frame::new()
                        .fill(FluentPalette::BG_CARD)
                        .stroke(Stroke::new(1.0, FluentPalette::BORDER_SUBTLE))
                        .corner_radius(CornerRadius::same(10))
                        .inner_margin(Margin::same(6))
                        .show(ui, |ui| {
                            let s = &mut self.sessions[self.active_session_idx];

                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 16.0;

                                let q_label = format!("Cola ({})", s.engine.queue.lock().unwrap().iter().filter(|t| !t.is_dir).count());
                                if ui
                                    .selectable_label(
                                        self.active_tab == BottomTab::Queue,
                                        RichText::new(q_label).size(13.0).strong(),
                                    )
                                    .clicked()
                                {
                                    self.active_tab = BottomTab::Queue;
                                }

                                let c_label = format!("Completados ({})", s.completed_items.len());
                                if ui
                                    .selectable_label(
                                        self.active_tab == BottomTab::Completed,
                                        RichText::new(c_label).size(13.0).strong(),
                                    )
                                    .clicked()
                                {
                                    self.active_tab = BottomTab::Completed;
                                }

                                let conf_color = if !s.conflicts.is_empty() {
                                    FluentPalette::ACCENT_AMBER
                                } else {
                                    FluentPalette::TEXT_SECONDARY
                                };
                                let conf_label = if s.conflicts.is_empty() {
                                    "Conflictos (0)".to_string()
                                } else {
                                    format!("Conflictos ({}) ⚠", s.conflicts.len())
                                };
                                if ui
                                    .selectable_label(
                                        self.active_tab == BottomTab::Conflicts,
                                        RichText::new(conf_label)
                                            .color(conf_color)
                                            .size(13.0)
                                            .strong(),
                                    )
                                    .clicked()
                                {
                                    self.active_tab = BottomTab::Conflicts;
                                }
                            });

                            ui.separator();

                            let mut resolved_indices = Vec::new();
                            for (idx, conflict) in s.conflicts.iter().enumerate() {
                                Frame::new()
                                    .fill(FluentPalette::BG_CONFLICT)
                                    .stroke(Stroke::new(1.0, Color32::from_rgb(133, 100, 38)))
                                    .corner_radius(CornerRadius::same(6))
                                    .inner_margin(Margin::symmetric(10, 6))
                                    .show(ui, |ui| {
                                        ui.horizontal(|ui| {
                                            ui.label(
                                                RichText::new("⚠")
                                                    .color(FluentPalette::ACCENT_AMBER),
                                            );
                                            ui.label(
                                                RichText::new(&conflict.file_name)
                                                    .color(FluentPalette::TEXT_PRIMARY)
                                                    .strong(),
                                            );
                                            ui.label(
                                                RichText::new("(El archivo ya existe)")
                                                    .color(FluentPalette::ACCENT_AMBER)
                                                    .size(12.0),
                                            );

                                            ui.with_layout(
                                                EguiLayout::right_to_left(Align::Center),
                                                |ui| {
                                                    if ui.small_button("Omitir").clicked() {
                                                        let _ = conflict
                                                            .responder
                                                            .send(CollisionPolicy::Skip);
                                                        resolved_indices.push(idx);
                                                    }
                                                    if ui.small_button("Renombrar").clicked() {
                                                        let _ = conflict
                                                            .responder
                                                            .send(CollisionPolicy::AutoRename);
                                                        resolved_indices.push(idx);
                                                    }
                                                    ui.menu_button("Siempre…", |ui| {
                                                        for (text, policy) in [
                                                            ("Saltar siempre", CollisionPolicy::Skip),
                                                            ("Renombrar siempre", CollisionPolicy::AutoRename),
                                                            ("Renombrar viejo siempre", CollisionPolicy::RenameOld),
                                                            ("Reemplazar siempre", CollisionPolicy::Overwrite),
                                                            ("Reemplazar si es diferente", CollisionPolicy::OverwriteIfDifferent),
                                                            ("Reemplazar si es más nuevo", CollisionPolicy::OverwriteIfNewer),
                                                            ("Reanudar siempre", CollisionPolicy::Resume),
                                                        ] {
                                                            if ui.button(text).clicked() {
                                                                *s.engine.always.lock().unwrap() = Some(policy);
                                                                let _ = conflict.responder.send(policy);
                                                                resolved_indices.push(idx);
                                                                ui.close_menu();
                                                            }
                                                        }
                                                    });
                                                    for (text, policy) in [("Reanudar", CollisionPolicy::Resume), ("Renombrar viejo", CollisionPolicy::RenameOld), ("Si es diferente", CollisionPolicy::OverwriteIfDifferent)] {
                                                        if ui.small_button(text).clicked() {
                                                            let _ = conflict.responder.send(policy);
                                                            resolved_indices.push(idx);
                                                        }
                                                    }
                                                    if ui.small_button("Reemplazar").clicked() {
                                                        let _ = conflict
                                                            .responder
                                                            .send(CollisionPolicy::Overwrite);
                                                        resolved_indices.push(idx);
                                                    }
                                                },
                                            );
                                        });
                                    });
                                ui.add_space(1.0);
                            }
                            for idx in resolved_indices.into_iter().rev() {
                                s.conflicts.remove(idx);
                            }

                            egui::ScrollArea::vertical()
                                .max_height(120.0)
                                .show(ui, |ui| match self.active_tab {
                                    BottomTab::Queue => filelist::queue_ui(ui, s),
                                    BottomTab::Completed => {
                                        for item in &s.completed_items {
                                            ui.horizontal(|ui| {
                                                ui.label(
                                                    RichText::new("✔")
                                                        .color(FluentPalette::ACCENT_GREEN),
                                                );
                                                ui.label(
                                                    RichText::new(&item.name)
                                                        .color(FluentPalette::TEXT_PRIMARY),
                                                );
                                                ui.with_layout(
                                                    EguiLayout::right_to_left(Align::Center),
                                                    |ui| {
                                                        ui.label(
                                                            RichText::new("Completado")
                                                                .color(FluentPalette::ACCENT_GREEN)
                                                                .size(12.0),
                                                        );
                                                    },
                                                );
                                            });
                                            ui.add_space(1.0);
                                        }
                                    }
                                    BottomTab::Conflicts => {
                                        if s.conflicts.is_empty() {
                                            ui.label(
                                                RichText::new("No hay conflictos pendientes.")
                                                    .color(FluentPalette::TEXT_SECONDARY),
                                            );
                                        }
                                    }
                                });
                        });

                    ui.add_space(2.0);
                    ui.label(
                        RichText::new(format!(
                            "Motor Rust • Búfer: {} • Sesiones Activas: {} • Transferencia Actual: {}",
                            format_bytes(DEFAULT_BUFFER_SIZE as u64),
                            self.sessions.len(),
                            format_bytes(total_bytes)
                        ))
                        .color(FluentPalette::TEXT_SECONDARY)
                        .size(11.5),
                    );
                } else {
                    // ========================================================
                    // MODO COMPACTO (Inspirado exactamente en Imagen 2)
                    // ========================================================
                    Frame::new()
                        .fill(FluentPalette::BG_CARD)
                        .stroke(Stroke::new(1.0, FluentPalette::BORDER_SUBTLE))
                        .corner_radius(CornerRadius::same(10))
                        .inner_margin(Margin::same(7))
                        .show(ui, |ui| {
                            let s = &self.sessions[self.active_session_idx];
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("🎬").size(16.0));
                                ui.label(
                                    RichText::new(&s.current_file_name)
                                        .color(FluentPalette::TEXT_PRIMARY)
                                        .size(15.0)
                                        .strong(),
                                );
                            });

                            ui.label(
                                RichText::new(format!(
                                    "De: {}  →  A: {}",
                                    s.source_folder_display, s.dest_folder_input
                                ))
                                .color(FluentPalette::TEXT_SECONDARY)
                                .size(12.0),
                            );
                            ui.label(
                                RichText::new(format!(
                                    "{} de {} archivos • {} de {}",
                                    files_done,
                                    total_files,
                                    format_bytes(done_bytes),
                                    format_bytes(total_bytes)
                                ))
                                .color(FluentPalette::TEXT_SECONDARY)
                                .size(12.0),
                            );

                            ui.add_space(3.0);

                            ui.horizontal(|ui| {
                                ui.allocate_ui(
                                    Vec2::new(ui.available_width() - 48.0, 12.0),
                                    |ui| {
                                        Self::draw_fluent_progress_bar(ui, global_pct, 9.0, true);
                                    },
                                );
                                ui.label(
                                    RichText::new(format!("{:.0}%", global_pct * 100.0))
                                        .color(FluentPalette::TEXT_PRIMARY)
                                        .strong(),
                                );
                            });

                            ui.add_space(1.0);

                            ui.horizontal(|ui| {
                                ui.allocate_ui(
                                    Vec2::new(ui.available_width() - 125.0, 8.0),
                                    |ui| {
                                        Self::draw_fluent_progress_bar(ui, file_pct, 4.0, false);
                                    },
                                );
                                ui.label(
                                    RichText::new(format!(
                                        "Archivo actual: {:.0}%",
                                        file_pct * 100.0
                                    ))
                                    .color(FluentPalette::TEXT_SECONDARY)
                                    .size(11.5),
                                );
                            });

                            ui.add_space(4.0);

                            ui.columns(3, |cols| {
                                Frame::new()
                                    .fill(FluentPalette::BG_WINDOW)
                                    .stroke(Stroke::new(1.0, FluentPalette::BORDER_SUBTLE))
                                    .corner_radius(CornerRadius::same(8))
                                    .inner_margin(Margin::symmetric(10, 6))
                                    .show(&mut cols[0], |ui| {
                                        ui.horizontal(|ui| {
                                            ui.label(
                                                RichText::new(format!(
                                                    "⚡ {}/s",
                                                    format_bytes(speed_bps)
                                                ))
                                                .color(FluentPalette::TEXT_PRIMARY)
                                                .size(13.0)
                                                .strong(),
                                            );
                                            Self::draw_speed_sparkline(
                                                &s.speed_history,
                                                ui,
                                                Vec2::new(65.0, 18.0),
                                            );
                                        });
                                    });

                                Frame::new()
                                    .fill(FluentPalette::BG_WINDOW)
                                    .stroke(Stroke::new(1.0, FluentPalette::BORDER_SUBTLE))
                                    .corner_radius(CornerRadius::same(8))
                                    .inner_margin(Margin::symmetric(10, 6))
                                    .show(&mut cols[1], |ui| {
                                        ui.label(
                                            RichText::new(format!(
                                                "⏱ {} restantes",
                                                format_duration_hms(eta_secs)
                                            ))
                                            .color(FluentPalette::TEXT_PRIMARY)
                                            .size(13.0),
                                        );
                                    });

                                Frame::new()
                                    .fill(FluentPalette::BG_WINDOW)
                                    .stroke(Stroke::new(1.0, FluentPalette::BORDER_SUBTLE))
                                    .corner_radius(CornerRadius::same(8))
                                    .inner_margin(Margin::symmetric(10, 6))
                                    .show(&mut cols[2], |ui| {
                                        ui.label(
                                            RichText::new(format!(
                                                "📦 {} / {}",
                                                format_bytes(done_bytes),
                                                format_bytes(total_bytes)
                                            ))
                                            .color(FluentPalette::TEXT_PRIMARY)
                                            .size(13.0),
                                        );
                                    });
                            });
                        });

                    ui.add_space(4.0);
                    self.render_controls_bar(ui);
                }

                // ============================================================
                // OVERLAY LUMINOSO AL ARRASTRAR ARCHIVOS (DRAG & DROP)
                // ============================================================
                if is_hovering_files {
                    let screen_rect = ui.max_rect();
                    let painter = ui.painter();
                    painter.rect_filled(
                        screen_rect,
                        CornerRadius::same(12),
                        Color32::from_rgba_unmultiplied(15, 23, 42, 215),
                    );
                    painter.rect_stroke(
                        screen_rect.shrink(6.0),
                        CornerRadius::same(12),
                        Stroke::new(2.0, FluentPalette::ACCENT_CYAN),
                        StrokeKind::Inside,
                    );
                    let ticket = &self.sessions[self.active_session_idx].client_ticket_name;
                    painter.text(
                        screen_rect.center(),
                        egui::Align2::CENTER_CENTER,
                        format!("📥 Suelta aquí para añadir a:\n{}", ticket),
                        FontId::proportional(20.0),
                        Color32::WHITE,
                    );
                }
            });
    }
}

// ============================================================================
// 7. PUNTO DE ENTRADA DE LA APLICACIÓN NATIVA
// ============================================================================

fn main() -> eframe::Result<()> {
    if std::env::args_os().nth(1).map_or(false, |a| a.to_str() == Some("--listen")) {
        capture::listen();
        return Ok(());
    }
    if std::env::args_os().nth(1).map_or(false, |a| a.to_str() == Some("--pastehere")) {
        if let Some(dest) = std::env::args_os().nth(2) {
            capture::paste_here(&dest.to_string_lossy());
        }
        return Ok(());
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("SuperCopier2 Rust — Gestión Profesional de Copias")
            .with_inner_size([540.0, 360.0])
            .with_min_inner_size([480.0, 220.0]),
        ..Default::default()
    };

    eframe::run_native(
        "SuperCopier2 Rust",
        options,
        Box::new(|cc| {
            cc.egui_ctx.set_zoom_factor(0.72);
            Ok(Box::new(SuperCopierApp::new(cc)))
        }),
    )
}