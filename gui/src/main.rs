//! SuperCopier2 — interfaz gráfica (Rust + egui).

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod arke;
mod i18n;
mod job;
mod paths;
mod settings;
mod shell;
mod sysinfo;
mod theme;
mod tray;

use std::path::PathBuf;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use eframe::egui;

use supercopier_ipc as ipc;
use supercopier_ipc::{Mode, Msg};

const HELP: &str = "\
SuperCopier2 (Rust) - interfaz gráfica

USO:
  supercopier-gui [--minimized]
  supercopier-gui --stage copy|move <RUTA>     Prepara un elemento para pegar (menú contextual)
  supercopier-gui --paste <CARPETA>            Pega en la carpeta lo preparado o el portapapeles
  supercopier-gui --copy|--move <ORIGEN>... --to <DESTINO>
  supercopier-gui Copy|Move <ORIGEN|*LISTA>... <DESTINO>
                                               Forma posicional del «programa de copia externo» de Arke
                                               (*LISTA: fichero con una ruta por línea)
  supercopier-gui --arke-command               Muestra la línea que hay que pegar en Arke para que
                                               SuperCopier sustituya a su copiador
  supercopier-gui --install-shell | --uninstall-shell   Menú contextual del Explorador
  supercopier-gui --install-intercept [--install-intercept-all-users] | --uninstall-intercept
                                                 Interceptación automática de copias del Explorador
";

struct Cli {
    minimized: bool,
    msg: Option<Msg>,
}

enum Parsed {
    Run(Cli),
    Exit(i32),
}

/// Deja constancia en los ajustes de que la interceptación está (des)activada.
fn set_intercept_setting(on: bool) {
    let mut s = settings::Settings::load();
    s.intercept = on;
    let _ = s.save();
}

fn parse(args: Vec<String>) -> Parsed {
    // Forma posicional de Arke: «Copy|Move origen... destino»
    if let Some(parsed) = arke::parse(&args) {
        return match parsed {
            Ok(req) => Parsed::Run(Cli {
                minimized: false,
                msg: Some(Msg::Job {
                    mode: req.mode,
                    dest: req.dest,
                    sources: req.sources,
                }),
            }),
            Err(e) => {
                eprintln!("{e}");
                Parsed::Exit(2)
            }
        };
    }
    let mut cli = Cli {
        minimized: false,
        msg: None,
    };
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "-h" | "--help" => {
                print!("{HELP}");
                return Parsed::Exit(0);
            }
            "--minimized" => cli.minimized = true,
            "--arke-command" => {
                return match std::env::current_exe() {
                    Ok(exe) => {
                        println!("{}", arke::arke_command(&exe));
                        Parsed::Exit(0)
                    }
                    Err(e) => {
                        eprintln!("{e}");
                        Parsed::Exit(1)
                    }
                };
            }
            "--install-shell" => {
                let lang = settings::Settings::load().lang();
                return match shell::install(lang) {
                    Ok(()) => Parsed::Exit(0),
                    Err(e) => {
                        eprintln!("{e}");
                        Parsed::Exit(1)
                    }
                };
            }
            "--uninstall-shell" => {
                return match shell::uninstall() {
                    Ok(()) => Parsed::Exit(0),
                    Err(e) => {
                        eprintln!("{e}");
                        Parsed::Exit(1)
                    }
                };
            }
            "--install-intercept" | "--install-intercept-all-users" => {
                return match shell::install_intercept(a == "--install-intercept-all-users") {
                    Ok(()) => {
                        set_intercept_setting(true);
                        Parsed::Exit(0)
                    }
                    Err(e) => {
                        eprintln!("{e}");
                        Parsed::Exit(1)
                    }
                };
            }
            "--uninstall-intercept" => {
                return match shell::uninstall_intercept() {
                    Ok(()) => {
                        set_intercept_setting(false);
                        Parsed::Exit(0)
                    }
                    Err(e) => {
                        eprintln!("{e}");
                        Parsed::Exit(1)
                    }
                };
            }
            "--stage" => {
                let (Some(m), Some(p)) = (it.next(), it.next()) else {
                    return Parsed::Exit(2);
                };
                let mode = if m == "move" { Mode::Move } else { Mode::Copy };
                cli.msg = Some(Msg::Stage {
                    mode,
                    path: PathBuf::from(p),
                });
            }
            "--paste" => {
                let Some(p) = it.next() else {
                    return Parsed::Exit(2);
                };
                cli.msg = Some(Msg::Paste {
                    dest: PathBuf::from(p),
                });
            }
            "--copy" | "--move" => {
                let mode = if a == "--move" {
                    Mode::Move
                } else {
                    Mode::Copy
                };
                let mut sources = Vec::new();
                let mut dest = None;
                while let Some(x) = it.next() {
                    if x == "--to" {
                        dest = it.next().map(PathBuf::from);
                        break;
                    }
                    sources.push(PathBuf::from(x));
                }
                match dest {
                    Some(dest) if !sources.is_empty() => {
                        cli.msg = Some(Msg::Job {
                            mode,
                            dest,
                            sources,
                        })
                    }
                    _ => return Parsed::Exit(2),
                }
            }
            other => {
                eprintln!("opción desconocida: {other}");
                return Parsed::Exit(2);
            }
        }
    }
    Parsed::Run(cli)
}

fn main() -> eframe::Result {
    let cli = match parse(std::env::args().skip(1).collect()) {
        Parsed::Run(c) => c,
        Parsed::Exit(code) => std::process::exit(code),
    };

    let settings = settings::Settings::load();
    let flags = Arc::new(ipc::Flags::default());
    flags
        .intercept
        .store(settings.intercept, std::sync::atomic::Ordering::Relaxed);

    // ---- instancia única: o enviamos la orden a la principal, o nos convertimos en ella
    let (tx, rx) = mpsc::channel::<app::Event>();
    let ctx_slot: Arc<Mutex<Option<egui::Context>>> = Arc::new(Mutex::new(None));
    let port = std::env::var("SC2_PORT")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(ipc::DEFAULT_PORT);
    let token = paths::token_file();
    let first_msg = cli.msg.clone().unwrap_or(Msg::Show);

    for _ in 0..50 {
        if ipc::send(port, &token, &first_msg).is_ok() {
            return Ok(()); // otra instancia se ocupa
        }
        let tx2 = tx.clone();
        let slot = ctx_slot.clone();
        match ipc::start_server(port, &token, flags.clone(), move |m| {
            let _ = tx2.send(app::Event::Ipc(m));
            if let Some(c) = slot.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
                c.request_repaint();
            }
        }) {
            Ok(_) => break,
            Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
                std::thread::sleep(Duration::from_millis(100))
            }
            Err(_) => break, // sin IPC: se ejecuta igualmente
        }
    }
    // La orden que nos tocó atender a nosotros mismos
    if let Some(m) = cli.msg.clone() {
        let _ = tx.send(app::Event::Ipc(m));
    }

    let lang = settings.lang();
    // Una orden "preparar" del menú contextual no necesita ventana; el arranque con Windows tampoco.
    let icon = egui::IconData {
        rgba: theme::app_icon_rgba(64),
        width: 64,
        height: 64,
    };

    let start_hidden =
        cfg!(windows) && (cli.minimized || matches!(cli.msg, Some(Msg::Stage { .. })));
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("SuperCopier Rust")
            .with_inner_size([480.0, 330.0])
            .with_min_inner_size([480.0, 120.0])
            .with_resizable(false)
            .with_decorations(settings.native_frame)
            .with_transparent(!settings.native_frame)
            .with_icon(Arc::new(icon))
            .with_drag_and_drop(true)
            .with_visible(!start_hidden),
        ..Default::default()
    };

    let tx_app = tx.clone();
    eframe::run_native(
        "SuperCopier2",
        options,
        Box::new(move |cc| {
            // icono de la bandeja (solo Windows)
            let tray_tx = tx_app.clone();
            let slot = ctx_slot.clone();
            let tray = tray::create(
                theme::app_icon_rgba(32),
                32,
                "SuperCopier2",
                i18n::K::TrayShow.tr(lang),
                i18n::K::TrayExit.tr(lang),
                Arc::new(move |ev| {
                    let _ = tray_tx.send(app::Event::Tray(ev));
                    if let Some(c) = slot.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
                        c.request_repaint();
                    }
                }),
            );
            // sin bandeja no hay forma de volver a abrir una ventana oculta
            let hidden = start_hidden && tray.is_some();
            if start_hidden && !hidden {
                cc.egui_ctx
                    .send_viewport_cmd(egui::ViewportCommand::Visible(true));
            }
            Ok(Box::new(app::App::new(
                cc, settings, flags, rx, tx_app, ctx_slot, tray, hidden,
            )))
        }),
    )
}
