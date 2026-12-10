//! Extensión de shell de SuperCopier2 (port a Rust de `SC2C++`).
//!
//! Es un *DragDropHandler*: el Explorador lo consulta cuando se **arrastran o pegan**
//! archivos en una carpeta o unidad. La extensión añade «Copiar aquí con SuperCopier2» y
//! «Mover aquí con SuperCopier2» y, si la interceptación está activa y la operación es del
//! Explorador, las pone como acción por defecto: así un arrastre normal o un Ctrl+V acaban
//! en SuperCopier2. Si el programa no está en marcha, la extensión se desactiva sola y el
//! Explorador trabaja como siempre.
//!
//! Va cargada dentro de `explorer.exe`, por lo que **nunca** debe hacer *panic*, bloquearse ni
//! tardar: todo cuerpo de método COM está protegido con `catch_unwind` y las consultas al
//! programa usan tiempos de espera de décimas de segundo.

pub mod logic;

#[cfg(windows)]
mod com;
