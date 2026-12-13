//! Operaciones de sistema de ficheros (equivalente a las partes de `SCWin32.pas`,
//! `SCCommon.pas` y `SCFileList.pas` que tocan el SO).
//!
//! La parte portable usa solo `std`. Lo específico de Windows (atributos,
//! seguridad NTFS, espacio libre, privilegios, prioridad) usa `windows-sys`
//! detrás de `cfg(windows)`; en otras plataformas hay versiones neutras para
//! poder ejecutar las pruebas en Linux/macOS.

use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

/// Fecha de modificación con resolución de 2 s (la de `FileAge` de Delphi,
/// que devuelve hora DOS). `None` si el fichero no existe.
pub fn file_age(path: &Path) -> Option<i64> {
    let m = fs::metadata(path).ok()?;
    let t = m.modified().ok()?;
    let secs = match t.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_secs() as i64,
        Err(e) => -(e.duration().as_secs() as i64),
    };
    Some(secs.div_euclid(2))
}

/// Tamaño de un fichero por nombre; 0 si no se puede leer (`GetFileSizeByName`).
pub fn file_size_by_name(path: &Path) -> i64 {
    fs::metadata(path).map(|m| m.len() as i64).unwrap_or(0)
}

/// ¿Existe algo (fichero) con ese nombre?
pub fn exists(path: &Path) -> bool {
    fs::metadata(path).is_ok()
}

/// Quita los atributos del destino (p. ej. solo lectura) para poder escribirlo.
pub fn clear_attributes(path: &Path) -> io::Result<()> {
    imp::clear_attributes(path)
}

/// Copia atributos de `src` a `dst`.
pub fn copy_attributes(src: &Path, dst: &Path) -> io::Result<()> {
    imp::copy_attributes(src, dst)
}

/// Copia la seguridad NTFS (propietario, grupo, DACL) de `src` a `dst`.
/// En plataformas que no son Windows no hace nada.
pub fn copy_security(src: &Path, dst: &Path) -> io::Result<()> {
    imp::copy_security(src, dst)
}

/// Espacio libre y total (en bytes) del volumen que contiene `path`.
/// `None` si no se puede consultar (en cuyo caso se omite la comprobación).
pub fn disk_free_space(path: &Path) -> Option<(i64, i64)> {
    imp::disk_free_space(path)
}

/// Nombre del volumen que contiene `path` (raíz o punto de montaje).
pub fn volume_name(path: &Path) -> String {
    imp::volume_name(path)
}

/// Nombre legible de la unidad que contiene `path`: «YUNI 2 (G:)», «Disco local (C:)» o, si no tiene
/// etiqueta, «G:». Para rutas de red devuelve `\\\\servidor\\recurso`. Puede tardar en unidades lentas
/// o de red: no llamarlo desde el hilo de la interfaz.
pub fn drive_display_name(path: &Path) -> String {
    imp::drive_display_name(path)
}

/// Borra un fichero quitando antes el atributo de solo lectura.
pub fn delete_file(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) => {
            // Reintento quitando solo-lectura (SetFileAttributes NORMAL + DeleteFile)
            if clear_attributes(path).is_ok() {
                fs::remove_file(path)
            } else {
                Err(e)
            }
        }
    }
}

/// Borra un directorio vacío quitando antes sus atributos.
pub fn remove_dir(path: &Path) -> io::Result<()> {
    let _ = clear_attributes(path);
    fs::remove_dir(path)
}

/// Copia la fecha de modificación de un directorio a otro.
pub fn copy_dir_times(src: &Path, dst: &Path) -> io::Result<()> {
    let t = fs::metadata(src)?.modified()?;
    let f = open_dir_for_times(dst)?;
    f.set_modified(t)
}

#[cfg(windows)]
fn open_dir_for_times(path: &Path) -> io::Result<fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    // FILE_FLAG_BACKUP_SEMANTICS: necesario para abrir directorios
    fs::OpenOptions::new()
        .write(true)
        .custom_flags(0x0200_0000)
        .open(path)
}

#[cfg(not(windows))]
fn open_dir_for_times(path: &Path) -> io::Result<fs::File> {
    // En Unix abrir un directorio de solo lectura basta para set_modified.
    fs::File::open(path)
}

/// Nombre de fichero (último componente) como `String`.
pub fn file_name_string(path: &Path) -> String {
    path.file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Directorio padre ("ruta" del fichero, `WideExtractFilePath`).
pub fn parent_dir(path: &Path) -> PathBuf {
    path.parent().map(Path::to_path_buf).unwrap_or_default()
}

/// Prioridad del proceso (`SetProcessPriority`). `class` es una constante
/// `*_PRIORITY_CLASS` de Windows; se ignora en otras plataformas.
pub fn set_process_priority(class: u32) -> io::Result<()> {
    imp::set_process_priority(class)
}

/// Activa un privilegio en el token del proceso (`ProcessSetPrivilege`), p. ej.
/// `"SeSecurityPrivilege"` para poder copiar las SACL.
pub fn enable_privilege(name: &str) -> io::Result<()> {
    imp::enable_privilege(name)
}

/// ¿El volumen que contiene `path` es una unidad USB o extraíble?
///
/// En Windows se considera USB si el sistema la marca como extraíble o si el bus del dispositivo
/// es USB (así se reconocen también los discos duros y SSD externos, que Windows declara como
/// "fijos"). En otras plataformas devuelve siempre `false`.
pub fn is_usb_volume(path: &Path) -> bool {
    imp::is_usb_volume(path)
}

/// Abre un fichero de origen para lectura. Con `sequential` se avisa al sistema de que se leerá
/// de principio a fin (`FILE_FLAG_SEQUENTIAL_SCAN` en Windows): mejor lectura adelantada.
pub fn open_source(path: &Path, sequential: bool) -> io::Result<File> {
    let mut o = OpenOptions::new();
    o.read(true);
    imp::source_flags(&mut o, sequential);
    o.open(path)
}

/// Abre (o crea) un fichero de destino para escribir. Con `resume` no se trunca. Con `direct` se
/// pide E/S sin caché y con escritura directa al medio (`FILE_FLAG_NO_BUFFERING |
/// FILE_FLAG_WRITE_THROUGH` en Windows): quien use esto debe escribir con memoria, posiciones y
/// longitudes alineadas (véase [`crate::usb::IO_ALIGN`]). En otras plataformas `direct` no cambia
/// nada.
pub fn open_dest(path: &Path, resume: bool, direct: bool) -> io::Result<File> {
    let mut o = OpenOptions::new();
    o.write(true).create(true).truncate(!resume);
    if direct {
        imp::direct_flags(&mut o);
    }
    o.open(path)
}

// ---------------------------------------------------------------------------
// Windows
// ---------------------------------------------------------------------------
#[cfg(windows)]
mod imp {
    use std::ffi::OsStr;
    use std::fs::OpenOptions;
    use std::io;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::fs::OpenOptionsExt;
    use std::path::Path;
    use std::ptr::{null, null_mut};

    use windows_sys::Win32::Foundation::{
        CloseHandle, GetLastError, LocalFree, ERROR_SUCCESS, HANDLE, LUID,
    };
    use windows_sys::Win32::Security::Authorization::{
        GetNamedSecurityInfoW, SetNamedSecurityInfoW, SE_FILE_OBJECT,
    };
    use windows_sys::Win32::Security::{
        AdjustTokenPrivileges, LookupPrivilegeValueW, DACL_SECURITY_INFORMATION,
        GROUP_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR,
        SACL_SECURITY_INFORMATION, SE_PRIVILEGE_ENABLED, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        BusTypeUsb, CreateFileW, GetDiskFreeSpaceExW, GetDriveTypeW, GetFileAttributesW,
        GetVolumeInformationW, GetVolumePathNameW, SetFileAttributesW, FILE_ATTRIBUTE_NORMAL,
        FILE_FLAG_NO_BUFFERING, FILE_FLAG_SEQUENTIAL_SCAN, FILE_FLAG_WRITE_THROUGH,
        FILE_SHARE_READ, FILE_SHARE_WRITE, INVALID_FILE_ATTRIBUTES, OPEN_EXISTING,
    };
    use windows_sys::Win32::System::Ioctl::{
        PropertyStandardQuery, StorageDeviceProperty, IOCTL_STORAGE_QUERY_PROPERTY,
        STORAGE_DEVICE_DESCRIPTOR, STORAGE_PROPERTY_QUERY,
    };
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, OpenProcessToken, SetPriorityClass,
    };
    use windows_sys::Win32::System::IO::DeviceIoControl;

    const DRIVE_REMOVABLE: u32 = 2;
    const DRIVE_FIXED: u32 = 3;

    fn wide(p: &Path) -> Vec<u16> {
        p.as_os_str().encode_wide().chain(Some(0)).collect()
    }

    fn wide_str(s: &str) -> Vec<u16> {
        OsStr::new(s).encode_wide().chain(Some(0)).collect()
    }

    fn last_err() -> io::Error {
        io::Error::last_os_error()
    }

    pub fn clear_attributes(path: &Path) -> io::Result<()> {
        let w = wide(path);
        // SAFETY: `w` es una cadena UTF-16 terminada en NUL que vive durante la llamada.
        let ok = unsafe { SetFileAttributesW(w.as_ptr(), FILE_ATTRIBUTE_NORMAL) };
        if ok == 0 {
            Err(last_err())
        } else {
            Ok(())
        }
    }

    pub fn copy_attributes(src: &Path, dst: &Path) -> io::Result<()> {
        let s = wide(src);
        let d = wide(dst);
        // SAFETY: punteros a cadenas UTF-16 terminadas en NUL válidas durante la llamada.
        unsafe {
            let attr = GetFileAttributesW(s.as_ptr());
            if attr == INVALID_FILE_ATTRIBUTES {
                return Err(last_err());
            }
            if SetFileAttributesW(d.as_ptr(), attr) == 0 {
                return Err(last_err());
            }
        }
        Ok(())
    }

    pub fn copy_security(src: &Path, dst: &Path) -> io::Result<()> {
        let s = wide(src);
        let d = wide(dst);
        let mut owner = null_mut();
        let mut group = null_mut();
        let mut dacl = null_mut();
        let mut sacl = null_mut();
        let mut sd: PSECURITY_DESCRIPTOR = null_mut();
        // SAFETY: todos los punteros de salida son locales; `sd` se libera con LocalFree.
        unsafe {
            // Primero con SACL (requiere SeSecurityPrivilege); si falla, sin ella.
            let mut info = OWNER_SECURITY_INFORMATION
                | GROUP_SECURITY_INFORMATION
                | DACL_SECURITY_INFORMATION
                | SACL_SECURITY_INFORMATION;
            let mut rc = GetNamedSecurityInfoW(
                s.as_ptr(),
                SE_FILE_OBJECT,
                info,
                &mut owner,
                &mut group,
                &mut dacl,
                &mut sacl,
                &mut sd,
            );
            if rc != ERROR_SUCCESS {
                info &= !SACL_SECURITY_INFORMATION;
                sacl = null_mut();
                rc = GetNamedSecurityInfoW(
                    s.as_ptr(),
                    SE_FILE_OBJECT,
                    info,
                    &mut owner,
                    &mut group,
                    &mut dacl,
                    &mut null_mut(),
                    &mut sd,
                );
            }
            if rc != ERROR_SUCCESS {
                return Err(io::Error::from_raw_os_error(rc as i32));
            }
            let mut rc2 = SetNamedSecurityInfoW(
                d.as_ptr() as *mut u16,
                SE_FILE_OBJECT,
                info,
                owner,
                group,
                dacl,
                sacl,
            );
            if rc2 != ERROR_SUCCESS {
                // Reintento sin propietario/grupo (requieren privilegios especiales)
                let info2 = info & !(OWNER_SECURITY_INFORMATION | GROUP_SECURITY_INFORMATION);
                rc2 = SetNamedSecurityInfoW(
                    d.as_ptr() as *mut u16,
                    SE_FILE_OBJECT,
                    info2,
                    null_mut(),
                    null_mut(),
                    dacl,
                    sacl,
                );
            }
            LocalFree(sd as _);
            if rc2 != ERROR_SUCCESS {
                return Err(io::Error::from_raw_os_error(rc2 as i32));
            }
        }
        Ok(())
    }

    pub fn disk_free_space(path: &Path) -> Option<(i64, i64)> {
        let w = wide(path);
        let (mut free, mut total, mut total_free) = (0u64, 0u64, 0u64);
        // SAFETY: punteros de salida locales y cadena NUL-terminada.
        let ok = unsafe { GetDiskFreeSpaceExW(w.as_ptr(), &mut free, &mut total, &mut total_free) };
        if ok == 0 {
            None
        } else {
            Some((free as i64, total as i64))
        }
    }

    pub fn volume_name(path: &Path) -> String {
        let w = wide(path);
        let mut buf = vec![0u16; 1024];
        // SAFETY: `buf` tiene capacidad indicada; `w` es NUL-terminada.
        let ok = unsafe { GetVolumePathNameW(w.as_ptr(), buf.as_mut_ptr(), buf.len() as u32) };
        if ok == 0 {
            return path
                .components()
                .next()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .unwrap_or_default();
        }
        let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        String::from_utf16_lossy(&buf[..n])
    }

    pub fn source_flags(o: &mut OpenOptions, sequential: bool) {
        if sequential {
            o.custom_flags(FILE_FLAG_SEQUENTIAL_SCAN);
        }
    }

    pub fn direct_flags(o: &mut OpenOptions) {
        o.custom_flags(FILE_FLAG_NO_BUFFERING | FILE_FLAG_WRITE_THROUGH);
    }

    /// Bus del dispositivo de la unidad `X:` (`STORAGE_BUS_TYPE`), si se puede consultar.
    fn bus_is_usb(letter: char) -> bool {
        let dev = wide_str(&format!("\\\\.\\{letter}:"));
        // SAFETY: `dev` es una cadena UTF-16 terminada en NUL; con acceso 0 solo se consultan
        // propiedades del dispositivo (no hacen falta permisos de administrador).
        let h = unsafe {
            CreateFileW(
                dev.as_ptr(),
                0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                null(),
                OPEN_EXISTING,
                0,
                null_mut(),
            )
        };
        if h.is_null() || h as isize == -1 {
            return false;
        }
        let query = STORAGE_PROPERTY_QUERY {
            PropertyId: StorageDeviceProperty,
            QueryType: PropertyStandardQuery,
            AdditionalParameters: [0],
        };
        // Búfer alineado a 8 bytes para poder leer el STORAGE_DEVICE_DESCRIPTOR.
        let mut out = [0u64; 128];
        let mut returned = 0u32;
        // SAFETY: `query` y `out` viven durante la llamada y las longitudes indicadas son las de
        // cada búfer; `h` es un manejador válido que se cierra justo después.
        let ok = unsafe {
            DeviceIoControl(
                h,
                IOCTL_STORAGE_QUERY_PROPERTY,
                &query as *const _ as *const _,
                std::mem::size_of::<STORAGE_PROPERTY_QUERY>() as u32,
                out.as_mut_ptr() as *mut _,
                std::mem::size_of_val(&out) as u32,
                &mut returned,
                null_mut(),
            )
        };
        // SAFETY: `h` es el manejador abierto arriba.
        unsafe { CloseHandle(h) };
        if ok == 0 || (returned as usize) < std::mem::size_of::<STORAGE_DEVICE_DESCRIPTOR>() {
            return false;
        }
        // SAFETY: el sistema escribió un STORAGE_DEVICE_DESCRIPTOR completo (se comprobó
        // `returned`) y `out` está alineado a 8 bytes.
        let desc = unsafe { &*(out.as_ptr() as *const STORAGE_DEVICE_DESCRIPTOR) };
        desc.BusType == BusTypeUsb
    }

    pub fn is_usb_volume(path: &Path) -> bool {
        let root = volume_name(path);
        let w = wide_str(&root);
        // SAFETY: cadena UTF-16 terminada en NUL válida durante la llamada.
        let kind = unsafe { GetDriveTypeW(w.as_ptr()) };
        if kind == DRIVE_REMOVABLE {
            return true;
        }
        if kind != DRIVE_FIXED {
            return false; // red, CD, disco RAM, desconocido
        }
        let mut chars = root.chars();
        match (chars.next(), chars.next()) {
            (Some(l), Some(':')) if l.is_ascii_alphabetic() => bus_is_usb(l.to_ascii_uppercase()),
            _ => false,
        }
    }

    /// «ETIQUETA (G:)» / «G:» / `\\servidor\recurso`.
    pub fn drive_display_name(path: &Path) -> String {
        let root = volume_name(path); // p. ej. `G:\` o `\\servidor\recurso\`
        let trimmed = root.trim_end_matches('\\').to_string();
        let mut label = vec![0u16; 261];
        let w = wide(Path::new(&root));
        // SAFETY: cadena NUL-terminada y búferes propios con su longitud.
        let ok = unsafe {
            GetVolumeInformationW(
                w.as_ptr(),
                label.as_mut_ptr(),
                label.len() as u32,
                null_mut(),
                null_mut(),
                null_mut(),
                null_mut(),
                0,
            )
        };
        let name = if ok != 0 {
            let n = label.iter().position(|&c| c == 0).unwrap_or(label.len());
            String::from_utf16_lossy(&label[..n])
        } else {
            String::new()
        };
        if trimmed.starts_with("\\\\") {
            return trimmed; // recurso de red
        }
        if name.trim().is_empty() {
            trimmed
        } else {
            format!("{} ({})", name.trim(), trimmed)
        }
    }

    pub fn set_process_priority(class: u32) -> io::Result<()> {
        // SAFETY: GetCurrentProcess devuelve un pseudo-handle siempre válido.
        let ok = unsafe { SetPriorityClass(GetCurrentProcess(), class) };
        if ok == 0 {
            Err(last_err())
        } else {
            Ok(())
        }
    }

    pub fn enable_privilege(name: &str) -> io::Result<()> {
        let n = wide_str(name);
        // SAFETY: estructuras locales inicializadas; el token se cierra siempre.
        unsafe {
            let mut token: HANDLE = null_mut();
            if OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES, &mut token) == 0 {
                return Err(last_err());
            }
            let mut luid = LUID {
                LowPart: 0,
                HighPart: 0,
            };
            if LookupPrivilegeValueW(null(), n.as_ptr(), &mut luid) == 0 {
                let e = last_err();
                CloseHandle(token);
                return Err(e);
            }
            let mut tp: TOKEN_PRIVILEGES = std::mem::zeroed();
            tp.PrivilegeCount = 1;
            tp.Privileges[0].Luid = luid;
            tp.Privileges[0].Attributes = SE_PRIVILEGE_ENABLED;
            let ok = AdjustTokenPrivileges(token, 0, &tp, 0, null_mut(), null_mut());
            let err = GetLastError();
            CloseHandle(token);
            if ok == 0 {
                return Err(io::Error::from_raw_os_error(err as i32));
            }
            // AdjustTokenPrivileges "tiene éxito" aunque no asigne todos (ERROR_NOT_ALL_ASSIGNED = 1300)
            if err != 0 {
                return Err(io::Error::from_raw_os_error(err as i32));
            }
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Resto de plataformas (solo para desarrollo y pruebas)
// ---------------------------------------------------------------------------
#[cfg(not(windows))]
mod imp {
    use std::fs::{self, OpenOptions};
    use std::io;
    use std::path::Path;

    pub fn source_flags(_o: &mut OpenOptions, _sequential: bool) {}

    pub fn direct_flags(_o: &mut OpenOptions) {}

    pub fn is_usb_volume(_path: &Path) -> bool {
        false
    }

    pub fn clear_attributes(path: &Path) -> io::Result<()> {
        let meta = fs::metadata(path)?;
        let mut perm = meta.permissions();
        if perm.readonly() {
            #[allow(clippy::permissions_set_readonly_false)]
            perm.set_readonly(false);
            fs::set_permissions(path, perm)?;
        }
        Ok(())
    }

    pub fn copy_attributes(src: &Path, dst: &Path) -> io::Result<()> {
        let perm = fs::metadata(src)?.permissions();
        fs::set_permissions(dst, perm)
    }

    pub fn copy_security(_src: &Path, _dst: &Path) -> io::Result<()> {
        Ok(())
    }

    pub fn disk_free_space(_path: &Path) -> Option<(i64, i64)> {
        None
    }

    pub fn volume_name(path: &Path) -> String {
        path.ancestors()
            .last()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    pub fn drive_display_name(path: &Path) -> String {
        // Solo para vistas previas de la interfaz fuera de Windows: usa el nombre de la carpeta de
        // destino como si fuera la etiqueta de la unidad.
        if std::env::var_os("SC2_FAKE_DRIVE").is_some() {
            if let Some(n) = path.file_name() {
                return n.to_string_lossy().into_owned();
            }
        }
        volume_name(path)
    }

    pub fn set_process_priority(_class: u32) -> io::Result<()> {
        Ok(())
    }

    pub fn enable_privilege(_name: &str) -> io::Result<()> {
        Ok(())
    }
}
