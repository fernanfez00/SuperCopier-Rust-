#![windows_subsystem = "windows"]

#[path = "../engine.rs"]
mod engine;

use eframe::egui;
use engine::{run, Collision, Control, OnError, Options};
use std::path::PathBuf;
use std::sync::{atomic::Ordering::Relaxed, Arc};
use std::thread::{self, JoinHandle};
use std::time::Duration;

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
}

impl App {
    fn start(&mut self) {
        let Some(dest) = self.dest.clone() else { return };
        self.control = Arc::default();
        self.status.clear();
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
        if !busy {
            let dropped = ctx.input(|i| i.raw.dropped_files.clone());
            self.sources.extend(dropped.into_iter().filter_map(|f| f.path));
        }
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.add_enabled_ui(!busy, |ui| {
                ui.horizontal(|ui| {
                    if ui.button("+ Archivos").clicked() {
                        if let Some(f) = rfd::FileDialog::new().pick_files() {
                            self.sources.extend(f);
                        }
                    }
                    if ui.button("+ Carpeta").clicked() {
                        self.sources.extend(rfd::FileDialog::new().pick_folder());
                    }
                    if ui.button("Limpiar").clicked() {
                        self.sources.clear();
                    }
                });
                egui::ScrollArea::vertical().max_height(60.0).show(ui, |ui| {
                    if self.sources.is_empty() {
                        ui.weak("Arrastra aquí archivos o carpetas");
                    }
                    for s in &self.sources {
                        ui.add(egui::Label::new(s.display().to_string()).truncate());
                    }
                });
                ui.separator();
                ui.horizontal(|ui| {
                    if ui.button("Destino…").clicked() {
                        if let Some(d) = rfd::FileDialog::new().pick_folder() {
                            self.dest = Some(d);
                        }
                    }
                    let text = self.dest.as_ref().map_or("Sin elegir".to_string(), |d| d.display().to_string());
                    ui.add(egui::Label::new(text).truncate());
                });
                combo(ui, "Si ya existe", &mut self.collision, &COLLISIONS);
                combo(ui, "Si hay error", &mut self.on_error, &ERRORS);
                ui.horizontal(|ui| {
                    ui.checkbox(&mut self.moving, "Mover");
                    ui.label("Límite (0 = sin límite)");
                    ui.add(egui::DragValue::new(&mut self.limit).suffix(" KB/s"));
                });
            });
            ui.separator();
            let total = self.control.total.load(Relaxed);
            let done = self.control.done.load(Relaxed);
            let fraction = if total == 0 { 0.0 } else { (done as f32 / total as f32).min(1.0) };
            ui.add(egui::ProgressBar::new(fraction).show_percentage());
            let line = match self.control.current.lock() {
                Ok(c) if busy => c.clone(),
                _ => self.status.clone(),
            };
            ui.add(egui::Label::new(line).truncate());
            ui.horizontal(|ui| {
                if busy {
                    let paused = self.control.paused.load(Relaxed);
                    if ui.button(if paused { "Reanudar" } else { "Pausa" }).clicked() {
                        self.control.paused.store(!paused, Relaxed);
                    }
                    if ui.button("Cancelar").clicked() {
                        self.control.cancel.store(true, Relaxed);
                    }
                } else {
                    let ready = !self.sources.is_empty() && self.dest.is_some();
                    if ui.add_enabled(ready, egui::Button::new("Iniciar")).clicked() {
                        self.start();
                    }
                }
            });
            if let Ok(errors) = self.control.errors.lock() {
                egui::ScrollArea::vertical().id_source("errores").show(ui, |ui| {
                    for e in errors.iter() {
                        ui.colored_label(egui::Color32::LIGHT_RED, e);
                    }
                });
            }
        });
        if busy {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }
}

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([400.0, 340.0]),
        ..Default::default()
    };
    eframe::run_native(
        "SuperCopier2",
        options,
        Box::new(|cc| {
            cc.egui_ctx.set_visuals(egui::Visuals::dark());
            Ok(Box::new(App {
                sources: Vec::new(),
                dest: None,
                moving: false,
                collision: Collision::Skip,
                on_error: OnError::Skip,
                limit: 0,
                control: Arc::default(),
                worker: None,
                status: String::new(),
            }))
        }),
    )
}
