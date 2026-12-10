//! Vista principal: cabecera, tira de trabajos, tarjetas Origen → Destino, progreso con gráfica,
//! botones de control y panel de detalles (lista de copia editable, errores, opciones, gráfica).

use std::sync::atomic::Ordering;

use eframe::egui::{self, Align, Color32, Layout, Margin, RichText, Sense, Stroke, Ui};

use supercopier::common::{index_to_speed_limit, CollisionAction, CopyErrorAction};
use supercopier::copier::{MoveTo, QueueCmd};

use super::*;
use crate::i18n::fmt;
use crate::theme::{gradient_bar, icon_button_w, paint_icon, sparkline, Icon, RED_BTN, YELLOW};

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

/// Botón de la barra lateral: todos con el mismo ancho y alto.
fn toolbar_button(ui: &mut Ui, icon: Icon, label: &str, enabled: bool) -> egui::Response {
    let w = ui.available_width();
    icon_button_w(ui, icon, label, enabled, w, 25.0)
}

/// Botón grande con color de relleno propio e icono dibujado.
fn big_button(
    ui: &mut Ui,
    icon: Icon,
    label: &str,
    fill: Color32,
    fg: Color32,
    enabled: bool,
) -> egui::Response {
    let w = label.chars().count() as f32 * 8.2 + 50.0;
    let (rect, resp) = ui.allocate_exact_size(
        egui::vec2(w, 36.0),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let mut f = if resp.hovered() && enabled {
        fill.gamma_multiply(1.12)
    } else {
        fill
    };
    if !enabled {
        f = f.gamma_multiply(0.45);
    }
    let p = ui.painter();
    p.rect_filled(rect, 9, f);
    paint_icon(p, egui::pos2(rect.min.x + 20.0, rect.center().y), icon, fg);
    p.text(
        egui::pos2(rect.min.x + 36.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        label,
        egui::FontId::proportional(15.0),
        fg,
    );
    resp
}

impl App {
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
                    phase: g.phase,
                    paused: j.shared.pause.load(Ordering::Relaxed),
                    listing_dir: g.listing_dir.clone(),
                    cur_src: g.current_src.clone(),
                    file_size: g.file_size,
                    frac: g.fraction(),
                    total_size: g.total_size,
                    files_done: g.files_done,
                    files_total: g.files_total,
                    speed: g.speed,
                    peak: g.peak_speed,
                    eta: g.eta(),
                    elapsed: g.elapsed(),
                    throttle_on: j.shared.throttle_on.load(Ordering::Relaxed),
                    throttle_kb: j.shared.throttle_kb.load(Ordering::Relaxed),
                    policies: j.shared.policies(),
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

    /// Resumen para el subtítulo y la barra de título: «Copiando 1 archivo • 0% • 00:06:18 restante».
    pub(super) fn summary_text(&self) -> String {
        let job = self
            .mgr
            .jobs
            .iter()
            .find(|j| Some(j.id) == self.selected && !is_done(j))
            .or_else(|| self.mgr.jobs.iter().find(|j| !is_done(j)));
        let Some(j) = job else {
            return self.t(K::Ready).to_string();
        };
        let g = j.shared.lock();
        let files = if g.files_total == 1 {
            self.t(K::SumFiles1).to_string()
        } else {
            fill(self.t(K::SumFilesN), &g.files_total.to_string())
        };
        let pct = format!("{:.0}", g.fraction() * 100.0);
        let eta = g.eta().map(format_hms).unwrap_or_else(|| "--:--".into());
        match g.phase {
            Phase::Queued => self.t(K::PhaseQueued).to_string(),
            Phase::Listing => self.t(K::PhaseListing).to_string(),
            _ => fmt(self.t(K::SumCopying), &[&files, &pct, &eta]),
        }
    }

    // ---------------------------------------------------------------- cabecera / pie

    pub(super) fn header(&mut self, ui: &mut Ui) {
        let p = palette(ui.visuals().dark_mode);
        let summary = self.summary_text();
        egui::Panel::top("header")
            .frame(
                egui::Frame::new()
                    .fill(p.bg)
                    .inner_margin(Margin::symmetric(18, 12)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.image((self.logo.id(), egui::vec2(38.0, 38.0)));
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        ui.label(RichText::new(self.t(K::AppName)).size(19.0).strong());
                        ui.label(RichText::new(summary).small().color(p.weak));
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button(self.t(K::About)).clicked() {
                            self.show_about = true;
                        }
                        if ui.button(self.t(K::Settings)).clicked() {
                            self.settings_dlg = Some(SettingsDlg {
                                draft: self.settings.clone(),
                                tab: Tab::General,
                                autostart: shell::autostart_get(),
                            });
                        }
                        if ui.button(self.t(K::Paste)).clicked() {
                            self.paste_button();
                        }
                        if ui.button(self.t(K::LoadList)).clicked() {
                            self.load_list_job();
                        }
                        if primary_button(ui, &format!("+  {}", self.t(K::NewCopy))).clicked() {
                            self.open_new_copy(Vec::new());
                        }
                    });
                });
            });
    }

    fn paste_button(&mut self) {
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
    fn load_list_job(&mut self) {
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

    pub(super) fn footer(&mut self, ui: &mut Ui) {
        let p = palette(ui.visuals().dark_mode);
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
        egui::Panel::bottom("footer")
            .frame(
                egui::Frame::new()
                    .fill(p.bg)
                    .inner_margin(Margin::symmetric(18, 8)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(info).small().color(p.weak));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if any_done && ui.small_button(self.t(K::ClearFinished)).clicked() {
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
                    });
                });
            });
    }

    // ---------------------------------------------------------------- centro

    pub(super) fn central(&mut self, ui: &mut Ui) {
        let p = palette(ui.visuals().dark_mode);
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(p.bg)
                    .inner_margin(Margin::symmetric(18, 0)),
            )
            .show(ui, |ui| {
                ui.add_space(4.0);
                self.staged_banner(ui);
                let views = self.views();

                if views.is_empty() {
                    self.empty_state(ui);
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
                if views.len() > 1 {
                    self.job_strip(ui, &views);
                }
                let Some(v) = views.iter().find(|v| Some(v.id) == self.selected) else {
                    return;
                };
                let mut actions = Vec::new();
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.set_max_width(ui.available_width() - 6.0);
                        self.job_detail(ui, v, &mut actions);
                        ui.add_space(12.0);
                    });
                for a in actions {
                    match a {
                        Action::Cancel(id) => self.mgr.cancel(id),
                        Action::Remove(id) => self.mgr.remove(id),
                        Action::SaveLog(id) => self.save_log(id),
                    }
                }
            });
    }

    fn empty_state(&mut self, ui: &mut Ui) {
        let p = palette(ui.visuals().dark_mode);
        ui.add_space(ui.available_height() * 0.22);
        ui.vertical_centered(|ui| {
            ui.add(
                egui::Image::new((self.logo.id(), egui::vec2(84.0, 84.0)))
                    .tint(Color32::from_white_alpha(150)),
            );
            ui.add_space(6.0);
            ui.label(RichText::new(self.t(K::EmptyTitle)).heading().strong());
            ui.label(RichText::new(self.t(K::EmptyHint)).color(p.weak));
            ui.add_space(14.0);
            ui.horizontal(|ui| {
                let total = 330.0;
                ui.add_space(((ui.available_width() - total) / 2.0).max(0.0));
                if primary_button(ui, &format!("+  {}", self.t(K::NewCopy))).clicked() {
                    self.open_new_copy(Vec::new());
                }
                if ui.button(self.t(K::LoadList)).clicked() {
                    self.load_list_job();
                }
                if ui.button(self.t(K::Paste)).clicked() {
                    self.paste_button();
                }
            });
        });
    }

    /// Tira de trabajos (solo si hay más de uno).
    fn job_strip(&mut self, ui: &mut Ui, views: &[View]) {
        let p = palette(ui.visuals().dark_mode);
        egui::ScrollArea::horizontal()
            .id_salt("job_strip")
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    for v in views {
                        let sel = Some(v.id) == self.selected;
                        let col = match v.phase {
                            Phase::Finished if v.errors => WARN,
                            Phase::Finished => OK,
                            Phase::Cancelled | Phase::Queued => p.weak,
                            _ => ACCENT,
                        };
                        let text = format!("{}  {:.0}%", v.title, v.frac * 100.0);
                        let resp = egui::Frame::new()
                            .fill(if sel { p.card } else { p.bg })
                            .stroke(Stroke::new(1.0, if sel { col } else { p.card_stroke }))
                            .corner_radius(10)
                            .inner_margin(Margin::symmetric(12, 6))
                            .show(ui, |ui| {
                                ui.label(RichText::new(text).color(if sel {
                                    p.text
                                } else {
                                    p.weak
                                }));
                            })
                            .response
                            .interact(Sense::click());
                        if resp.clicked() {
                            self.selected = Some(v.id);
                        }
                    }
                });
            });
        ui.add_space(8.0);
    }

    fn path_box(&self, ui: &mut Ui, width: f32, icon: Icon, label: K, path: &str) {
        let p = palette(ui.visuals().dark_mode);
        ui.allocate_ui(egui::vec2(width, 50.0), |ui| {
            egui::Frame::new()
                .fill(p.card)
                .stroke(Stroke::new(1.0, p.card_stroke))
                .corner_radius(12)
                .inner_margin(Margin::symmetric(14, 12))
                .show(ui, |ui| {
                    ui.set_width(width - 30.0);
                    ui.horizontal(|ui| {
                        let (r, _) = ui.allocate_exact_size(egui::vec2(24.0, 20.0), Sense::hover());
                        paint_icon(ui.painter(), r.center(), icon, p.weak);
                        ui.label(RichText::new(self.t(label)).color(p.weak));
                        ui.add(egui::Label::new(RichText::new(path).strong()).truncate());
                    });
                });
        });
    }

    fn job_detail(&mut self, ui: &mut Ui, v: &View, actions: &mut Vec<Action>) {
        let p = palette(ui.visuals().dark_mode);
        let done = matches!(v.phase, Phase::Finished | Phase::Cancelled);
        let accent = match v.phase {
            Phase::Finished if v.errors => WARN,
            Phase::Finished => OK,
            Phase::Cancelled => p.weak,
            _ if v.paused => YELLOW,
            _ => ACCENT,
        };

        // --- Desde → A
        let w = ui.available_width();
        let box_w = ((w - 56.0) / 2.0).max(140.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            self.path_box(ui, box_w, Icon::Drive, K::FromLabel, &v.src_label);
            let (r, _) = ui.allocate_exact_size(egui::vec2(30.0, 50.0), Sense::hover());
            paint_icon(ui.painter(), r.center(), Icon::Arrow, p.weak);
            self.path_box(
                ui,
                box_w,
                Icon::Folder,
                K::ToLabel,
                &v.dest.to_string_lossy(),
            );
        });
        ui.add_space(10.0);

        // --- tarjeta de progreso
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
            .corner_radius(14)
            .inner_margin(Margin::symmetric(20, 16))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let pct = v.frac * 100.0;
                match v.phase {
                    Phase::Queued | Phase::Listing => {
                        let t = if v.phase == Phase::Queued {
                            K::PhaseQueued
                        } else {
                            K::PhaseListing
                        };
                        ui.label(RichText::new(self.t(t)).size(23.0).strong());
                        if !v.listing_dir.is_empty() {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(&v.listing_dir).small().color(p.weak),
                                )
                                .truncate(),
                            );
                        }
                        gradient_bar(ui, 0.0, 12.0, accent, p.track);
                    }
                    _ => {
                        let head = if done {
                            let state = if v.phase == Phase::Finished {
                                K::PhaseDone
                            } else {
                                K::PhaseCancelled
                            };
                            format!(
                                "{} • {}",
                                self.t(state),
                                fill(self.t(K::TotalWord), &size_str(v.total_size))
                            )
                        } else {
                            format!(
                                "{} • {} • {}",
                                fill(self.t(K::PctComplete), &format!("{pct:.0}")),
                                fill(self.t(K::TotalWord), &size_str(v.total_size)),
                                fmt(
                                    self.t(K::FileXofY),
                                    &[
                                        &(v.files_done + 1).min(v.files_total.max(1)).to_string(),
                                        &v.files_total.to_string()
                                    ]
                                )
                            )
                        };
                        ui.label(RichText::new(head).size(23.0).strong());
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            if !done && !v.cur_src.as_os_str().is_empty() {
                                ui.label(RichText::new(file_name(&v.cur_src)).strong());
                                ui.label(
                                    RichText::new(format!("({})", size_str(v.file_size)))
                                        .color(p.weak),
                                );
                            }
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let eta = if v.paused { None } else { v.eta };
                                let txt = if done {
                                    format_duration(v.elapsed)
                                } else {
                                    format!(
                                        "{:.0}% • {}",
                                        pct,
                                        fill(
                                            self.t(K::InlineRemaining),
                                            &eta.map(format_hms)
                                                .unwrap_or_else(|| "--:--:--".into())
                                        )
                                    )
                                };
                                ui.label(RichText::new(txt).color(p.weak));
                            });
                        });
                        gradient_bar(ui, v.frac, 12.0, accent, p.track);
                        ui.horizontal(|ui| {
                            let sp = if v.paused || done {
                                self.t(K::PhasePaused).to_string()
                            } else {
                                format!(
                                    "{} ({} KB/s)",
                                    speed_str(v.speed),
                                    group3((v.speed / 1024.0) as i64)
                                )
                            };
                            let sp = if done { String::new() } else { sp };
                            ui.label(RichText::new(sp).strong());
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let (rect, _) =
                                    ui.allocate_exact_size(egui::vec2(230.0, 36.0), Sense::hover());
                                let n = v.speed_hist.len();
                                let tail = &v.speed_hist[n.saturating_sub(60)..];
                                sparkline(ui.painter(), rect, tail, accent);
                            });
                        });
                    }
                }
            });
        ui.add_space(10.0);

        // --- pregunta pendiente (colisión / error / disco)
        if let Some(prompt) = &v.prompt {
            self.prompt_ui(ui, v, prompt);
            ui.add_space(10.0);
        }

        // --- botones
        let details_open = !self.collapsed.contains(&v.id);
        ui.horizontal(|ui| {
            if done {
                if big_button(ui, Icon::Cross, self.t(K::Remove), p.card, p.text, true).clicked() {
                    actions.push(Action::Remove(v.id));
                }
            } else {
                if v.phase == Phase::Copying {
                    let (icon, label) = if v.paused {
                        (Icon::Play, self.t(K::Resume))
                    } else {
                        (Icon::Pause, self.t(K::Pause))
                    };
                    if big_button(ui, icon, label, YELLOW, Color32::from_rgb(40, 32, 12), true)
                        .clicked()
                    {
                        v.shared.pause.store(!v.paused, Ordering::Relaxed);
                    }
                    if big_button(ui, Icon::Skip, self.t(K::SkipFile), p.card, p.text, true)
                        .clicked()
                    {
                        v.shared.skip.store(true, Ordering::Relaxed);
                    }
                }
                if big_button(
                    ui,
                    Icon::Cross,
                    self.t(K::Cancel),
                    RED_BTN,
                    Color32::WHITE,
                    true,
                )
                .clicked()
                {
                    actions.push(Action::Cancel(v.id));
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let label = if details_open {
                    self.t(K::CollapseDetails)
                } else {
                    self.t(K::ExpandDetails)
                };
                let resp = big_button(ui, Icon::Chevron(details_open), label, p.card, p.text, true);
                if resp.clicked() {
                    if details_open {
                        self.collapsed.insert(v.id);
                    } else {
                        self.collapsed.remove(&v.id);
                    }
                }
            });
        });

        if !details_open {
            return;
        }
        ui.add_space(12.0);
        ui.separator();
        ui.add_space(4.0);
        self.detail_tabs(ui, v, actions);
    }

    // ---------------------------------------------------------------- pestañas

    fn detail_tabs(&mut self, ui: &mut Ui, v: &View, actions: &mut Vec<Action>) {
        let p = palette(ui.visuals().dark_mode);
        let tab = self.tabs.get(&v.id).copied().unwrap_or_default();
        let remaining = v.files_total.saturating_sub(v.files_done) as usize;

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
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 22.0;
            for (t, label) in items {
                let sel = t == tab;
                let resp = ui.add(
                    egui::Label::new(RichText::new(label).strong().color(if sel {
                        p.text
                    } else {
                        p.weak
                    }))
                    .sense(Sense::click()),
                );
                if sel {
                    let r = resp.rect;
                    ui.painter().line_segment(
                        [
                            egui::pos2(r.min.x, r.max.y + 5.0),
                            egui::pos2(r.max.x, r.max.y + 5.0),
                        ],
                        Stroke::new(2.5, ACCENT),
                    );
                }
                if resp.clicked() {
                    self.tabs.insert(v.id, t);
                }
            }
        });
        ui.add_space(12.0);

        match tab {
            DetailTab::CopyList => self.tab_copy_list(ui, v),
            DetailTab::ErrorLog => self.tab_errors(ui, v, actions),
            DetailTab::Options => self.tab_options(ui, v),
            DetailTab::Graph => self.tab_graph(ui, v),
        }
    }

    fn tab_copy_list(&mut self, ui: &mut Ui, v: &View) {
        let p = palette(ui.visuals().dark_mode);
        if self.sel_job != v.id {
            self.sel_job = v.id;
            self.sel_rows.clear();
            self.sel_anchor = None;
        }
        // la selección solo puede contener elementos que sigan en la lista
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

        ui.horizontal_top(|ui| {
            // barra de herramientas
            egui::Frame::new()
                .fill(p.card)
                .stroke(Stroke::new(1.0, p.card_stroke))
                .corner_radius(12)
                .inner_margin(Margin::same(8))
                .show(ui, |ui| {
                    ui.set_width(158.0);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        if toolbar_button(ui, Icon::Up, self.t(K::MoveUp), has_sel).clicked() {
                            sh.send(QueueCmd::Move {
                                ids: ids.clone(),
                                to: MoveTo::Up,
                            });
                        }
                        if toolbar_button(ui, Icon::Down, self.t(K::MoveDown), has_sel).clicked() {
                            sh.send(QueueCmd::Move {
                                ids: ids.clone(),
                                to: MoveTo::Down,
                            });
                        }
                        if toolbar_button(ui, Icon::Top, self.t(K::MoveTop), has_sel).clicked() {
                            sh.send(QueueCmd::Move {
                                ids: ids.clone(),
                                to: MoveTo::Top,
                            });
                        }
                        if toolbar_button(ui, Icon::Bottom, self.t(K::MoveBottom), has_sel)
                            .clicked()
                        {
                            sh.send(QueueCmd::Move {
                                ids: ids.clone(),
                                to: MoveTo::Bottom,
                            });
                        }
                        if toolbar_button(ui, Icon::Plus, self.t(K::AddFile), editing).clicked() {
                            let sources = shell::pick_files();
                            if !sources.is_empty() {
                                sh.send(QueueCmd::Add {
                                    sources,
                                    dest: v.dest.clone(),
                                });
                            }
                        }
                        if toolbar_button(ui, Icon::Folder, self.t(K::AddDir), editing).clicked() {
                            if let Some(d) = shell::pick_folder() {
                                sh.send(QueueCmd::Add {
                                    sources: vec![d],
                                    dest: v.dest.clone(),
                                });
                            }
                        }
                        if toolbar_button(ui, Icon::Minus, self.t(K::Remove), has_sel).clicked() {
                            sh.send(QueueCmd::Remove(ids.clone()));
                            self.sel_rows.clear();
                        }
                        ui.add_space(4.0);
                        let can_io = editing && !matches!(v.phase, Phase::Queued);
                        if toolbar_button(ui, Icon::Save, self.t(K::SaveQueue), can_io).clicked() {
                            let path = shell::save_file("copia.scl")
                                .unwrap_or_else(|| paths::data_dir().join("copia.scl"));
                            sh.send(QueueCmd::Save(path));
                        }
                        if toolbar_button(ui, Icon::Load, self.t(K::LoadQueue), can_io).clicked() {
                            if let Some(f) = shell::pick_files().into_iter().next() {
                                sh.send(QueueCmd::Load(f));
                            }
                        }
                        let (hold_icon, hold_label) = if all_held {
                            (Icon::Play, K::ResumeSel)
                        } else {
                            (Icon::Pause, K::HoldSel)
                        };
                        if toolbar_button(ui, hold_icon, self.t(hold_label), has_sel).clicked() {
                            sh.send(QueueCmd::Hold {
                                ids: ids.clone(),
                                hold: !all_held,
                            });
                        }
                    });
                });

            // tabla
            let table_w = ui.available_width();
            egui::Frame::new()
                .fill(p.card)
                .stroke(Stroke::new(1.0, p.card_stroke))
                .corner_radius(12)
                .inner_margin(Margin::symmetric(10, 6))
                .show(ui, |ui| {
                    ui.set_width(table_w - 22.0);
                    ui.vertical(|ui| self.pending_table(ui, v, table_w - 22.0));
                });
        });
    }

    fn pending_table(&mut self, ui: &mut Ui, v: &View, width: f32) {
        let p = palette(ui.visuals().dark_mode);
        let cols = [0.40, 0.13, 0.31, 0.16].map(|f| (width * f).floor());
        let row_h = 26.0;

        // cabecera (se pinta como las filas para que las columnas coincidan)
        {
            let (rect, _) = ui.allocate_exact_size(egui::vec2(width, row_h), Sense::hover());
            let mut x = rect.min.x;
            for (w, k) in cols
                .iter()
                .zip([K::Source, K::ColSize, K::Destination, K::ColStatus])
            {
                ui.painter().text(
                    egui::pos2(x + 2.0, rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    self.t(k),
                    egui::FontId::proportional(14.5),
                    p.text,
                );
                x += w;
            }
        }
        ui.separator();

        if v.pending.is_empty() {
            ui.add_space(14.0);
            ui.label(RichText::new(self.t(K::NoPending)).color(p.weak));
            ui.add_space(14.0);
            return;
        }

        let modifiers = ui.input(|i| i.modifiers);
        let order: Vec<u64> = v.pending.iter().map(|i| i.id).collect();
        let mut clicked: Option<u64> = None;

        egui::ScrollArea::vertical()
            .max_height(220.0)
            .auto_shrink([false, true])
            .id_salt(("rows", v.id))
            .show(ui, |ui| {
                for (idx, it) in v.pending.iter().enumerate() {
                    let selected = self.sel_rows.contains(&it.id);
                    let (rect, resp) =
                        ui.allocate_exact_size(egui::vec2(width, row_h), Sense::click());
                    if selected {
                        ui.painter()
                            .rect_filled(rect, 6, ACCENT.gamma_multiply(0.22));
                    } else if resp.hovered() {
                        ui.painter()
                            .rect_filled(rect, 6, p.track.gamma_multiply(0.5));
                    }
                    let (status, scol) = if idx == 0 && v.phase == Phase::Copying {
                        (self.t(K::PhaseCopying), ACCENT)
                    } else if it.held {
                        (self.t(K::PhasePaused), YELLOW)
                    } else {
                        (self.t(K::StatusWaiting), p.weak)
                    };
                    let dest_dir = it
                        .dest
                        .parent()
                        .map(|d| d.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    let cells = [
                        (file_name(&it.src), p.text),
                        (size_str(it.size), p.text),
                        (dest_dir, p.text),
                        (status.to_string(), scol),
                    ];
                    let mut x = rect.min.x;
                    for (cw, (text, col)) in cols.iter().zip(cells) {
                        let cell = egui::Rect::from_min_size(
                            egui::pos2(x + 2.0, rect.min.y),
                            egui::vec2(cw - 8.0, row_h),
                        );
                        let galley_text = elide(&text, (cw / 7.2) as usize);
                        ui.painter().text(
                            egui::pos2(cell.min.x, cell.center().y),
                            egui::Align2::LEFT_CENTER,
                            galley_text,
                            egui::FontId::proportional(14.0),
                            col,
                        );
                        x += cw;
                    }
                    resp.clone().on_hover_text(it.src.to_string_lossy());
                    if resp.clicked() {
                        clicked = Some(it.id);
                    }
                }
            });
        let remaining = v.files_total.saturating_sub(v.files_done) as usize;
        if remaining > v.pending.len() {
            let more = fill(
                self.t(K::MoreFiles),
                &(remaining - v.pending.len()).to_string(),
            );
            ui.label(RichText::new(more).small().color(p.weak));
        }

        if let Some(id) = clicked {
            if modifiers.shift {
                if let (Some(a), Some(ai), Some(bi)) = (
                    self.sel_anchor,
                    self.sel_anchor
                        .and_then(|a| order.iter().position(|x| *x == a)),
                    order.iter().position(|x| *x == id),
                ) {
                    let _ = a;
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
            .corner_radius(12)
            .inner_margin(Margin::same(12))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                if v.log.is_empty() {
                    ui.label(RichText::new(self.t(K::NoErrors)).color(p.weak));
                } else {
                    egui::ScrollArea::vertical()
                        .max_height(220.0)
                        .auto_shrink([false, true])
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
                                    .small()
                                    .color(p.weak),
                                );
                            }
                        });
                    if ui.button(self.t(K::SaveLog)).clicked() {
                        actions.push(Action::SaveLog(v.id));
                    }
                }
            });
    }

    fn tab_options(&mut self, ui: &mut Ui, v: &View) {
        let p = palette(ui.visuals().dark_mode);
        let lang = self.lang;
        let sh = &v.shared;
        egui::Frame::new()
            .fill(p.card)
            .stroke(Stroke::new(1.0, p.card_stroke))
            .corner_radius(12)
            .inner_margin(Margin::same(14))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new(self.t(K::OptionsHelp)).small().color(p.weak));
                ui.add_space(6.0);
                egui::Grid::new(("opts", v.id))
                    .num_columns(2)
                    .spacing([18.0, 12.0])
                    .show(ui, |ui| {
                        ui.label(self.t(K::DefaultCollision));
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
                                    ui.selectable_value(&mut col, a, collision_key(a).tr(lang));
                                }
                            });
                        if col != v.policies.collision {
                            sh.set_policies(|p| p.collision = col);
                        }
                        ui.end_row();

                        ui.label(self.t(K::DefaultError));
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
                        ui.end_row();

                        ui.label(self.t(K::SpeedLimit));
                        ui.horizontal(|ui| {
                            let mut on = v.throttle_on;
                            if ui.checkbox(&mut on, "").changed() {
                                sh.throttle_on.store(on, Ordering::Relaxed);
                            }
                            let mut idx = nearest_index(v.throttle_kb);
                            let r = ui.add_enabled(
                                on,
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
                            let label = if on {
                                kb_label(v.throttle_kb)
                            } else {
                                self.t(K::Unlimited).to_string()
                            };
                            ui.label(RichText::new(label).color(p.weak));
                        });
                        ui.end_row();
                    });
            });
    }

    fn tab_graph(&mut self, ui: &mut Ui, v: &View) {
        let p = palette(ui.visuals().dark_mode);
        egui::Frame::new()
            .fill(p.card)
            .stroke(Stroke::new(1.0, p.card_stroke))
            .corner_radius(12)
            .inner_margin(Margin::same(14))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let nz: Vec<f32> = v.speed_hist.iter().copied().filter(|s| *s > 0.0).collect();
                let avg = if nz.is_empty() {
                    0.0
                } else {
                    nz.iter().sum::<f32>() as f64 / nz.len() as f64
                };
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 30.0;
                    for (k, val) in [
                        (K::GraphNow, v.speed),
                        (K::GraphAvg, avg),
                        (K::GraphPeak, v.peak),
                    ] {
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 1.0;
                            ui.label(RichText::new(self.t(k)).small().color(p.weak));
                            ui.label(RichText::new(speed_str(val)).strong());
                        });
                    }
                });
                ui.add_space(8.0);
                let (rect, _) =
                    ui.allocate_exact_size(egui::vec2(ui.available_width(), 150.0), Sense::hover());
                let painter = ui.painter();
                painter.rect_filled(rect, 8, p.bg);
                for i in 1..4 {
                    let y = rect.min.y + rect.height() * i as f32 / 4.0;
                    painter.line_segment(
                        [egui::pos2(rect.min.x, y), egui::pos2(rect.max.x, y)],
                        Stroke::new(1.0, p.card_stroke),
                    );
                }
                sparkline(painter, rect.shrink(6.0), &v.speed_hist, ACCENT);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn helpers() {
        assert_eq!(group3(4978), "4,978");
        assert_eq!(group3(12), "12");
        assert_eq!(format_hms(Duration::from_secs(378)), "00:06:18");
        assert_eq!(elide("abcdefghij", 20), "abcdefghij");
        assert!(elide("a_very_long_file_name.iso", 12).contains('…'));
    }

    #[test]
    fn source_labels() {
        let spec = JobSpec {
            sources: vec![PathBuf::from("/data/iso/a.iso")],
            dest: PathBuf::from("/x"),
            is_move: false,
            list_file: None,
        };
        // El separador final depende de la plataforma (`\` en Windows, `/` en el resto).
        let expected = format!("iso{}", if cfg!(windows) { '\\' } else { '/' });
        assert!(source_label(&spec, "Sources").ends_with(&expected));
        let spec2 = JobSpec {
            sources: vec!["/a/x".into(), "/b/y".into()],
            ..spec
        };
        assert_eq!(source_label(&spec2, "Orígenes"), "2 orígenes");
    }
}
