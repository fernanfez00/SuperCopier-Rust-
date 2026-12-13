//! Vista principal, fiel al diseño `SuperCopier_Rust.html`: barra de título propia (icono, título,
//! subtítulo con el resumen y botones), píldoras Desde → A, tarjeta con la barra del archivo y la del
//! total, velocidad con mini-gráfica, controles y un cajón de detalles con cuatro pestañas.

use std::sync::atomic::Ordering;

use eframe::egui::{
    self, Align, Color32, CornerRadius, Layout, Margin, RichText, Sense, Stroke, Ui,
};

use supercopier::common::{index_to_speed_limit, CollisionAction, CopyErrorAction};
use supercopier::copier::{MoveTo, QueueCmd};

use super::*;
use crate::i18n::fmt;
use crate::theme::{knob_bar, paint_icon, sparkline, total_bar, Icon, RED_BTN, YELLOW};

/// Ancho de la ventana (el diseño usa ~464 px).
pub(super) const WIN_W: f32 = 480.0;
/// Alto de la barra de título y de la barra de estado.
const TITLE_H: f32 = 38.0;
const FOOTER_H: f32 = 23.0;
/// Alto del contenido de las pestañas del cajón.
const DRAWER_H: f32 = 214.0;
/// Radio de las esquinas de la ventana sin marco del sistema.
const WIN_R: u8 = 12;
pub(super) const WIN_R_PUB: u8 = WIN_R;
pub(super) const TITLE_H_PUB: f32 = TITLE_H;
pub(super) const FOOTER_H_PUB: f32 = FOOTER_H;

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum DetailTab {
    #[default]
    CopyList,
    ErrorLog,
    Options,
    Graph,
}

fn collision_key(a: CollisionAction) -> K {
    match a {
        CollisionAction::None => K::Ask,
        CollisionAction::Skip => K::Skip,
        CollisionAction::Overwrite => K::Overwrite,
        CollisionAction::Resume => K::ResumeFile,
        CollisionAction::OverwriteIfDifferent => K::IfDifferent,
        CollisionAction::RenameNew => K::RenameNew,
        CollisionAction::RenameOld => K::RenameOld,
        CollisionAction::Cancel => K::Cancel,
    }
}

fn error_key(a: CopyErrorAction) -> K {
    match a {
        CopyErrorAction::None => K::Ask,
        CopyErrorAction::Skip => K::Skip,
        CopyErrorAction::Retry => K::Retry,
        CopyErrorAction::EndOfList => K::EndOfList,
        CopyErrorAction::Cancel => K::Cancel,
    }
}

/// Medidas de un texto con la fuente dada.
fn text_w(ui: &Ui, text: &str, size: f32) -> f32 {
    ui.painter()
        .layout_no_wrap(
            text.to_string(),
            egui::FontId::proportional(size),
            Color32::WHITE,
        )
        .size()
        .x
}

/// Botón pequeño de la barra de título (21 px de alto). `fill = None` => estilo secundario.
fn title_button(ui: &mut Ui, label: &str, fill: Option<Color32>) -> egui::Response {
    let p = palette(ui.visuals().dark_mode);
    let w = text_w(ui, label, 11.0) + 16.0;
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, 21.0), Sense::click());
    let (bg, fg, border) = match fill {
        Some(c) => (
            if resp.hovered() {
                c.gamma_multiply(1.12)
            } else {
                c
            },
            Color32::WHITE,
            None,
        ),
        None => (
            if resp.hovered() { p.elevated } else { p.card },
            p.text.gamma_multiply(0.88),
            Some(p.card_stroke),
        ),
    };
    let pt = ui.painter();
    pt.rect_filled(rect, 5, bg);
    if let Some(b) = border {
        pt.rect_stroke(rect, 5, Stroke::new(1.0, b), egui::StrokeKind::Inside);
    }
    pt.text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        label,
        egui::FontId::proportional(11.0),
        fg,
    );
    resp
}

/// Botón cuadrado de 20 px con icono (minimizar / cerrar / barra lateral de la cola).
fn icon_box(
    ui: &mut Ui,
    icon: Icon,
    tip: &str,
    color: Option<Color32>,
    enabled: bool,
) -> egui::Response {
    let p = palette(ui.visuals().dark_mode);
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(20.0, 20.0), sense);
    if resp.hovered() && enabled {
        ui.painter().rect_filled(rect, 4, p.card_stroke);
    }
    let col = match (enabled, color) {
        (false, _) => p.weak.gamma_multiply(0.4),
        (true, Some(c)) => c,
        (true, None) => p.text.gamma_multiply(0.85),
    };
    paint_icon(ui.painter(), rect.center(), icon, col);
    resp.on_hover_text(tip)
}

/// Botón de la fila de controles (27 px): icono + texto.
fn ctl_button(
    ui: &mut Ui,
    icon: Icon,
    label: &str,
    fill: Color32,
    fg: Color32,
    border: Option<Color32>,
    enabled: bool,
) -> egui::Response {
    let w = text_w(ui, label, 12.0) + 40.0;
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, 27.0), sense);
    let mut f = if resp.hovered() && enabled {
        fill.gamma_multiply(1.1)
    } else {
        fill
    };
    if !enabled {
        f = f.gamma_multiply(0.5);
    }
    let pt = ui.painter();
    pt.rect_filled(rect, 8, f);
    if let Some(b) = border {
        pt.rect_stroke(rect, 8, Stroke::new(1.0, b), egui::StrokeKind::Inside);
    }
    paint_icon(pt, egui::pos2(rect.min.x + 15.0, rect.center().y), icon, fg);
    pt.text(
        egui::pos2(rect.min.x + 28.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        label,
        egui::FontId::proportional(12.0),
        fg,
    );
    resp
}

/// Tiempo `HH:MM:SS` para `bytes` restantes a `speed` B/s.
fn eta_for(bytes: i64, speed: f64) -> Option<Duration> {
    if speed < 1.0 || bytes < 0 {
        return None;
    }
    Some(Duration::from_secs_f64(bytes as f64 / speed))
}

fn hms_or_dash(d: Option<Duration>) -> String {
    d.map(format_hms).unwrap_or_else(|| "--:--:--".into())
}

/// Mezcla `a` hacia `b` (0..1), sin transparencia.
fn blend(a: Color32, b: Color32, t: f32) -> Color32 {
    let m = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(m(a.r(), b.r()), m(a.g(), b.g()), m(a.b(), b.b()))
}

/// Unidad común para escribir «64.85 / 190.73 MB».
fn pair_str(done: i64, total: i64) -> String {
    let n = supercopier::common::UnitNames::default();
    let unit = if total >= 1 << 30 {
        supercopier::common::SizeUnit::GB
    } else if total >= 1 << 20 {
        supercopier::common::SizeUnit::MB
    } else if total >= 1 << 10 {
        supercopier::common::SizeUnit::KB
    } else {
        supercopier::common::SizeUnit::Bytes
    };
    let d = supercopier::common::size_to_string(done, unit, &n);
    let t = supercopier::common::size_to_string(total, unit, &n);
    let num = d.rsplit_once(' ').map(|x| x.0).unwrap_or(&d);
    format!("{num} / {t}")
}

impl App {
    /// ¿Se dibuja la barra de título propia (ventana sin marco del sistema)?
    pub(super) fn custom_frame(&self) -> bool {
        !self.settings.native_frame
    }

    // ------------------------------------------------------------------ datos

    pub(super) fn views(&self) -> Vec<View> {
        self.mgr
            .jobs
            .iter()
            .map(|j| {
                let heavy = self.selected == Some(j.id) && !self.collapsed.contains(&j.id);
                let g = j.shared.lock();
                let skip = g.log.len().saturating_sub(100);
                View {
                    id: j.id,
                    title: j.spec.title(),
                    src_label: source_label(&j.spec, self.t(K::Sources)),
                    dest: j.spec.dest.clone(),
                    dest_label: g.dest_label.clone(),
                    phase: g.phase,
                    paused: j.shared.pause.load(Ordering::Relaxed),
                    listing_dir: g.listing_dir.clone(),
                    cur_src: g.current_src.clone(),
                    file_size: g.file_size,
                    file_done: g.file_done,
                    frac: g.fraction(),
                    total_size: g.total_size,
                    total_done: g.total_done,
                    files_done: g.files_done,
                    files_total: g.files_total,
                    speed: g.speed,
                    peak: g.peak_speed,
                    eta: g.eta(),
                    elapsed: g.elapsed(),
                    throttle_on: j.shared.throttle_on.load(Ordering::Relaxed),
                    throttle_kb: j.shared.throttle_kb.load(Ordering::Relaxed),
                    policies: j.shared.policies(),
                    auto_close: j.shared.auto_close.load(Ordering::Relaxed),
                    prompt: g.prompt.clone(),
                    pending: if heavy { g.pending.clone() } else { Vec::new() },
                    speed_hist: if heavy {
                        g.speed_hist.iter().copied().collect()
                    } else {
                        Vec::new()
                    },
                    log: if heavy {
                        g.log[skip..].to_vec()
                    } else {
                        Vec::new()
                    },
                    log_len: g.log.len(),
                    errors: g.has_errors(),
                    shared: j.shared.clone(),
                }
            })
            .collect()
    }

    /// Trabajo que se muestra: el elegido, o el primero activo.
    fn shown_job(&self) -> Option<&Job> {
        self.mgr
            .jobs
            .iter()
            .find(|j| Some(j.id) == self.selected)
            .or_else(|| self.mgr.jobs.iter().find(|j| !is_done(j)))
            .or_else(|| self.mgr.jobs.first())
    }

    /// Nombre de la unidad de destino de un trabajo (o, si no hay, su título).
    fn drive_of(&self, j: &Job, label: &str) -> String {
        if !label.is_empty() {
            label.to_string()
        } else {
            j.spec.title()
        }
    }

    /// Estado para la barra de título: porcentaje total (si lo hay) y texto
    /// «Copiando a YUNI 2 (G:)».
    pub(super) fn status_parts(&self) -> (Option<f32>, String) {
        let Some(j) = self.shown_job() else {
            return (None, self.t(K::Ready).to_string());
        };
        let g = j.shared.lock();
        let drive = self.drive_of(j, &g.dest_label);
        let key = match g.phase {
            Phase::Queued => K::StatQueuedFor,
            Phase::Listing => K::StatPreparing,
            Phase::Copying if j.spec.is_move => K::StatMovingTo,
            Phase::Copying => K::StatCopyingTo,
            Phase::Finished => K::StatDoneIn,
            Phase::Cancelled => K::StatCancelledOn,
        };
        let pct = match g.phase {
            Phase::Queued | Phase::Listing => None,
            Phase::Finished => Some(1.0),
            _ => Some(g.fraction()),
        };
        (pct, fill(self.t(key), &drive))
    }

    /// Texto completo para el título de la ventana del sistema: «51% • Copiando a YUNI 2 (G:)».
    pub(super) fn summary_text(&self) -> String {
        match self.status_parts() {
            (Some(p), t) => format!("{:.0}% • {t}", p * 100.0),
            (None, t) => t,
        }
    }

    // ---------------------------------------------------------------- barra de título

    pub(super) fn header(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let p = palette(ui.visuals().dark_mode);
        let custom = self.custom_frame();
        let (status_pct, status_txt) = self.status_parts();
        let paused = self
            .shown_job()
            .map(|j| j.shared.pause.load(Ordering::Relaxed) && !is_done(j))
            .unwrap_or(false);
        let radius = if custom {
            CornerRadius {
                nw: WIN_R,
                ne: WIN_R,
                sw: 0,
                se: 0,
            }
        } else {
            CornerRadius::ZERO
        };

        egui::Panel::top("header")
            .exact_size(TITLE_H)
            .show_separator_line(false)
            .frame(
                egui::Frame::new()
                    .fill(p.bg)
                    .corner_radius(radius)
                    .inner_margin(Margin::symmetric(10, 0)),
            )
            .show(ui, |ui| {
                let bar = ui.max_rect();
                // arrastrar la ventana desde la barra
                if custom {
                    let drag = ui.interact(
                        bar,
                        egui::Id::unique("titlebar_drag"),
                        Sense::click_and_drag(),
                    );
                    if drag.drag_started() {
                        ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
                    }
                }
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if custom {
                            if icon_box(
                                ui,
                                Icon::Cross,
                                self.t(K::Close),
                                Some(DANGER.gamma_multiply(0.9)),
                                true,
                            )
                            .clicked()
                            {
                                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                            }
                            if icon_box(ui, Icon::Minus, self.t(K::Minimize), None, true).clicked()
                            {
                                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                            }
                            let (r, _) =
                                ui.allocate_exact_size(egui::vec2(5.0, 20.0), Sense::hover());
                            ui.painter().line_segment(
                                [
                                    egui::pos2(r.center().x, r.min.y + 3.0),
                                    egui::pos2(r.center().x, r.max.y - 3.0),
                                ],
                                Stroke::new(1.0, p.card_stroke),
                            );
                        }
                        if title_button(ui, self.t(K::About), None).clicked() {
                            self.show_about = true;
                        }
                        if title_button(ui, self.t(K::Settings), None).clicked() {
                            self.settings_dlg = Some(SettingsDlg {
                                draft: self.settings.clone(),
                                tab: Tab::General,
                                autostart: shell::autostart_get(),
                            });
                        }
                        if title_button(ui, self.t(K::Paste), None).clicked() {
                            self.paste_button();
                        }
                        if title_button(ui, &format!("+  {}", self.t(K::NewShort)), Some(ACCENT))
                            .clicked()
                        {
                            self.open_new_copy(Vec::new());
                        }

                        // izquierda: icono + título + subtítulo (se recorta si no cabe)
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            ui.image((self.logo.id(), egui::vec2(22.0, 22.0)));
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 0.0;
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 6.0;
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(self.t(K::AppName)).size(12.0).strong(),
                                        )
                                        .truncate(),
                                    );
                                    let room = ui.available_width();
                                    if paused && room > text_w(ui, self.t(K::AppName), 12.0) + 62.0
                                    {
                                        let t = self.t(K::PausedBadge);
                                        let w = text_w(ui, t, 9.0) + 10.0;
                                        let (r, _) = ui.allocate_exact_size(
                                            egui::vec2(w, 13.0),
                                            Sense::hover(),
                                        );
                                        ui.painter().rect_filled(r, 3, p.elevated);
                                        ui.painter().text(
                                            r.center(),
                                            egui::Align2::CENTER_CENTER,
                                            t,
                                            egui::FontId::proportional(9.0),
                                            YELLOW,
                                        );
                                    }
                                });
                                // un solo texto con dos estilos: «51% • Copiando a YUNI 2 (G:)».
                                // El % va primero, así nunca queda recortado.
                                let mut job = egui::text::LayoutJob::default();
                                let fmt_of = |size: f32, color: Color32| egui::TextFormat {
                                    font_id: egui::FontId::proportional(size),
                                    color,
                                    ..Default::default()
                                };
                                if let Some(pc) = status_pct {
                                    job.append(
                                        &format!("{:.0}%", pc * 100.0),
                                        0.0,
                                        fmt_of(11.5, ACCENT),
                                    );
                                    job.append(" • ", 0.0, fmt_of(10.5, p.weak));
                                }
                                job.append(
                                    &status_txt,
                                    0.0,
                                    fmt_of(10.5, p.text.gamma_multiply(0.85)),
                                );
                                ui.add(egui::Label::new(job).truncate())
                                    .on_hover_text(status_txt.clone());
                            });
                        });
                    });
                });
            });
    }

    pub(super) fn paste_button(&mut self) {
        let (items, mv) = self.paste_sources().unwrap_or_default();
        if items.is_empty() {
            let m = self.t(K::Nothing).to_string();
            self.toast(m, WARN);
        } else {
            self.open_new_copy(items);
            if let Some(d) = &mut self.new_copy {
                d.is_move = mv;
            }
        }
    }

    /// «Cargar lista…»: crea una copia nueva a partir de un `.scl`.
    pub(super) fn load_list_job(&mut self) {
        if let Some(list) = shell::pick_files().into_iter().next() {
            let spec = JobSpec {
                sources: Vec::new(),
                dest: PathBuf::new(),
                is_move: false,
                list_file: Some(list),
            };
            self.mgr.add(spec, &self.settings.cfg);
            let w = self.worker_cfg();
            self.mgr.pump(self.settings.max_parallel, &w);
        }
    }

    // ---------------------------------------------------------------- barra de estado

    pub(super) fn footer(&mut self, ui: &mut Ui) {
        let p = palette(ui.visuals().dark_mode);
        let custom = self.custom_frame();
        let running = self.mgr.running();
        let any_done = self.mgr.jobs.iter().any(is_done);
        let info = fmt(
            self.t(K::EngineInfo),
            &[
                env!("CARGO_PKG_VERSION"),
                &running.to_string(),
                &format!("{:.1}", self.sys.cpu_percent),
                &(self.sys.ram_bytes / (1024 * 1024)).to_string(),
            ],
        );
        let queued = self.mgr.queued();
        let info = if queued > 0 {
            format!("{info} • {queued} {}", self.t(K::Queue))
        } else {
            info
        };
        let radius = if custom {
            CornerRadius {
                nw: 0,
                ne: 0,
                sw: WIN_R,
                se: WIN_R,
            }
        } else {
            CornerRadius::ZERO
        };
        egui::Panel::bottom("footer")
            .exact_size(FOOTER_H)
            .show_separator_line(false)
            .frame(
                egui::Frame::new()
                    .fill(p.footer)
                    .corner_radius(radius)
                    .inner_margin(Margin::symmetric(12, 0)),
            )
            .show(ui, |ui| {
                let r = ui.max_rect();
                ui.painter().line_segment(
                    [
                        r.left_top() - egui::vec2(12.0, 0.0),
                        r.right_top() + egui::vec2(12.0, 0.0),
                    ],
                    Stroke::new(1.0, p.card_stroke),
                );
                ui.horizontal_centered(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if any_done
                            && ui
                                .add(
                                    egui::Label::new(
                                        RichText::new(self.t(K::ClearFinished))
                                            .size(10.0)
                                            .color(p.weak),
                                    )
                                    .sense(Sense::click()),
                                )
                                .clicked()
                        {
                            let ids: Vec<u64> = self
                                .mgr
                                .jobs
                                .iter()
                                .filter(|j| is_done(j))
                                .map(|j| j.id)
                                .collect();
                            for id in ids {
                                self.mgr.remove(id);
                            }
                        }
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            ui.add(
                                egui::Label::new(RichText::new(info).size(10.0).color(p.weak))
                                    .truncate(),
                            );
                        });
                    });
                });
            });
    }

    // ---------------------------------------------------------------- centro

    pub(super) fn central(&mut self, ui: &mut Ui) {
        let p = palette(ui.visuals().dark_mode);
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(p.bg))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
                let measured = ui.scope(|ui| self.main_view(ui)).response.rect.height();
                self.content_h = measured;
            });
    }

    fn main_view(&mut self, ui: &mut Ui) {
        let views = self.views();

        if views.is_empty() {
            egui::Frame::new()
                .inner_margin(Margin::same(10))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
                    self.staged_banner(ui);
                    self.empty_state(ui);
                });
            return;
        }
        if !views.iter().any(|v| Some(v.id) == self.selected) {
            let pick = views
                .iter()
                .find(|v| !matches!(v.phase, Phase::Finished | Phase::Cancelled))
                .or(views.first())
                .map(|v| v.id);
            self.selected = pick;
        }
        let Some(v) = views.iter().find(|v| Some(v.id) == self.selected) else {
            return;
        };
        let mut actions = Vec::new();

        egui::Frame::new()
            .inner_margin(Margin::same(10))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
                if views.len() > 1 {
                    self.job_strip(ui, &views);
                }
                self.staged_banner(ui);
                self.pills(ui, v);
                self.transfer_card(ui, v);
                if let Some(prompt) = &v.prompt {
                    self.prompt_ui(ui, v, prompt);
                }
                self.controls(ui, v, &mut actions);
            });

        if !self.collapsed.contains(&v.id) {
            self.drawer(ui, v, &mut actions);
        }

        for a in actions {
            match a {
                Action::Cancel(id) => self.mgr.cancel(id),
                Action::Remove(id) => self.mgr.remove(id),
                Action::SaveLog(id) => self.save_log(id),
            }
        }
    }

    fn empty_state(&mut self, ui: &mut Ui) {
        let p = palette(ui.visuals().dark_mode);
        ui.add_space(14.0);
        ui.vertical_centered(|ui| {
            ui.add(
                egui::Image::new((self.logo.id(), egui::vec2(52.0, 52.0)))
                    .tint(Color32::from_white_alpha(170)),
            );
            ui.add_space(4.0);
            ui.label(RichText::new(self.t(K::EmptyTitle)).size(14.0).strong());
            ui.label(RichText::new(self.t(K::EmptyHint)).size(11.0).color(p.weak));
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                let total = 300.0;
                ui.add_space(((ui.available_width() - total) / 2.0).max(0.0));
                if title_button(ui, &format!("+  {}", self.t(K::NewCopy)), Some(ACCENT)).clicked() {
                    self.open_new_copy(Vec::new());
                }
                if title_button(ui, self.t(K::LoadList), None).clicked() {
                    self.load_list_job();
                }
                if title_button(ui, self.t(K::Paste), None).clicked() {
                    self.paste_button();
                }
            });
        });
        ui.add_space(14.0);
    }

    /// Tira de trabajos (solo si hay más de uno).
    fn job_strip(&mut self, ui: &mut Ui, views: &[View]) {
        let p = palette(ui.visuals().dark_mode);
        egui::ScrollArea::horizontal()
            .id_salt("job_strip")
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 5.0;
                    for v in views {
                        let sel = Some(v.id) == self.selected;
                        let col = match v.phase {
                            Phase::Finished if v.errors => WARN,
                            Phase::Finished => OK,
                            Phase::Cancelled | Phase::Queued => p.weak,
                            _ => ACCENT,
                        };
                        let drive = if v.dest_label.is_empty() {
                            v.title.clone()
                        } else {
                            v.dest_label.clone()
                        };
                        let text = format!("{}  {:.0}%", elide(&drive, 24), v.frac * 100.0);
                        let w = text_w(ui, &text, 11.0) + 18.0;
                        let (rect, resp) =
                            ui.allocate_exact_size(egui::vec2(w, 22.0), Sense::click());
                        let pt = ui.painter();
                        pt.rect_filled(rect, 6, if sel { p.card } else { p.bg });
                        pt.rect_stroke(
                            rect,
                            6,
                            Stroke::new(1.0, if sel { col } else { p.card_stroke }),
                            egui::StrokeKind::Inside,
                        );
                        pt.text(
                            rect.center(),
                            egui::Align2::CENTER_CENTER,
                            text,
                            egui::FontId::proportional(11.0),
                            if sel { p.text } else { p.weak },
                        );
                        if resp.clicked() {
                            self.selected = Some(v.id);
                        }
                    }
                });
            });
    }

    /// Píldora de ruta (27 px): icono, etiqueta y valor recortado con «…».
    fn pill(
        &self,
        ui: &mut Ui,
        width: f32,
        icon: Icon,
        label: K,
        value: &str,
        extra: Option<&str>,
    ) {
        let p = palette(ui.visuals().dark_mode);
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, 27.0), Sense::hover());
        let pt = ui.painter();
        pt.rect_filled(rect, 8, p.card);
        pt.rect_stroke(
            rect,
            8,
            Stroke::new(1.0, p.card_stroke),
            egui::StrokeKind::Inside,
        );
        paint_icon(
            pt,
            egui::pos2(rect.min.x + 15.0, rect.center().y),
            icon,
            p.weak,
        );
        let lab = self.t(label);
        let font = egui::FontId::proportional(11.0);
        let lw = text_w(ui, lab, 11.0);
        let x = rect.min.x + 28.0;
        let pt = ui.painter();
        pt.text(
            egui::pos2(x, rect.center().y),
            egui::Align2::LEFT_CENTER,
            lab,
            font.clone(),
            p.weak,
        );
        let vx = x + lw + 6.0;
        let avail = (rect.max.x - 8.0 - vx).max(0.0);
        let extra_w = extra.map(|e| text_w(ui, e, 10.0) + 4.0).unwrap_or(0.0);
        let max_chars = (((avail - extra_w) / 6.1) as usize).max(4);
        let shown = elide(value, max_chars);
        let sw = text_w(ui, &shown, 11.0);
        let pt = ui.painter();
        pt.text(
            egui::pos2(vx, rect.center().y),
            egui::Align2::LEFT_CENTER,
            &shown,
            egui::FontId::proportional(11.0),
            p.text,
        );
        if let Some(e) = extra {
            pt.text(
                egui::pos2(vx + sw + 4.0, rect.center().y),
                egui::Align2::LEFT_CENTER,
                e,
                egui::FontId::proportional(10.0),
                p.weak,
            );
        }
        resp.on_hover_text(value);
    }

    fn pills(&self, ui: &mut Ui, v: &View) {
        let p = palette(ui.visuals().dark_mode);
        let arrow_w = 18.0;
        let w = ((ui.available_width() - arrow_w - 12.0) / 2.0).max(60.0);
        let size_txt = format!("({})", size_str(v.total_size));
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let extra = if v.total_size > 0 {
                Some(size_txt.as_str())
            } else {
                None
            };
            self.pill(ui, w, Icon::Drive, K::FromLabel, &v.src_label, extra);
            let (r, _) = ui.allocate_exact_size(egui::vec2(arrow_w, 27.0), Sense::hover());
            paint_icon(ui.painter(), r.center(), Icon::Arrow, p.weak);
            self.pill(
                ui,
                w,
                Icon::Folder,
                K::ToLabel,
                &v.dest.to_string_lossy(),
                None,
            );
        });
    }

    /// Tarjeta central: archivo en curso, progreso total y velocidad con mini-gráfica.
    fn transfer_card(&mut self, ui: &mut Ui, v: &View) {
        let p = palette(ui.visuals().dark_mode);
        let done = matches!(v.phase, Phase::Finished | Phase::Cancelled);
        let active = v.phase == Phase::Copying && !v.paused;
        let accent = match v.phase {
            Phase::Finished if v.errors => WARN,
            Phase::Finished => OK,
            Phase::Cancelled => p.weak,
            _ if v.paused => YELLOW,
            _ => ACCENT,
        };
        let file_frac = if v.file_size > 0 {
            (v.file_done as f64 / v.file_size as f64).clamp(0.0, 1.0) as f32
        } else if done && v.phase == Phase::Finished {
            1.0
        } else {
            0.0
        };

        egui::Frame::new()
            .fill(p.card)
            .stroke(Stroke::new(
                1.0,
                if v.prompt.is_some() {
                    WARN
                } else {
                    p.card_stroke
                },
            ))
            .corner_radius(12)
            .inner_margin(Margin::same(10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing = egui::vec2(6.0, 4.0);

                // --- bloque 1: archivo en curso
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let right = match v.phase {
                            Phase::Copying => {
                                let eta = if v.paused {
                                    None
                                } else {
                                    eta_for(v.file_size - v.file_done, v.speed)
                                };
                                format!(
                                    "{:.0}% • {}",
                                    file_frac * 100.0,
                                    fill(self.t(K::InlineRemaining), &hms_or_dash(eta))
                                )
                            }
                            Phase::Finished | Phase::Cancelled => format_hms(v.elapsed),
                            _ => String::new(),
                        };
                        ui.label(RichText::new(right).size(10.5).color(p.weak));
                        let (name, bytes) = match v.phase {
                            Phase::Queued => (self.t(K::PhaseQueued).to_string(), String::new()),
                            Phase::Listing => (self.t(K::PhaseListing).to_string(), String::new()),
                            Phase::Finished => (self.t(K::PhaseDone).to_string(), String::new()),
                            Phase::Cancelled => {
                                (self.t(K::PhaseCancelled).to_string(), String::new())
                            }
                            Phase::Copying if v.cur_src.as_os_str().is_empty() => {
                                (self.t(K::PhaseListing).to_string(), String::new())
                            }
                            Phase::Copying => (
                                file_name(&v.cur_src),
                                format!("({})", pair_str(v.file_done, v.file_size)),
                            ),
                        };
                        // los tamaños van pegados a la derecha; el nombre (largo) se recorta con «…»
                        if !bytes.is_empty() {
                            ui.label(RichText::new(bytes).size(10.5).color(p.weak));
                        }
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            ui.add(
                                egui::Label::new(RichText::new(name).size(12.0).strong())
                                    .truncate(),
                            );
                        });
                    });
                });
                if v.phase == Phase::Listing && !v.listing_dir.is_empty() {
                    ui.add(
                        egui::Label::new(RichText::new(&v.listing_dir).size(10.0).color(p.weak))
                            .truncate(),
                    );
                }
                knob_bar(ui, file_frac, accent, p.track, active);

                // --- bloque 2: progreso total
                let r = ui.max_rect();
                ui.painter().line_segment(
                    [
                        egui::pos2(r.min.x, ui.cursor().min.y),
                        egui::pos2(r.max.x, ui.cursor().min.y),
                    ],
                    Stroke::new(1.0, p.card_stroke.gamma_multiply(0.6)),
                );
                ui.add_space(3.0);
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let eta = if v.paused { None } else { v.eta };
                        if !done {
                            ui.label(RichText::new(hms_or_dash(eta)).size(10.5).color(p.weak));
                            ui.label(RichText::new("•").size(10.5).color(p.weak));
                        }
                        ui.label(
                            RichText::new(format!("{:.0}%", v.frac * 100.0))
                                .size(10.5)
                                .strong()
                                .color(ACCENT),
                        );
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            let counter = if done {
                                fill(
                                    self.t(if v.files_total == 1 {
                                        K::SumFiles1
                                    } else {
                                        K::SumFilesN
                                    }),
                                    &v.files_total.to_string(),
                                )
                            } else if v.files_total == 0 {
                                String::new()
                            } else {
                                fmt(
                                    self.t(K::FileXofY),
                                    &[
                                        &(v.files_done + 1).min(v.files_total.max(1)).to_string(),
                                        &v.files_total.to_string(),
                                    ],
                                )
                            };
                            let head = if counter.is_empty() {
                                self.t(K::TotalProgress).to_string()
                            } else {
                                format!("{} • {}", self.t(K::TotalProgress), counter)
                            };
                            ui.add(
                                egui::Label::new(
                                    RichText::new(head)
                                        .size(11.0)
                                        .color(p.text.gamma_multiply(0.85)),
                                )
                                .truncate(),
                            );
                        });
                    });
                });
                // total copiado, bien visible: «850.20 MB copiados de 1.25 GB»
                let show_total =
                    matches!(v.phase, Phase::Copying | Phase::Finished | Phase::Cancelled);
                ui.horizontal(|ui| {
                    if !show_total {
                        return;
                    }
                    ui.spacing_mut().item_spacing.x = 5.0;
                    ui.label(RichText::new(size_str(v.total_done)).size(17.0).strong());
                    if done && v.phase == Phase::Finished {
                        ui.label(
                            RichText::new(self.t(K::CopiedDone))
                                .size(11.5)
                                .color(p.weak),
                        );
                    } else {
                        ui.label(RichText::new(self.t(K::CopiedOf)).size(11.5).color(p.weak));
                        ui.label(
                            RichText::new(size_str(v.total_size))
                                .size(13.0)
                                .strong()
                                .color(p.text.gamma_multiply(0.9)),
                        );
                    }
                });
                total_bar(ui, v.frac, p.track);

                // --- velocidad y mini-gráfica
                ui.add_space(2.0);
                ui.horizontal(|ui| {
                    let dot = match v.phase {
                        Phase::Copying if !v.paused => ACCENT,
                        Phase::Copying => YELLOW,
                        _ => p.weak,
                    };
                    let (r, _) = ui.allocate_exact_size(egui::vec2(8.0, 8.0), Sense::hover());
                    ui.painter().circle_filled(r.center(), 3.0, dot);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let (rect, _) =
                            ui.allocate_exact_size(egui::vec2(126.0, 20.0), Sense::hover());
                        let n = v.speed_hist.len();
                        let tail = &v.speed_hist[n.saturating_sub(60)..];
                        sparkline(ui.painter(), rect, tail, ACCENT);
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            let txt = match v.phase {
                                Phase::Copying if v.paused => self.t(K::PhasePaused).to_string(),
                                Phase::Copying if v.speed < 1.0 => "—".to_string(),
                                Phase::Copying => format!("{} ", speed_str(v.speed)),
                                _ => String::new(),
                            };
                            ui.label(
                                RichText::new(txt)
                                    .size(11.5)
                                    .color(p.text.gamma_multiply(0.92)),
                            );
                            if v.phase == Phase::Copying && !v.paused && v.speed >= 1.0 {
                                ui.label(
                                    RichText::new(format!(
                                        "({} KB/s)",
                                        group3((v.speed / 1024.0) as i64)
                                    ))
                                    .size(10.5)
                                    .color(p.weak),
                                );
                            }
                        });
                    });
                });
            });
    }

    /// Fila de controles: Pausar / Saltar / Cancelar y el botón de detalles.
    fn controls(&mut self, ui: &mut Ui, v: &View, actions: &mut Vec<Action>) {
        let p = palette(ui.visuals().dark_mode);
        let done = matches!(v.phase, Phase::Finished | Phase::Cancelled);
        let copying = v.phase == Phase::Copying;
        let open = !self.collapsed.contains(&v.id);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            if done {
                if ctl_button(
                    ui,
                    Icon::Cross,
                    self.t(K::Remove),
                    p.elevated,
                    p.text,
                    Some(p.card_stroke),
                    true,
                )
                .clicked()
                {
                    actions.push(Action::Remove(v.id));
                }
            } else {
                let (icon, label) = if v.paused {
                    (Icon::Play, self.t(K::Resume))
                } else {
                    (Icon::Pause, self.t(K::Pause))
                };
                if ctl_button(
                    ui,
                    icon,
                    label,
                    YELLOW,
                    Color32::from_rgb(0x18, 0x1a, 0x1f),
                    None,
                    copying,
                )
                .clicked()
                {
                    v.shared.pause.store(!v.paused, Ordering::Relaxed);
                }
                if ctl_button(
                    ui,
                    Icon::Skip,
                    self.t(K::SkipFile),
                    p.elevated,
                    p.text,
                    Some(p.card_stroke),
                    copying,
                )
                .clicked()
                {
                    v.shared.skip.store(true, Ordering::Relaxed);
                }
                if ctl_button(
                    ui,
                    Icon::Cross,
                    self.t(K::Cancel),
                    RED_BTN,
                    Color32::WHITE,
                    None,
                    true,
                )
                .clicked()
                {
                    actions.push(Action::Cancel(v.id));
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let label = if open {
                    self.t(K::CollapseDetails)
                } else {
                    self.t(K::ShowDetails)
                };
                if ctl_button(
                    ui,
                    Icon::Chevron(open),
                    label,
                    p.card,
                    p.text,
                    Some(p.card_stroke),
                    true,
                )
                .clicked()
                {
                    if open {
                        self.collapsed.insert(v.id);
                    } else {
                        self.collapsed.remove(&v.id);
                    }
                }
            });
        });
    }

    // ---------------------------------------------------------------- cajón de detalles

    fn drawer(&mut self, ui: &mut Ui, v: &View, actions: &mut Vec<Action>) {
        let p = palette(ui.visuals().dark_mode);
        let tab = self.tabs.get(&v.id).copied().unwrap_or_default();
        let remaining = v.files_total.saturating_sub(v.files_done) as usize;

        // pestañas
        let items = [
            (
                DetailTab::CopyList,
                format!("{} ({remaining})", self.t(K::TabCopyList)),
            ),
            (
                DetailTab::ErrorLog,
                format!("{} ({})", self.t(K::ErrorLog), v.log_len),
            ),
            (DetailTab::Options, self.t(K::TabOptions).to_string()),
            (DetailTab::Graph, self.t(K::TabGraph).to_string()),
        ];
        let nav = egui::Frame::new()
            .fill(p.bg)
            .inner_margin(Margin::symmetric(10, 0))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    for (t, label) in items {
                        let sel = t == tab;
                        let color = if sel { p.text } else { p.weak };
                        let font = egui::FontId::proportional(11.0);
                        let w = text_w(ui, &label, 11.0) + 16.0;
                        let (rect, resp) =
                            ui.allocate_exact_size(egui::vec2(w, 30.0), Sense::click());
                        let col = if resp.hovered() && !sel {
                            p.text.gamma_multiply(0.8)
                        } else {
                            color
                        };
                        ui.painter().text(
                            rect.center(),
                            egui::Align2::CENTER_CENTER,
                            label,
                            font,
                            col,
                        );
                        if sel {
                            ui.painter().rect_filled(
                                egui::Rect::from_min_max(
                                    egui::pos2(rect.min.x, rect.max.y - 2.0),
                                    egui::pos2(rect.max.x, rect.max.y),
                                ),
                                1,
                                ACCENT,
                            );
                        }
                        if resp.clicked() {
                            self.tabs.insert(v.id, t);
                        }
                    }
                });
            });
        let nr = nav.response.rect;
        ui.painter().line_segment(
            [nr.left_top(), nr.right_top()],
            Stroke::new(1.0, p.card_stroke),
        );
        ui.painter().line_segment(
            [nr.left_bottom(), nr.right_bottom()],
            Stroke::new(1.0, p.card_stroke),
        );

        // contenido (altura fija)
        egui::Frame::new()
            .fill(p.drawer)
            .inner_margin(Margin::same(8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.set_height(DRAWER_H - 16.0);
                ui.spacing_mut().item_spacing = egui::vec2(6.0, 4.0);
                match tab {
                    DetailTab::CopyList => self.tab_copy_list(ui, v),
                    DetailTab::ErrorLog => self.tab_errors(ui, v, actions),
                    DetailTab::Options => self.tab_options(ui, v),
                    DetailTab::Graph => self.tab_graph(ui, v),
                }
            });
    }

    fn tab_copy_list(&mut self, ui: &mut Ui, v: &View) {
        let p = palette(ui.visuals().dark_mode);
        if self.sel_job != v.id {
            self.sel_job = v.id;
            self.sel_rows.clear();
            self.sel_anchor = None;
        }
        let present: HashSet<u64> = v.pending.iter().map(|i| i.id).collect();
        self.sel_rows.retain(|id| present.contains(id));
        let ids: Vec<u64> = v
            .pending
            .iter()
            .filter(|i| self.sel_rows.contains(&i.id))
            .map(|i| i.id)
            .collect();
        let done = matches!(v.phase, Phase::Finished | Phase::Cancelled);
        let editing = !done;
        let has_sel = !ids.is_empty() && editing;
        let all_held = !ids.is_empty()
            && v.pending
                .iter()
                .filter(|i| ids.contains(&i.id))
                .all(|i| i.held);
        let sh = &v.shared;
        let can_io = editing && !matches!(v.phase, Phase::Queued);

        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            // barra lateral de la cola (2 columnas para que quepan todas las acciones)
            egui::Frame::new()
                .fill(p.card)
                .stroke(Stroke::new(1.0, p.card_stroke))
                .corner_radius(8)
                .inner_margin(Margin::symmetric(4, 5))
                .show(ui, |ui| {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing = egui::vec2(2.0, 2.0);
                        let lang = self.lang;
                        let tip = move |k: K| k.tr(lang);
                        ui.horizontal(|ui| {
                            if icon_box(ui, Icon::Up, tip(K::MoveUp), None, has_sel).clicked() {
                                sh.send(QueueCmd::Move {
                                    ids: ids.clone(),
                                    to: MoveTo::Up,
                                });
                            }
                            if icon_box(ui, Icon::Down, tip(K::MoveDown), None, has_sel).clicked() {
                                sh.send(QueueCmd::Move {
                                    ids: ids.clone(),
                                    to: MoveTo::Down,
                                });
                            }
                        });
                        ui.horizontal(|ui| {
                            if icon_box(ui, Icon::Top, tip(K::MoveTop), None, has_sel).clicked() {
                                sh.send(QueueCmd::Move {
                                    ids: ids.clone(),
                                    to: MoveTo::Top,
                                });
                            }
                            if icon_box(ui, Icon::Bottom, tip(K::MoveBottom), None, has_sel)
                                .clicked()
                            {
                                sh.send(QueueCmd::Move {
                                    ids: ids.clone(),
                                    to: MoveTo::Bottom,
                                });
                            }
                        });
                        let (sep, _) =
                            ui.allocate_exact_size(egui::vec2(42.0, 5.0), Sense::hover());
                        ui.painter().line_segment(
                            [
                                egui::pos2(sep.min.x + 6.0, sep.center().y),
                                egui::pos2(sep.max.x - 6.0, sep.center().y),
                            ],
                            Stroke::new(1.0, p.card_stroke),
                        );
                        ui.horizontal(|ui| {
                            if icon_box(ui, Icon::Plus, tip(K::AddFile), Some(ACCENT), editing)
                                .clicked()
                            {
                                let sources = shell::pick_files();
                                if !sources.is_empty() {
                                    sh.send(QueueCmd::Add {
                                        sources,
                                        dest: v.dest.clone(),
                                    });
                                }
                            }
                            if icon_box(ui, Icon::Folder, tip(K::AddDir), None, editing).clicked() {
                                if let Some(d) = shell::pick_folder() {
                                    sh.send(QueueCmd::Add {
                                        sources: vec![d],
                                        dest: v.dest.clone(),
                                    });
                                }
                            }
                        });
                        ui.horizontal(|ui| {
                            if icon_box(ui, Icon::Minus, tip(K::Remove), Some(DANGER), has_sel)
                                .clicked()
                            {
                                sh.send(QueueCmd::Remove(ids.clone()));
                                self.sel_rows.clear();
                            }
                            let (hi, hk) = if all_held {
                                (Icon::Play, K::ResumeSel)
                            } else {
                                (Icon::Pause, K::HoldSel)
                            };
                            if icon_box(ui, hi, tip(hk), None, has_sel).clicked() {
                                sh.send(QueueCmd::Hold {
                                    ids: ids.clone(),
                                    hold: !all_held,
                                });
                            }
                        });
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            if icon_box(ui, Icon::Save, tip(K::SaveQueue), None, can_io).clicked() {
                                let path = shell::save_file("copia.scl")
                                    .unwrap_or_else(|| paths::data_dir().join("copia.scl"));
                                sh.send(QueueCmd::Save(path));
                            }
                            if icon_box(ui, Icon::Load, tip(K::LoadQueue), None, can_io).clicked() {
                                if let Some(f) = shell::pick_files().into_iter().next() {
                                    sh.send(QueueCmd::Load(f));
                                }
                            }
                        });
                    });
                });

            // tabla
            let table_w = ui.available_width();
            egui::Frame::new()
                .fill(p.card)
                .stroke(Stroke::new(1.0, p.card_stroke))
                .corner_radius(8)
                .inner_margin(Margin::ZERO)
                .show(ui, |ui| {
                    ui.set_width(table_w - 2.0);
                    ui.set_height(DRAWER_H - 18.0);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
                        self.pending_table(ui, v, table_w - 2.0);
                    });
                });
        });
    }

    fn pending_table(&mut self, ui: &mut Ui, v: &View, width: f32) {
        let p = palette(ui.visuals().dark_mode);
        let head_bg = blend(p.card, p.drawer, 0.5);
        let cols = [0.52, 0.24, 0.24].map(|f| (width * f).floor());
        let row_h = 22.0;
        let pad = 8.0;

        // cabecera
        let (hr, _) = ui.allocate_exact_size(egui::vec2(width, 22.0), Sense::hover());
        ui.painter().rect_filled(
            hr,
            CornerRadius {
                nw: 8,
                ne: 8,
                sw: 0,
                se: 0,
            },
            head_bg,
        );
        let titles = [
            (K::Source, egui::Align2::LEFT_CENTER),
            (K::ColSize, egui::Align2::RIGHT_CENTER),
            (K::ColStatus, egui::Align2::RIGHT_CENTER),
        ];
        let mut x = hr.min.x;
        for (w, (k, al)) in cols.iter().zip(titles) {
            let ax = if al == egui::Align2::LEFT_CENTER {
                x + pad
            } else {
                x + w - pad
            };
            ui.painter().text(
                egui::pos2(ax, hr.center().y),
                al,
                self.t(k).to_uppercase(),
                egui::FontId::proportional(9.5),
                p.weak,
            );
            x += w;
        }
        ui.painter().line_segment(
            [hr.left_bottom(), hr.right_bottom()],
            Stroke::new(1.0, p.card_stroke),
        );

        let body_h = DRAWER_H - 18.0 - 22.0 - 20.0;
        let modifiers = ui.input(|i| i.modifiers);
        let order: Vec<u64> = v.pending.iter().map(|i| i.id).collect();
        let mut clicked: Option<u64> = None;

        egui::ScrollArea::vertical()
            .max_height(body_h)
            .min_scrolled_height(body_h)
            .auto_shrink([false, false])
            .id_salt(("rows", v.id))
            .show(ui, |ui| {
                if v.pending.is_empty() {
                    ui.add_space(24.0);
                    ui.vertical_centered(|ui| {
                        ui.label(RichText::new(self.t(K::NoPending)).size(11.0).color(p.weak));
                    });
                }
                for (idx, it) in v.pending.iter().enumerate() {
                    let selected = self.sel_rows.contains(&it.id);
                    let (rect, resp) =
                        ui.allocate_exact_size(egui::vec2(width, row_h), Sense::click());
                    if selected {
                        ui.painter()
                            .rect_filled(rect, 0, ACCENT.gamma_multiply(0.20));
                    } else if resp.hovered() {
                        ui.painter()
                            .rect_filled(rect, 0, p.elevated.gamma_multiply(0.6));
                    }
                    if idx > 0 {
                        ui.painter().line_segment(
                            [rect.left_top(), rect.right_top()],
                            Stroke::new(1.0, p.card_stroke.gamma_multiply(0.5)),
                        );
                    }
                    let (status, scol) = if idx == 0 && v.phase == Phase::Copying {
                        (self.t(K::PhaseCopying).to_string(), ACCENT)
                    } else if it.held {
                        (self.t(K::PhasePaused).to_string(), YELLOW)
                    } else {
                        (self.t(K::StatusWaiting).to_string(), p.weak)
                    };
                    let name = elide(&file_name(&it.src), ((cols[0] - 2.0 * pad) / 6.2) as usize);
                    let pt = ui.painter();
                    pt.text(
                        egui::pos2(rect.min.x + pad, rect.center().y),
                        egui::Align2::LEFT_CENTER,
                        name,
                        egui::FontId::proportional(11.5),
                        p.text,
                    );
                    pt.text(
                        egui::pos2(rect.min.x + cols[0] + cols[1] - pad, rect.center().y),
                        egui::Align2::RIGHT_CENTER,
                        size_str(it.size),
                        egui::FontId::proportional(11.0),
                        p.weak,
                    );
                    pt.text(
                        egui::pos2(rect.max.x - pad, rect.center().y),
                        egui::Align2::RIGHT_CENTER,
                        status,
                        egui::FontId::proportional(11.0),
                        scol,
                    );
                    resp.clone().on_hover_text(format!(
                        "{}\n→ {}",
                        it.src.display(),
                        it.dest.display()
                    ));
                    if resp.clicked() {
                        clicked = Some(it.id);
                    }
                }
            });

        // pie: total acumulado
        let (fr, _) = ui.allocate_exact_size(egui::vec2(width, 20.0), Sense::hover());
        ui.painter().rect_filled(
            fr,
            CornerRadius {
                nw: 0,
                ne: 0,
                sw: 8,
                se: 8,
            },
            head_bg,
        );
        ui.painter().line_segment(
            [fr.left_top(), fr.right_top()],
            Stroke::new(1.0, p.card_stroke),
        );
        let cnt = if v.files_total == 1 {
            self.t(K::SumFiles1).to_string()
        } else {
            fill(self.t(K::SumFilesN), &v.files_total.to_string())
        };
        ui.painter().text(
            egui::pos2(fr.min.x + pad, fr.center().y),
            egui::Align2::LEFT_CENTER,
            format!("{}: {}", self.t(K::Total), cnt),
            egui::FontId::proportional(10.0),
            p.weak,
        );
        ui.painter().text(
            egui::pos2(fr.max.x - pad, fr.center().y),
            egui::Align2::RIGHT_CENTER,
            fill(self.t(K::Accumulated), &size_str(v.total_size)),
            egui::FontId::proportional(10.0),
            p.text,
        );

        if let Some(id) = clicked {
            if modifiers.shift {
                if let (Some(ai), Some(bi)) = (
                    self.sel_anchor
                        .and_then(|a| order.iter().position(|x| *x == a)),
                    order.iter().position(|x| *x == id),
                ) {
                    let (lo, hi) = (ai.min(bi), ai.max(bi));
                    self.sel_rows = order[lo..=hi].iter().copied().collect();
                }
            } else if modifiers.command || modifiers.ctrl {
                if !self.sel_rows.remove(&id) {
                    self.sel_rows.insert(id);
                }
                self.sel_anchor = Some(id);
            } else {
                self.sel_rows.clear();
                self.sel_rows.insert(id);
                self.sel_anchor = Some(id);
            }
        }
    }

    fn tab_errors(&mut self, ui: &mut Ui, v: &View, actions: &mut Vec<Action>) {
        let p = palette(ui.visuals().dark_mode);
        egui::Frame::new()
            .fill(p.card)
            .stroke(Stroke::new(1.0, p.card_stroke))
            .corner_radius(8)
            .inner_margin(Margin::same(10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.set_height(DRAWER_H - 16.0 - 22.0);
                if v.log.is_empty() {
                    ui.add_space(28.0);
                    ui.vertical_centered(|ui| {
                        let (r, _) = ui.allocate_exact_size(egui::vec2(28.0, 28.0), Sense::hover());
                        ui.painter()
                            .circle_filled(r.center(), 14.0, OK.gamma_multiply(0.16));
                        let c = r.center();
                        let st = Stroke::new(1.8, OK);
                        ui.painter().line_segment(
                            [c + egui::vec2(-5.0, 0.5), c + egui::vec2(-1.5, 4.0)],
                            st,
                        );
                        ui.painter().line_segment(
                            [c + egui::vec2(-1.5, 4.0), c + egui::vec2(5.5, -4.0)],
                            st,
                        );
                        ui.label(RichText::new(self.t(K::NoErrorsTitle)).size(11.5).strong());
                        ui.label(
                            RichText::new(self.t(K::NoErrorsHint))
                                .size(10.0)
                                .color(p.weak),
                        );
                    });
                } else {
                    egui::ScrollArea::vertical()
                        .max_height(DRAWER_H - 16.0 - 22.0 - 30.0)
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            for e in &v.log {
                                ui.label(
                                    RichText::new(format!(
                                        "[{}] {} — {}: {}",
                                        e.at,
                                        e.action,
                                        file_name(&e.target),
                                        e.text
                                    ))
                                    .size(10.5)
                                    .color(p.weak),
                                );
                            }
                        });
                }
            });
        ui.horizontal(|ui| {
            let pol = collision_key(v.policies.collision).tr(self.lang);
            let err = error_key(v.policies.error).tr(self.lang);
            ui.label(
                RichText::new(format!(
                    "{}: {pol} • {}: {err}",
                    self.t(K::PolicyWord),
                    self.t(K::OnErrorShort)
                ))
                .size(10.0)
                .color(p.weak),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if !v.log.is_empty() && title_button(ui, self.t(K::SaveLog), None).clicked() {
                    actions.push(Action::SaveLog(v.id));
                }
            });
        });
    }

    /// Una fila de opción: título, descripción y el control a la derecha.
    fn option_row(
        &self,
        ui: &mut Ui,
        title: &str,
        desc: &str,
        first: bool,
        control: impl FnOnce(&mut Ui),
    ) {
        let p = palette(ui.visuals().dark_mode);
        if !first {
            let r = ui.cursor();
            ui.painter().line_segment(
                [
                    r.left_top(),
                    egui::pos2(r.left() + ui.available_width(), r.top()),
                ],
                Stroke::new(1.0, p.card_stroke.gamma_multiply(0.6)),
            );
            ui.add_space(5.0);
        }
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.label(RichText::new(title).size(11.5).strong());
                ui.label(RichText::new(desc).size(9.5).color(p.weak));
            });
            ui.with_layout(Layout::right_to_left(Align::Center), control);
        });
        ui.add_space(3.0);
    }

    fn tab_options(&mut self, ui: &mut Ui, v: &View) {
        let p = palette(ui.visuals().dark_mode);
        let lang = self.lang;
        let sh = v.shared.clone();
        egui::Frame::new()
            .fill(p.card)
            .stroke(Stroke::new(1.0, p.card_stroke))
            .corner_radius(8)
            .inner_margin(Margin::same(10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.set_height(DRAWER_H - 16.0 - 2.0);
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .id_salt(("opt_scroll", v.id))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width() - 6.0);
                        // límite de velocidad
                        self.option_row(
                            ui,
                            self.t(K::SpeedLimit),
                            self.t(K::SpeedLimitDesc),
                            true,
                            |ui| {
                                let mut on = v.throttle_on;
                                if ui.checkbox(&mut on, "").changed() {
                                    sh.throttle_on.store(on, Ordering::Relaxed);
                                }
                            },
                        );
                        if v.throttle_on {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().slider_width = 220.0;
                                let mut idx = nearest_index(v.throttle_kb);
                                let r = ui.add(
                                    egui::Slider::new(&mut idx, 1..=69)
                                        .show_value(false)
                                        .trailing_fill(true),
                                );
                                if r.changed() {
                                    sh.throttle_kb.store(
                                        index_to_speed_limit(idx).max(1) as i64,
                                        Ordering::Relaxed,
                                    );
                                }
                                ui.label(
                                    RichText::new(kb_label(v.throttle_kb))
                                        .size(11.0)
                                        .color(p.weak),
                                );
                            });
                            ui.add_space(3.0);
                        }
                        // si el archivo existe
                        self.option_row(
                            ui,
                            self.t(K::DefaultCollision),
                            self.t(K::CollisionDesc),
                            false,
                            |ui| {
                                let mut col = v.policies.collision;
                                egui::ComboBox::from_id_salt(("opt_col", v.id))
                                    .selected_text(collision_key(col).tr(lang))
                                    .show_ui(ui, |ui| {
                                        for a in [
                                            CollisionAction::None,
                                            CollisionAction::Skip,
                                            CollisionAction::Overwrite,
                                            CollisionAction::Resume,
                                            CollisionAction::OverwriteIfDifferent,
                                            CollisionAction::RenameNew,
                                            CollisionAction::RenameOld,
                                        ] {
                                            ui.selectable_value(
                                                &mut col,
                                                a,
                                                collision_key(a).tr(lang),
                                            );
                                        }
                                    });
                                if col != v.policies.collision {
                                    sh.set_policies(|p| p.collision = col);
                                }
                            },
                        );
                        // si hay un error
                        self.option_row(
                            ui,
                            self.t(K::DefaultError),
                            self.t(K::ErrorDesc),
                            false,
                            |ui| {
                                let mut err = v.policies.error;
                                egui::ComboBox::from_id_salt(("opt_err", v.id))
                                    .selected_text(error_key(err).tr(lang))
                                    .show_ui(ui, |ui| {
                                        for a in [
                                            CopyErrorAction::None,
                                            CopyErrorAction::Skip,
                                            CopyErrorAction::Retry,
                                            CopyErrorAction::EndOfList,
                                        ] {
                                            ui.selectable_value(&mut err, a, error_key(a).tr(lang));
                                        }
                                    });
                                if err != v.policies.error {
                                    sh.set_policies(|p| p.error = err);
                                }
                            },
                        );
                        // cerrar al completar
                        self.option_row(
                            ui,
                            self.t(K::AutoCloseTitle),
                            self.t(K::AutoCloseDesc),
                            false,
                            |ui| {
                                let mut on = v.auto_close;
                                if ui.checkbox(&mut on, "").changed() {
                                    sh.auto_close.store(on, Ordering::Relaxed);
                                }
                            },
                        );
                    });
            });
    }

    fn tab_graph(&mut self, ui: &mut Ui, v: &View) {
        let p = palette(ui.visuals().dark_mode);
        let nz: Vec<f32> = v.speed_hist.iter().copied().filter(|s| *s > 0.0).collect();
        let avg = if nz.is_empty() {
            0.0
        } else {
            nz.iter().sum::<f32>() as f64 / nz.len() as f64
        };
        egui::Frame::new()
            .fill(p.card)
            .stroke(Stroke::new(1.0, p.card_stroke))
            .corner_radius(8)
            .inner_margin(Margin::same(10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.set_height(DRAWER_H - 16.0 - 2.0);
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(self.t(K::GraphTitle))
                            .size(10.5)
                            .color(p.weak),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(
                            RichText::new(speed_str(avg))
                                .size(10.5)
                                .strong()
                                .color(ACCENT),
                        );
                        ui.label(
                            RichText::new(format!("{}:", self.t(K::GraphAvg)))
                                .size(10.5)
                                .color(p.weak),
                        );
                        ui.add_space(8.0);
                        ui.label(RichText::new(speed_str(v.peak)).size(10.5).strong());
                        ui.label(
                            RichText::new(format!("{}:", self.t(K::GraphPeak)))
                                .size(10.5)
                                .color(p.weak),
                        );
                    });
                });
                let h = DRAWER_H - 16.0 - 2.0 - 20.0 - 34.0;
                let (rect, _) =
                    ui.allocate_exact_size(egui::vec2(ui.available_width(), h), Sense::hover());
                let pt = ui.painter();
                pt.rect_filled(rect, 5, p.bg);
                pt.rect_stroke(
                    rect,
                    5,
                    Stroke::new(1.0, p.card_stroke.gamma_multiply(0.8)),
                    egui::StrokeKind::Inside,
                );
                for i in 1..4 {
                    let y = rect.min.y + rect.height() * i as f32 / 4.0;
                    // línea guía discontinua
                    let mut x = rect.min.x + 3.0;
                    while x < rect.max.x - 3.0 {
                        pt.line_segment(
                            [
                                egui::pos2(x, y),
                                egui::pos2((x + 3.0).min(rect.max.x - 3.0), y),
                            ],
                            Stroke::new(0.8, p.card_stroke),
                        );
                        x += 6.0;
                    }
                }
                let n = v.speed_hist.len();
                sparkline(
                    ui.painter(),
                    rect.shrink(4.0),
                    &v.speed_hist[n.saturating_sub(60)..],
                    ACCENT,
                );
                ui.horizontal(|ui| {
                    ui.label(RichText::new("-30s").size(9.5).color(p.weak));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(RichText::new(self.t(K::GraphNow)).size(9.5).color(p.weak));
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            ui.add_space((ui.available_width() / 2.0 - 40.0).max(0.0));
                            ui.label(RichText::new("-15s").size(9.5).color(p.weak));
                        });
                    });
                });
            });
    }
}

// ---------------------------------------------------------------------------- utilidades

fn source_label(spec: &JobSpec, many: &str) -> String {
    if let Some(l) = &spec.list_file {
        return l.to_string_lossy().into_owned();
    }
    let parents: HashSet<PathBuf> = spec
        .sources
        .iter()
        .filter_map(|s| s.parent().map(|p| p.to_path_buf()))
        .collect();
    if parents.len() == 1 {
        let mut s = parents
            .into_iter()
            .next()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        if !s.ends_with(['\\', '/']) {
            s.push(if cfg!(windows) { '\\' } else { '/' });
        }
        s
    } else {
        format!("{} {}", spec.sources.len(), many.to_lowercase())
    }
}

/// `HH:MM:SS` (la maqueta usa siempre tres campos).
fn format_hms(d: Duration) -> String {
    let s = d.as_secs();
    format!("{:02}:{:02}:{:02}", s / 3600, (s % 3600) / 60, s % 60)
}

/// Recorta por el medio con «…» si no cabe.
fn elide(s: &str, max: usize) -> String {
    let n = s.chars().count();
    if n <= max || max < 6 {
        return s.to_string();
    }
    let keep = max - 1;
    let head = keep * 2 / 3;
    let tail = keep - head;
    let h: String = s.chars().take(head).collect();
    let t: String = s.chars().skip(n - tail).collect();
    format!("{h}…{t}")
}

/// `1,234` con separadores de miles.
#[allow(unknown_lints, clippy::manual_is_multiple_of)]
fn group3(n: i64) -> String {
    let s = n.abs().to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    if n < 0 {
        format!("-{out}")
    } else {
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn helpers() {
        assert_eq!(group3(6016), "6,016");
        assert_eq!(group3(12), "12");
        assert_eq!(format_hms(Duration::from_secs(378)), "00:06:18");
        assert_eq!(elide("abcdefghij", 20), "abcdefghij");
        assert!(elide("a_very_long_file_name.iso", 12).contains('…'));
    }

    #[test]
    fn pairs_use_the_unit_of_the_total() {
        assert_eq!(pair_str(68_000_000, 200_000_000), "64.85 / 190.73 MB");
        assert_eq!(pair_str(512, 2048), "0.50 / 2.00 KB");
    }

    #[test]
    fn eta() {
        assert_eq!(eta_for(1000, 100.0).map(|d| d.as_secs()), Some(10));
        assert_eq!(eta_for(1000, 0.0), None);
    }

    #[test]
    fn source_labels() {
        let spec = JobSpec {
            sources: vec![PathBuf::from("/data/iso/a.iso")],
            dest: PathBuf::from("/x"),
            is_move: false,
            list_file: None,
        };
        // en Windows el separador final es `\`; en el resto `/`
        let label = source_label(&spec, "Sources");
        assert!(
            label.ends_with("iso/") || label.ends_with("iso\\"),
            "{label}"
        );
        let spec2 = JobSpec {
            sources: vec!["/a/x".into(), "/b/y".into()],
            ..spec
        };
        assert_eq!(source_label(&spec2, "Orígenes"), "2 orígenes");
    }
}
