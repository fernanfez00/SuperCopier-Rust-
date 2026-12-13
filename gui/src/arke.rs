//! Compatibilidad con el «programa de copia externo» de Arke (y de gestores similares, al estilo
//! TeraCopy): permite que SuperCopier reemplace al copiador propio de Arke.
//!
//! Arke lanza el programa con una línea de órdenes que el usuario define, por ejemplo:
//!
//! ```text
//! "C:\Ruta\supercopier-gui.exe" {op} {sources} {dest}
//! "C:\Ruta\supercopier-gui.exe" {op} *{list} {dest}
//! ```
//!
//! que Arke rellena así: `supercopier-gui.exe Copy "C:\a.txt" "C:\b" "D:\Destino"` (o `Move`).
//! Esta forma posicional se reconoce aquí, además de `--copy|--move <ORIGEN>... --to <DESTINO>`:
//!
//! - el primer argumento es `Copy` o `Move` (sin distinguir mayúsculas; también `-copy`, `/move`…);
//! - el último argumento es la carpeta de destino y todos los de en medio son orígenes;
//! - un origen que empieza por `*` es un fichero de lista (una ruta por línea, UTF-8 con o sin
//!   BOM, finales de línea CRLF o LF), que se expande en su sitio. Una ruta de Windows no puede
//!   empezar por `*`, así que no hay ambigüedad. Sirve para selecciones enormes, que no caben en
//!   los 32 767 caracteres de una línea de órdenes.

use std::path::{Path, PathBuf};

use supercopier_ipc::Mode;

/// Una orden posicional ya interpretada.
#[derive(Debug, PartialEq, Eq)]
pub struct Request {
    pub mode: Mode,
    pub sources: Vec<PathBuf>,
    pub dest: PathBuf,
}

/// Por qué no se pudo interpretar la orden.
#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    /// Falta el destino o algún origen.
    Usage,
    /// No se pudo leer un fichero de lista.
    List(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Usage => {
                f.write_str("uso: supercopier-gui Copy|Move <ORIGEN|*LISTA>... <DESTINO>")
            }
            Error::List(e) => write!(f, "no se pudo leer la lista de copia: {e}"),
        }
    }
}

/// `Some(modo)` si `arg` es la palabra de operación de la forma posicional.
fn op_word(arg: &str) -> Option<Mode> {
    let word = arg.trim_start_matches(['-', '/']);
    if word.eq_ignore_ascii_case("copy") {
        Some(Mode::Copy)
    } else if word.eq_ignore_ascii_case("move") {
        Some(Mode::Move)
    } else {
        None
    }
}

/// Interpreta `args` (sin el nombre del programa) si son de la forma posicional `Copy|Move ...`.
///
/// `None`: no lo son (el llamador sigue con el resto de opciones). `--copy`/`--move` con `--to` no
/// pasan por aquí: solo las palabras sueltas (`Copy`, `move`, `/copy`, `-move`) o `--copy` seguido
/// de rutas sin `--to`.
pub fn parse(args: &[String]) -> Option<Result<Request, Error>> {
    let (first, rest) = args.split_first()?;
    let mode = op_word(first)?;
    // La forma larga con «--to» es la de siempre y la trata `main`.
    if first.starts_with("--") && rest.iter().any(|a| a == "--to") {
        return None;
    }
    Some(request(mode, rest, &read_list))
}

/// El cuerpo de [`parse`], con la lectura de listas inyectable para las pruebas.
fn request(
    mode: Mode,
    rest: &[String],
    list: &dyn Fn(&Path) -> Result<Vec<PathBuf>, String>,
) -> Result<Request, Error> {
    let Some((dest, origins)) = rest.split_last() else {
        return Err(Error::Usage);
    };
    // Un destino que fuese una lista no tiene sentido.
    if dest.starts_with('*') || origins.is_empty() {
        return Err(Error::Usage);
    }
    let mut sources = Vec::new();
    for origin in origins {
        match origin.strip_prefix('*') {
            Some(file) => sources.extend(list(Path::new(file)).map_err(Error::List)?),
            None => sources.push(PathBuf::from(origin)),
        }
    }
    if sources.is_empty() {
        return Err(Error::Usage);
    }
    Ok(Request {
        mode,
        sources,
        dest: PathBuf::from(dest),
    })
}

/// Lee un fichero de lista: una ruta por línea, sin líneas vacías.
fn read_list(path: &Path) -> Result<Vec<PathBuf>, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(parse_list(&bytes))
}

/// El contenido de una lista: UTF-8 (con BOM o sin él), una ruta por línea (CRLF o LF).
fn parse_list(bytes: &[u8]) -> Vec<PathBuf> {
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    String::from_utf8_lossy(bytes)
        .lines()
        .map(|l| l.trim_end_matches('\r'))
        .filter(|l| !l.trim().is_empty())
        .map(PathBuf::from)
        .collect()
}

/// La línea que se pega en Arke (Ajustes → Operaciones con archivos → Programa de copia externo)
/// para que SuperCopier haga sus copias y movimientos. Con `{list}` en vez de `{sources}`
/// aguanta selecciones de cualquier tamaño.
pub fn arke_command(exe: &Path) -> String {
    format!("\"{}\" {{op}} *{{list}} {{dest}}", exe.display())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_owned()).collect()
    }

    fn no_lists(_: &Path) -> Result<Vec<PathBuf>, String> {
        Err("sin listas".into())
    }

    #[test]
    fn arke_copy_with_sources() {
        let args = v(&["Copy", r"C:\a\x.txt", r"C:\a\carpeta", r"D:\Destino"]);
        let got = parse(&args).unwrap().unwrap();
        assert_eq!(got.mode, Mode::Copy);
        assert_eq!(
            got.sources,
            [PathBuf::from(r"C:\a\x.txt"), PathBuf::from(r"C:\a\carpeta")]
        );
        assert_eq!(got.dest, PathBuf::from(r"D:\Destino"));
    }

    #[test]
    fn move_in_any_letter_case_and_with_dashes() {
        for word in ["Move", "move", "MOVE", "-move", "/Move", "--move"] {
            let args = v(&[word, "a", "b"]);
            assert_eq!(parse(&args).unwrap().unwrap().mode, Mode::Move, "{word}");
        }
    }

    #[test]
    fn the_long_form_with_to_is_left_to_main() {
        assert!(parse(&v(&["--copy", "a", "--to", "b"])).is_none());
        assert!(parse(&v(&["--move", "a", "b", "--to", "c"])).is_none());
    }

    #[test]
    fn other_words_are_not_ours() {
        assert!(parse(&v(&["--minimized"])).is_none());
        assert!(parse(&v(&["--paste", "D:\\"])).is_none());
        assert!(parse(&v(&["copiar", "a", "b"])).is_none());
        assert!(parse(&[]).is_none());
    }

    #[test]
    fn needs_a_source_and_a_destination() {
        assert_eq!(parse(&v(&["Copy"])).unwrap(), Err(Error::Usage));
        assert_eq!(parse(&v(&["Copy", r"D:\x"])).unwrap(), Err(Error::Usage));
        assert_eq!(
            request(Mode::Copy, &v(&["a", "*l"]), &no_lists),
            Err(Error::Usage)
        );
    }

    #[test]
    fn a_drive_root_is_a_valid_destination() {
        let got = parse(&v(&["Copy", r"C:\a.txt", r"D:\"])).unwrap().unwrap();
        assert_eq!(got.dest, PathBuf::from(r"D:\"));
    }

    #[test]
    fn a_list_expands_in_place() {
        let list = |p: &Path| {
            assert_eq!(p, Path::new(r"C:\Temp\arke-list-1.txt"));
            Ok(vec![PathBuf::from("l1"), PathBuf::from("l2")])
        };
        let args = v(&["first", r"*C:\Temp\arke-list-1.txt", "last", "dest"]);
        let got = request(Mode::Move, &args, &list).unwrap();
        let names: Vec<_> = got.sources.iter().map(|p| p.to_str().unwrap()).collect();
        assert_eq!(names, ["first", "l1", "l2", "last"]);
        assert_eq!(got.dest, PathBuf::from("dest"));
    }

    #[test]
    fn an_unreadable_list_is_reported() {
        let args = v(&["*nada.txt", "dest"]);
        assert_eq!(
            request(Mode::Copy, &args, &no_lists),
            Err(Error::List("sin listas".into()))
        );
    }

    #[test]
    fn an_empty_list_is_a_usage_error() {
        let empty = |_: &Path| Ok(Vec::new());
        assert_eq!(
            request(Mode::Copy, &v(&["*vacia.txt", "dest"]), &empty),
            Err(Error::Usage)
        );
    }

    #[test]
    fn list_files_as_arke_writes_them() {
        // UTF-8 con BOM y CRLF, como los escribe Arke.
        let mut bytes = vec![0xEF, 0xBB, 0xBF];
        bytes.extend_from_slice("C:\\uno ñ.txt\r\nD:\\dos\\\r\n\r\nE:\\tres\r\n".as_bytes());
        assert_eq!(
            parse_list(&bytes),
            [
                PathBuf::from("C:\\uno ñ.txt"),
                PathBuf::from("D:\\dos\\"),
                PathBuf::from("E:\\tres")
            ]
        );
        assert_eq!(
            parse_list(b"a\nb"),
            [PathBuf::from("a"), PathBuf::from("b")]
        );
        assert!(parse_list(b"").is_empty());
    }

    #[test]
    fn a_real_list_file_is_read() {
        let path = std::env::temp_dir().join(format!("sc2-arke-list-{}.txt", std::process::id()));
        std::fs::write(&path, b"\xEF\xBB\xBFx\r\ny\r\n").unwrap();
        let args = vec![
            "Copy".to_owned(),
            format!("*{}", path.display()),
            "dest".to_owned(),
        ];
        let got = parse(&args).unwrap().unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(got.sources, [PathBuf::from("x"), PathBuf::from("y")]);
    }

    #[test]
    fn the_line_for_arke() {
        assert_eq!(
            arke_command(Path::new(r"C:\Program Files\SC\supercopier-gui.exe")),
            r#""C:\Program Files\SC\supercopier-gui.exe" {op} *{list} {dest}"#
        );
    }
}
