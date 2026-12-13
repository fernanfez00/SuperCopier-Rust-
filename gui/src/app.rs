//! Interfaz principal (egui).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui::{self, Align, Align2, Color32, Layout, Margin, RichText, Stroke, Ui};

use supercopier::common::*;
use supercopier::copier::{ActionNames, CollisionInfo, CopyErrorInfo, PendingItem};
use supercopier::fsops;

use crate::i18n::{fill, Lang, K};
use crate::job::*;
use crate::settings::{EndAction, Settings, ThemePref};
use crate::sysinfo::SysInfo;
use crate::theme::{self, palette, ACCENT, DANGER, OK, WARN};
use crate::tray::{Tray, TrayEvent};
use crate::{paths, shell};
use supercopier::usb::UsbMode;

mod detail;
use supercopier_ipc::{Flags, Mode, Msg};

/// Eventos que llegan desde otros hilos (IPC y bandeja).
pub enum Event {
    Ipc(Msg),
    Tray(TrayEvent),
}

struct Toast {
    text: String,
    color: Color32,
    at: Instant,
}

struct NewCopyDlg {
    sources: Vec<PathBuf>,
    dest: String,
    is_move: bool,
    path_input: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    General,
    Copy,
    Usb,
    Shell,
}

struct SettingsDlg {
    draft: Settings,
    tab: Tab,
    autostart: bool,
}

#[derive(Default)]
struct Staged {
    mode: Option<Mode>,
    items: Vec<PathBuf>,
}

/// Resumen de un trabajo para dibujar sin mantener el cerrojo.
pub(crate) struct View {
    id: u64,
    title: String,
    src_label: String,
    dest: PathBuf,
    dest_label: String,
    phase: Phase,
    paused: bool,
    listing_dir: String,
    cur_src: PathBuf,
    file_size: i64,
    file_done: i64,
    frac: f32,
    total_size: i64,
    total_done: i64,
    files_done: u32,
    files_total: u32,
    speed: f64,
    peak: f64,
    eta: Option<Duration>,
    elapsed: Duration,
    throttle_on: bool,
    throttle_kb: i64,
    policies: Policies,
    auto_close: bool,
    prompt: Option<Prompt>,
    pending: Vec<PendingItem>,
    speed_hist: Vec<f32>,
    log: Vec<LogEntry>,
    log_len: usize,
    errors: bool,
    shared: Arc<Shared>,
}

enum Action {
    Cancel(u64),
    Remove(u64),
    SaveLog(u64),
}

pub struct App {
    pub settings: Settings,
    flags: Arc<Flags>,
    lang: Lang,
    mgr: JobManager,
    rx: Receiver<Event>,
    ctx_slot: Arc<Mutex<Option<egui::Context>>>,
    repaint: Repaint,
    logo: egui::TextureHandle,
    tray: Option<Tray>,
    staged: Staged,
    new_copy: Option<NewCopyDlg>,
    settings_dlg: Option<SettingsDlg>,
    show_about: bool,
    confirm_exit: bool,
    allow_close: bool,
    hidden: bool,
    toasts: Vec<Toast>,
    notified: HashSet<u64>,
    apply_all: HashSet<u64>,
    rename_buf: HashMap<u64, (PathBuf, String, String)>,
    last_tooltip: Instant,
    // vista de detalle
    selected: Option<u64>,
    sel_rows: HashSet<u64>,
    sel_anchor: Option<u64>,
    sel_job: u64,
    tabs: HashMap<u64, detail::DetailTab>,
    collapsed: HashSet<u64>,
    /// Alto del contenido de la vista principal (para ajustar la ventana).
    content_h: f32,
    applied_size: Option<egui::Vec2>,
    sys: SysInfo,
    last_sys: Instant,
    last_title: String,
    _tx: Sender<Event>,
}

// ----------------------------------------------------------------------------- utilidades

fn action_names(lang: Lang) -> ActionNames {
    match lang {
        Lang::Es => ActionNames {
            rename: "Renombrando".into(),
            delete: "Borrando".into(),
            list: "Listando".into(),
            copy: "Copiando".into(),
            update_time: "Actualizando fecha".into(),
            update_attributes: "Actualizando atributos".into(),
            update_security: "Actualizando seguridad".into(),
        },
        Lang::En => ActionNames::default(),
    }
}

fn size_str(n: i64) -> String {
    size_to_string(n, SizeUnit::Auto, &UnitNames::default())
}

fn speed_str(bps: f64) -> String {
    format!("{}/s", size_str(bps as i64))
}

/// Posición del control deslizante más cercana a un límite en KB/s.
fn nearest_index(kb: i64) -> i32 {
    (1..=69)
        .min_by_key(|&i| (index_to_speed_limit(i) as i64 - kb).abs())
        .unwrap_or(1)
}

fn kb_label(kb: i64) -> String {
    if kb >= 1024 {
        let mb = kb as f64 / 1024.0;
        if (mb - mb.round()).abs() < 0.05 {
            format!("{} MB/s", mb.round() as i64)
        } else {
            format!("{mb:.1} MB/s")
        }
    } else {
        format!("{kb} KB/s")
    }
}

/// Fecha UTC `AAAA-MM-DD HH:MM` a partir de segundos Unix (algoritmo de H. Hinnant).
pub fn fmt_datetime_utc(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02} UTC",
        rem / 3600,
        (rem % 3600) / 60
    )
}

fn age_str(age: Option<i64>) -> String {
    age.map(|a| fmt_datetime_utc(a * 2))
        .unwrap_or_else(|| "—".into())
}

fn primary_button(ui: &mut Ui, text: &str) -> egui::Response {
    ui.add(egui::Button::new(RichText::new(text).color(Color32::WHITE).strong()).fill(ACCENT))
}

fn danger_button(ui: &mut Ui, text: &str) -> egui::Response {
    ui.add(egui::Button::new(RichText::new(text).color(DANGER)))
}

fn chip(ui: &mut Ui, text: &str, color: Color32) {
    egui::Frame::new()
        .fill(color.linear_multiply(0.18))
        .corner_radius(10)
        .inner_margin(Margin::symmetric(8, 2))
        .show(ui, |ui| {
            ui.label(RichText::new(text).small().strong().color(color));
        });
}

fn file_name(p: &Path) -> String {
    p.file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| p.to_string_lossy().into_owned())
}

// ----------------------------------------------------------------------------- App

impl App {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        settings: Settings,
        flags: Arc<Flags>,
        rx: Receiver<Event>,
        tx: Sender<Event>,
        ctx_slot: Arc<Mutex<Option<egui::Context>>>,
        tray: Option<Tray>,
        start_hidden: bool,
    ) -> App {
        theme::apply(&cc.egui_ctx, settings.theme);
        // el contexto debe estar disponible ya: así otros hilos pueden despertar la UI aunque esté oculta
        *ctx_slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(cc.egui_ctx.clone());
        let rgba = theme::app_icon_rgba(64);
        let logo = cc.egui_ctx.load_texture(
            "logo",
            egui::ColorImage::from_rgba_unmultiplied([64, 64], &rgba),
            egui::TextureOptions::LINEAR,
        );
        let slot = ctx_slot.clone();
        let repaint: Repaint = Arc::new(move || {
            if let Some(c) = slot.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
                c.request_repaint();
            }
        });
        let lang = settings.lang();
        let mut app = App {
            settings,
            flags,
            lang,
            mgr: JobManager::default(),
            rx,
            ctx_slot,
            repaint,
            logo,
            tray,
            staged: Staged::default(),
            new_copy: None,
            settings_dlg: None,
            show_about: false,
            confirm_exit: false,
            allow_close: false,
            hidden: start_hidden,
            toasts: Vec::new(),
            notified: HashSet::new(),
            apply_all: HashSet::new(),
            rename_buf: HashMap::new(),
            last_tooltip: Instant::now(),
            selected: None,
            sel_rows: HashSet::new(),
            sel_anchor: None,
            sel_job: 0,
            tabs: HashMap::new(),
            collapsed: HashSet::new(),
            content_h: 0.0,
            applied_size: None,
            sys: SysInfo::default(),
            last_sys: Instant::now() - Duration::from_secs(5),
            last_title: String::new(),
            _tx: tx,
        };
        app.load_staged();
        // procesar lo que ya esté en la cola (p. ej. la orden con la que nos lanzaron)
        cc.egui_ctx.request_repaint();
        app
    }

    fn t(&self, k: K) -> &'static str {
        k.tr(self.lang)
    }

    fn toast(&mut self, text: String, color: Color32) {
        self.toasts.push(Toast {
            text,
            color,
            at: Instant::now(),
        });
    }

    // ------------------------------------------------------------ portapapeles propio

    fn load_staged(&mut self) {
        let Ok(text) = std::fs::read_to_string(paths::staged_file()) else {
            return;
        };
        for line in text.lines() {
            if let Some((m, p)) = line.split_once('\t') {
                let mode = if m == "move" { Mode::Move } else { Mode::Copy };
                self.staged.mode = Some(mode);
                self.staged.items.push(PathBuf::from(p));
            }
        }
    }

    fn save_staged(&self) {
        let mode = match self.staged.mode {
            Some(Mode::Move) => "move",
            _ => "copy",
        };
        let text: String = self
            .staged
            .items
            .iter()
            .map(|p| format!("{mode}\t{}\n", p.to_string_lossy()))
            .collect();
        let _ = std::fs::write(paths::staged_file(), text);
    }

    fn stage(&mut self, mode: Mode, path: PathBuf) {
        if self.staged.mode != Some(mode) {
            self.staged.items.clear();
        }
        self.staged.mode = Some(mode);
        if !self.staged.items.contains(&path) {
            self.staged.items.push(path);
        }
        self.save_staged();
    }

    fn clear_staged(&mut self) {
        self.staged = Staged::default();
        self.save_staged();
    }

    /// Orígenes disponibles para pegar: lo preparado o el portapapeles del Explorador.
    fn paste_sources(&self) -> Option<(Vec<PathBuf>, bool)> {
        if !self.staged.items.is_empty() {
            return Some((
                self.staged.items.clone(),
                self.staged.mode == Some(Mode::Move),
            ));
        }
        shell::clipboard_files()
    }

    // ------------------------------------------------------------ trabajos

    fn worker_cfg(&self) -> WorkerCfg {
        WorkerCfg {
            cfg: self.settings.cfg.clone(),
            actions: action_names(self.lang),
            repaint: self.repaint.clone(),
        }
    }

    fn start_job(&mut self, sources: Vec<PathBuf>, dest: PathBuf, is_move: bool) {
        let spec = JobSpec {
            sources,
            dest,
            is_move,
            list_file: None,
        };
        let added = self.mgr.add_or_merge(spec, &self.settings.cfg);
        let w = self.worker_cfg();
        self.mgr.pump(self.settings.max_parallel, &w);
        match added {
            Added::New(id) => {
                // no se le quita la vista a la copia que está en marcha
                let current_active = self
                    .selected
                    .and_then(|s| self.mgr.jobs.iter().find(|j| j.id == s))
                    .map(|j| !is_done(j))
                    .unwrap_or(false);
                if !current_active {
                    self.selected = Some(id);
                }
            }
            Added::Merged(id) => {
                self.selected = Some(id);
                let drive = self
                    .mgr
                    .jobs
                    .iter()
                    .find(|j| j.id == id)
                    .map(|j| j.shared.lock().dest_label.clone())
                    .unwrap_or_default();
                let m = fill(self.t(K::AddedToQueue), &drive);
                self.toast(m, OK);
            }
        }
    }

    fn paste_into(&mut self, ctx: &egui::Context, dest: PathBuf) {
        match self.paste_sources() {
            Some((items, is_move)) => {
                self.start_job(items, dest, is_move);
                if is_move {
                    self.clear_staged();
                }
            }
            None => {
                let msg = self.t(K::Nothing).to_string();
                self.toast(msg, WARN);
            }
        }
        self.show_window(ctx);
    }

    fn show_window(&mut self, ctx: &egui::Context) {
        self.hidden = false;
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    }

    fn hide_window(&mut self, ctx: &egui::Context) {
        self.hidden = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
    }

    fn active_jobs(&self) -> usize {
        self.mgr.jobs.iter().filter(|j| !is_done(j)).count()
    }

    fn request_exit(&mut self, ctx: &egui::Context) {
        if self.active_jobs() > 0 {
            self.confirm_exit = true;
            self.show_window(ctx);
        } else {
            self.allow_close = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    fn exit_now(&mut self, ctx: &egui::Context) {
        self.mgr.cancel_all();
        // dar un momento a los hilos para borrar copias incompletas
        let t0 = Instant::now();
        while self.active_jobs() > 0 && t0.elapsed() < Duration::from_secs(3) {
            std::thread::sleep(Duration::from_millis(50));
        }
        self.allow_close = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    fn open_new_copy(&mut self, sources: Vec<PathBuf>) {
        let dest = self
            .settings
            .cfg
            .extra
            .get("Gui.LastDest")
            .cloned()
            .unwrap_or_default();
        match &mut self.new_copy {
            Some(d) => {
                for s in sources {
                    if !d.sources.contains(&s) {
                        d.sources.push(s);
                    }
                }
            }
            None => {
                self.new_copy = Some(NewCopyDlg {
                    sources,
                    dest,
                    is_move: false,
                    path_input: String::new(),
                })
            }
        }
    }

    fn handle_msg(&mut self, ctx: &egui::Context, msg: Msg) {
        match msg {
            Msg::Show => self.show_window(ctx),
            Msg::Query => {} // lo contesta el servidor IPC; no llega aquí
            Msg::Stage { mode, path } => self.stage(mode, path),
            Msg::Paste { dest } => self.paste_into(ctx, dest),
            Msg::Job {
                mode,
                dest,
                sources,
            } => {
                self.start_job(sources, dest, mode == Mode::Move);
                self.show_window(ctx);
            }
        }
    }

    fn housekeeping(&mut self, ctx: &egui::Context) {
        // eventos de otros hilos
        while let Ok(ev) = self.rx.try_recv() {
            match ev {
                Event::Ipc(m) => self.handle_msg(ctx, m),
                Event::Tray(TrayEvent::Show) => self.show_window(ctx),
                Event::Tray(TrayEvent::Exit) => self.request_exit(ctx),
            }
        }

        let w = self.worker_cfg();
        self.mgr.pump(self.settings.max_parallel, &w);

        // avisos al terminar y limpieza automática
        let mut to_remove = Vec::new();
        let mut toasts = Vec::new();
        for j in &self.mgr.jobs {
            let g = j.shared.lock();
            let done = matches!(g.phase, Phase::Finished | Phase::Cancelled);
            if !done {
                continue;
            }
            let title = j.spec.title();
            if self.notified.insert(j.id) {
                let (k, c) = match (g.phase, g.has_errors()) {
                    (Phase::Cancelled, _) => (K::ToastCancelled, WARN),
                    (_, true) => (K::ToastErrors, WARN),
                    _ => (K::ToastDone, OK),
                };
                toasts.push((fill(k.tr(self.lang), &title), c));
            }
            let age = g.finished.map(|f| f.elapsed()).unwrap_or_default();
            let per_job = j
                .shared
                .auto_close
                .load(std::sync::atomic::Ordering::Relaxed)
                && g.phase == Phase::Finished
                && !g.has_errors()
                && age > Duration::from_secs(2);
            let remove = per_job
                || match self.settings.end_action {
                    EndAction::Keep => false,
                    EndAction::Remove => age > Duration::from_secs(4),
                    EndAction::RemoveIfOk => {
                        g.phase == Phase::Finished
                            && !g.has_errors()
                            && age > Duration::from_secs(4)
                    }
                };
            if remove {
                to_remove.push(j.id);
            }
        }
        for (t, c) in toasts {
            self.toast(t, c);
        }
        for id in to_remove {
            self.mgr.remove(id);
        }
        self.toasts
            .retain(|t| t.at.elapsed() < Duration::from_secs(6));

        // avisos de guardar/cargar lista
        let mut notes = Vec::new();
        for j in &self.mgr.jobs {
            let mut g = j.shared.lock();
            for n in g.notices.drain(..) {
                notes.push(n);
            }
        }
        for n in notes {
            let name = n.path.to_string_lossy().into_owned();
            match n.error {
                None => {
                    let k = if n.saved {
                        K::ToastListSaved
                    } else {
                        K::ToastListLoaded
                    };
                    let m = fill(self.t(k), &name);
                    self.toast(m, OK);
                }
                Some(e) => {
                    let m = fill(self.t(K::ToastFail), &e);
                    self.toast(m, DANGER);
                }
            }
        }

        // CPU / RAM propios (una vez por segundo)
        if self.last_sys.elapsed() >= Duration::from_secs(1) {
            self.last_sys = Instant::now();
            self.sys.sample();
        }

        // título de la ventana con el resumen (como la barra de título de la maqueta)
        let title = format!("{} — {}", self.t(K::AppName), self.summary_text());
        if title != self.last_title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.last_title = title;
        }

        // una pregunta pendiente con la ventana oculta: traerla al frente
        let asking = self
            .mgr
            .jobs
            .iter()
            .any(|j| j.shared.lock().prompt.is_some());
        if asking && self.hidden {
            self.show_window(ctx);
        }

        // tooltip de la bandeja
        if self.tray.is_some() && self.last_tooltip.elapsed() > Duration::from_secs(1) {
            self.last_tooltip = Instant::now();
            let text = self.tooltip_text();
            if let Some(t) = &self.tray {
                t.set_tooltip(&text);
            }
        }
    }

    fn tooltip_text(&self) -> String {
        let (mut speed, mut done, mut total, mut n) = (0.0, 0i64, 0i64, 0);
        for j in &self.mgr.jobs {
            let g = j.shared.lock();
            if matches!(g.phase, Phase::Copying | Phase::Listing) {
                speed += g.speed;
                done += g.total_done;
                total += g.total_size;
                n += 1;
            }
        }
        if n == 0 {
            "SuperCopier2".into()
        } else {
            let pct = if total > 0 { done * 100 / total } else { 0 };
            format!("SuperCopier2 — {pct}% · {}", speed_str(speed))
        }
    }

    // ------------------------------------------------------------ dibujo

    fn staged_banner(&mut self, ui: &mut Ui) {
        if self.staged.items.is_empty() {
            return;
        }
        let p = palette(ui.visuals().dark_mode);
        let mut paste = false;
        let mut clear = false;
        egui::Frame::new()
            .fill(ACCENT.linear_multiply(0.15))
            .stroke(Stroke::new(1.0, ACCENT.linear_multiply(0.6)))
            .corner_radius(10)
            .inner_margin(Margin::symmetric(12, 8))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let mut text = fill(self.t(K::Staged), &self.staged.items.len().to_string());
                    if self.staged.mode == Some(Mode::Move) {
                        text.push(' ');
                        text.push_str(self.t(K::StagedMove));
                    }
                    ui.label(RichText::new(text).color(p.text));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button(self.t(K::Clear)).clicked() {
                            clear = true;
                        }
                        if ui.button(self.t(K::PasteHere)).clicked() {
                            paste = true;
                        }
                    });
                });
            });
        ui.add_space(8.0);
        if clear {
            self.clear_staged();
        }
        if paste {
            let items = self.staged.items.clone();
            let mv = self.staged.mode == Some(Mode::Move);
            self.open_new_copy(items);
            if let Some(d) = &mut self.new_copy {
                d.is_move = mv;
            }
        }
    }

    fn save_log(&mut self, id: u64) {
        let Some(j) = self.mgr.jobs.iter().find(|j| j.id == id) else {
            return;
        };
        let text: String = j
            .shared
            .lock()
            .log
            .iter()
            .map(|e| {
                format!(
                    "[{}] {} — {} — {}\n",
                    e.at,
                    e.action,
                    e.target.display(),
                    e.text
                )
            })
            .collect();
        let name = "supercopier-errors.txt";
        let path = shell::save_file(name).unwrap_or_else(|| paths::data_dir().join(name));
        let msg = match std::fs::write(&path, text) {
            Ok(()) => fill(self.t(K::ToastSaved), &path.to_string_lossy()),
            Err(e) => fill(self.t(K::ToastFail), &e.to_string()),
        };
        self.toast(msg, ACCENT);
    }

    fn prompt_ui(&mut self, ui: &mut Ui, v: &View, prompt: &Prompt) {
        let p = palette(ui.visuals().dark_mode);
        let id = v.id;
        egui::Frame::new()
            .fill(WARN.linear_multiply(0.10))
            .stroke(Stroke::new(1.0, WARN.linear_multiply(0.7)))
            .corner_radius(10)
            .inner_margin(Margin::same(12))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                match prompt {
                    Prompt::Collision(info) => self.collision_ui(ui, v, info),
                    Prompt::Error(info) => self.error_ui(ui, v, info),
                    Prompt::DiskSpace(vols) => {
                        ui.label(RichText::new(self.t(K::DiskTitle)).strong().color(WARN));
                        for vol in vols {
                            ui.label(
                                RichText::new(format!(
                                    "{}  —  {} {}, {} {}",
                                    vol.volume,
                                    size_str(vol.free_size),
                                    self.t(K::DiskFree),
                                    size_str(vol.lack_size),
                                    self.t(K::DiskLack)
                                ))
                                .color(p.text),
                            );
                        }
                        ui.horizontal(|ui| {
                            if primary_button(ui, self.t(K::Continue)).clicked() {
                                v.shared.answer(Answer::DiskSpace(true));
                            }
                            if danger_button(ui, self.t(K::Cancel)).clicked() {
                                v.shared.answer(Answer::DiskSpace(false));
                            }
                        });
                    }
                }
            });
        let _ = id;
    }

    fn collision_ui(&mut self, ui: &mut Ui, v: &View, info: &CollisionInfo) {
        let p = palette(ui.visuals().dark_mode);
        let id = v.id;
        ui.label(
            RichText::new(self.t(K::CollisionTitle))
                .strong()
                .color(WARN),
        );
        ui.add(egui::Label::new(RichText::new(file_name(&info.dest)).strong()).truncate());
        ui.columns(2, |cols| {
            for (i, (title, size, age)) in [
                (self.t(K::Source), info.src_size, info.src_age),
                (self.t(K::Destination), info.dest_size, info.dest_age),
            ]
            .into_iter()
            .enumerate()
            {
                cols[i].label(RichText::new(title).small().color(p.weak));
                cols[i].label(size_str(size));
                cols[i].label(RichText::new(age_str(age)).small().color(p.weak));
            }
        });

        // nombre propuesto para "renombrar"
        let suggestion = {
            let dir = fsops::parent_dir(&info.dest);
            pattern_rename(
                &file_name(&info.dest),
                &dir,
                &self.settings.cfg.rename_new_pattern,
            )
        };
        let entry = self
            .rename_buf
            .entry(id)
            .or_insert_with(|| (info.dest.clone(), suggestion.clone(), suggestion.clone()));
        if entry.0 != info.dest {
            *entry = (info.dest.clone(), suggestion.clone(), suggestion);
        }
        let mut all = self.apply_all.contains(&id);
        let typed = entry.2.clone();
        let custom = if typed != entry.1 { Some(typed) } else { None };

        let mut answer: Option<(CollisionAction, Option<String>)> = None;
        ui.horizontal_wrapped(|ui| {
            if ui.button(self.t(K::Skip)).clicked() {
                answer = Some((CollisionAction::Skip, None));
            }
            if ui.button(self.t(K::Overwrite)).clicked() {
                answer = Some((CollisionAction::Overwrite, None));
            }
            if info.dest_size < info.src_size && ui.button(self.t(K::ResumeFile)).clicked() {
                answer = Some((CollisionAction::Resume, None));
            }
            if ui.button(self.t(K::IfDifferent)).clicked() {
                answer = Some((CollisionAction::OverwriteIfDifferent, None));
            }
        });
        ui.horizontal_wrapped(|ui| {
            if let Some(e) = self.rename_buf.get_mut(&id) {
                ui.add(egui::TextEdit::singleline(&mut e.2).desired_width(180.0));
            }
            if ui.button(self.t(K::RenameNew)).clicked() {
                answer = Some((CollisionAction::RenameNew, custom.clone()));
            }
            if ui.button(self.t(K::RenameOld)).clicked() {
                answer = Some((CollisionAction::RenameOld, custom.clone()));
            }
        });
        ui.horizontal(|ui| {
            ui.checkbox(&mut all, self.t(K::ApplyAll));
            if danger_button(ui, self.t(K::Cancel)).clicked() {
                answer = Some((CollisionAction::Cancel, None));
            }
        });
        if all {
            self.apply_all.insert(id);
        } else {
            self.apply_all.remove(&id);
        }
        if let Some((action, new_name)) = answer {
            self.rename_buf.remove(&id);
            v.shared.answer(Answer::Collision {
                action,
                new_name,
                all,
            });
        }
    }

    fn error_ui(&mut self, ui: &mut Ui, v: &View, info: &CopyErrorInfo) {
        let p = palette(ui.visuals().dark_mode);
        let id = v.id;
        ui.label(RichText::new(self.t(K::ErrorTitle)).strong().color(DANGER));
        ui.add(egui::Label::new(RichText::new(file_name(&info.src)).strong()).truncate());
        ui.label(RichText::new(&info.text).small().color(p.weak));
        let mut all = self.apply_all.contains(&id);
        let mut answer = None;
        ui.horizontal_wrapped(|ui| {
            if ui.button(self.t(K::Skip)).clicked() {
                answer = Some(CopyErrorAction::Skip);
            }
            if ui.button(self.t(K::Retry)).clicked() {
                answer = Some(CopyErrorAction::Retry);
            }
            if ui.button(self.t(K::EndOfList)).clicked() {
                answer = Some(CopyErrorAction::EndOfList);
            }
            if danger_button(ui, self.t(K::Cancel)).clicked() {
                answer = Some(CopyErrorAction::Cancel);
            }
        });
        ui.checkbox(&mut all, self.t(K::ApplyAll));
        if all {
            self.apply_all.insert(id);
        } else {
            self.apply_all.remove(&id);
        }
        if let Some(action) = answer {
            v.shared.answer(Answer::Error { action, all });
        }
    }

    // ------------------------------------------------------------ diálogos

    fn dialog_new_copy(&mut self, ctx: &egui::Context) {
        let Some(mut dlg) = self.new_copy.take() else {
            return;
        };
        let mut open = true;
        let mut start = false;
        let mut load_list: Option<PathBuf> = None;
        let p = palette(ctx.global_style().visuals.dark_mode);
        let lang = self.lang;
        egui::Window::new(K::NewCopyTitle.tr(lang))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .min_width(360.0)
            .show(ctx, |ui| {
                ui.label(RichText::new(K::Sources.tr(lang)).strong());
                egui::Frame::new()
                    .fill(p.bg)
                    .corner_radius(8)
                    .inner_margin(Margin::same(8))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        if dlg.sources.is_empty() {
                            ui.label(RichText::new(K::NoSources.tr(lang)).color(p.weak));
                        }
                        let mut remove = None;
                        egui::ScrollArea::vertical()
                            .max_height(90.0)
                            .show(ui, |ui| {
                                for (i, s) in dlg.sources.iter().enumerate() {
                                    ui.horizontal(|ui| {
                                        if ui.small_button("✕").clicked() {
                                            remove = Some(i);
                                        }
                                        ui.add(egui::Label::new(s.to_string_lossy()).truncate());
                                    });
                                }
                            });
                        if let Some(i) = remove {
                            dlg.sources.remove(i);
                        }
                    });
                ui.horizontal(|ui| {
                    if ui.button(K::AddFiles.tr(lang)).clicked() {
                        for f in shell::pick_files() {
                            if !dlg.sources.contains(&f) {
                                dlg.sources.push(f);
                            }
                        }
                    }
                    if ui.button(K::AddFolder.tr(lang)).clicked() {
                        if let Some(f) = shell::pick_folder() {
                            if !dlg.sources.contains(&f) {
                                dlg.sources.push(f);
                            }
                        }
                    }
                });
                ui.horizontal(|ui| {
                    let r = ui.add(
                        egui::TextEdit::singleline(&mut dlg.path_input)
                            .hint_text(K::PathHint.tr(lang))
                            .desired_width(250.0),
                    );
                    let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    if (ui.button(K::AddPath.tr(lang)).clicked() || enter)
                        && !dlg.path_input.trim().is_empty()
                    {
                        let pb = PathBuf::from(dlg.path_input.trim().trim_matches('"'));
                        if !dlg.sources.contains(&pb) {
                            dlg.sources.push(pb);
                        }
                        dlg.path_input.clear();
                    }
                });
                ui.add_space(6.0);
                ui.label(RichText::new(K::DestFolder.tr(lang)).strong());
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut dlg.dest).desired_width(270.0));
                    if ui.button(K::Browse.tr(lang)).clicked() {
                        if let Some(f) = shell::pick_folder() {
                            dlg.dest = f.to_string_lossy().into_owned();
                        }
                    }
                });
                ui.horizontal(|ui| {
                    ui.radio_value(&mut dlg.is_move, false, K::ModeCopy.tr(lang));
                    ui.radio_value(&mut dlg.is_move, true, K::ModeMove.tr(lang));
                });
                ui.add_space(6.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button(K::LoadList.tr(lang)).clicked() {
                        load_list = shell::pick_files().into_iter().next();
                    }
                    let ok = !dlg.sources.is_empty() && !dlg.dest.trim().is_empty();
                    if ui
                        .add_enabled(
                            ok,
                            egui::Button::new(
                                RichText::new(K::Start.tr(lang))
                                    .color(Color32::WHITE)
                                    .strong(),
                            )
                            .fill(ACCENT),
                        )
                        .clicked()
                    {
                        start = true;
                    }
                });
            });

        if let Some(list) = load_list {
            let spec = JobSpec {
                sources: Vec::new(),
                dest: PathBuf::new(),
                is_move: dlg.is_move,
                list_file: Some(list),
            };
            self.mgr.add(spec, &self.settings.cfg);
            return; // el diálogo se cierra
        }
        if start {
            let dest = PathBuf::from(dlg.dest.trim().trim_matches('"'));
            self.settings
                .cfg
                .extra
                .insert("Gui.LastDest".into(), dlg.dest.trim().to_string());
            let _ = self.settings.save();
            self.start_job(dlg.sources.clone(), dest, dlg.is_move);
            if dlg.is_move == (self.staged.mode == Some(Mode::Move))
                && dlg.sources == self.staged.items
            {
                self.clear_staged();
            }
        } else if open {
            self.new_copy = Some(dlg);
        }
    }

    fn dialog_settings(&mut self, ctx: &egui::Context) {
        let Some(mut dlg) = self.settings_dlg.take() else {
            return;
        };
        let mut open = true;
        let mut save = false;
        let mut shell_action: Option<bool> = None;
        let mut intercept_action: Option<bool> = None;
        let lang = self.lang;
        let p = palette(ctx.global_style().visuals.dark_mode);

        egui::Window::new(K::Settings.tr(lang))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .min_width(480.0)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut dlg.tab, Tab::General, K::TabGeneral.tr(lang));
                    ui.selectable_value(&mut dlg.tab, Tab::Copy, K::TabCopy.tr(lang));
                    ui.selectable_value(&mut dlg.tab, Tab::Usb, K::TabUsb.tr(lang));
                    ui.selectable_value(&mut dlg.tab, Tab::Shell, K::TabShell.tr(lang));
                });
                ui.separator();
                let d = &mut dlg.draft;
                let scroll = egui::ScrollArea::vertical().max_height(330.0);
                scroll.show(ui, |ui| match dlg.tab {
                    Tab::General => {
                        egui::Grid::new("g_general")
                            .num_columns(2)
                            .spacing([16.0, 10.0])
                            .show(ui, |ui| {
                                ui.label(K::Language.tr(lang));
                                egui::ComboBox::from_id_salt("lang")
                                    .selected_text(match d.lang_pref {
                                        None => K::LangAuto.tr(lang),
                                        Some(Lang::Es) => "Español",
                                        Some(Lang::En) => "English",
                                    })
                                    .show_ui(ui, |ui| {
                                        ui.selectable_value(
                                            &mut d.lang_pref,
                                            None,
                                            K::LangAuto.tr(lang),
                                        );
                                        ui.selectable_value(
                                            &mut d.lang_pref,
                                            Some(Lang::Es),
                                            "Español",
                                        );
                                        ui.selectable_value(
                                            &mut d.lang_pref,
                                            Some(Lang::En),
                                            "English",
                                        );
                                    });
                                ui.end_row();

                                ui.label(K::Theme.tr(lang));
                                ui.horizontal(|ui| {
                                    ui.selectable_value(
                                        &mut d.theme,
                                        ThemePref::Dark,
                                        K::ThemeDark.tr(lang),
                                    );
                                    ui.selectable_value(
                                        &mut d.theme,
                                        ThemePref::Light,
                                        K::ThemeLight.tr(lang),
                                    );
                                    ui.selectable_value(
                                        &mut d.theme,
                                        ThemePref::System,
                                        K::ThemeSystem.tr(lang),
                                    );
                                    ui.selectable_value(
                                        &mut d.theme,
                                        ThemePref::Compact,
                                        K::ThemeCompact.tr(lang),
                                    );
                                });
                                ui.end_row();

                                ui.label(K::MaxParallel.tr(lang));
                                ui.add(egui::DragValue::new(&mut d.max_parallel).range(1..=8));
                                ui.end_row();

                                ui.label(K::EndAction.tr(lang));
                                egui::ComboBox::from_id_salt("endaction")
                                    .selected_text(match d.end_action {
                                        EndAction::Keep => K::EndKeep.tr(lang),
                                        EndAction::RemoveIfOk => K::EndRemoveOk.tr(lang),
                                        EndAction::Remove => K::EndRemove.tr(lang),
                                    })
                                    .show_ui(ui, |ui| {
                                        ui.selectable_value(
                                            &mut d.end_action,
                                            EndAction::Keep,
                                            K::EndKeep.tr(lang),
                                        );
                                        ui.selectable_value(
                                            &mut d.end_action,
                                            EndAction::RemoveIfOk,
                                            K::EndRemoveOk.tr(lang),
                                        );
                                        ui.selectable_value(
                                            &mut d.end_action,
                                            EndAction::Remove,
                                            K::EndRemove.tr(lang),
                                        );
                                    });
                                ui.end_row();
                            });
                        ui.add_space(6.0);
                        ui.checkbox(&mut d.keep_in_tray, K::MinimizeToTray.tr(lang));
                        ui.checkbox(&mut d.native_frame, K::NativeFrame.tr(lang));
                        if cfg!(windows) {
                            ui.checkbox(&mut dlg.autostart, K::StartWithWindows.tr(lang));
                        }
                    }
                    Tab::Copy => {
                        egui::Grid::new("g_copy")
                            .num_columns(2)
                            .spacing([16.0, 10.0])
                            .show(ui, |ui| {
                                ui.label(K::BufferSize.tr(lang));
                                let mut kb = (d.cfg.copy_buffer_size / 1024).max(4);
                                if ui
                                    .add(egui::DragValue::new(&mut kb).range(4..=65_536).speed(16))
                                    .changed()
                                {
                                    d.cfg.copy_buffer_size = kb.saturating_mul(1024);
                                }
                                ui.end_row();

                                ui.label(K::DefaultSpeed.tr(lang));
                                ui.add(
                                    egui::DragValue::new(&mut d.cfg.throttle_speed_limit)
                                        .range(1..=10_000_000)
                                        .speed(64),
                                );
                                ui.end_row();

                                ui.label(K::DefaultCollision.tr(lang));
                                let col_name = |a: CollisionAction| match a {
                                    CollisionAction::None => K::Ask,
                                    CollisionAction::Skip => K::Skip,
                                    CollisionAction::Overwrite => K::Overwrite,
                                    CollisionAction::Resume => K::ResumeFile,
                                    CollisionAction::OverwriteIfDifferent => K::IfDifferent,
                                    CollisionAction::RenameNew => K::RenameNew,
                                    CollisionAction::RenameOld => K::RenameOld,
                                    CollisionAction::Cancel => K::Cancel,
                                };
                                egui::ComboBox::from_id_salt("defcol")
                                    .selected_text(col_name(d.cfg.collision_action).tr(lang))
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
                                                &mut d.cfg.collision_action,
                                                a,
                                                col_name(a).tr(lang),
                                            );
                                        }
                                    });
                                ui.end_row();

                                ui.label(K::DefaultError.tr(lang));
                                let err_name = |a: CopyErrorAction| match a {
                                    CopyErrorAction::None => K::Ask,
                                    CopyErrorAction::Skip => K::Skip,
                                    CopyErrorAction::Retry => K::Retry,
                                    CopyErrorAction::EndOfList => K::EndOfList,
                                    CopyErrorAction::Cancel => K::Cancel,
                                };
                                egui::ComboBox::from_id_salt("deferr")
                                    .selected_text(err_name(d.cfg.copy_error_action).tr(lang))
                                    .show_ui(ui, |ui| {
                                        for a in [
                                            CopyErrorAction::None,
                                            CopyErrorAction::Skip,
                                            CopyErrorAction::Retry,
                                            CopyErrorAction::EndOfList,
                                        ] {
                                            ui.selectable_value(
                                                &mut d.cfg.copy_error_action,
                                                a,
                                                err_name(a).tr(lang),
                                            );
                                        }
                                    });
                                ui.end_row();

                                ui.label(K::RenameNewPattern.tr(lang));
                                ui.text_edit_singleline(&mut d.cfg.rename_new_pattern);
                                ui.end_row();
                                ui.label(K::RenameOldPattern.tr(lang));
                                ui.text_edit_singleline(&mut d.cfg.rename_old_pattern);
                                ui.end_row();
                            });
                        ui.label(RichText::new(K::PatternHelp.tr(lang)).small().color(p.weak));
                        ui.add_space(6.0);
                        ui.checkbox(&mut d.cfg.throttle_enabled, K::LimitByDefault.tr(lang));
                        ui.checkbox(&mut d.cfg.save_attributes_on_copy, K::CopyAttrs.tr(lang));
                        ui.checkbox(&mut d.cfg.save_security_on_copy, K::CopySecurity.tr(lang));
                        ui.checkbox(
                            &mut d.cfg.delete_unfinished_copies,
                            K::DeleteUnfinished.tr(lang),
                        );
                        ui.checkbox(
                            &mut d.cfg.dont_delete_on_copy_error,
                            K::KeepOnError.tr(lang),
                        );
                        ui.checkbox(
                            &mut d.cfg.copy_resume_no_age_verification,
                            K::ResumeNoAge.tr(lang),
                        );
                    }
                    Tab::Usb => {
                        ui.label(RichText::new(K::UsbTitle.tr(lang)).strong());
                        ui.label(RichText::new(K::UsbHelp.tr(lang)).color(p.weak));
                        ui.add_space(6.0);
                        egui::Grid::new("g_usb")
                            .num_columns(2)
                            .spacing([16.0, 10.0])
                            .show(ui, |ui| {
                                ui.label(K::UsbMode.tr(lang));
                                egui::ComboBox::from_id_salt("usbmode")
                                    .selected_text(match d.cfg.usb_mode {
                                        UsbMode::Off => K::UsbModeOff.tr(lang),
                                        UsbMode::Auto => K::UsbModeAuto.tr(lang),
                                        UsbMode::Always => K::UsbModeAlways.tr(lang),
                                    })
                                    .show_ui(ui, |ui| {
                                        ui.selectable_value(
                                            &mut d.cfg.usb_mode,
                                            UsbMode::Off,
                                            K::UsbModeOff.tr(lang),
                                        );
                                        ui.selectable_value(
                                            &mut d.cfg.usb_mode,
                                            UsbMode::Auto,
                                            K::UsbModeAuto.tr(lang),
                                        );
                                        ui.selectable_value(
                                            &mut d.cfg.usb_mode,
                                            UsbMode::Always,
                                            K::UsbModeAlways.tr(lang),
                                        );
                                    });
                                ui.end_row();

                                ui.add_enabled_ui(d.cfg.usb_mode != UsbMode::Off, |ui| {
                                    ui.label(K::UsbBlock.tr(lang));
                                });
                                ui.add_enabled_ui(d.cfg.usb_mode != UsbMode::Off, |ui| {
                                    let cur = d.cfg.usb_block_kb;
                                    let text = if cur % 1024 == 0 {
                                        format!("{} MB", cur / 1024)
                                    } else {
                                        format!("{cur} KB")
                                    };
                                    egui::ComboBox::from_id_salt("usbblock")
                                        .selected_text(text)
                                        .show_ui(ui, |ui| {
                                            for mb in [1, 2, 4, 8, 16, 32] {
                                                ui.selectable_value(
                                                    &mut d.cfg.usb_block_kb,
                                                    mb * 1024,
                                                    format!("{mb} MB"),
                                                );
                                            }
                                        });
                                });
                                ui.end_row();

                                ui.add_enabled_ui(d.cfg.usb_mode != UsbMode::Off, |ui| {
                                    ui.label(K::UsbQueue.tr(lang));
                                });
                                ui.add_enabled(
                                    d.cfg.usb_mode != UsbMode::Off,
                                    egui::DragValue::new(&mut d.cfg.usb_queue_depth).range(1..=32),
                                );
                                ui.end_row();
                            });
                        ui.add_enabled_ui(d.cfg.usb_mode != UsbMode::Off, |ui| {
                            ui.add_space(4.0);
                            ui.checkbox(&mut d.cfg.usb_unbuffered, K::UsbUnbuffered.tr(lang));
                            ui.add_enabled(
                                !d.cfg.usb_unbuffered,
                                egui::Checkbox::new(&mut d.cfg.usb_flush, K::UsbFlush.tr(lang)),
                            );
                            ui.checkbox(&mut d.cfg.usb_single_job, K::UsbSingle.tr(lang));
                            let mem_mb = d.cfg.usb_block_kb as i64
                                * (d.cfg.usb_queue_depth as i64 + 2)
                                / 1024;
                            ui.label(
                                RichText::new(format!(
                                    "{} ≈ {} MB",
                                    K::UsbRamNote.tr(lang),
                                    mem_mb
                                ))
                                .small()
                                .color(p.weak),
                            );
                        });
                        ui.add_space(6.0);
                        if ui.button(K::UsbPreset.tr(lang)).clicked() {
                            d.cfg.usb_mode = UsbMode::Auto;
                            d.cfg.usb_block_kb = 4096;
                            d.cfg.usb_queue_depth = 4;
                            d.cfg.usb_unbuffered = true;
                            d.cfg.usb_flush = true;
                            d.cfg.usb_single_job = true;
                        }
                    }
                    Tab::Shell => {
                        ui.label(RichText::new(K::InterceptTitle.tr(lang)).strong());
                        ui.label(RichText::new(K::InterceptHelp.tr(lang)).color(p.weak));
                        ui.add_space(6.0);
                        if cfg!(windows) {
                            let installed = shell::intercept_installed();
                            ui.horizontal(|ui| {
                                let (t, c) = if installed {
                                    (K::InterceptInstalled, OK)
                                } else {
                                    (K::InterceptNotInstalled, p.weak)
                                };
                                chip(ui, t.tr(lang), c);
                                if primary_button(ui, K::InterceptInstall.tr(lang)).clicked() {
                                    intercept_action = Some(true);
                                }
                                if installed && ui.button(K::InterceptUninstall.tr(lang)).clicked()
                                {
                                    intercept_action = Some(false);
                                }
                            });
                            ui.checkbox(&mut d.intercept, K::InterceptActive.tr(lang));
                            ui.label(
                                RichText::new(K::InterceptRestart.tr(lang))
                                    .small()
                                    .color(p.weak),
                            );
                        } else {
                            ui.label(RichText::new(K::ShellOnlyWindows.tr(lang)).color(WARN));
                        }
                        ui.add_space(10.0);
                        ui.separator();
                        ui.add_space(4.0);
                        ui.label(RichText::new(K::ShellTitle.tr(lang)).strong());
                        ui.label(RichText::new(K::ShellHelp.tr(lang)).color(p.weak));
                        ui.add_space(6.0);
                        if cfg!(windows) {
                            let installed = shell::is_installed();
                            ui.horizontal(|ui| {
                                let (t, c) = if installed {
                                    (K::ShellInstalled, OK)
                                } else {
                                    (K::ShellNotInstalled, p.weak)
                                };
                                chip(ui, t.tr(lang), c);
                                if primary_button(ui, K::ShellInstall.tr(lang)).clicked() {
                                    shell_action = Some(true);
                                }
                                if installed && ui.button(K::ShellUninstall.tr(lang)).clicked() {
                                    shell_action = Some(false);
                                }
                            });
                        }
                    }
                });
                ui.add_space(8.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if primary_button(ui, K::Save.tr(lang)).clicked() {
                        save = true;
                    }
                });
            });

        if let Some(install) = intercept_action {
            let res = if install {
                shell::install_intercept(false)
            } else {
                shell::uninstall_intercept()
            };
            let msg = match res {
                Ok(()) => {
                    // instalar = activar; quitar = desactivar (y el cambio se guarda al momento)
                    dlg.draft.intercept = install;
                    self.settings.intercept = install;
                    self.flags
                        .intercept
                        .store(install, std::sync::atomic::Ordering::Relaxed);
                    let _ = self.settings.save();
                    (self.t(K::ShellDone).to_string(), OK)
                }
                Err(e) => (fill(self.t(K::ToastFail), &e.to_string()), DANGER),
            };
            self.toast(msg.0, msg.1);
        }

        if let Some(install) = shell_action {
            let res = if install {
                shell::install(self.lang)
            } else {
                shell::uninstall()
            };
            let msg = match res {
                Ok(()) => (self.t(K::ShellDone).to_string(), OK),
                Err(e) => (fill(self.t(K::ToastFail), &e.to_string()), DANGER),
            };
            self.toast(msg.0, msg.1);
        }

        if save {
            let autostart = dlg.autostart;
            self.settings = dlg.draft.clone();
            self.flags.intercept.store(
                self.settings.intercept,
                std::sync::atomic::Ordering::Relaxed,
            );
            self.lang = self.settings.lang();
            theme::apply(ctx, self.settings.theme);
            if let Err(e) = self.settings.save() {
                let m = fill(self.t(K::ToastFail), &e.to_string());
                self.toast(m, DANGER);
            }
            if cfg!(windows) && shell::autostart_get() != autostart {
                let _ = shell::autostart_set(autostart);
            }
        } else if open {
            self.settings_dlg = Some(dlg);
        }
    }

    fn dialog_about(&mut self, ctx: &egui::Context) {
        if !self.show_about {
            return;
        }
        let lang = self.lang;
        let p = palette(ctx.global_style().visuals.dark_mode);
        let mut open = true;
        egui::Window::new(K::About.tr(lang))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .max_width(360.0)
            .show(ctx, |ui| {
                ui.vertical_centered(|ui| {
                    ui.image((self.logo.id(), egui::vec2(72.0, 72.0)));
                    ui.label(RichText::new(K::AppName.tr(lang)).heading().strong());
                    ui.label(
                        RichText::new(format!(
                            "{} {}",
                            K::Version.tr(lang),
                            env!("CARGO_PKG_VERSION")
                        ))
                        .color(p.weak),
                    );
                });
                ui.add_space(6.0);
                ui.label(K::AboutText.tr(lang));
            });
        self.show_about = open;
    }

    fn dialog_exit(&mut self, ctx: &egui::Context) {
        if !self.confirm_exit {
            return;
        }
        let lang = self.lang;
        let mut exit = false;
        let mut stay = false;
        egui::Window::new(K::ExitTitle.tr(lang))
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.label(K::ExitText.tr(lang));
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if danger_button(ui, K::ExitAnyway.tr(lang)).clicked() {
                        exit = true;
                    }
                    if primary_button(ui, K::StayOpen.tr(lang)).clicked() {
                        stay = true;
                    }
                });
            });
        if exit {
            self.confirm_exit = false;
            self.exit_now(ctx);
        } else if stay {
            self.confirm_exit = false;
        }
    }

    fn toasts_ui(&mut self, ctx: &egui::Context) {
        if self.toasts.is_empty() {
            return;
        }
        let p = palette(ctx.global_style().visuals.dark_mode);
        egui::Area::new(egui::Id::unique("toasts"))
            .anchor(Align2::CENTER_BOTTOM, [0.0, -34.0])
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                for t in self.toasts.iter().rev().take(4) {
                    egui::Frame::new()
                        .fill(p.card)
                        .stroke(Stroke::new(1.0, t.color))
                        .corner_radius(10)
                        .inner_margin(Margin::symmetric(12, 8))
                        .show(ui, |ui| {
                            ui.set_max_width(360.0);
                            ui.label(RichText::new(&t.text).size(11.5).color(p.text));
                        });
                }
            });
        ctx.request_repaint_after(Duration::from_millis(500));
    }

    fn drop_overlay(&mut self, ctx: &egui::Context) {
        let hovering = ctx.input(|i| !i.raw.hovered_files.is_empty());
        if hovering {
            let layer =
                egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("drop_overlay"));
            let painter = ctx.layer_painter(layer);
            let rect = ctx.content_rect().shrink(10.0);
            painter.rect_filled(rect, 16, ACCENT.linear_multiply(0.22));
            painter.rect_stroke(rect, 16, Stroke::new(2.0, ACCENT), egui::StrokeKind::Inside);
            painter.text(
                rect.center(),
                Align2::CENTER_CENTER,
                self.t(K::DropHere),
                egui::FontId::proportional(26.0),
                Color32::WHITE,
            );
        }
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .collect()
        });
        if !dropped.is_empty() {
            self.open_new_copy(dropped);
        }
    }

    /// Ajusta el alto de la ventana al contenido (el ancho es fijo, como en el diseño) y la agranda
    /// mientras hay un diálogo abierto.
    fn fit_window(&mut self, ctx: &egui::Context) {
        let chrome = detail::TITLE_H_PUB + detail::FOOTER_H_PUB;
        let base_h = (chrome + self.content_h + 5.0).max(120.0);
        let mut want = egui::vec2(detail::WIN_W, base_h.ceil());
        if self.settings_dlg.is_some() {
            // tamaño del diálogo de configuración de SuperCopier2 (607×394) más el título
            want = want.max(egui::vec2(607.0, 440.0));
        } else if self.new_copy.is_some() || self.show_about || self.confirm_exit {
            want = want.max(egui::vec2(detail::WIN_W, 440.0));
        }
        if let Some(prev) = self.applied_size {
            if (prev.x - want.x).abs() < 1.0 && (prev.y - want.y).abs() < 2.0 {
                return;
            }
        }
        self.applied_size = Some(want);
        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(want));
    }

    /// Borde de la ventana sin marco del sistema (el fondo redondeado lo pintan las propias barras).
    fn paint_window_frame(&self, ctx: &egui::Context) {
        if !self.custom_frame() {
            return;
        }
        let p = palette(ctx.global_style().visuals.dark_mode);
        let rect = ctx.content_rect();
        let top = egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("window_border"));
        ctx.layer_painter(top).rect_stroke(
            rect.shrink(0.5),
            detail::WIN_R_PUB,
            Stroke::new(1.0, p.card_stroke),
            egui::StrokeKind::Inside,
        );
    }

    fn handle_close(&mut self, ctx: &egui::Context) {
        if !ctx.input(|i| i.viewport().close_requested()) || self.allow_close {
            return;
        }
        if self.tray.is_some() && self.settings.keep_in_tray {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.hide_window(ctx);
        } else if self.active_jobs() > 0 {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.confirm_exit = true;
        }
    }
}

impl eframe::App for App {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        if self.custom_frame() {
            [0.0, 0.0, 0.0, 0.0] // ventana transparente: las esquinas las redondea el diseño
        } else {
            let c = palette(true).bg;
            [
                c.r() as f32 / 255.0,
                c.g() as f32 / 255.0,
                c.b() as f32 / 255.0,
                1.0,
            ]
        }
    }

    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        {
            let mut slot = self.ctx_slot.lock().unwrap_or_else(|e| e.into_inner());
            if slot.is_none() {
                *slot = Some(ctx.clone());
            }
        }
        self.housekeeping(ctx);
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.handle_close(&ctx);
        self.paint_window_frame(&ctx);

        self.header(ui);
        self.footer(ui);
        self.central(ui);

        self.drop_overlay(&ctx);
        self.fit_window(&ctx);
        self.dialog_new_copy(&ctx);
        self.dialog_settings(&ctx);
        self.dialog_about(&ctx);
        self.dialog_exit(&ctx);
        self.toasts_ui(&ctx);

        if self.active_jobs() > 0 {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn datetime_formatting() {
        assert_eq!(fmt_datetime_utc(0), "1970-01-01 00:00 UTC");
        assert_eq!(fmt_datetime_utc(1_700_000_000), "2023-11-14 22:13 UTC");
        assert_eq!(fmt_datetime_utc(951_782_400), "2000-02-29 00:00 UTC");
    }

    #[test]
    fn slider_index_is_nearest() {
        assert_eq!(index_to_speed_limit(nearest_index(1024)), 1024);
        assert!((index_to_speed_limit(nearest_index(30_000)) - 30_000).abs() <= 2_560);
        assert_eq!(nearest_index(1), 1);
    }

    #[test]
    fn speed_labels() {
        assert_eq!(kb_label(512), "512 KB/s");
        assert_eq!(kb_label(1024), "1 MB/s");
        assert_eq!(kb_label(1536), "1.5 MB/s");
    }
}
