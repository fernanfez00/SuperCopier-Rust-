//! Integración con Windows: menú contextual del Explorador, portapapeles de archivos,
//! inicio con Windows e idioma del sistema. En otras plataformas son funciones inertes
//! (solo para poder desarrollar y probar la interfaz).

#[cfg(windows)]
pub use win::*;

#[cfg(not(windows))]
pub use other::*;

#[cfg(not(windows))]
mod other {
    use std::io;
    use std::path::PathBuf;

    use crate::i18n::Lang;

    pub fn is_installed() -> bool {
        false
    }
    pub fn install(_lang: Lang) -> io::Result<()> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "solo Windows"))
    }
    pub fn uninstall() -> io::Result<()> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "solo Windows"))
    }
    pub fn intercept_installed() -> bool {
        false
    }
    pub fn install_intercept(_all_users: bool) -> io::Result<()> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "solo Windows"))
    }
    pub fn uninstall_intercept() -> io::Result<()> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "solo Windows"))
    }
    pub fn autostart_get() -> bool {
        false
    }
    pub fn autostart_set(_on: bool) -> io::Result<()> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "solo Windows"))
    }
    /// Archivos del portapapeles del sistema y si es "cortar".
    pub fn clipboard_files() -> Option<(Vec<PathBuf>, bool)> {
        None
    }
    pub fn pick_files() -> Vec<PathBuf> {
        Vec::new()
    }
    pub fn pick_folder() -> Option<PathBuf> {
        None
    }
    pub fn save_file(_name: &str) -> Option<PathBuf> {
        None
    }
}

#[cfg(windows)]
mod win {
    use std::ffi::OsString;
    use std::io;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::path::PathBuf;
    use std::ptr::null_mut;

    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
    use winreg::RegKey;

    use windows_sys::Win32::Globalization::GetUserDefaultLocaleName;
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
        RegisterClipboardFormatW,
    };
    use windows_sys::Win32::System::Memory::{GlobalLock, GlobalUnlock};
    use windows_sys::Win32::UI::Shell::{DragQueryFileW, HDROP};

    use crate::i18n::{Lang, K};

    const CLASSES: &str = "Software\\Classes";
    const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
    const RUN_VALUE: &str = "SuperCopier2";
    const CF_HDROP: u32 = 15;

    fn exe() -> PathBuf {
        std::env::current_exe().unwrap_or_else(|_| PathBuf::from("supercopier-gui.exe"))
    }

    /// (clave de clase, verbo, texto, argumentos)
    fn verbs(lang: Lang) -> Vec<(&'static str, &'static str, String, &'static str)> {
        let copy = K::ShellCopy.tr(lang).to_string();
        let cut = K::ShellCut.tr(lang).to_string();
        let paste = K::ShellPaste.tr(lang).to_string();
        vec![
            ("*", "SuperCopier.Copy", copy.clone(), "--stage copy \"%1\""),
            ("*", "SuperCopier.Cut", cut.clone(), "--stage move \"%1\""),
            ("Directory", "SuperCopier.Copy", copy, "--stage copy \"%1\""),
            ("Directory", "SuperCopier.Cut", cut, "--stage move \"%1\""),
            (
                "Directory",
                "SuperCopier.Paste",
                paste.clone(),
                "--paste \"%1\"",
            ),
            (
                "Directory\\Background",
                "SuperCopier.Paste",
                paste.clone(),
                "--paste \"%V\"",
            ),
            ("Drive", "SuperCopier.Paste", paste, "--paste \"%1\""),
        ]
    }

    pub fn is_installed() -> bool {
        RegKey::predef(HKEY_CURRENT_USER)
            .open_subkey(format!(
                "{CLASSES}\\Directory\\Background\\shell\\SuperCopier.Paste"
            ))
            .is_ok()
    }

    /// Registra las entradas del menú contextual para el usuario actual (sin administrador).
    pub fn install(lang: Lang) -> io::Result<()> {
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let exe = exe();
        let exe_s = exe.to_string_lossy();
        for (class, verb, text, args) in verbs(lang) {
            let (key, _) = hkcu.create_subkey(format!("{CLASSES}\\{class}\\shell\\{verb}"))?;
            key.set_value("", &text)?;
            key.set_value("Icon", &format!("\"{exe_s}\",0"))?;
            let (cmd, _) = key.create_subkey("command")?;
            cmd.set_value("", &format!("\"{exe_s}\" {args}"))?;
        }
        Ok(())
    }

    pub fn uninstall() -> io::Result<()> {
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        for (class, verb, _, _) in verbs(Lang::En) {
            match hkcu.delete_subkey_all(format!("{CLASSES}\\{class}\\shell\\{verb}")) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    // ------------------------------------------------------------------ interceptación

    /// CLSID de la extensión de shell (debe coincidir con `shellext/src/com.rs`).
    const SHELLEXT_CLSID: &str = "{4F6E2C1A-8B37-4D52-9E0A-5C7D1B3A6E90}";
    const SHELLEXT_DLL: &str = "supercopier_shellext.dll";
    const DD_CLASSES: [&str; 3] = ["Directory", "Drive", "Folder"];

    fn dll_path() -> io::Result<PathBuf> {
        let p = exe().with_file_name(SHELLEXT_DLL);
        if p.is_file() {
            Ok(p)
        } else {
            Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("no se encuentra {SHELLEXT_DLL} junto al programa"),
            ))
        }
    }

    /// ¿Está registrada la extensión (para este usuario o para todos)?
    pub fn intercept_installed() -> bool {
        let key = format!("{CLASSES}\\CLSID\\{SHELLEXT_CLSID}\\InprocServer32");
        RegKey::predef(HKEY_CURRENT_USER).open_subkey(&key).is_ok()
            || RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey(&key).is_ok()
    }

    /// Registra la extensión de shell que intercepta copiar/mover del Explorador.
    /// Por defecto solo para el usuario actual (sin administrador); `all_users` escribe en HKLM.
    pub fn install_intercept(all_users: bool) -> io::Result<()> {
        let dll = dll_path()?;
        let root = RegKey::predef(if all_users {
            HKEY_LOCAL_MACHINE
        } else {
            HKEY_CURRENT_USER
        });

        let (clsid, _) = root.create_subkey(format!("{CLASSES}\\CLSID\\{SHELLEXT_CLSID}"))?;
        clsid.set_value("", &"SuperCopier2 Shell Extension")?;
        let (inproc, _) = clsid.create_subkey("InprocServer32")?;
        inproc.set_value("", &dll.to_string_lossy().to_string())?;
        inproc.set_value("ThreadingModel", &"Apartment")?;

        for class in DD_CLASSES {
            let (k, _) = root.create_subkey(format!(
                "{CLASSES}\\{class}\\shellex\\DragDropHandlers\\SuperCopier2"
            ))?;
            k.set_value("", &SHELLEXT_CLSID)?;
        }
        if all_users {
            let (k, _) = root.create_subkey(
                "Software\\Microsoft\\Windows\\CurrentVersion\\Shell Extensions\\Approved",
            )?;
            k.set_value(SHELLEXT_CLSID, &"SuperCopier2")?;
        }
        notify_shell();
        Ok(())
    }

    /// Quita el registro (usuario y, si hay permiso, máquina). La DLL puede seguir cargada en el
    /// Explorador hasta que se reinicie; sin registro ya no se vuelve a usar.
    pub fn uninstall_intercept() -> io::Result<()> {
        let mut result = Ok(());
        for (hive, is_user) in [(HKEY_CURRENT_USER, true), (HKEY_LOCAL_MACHINE, false)] {
            let root = RegKey::predef(hive);
            let mut paths = vec![format!("{CLASSES}\\CLSID\\{SHELLEXT_CLSID}")];
            for class in DD_CLASSES {
                paths.push(format!(
                    "{CLASSES}\\{class}\\shellex\\DragDropHandlers\\SuperCopier2"
                ));
            }
            for p in paths {
                match root.delete_subkey_all(&p) {
                    Ok(()) => {}
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                    // sin administrador no se puede tocar HKLM: solo importa si falla lo del usuario
                    Err(e) if is_user => result = Err(e),
                    Err(_) => {}
                }
            }
            if !is_user {
                if let Ok(k) = root.open_subkey_with_flags(
                    "Software\\Microsoft\\Windows\\CurrentVersion\\Shell Extensions\\Approved",
                    winreg::enums::KEY_SET_VALUE,
                ) {
                    let _ = k.delete_value(SHELLEXT_CLSID);
                }
            }
        }
        notify_shell();
        result
    }

    /// Avisa al Explorador de que cambió el registro de asociaciones (`SHCNE_ASSOCCHANGED`).
    fn notify_shell() {
        // SAFETY: llamada sin punteros (ambos nulos con `SHCNF_IDLIST`).
        unsafe {
            windows_sys::Win32::UI::Shell::SHChangeNotify(
                0x0800_0000,
                0,
                std::ptr::null(),
                std::ptr::null(),
            );
        }
    }

    pub fn autostart_get() -> bool {
        RegKey::predef(HKEY_CURRENT_USER)
            .open_subkey(RUN_KEY)
            .and_then(|k| k.get_value::<String, _>(RUN_VALUE))
            .is_ok()
    }

    pub fn autostart_set(on: bool) -> io::Result<()> {
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let (key, _) = hkcu.create_subkey(RUN_KEY)?;
        if on {
            key.set_value(
                RUN_VALUE,
                &format!("\"{}\" --minimized", exe().to_string_lossy()),
            )
        } else {
            match key.delete_value(RUN_VALUE) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            }
        }
    }

    fn wide(s: &str) -> Vec<u16> {
        std::ffi::OsStr::new(s)
            .encode_wide()
            .chain(Some(0))
            .collect()
    }

    /// Archivos copiados/cortados en el Explorador (`CF_HDROP` + `Preferred DropEffect`).
    pub fn clipboard_files() -> Option<(Vec<PathBuf>, bool)> {
        // SAFETY: llamadas Win32 de portapapeles con comprobación de errores; el portapapeles
        // se cierra siempre y la memoria global solo se lee mientras está bloqueada.
        unsafe {
            if IsClipboardFormatAvailable(CF_HDROP) == 0 {
                return None;
            }
            if OpenClipboard(null_mut()) == 0 {
                return None;
            }
            let mut files = Vec::new();
            let mut is_move = false;

            let h = GetClipboardData(CF_HDROP);
            if !h.is_null() {
                let hdrop = h as HDROP;
                let n = DragQueryFileW(hdrop, u32::MAX, null_mut(), 0);
                for i in 0..n {
                    let len = DragQueryFileW(hdrop, i, null_mut(), 0);
                    let mut buf = vec![0u16; len as usize + 1];
                    let got = DragQueryFileW(hdrop, i, buf.as_mut_ptr(), len + 1);
                    files.push(PathBuf::from(OsString::from_wide(&buf[..got as usize])));
                }
            }

            let fmt = RegisterClipboardFormatW(wide("Preferred DropEffect").as_ptr());
            if fmt != 0 && IsClipboardFormatAvailable(fmt) != 0 {
                let he = GetClipboardData(fmt);
                if !he.is_null() {
                    let p = GlobalLock(he) as *const u32;
                    if !p.is_null() {
                        let effect = *p;
                        GlobalUnlock(he);
                        // DROPEFFECT_COPY = 1, DROPEFFECT_MOVE = 2
                        is_move = effect & 2 != 0 && effect & 1 == 0;
                    }
                }
            }
            CloseClipboard();
            if files.is_empty() {
                None
            } else {
                Some((files, is_move))
            }
        }
    }

    pub fn system_locale() -> Option<String> {
        let mut buf = [0u16; 85];
        // SAFETY: el búfer tiene la capacidad indicada (LOCALE_NAME_MAX_LENGTH).
        let n = unsafe { GetUserDefaultLocaleName(buf.as_mut_ptr(), buf.len() as i32) };
        if n <= 1 {
            return None;
        }
        Some(String::from_utf16_lossy(&buf[..n as usize - 1]))
    }

    pub fn pick_files() -> Vec<PathBuf> {
        rfd::FileDialog::new().pick_files().unwrap_or_default()
    }

    pub fn pick_folder() -> Option<PathBuf> {
        rfd::FileDialog::new().pick_folder()
    }

    pub fn save_file(name: &str) -> Option<PathBuf> {
        rfd::FileDialog::new().set_file_name(name).save_file()
    }
}
