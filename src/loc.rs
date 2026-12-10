//! Carga de ficheros de idioma `.lng` de SuperCopier2 (equivalente a `SCLocEngine.pas`).
//!
//! Formato:
//! ```text
//! [-Header-]
//! IsUTF8=0
//! [-Strings-]
//!  1=Kopieren von %s nach %s
//! ```
//! Si `IsUTF8=0` el texto está en Windows-1252.

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::Path;

use crate::common::UnitNames;
use crate::copier::ActionNames;

#[derive(Clone, Debug, Default)]
pub struct Localization {
    strings: HashMap<u32, String>,
}

/// Windows-1252, posiciones 0x80..=0x9F.
const CP1252_HIGH: [char; 32] = [
    '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8D}', 'Ž', '\u{8F}',
    '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9D}', 'ž', 'Ÿ',
];

fn decode_cp1252(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|&b| match b {
            0x80..=0x9F => CP1252_HIGH[(b - 0x80) as usize],
            _ => b as char,
        })
        .collect()
}

impl Localization {
    pub fn parse_bytes(bytes: &[u8]) -> Localization {
        // Se mira primero la cabecera en ASCII para saber la codificación.
        let probe = decode_cp1252(bytes);
        let is_utf8 = probe
            .lines()
            .map(str::trim)
            .any(|l| l.eq_ignore_ascii_case("IsUTF8=1"));
        let text = if is_utf8 {
            String::from_utf8_lossy(bytes).into_owned()
        } else {
            probe
        };

        let mut strings = HashMap::new();
        let mut in_strings = false;
        for line in text.lines() {
            let l = line.trim_end_matches('\r');
            let t = l.trim();
            if t.starts_with('[') && t.ends_with(']') {
                in_strings = t.eq_ignore_ascii_case("[-Strings-]");
                continue;
            }
            if !in_strings {
                continue;
            }
            if let Some((k, v)) = l.split_once('=') {
                if let Ok(id) = k.trim().parse::<u32>() {
                    strings.insert(id, v.to_string());
                }
            }
        }
        Localization { strings }
    }

    pub fn load_file(path: &Path) -> io::Result<Localization> {
        Ok(Self::parse_bytes(&fs::read(path)?))
    }

    pub fn get(&self, id: u32) -> Option<&str> {
        self.strings.get(&id).map(String::as_str)
    }

    pub fn len(&self) -> usize {
        self.strings.len()
    }

    pub fn is_empty(&self) -> bool {
        self.strings.is_empty()
    }

    /// Nombres de unidades (ids 23..26); lo que falte queda en inglés.
    pub fn unit_names(&self) -> UnitNames {
        let d = UnitNames::default();
        let g = |id: u32, def: String| self.get(id).map(str::to_string).unwrap_or(def);
        UnitNames {
            bytes: g(23, d.bytes),
            kb: g(24, d.kb),
            mb: g(25, d.mb),
            gb: g(26, d.gb),
        }
    }

    /// Nombres de acciones del registro de errores (ids 16..22).
    pub fn action_names(&self) -> ActionNames {
        let d = ActionNames::default();
        let g = |id: u32, def: String| self.get(id).map(|s| s.trim().to_string()).unwrap_or(def);
        ActionNames {
            rename: g(16, d.rename),
            delete: g(17, d.delete),
            list: g(18, d.list),
            copy: g(19, d.copy),
            update_time: g(20, d.update_time),
            update_attributes: g(21, d.update_attributes),
            update_security: g(22, d.update_security),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_cp1252_file() {
        // "M\xF6chten" = "Möchten" en Windows-1252
        let data = b"[-Header-]\r\nIsUTF8=0\r\n\r\n[-Strings-]\r\n 5=M\xF6chten Sie?\r\n23=Bytes\r\n24=KB\r\n";
        let l = Localization::parse_bytes(data);
        assert_eq!(l.get(5), Some("Möchten Sie?"));
        assert_eq!(l.unit_names().kb, "KB");
        assert_eq!(l.len(), 3);
    }

    #[test]
    fn parses_utf8_file() {
        let data = "[-Header-]\nIsUTF8=1\n[-Strings-]\n16=Renombrar\n".as_bytes();
        let l = Localization::parse_bytes(data);
        assert_eq!(l.action_names().rename, "Renombrar");
    }
}
