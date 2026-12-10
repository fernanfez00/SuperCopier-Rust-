//! SuperCopier2 portado a Rust.
//!
//! * [`common`]: tipos, escala de velocidad, formato de tamaños, renombrado por patrón.
//! * [`lists`]: listas base/directorios/ficheros y formato de lista de copia `.scl`.
//! * [`fsops`]: operaciones de sistema de ficheros (con parte específica de Windows).
//! * [`copier`]: motor de copia con reanudación, colisiones, errores y límite de velocidad.
//! * [`config`]: configuración (fichero INI).
//! * [`loc`]: carga de ficheros de idioma `.lng` del original.
//! * [`usb`]: optimizaciones para copiar hacia memorias USB (bloques alineados, modos).

pub mod common;
pub mod config;
pub mod copier;
pub mod fsops;
pub mod lists;
pub mod loc;
pub mod usb;

pub use common::{CollisionAction, CopyAction, CopyErrorAction, SizeUnit};
pub use copier::{Copier, CopyEvents};
