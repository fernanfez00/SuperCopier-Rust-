//! Listas de trabajo (equivalente a `SCBaseList`, `SCDirList` y `SCFileList`).
//!
//! En Delphi los `TFileItem` apuntaban a su `TDirItem` con un puntero; aquí se
//! usan **índices** dentro de `DirList` (los directorios solo se añaden o se
//! quitan por el final, así que los índices son estables).
//!
//! El formato binario de guardado/carga es el mismo que el de SuperCopier2
//! (`SC2 CopyList    `, enteros de 32 bits little-endian y cadenas UTF-16LE),
//! de modo que las listas guardadas por el programa original se pueden cargar.

use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use crate::common::SCL_SIGNATURE;
use crate::fsops;

pub const COPIER_DATA_VERSION: i32 = 1;
pub const DIRLIST_DATA_VERSION: i32 = 1;
pub const FILELIST_DATA_VERSION: i32 = 1;

// ----------------------------------------------------------------- BaseList

/// Elemento base: un fichero o directorio elegido por el usuario (`TBaseItem`).
#[derive(Clone, Debug)]
pub struct BaseItem {
    pub src_name: PathBuf,
    pub is_directory: bool,
}

impl BaseItem {
    /// Crea un elemento detectando si es directorio.
    pub fn from_path(p: impl Into<PathBuf>) -> Self {
        let p = p.into();
        let is_directory = p.is_dir();
        BaseItem {
            src_name: p,
            is_directory,
        }
    }

    pub fn file_size(&self) -> i64 {
        fsops::file_size_by_name(&self.src_name)
    }
}

/// Lista de elementos base (`TBaseList`).
#[derive(Clone, Debug, Default)]
pub struct BaseList {
    pub items: Vec<BaseItem>,
}

impl BaseList {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, item: BaseItem) {
        self.items.push(item);
    }

    /// Ordena por nombre sin distinguir mayúsculas (`SortByFileName`).
    pub fn sort_by_file_name(&mut self) {
        self.items
            .sort_by_key(|i| i.src_name.to_string_lossy().to_lowercase());
    }
}

// ----------------------------------------------------------------- DirList

/// Directorio a copiar (`TDirItem`).
#[derive(Clone, Debug)]
pub struct DirItem {
    pub base_list_id: i32,
    pub src_path: PathBuf,
    pub dest_path: PathBuf,
    /// Índice del directorio padre en la `DirList` (`None` = directorio base).
    pub parent_dir: Option<usize>,
    pub created: bool,
}

/// Lista de directorios (`TDirList`).
#[derive(Clone, Debug, Default)]
pub struct DirList {
    pub items: Vec<DirItem>,
}

impl DirList {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn add(&mut self, item: DirItem) -> usize {
        self.items.push(item);
        self.items.len() - 1
    }

    /// Busca un directorio por rutas origen/destino exactas (`FindDirItem`).
    pub fn find_dir_item(&self, src: &Path, dest: &Path) -> Option<usize> {
        self.items
            .iter()
            .position(|d| d.src_path == src && d.dest_path == dest)
    }

    /// Crea (si hace falta) el directorio destino y sus padres (`VerifyOrCreate`).
    /// Devuelve el error de creación, si lo hubo.
    pub fn verify_or_create(&mut self, idx: usize) -> io::Result<()> {
        if self.items[idx].created {
            return Ok(());
        }
        if let Some(p) = self.items[idx].parent_dir {
            self.verify_or_create(p)?;
        }
        let dest = self.items[idx].dest_path.clone();
        let res = match std::fs::create_dir(&dest) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(()),
            Err(e) => Err(e),
        };
        self.items[idx].created = res.is_ok();
        // directorio creado -> recopiar su fecha de modificación
        if res.is_ok() {
            let _ = fsops::copy_dir_times(&self.items[idx].src_path, &dest);
        }
        res
    }

    pub fn save_to_stream<W: Write>(&self, w: &mut W) -> io::Result<()> {
        write_i32(w, DIRLIST_DATA_VERSION)?;
        write_i32(w, self.items.len() as i32)?;
        for d in &self.items {
            let idx = d.parent_dir.map(|p| p as i32).unwrap_or(-1);
            write_i32(w, idx)?;
            write_wstr(w, &path_to_stream(&d.src_path))?;
            write_wstr(w, &path_to_stream(&d.dest_path))?;
        }
        Ok(())
    }

    pub fn load_from_stream<R: Read>(&mut self, r: &mut R) -> io::Result<()> {
        let version = read_i32(r)?;
        if version > DIRLIST_DATA_VERSION {
            return Err(data_err(
                "DirItems: el fichero es de una versión más nueva de SuperCopier2",
            ));
        }
        let num = read_i32(r)?;
        let base = self.items.len() as i32;
        for _ in 0..num.max(0) {
            let idx = read_i32(r)?;
            let src = stream_to_path(&read_wstr(r)?);
            let dest = stream_to_path(&read_wstr(r)?);
            let parent_dir = if idx >= 0 {
                let p = base + idx;
                if p < 0 || p as usize > self.items.len() {
                    return Err(data_err("DirItems: índice de padre fuera de rango"));
                }
                Some(p as usize)
            } else {
                None
            };
            self.items.push(DirItem {
                base_list_id: 0,
                src_path: src,
                dest_path: dest,
                parent_dir,
                created: false,
            });
        }
        Ok(())
    }
}

// ----------------------------------------------------------------- FileList

/// Fichero a copiar (`TFileItem`).
#[derive(Clone, Debug)]
pub struct FileItem {
    /// Identificador estable dentro de la lista (lo asigna `FileList::add`).
    pub id: u64,
    /// Un elemento "en pausa" se salta mientras haya otros disponibles.
    pub held: bool,
    pub base_list_id: i32,
    pub copy_try_count: i32,
    pub src_name: String,
    pub dest_name: String,
    pub src_size: i64,
    /// Índice de su directorio en la `DirList`.
    pub directory: usize,
}

/// Lista de ficheros pendientes (`TFileList`), con contadores de totales.
#[derive(Clone, Debug, Default)]
pub struct FileList {
    next_id: u64,
    pub items: VecDeque<FileItem>,
    pub total_count: u32,
    pub total_size: i64,
    /// Tamaño de lo que queda por copiar.
    pub size: i64,
}

impl FileList {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn add(&mut self, mut item: FileItem) {
        self.next_id += 1;
        item.id = self.next_id;
        self.size += item.src_size;
        self.total_size += item.src_size;
        self.total_count += 1;
        self.items.push_back(item);
    }

    /// Quita el primer elemento (el ya copiado).
    pub fn pop_front(&mut self) -> Option<FileItem> {
        let it = self.items.pop_front()?;
        self.size -= it.src_size;
        Some(it)
    }

    /// Quita el elemento de la posición `idx`; con `update_total` ajusta también los totales.
    pub fn remove_at(&mut self, idx: usize, update_total: bool) -> Option<FileItem> {
        let it = self.items.remove(idx)?;
        self.size -= it.src_size;
        if update_total {
            self.total_size -= it.src_size;
            self.total_count = self.total_count.saturating_sub(1);
        }
        Some(it)
    }

    /// Quita el último elemento; con `update_total` también ajusta los totales.
    pub fn pop_back(&mut self, update_total: bool) -> Option<FileItem> {
        let it = self.items.pop_back()?;
        self.size -= it.src_size;
        if update_total {
            self.total_size -= it.src_size;
            self.total_count = self.total_count.saturating_sub(1);
        }
        Some(it)
    }

    pub fn save_to_stream<W: Write>(&self, w: &mut W, dirs: &DirList) -> io::Result<()> {
        write_i32(w, FILELIST_DATA_VERSION)?;
        write_i32(w, self.items.len() as i32)?;
        for f in &self.items {
            // El índice se cuenta desde el final de la DirList (igual que el original)
            let idx = dirs.len() as i32 - 1 - f.directory as i32;
            write_i32(w, idx)?;
            write_wstr(w, &f.src_name)?;
            write_wstr(w, &f.dest_name)?;
            write_i64(w, f.src_size)?;
        }
        Ok(())
    }

    pub fn load_from_stream<R: Read>(&mut self, r: &mut R, dirs: &DirList) -> io::Result<()> {
        let version = read_i32(r)?;
        if version > FILELIST_DATA_VERSION {
            return Err(data_err(
                "FileItems: el fichero es de una versión más nueva de SuperCopier2",
            ));
        }
        let num = read_i32(r)?;
        let base = dirs.len() as i32 - 1;
        for _ in 0..num.max(0) {
            let idx = read_i32(r)?;
            let d = base - idx;
            if d < 0 || d as usize >= dirs.len() {
                return Err(data_err("FileItems: índice de directorio fuera de rango"));
            }
            let src_name = read_wstr(r)?;
            let dest_name = read_wstr(r)?;
            let src_size = read_i64(r)?;
            self.add(FileItem {
                id: 0,
                held: false,
                base_list_id: 0,
                copy_try_count: 0,
                src_name,
                dest_name,
                src_size,
                directory: d as usize,
            });
        }
        Ok(())
    }
}

/// Guarda una lista de copia completa (cabecera + DirList + FileList).
pub fn save_copy_list<W: Write>(w: &mut W, dirs: &DirList, files: &FileList) -> io::Result<()> {
    w.write_all(SCL_SIGNATURE)?;
    write_i32(w, COPIER_DATA_VERSION)?;
    dirs.save_to_stream(w)?;
    files.save_to_stream(w, dirs)
}

/// Carga una lista de copia completa, añadiéndola a las listas dadas.
pub fn load_copy_list<R: Read>(
    r: &mut R,
    dirs: &mut DirList,
    files: &mut FileList,
) -> io::Result<()> {
    let mut sig = [0u8; 16];
    r.read_exact(&mut sig)?;
    if &sig != SCL_SIGNATURE {
        return Err(data_err(
            "El fichero no es una lista de copia de SuperCopier2",
        ));
    }
    let version = read_i32(r)?;
    if version > COPIER_DATA_VERSION {
        return Err(data_err(
            "Copier: el fichero es de una versión más nueva de SuperCopier2",
        ));
    }
    dirs.load_from_stream(r)?;
    files.load_from_stream(r, dirs)
}

// ----------------------------------------------------------------- E/S binaria

fn data_err(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.to_string())
}

fn write_i32<W: Write>(w: &mut W, v: i32) -> io::Result<()> {
    w.write_all(&v.to_le_bytes())
}

fn write_i64<W: Write>(w: &mut W, v: i64) -> io::Result<()> {
    w.write_all(&v.to_le_bytes())
}

fn read_i32<R: Read>(r: &mut R) -> io::Result<i32> {
    let mut b = [0u8; 4];
    r.read_exact(&mut b)?;
    Ok(i32::from_le_bytes(b))
}

fn read_i64<R: Read>(r: &mut R) -> io::Result<i64> {
    let mut b = [0u8; 8];
    r.read_exact(&mut b)?;
    Ok(i64::from_le_bytes(b))
}

fn write_wstr<W: Write>(w: &mut W, s: &str) -> io::Result<()> {
    let units: Vec<u16> = s.encode_utf16().collect();
    write_i32(w, units.len() as i32)?;
    let mut bytes = Vec::with_capacity(units.len() * 2);
    for u in units {
        bytes.extend_from_slice(&u.to_le_bytes());
    }
    w.write_all(&bytes)
}

fn read_wstr<R: Read>(r: &mut R) -> io::Result<String> {
    let len = read_i32(r)?;
    if !(0..=1 << 20).contains(&len) {
        return Err(data_err("Cadena con longitud no válida"));
    }
    let mut bytes = vec![0u8; len as usize * 2];
    r.read_exact(&mut bytes)?;
    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect();
    Ok(String::from_utf16_lossy(&units))
}

/// Las rutas se guardan con `\` final, como en SuperCopier2.
fn path_to_stream(p: &Path) -> String {
    let mut s = p.to_string_lossy().into_owned();
    if !s.ends_with('\\') && !s.ends_with('/') {
        s.push('\\');
    }
    s.replace('/', "\\")
}

fn stream_to_path(s: &str) -> PathBuf {
    let t = s.trim_end_matches(['\\', '/']);
    // En Windows `\` es el separador; en otros SO se convierte para poder probar.
    #[cfg(windows)]
    {
        PathBuf::from(if t.is_empty() { s } else { t })
    }
    #[cfg(not(windows))]
    {
        PathBuf::from(t.replace('\\', "/"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let mut dirs = DirList::new();
        let base = dirs.add(DirItem {
            base_list_id: 0,
            src_path: PathBuf::from("/src"),
            dest_path: PathBuf::from("/dst"),
            parent_dir: None,
            created: false,
        });
        let sub = dirs.add(DirItem {
            base_list_id: 0,
            src_path: PathBuf::from("/src/a"),
            dest_path: PathBuf::from("/dst/a"),
            parent_dir: Some(base),
            created: false,
        });
        let mut files = FileList::new();
        files.add(FileItem {
            id: 0,
            held: false,
            base_list_id: 0,
            copy_try_count: 0,
            src_name: "ñandú.txt".into(),
            dest_name: "ñandú.txt".into(),
            src_size: 123,
            directory: sub,
        });
        files.add(FileItem {
            id: 0,
            held: false,
            base_list_id: 0,
            copy_try_count: 0,
            src_name: "b.bin".into(),
            dest_name: "b.bin".into(),
            src_size: 9_000_000_000,
            directory: base,
        });

        let mut buf = Vec::new();
        save_copy_list(&mut buf, &dirs, &files).unwrap();
        assert_eq!(&buf[..16], SCL_SIGNATURE);

        let (mut d2, mut f2) = (DirList::new(), FileList::new());
        load_copy_list(&mut buf.as_slice(), &mut d2, &mut f2).unwrap();
        assert_eq!(d2.len(), 2);
        assert_eq!(d2.items[1].parent_dir, Some(0));
        assert_eq!(f2.len(), 2);
        assert_eq!(f2.items[0].directory, 1);
        assert_eq!(f2.items[1].directory, 0);
        assert_eq!(f2.items[0].src_name, "ñandú.txt");
        assert_eq!(f2.items[1].src_size, 9_000_000_000);
        assert_eq!(f2.total_size, 123 + 9_000_000_000);
    }

    #[test]
    fn bad_signature() {
        let data = b"NOT A COPYLIST!!....".to_vec();
        let (mut d, mut f) = (DirList::new(), FileList::new());
        assert!(load_copy_list(&mut data.as_slice(), &mut d, &mut f).is_err());
    }
}
