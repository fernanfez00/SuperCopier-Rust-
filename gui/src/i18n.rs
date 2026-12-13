//! Textos de la interfaz (español e inglés).

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    Es,
    En,
}

impl Lang {
    pub fn code(self) -> &'static str {
        match self {
            Lang::Es => "es",
            Lang::En => "en",
        }
    }

    pub fn from_code(s: &str) -> Option<Lang> {
        match s.to_ascii_lowercase().get(..2)? {
            "es" => Some(Lang::Es),
            "en" => Some(Lang::En),
            _ => None,
        }
    }

    /// Idioma del sistema (por variables de entorno o, en Windows, la configuración regional).
    pub fn detect() -> Lang {
        #[cfg(windows)]
        {
            if let Some(l) = crate::shell::system_locale().and_then(|s| Lang::from_code(&s)) {
                return l;
            }
        }
        for var in ["LC_ALL", "LC_MESSAGES", "LANG"] {
            if let Some(l) = std::env::var(var).ok().and_then(|s| Lang::from_code(&s)) {
                return l;
            }
        }
        Lang::En
    }
}

macro_rules! strings {
    ($($key:ident => $es:expr, $en:expr;)*) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        #[allow(dead_code)]
        pub enum K { $($key),* }

        impl K {
            pub fn tr(self, lang: Lang) -> &'static str {
                match (self, lang) {
                    $( (K::$key, Lang::Es) => $es, (K::$key, Lang::En) => $en, )*
                }
            }
        }

        /// Todas las claves (para las pruebas).
        #[cfg(test)]
        pub const ALL: &[K] = &[$(K::$key),*];
    };
}

strings! {
    AppName => "SuperCopier Rust", "SuperCopier Rust";
    Tagline => "Copia y mueve archivos con reanudación y límite de velocidad", "Copy and move files with resume and speed limit";
    NewCopy => "Nueva copia", "New copy";
    Paste => "Pegar", "Paste";
    Settings => "Ajustes", "Settings";
    About => "Acerca de", "About";
    EmptyTitle => "No hay copias en curso", "No copies in progress";
    EmptyHint => "Arrastra archivos o carpetas aquí, o pulsa «Nueva copia».", "Drag files or folders here, or press “New copy”.";
    DropHere => "Suelta aquí para copiar", "Drop here to copy";
    Copying => "Copiando", "Copying";
    Moving => "Moviendo", "Moving";
    To => "a", "to";
    PhaseQueued => "En cola", "Queued";
    PhaseListing => "Preparando…", "Preparing…";
    PhaseCopying => "Copiando", "Copying";
    PhasePaused => "En pausa", "Paused";
    PhaseDone => "Completado", "Completed";
    PhaseCancelled => "Cancelado", "Cancelled";
    PhaseFailed => "Con errores", "With errors";
    Pause => "Pausar", "Pause";
    Resume => "Continuar", "Resume";
    Cancel => "Cancelar", "Cancel";
    Remove => "Quitar", "Remove";
    ClearFinished => "Limpiar terminadas", "Clear finished";
    SpeedLimit => "Límite de velocidad", "Speed limit";
    Unlimited => "Sin límite", "Unlimited";
    Elapsed => "Transcurrido", "Elapsed";
    Remaining => "Restante", "Remaining";
    Speed => "Velocidad", "Speed";
    FilesLabel => "Archivos", "Files";
    PendingFiles => "Archivos pendientes", "Pending files";
    MoreFiles => "… y {} más", "… and {} more";
    ErrorLog => "Registro de errores", "Error log";
    SaveLog => "Guardar registro…", "Save log…";
    NoErrors => "Sin errores", "No errors";
    Listing => "Listando", "Listing";
    CollisionTitle => "El archivo ya existe", "File already exists";
    Source => "Origen", "Source";
    Destination => "Destino", "Destination";
    Skip => "Omitir", "Skip";
    Overwrite => "Sobrescribir", "Overwrite";
    ResumeFile => "Reanudar", "Resume";
    IfDifferent => "Solo si es diferente", "Only if different";
    RenameNew => "Renombrar el nuevo", "Rename new";
    RenameOld => "Renombrar el existente", "Rename existing";
    ApplyAll => "Aplicar a todos los siguientes", "Apply to all following";
    ErrorTitle => "Error al copiar", "Copy error";
    Retry => "Reintentar", "Retry";
    EndOfList => "Dejar para el final", "Move to end of list";
    DiskTitle => "Espacio en disco insuficiente", "Not enough disk space";
    DiskFree => "libres", "free";
    DiskLack => "faltan", "missing";
    Continue => "Continuar de todos modos", "Continue anyway";
    NewCopyTitle => "Nueva copia", "New copy";
    AddFiles => "Añadir archivos…", "Add files…";
    AddFolder => "Añadir carpeta…", "Add folder…";
    Browse => "Examinar…", "Browse…";
    Sources => "Orígenes", "Sources";
    NoSources => "Añade archivos o carpetas, o arrástralos aquí.", "Add files or folders, or drag them here.";
    AddPath => "Añadir ruta", "Add path";
    PathHint => "Escribe una ruta y pulsa «Añadir ruta»", "Type a path and press “Add path”";
    DestFolder => "Carpeta de destino", "Destination folder";
    ModeCopy => "Copiar", "Copy";
    ModeMove => "Mover", "Move";
    Start => "Iniciar", "Start";
    LoadList => "Cargar lista…", "Load list…";
    Close => "Cerrar", "Close";
    Staged => "{} elemento(s) preparados para pegar", "{} item(s) ready to paste";
    StagedMove => "(mover)", "(move)";
    PasteHere => "Pegar en…", "Paste into…";
    ClipboardFiles => "Pegar desde el portapapeles", "Paste from clipboard";
    Clear => "Limpiar", "Clear";
    Nothing => "No hay nada que pegar", "Nothing to paste";
    TabGeneral => "General", "General";
    TabCopy => "Copia", "Copy";
    TabShell => "Explorador", "Explorer";
    TabUsb => "USB", "USB";
    UsbTitle => "Optimizaciones para memorias USB", "USB drive optimizations";
    UsbHelp => "Una memoria USB rinde mucho más con bloques grandes, escritura directa y una sola copia a la vez. Estas opciones ajustan la copia para ello.", "A USB drive is much faster with large blocks, direct writes and one copy at a time. These options tune copying for that.";
    UsbMode => "Aplicar", "Apply";
    UsbModeOff => "Desactivado", "Off";
    UsbModeAuto => "Solo en unidades USB (automático)", "USB drives only (automatic)";
    UsbModeAlways => "Siempre", "Always";
    UsbBlock => "Tamaño del bloque (MB)", "Block size (MB)";
    UsbQueue => "Bloques en cola (lectura adelantada)", "Queued blocks (read-ahead)";
    UsbUnbuffered => "Escritura directa sin caché del sistema (más rápida y constante)", "Direct writes bypassing the system cache (faster and steadier)";
    UsbFlush => "Vaciar la caché al terminar cada archivo (si no hay escritura directa)", "Flush the cache after each file (when not using direct writes)";
    UsbSingle => "Una sola copia a la vez por cada unidad USB", "Only one copy at a time per USB drive";
    UsbRamNote => "Memoria usada por copia: bloque × (cola + 2).", "Memory used per copy: block × (queue + 2).";
    UsbPreset => "Valores recomendados", "Recommended values";
    Language => "Idioma", "Language";
    LangAuto => "Automático", "Automatic";
    Theme => "Tema", "Theme";
    ThemeDark => "Oscuro", "Dark";
    ThemeLight => "Claro", "Light";
    ThemeSystem => "Sistema", "System";
    ThemeCompact => "Compacto", "Compact";
    MinimizeToTray => "Al cerrar, seguir en la bandeja del sistema", "Keep running in the system tray when closed";
    StartWithWindows => "Iniciar con Windows", "Start with Windows";
    MaxParallel => "Copias simultáneas", "Simultaneous copies";
    EndAction => "Al terminar una copia", "When a copy finishes";
    EndKeep => "Dejarla en la lista", "Keep it in the list";
    EndRemoveOk => "Quitarla si no hubo errores", "Remove it if there were no errors";
    EndRemove => "Quitarla siempre", "Always remove it";
    BufferSize => "Tamaño del bloque (KB)", "Block size (KB)";
    DefaultSpeed => "Límite de velocidad por defecto (KB/s)", "Default speed limit (KB/s)";
    LimitByDefault => "Activar el límite en las copias nuevas", "Enable the limit on new copies";
    CopyAttrs => "Copiar atributos", "Copy attributes";
    CopySecurity => "Copiar permisos NTFS", "Copy NTFS permissions";
    DeleteUnfinished => "Borrar las copias incompletas al cancelar", "Delete unfinished copies on cancel";
    KeepOnError => "Conservar la copia parcial si hay un error", "Keep the partial copy on error";
    ResumeNoAge => "Al reanudar, no comprobar la fecha", "Do not check the date when resuming";
    RenameNewPattern => "Patrón «renombrar el nuevo»", "“Rename new” pattern";
    RenameOldPattern => "Patrón «renombrar el existente»", "“Rename existing” pattern";
    PatternHelp => "Etiquetas: <name> <ext> <full> <#> (contador)", "Tags: <name> <ext> <full> <#> (counter)";
    DefaultCollision => "Ante un archivo existente", "When a file exists";
    DefaultError => "Ante un error de copia", "On a copy error";
    Ask => "Preguntar", "Ask";
    ShellTitle => "Menú contextual del Explorador", "Explorer context menu";
    ShellInstall => "Instalar", "Install";
    ShellUninstall => "Quitar", "Remove";
    ShellInstalled => "Instalado para este usuario", "Installed for this user";
    ShellNotInstalled => "No instalado", "Not installed";
    ShellHelp => "Añade «Copiar/Cortar con SuperCopier» a archivos y carpetas y «Pegar con SuperCopier» al hacer clic derecho en una carpeta o en el fondo. En Windows 11 aparecen en «Mostrar más opciones».", "Adds “Copy/Cut with SuperCopier” to files and folders and “Paste with SuperCopier” when right-clicking a folder or its background. On Windows 11 they appear under “Show more options”.";
    ShellDone => "Integración actualizada", "Integration updated";
    ShellOnlyWindows => "Solo disponible en Windows", "Only available on Windows";
    ShellCopy => "Copiar con SuperCopier", "Copy with SuperCopier";
    ShellCut => "Cortar con SuperCopier", "Cut with SuperCopier";
    ShellPaste => "Pegar con SuperCopier", "Paste with SuperCopier";
    InterceptTitle => "Interceptación automática de copias", "Automatic copy interception";
    InterceptHelp => "SuperCopier2 se hace cargo de lo que arrastres o pegues (Ctrl+V) en una carpeta o unidad del Explorador. Los movimientos dentro del mismo disco no se tocan. Solo actúa mientras SuperCopier2 está en marcha (actívalo en «Iniciar con Windows»); si no, el Explorador copia como siempre. También puedes usar «Copiar aquí / Mover aquí con SuperCopier2» al arrastrar con el botón derecho.", "SuperCopier2 takes over whatever you drag or paste (Ctrl+V) into a folder or drive in Explorer. Moves within the same disk are left alone. It only acts while SuperCopier2 is running (enable “Start with Windows”); otherwise Explorer copies as usual. You can also use “Copy here / Move here with SuperCopier2” when dragging with the right button.";
    InterceptActive => "Interceptación activa", "Interception active";
    InterceptInstall => "Instalar extensión", "Install extension";
    InterceptUninstall => "Quitar extensión", "Remove extension";
    InterceptInstalled => "Extensión instalada", "Extension installed";
    InterceptNotInstalled => "Extensión no instalada", "Extension not installed";
    InterceptRestart => "Si acabas de instalarla o quitarla, cierra y vuelve a abrir las ventanas del Explorador (o reinícialo) para que surta efecto.", "If you just installed or removed it, close and reopen Explorer windows (or restart Explorer) for it to take effect.";
    Save => "Guardar", "Save";
    TrayShow => "Mostrar SuperCopier2", "Show SuperCopier2";
    TrayExit => "Salir", "Exit";
    ExitTitle => "Hay copias en curso", "Copies in progress";
    ExitText => "Si sales ahora se cancelarán las copias activas.", "If you exit now, active copies will be cancelled.";
    ExitAnyway => "Salir y cancelar", "Exit and cancel";
    StayOpen => "Seguir copiando", "Keep copying";
    ToastDone => "Copia completada: {}", "Copy completed: {}";
    ToastErrors => "Copia terminada con errores: {}", "Copy finished with errors: {}";
    ToastCancelled => "Copia cancelada: {}", "Copy cancelled: {}";
    ToastSaved => "Guardado: {}", "Saved: {}";
    ToastFail => "No se pudo: {}", "Failed: {}";
    AboutText => "Port a Rust de SuperCopier2 (motor de copia + interfaz). Proyecto original de GliGli, Yogi y ZeuS (SFX Team). Licencia GPL-2.0-or-later.", "Rust port of SuperCopier2 (copy engine + interface). Original project by GliGli, Yogi and ZeuS (SFX Team). GPL-2.0-or-later license.";
    Version => "Versión", "Version";
    Total => "Total", "Total";
    CurrentFile => "Archivo actual", "Current file";
    Active => "activas", "active";
    Queue => "en cola", "queued";
    Name => "Nombre", "Name";
    Date => "Fecha", "Date";
    FromLabel => "Desde:", "From:";
    ToLabel => "A:", "To:";
    Ready => "Listo", "Ready";
    SumCopying => "Copiando {} • {} • {}%", "Copying {} • {} • {}%";
    SumDone => "Completado • {} ({}) • 100%", "Completed • {} ({}) • 100%";
    SumCancelled => "Cancelado • {}", "Cancelled • {}";
    SumFiles1 => "1 archivo", "1 file";
    SumFilesN => "{} archivos", "{} files";
    PctComplete => "{}% completado", "{}% complete";
    TotalWord => "{} en total", "{} total";
    FileXofY => "Archivo {} de {}", "File {} of {}";
    InlineRemaining => "{} restante", "{} remaining";
    CopiedOf => "copiados de", "copied of";
    CopiedDone => "copiados", "copied";
    AddedToQueue => "Añadido a la cola de la copia en curso hacia {}", "Added to the queue of the running copy to {}";
    StatCopyingTo => "Copiando a {}", "Copying to {}";
    StatMovingTo => "Moviendo a {}", "Moving to {}";
    StatDoneIn => "Completado en {}", "Completed on {}";
    StatCancelledOn => "Cancelado ({})", "Cancelled ({})";
    StatQueuedFor => "En cola para {}", "Queued for {}";
    StatPreparing => "Preparando {}…", "Preparing {}…";
    Minimize => "Minimizar", "Minimize";
    NewShort => "Nueva", "New";
    PausedBadge => "PAUSADO", "PAUSED";
    TotalProgress => "Progreso total", "Total progress";
    ShowDetails => "Mostrar detalles", "Show details";
    Accumulated => "{} acumulado", "{} total";
    NoErrorsTitle => "Sin errores", "No errors";
    NoErrorsHint => "Los errores de esta copia aparecerán aquí.", "Errors from this copy will appear here.";
    PolicyWord => "Si existe", "If exists";
    OnErrorShort => "Ante error", "On error";
    SpeedLimitDesc => "Limita la velocidad de esta copia mientras está en marcha.", "Limits this copy's speed while it runs.";
    CollisionDesc => "Qué hacer cuando el archivo ya está en el destino.", "What to do when the file is already at the destination.";
    ErrorDesc => "Qué hacer cuando falla la copia de un archivo.", "What to do when copying a file fails.";
    AutoCloseTitle => "Cerrar al completar", "Close when done";
    AutoCloseDesc => "Quita esta copia de la lista si termina sin errores.", "Removes this copy from the list if it finishes without errors.";
    GraphTitle => "Rendimiento sostenido", "Sustained throughput";
    NativeFrame => "Usar la barra de título de Windows (reinicia el programa)", "Use the Windows title bar (restart the program)";
    SkipFile => "Saltar", "Skip";
    ExpandDetails => "Ver detalles / Lista de copia", "Expand Details / Copy List";
    CollapseDetails => "Ocultar detalles", "Hide Details";
    TabCopyList => "Lista de copia", "Copy List";
    TabOptions => "Opciones y reglas", "Options & Rules";
    TabGraph => "Gráfica de velocidad", "Speed Graph";
    MoveUp => "Subir", "Move Up";
    MoveDown => "Bajar", "Move Down";
    MoveTop => "Al principio", "To Top";
    MoveBottom => "Al final", "To Bottom";
    AddFile => "Añadir archivos", "Add Files";
    AddDir => "Añadir carpeta", "Add Folder";
    SaveQueue => "Guardar cola", "Save Queue";
    LoadQueue => "Cargar cola", "Load Queue";
    HoldSel => "Pausar selección", "Pause Selected";
    ResumeSel => "Reanudar selección", "Resume Selected";
    ColSize => "Tamaño", "Size";
    ColStatus => "Estado", "Status";
    StatusWaiting => "En espera", "Waiting";
    NoPending => "No quedan archivos pendientes", "No pending files";
    GraphPeak => "Máxima", "Peak";
    GraphAvg => "Media", "Average";
    GraphNow => "Ahora", "Now";
    EngineInfo => "Motor Rust v{} • Copias activas: {} • CPU: {}% • RAM: {} MB", "Rust Engine v{} • Active transfers: {} • CPU: {}% • RAM: {} MB";
    ToastListSaved => "Lista guardada: {}", "List saved: {}";
    ToastListLoaded => "Lista cargada: {}", "List loaded: {}";
    OptionsHelp => "Se aplican a esta copia mientras está en marcha.", "These apply to this copy while it runs.";
}

/// Sustituye los `{}` de una plantilla, en orden.
pub fn fmt(template: &str, values: &[&str]) -> String {
    let mut out = template.to_string();
    for v in values {
        out = out.replacen("{}", v, 1);
    }
    out
}

/// Sustituye el primer `{}` de una plantilla.
pub fn fill(template: &str, value: &str) -> String {
    template.replacen("{}", value, 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_strings_present_and_placeholders_match() {
        for &k in ALL {
            let (es, en) = (k.tr(Lang::Es), k.tr(Lang::En));
            assert!(!es.is_empty() && !en.is_empty(), "{k:?}");
            assert_eq!(es.matches("{}").count(), en.matches("{}").count(), "{k:?}");
        }
    }

    #[test]
    fn lang_codes() {
        assert_eq!(Lang::from_code("es-ES"), Some(Lang::Es));
        assert_eq!(Lang::from_code("en_US.UTF-8"), Some(Lang::En));
        assert_eq!(Lang::from_code("fr"), None);
        assert_eq!(fill(K::ToastDone.tr(Lang::En), "x"), "Copy completed: x");
    }
}
