//! Objeto COM (`IShellExtInit` + `IContextMenu`) y exportaciones de la DLL.

use std::ffi::c_void;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use supercopier_ipc::{Mode, Msg};
use windows::core::{
    implement, w, IUnknown, Interface, Ref, Result, BOOL, GUID, HRESULT, PCWSTR, PSTR,
};
use windows::Win32::Foundation::{
    CLASS_E_CLASSNOTAVAILABLE, CLASS_E_NOAGGREGATION, E_FAIL, E_INVALIDARG, E_NOTIMPL, E_POINTER,
    HWND, S_FALSE, S_OK,
};
use windows::Win32::Globalization::GetUserDefaultLocaleName;
use windows::Win32::Storage::FileSystem::GetVolumePathNameW;
use windows::Win32::System::Com::{
    IClassFactory, IClassFactory_Impl, IDataObject, DVASPECT_CONTENT, FORMATETC, STGMEDIUM,
    TYMED_HGLOBAL,
};
use windows::Win32::System::DataExchange::RegisterClipboardFormatW;
use windows::Win32::System::Memory::{GlobalLock, GlobalUnlock};
use windows::Win32::System::Ole::{ReleaseStgMedium, CF_HDROP};
use windows::Win32::System::Registry::HKEY;
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    DragQueryFileW, IContextMenu, IContextMenu_Impl, IShellExtInit, IShellExtInit_Impl,
    SHGetPathFromIDListW, CMF_DEFAULTONLY, CMINVOKECOMMANDINFO, HDROP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetMenuDefaultItem, InsertMenuW, MessageBoxW, SetMenuDefaultItem, GET_MENU_DEFAULT_ITEM_FLAGS,
    HMENU, MB_ICONWARNING, MB_OK, MF_BYPOSITION, MF_STRING,
};

use crate::logic;

/// CLSID de la extensión (el mismo que registra `supercopier-gui --install-intercept`).
pub const CLSID_SC2_SHELLEXT: GUID = GUID::from_u128(0x4f6e2c1a_8b37_4d52_9e0a_5c7d1b3a6e90);

static OBJECTS: AtomicUsize = AtomicUsize::new(0);
static LOCKS: AtomicUsize = AtomicUsize::new(0);

/// Ejecuta `f` sin dejar que un *panic* cruce la frontera COM (sería abortar el Explorador).
fn guard<T>(on_panic: T, f: impl FnOnce() -> T) -> T {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or(on_panic)
}

#[derive(Default)]
struct State {
    sources: Vec<PathBuf>,
    dest: PathBuf,
    from_explorer: bool,
    intercept: bool,
}

#[implement(IShellExtInit, IContextMenu)]
struct ShellExt {
    state: Mutex<State>,
}

impl ShellExt {
    fn new() -> ShellExt {
        OBJECTS.fetch_add(1, Ordering::SeqCst);
        ShellExt {
            state: Mutex::new(State::default()),
        }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl Drop for ShellExt {
    fn drop(&mut self) {
        OBJECTS.fetch_sub(1, Ordering::SeqCst);
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn from_wide(buf: &[u16]) -> String {
    let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..n])
}

fn locale() -> String {
    let mut buf = [0u16; 85];
    // SAFETY: búfer local de la longitud máxima documentada para nombres de configuración regional.
    let n = unsafe { GetUserDefaultLocaleName(&mut buf) };
    if n > 1 {
        from_wide(&buf)
    } else {
        String::new()
    }
}

fn volume_of(path: &std::path::Path) -> Option<String> {
    let w = wide(&path.to_string_lossy());
    let mut buf = [0u16; 1024];
    // SAFETY: cadena terminada en NUL y búfer propio.
    unsafe { GetVolumePathNameW(PCWSTR(w.as_ptr()), &mut buf).ok()? };
    Some(from_wide(&buf).to_lowercase())
}

/// ¿Todos los orígenes están en el mismo volumen que el destino? (movimiento = renombrado)
fn same_volume_move(sources: &[PathBuf], dest: &std::path::Path) -> bool {
    let Some(d) = volume_of(dest) else {
        return false;
    };
    !sources.is_empty()
        && sources
            .iter()
            .all(|s| volume_of(s).as_deref() == Some(d.as_str()))
}

/// Lee la lista de archivos (`CF_HDROP`) y si la operación viene del Explorador.
fn read_data_object(dobj: &IDataObject) -> Result<(Vec<PathBuf>, bool)> {
    // ¿Formato que solo usa el Explorador? ("Shell IDList Array")
    // SAFETY: llamadas COM sobre un IDataObject vivo; los búferes son locales.
    let from_explorer = unsafe {
        let shell_idlist = RegisterClipboardFormatW(w!("Shell IDList Array")) as u16;
        let mut found = false;
        if let Ok(en) = dobj.EnumFormatEtc(1 /* DATADIR_GET */) {
            let mut fmt = [FORMATETC::default()];
            while en.Next(&mut fmt, None) == S_OK {
                if fmt[0].cfFormat == shell_idlist {
                    found = true;
                }
            }
        }
        found
    };

    let fmt = FORMATETC {
        cfFormat: CF_HDROP.0,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
    };
    // SAFETY: el medio devuelto se libera siempre con ReleaseStgMedium y la memoria global
    // solo se lee mientras está bloqueada.
    unsafe {
        let mut stg: STGMEDIUM = dobj.GetData(&fmt)?;
        let hglobal = stg.u.hGlobal;
        let locked = GlobalLock(hglobal);
        if locked.is_null() {
            ReleaseStgMedium(&mut stg);
            return Err(E_INVALIDARG.into());
        }
        let hdrop = HDROP(locked);
        let n = DragQueryFileW(hdrop, u32::MAX, None);
        let mut files = Vec::new();
        for i in 0..n {
            let len = DragQueryFileW(hdrop, i, None) as usize;
            if len == 0 {
                continue;
            }
            let mut buf = vec![0u16; len + 1];
            let got = DragQueryFileW(hdrop, i, Some(&mut buf)) as usize;
            if got > 0 {
                files.push(PathBuf::from(String::from_utf16_lossy(&buf[..got])));
            }
        }
        let _ = GlobalUnlock(hglobal);
        ReleaseStgMedium(&mut stg);
        Ok((files, from_explorer))
    }
}

impl IShellExtInit_Impl for ShellExt_Impl {
    fn Initialize(
        &self,
        pidlfolder: *const ITEMIDLIST,
        pdtobj: Ref<IDataObject>,
        _hkeyprogid: HKEY,
    ) -> Result<()> {
        guard(Err(E_FAIL.into()), || {
            // El programa debe estar vivo; si no, nos retiramos y el Explorador sigue a lo suyo.
            let intercept = supercopier_ipc::query_intercept(
                supercopier_ipc::port(),
                &supercopier_ipc::token_path(),
            )
            .map_err(|_| windows::core::Error::from(E_FAIL))?;

            if pidlfolder.is_null() {
                return Err(E_FAIL.into());
            }
            let mut dest = [0u16; 260];
            // SAFETY: `pidlfolder` lo entrega el Explorador y el búfer es propio (MAX_PATH o más).
            let ok = unsafe { SHGetPathFromIDListW(pidlfolder, &mut dest) };
            if !ok.as_bool() {
                return Err(E_FAIL.into());
            }

            let dobj = pdtobj
                .as_ref()
                .ok_or_else(|| windows::core::Error::from(E_INVALIDARG))?;
            let (sources, from_explorer) = read_data_object(dobj)?;
            if sources.is_empty() {
                return Err(E_INVALIDARG.into());
            }

            let mut st = self.state();
            st.sources = sources;
            st.dest = PathBuf::from(from_wide(&dest));
            st.from_explorer = from_explorer;
            st.intercept = intercept;
            Ok(())
        })
    }
}

impl IContextMenu_Impl for ShellExt_Impl {
    fn QueryContextMenu(
        &self,
        hmenu: HMENU,
        indexmenu: u32,
        idcmdfirst: u32,
        _idcmdlast: u32,
        uflags: u32,
    ) -> HRESULT {
        guard(HRESULT(0), || {
            if uflags & CMF_DEFAULTONLY != 0 {
                return HRESULT(0);
            }
            let (copy_txt, move_txt) = logic::menu_texts(&locale());
            let (copy_w, move_w) = (wide(copy_txt), wide(move_txt));

            // SAFETY: `hmenu` es el menú del Explorador; los textos viven hasta después de las llamadas.
            unsafe {
                let mut pos = indexmenu;
                let _ = InsertMenuW(
                    hmenu,
                    pos,
                    MF_STRING | MF_BYPOSITION,
                    idcmdfirst as usize,
                    PCWSTR(copy_w.as_ptr()),
                );
                pos += 1;
                let _ = InsertMenuW(
                    hmenu,
                    pos,
                    MF_STRING | MF_BYPOSITION,
                    (idcmdfirst + 1) as usize,
                    PCWSTR(move_w.as_ptr()),
                );

                let (intercept, from_explorer, same_vol) = {
                    let st = self.state();
                    let same = st.intercept && same_volume_move(&st.sources, &st.dest);
                    (st.intercept, st.from_explorer, same)
                };
                let def = GetMenuDefaultItem(hmenu, 0, GET_MENU_DEFAULT_ITEM_FLAGS(0));
                if let Some(which) = logic::default_choice(def, from_explorer, intercept, same_vol)
                {
                    let _ = SetMenuDefaultItem(hmenu, idcmdfirst + which as u32, 0);
                }
            }
            // Dos entradas añadidas: MAKE_HRESULT(SEVERITY_SUCCESS, FACILITY_NULL, 2)
            HRESULT(2)
        })
    }

    fn InvokeCommand(&self, pici: *const CMINVOKECOMMANDINFO) -> Result<()> {
        guard(Err(E_FAIL.into()), || {
            if pici.is_null() {
                return Err(E_INVALIDARG.into());
            }
            // SAFETY: puntero entregado por el Explorador, válido durante la llamada.
            let verb = unsafe { (*pici).lpVerb.0 as usize };
            if verb >> 16 != 0 {
                return Err(E_INVALIDARG.into()); // verbo por nombre: no es nuestro
            }
            let mode = match verb & 0xFFFF {
                0 => Mode::Copy,
                1 => Mode::Move,
                _ => return Err(E_INVALIDARG.into()),
            };
            let (sources, dest) = {
                let st = self.state();
                (st.sources.clone(), st.dest.clone())
            };
            let msg = Msg::Job {
                mode,
                dest,
                sources,
            };
            if supercopier_ipc::send(
                supercopier_ipc::port(),
                &supercopier_ipc::token_path(),
                &msg,
            )
            .is_err()
            {
                // No se pierde nada (no se copió ni se movió), pero hay que avisar.
                // SAFETY: cadenas literales terminadas en NUL.
                unsafe {
                    MessageBoxW(
                        Some(HWND::default()),
                        w!("SuperCopier2 no responde. No se ha copiado nada.\n\nSuperCopier2 is not responding. Nothing was copied."),
                        w!("SuperCopier2"),
                        MB_OK | MB_ICONWARNING,
                    );
                }
                return Err(E_FAIL.into());
            }
            Ok(())
        })
    }

    fn GetCommandString(
        &self,
        _idcmd: usize,
        _utype: u32,
        _preserved: *const u32,
        _pszname: PSTR,
        _cchmax: u32,
    ) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
}

// ----------------------------------------------------------------------------- fábrica de clases

#[implement(IClassFactory)]
struct Factory;

impl IClassFactory_Impl for Factory_Impl {
    fn CreateInstance(
        &self,
        punkouter: Ref<IUnknown>,
        riid: *const GUID,
        ppvobject: *mut *mut c_void,
    ) -> Result<()> {
        guard(Err(E_FAIL.into()), || {
            if ppvobject.is_null() || riid.is_null() {
                return Err(E_POINTER.into());
            }
            // SAFETY: puntero de salida comprobado arriba.
            unsafe { *ppvobject = std::ptr::null_mut() };
            if punkouter.is_some() {
                return Err(CLASS_E_NOAGGREGATION.into());
            }
            let obj: IUnknown = ShellExt::new().into();
            // SAFETY: `riid` y `ppvobject` válidos (comprobados); `query` incrementa la cuenta de referencias.
            unsafe { obj.query(riid, ppvobject).ok() }
        })
    }

    fn LockServer(&self, flock: BOOL) -> Result<()> {
        if flock.as_bool() {
            LOCKS.fetch_add(1, Ordering::SeqCst);
        } else {
            if LOCKS.load(Ordering::SeqCst) > 0 {
                LOCKS.fetch_sub(1, Ordering::SeqCst);
            }
        }
        Ok(())
    }
}

// ----------------------------------------------------------------------------- exportaciones

/// # Safety
/// Llamada por COM con punteros válidos (o nulos, que se comprueban).
#[no_mangle]
pub unsafe extern "system" fn DllGetClassObject(
    rclsid: *const GUID,
    riid: *const GUID,
    ppv: *mut *mut c_void,
) -> HRESULT {
    guard(E_FAIL, || {
        if ppv.is_null() || rclsid.is_null() || riid.is_null() {
            return E_POINTER;
        }
        *ppv = std::ptr::null_mut();
        if *rclsid != CLSID_SC2_SHELLEXT {
            return CLASS_E_CLASSNOTAVAILABLE;
        }
        let factory: IClassFactory = Factory.into();
        factory.query(riid, ppv)
    })
}

#[no_mangle]
pub extern "system" fn DllCanUnloadNow() -> HRESULT {
    if OBJECTS.load(Ordering::SeqCst) == 0 && LOCKS.load(Ordering::SeqCst) == 0 {
        S_OK
    } else {
        S_FALSE
    }
}
