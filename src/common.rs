//! Tipos y utilidades comunes (equivalente a `SCCommon.pas`).
//!
//! Todo lo de este módulo es portable (solo usa `std`).

use std::path::Path;

/// Qué hacer con el fichero en curso (`TCopyAction`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CopyAction {
    NextFile,
    Retry,
    Cancel,
}

/// Acción ante una colisión de nombres (`TCollisionAction`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CollisionAction {
    /// Sin decisión todavía (equivale a "preguntar").
    None,
    Cancel,
    Skip,
    Resume,
    Overwrite,
    OverwriteIfDifferent,
    RenameNew,
    RenameOld,
}

/// Acción ante un error de copia (`TCopyErrorAction`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CopyErrorAction {
    None,
    Cancel,
    Skip,
    Retry,
    /// Reintentar más tarde: el fichero se añade al final de la lista.
    EndOfList,
}

/// Unidad de tamaño (`TSizeUnit`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SizeUnit {
    Auto,
    Bytes,
    KB,
    MB,
    GB,
}

/// Volumen con poco espacio libre (`TDiskSpaceWarningVolume`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DiskSpaceWarningVolume {
    pub volume: String,
    pub volume_size: i64,
    pub free_size: i64,
    pub lack_size: i64,
}

/// Firma de los ficheros de lista de copia (`SCL_SIGNATURE`).
pub const SCL_SIGNATURE: &[u8; 16] = b"SC2 CopyList    ";
/// Espera por defecto entre sondeos, en ms (`DEFAULT_WAIT`).
pub const DEFAULT_WAIT_MS: u64 = 20;
/// Número máximo de bloques en vuelo entre lector y escritor (`MAX_WAITING_IO`).
pub const MAX_WAITING_IO: usize = 16;

/// Zona de la escala de límites de velocidad (`TSpeedLimitZone`).
#[derive(Clone, Copy, Debug)]
pub struct SpeedLimitZone {
    pub step: i32,
    pub start: i32,
    pub end: i32,
}

pub const SPEED_LIMIT_ZONES: [SpeedLimitZone; 5] = [
    SpeedLimitZone {
        step: 0,
        start: 0,
        end: 0,
    },
    SpeedLimitZone {
        step: 64,
        start: 0,
        end: 16,
    },
    SpeedLimitZone {
        step: 512,
        start: 14,
        end: 34,
    },
    SpeedLimitZone {
        step: 5 * 1024,
        start: 32,
        end: 52,
    },
    SpeedLimitZone {
        step: 50 * 1024,
        start: 50,
        end: 70,
    },
];

/// Índice del control deslizante -> límite de velocidad en KB/s.
pub fn index_to_speed_limit(index: i32) -> i32 {
    let mut zone = 0;
    while zone < SPEED_LIMIT_ZONES.len() - 1 && index >= SPEED_LIMIT_ZONES[zone].end {
        zone += 1;
    }
    SPEED_LIMIT_ZONES[zone].step * (index - SPEED_LIMIT_ZONES[zone].start)
}

/// Límite de velocidad en KB/s -> índice del control deslizante.
pub fn speed_limit_to_index(speed_limit: i32) -> i32 {
    let top = SPEED_LIMIT_ZONES[SPEED_LIMIT_ZONES.len() - 1].end;
    let bottom = SPEED_LIMIT_ZONES[0].start;
    let mut i = top;
    while i >= bottom {
        if index_to_speed_limit(i) == speed_limit {
            return i;
        }
        i -= 1;
    }
    0
}

/// Textos de las unidades (ids 23..26 de los ficheros `.lng`).
#[derive(Clone, Debug)]
pub struct UnitNames {
    pub bytes: String,
    pub kb: String,
    pub mb: String,
    pub gb: String,
}

impl Default for UnitNames {
    fn default() -> Self {
        UnitNames {
            bytes: "Bytes".into(),
            kb: "KB".into(),
            mb: "MB".into(),
            gb: "GB".into(),
        }
    }
}

/// Inserta separadores de miles (`FormatFloat(',0')`).
fn group_thousands(digits: &str) -> String {
    let mut out = String::new();
    let n = digits.len();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (n - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn fmt_float(v: f64) -> String {
    let s = format!("{:.2}", v);
    let (int, frac) = s.split_once('.').unwrap_or((&s, "00"));
    format!("{}.{}", group_thousands(int), frac)
}

/// Tamaño legible (`SizeToString`).
pub fn size_to_string(size: i64, unit: SizeUnit, names: &UnitNames) -> String {
    const KB: i64 = 1024;
    const MB: i64 = KB * 1024;
    const GB: i64 = MB * 1024;
    let unit = if unit == SizeUnit::Auto {
        if size >= GB {
            SizeUnit::GB
        } else if size >= MB {
            SizeUnit::MB
        } else if size >= KB {
            SizeUnit::KB
        } else {
            SizeUnit::Bytes
        }
    } else {
        unit
    };
    match unit {
        SizeUnit::GB => format!("{} {}", fmt_float(size as f64 / GB as f64), names.gb),
        SizeUnit::MB => format!("{} {}", fmt_float(size as f64 / MB as f64), names.mb),
        SizeUnit::KB => format!("{} {}", fmt_float(size as f64 / KB as f64), names.kb),
        _ => {
            let neg = size < 0;
            let g = group_thousands(&size.unsigned_abs().to_string());
            format!("{}{} {}", if neg { "-" } else { "" }, g, names.bytes)
        }
    }
}

/// Entero con ceros a la izquierda (`PaddedIntToStr`).
pub fn padded_int(value: i64, width: usize) -> String {
    format!("{:0>width$}", value, width = width)
}

fn split_ext(file_name: &str) -> (&str, &str) {
    // Equivalente a WideExtractFileExt: la extensión empieza en el último '.'
    match file_name.rfind('.') {
        Some(i) => (&file_name[..i], &file_name[i + 1..]),
        None => (file_name, ""),
    }
}

/// Renombrado por patrón (`PatternRename`).
///
/// Etiquetas: `<full>`, `<name>`, `<ext>` y `<#>`/`<##>`... (contador con ancho
/// igual al número de `#`, que se incrementa hasta encontrar un nombre libre en `dir`).
pub fn pattern_rename(file_name: &str, dir: &Path, pattern: &str) -> String {
    let mut tmp = String::new();
    let mut in_tag = false;
    let mut tag = String::new();
    let mut sharp = 0usize;
    let mut number_width = 0usize;

    for c in pattern.chars() {
        match c {
            '<' => {
                in_tag = true;
                tag.clear();
                sharp = 0;
            }
            '>' => {
                in_tag = false;
                if sharp > 0 {
                    tmp.push('?');
                    number_width = sharp;
                } else if tag == "full" {
                    tmp.push_str(file_name);
                } else if tag == "name" {
                    tmp.push_str(split_ext(file_name).0);
                } else if tag == "ext" {
                    tmp.push_str(split_ext(file_name).1);
                }
            }
            '#' => {
                if in_tag {
                    sharp += 1;
                }
            }
            _ => {
                if in_tag {
                    tag.extend(c.to_lowercase());
                } else {
                    tmp.push(c);
                }
            }
        }
    }

    let mut result;
    if number_width > 0 {
        let mut i = 1i64;
        loop {
            result = tmp.replace('?', &padded_int(i, number_width));
            if !dir.join(&result).exists() {
                break;
            }
            i += 1;
        }
    } else {
        result = tmp;
    }

    // un nombre de fichero no puede terminar en '.'
    if result.ends_with('.') {
        result.pop();
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speed_limit_roundtrip() {
        assert_eq!(index_to_speed_limit(1), 64);
        assert_eq!(index_to_speed_limit(16), 512 * 2);
        for i in 1..70 {
            let v = index_to_speed_limit(i);
            // varios índices pueden dar el mismo valor en las zonas solapadas
            assert_eq!(index_to_speed_limit(speed_limit_to_index(v)), v);
        }
    }

    #[test]
    fn sizes() {
        let n = UnitNames::default();
        assert_eq!(size_to_string(512, SizeUnit::Auto, &n), "512 Bytes");
        assert_eq!(size_to_string(1536, SizeUnit::Auto, &n), "1.50 KB");
        assert_eq!(
            size_to_string(5 * 1024 * 1024, SizeUnit::Auto, &n),
            "5.00 MB"
        );
        assert_eq!(
            size_to_string(1234567, SizeUnit::Bytes, &n),
            "1,234,567 Bytes"
        );
        assert_eq!(padded_int(7, 3), "007");
    }

    #[test]
    fn rename_pattern() {
        let d = std::env::temp_dir().join("sc2_pat_test_dir_nonexistent");
        assert_eq!(
            pattern_rename("foto.jpg", &d, "<name>_New<#>.<ext>"),
            "foto_New1.jpg"
        );
        assert_eq!(
            pattern_rename("foto.jpg", &d, "<name>_New<###>.<ext>"),
            "foto_New001.jpg"
        );
        assert_eq!(
            pattern_rename("sin_ext", &d, "<name>_Old<#>.<ext>"),
            "sin_ext_Old1"
        );
        assert_eq!(pattern_rename("a.txt", &d, "<full>.bak"), "a.txt.bak");
    }
}
