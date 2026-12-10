//! Decisiones puras de la extensión (probables en cualquier plataforma).

/// Identificadores de las órdenes del menú que el Explorador muestra al soltar archivos
/// (`DDIDM_COPY`, `DDIDM_MOVE`).
pub const DDIDM_COPY: u32 = 1;
pub const DDIDM_MOVE: u32 = 2;

/// Qué entrada nuestra debe quedar como predeterminada (`0` = copiar, `1` = mover),
/// o `None` si no hay que tocar la elección del Explorador.
///
/// Reglas del original:
/// * interceptación desactivada -> no se toca nada;
/// * acción por defecto «copiar»: solo si la operación viene del Explorador (así no se
///   interfiere con otros programas, p. ej. 7-Zip);
/// * acción por defecto «mover»: solo si no es un movimiento dentro del mismo volumen
///   (ese es un simple renombrado instantáneo).
pub fn default_choice(
    default_item: u32,
    from_explorer: bool,
    intercept: bool,
    same_volume_move: bool,
) -> Option<usize> {
    if !intercept {
        return None;
    }
    match default_item {
        DDIDM_COPY if from_explorer => Some(0),
        DDIDM_MOVE if !same_volume_move => Some(1),
        _ => None,
    }
}

/// Textos del menú según el idioma del sistema (`es-ES`, `en-US`...).
pub fn menu_texts(locale: &str) -> (&'static str, &'static str) {
    if locale.to_ascii_lowercase().starts_with("es") {
        (
            "Copiar aquí con SuperCopier2",
            "Mover aquí con SuperCopier2",
        )
    } else {
        ("Copy here with SuperCopier2", "Move here with SuperCopier2")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_never_changes_default() {
        for d in 0..4 {
            assert_eq!(default_choice(d, true, false, false), None);
        }
    }

    #[test]
    fn copy_only_from_explorer() {
        assert_eq!(default_choice(DDIDM_COPY, true, true, false), Some(0));
        assert_eq!(
            default_choice(DDIDM_COPY, false, true, false),
            None,
            "p. ej. arrastre desde 7-Zip"
        );
    }

    #[test]
    fn move_skips_same_volume() {
        assert_eq!(default_choice(DDIDM_MOVE, true, true, false), Some(1));
        assert_eq!(default_choice(DDIDM_MOVE, true, true, true), None);
        assert_eq!(
            default_choice(3, true, true, false),
            None,
            "crear acceso directo no se toca"
        );
    }

    #[test]
    fn texts() {
        assert!(menu_texts("es-ES").0.starts_with("Copiar"));
        assert!(menu_texts("en-US").1.starts_with("Move"));
        assert!(menu_texts("").0.starts_with("Copy"));
    }
}
