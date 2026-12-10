//! Protocolo local de SuperCopier2: instancia única, menú contextual y extensión de shell.
//!
//! La primera instancia escucha en `127.0.0.1:<puerto>`; las siguientes (lanzadas por el
//! menú contextual del Explorador) le envían una orden y terminan. Cada orden lleva un
//! *token* aleatorio guardado en un fichero de la carpeta de datos del usuario, así otro
//! usuario o proceso ajeno que abra el puerto no puede mandar copias.

use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

pub const DEFAULT_PORT: u16 = 47_639;

/// Carpeta de datos por usuario (`%APPDATA%\SuperCopier2`), sin crearla.
pub fn data_dir_path() -> PathBuf {
    let base = if cfg!(windows) {
        std::env::var_os("APPDATA").map(PathBuf::from)
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
    };
    base.unwrap_or_else(std::env::temp_dir)
        .join(if cfg!(windows) {
            "SuperCopier2"
        } else {
            "supercopier2"
        })
}

/// Fichero con el *token* de la instancia principal.
pub fn token_path() -> PathBuf {
    data_dir_path().join("ipc.token")
}

/// Puerto en uso (se puede cambiar con `SC2_PORT`, útil para pruebas).
pub fn port() -> u16 {
    std::env::var("SC2_PORT")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(DEFAULT_PORT)
}

/// Estado que la instancia principal comparte con quien le pregunte.
#[derive(Default)]
pub struct Flags {
    /// ¿Está activa la interceptación de copias del Explorador?
    pub intercept: AtomicBool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Copy,
    Move,
}

impl Mode {
    fn code(self) -> &'static str {
        match self {
            Mode::Copy => "copy",
            Mode::Move => "move",
        }
    }
    fn from_code(s: &str) -> Option<Mode> {
        match s {
            "copy" => Some(Mode::Copy),
            "move" => Some(Mode::Move),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Msg {
    /// Traer la ventana al frente.
    Show,
    /// Añadir un elemento al "portapapeles" de SuperCopier (copiar/cortar).
    Stage { mode: Mode, path: PathBuf },
    /// Pegar en una carpeta lo preparado (o lo que haya en el portapapeles del sistema).
    Paste { dest: PathBuf },
    /// Pregunta si la interceptación está activa (la usa la extensión de shell).
    Query,
    /// Crear una copia directamente.
    Job {
        mode: Mode,
        dest: PathBuf,
        sources: Vec<PathBuf>,
    },
}

fn esc(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('\t', "\\t")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
}

fn unesc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('t') => out.push('\t'),
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some(o) => out.push(o),
            None => {}
        }
    }
    out
}

fn p2s(p: &Path) -> String {
    esc(&p.to_string_lossy())
}

impl Msg {
    pub fn encode(&self) -> String {
        match self {
            Msg::Show => "show".into(),
            Msg::Query => "query".into(),
            Msg::Stage { mode, path } => format!("stage\t{}\t{}", mode.code(), p2s(path)),
            Msg::Paste { dest } => format!("paste\t{}", p2s(dest)),
            Msg::Job {
                mode,
                dest,
                sources,
            } => {
                let mut s = format!("job\t{}\t{}", mode.code(), p2s(dest));
                for src in sources {
                    s.push('\t');
                    s.push_str(&p2s(src));
                }
                s
            }
        }
    }

    pub fn decode(line: &str) -> Option<Msg> {
        let mut f = line.split('\t');
        match f.next()? {
            "show" => Some(Msg::Show),
            "query" => Some(Msg::Query),
            "stage" => {
                let mode = Mode::from_code(f.next()?)?;
                Some(Msg::Stage {
                    mode,
                    path: PathBuf::from(unesc(f.next()?)),
                })
            }
            "paste" => Some(Msg::Paste {
                dest: PathBuf::from(unesc(f.next()?)),
            }),
            "job" => {
                let mode = Mode::from_code(f.next()?)?;
                let dest = PathBuf::from(unesc(f.next()?));
                let sources: Vec<PathBuf> = f.map(|s| PathBuf::from(unesc(s))).collect();
                if sources.is_empty() {
                    return None;
                }
                Some(Msg::Job {
                    mode,
                    dest,
                    sources,
                })
            }
            _ => None,
        }
    }
}

fn random_token() -> String {
    let rs = RandomState::new();
    let mut out = String::new();
    for i in 0..2u64 {
        let mut h = rs.build_hasher();
        h.write_u64(i);
        h.write_u32(std::process::id());
        h.write_u128(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0),
        );
        out.push_str(&format!("{:016x}", h.finish()));
    }
    out
}

/// Servidor de la instancia principal (corre mientras viva el proceso).
pub struct Server {
    #[allow(dead_code)]
    pub port: u16,
}

/// Arranca el servidor. Devuelve `Err` con `AddrInUse` si ya hay otra instancia.
pub fn start_server<F>(
    port: u16,
    token_path: &Path,
    flags: Arc<Flags>,
    on_msg: F,
) -> io::Result<Server>
where
    F: Fn(Msg) + Send + 'static,
{
    let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, port)))?;
    let port = listener.local_addr()?.port();
    let token = random_token();
    if let Some(dir) = token_path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    std::fs::write(token_path, &token)?;

    thread::Builder::new()
        .name("sc-ipc".into())
        .spawn(move || {
            for conn in listener.incoming() {
                let Ok(mut stream) = conn else { continue };
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let mut line = String::new();
                let mut rd = BufReader::new((&stream).take(16 << 20));
                if rd.read_line(&mut line).is_err() {
                    continue;
                }
                let line = line.trim_end_matches(['\r', '\n']);
                let reply: String = match line.split_once('\t') {
                    Some((t, rest)) if t == token => match Msg::decode(rest) {
                        Some(Msg::Query) => {
                            format!("OK\t{}\n", flags.intercept.load(Ordering::Relaxed) as u8)
                        }
                        Some(m) => {
                            on_msg(m);
                            "OK\n".into()
                        }
                        None => "ERR\n".into(),
                    },
                    _ => "ERR\n".into(),
                };
                let _ = stream.write_all(reply.as_bytes());
            }
        })?;
    Ok(Server { port })
}

fn request(
    port: u16,
    token_path: &Path,
    msg: &Msg,
    connect_ms: u64,
    read_ms: u64,
) -> io::Result<String> {
    let token = std::fs::read_to_string(token_path)?;
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let mut s = TcpStream::connect_timeout(&addr, Duration::from_millis(connect_ms))?;
    s.set_read_timeout(Some(Duration::from_millis(read_ms)))?;
    s.set_write_timeout(Some(Duration::from_millis(read_ms.max(2000))))?;
    writeln!(s, "{}\t{}", token.trim(), msg.encode())?;
    let mut reply = String::new();
    BufReader::new(&s).read_line(&mut reply)?;
    let reply = reply.trim_end().to_string();
    if reply.starts_with("OK") {
        Ok(reply)
    } else {
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "la instancia principal rechazó la orden",
        ))
    }
}

/// Envía una orden a la instancia principal.
pub fn send(port: u16, token_path: &Path, msg: &Msg) -> io::Result<()> {
    request(port, token_path, msg, 2000, 5000).map(|_| ())
}

/// Pregunta si la instancia principal está viva y la interceptación activa.
/// Pensado para la extensión de shell (corre dentro del Explorador): tiempos muy cortos.
pub fn query_intercept(port: u16, token_path: &Path) -> io::Result<bool> {
    let reply = request(port, token_path, &Msg::Query, 150, 300)?;
    Ok(reply.ends_with('1'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn encode_decode_roundtrip() {
        let msgs = vec![
            Msg::Show,
            Msg::Query,
            Msg::Stage {
                mode: Mode::Move,
                path: PathBuf::from("C:\\a b\\c\td.txt"),
            },
            Msg::Paste {
                dest: PathBuf::from("D:\\Destino"),
            },
            Msg::Job {
                mode: Mode::Copy,
                dest: "/x".into(),
                sources: vec!["/a".into(), "/b\nc".into()],
            },
        ];
        for m in msgs {
            assert_eq!(Msg::decode(&m.encode()), Some(m));
        }
        assert_eq!(Msg::decode("nope"), None);
        assert_eq!(Msg::decode("job\tcopy\t/x"), None);
    }

    #[test]
    fn server_accepts_valid_token_and_rejects_bad_one() {
        let dir = std::env::temp_dir().join(format!("sc2gui_ipc_{}", std::process::id()));
        let tok = dir.join("t.token");
        let (tx, rx) = mpsc::channel();
        let tx = std::sync::Mutex::new(tx);
        let flags = Arc::new(Flags::default());
        let srv = start_server(0, &tok, flags.clone(), move |m| {
            let _ = tx.lock().unwrap().send(m);
        })
        .unwrap();

        let msg = Msg::Paste {
            dest: "/dest".into(),
        };
        send(srv.port, &tok, &msg).unwrap();
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), msg);

        // consulta de estado
        assert!(!query_intercept(srv.port, &tok).unwrap());
        flags.intercept.store(true, Ordering::Relaxed);
        assert!(query_intercept(srv.port, &tok).unwrap());
        assert!(
            rx.recv_timeout(Duration::from_millis(100)).is_err(),
            "una consulta no genera eventos"
        );

        // token incorrecto
        let bad = dir.join("bad.token");
        std::fs::write(&bad, "000").unwrap();
        assert!(send(srv.port, &bad, &Msg::Show).is_err());
        assert!(rx.recv_timeout(Duration::from_millis(200)).is_err());

        // segundo servidor en el mismo puerto: AddrInUse
        let e = start_server(srv.port, &dir.join("t2.token"), flags.clone(), |_| {})
            .err()
            .unwrap();
        assert_eq!(e.kind(), io::ErrorKind::AddrInUse);
        let _ = std::fs::remove_dir_all(dir);
    }
}
