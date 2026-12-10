//! Optimizaciones para copiar hacia memorias USB.
//!
//! Una memoria flash USB rinde muy distinto a un disco duro o un SSD interno: escribe bien en
//! bloques grandes y secuenciales, y mal con muchas escrituras pequeñas o con varias copias a la
//! vez. Este módulo reúne lo que no depende del sistema operativo:
//!
//! * [`UsbMode`]: cuándo se aplican las optimizaciones.
//! * [`Block`]: bloque de memoria alineada a [`IO_ALIGN`] bytes, imprescindible para la E/S sin
//!   caché de Windows (`FILE_FLAG_NO_BUFFERING`), que exige memoria, desplazamientos y longitudes
//!   múltiplos del tamaño de sector.
//! * [`round_up`] y [`block_size_for`]: cálculo de tamaños.

use std::alloc::{alloc_zeroed, dealloc, Layout};
use std::ops::{Deref, DerefMut};
use std::ptr::NonNull;

/// Alineación (en bytes) de la memoria, de los desplazamientos y de las longitudes de escritura
/// sin caché. 4096 vale para sectores de 512 B y de 4 KiB.
pub const IO_ALIGN: usize = 4096;

/// Tamaño de bloque por defecto con las optimizaciones activas (4 MiB).
pub const DEFAULT_BLOCK_KB: i32 = 4096;
/// Bloques en vuelo por defecto entre el lector y el escritor.
pub const DEFAULT_QUEUE_DEPTH: i32 = 4;

/// Cuándo se aplican las optimizaciones para USB.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum UsbMode {
    /// Nunca: comportamiento clásico.
    #[default]
    Off,
    /// Solo si el destino es una unidad USB o extraíble (se detecta por unidad).
    Auto,
    /// Siempre, sea cual sea el destino.
    Always,
}

impl UsbMode {
    pub fn to_i32(self) -> i32 {
        match self {
            UsbMode::Off => 0,
            UsbMode::Auto => 1,
            UsbMode::Always => 2,
        }
    }

    pub fn from_i32(v: i32) -> Option<UsbMode> {
        Some(match v {
            0 => UsbMode::Off,
            1 => UsbMode::Auto,
            2 => UsbMode::Always,
            _ => return None,
        })
    }
}

/// Redondea `n` hacia arriba al múltiplo de [`IO_ALIGN`] siguiente.
pub fn round_up(n: usize) -> usize {
    n.div_ceil(IO_ALIGN) * IO_ALIGN
}

/// Tamaño de bloque efectivo: con E/S alineada se redondea hacia arriba a un múltiplo de
/// [`IO_ALIGN`]; en cualquier caso nunca baja de 4096 bytes.
pub fn block_size_for(requested: usize, aligned: bool) -> usize {
    let b = requested.max(IO_ALIGN);
    if aligned {
        round_up(b)
    } else {
        b
    }
}

/// Bloque de memoria con alineación [`IO_ALIGN`] y relleno inicial de ceros.
///
/// Tiene una capacidad fija (`cap`) y una longitud útil (`len`) que cambia según los datos leídos.
pub struct Block {
    ptr: NonNull<u8>,
    cap: usize,
    len: usize,
}

// SAFETY: `Block` es dueño único de su memoria (como un `Vec<u8>`); no hay alias.
unsafe impl Send for Block {}

impl Block {
    /// Reserva `cap` bytes (como mínimo 1) alineados y a cero.
    pub fn new(cap: usize) -> Block {
        let cap = cap.max(1);
        let layout = Layout::from_size_align(cap, IO_ALIGN).expect("tamaño de bloque inválido");
        // SAFETY: `layout` tiene tamaño distinto de cero.
        let raw = unsafe { alloc_zeroed(layout) };
        let ptr = NonNull::new(raw).unwrap_or_else(|| std::alloc::handle_alloc_error(layout));
        Block { ptr, cap, len: 0 }
    }

    pub fn capacity(&self) -> usize {
        self.cap
    }

    /// Fija la longitud útil (`n <= capacity`).
    pub fn set_len(&mut self, n: usize) {
        assert!(n <= self.cap);
        self.len = n;
    }

    /// Toda la capacidad, para leer datos dentro.
    pub fn spare_mut(&mut self) -> &mut [u8] {
        // SAFETY: `ptr` apunta a `cap` bytes inicializados (a cero al reservar) y propios.
        unsafe { std::slice::from_raw_parts_mut(self.ptr.as_ptr(), self.cap) }
    }

    /// Rellena con ceros desde `len` hasta `upto` (relleno de la última escritura alineada,
    /// porque el bloque puede venir reutilizado con datos de un bloque anterior).
    pub fn zero_tail(&mut self, upto: usize) {
        let upto = upto.min(self.cap);
        let len = self.len;
        if upto > len {
            self.spare_mut()[len..upto].fill(0);
        }
    }

    /// Los primeros `n` bytes (`n <= capacity`), sin cambiar la longitud útil.
    pub fn head(&self, n: usize) -> &[u8] {
        assert!(n <= self.cap);
        // SAFETY: ver `spare_mut`.
        unsafe { std::slice::from_raw_parts(self.ptr.as_ptr(), n) }
    }
}

impl Deref for Block {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        self.head(self.len)
    }
}

impl DerefMut for Block {
    fn deref_mut(&mut self) -> &mut [u8] {
        let len = self.len;
        &mut self.spare_mut()[..len]
    }
}

impl Drop for Block {
    fn drop(&mut self) {
        let layout = Layout::from_size_align(self.cap, IO_ALIGN).expect("layout válido");
        // SAFETY: se reservó con este mismo `layout` en `Block::new`.
        unsafe { dealloc(self.ptr.as_ptr(), layout) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounding_and_block_sizes() {
        assert_eq!(round_up(0), 0);
        assert_eq!(round_up(1), 4096);
        assert_eq!(round_up(4096), 4096);
        assert_eq!(round_up(4097), 8192);
        assert_eq!(block_size_for(100, false), 4096);
        assert_eq!(block_size_for(10_000, false), 10_000);
        assert_eq!(block_size_for(10_000, true), 12_288);
    }

    #[test]
    fn block_is_aligned_zeroed_and_reusable() {
        let mut b = Block::new(8192);
        assert_eq!(b.as_ptr() as usize % IO_ALIGN, 0);
        assert!(b.spare_mut().iter().all(|&x| x == 0));
        b.spare_mut()[..5].copy_from_slice(b"hello");
        b.set_len(5);
        assert_eq!(&b[..], b"hello");
        b.set_len(3);
        b.zero_tail(8);
        assert_eq!(b.head(8), b"hel\0\0\0\0\0");
    }

    #[test]
    fn mode_roundtrip() {
        for m in [UsbMode::Off, UsbMode::Auto, UsbMode::Always] {
            assert_eq!(UsbMode::from_i32(m.to_i32()), Some(m));
        }
        assert_eq!(UsbMode::from_i32(9), None);
    }
}
