#![allow(clippy::field_reassign_with_default, clippy::manual_c_str_literals)]
//! Arnés de prueba: carga la DLL como lo haría el Explorador, la inicializa con un objeto de datos
//! real (archivo + carpeta destino), rellena un menú de "soltar" y ejecuta «Copiar aquí».
//!
//! Uso (Windows o Wine): `harness <dll> <archivo> <carpeta_destino>`

#[cfg(not(windows))]
fn main() {
    eprintln!("este arnés solo funciona en Windows (o Wine)");
}

#[cfg(windows)]
fn main() {
    use std::ffi::c_void;
    use std::sync::atomic::Ordering;
    use std::sync::{mpsc, Arc};
    use std::time::Duration;

    use supercopier_ipc::{Flags, Mode, Msg};
    use windows::core::{s, w, Interface, GUID, HRESULT, PCWSTR};
    use windows::Win32::System::Com::{CoInitializeEx, IClassFactory, COINIT_APARTMENTTHREADED};
    use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    use windows::Win32::UI::Shell::Common::ITEMIDLIST;
    use windows::Win32::UI::Shell::{
        IContextMenu, IShellExtInit, IShellFolder, SHBindToParent, SHCreateDataObject,
        SHParseDisplayName, CMINVOKECOMMANDINFO,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CreatePopupMenu, GetMenuDefaultItem, GetMenuItemCount, GetMenuItemID,
        SetMenuDefaultItem, GET_MENU_DEFAULT_ITEM_FLAGS, MF_STRING,
    };

    const CLSID: GUID = GUID::from_u128(0x4f6e2c1a_8b37_4d52_9e0a_5c7d1b3a6e90);

    let args: Vec<String> = std::env::args().collect();
    let (dll, file, dest) = (args[1].clone(), args[2].clone(), args[3].clone());
    let wide = |s: &str| -> Vec<u16> { s.encode_utf16().chain(Some(0)).collect() };
    let mut failures = 0;
    let mut check = |name: &str, ok: bool| {
        println!("[{}] {name}", if ok { "OK " } else { "FALLO" });
        if !ok {
            failures += 1;
        }
    };

    // Servidor IPC en este mismo proceso, haciendo de "SuperCopier2 en marcha"
    std::env::set_var("SC2_PORT", "47777");
    let token = supercopier_ipc::token_path();
    std::fs::create_dir_all(token.parent().unwrap()).unwrap();
    let flags = Arc::new(Flags::default());
    flags.intercept.store(true, Ordering::Relaxed);
    let (tx, rx) = mpsc::channel();
    let tx = std::sync::Mutex::new(tx);
    let _srv = supercopier_ipc::start_server(47777, &token, flags, move |m| {
        let _ = tx.lock().unwrap().send(m);
    })
    .expect("servidor IPC");

    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap();

        // --- carga y exportaciones
        let dllw = wide(&dll);
        let lib = LoadLibraryW(PCWSTR(dllw.as_ptr())).expect("LoadLibrary");
        check("la DLL se carga", true);
        let get_class = GetProcAddress(lib, s!("DllGetClassObject"));
        let can_unload = GetProcAddress(lib, s!("DllCanUnloadNow"));
        check(
            "exporta DllGetClassObject y DllCanUnloadNow",
            get_class.is_some() && can_unload.is_some(),
        );
        type GetClassObject =
            unsafe extern "system" fn(*const GUID, *const GUID, *mut *mut c_void) -> HRESULT;
        type CanUnload = unsafe extern "system" fn() -> HRESULT;
        let get_class: GetClassObject = std::mem::transmute(get_class.unwrap());
        let can_unload: CanUnload = std::mem::transmute(can_unload.unwrap());

        // CLSID desconocido -> error limpio, sin romper
        let mut pv: *mut c_void = std::ptr::null_mut();
        let bad = GUID::from_u128(1);
        check(
            "CLSID ajeno -> CLASS_E_CLASSNOTAVAILABLE",
            get_class(&bad, &IClassFactory::IID, &mut pv).0 == 0x80040111u32 as i32,
        );
        check(
            "puntero nulo -> E_POINTER sin caerse",
            get_class(&CLSID, &IClassFactory::IID, std::ptr::null_mut()).is_err(),
        );

        // --- fábrica y objeto
        let hr = get_class(&CLSID, &IClassFactory::IID, &mut pv);
        check(
            "DllGetClassObject devuelve la fábrica",
            hr.is_ok() && !pv.is_null(),
        );
        let factory = IClassFactory::from_raw(pv);
        let init: IShellExtInit = factory.CreateInstance(None).expect("CreateInstance");
        let menu_iface: IContextMenu = init.cast().expect("QueryInterface IContextMenu");
        check("el objeto implementa IShellExtInit e IContextMenu", true);
        check(
            "DllCanUnloadNow = S_FALSE con un objeto vivo",
            can_unload().0 == 1,
        );

        // --- objeto de datos real: archivo origen, carpeta destino
        let filew = wide(&file);
        let mut pidl_file: *mut ITEMIDLIST = std::ptr::null_mut();
        SHParseDisplayName(PCWSTR(filew.as_ptr()), None, &mut pidl_file, 0, None)
            .expect("pidl archivo");
        let mut child: *mut ITEMIDLIST = std::ptr::null_mut();
        let _folder: IShellFolder =
            SHBindToParent(pidl_file, Some(&mut child)).expect("SHBindToParent");
        let parent = std::path::Path::new(&file)
            .parent()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let parentw = wide(&parent);
        let mut pidl_parent: *mut ITEMIDLIST = std::ptr::null_mut();
        SHParseDisplayName(PCWSTR(parentw.as_ptr()), None, &mut pidl_parent, 0, None)
            .expect("pidl padre");
        let dobj: windows::Win32::System::Com::IDataObject = SHCreateDataObject(
            Some(pidl_parent as *const ITEMIDLIST),
            Some(&[child as *const ITEMIDLIST]),
            None::<&windows::Win32::System::Com::IDataObject>,
        )
        .expect("SHCreateDataObject");

        let destw = wide(&dest);
        let mut pidl_dest: *mut ITEMIDLIST = std::ptr::null_mut();
        SHParseDisplayName(PCWSTR(destw.as_ptr()), None, &mut pidl_dest, 0, None)
            .expect("pidl destino");

        let r = init.Initialize(Some(pidl_dest as *const ITEMIDLIST), &dobj, None);
        println!("    Initialize -> {r:?}");
        check("Initialize correcto con el programa en marcha", r.is_ok());

        // --- menú como el que arma el Explorador al soltar: «Copiar aquí» (1) y «Mover aquí» (2)
        let hmenu = CreatePopupMenu().expect("menú");
        AppendMenuW(hmenu, MF_STRING, 1, w!("Copy here")).unwrap();
        AppendMenuW(hmenu, MF_STRING, 2, w!("Move here")).unwrap();
        SetMenuDefaultItem(hmenu, 1, 0).unwrap();

        let hr = menu_iface.QueryContextMenu(hmenu, 0, 100, 200, 0);
        check("QueryContextMenu devuelve 2 (entradas añadidas)", hr.0 == 2);
        let n = GetMenuItemCount(Some(hmenu));
        check("el menú tiene 4 entradas", n == 4);
        let ids: Vec<u32> = (0..n.max(0)).map(|i| GetMenuItemID(hmenu, i)).collect();
        println!("    ids del menú: {ids:?}");
        check(
            "las entradas nuevas usan los ids 100 y 101",
            ids.contains(&100) && ids.contains(&101),
        );
        let def = GetMenuDefaultItem(hmenu, 0, GET_MENU_DEFAULT_ITEM_FLAGS(0));
        println!("    entrada por defecto: {def}");
        check(
            "la acción por defecto pasa a «Copiar aquí con SuperCopier2» (100)",
            def == 100,
        );

        // --- CMF_DEFAULTONLY no debe añadir nada
        let menu2 = CreatePopupMenu().unwrap();
        let hr2 = menu_iface.QueryContextMenu(menu2, 0, 100, 200, 1);
        check(
            "CMF_DEFAULTONLY -> 0 entradas",
            hr2.0 == 0 && GetMenuItemCount(Some(menu2)) == 0,
        );

        // --- ejecutar «Copiar aquí con SuperCopier2»
        let mut info = CMINVOKECOMMANDINFO::default();
        info.cbSize = std::mem::size_of::<CMINVOKECOMMANDINFO>() as u32;
        info.lpVerb = windows::core::PCSTR(std::ptr::null()); // verbo = índice 0 = copiar
        let r = menu_iface.InvokeCommand(&info);
        check("InvokeCommand(copiar) correcto", r.is_ok());
        match rx.recv_timeout(Duration::from_secs(3)) {
            Ok(Msg::Job {
                mode,
                dest: d,
                sources,
            }) => {
                println!(
                    "    Job recibido: {mode:?} -> {} | {sources:?}",
                    d.display()
                );
                check(
                    "el programa recibe una copia (Mode::Copy)",
                    mode == Mode::Copy,
                );
                let norm = |p: &str| {
                    p.trim_end_matches(['\\', '/'])
                        .to_lowercase()
                        .replace('/', "\\")
                };
                check(
                    "con el destino correcto",
                    norm(&d.to_string_lossy()) == norm(&dest),
                );
                check(
                    "y el archivo origen",
                    sources.len() == 1
                        && sources[0]
                            .to_string_lossy()
                            .to_lowercase()
                            .ends_with("origen.txt"),
                );
            }
            other => check(
                &format!("el programa recibe el trabajo (llegó {other:?})"),
                false,
            ),
        }

        // verbo por nombre no es nuestro
        info.lpVerb = windows::core::PCSTR(b"open\0".as_ptr());
        check(
            "verbo por nombre -> error, sin tocar nada",
            menu_iface.InvokeCommand(&info).is_err(),
        );

        drop(menu_iface);
        drop(init);
        check("DllCanUnloadNow = S_OK al soltar todo", can_unload().0 == 0);
    }

    println!(
        "{}",
        if failures == 0 {
            "RESULTADO: TODO CORRECTO"
        } else {
            "RESULTADO: HAY FALLOS"
        }
    );
    std::process::exit(if failures == 0 { 0 } else { 1 });
}
