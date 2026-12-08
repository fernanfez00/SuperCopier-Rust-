//! Captura Ctrl+V en el Explorador para copiar con SuperCopier2.
use super::hidden;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};

fn flag() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("APPDATA")?).join("SuperCopier2").join("capture.on"))
}

pub fn is_on() -> bool {
    flag().map_or(false, |f| f.exists())
}

/// Registra la extensión de arrastrar y soltar (solo para el usuario actual).
fn drop_handler(on: bool) -> std::io::Result<()> {
    const ID: &str = "{7B1E5C2A-9D34-4F6B-A8C1-2E5D90B47F13}";
    let dll = std::env::current_exe()?.with_file_name("sc2drop.dll");
    let class = format!(r"HKCU\Software\Classes\CLSID\{ID}");
    let handlers = ["Directory", "Drive"]
        .map(|k| format!(r"HKCU\Software\Classes\{k}\shellex\DragDropHandlers\SuperCopier2"));
    if !on {
        for key in handlers.iter().chain([&class]) {
            hidden("reg").args(["delete", key.as_str(), "/f"]).status()?;
        }
        return Ok(());
    }
    if !dll.exists() {
        return Err(std::io::Error::new(std::io::ErrorKind::NotFound, "Falta sc2drop.dll junto al programa"));
    }
    let server = format!(r"{class}\InprocServer32");
    let path = dll.to_string_lossy().into_owned();
    hidden("reg").args(["add", server.as_str(), "/ve", "/d", path.as_str(), "/f"]).status()?;
    hidden("reg").args(["add", server.as_str(), "/v", "ThreadingModel", "/d", "Apartment", "/f"]).status()?;
    for key in &handlers {
        hidden("reg").args(["add", key.as_str(), "/ve", "/d", ID, "/f"]).status()?;
    }
    Ok(())
}

pub fn set(on: bool) -> std::io::Result<()> {
    let file = flag().ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "sin APPDATA"))?;
    let exe = std::env::current_exe()?;
    let key = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
    if on {
        if let Some(dir) = file.parent() { std::fs::create_dir_all(dir)?; }
        std::fs::write(&file, "1")?;
        let command = format!("\"{}\" --listen", exe.display());
        hidden("reg").args(["add", key, "/v", "SuperCopier2", "/d", command.as_str(), "/f"]).status()?;
        hidden(&exe.to_string_lossy()).arg("--listen").spawn()?;
        let menu = r"HKCU\Software\Classes\Directory\Background\shell\SuperCopier2Paste";
        hidden("reg").args(["add", menu, "/ve", "/d", "Pegar con SuperCopier2", "/f"]).status()?;
        let sub = format!(r"{menu}\command");
        let here = format!("\"{}\" --pastehere \"%V\"", exe.display());
        hidden("reg").args(["add", sub.as_str(), "/ve", "/d", here.as_str(), "/f"]).status()?;
    } else {
        if file.exists() { std::fs::remove_file(&file)?; }
        hidden("reg").args(["delete", key, "/v", "SuperCopier2", "/f"]).status()?;
        hidden("reg").args(["delete", r"HKCU\Software\Classes\Directory\Background\shell\SuperCopier2Paste", "/f"]).status()?;
    }
    drop_handler(on)
}

/// Registro para diagnosticar: %APPDATA%\SuperCopier2\capture.log
fn log(text: &str) {
    if let Some(file) = flag().map(|f| f.with_file_name("capture.log")) {
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(file) {
            let _ = std::io::Write::write_all(&mut f, format!("{text}\r\n").as_bytes());
        }
    }
}

static BUSY: AtomicBool = AtomicBool::new(false);

const SCRIPT: &str = r"
[Console]::OutputEncoding=[Text.Encoding]::UTF8
Add-Type -AssemblyName System.Windows.Forms
$files=[Windows.Forms.Clipboard]::GetFileDropList()
$effect=[Windows.Forms.Clipboard]::GetData('Preferred DropEffect')
$move=0; if($effect){ if($effect.ReadByte() -band 2){$move=1} }
if($env:SC2_DEST){ $dest=$env:SC2_DEST } elseif($env:SC2_DESKTOP -eq '1'){ $dest=[Environment]::GetFolderPath('Desktop') } else {
  $paths=@((New-Object -ComObject Shell.Application).Windows() | Where-Object {$_.HWND -eq [int64]$env:SC2_HWND} | ForEach-Object {$_.Document.Folder.Self.Path} | Select-Object -Unique)
  # Con varias pestañas no se adivina: el usuario elige el destino.
  $dest=''; if($paths.Count -eq 1 -and (Test-Path -LiteralPath $paths[0] -PathType Container)){$dest=$paths[0]}
}
$dest; $move; $files
";

fn paste(window: isize, desktop: bool, dest: &str) -> std::io::Result<()> {
    let out = hidden("powershell")
        .args(["-NoProfile", "-STA", "-Command", SCRIPT])
        .env("SC2_DEST", dest)
        .env("SC2_HWND", window.to_string())
        .env("SC2_DESKTOP", if desktop { "1" } else { "0" })
        .output()?;
    if !out.status.success() || out.stdout.is_empty() {
        let detail = format!("No se pudo leer el portapapeles: {}", String::from_utf8_lossy(&out.stderr));
        log(&detail);
        return Err(std::io::Error::new(std::io::ErrorKind::Other, detail));
    }
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let dir = super::multi::inbox().ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "sin APPDATA"))?;
    std::fs::create_dir_all(&dir)?;
    let temp = dir.join(format!("{stamp}.tmp"));
    std::fs::write(&temp, out.stdout)?;
    std::fs::rename(&temp, temp.with_extension("txt"))?;
    if !super::multi::app_running() {
        std::process::Command::new(std::env::current_exe()?).spawn()?;
    }
    log("pegado enviado");
    Ok(())
}

/// Entrada del menú "Pegar con SuperCopier2" (no depende del gancho).
pub fn paste_here(dest: &str) {
    if let Err(e) = paste(0, false, dest) {
        rfd::MessageDialog::new().set_title("SuperCopier2").set_description(e.to_string()).show();
    }
}

#[cfg(windows)]
pub fn listen() {
    #[repr(C)]
    struct Key { vk: u32, scan: u32, flags: u32, time: u32, extra: usize }
    #[repr(C)]
    struct Msg { hwnd: isize, message: u32, wparam: usize, lparam: isize, time: u32, x: i32, y: i32, private: u32 }
    type Hook = unsafe extern "system" fn(i32, usize, isize) -> isize;
    #[link(name = "user32")]
    extern "system" {
        fn SetWindowsHookExW(id: i32, hook: Hook, module: isize, thread: u32) -> isize;
        fn CallNextHookEx(hook: isize, code: i32, w: usize, l: isize) -> isize;
        fn GetMessageW(msg: *mut Msg, window: isize, min: u32, max: u32) -> i32;
        fn GetForegroundWindow() -> isize;
        fn GetClassNameW(window: isize, name: *mut u16, max: i32) -> i32;
        fn GetAsyncKeyState(key: i32) -> i16;
        fn IsClipboardFormatAvailable(format: u32) -> i32;
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetModuleHandleW(name: *const u16) -> isize;
        fn CreateMutexW(security: *const u8, owner: i32, name: *const u16) -> isize;
        fn GetLastError() -> u32;
    }

    unsafe extern "system" fn hook(code: i32, w: usize, l: isize) -> isize {
        // WM_KEYDOWN de la V con Ctrl (sin Alt ni Mayús) y archivos en el portapapeles.
        if code >= 0 && w == 0x100 && (*(l as *const Key)).vk == 0x56
            && GetAsyncKeyState(0x11) < 0 && GetAsyncKeyState(0x12) >= 0 && GetAsyncKeyState(0x10) >= 0
            && IsClipboardFormatAvailable(15) != 0 && is_on()
        {
            let window = GetForegroundWindow();
            let mut name = [0u16; 64];
            let len = GetClassNameW(window, name.as_mut_ptr(), 64).max(0) as usize;
            let class = String::from_utf16_lossy(&name[..len]);
            let desktop = class == "Progman" || class == "WorkerW";
            log(&format!("Ctrl+V en ventana {class}"));
            if desktop || class == "CabinetWClass" {
                if !BUSY.swap(true, SeqCst) {
                    std::thread::spawn(move || {
                        if let Err(e) = paste(window, desktop, "") {
                            rfd::MessageDialog::new().set_title("SuperCopier2").set_description(e.to_string()).show();
                        }
                        BUSY.store(false, SeqCst);
                    });
                }
                return 1;
            }
        }
        CallNextHookEx(0, code, w, l)
    }

    let name: Vec<u16> = "SuperCopier2Capture\0".encode_utf16().collect();
    // SAFETY: llamadas Win32 con punteros válidos; el bucle de mensajes mantiene el gancho.
    unsafe {
        CreateMutexW(std::ptr::null(), 0, name.as_ptr());
        if GetLastError() == 183 { return; } // ya hay un capturador
        if SetWindowsHookExW(13, hook, GetModuleHandleW(std::ptr::null()), 0) == 0 { log("no se pudo instalar el gancho"); return; }
        log("capturador iniciado");
        std::thread::spawn(|| loop {
            std::thread::sleep(std::time::Duration::from_secs(1));
            if !is_on() { std::process::exit(0); }
        });
        let mut msg: Msg = std::mem::zeroed();
        while GetMessageW(&mut msg, 0, 0, 0) > 0 {}
    }
}

#[cfg(not(windows))]
pub fn listen() {}
