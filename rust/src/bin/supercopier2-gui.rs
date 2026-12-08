#![windows_subsystem = "windows"]

#[path = "../engine.rs"]
mod engine;

use eframe::egui;
use engine::{run, Collision, Control, OnError, Options};
use std::path::PathBuf;
use std::sync::{atomic::Ordering::Relaxed, Arc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const COLLISIONS: [(Collision, &str); 7] = [
    (Collision::Skip, "Omitir"),
    (Collision::Overwrite, "Sobrescribir"),
    (Collision::OverwriteIfDifferent, "Si es distinto"),
    (Collision::Resume, "Reanudar"),
    (Collision::RenameNew, "Renombrar nuevo"),
    (Collision::RenameOld, "Renombrar viejo"),
    (Collision::Cancel, "Cancelar"),
];
const ERRORS: [(OnError, &str); 4] = [
    (OnError::Skip, "Omitir"),
    (OnError::Retry, "Reintentar"),
    (OnError::EndOfList, "Dejar al final"),
    (OnError::Cancel, "Cancelar"),
];

fn combo<T: Copy + PartialEq>(ui: &mut egui::Ui, label: &str, value: &mut T, items: &[(T, &str)]) {
    let text = items.iter().find(|i| i.0 == *value).map_or("", |i| i.1);
    egui::ComboBox::from_label(label).selected_text(text).show_ui(ui, |ui| {
        for (v, name) in items {
            ui.selectable_value(value, *v, *name);
        }
    });
}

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

const BLUE: egui::Color32 = egui::Color32::from_rgb(0, 120, 212);
const TEAL: egui::Color32 = egui::Color32::from_rgb(64, 214, 208);
const CARD: egui::Color32 = egui::Color32::from_rgb(40, 45, 55);
const LIMITS: [(u64, &str); 5] = [(0, "Sin límite"), (1024, "1 MB/s"), (10240, "10 MB/s"), (51200, "50 MB/s"), (102400, "100 MB/s")];

fn size(b: u64) -> String {
    if b >= 1 << 30 { format!("{:.1} GB", b as f64 / (1u64 << 30) as f64) }
    else { format!("{:.1} MB", b as f64 / (1u64 << 20) as f64) }
}

fn name(p: &std::path::Path) -> String {
    p.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

fn bar(ui: &mut egui::Ui, fraction: f32, height: f32, color: egui::Color32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), height), egui::Sense::hover());
    ui.painter().rect_filled(rect, height / 2.0, egui::Color32::from_gray(70));
    let mut filled = rect;
    filled.set_width(rect.width() * fraction.clamp(0.0, 1.0));
    ui.painter().rect_filled(filled, height / 2.0, color);
}

fn ratio(a: u64, b: u64) -> f32 {
    if b == 0 { 0.0 } else { (a as f64 / b as f64).min(1.0) as f32 }
}

struct App {
    sources: Vec<PathBuf>,
    dest: Option<PathBuf>,
    moving: bool,
    collision: Collision,
    on_error: OnError,
    limit: u64,
    control: Arc<Control>,
    worker: Option<JoinHandle<String>>,
    status: String,
    progress: bool,
    details: bool,
    speeds: Vec<f32>,
    sample: (Instant, u64),
}

impl App {
    fn start(&mut self) {
        let Some(dest) = self.dest.clone() else { return };
        self.control = Arc::default();
        self.status.clear();
        self.progress = true;
        self.speeds.clear();
        self.sample = (Instant::now(), 0);
        let sources = self.sources.clone();
        let o = Options {
            control: self.control.clone(),
            moving: self.moving,
            collision: self.collision,
            on_error: self.on_error,
            limit: self.limit.saturating_mul(1024),
        };
        self.worker = Some(thread::spawn(move || match run(&sources, &dest, &o) {
            Ok(0) => "Terminado".to_string(),
            Ok(n) => format!("Terminado con {n} error(es)"),
            Err(e) => e.to_string(),
        }));
    }

    fn setup(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if ui.button("+ Archivos").clicked() {
                if let Some(f) = rfd::FileDialog::new().pick_files() { self.sources.extend(f); }
            }
            if ui.button("+ Carpeta").clicked() {
                self.sources.extend(rfd::FileDialog::new().pick_folder());
            }
            if ui.button("Limpiar").clicked() { self.sources.clear(); }
        });
        egui::ScrollArea::vertical().max_height(80.0).show(ui, |ui| {
            if self.sources.is_empty() { ui.weak("Arrastra aquí archivos o carpetas"); }
            for s in &self.sources {
                ui.add(egui::Label::new(s.display().to_string()).truncate());
            }
        });
        ui.separator();
        ui.horizontal(|ui| {
            if ui.button("Destino…").clicked() {
                if let Some(d) = rfd::FileDialog::new().pick_folder() { self.dest = Some(d); }
            }
            let text = self.dest.as_ref().map_or("Sin elegir".to_string(), |d| d.display().to_string());
            ui.add(egui::Label::new(text).truncate());
        });
        combo(ui, "Si ya existe", &mut self.collision, &COLLISIONS);
        combo(ui, "Si hay error", &mut self.on_error, &ERRORS);
        combo(ui, "Limitador", &mut self.limit, &LIMITS);
        ui.checkbox(&mut self.moving, "Mover");
        let ready = !self.sources.is_empty() && self.dest.is_some();
        if ui.add_enabled(ready, egui::Button::new("Iniciar").fill(BLUE)).clicked() { self.start(); }
        ui.separator();
        ui.horizontal(|ui| {
            ui.label("Explorador:");
            for (text, add) in [("Integrar", true), ("Quitar", false)] {
                if ui.button(text).clicked() {
                    self.status = match integrate(add) {
                        Ok(()) if add => "Integrado con el Explorador".to_string(),
                        Ok(()) => "Integración quitada".to_string(),
                        Err(e) => e.to_string(),
                    };
                }
            }
        });
        ui.label(self.status.as_str());
    }

    fn copying(&mut self, ui: &mut egui::Ui) {
        let c = self.control.clone();
        let busy = self.worker.is_some();
        let (done, total) = (c.done.load(Relaxed), c.total.load(Relaxed));
        let index = c.files_done.load(Relaxed) as usize;
        let items = c.items.lock().map(|l| l.clone()).unwrap_or_default();
        let secs = self.sample.0.elapsed().as_secs_f32();
        if busy && secs >= 0.5 {
            self.speeds.push(done.saturating_sub(self.sample.1) as f32 / secs);
            if self.speeds.len() > 40 { self.speeds.remove(0); }
            self.sample = (Instant::now(), done);
        }
        let recent: Vec<f32> = self.speeds.iter().rev().take(6).copied().collect();
        let speed = recent.iter().sum::<f32>() / recent.len().max(1) as f32;
        let eta = if speed > 1.0 {
            let s = (total.saturating_sub(done) as f32 / speed) as u64;
            format!("{:02}m {:02}s restantes", s / 60, s % 60)
        } else {
            "Calculando…".to_string()
        };

        egui::Frame::none().fill(CARD).rounding(8.0).inner_margin(12.0).show(ui, |ui| {
            if let Some((src, dst)) = items.get(index.min(items.len().saturating_sub(1))) {
                ui.add(egui::Label::new(egui::RichText::new(name(src)).size(17.0).strong()).truncate());
                ui.add(egui::Label::new(format!("De: {}", src.parent().unwrap_or(src).display())).truncate());
                ui.add(egui::Label::new(format!("A: {}", dst.parent().unwrap_or(dst).display())).truncate());
            }
            ui.label(format!("{} de {} archivos • {} de {}", index, items.len(), size(done), size(total)));
            ui.add_space(6.0);
            bar(ui, ratio(done, total), 12.0, TEAL);
            let (fd, ft) = (c.file_done.load(Relaxed), c.file_total.load(Relaxed));
            ui.label(format!("Total: {:.0}%   •   Archivo actual: {:.0}%", ratio(done, total) * 100.0, ratio(fd, ft) * 100.0));
            bar(ui, ratio(fd, ft), 5.0, BLUE);
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(format!("{}/s", size(speed as u64))).size(16.0));
                let (rect, _) = ui.allocate_exact_size(egui::vec2(100.0, 24.0), egui::Sense::hover());
                let peak = self.speeds.iter().copied().fold(1.0f32, f32::max);
                let points: Vec<egui::Pos2> = self.speeds.iter().enumerate()
                    .map(|(i, v)| egui::pos2(rect.left() + i as f32 * 2.5, rect.bottom() - v / peak * rect.height()))
                    .collect();
                ui.painter().add(egui::Shape::line(points, egui::Stroke::new(1.5, TEAL)));
                ui.separator();
                ui.label(if busy { eta } else { self.status.clone() });
            });
        });
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if busy {
                let paused = c.paused.load(Relaxed);
                if ui.add(egui::Button::new(if paused { "▶ Reanudar" } else { "⏸ Pausar" }).fill(BLUE)).clicked() {
                    c.paused.store(!paused, Relaxed);
                }
                if ui.button("⏭ Omitir").clicked() { c.skip.store(true, Relaxed); }
                if ui.button("✖ Cancelar").clicked() { c.cancel.store(true, Relaxed); }
                let before = self.limit;
                combo(ui, "", &mut self.limit, &LIMITS);
                if before != self.limit { c.limit.store(self.limit * 1024, Relaxed); }
            } else if ui.button("Nueva copia").clicked() {
                self.progress = false;
                self.sources.clear();
                self.status.clear();
            }
            if ui.button(if self.details { "Menos detalles" } else { "Más detalles" }).clicked() {
                self.details = !self.details;
                let h = if self.details { 520.0 } else { 300.0 };
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(560.0, h)));
            }
        });
        if self.details {
            ui.separator();
            let split = index.min(items.len());
            for (title, list) in [("En cola", &items[split..]), ("Procesados", &items[..split])] {
                egui::CollapsingHeader::new(format!("{title} ({})", list.len())).default_open(title == "En cola").show(ui, |ui| {
                    egui::ScrollArea::vertical().id_source(title).max_height(110.0).show_rows(ui, 18.0, list.len(), |ui, rows| {
                        for i in rows { ui.add(egui::Label::new(name(&list[i].0)).truncate()); }
                    });
                });
            }
        }
        if let Ok(errors) = c.errors.lock() {
            for e in errors.iter().rev().take(3) {
                ui.colored_label(egui::Color32::LIGHT_RED, e);
            }
        };
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if self.worker.as_ref().map_or(false, |w| w.is_finished()) {
            if let Some(w) = self.worker.take() {
                self.status = w.join().unwrap_or_else(|_| "Error interno".to_string());
            }
        }
        let busy = self.worker.is_some();
        if busy && ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.control.cancel.store(true, Relaxed);
        }
        if !self.progress {
            let dropped = ctx.input(|i| i.raw.dropped_files.clone());
            self.sources.extend(dropped.into_iter().filter_map(|f| f.path));
        }
        egui::CentralPanel::default().show(ctx, |ui| {
            if self.progress { self.copying(ui) } else { self.setup(ui) }
        });
        if busy { ctx.request_repaint_after(Duration::from_millis(100)); }
    }
}

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([560.0, 330.0]),
        ..Default::default()
    };
    eframe::run_native("SuperCopier2", options, Box::new(|cc| {
        let mut visuals = egui::Visuals::dark();
        visuals.panel_fill = egui::Color32::from_rgb(30, 34, 42);
        cc.egui_ctx.set_visuals(visuals);
        Ok(Box::new(App {
            sources: std::env::args_os().skip(1).map(PathBuf::from).collect(),
            dest: None,
            moving: false,
            collision: Collision::Skip,
            on_error: OnError::Skip,
            limit: 0,
            control: Arc::default(),
            worker: None,
            status: String::new(),
            progress: false,
            details: false,
            speeds: Vec::new(),
            sample: (Instant::now(), 0),
        }))
    }))
}
