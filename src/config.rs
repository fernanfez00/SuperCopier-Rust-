//! Configuración (equivalente a `SCConfig.pas`, versión de fichero INI).
//!
//! El original podía guardar en el registro o en un INI; este port usa un INI
//! (`[SuperCopier2]`, `Clave=Valor`) con los mismos nombres de clave. Las claves
//! que el motor no usa (colores, posición de ventanas, bandeja...) se conservan
//! tal cual en [`Config::extra`] para no perderlas al guardar.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::Path;

use crate::common::*;
use crate::copier::{Copier, CopyEvents};
use crate::usb::{UsbMode, DEFAULT_BLOCK_KB, DEFAULT_QUEUE_DEPTH};

pub const SECTION: &str = "SuperCopier2";
pub const NORMAL_PRIORITY_CLASS: u32 = 0x0000_0020;

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    pub copy_buffer_size: i32,
    pub copy_window_update_interval: i32,
    pub copy_speed_averaging_interval: i32,
    pub copy_throttle_interval: i32,
    pub copy_error_retry_interval: i32,
    pub handled_processes: String,
    pub rename_new_pattern: String,
    pub rename_old_pattern: String,
    pub throttle_enabled: bool,
    pub throttle_speed_limit: i32,
    pub collision_action: CollisionAction,
    pub copy_error_action: CopyErrorAction,
    pub error_log_auto_save: bool,
    pub error_log_file_name: String,
    pub fast_free_space_check: bool,
    pub save_attributes_on_copy: bool,
    pub save_attributes_on_move: bool,
    pub size_unit: SizeUnit,
    pub delete_unfinished_copies: bool,
    pub dont_delete_on_copy_error: bool,
    pub priority: u32,
    pub language: String,
    pub copy_resume_no_age_verification: bool,
    pub save_security_on_copy: bool,
    pub save_security_on_move: bool,
    /// Optimizaciones para copiar hacia memorias USB: cuándo se aplican.
    pub usb_mode: UsbMode,
    /// Tamaño de bloque (KB) con las optimizaciones USB activas.
    pub usb_block_kb: i32,
    /// Bloques en vuelo entre lectura y escritura con las optimizaciones USB activas.
    pub usb_queue_depth: i32,
    /// Escritura sin caché del sistema y directa al medio (Windows).
    pub usb_unbuffered: bool,
    /// Vaciar la caché al terminar cada fichero (solo si la escritura no es directa).
    pub usb_flush: bool,
    /// Una sola copia a la vez por cada unidad USB de destino (la aplica la interfaz).
    pub usb_single_job: bool,
    /// Claves no usadas por el motor (se conservan al guardar).
    pub extra: BTreeMap<String, String>,
}

impl Default for Config {
    /// Valores de `CONFIG_DEFAULT_VALUES`.
    fn default() -> Self {
        Config {
            copy_buffer_size: 65536,
            copy_window_update_interval: 100,
            copy_speed_averaging_interval: 5000,
            copy_throttle_interval: 1000,
            copy_error_retry_interval: 2000,
            handled_processes: "explorer.exe".into(),
            rename_new_pattern: "<name>_New<#>.<ext>".into(),
            rename_old_pattern: "<name>_Old<#>.<ext>".into(),
            throttle_enabled: false,
            throttle_speed_limit: 1024,
            collision_action: CollisionAction::None,
            copy_error_action: CopyErrorAction::None,
            error_log_auto_save: false,
            error_log_file_name: "errorlog.txt".into(),
            fast_free_space_check: true,
            save_attributes_on_copy: false,
            save_attributes_on_move: true,
            size_unit: SizeUnit::Auto,
            delete_unfinished_copies: true,
            dont_delete_on_copy_error: true,
            priority: NORMAL_PRIORITY_CLASS,
            language: String::new(),
            copy_resume_no_age_verification: false,
            save_security_on_copy: false,
            save_security_on_move: false,
            usb_mode: UsbMode::Off,
            usb_block_kb: DEFAULT_BLOCK_KB,
            usb_queue_depth: DEFAULT_QUEUE_DEPTH,
            usb_unbuffered: true,
            usb_flush: true,
            usb_single_job: true,
            extra: BTreeMap::new(),
        }
    }
}

fn collision_to_i32(a: CollisionAction) -> i32 {
    match a {
        CollisionAction::None => 0,
        CollisionAction::Cancel => 1,
        CollisionAction::Skip => 2,
        CollisionAction::Resume => 3,
        CollisionAction::Overwrite => 4,
        CollisionAction::OverwriteIfDifferent => 5,
        CollisionAction::RenameNew => 6,
        CollisionAction::RenameOld => 7,
    }
}

fn collision_from_i32(v: i32) -> Option<CollisionAction> {
    Some(match v {
        0 => CollisionAction::None,
        1 => CollisionAction::Cancel,
        2 => CollisionAction::Skip,
        3 => CollisionAction::Resume,
        4 => CollisionAction::Overwrite,
        5 => CollisionAction::OverwriteIfDifferent,
        6 => CollisionAction::RenameNew,
        7 => CollisionAction::RenameOld,
        _ => return None,
    })
}

fn error_to_i32(a: CopyErrorAction) -> i32 {
    match a {
        CopyErrorAction::None => 0,
        CopyErrorAction::Cancel => 1,
        CopyErrorAction::Skip => 2,
        CopyErrorAction::Retry => 3,
        CopyErrorAction::EndOfList => 4,
    }
}

fn error_from_i32(v: i32) -> Option<CopyErrorAction> {
    Some(match v {
        0 => CopyErrorAction::None,
        1 => CopyErrorAction::Cancel,
        2 => CopyErrorAction::Skip,
        3 => CopyErrorAction::Retry,
        4 => CopyErrorAction::EndOfList,
        _ => return None,
    })
}

fn unit_to_i32(u: SizeUnit) -> i32 {
    match u {
        SizeUnit::Auto => 0,
        SizeUnit::Bytes => 1,
        SizeUnit::KB => 2,
        SizeUnit::MB => 3,
        SizeUnit::GB => 4,
    }
}

fn unit_from_i32(v: i32) -> Option<SizeUnit> {
    Some(match v {
        0 => SizeUnit::Auto,
        1 => SizeUnit::Bytes,
        2 => SizeUnit::KB,
        3 => SizeUnit::MB,
        4 => SizeUnit::GB,
        _ => return None,
    })
}

fn parse_bool(s: &str) -> Option<bool> {
    match s.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

impl Config {
    /// Lee la configuración de un INI. Las claves ausentes o inválidas conservan
    /// su valor por defecto.
    pub fn parse(text: &str) -> Config {
        let mut c = Config::default();
        let mut in_section = false;
        for raw in text.lines() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with(';') || line.starts_with('#') {
                continue;
            }
            if line.starts_with('[') && line.ends_with(']') {
                in_section = line[1..line.len() - 1].eq_ignore_ascii_case(SECTION);
                continue;
            }
            if !in_section {
                continue;
            }
            if let Some((k, v)) = line.split_once('=') {
                c.set(k.trim(), v.trim());
            }
        }
        c
    }

    fn set(&mut self, key: &str, v: &str) {
        let int = || v.parse::<i32>().ok();
        let boolean = || parse_bool(v);
        match key {
            "CopyBufferSize" => {
                if let Some(x) = int().filter(|x| *x > 0) {
                    self.copy_buffer_size = x
                }
            }
            "CopyWindowUpdateInterval" => set_opt(&mut self.copy_window_update_interval, int()),
            "CopySpeedAveragingInterval" => set_opt(&mut self.copy_speed_averaging_interval, int()),
            "CopyThrottleInterval" => {
                if let Some(x) = int().filter(|x| *x > 0) {
                    self.copy_throttle_interval = x
                }
            }
            "CopyErrorRetryInterval" => set_opt(&mut self.copy_error_retry_interval, int()),
            "HandledProcesses" => self.handled_processes = v.to_string(),
            "RenameNewPattern" => self.rename_new_pattern = v.to_string(),
            "RenameOldPattern" => self.rename_old_pattern = v.to_string(),
            "ThrottleEnabled" => set_opt(&mut self.throttle_enabled, boolean()),
            "ThrottleSpeedLimit" => set_opt(&mut self.throttle_speed_limit, int()),
            "CollisionAction" => set_opt(
                &mut self.collision_action,
                int().and_then(collision_from_i32),
            ),
            "CopyErrorAction" => {
                set_opt(&mut self.copy_error_action, int().and_then(error_from_i32))
            }
            "ErrorLogAutoSave" => set_opt(&mut self.error_log_auto_save, boolean()),
            "ErrorLogFileName" => self.error_log_file_name = v.to_string(),
            "FastFreeSpaceCheck" => set_opt(&mut self.fast_free_space_check, boolean()),
            "SaveAttributesOnCopy" => set_opt(&mut self.save_attributes_on_copy, boolean()),
            "SaveAttributesOnMove" => set_opt(&mut self.save_attributes_on_move, boolean()),
            "SizeUnit" => set_opt(&mut self.size_unit, int().and_then(unit_from_i32)),
            "DeleteUnfinishedCopies" => set_opt(&mut self.delete_unfinished_copies, boolean()),
            "DontDeleteOnCopyError" => set_opt(&mut self.dont_delete_on_copy_error, boolean()),
            "Priority" => {
                if let Ok(x) = v.parse::<u32>() {
                    self.priority = x
                }
            }
            "Language" => self.language = v.to_string(),
            "CopyResumeNoAgeVerification" => {
                set_opt(&mut self.copy_resume_no_age_verification, boolean())
            }
            "SaveSecurityOnCopy" => set_opt(&mut self.save_security_on_copy, boolean()),
            "SaveSecurityOnMove" => set_opt(&mut self.save_security_on_move, boolean()),
            "UsbMode" => set_opt(&mut self.usb_mode, int().and_then(UsbMode::from_i32)),
            "UsbBlockKB" => {
                if let Some(x) = int().filter(|x| (4..=65_536).contains(x)) {
                    self.usb_block_kb = x
                }
            }
            "UsbQueueDepth" => {
                if let Some(x) = int().filter(|x| (1..=32).contains(x)) {
                    self.usb_queue_depth = x
                }
            }
            "UsbUnbuffered" => set_opt(&mut self.usb_unbuffered, boolean()),
            "UsbFlush" => set_opt(&mut self.usb_flush, boolean()),
            "UsbSingleJob" => set_opt(&mut self.usb_single_job, boolean()),
            other => {
                self.extra.insert(other.to_string(), v.to_string());
            }
        }
    }

    /// Serializa a texto INI.
    pub fn to_ini(&self) -> String {
        let b = |x: bool| if x { "1" } else { "0" };
        let mut s = format!("[{}]\n", SECTION);
        let mut kv = |k: &str, v: String| {
            s.push_str(k);
            s.push('=');
            s.push_str(&v);
            s.push('\n');
        };
        kv("CopyBufferSize", self.copy_buffer_size.to_string());
        kv(
            "CopyWindowUpdateInterval",
            self.copy_window_update_interval.to_string(),
        );
        kv(
            "CopySpeedAveragingInterval",
            self.copy_speed_averaging_interval.to_string(),
        );
        kv(
            "CopyThrottleInterval",
            self.copy_throttle_interval.to_string(),
        );
        kv(
            "CopyErrorRetryInterval",
            self.copy_error_retry_interval.to_string(),
        );
        kv("HandledProcesses", self.handled_processes.clone());
        kv("RenameNewPattern", self.rename_new_pattern.clone());
        kv("RenameOldPattern", self.rename_old_pattern.clone());
        kv("ThrottleEnabled", b(self.throttle_enabled).into());
        kv("ThrottleSpeedLimit", self.throttle_speed_limit.to_string());
        kv(
            "CollisionAction",
            collision_to_i32(self.collision_action).to_string(),
        );
        kv(
            "CopyErrorAction",
            error_to_i32(self.copy_error_action).to_string(),
        );
        kv("ErrorLogAutoSave", b(self.error_log_auto_save).into());
        kv("ErrorLogFileName", self.error_log_file_name.clone());
        kv("FastFreeSpaceCheck", b(self.fast_free_space_check).into());
        kv(
            "SaveAttributesOnCopy",
            b(self.save_attributes_on_copy).into(),
        );
        kv(
            "SaveAttributesOnMove",
            b(self.save_attributes_on_move).into(),
        );
        kv("SizeUnit", unit_to_i32(self.size_unit).to_string());
        kv(
            "DeleteUnfinishedCopies",
            b(self.delete_unfinished_copies).into(),
        );
        kv(
            "DontDeleteOnCopyError",
            b(self.dont_delete_on_copy_error).into(),
        );
        kv("Priority", self.priority.to_string());
        kv("Language", self.language.clone());
        kv(
            "CopyResumeNoAgeVerification",
            b(self.copy_resume_no_age_verification).into(),
        );
        kv("SaveSecurityOnCopy", b(self.save_security_on_copy).into());
        kv("SaveSecurityOnMove", b(self.save_security_on_move).into());
        kv("UsbMode", self.usb_mode.to_i32().to_string());
        kv("UsbBlockKB", self.usb_block_kb.to_string());
        kv("UsbQueueDepth", self.usb_queue_depth.to_string());
        kv("UsbUnbuffered", b(self.usb_unbuffered).into());
        kv("UsbFlush", b(self.usb_flush).into());
        kv("UsbSingleJob", b(self.usb_single_job).into());
        for (k, v) in &self.extra {
            kv(k, v.clone());
        }
        s
    }

    /// Carga desde fichero; si no existe devuelve los valores por defecto.
    pub fn load(path: &Path) -> io::Result<Config> {
        match fs::read(path) {
            Ok(bytes) => Ok(Config::parse(&String::from_utf8_lossy(&bytes))),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Config::default()),
            Err(e) => Err(e),
        }
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(dir) = path.parent() {
            if !dir.as_os_str().is_empty() {
                fs::create_dir_all(dir)?;
            }
        }
        fs::write(path, self.to_ini())
    }

    /// Aplica esta configuración a un copiador.
    pub fn apply_to<E: CopyEvents>(&self, copier: &mut Copier<E>, is_move: bool) {
        copier.buffer_size = self.copy_buffer_size.max(1) as usize;
        copier.is_move = is_move;
        copier.copy_attributes = if is_move {
            self.save_attributes_on_move
        } else {
            self.save_attributes_on_copy
        };
        copier.copy_security = if is_move {
            self.save_security_on_move
        } else {
            self.save_security_on_copy
        };
        copier.delete_unfinished_copies = self.delete_unfinished_copies;
        copier.dont_delete_on_copy_error = self.dont_delete_on_copy_error;
        copier.resume_no_age_verification = self.copy_resume_no_age_verification;
        copier.fast_free_space_check = self.fast_free_space_check;
        copier.rename_new_pattern = self.rename_new_pattern.clone();
        copier.rename_old_pattern = self.rename_old_pattern.clone();
        copier.error_retry_interval_ms = self.copy_error_retry_interval.max(0) as u64;
        copier.throttle_enabled = self.throttle_enabled;
        copier.throttle_speed_limit_kb = self.throttle_speed_limit.max(1) as i64;
        copier.throttle_interval_ms = self.copy_throttle_interval.max(1) as u64;
        copier.usb_mode = self.usb_mode;
        copier.usb_block_size = self.usb_block_kb.clamp(4, 65_536) as usize * 1024;
        copier.usb_queue_depth = self.usb_queue_depth.clamp(1, 32) as usize;
        copier.usb_unbuffered = self.usb_unbuffered;
        copier.usb_flush = self.usb_flush;
    }
}

fn set_opt<T>(slot: &mut T, v: Option<T>) {
    if let Some(x) = v {
        *slot = x;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_roundtrip_and_extra() {
        let mut c = Config {
            throttle_enabled: true,
            throttle_speed_limit: 2048,
            collision_action: CollisionAction::RenameNew,
            ..Config::default()
        };
        c.extra.insert("TrayIcon".into(), "1".into());
        let text = c.to_ini();
        let back = Config::parse(&text);
        assert_eq!(c, back);
        assert_eq!(back.extra.get("TrayIcon").map(String::as_str), Some("1"));
    }

    #[test]
    fn usb_options_roundtrip_and_validate() {
        let c = Config {
            usb_mode: UsbMode::Auto,
            usb_block_kb: 8192,
            usb_queue_depth: 6,
            usb_unbuffered: false,
            usb_flush: false,
            usb_single_job: false,
            ..Config::default()
        };
        assert_eq!(Config::parse(&c.to_ini()), c);
        // valores fuera de rango o inválidos: se conservan los de por defecto
        let bad = Config::parse(
            "[SuperCopier2]\nUsbMode=9\nUsbBlockKB=1\nUsbQueueDepth=0\nUsbFlush=quizá\n",
        );
        assert_eq!(bad, Config::default());
        assert_eq!(Config::default().usb_mode, UsbMode::Off);
    }

    #[test]
    fn invalid_values_keep_defaults() {
        let c =
            Config::parse("[SuperCopier2]\nCopyBufferSize=abc\nCollisionAction=99\nSizeUnit=7\n");
        assert_eq!(c, Config::default());
    }
}
