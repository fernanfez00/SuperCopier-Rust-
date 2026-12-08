//! Una ventana por copia, que se puede volver a juntar en la principal.
use super::{filelist, format_bytes, FluentPalette, SuperCopierApp, CollisionPolicy, CopyMode, CopySession, EngineState};
use eframe::egui;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;

pub fn inbox() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("APPDATA")?).join("SuperCopier2").join("inbox"))
}

#[cfg(windows)]
#[link(name = "kernel32")]
extern "system" {
    fn OpenMutexW(access: u32, inherit: i32, name: *const u16) -> isize;
    fn CreateMutexA(security: *const u8, owner: i32, name: *const u8) -> isize;
    fn CloseHandle(handle: isize) -> i32;
}

/// Marca que la ventana principal está abierta (hasta que acabe el proceso).
pub fn claim() {
    #[cfg(windows)]
    unsafe { CreateMutexA(std::ptr::null(), 0, b"SuperCopier2App\0".as_ptr()); }
}

pub fn app_running() -> bool {
    #[cfg(windows)]
    {
        let name: Vec<u16> = "SuperCopier2App\0".encode_utf16().collect();
        // SAFETY: nombre terminado en cero; el identificador se cierra enseguida.
        unsafe {
            let handle = OpenMutexW(0x0010_0000, 0, name.as_ptr());
            if handle != 0 { CloseHandle(handle); return true; }
        }
    }
    false
}

/// Copias nuevas enviadas por el capturador. Las antiguas se descartan.
pub fn take_new(next_id: &mut usize) -> Vec<CopySession> {
    let mut found = Vec::new();
    let Some(entries) = inbox().and_then(|d| std::fs::read_dir(d).ok()) else { return found };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().map_or(true, |e| e.to_str() != Some("txt")) { continue; }
        let fresh = entry.metadata().and_then(|m| m.modified()).ok()
            .and_then(|t| t.elapsed().ok())
            .map_or(true, |age| age.as_secs() < 60);
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        if std::fs::remove_file(&path).is_err() || !fresh { continue; }
        found.push(session(&text, *next_id, &path));
        *next_id += 1;
    }
    found
}

fn session(text: &str, id: usize, _list: &Path) -> CopySession {
    let mut lines = text.trim_start_matches('\u{feff}').lines();
    let dest = lines.next().unwrap_or("").to_string();
    let mut s = CopySession::new_empty(id, format!("Copia #{id:02}"), &dest);
    s.copy_mode = if lines.next() == Some("1") { CopyMode::Move } else { CopyMode::Copy };
    s.detached = true;
    s.from_paste = true;
    s.enqueue_dropped_paths(lines.map(PathBuf::from).collect());
    s
}

pub fn floating(ctx: &egui::Context, s: &mut CopySession) {
    let id = egui::ViewportId::from_hash_of(("copia", s.id));
    let percent = s.engine.stats.global_progress();
    let builder = egui::ViewportBuilder::default()
        .with_title(format!("{} — {percent:.0}%", s.client_ticket_name))
        .with_inner_size([420.0, 175.0]);
    let mut keep = true;
    ctx.show_viewport_immediate(id, builder, |ctx, _| {
        if ctx.input(|i| i.viewport().close_requested()) { keep = false; }
        let window = egui::Frame::new().fill(FluentPalette::BG_WINDOW).inner_margin(egui::Margin::same(8));
        egui::CentralPanel::default().frame(window).show(ctx, |ui| {
            let stats = s.engine.stats.clone();
            let state = stats.get_state();
            let card = egui::Frame::new()
                .fill(egui::Color32::from_rgb(40, 45, 55))
                .corner_radius(egui::CornerRadius::same(8))
                .inner_margin(egui::Margin::same(8));
            card.show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(format!("{percent:.0}%")).size(20.0).strong());
                    ui.add(egui::Label::new(egui::RichText::new(s.current_file_name.as_str()).strong()).truncate());
                });
                ui.add(egui::Label::new(egui::RichText::new(format!("A: {}", s.dest_folder_input)).weak()).truncate());
                SuperCopierApp::draw_fluent_progress_bar(ui, percent as f32 / 100.0, 9.0, true);
                let size = stats.current_file_size.load(Relaxed).max(1);
                let file = stats.current_file_bytes.load(Relaxed) as f32 / size as f32;
                SuperCopierApp::draw_fluent_progress_bar(ui, file, 4.0, false);
                ui.label(format!("{} de {}  •  {}/s",
                    format_bytes(stats.bytes_transferred.load(Relaxed)),
                    format_bytes(stats.total_bytes.load(Relaxed)),
                    format_bytes(stats.speed_bytes_per_sec.load(Relaxed))));
            });
            ui.horizontal(|ui| {
                let paused = state == EngineState::Paused;
                let main = egui::Button::new(if paused { "▶ Reanudar" } else { "⏸ Pausar" }).fill(FluentPalette::ACCENT_BLUE);
                if ui.add(main).clicked() {
                    if paused { s.engine.resume() } else { s.engine.pause() }
                }
                if ui.button("⏭ Omitir").clicked() { s.engine.skip_current(); }
                if ui.button("✖ Cancelar").clicked() {
                    s.engine.cancel();
                    s.conflicts.clear();
                }
                if ui.button("Juntar").clicked() { keep = false; }
            });
            if s.dest_folder_input.is_empty() && ui.button("Elegir destino y empezar").clicked() {
                if let Some(d) = rfd::FileDialog::new().pick_folder() {
                    s.dest_folder_input = d.display().to_string();
                    let paths = std::mem::take(&mut s.pending_sources);
                    s.enqueue_dropped_paths(paths);
                }
            }
            if let Some(c) = s.conflicts.first() {
                if ctx.screen_rect().height() < 260.0 {
                    ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(420.0, 290.0)));
                }
                ui.label(format!("Ya existe: {}", c.destination.display()));
                let mut chosen = None;
                // Se recuerda la casilla mientras la ventana siga abierta.
                let key = egui::Id::new(("siempre", s.id));
                let mut all = ui.data(|d| d.get_temp::<bool>(key).unwrap_or(false));
                ui.checkbox(&mut all, "Siempre (aplicar a todos)");
                ui.data_mut(|d| d.insert_temp(key, all));
                ui.horizontal_wrapped(|ui| {
                    for (text, policy) in [
                        ("Omitir archivo", CollisionPolicy::Skip),
                        ("Reemplazar", CollisionPolicy::Overwrite),
                        ("Renombrar", CollisionPolicy::AutoRename),
                        ("Reanudar archivo", CollisionPolicy::Resume),
                        ("Renombrar viejo", CollisionPolicy::RenameOld),
                        ("Si es diferente", CollisionPolicy::OverwriteIfDifferent),
                    ] {
                        if ui.button(text).clicked() { chosen = Some(policy); }
                    }
                });
                if let Some(policy) = chosen {
                    if all { *s.engine.always.lock().unwrap() = Some(policy); }
                    let _ = s.conflicts.remove(0).responder.send(policy);
                }
            }
            let header = egui::CollapsingHeader::new("Detalles").show(ui, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| filelist::queue_ui(ui, s));
            });
            if header.header_response.clicked() {
                let height = if header.openness < 0.5 { 390.0 } else { 175.0 };
                ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(420.0, height)));
            }
        });
    });
    if !keep { s.detached = false; }
}
