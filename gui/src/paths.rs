//! Carpetas de datos de la aplicación.

use std::path::PathBuf;

/// Carpeta de datos por usuario (`%APPDATA%\SuperCopier2` en Windows).
pub fn data_dir() -> PathBuf {
    let dir = supercopier_ipc::data_dir_path();
    let _ = std::fs::create_dir_all(&dir);
    dir
}

pub fn config_file() -> PathBuf {
    data_dir().join("supercopier.ini")
}

pub fn token_file() -> PathBuf {
    supercopier_ipc::token_path()
}

pub fn staged_file() -> PathBuf {
    data_dir().join("staged.txt")
}
