//! SCFileList: edición, guardado y carga de la lista de copia.
use eframe::egui;
use super::{CopyMode, CopySession, FileTask, SuperCopierEngine};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::Arc;

enum Action { First(usize), Up(usize), Down(usize), Last(usize), Remove(usize) }

fn save(s: &CopySession) -> std::io::Result<()> {
    let Some(file) = rfd::FileDialog::new().add_filter("Lista", &["scl"]).set_file_name("lista.scl").save_file() else {
        return Ok(());
    };
    let text: String = s.engine.queue.lock().unwrap().iter()
        .filter(|t| !t.is_dir)
        .map(|t| format!("{}\t{}\n", t.source.display(), t.destination.display()))
        .collect();
    fs::write(file, text)
}

fn load(s: &mut CopySession) -> std::io::Result<()> {
    let Some(file) = rfd::FileDialog::new().add_filter("Lista", &["scl"]).pick_file() else {
        return Ok(());
    };
    let tasks: Vec<FileTask> = fs::read_to_string(file)?.lines()
        .filter_map(|line| {
            let (src, dst) = line.split_once('\t')?;
            let meta = fs::metadata(src).ok()?;
            let (source, destination) = (PathBuf::from(src), PathBuf::from(dst));
            if !meta.is_file() || !destination.is_absolute() { return None; }
            Some(FileTask { source, destination, size: meta.len(), is_dir: false })
        })
        .collect();
    if tasks.is_empty() { return Ok(()); }
    if s.is_busy() {
        // Durante el escaneo el motor calcula los totales al terminar.
        if s.engine.stats.get_state() != super::EngineState::Scanning {
            for t in &tasks {
                s.engine.stats.total_bytes.fetch_add(t.size, Relaxed);
                s.engine.stats.total_files.fetch_add(1, Relaxed);
            }
        }
        s.engine.queue.lock().unwrap().extend(tasks);
    } else {
        let mode: CopyMode = s.copy_mode;
        let engine = Arc::new(SuperCopierEngine::new(mode)
            .with_collision_policy(super::CollisionPolicy::Ask)
            .with_error_policy(super::ErrorPolicy::Skip));
        engine.set_speed_limit(s.speed_limit.bytes_per_sec());
        engine.queue.lock().unwrap().extend(tasks);
        s.event_rx = Some(engine.start(Vec::new(), PathBuf::new()));
        s.engine = engine;
        s.start_time = std::time::Instant::now();
        s.current_file_name = "Escaneando lista...".to_string();
    }
    Ok(())
}

pub fn queue_ui(ui: &mut egui::Ui, s: &mut CopySession) {
    ui.horizontal(|ui| {
        let result = if ui.button("Guardar lista").clicked() {
            save(s)
        } else if ui.button("Cargar lista").clicked() {
            load(s)
        } else {
            Ok(())
        };
        if let Err(e) = result { s.source_folder_display = e.to_string(); }
    });

    // Elementos añadidos que aún no han empezado.
    let mut drop_pending = None;
    for (i, p) in s.pending_sources.iter().enumerate() {
        ui.horizontal(|ui| {
            if ui.small_button("✕").clicked() { drop_pending = Some(i); }
            ui.label(format!("Pendiente: {}", p.display()));
        });
    }
    if let Some(i) = drop_pending { s.pending_sources.remove(i); }

    let mut action = None;
    let mut queue = s.engine.queue.lock().unwrap();
    for (i, t) in queue.iter().enumerate().filter(|(_, t)| !t.is_dir).take(200) {
        ui.horizontal(|ui| {
            if ui.small_button("✕").clicked() { action = Some(Action::Remove(i)); }
            if ui.small_button("Inicio").clicked() { action = Some(Action::First(i)); }
            if ui.small_button("▲").clicked() { action = Some(Action::Up(i)); }
            if ui.small_button("▼").clicked() { action = Some(Action::Down(i)); }
            if ui.small_button("Fin").clicked() { action = Some(Action::Last(i)); }
            let name = t.source.file_name().unwrap_or_default().to_string_lossy();
            ui.label(format!("{name}  ({})", super::format_bytes(t.size)));
        });
    }
    match action {
        Some(Action::First(i)) => if let Some(t) = queue.remove(i) { queue.push_front(t) },
        Some(Action::Last(i)) => if let Some(t) = queue.remove(i) { queue.push_back(t) },
        Some(Action::Up(i)) => if i > 0 { queue.swap(i, i - 1) },
        Some(Action::Down(i)) => if i + 1 < queue.len() { queue.swap(i, i + 1) },
        Some(Action::Remove(i)) => if let Some(t) = queue.remove(i) {
            s.engine.stats.total_bytes.fetch_sub(t.size, Relaxed);
            s.engine.stats.total_files.fetch_sub(1, Relaxed);
        },
        None => {}
    };
}
