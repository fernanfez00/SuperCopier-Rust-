# SuperCopier2 — port a Rust

Port a Rust de **SuperCopier2** (GliGli / SFX Team, GPL-2.0-or-later): motor de copia, interfaz gráfica
(`supercopier-gui.exe`) y herramienta de línea de comandos (`supercopier.exe`). El código Delphi original
sigue intacto en la raíz del repositorio.

## Interfaz gráfica (`supercopier-gui.exe`)

- **Vista de copia** inspirada en la maqueta: tarjetas **Desde → A**, progreso con degradado naranja, velocidad
  en MB/s y KB/s con mini-gráfica, tiempo restante, y la barra de título con el resumen
  («Copiando 1 archivo • 25% • 00:06:18 restante»). Si hay varias copias, una tira superior permite cambiar de una a otra.
- **Pausar/Continuar, Saltar** el archivo actual y **Cancelar**. Pausa/salto funcionan también durante una pregunta.
- **Panel «Ver detalles / Lista de copia»** con cuatro pestañas:
  - **Lista de copia**: tabla Origen · Tamaño · Destino · Estado con selección múltiple (clic, Ctrl, Mayús) y la
    barra de herramientas del SuperCopier2 original: *Subir, Bajar, Al principio, Al final, Añadir archivos/carpeta,
    Quitar, Guardar cola, Cargar cola, Pausar/Reanudar selección*. Se edita **en vivo**, sin parar la copia
    (el archivo que se está copiando queda protegido).
  - **Registro de errores** (se puede guardar a un fichero).
  - **Opciones y reglas**: qué hacer si el archivo existe / si hay un error y el límite de velocidad, cambiables
    mientras copia.
  - **Gráfica de velocidad**: ahora / media / máxima.
- **Guardar y cargar listas de copia** (`.scl`, el mismo formato que SuperCopier2): «Guardar cola» y «Cargar cola» dentro
  de la copia, y «Cargar lista…» en la cabecera para crear una copia nueva desde un fichero. Las listas del original
  se pueden abrir.
- **Límite de velocidad en vivo** (misma escala que SuperCopier2) y opción de límite por defecto.
- **Colisiones y errores** resueltos desde la propia pantalla (omitir, sobrescribir, reanudar, solo si es
  diferente, renombrar el nuevo o el existente, reintentar, dejar para el final, «aplicar a todos»).
- **Arrastrar y soltar** archivos y carpetas sobre la ventana y diálogo «Nueva copia» (copiar/mover).
- **Bandeja del sistema**: al cerrar la ventana sigue funcionando; el icono muestra la velocidad y permite
  abrir/salir. Si hay una pregunta pendiente, la ventana vuelve a aparecer sola.
- **Instancia única**: lo que lance el Explorador se envía a la ventana que ya está abierta.
- **Barra de estado**: versión del motor, copias activas, CPU y RAM del propio programa.
- **Ajustes**: idioma (español/inglés/automático), tema oscuro/claro/sistema, copias simultáneas, acción al
  terminar, bloque de copia, atributos/permisos NTFS, patrones de renombrado, inicio con Windows.


### Diseño de la ventana (basado en `SuperCopier_Rust.html`)

Ventana compacta de 480 px con barra de título propia (icono, título, subtítulo con el resumen
«Copiando 3 archivos • 64.85 / 190.73 MB • 34%», botones *Nueva / Pegar / Ajustes / Acerca de*, minimizar y cerrar),
píldoras **Desde → A**, tarjeta con la barra del archivo en curso (con tirador luminoso) y la barra del progreso total
(degradado coral → ámbar), velocidad con mini-gráfica, controles **Pausar / Saltar / Cancelar** y el botón
**Mostrar/Ocultar detalles**, que despliega el cajón con las pestañas *Lista de copia, Registro de errores, Opciones y
reglas* y *Gráfica de velocidad*. Hay tema oscuro (por defecto), claro y del sistema; en Ajustes se puede usar la barra
de título de Windows en lugar de la propia.


### Copias al mismo destino (como en el SuperCopier2 original)

Si ya hay una copia en marcha (o en cola) hacia **la misma carpeta de destino** y del mismo tipo (copiar o mover), los
archivos nuevos —los que arrastres, pegues, añadas con «Nueva copia» o intercepte el Explorador— **se añaden a su lista
de copia** en vez de abrir otra copia. Aparece el aviso «Añadido a la cola de la copia en curso hacia YUNI 2 (G:)» y la
lista, el total y el tiempo restante se actualizan. Un destino distinto abre una copia aparte (se ven como pestañas
con el nombre de la unidad y su % total).

La cabecera muestra el **nombre de la unidad de destino** (etiqueta y letra, p. ej. «YUNI 2 (G:)») y el **% total**:
«51% • Copiando a YUNI 2 (G:)». En la tarjeta, el total copiado aparece en grande («1.35 GB copiados de 3.68 GB»).

### Uso desde el Explorador (sustituto del «secuestro» de copias del original)

Windows no permite que un programa sin extensión de shell sustituya la copia nativa del Explorador, así que
SuperCopier2 (Rust) se integra así:

1. En **Ajustes → Explorador → Instalar** (o ejecutando `install-shell.cmd`) se añaden, solo para tu usuario y sin
   administrador, las entradas **Copiar con SuperCopier**, **Cortar con SuperCopier** y **Pegar con SuperCopier**.
2. Flujo habitual: selecciona archivos → **Ctrl+C** (o Ctrl+X) en el Explorador → clic derecho en la carpeta de
   destino (o en el fondo de la carpeta) → **Pegar con SuperCopier**. Funciona con cualquier cantidad de archivos.
3. Alternativa: clic derecho sobre los elementos → **Copiar con SuperCopier** (se van acumulando) y luego **Pegar con
   SuperCopier** en el destino. El menú clásico se ve en Windows 11 en **«Mostrar más opciones»**; con más de 15
   elementos seleccionados Windows oculta estas entradas, usa entonces Ctrl+C.

Si mueves la carpeta del programa, vuelve a pulsar **Instalar** para actualizar las rutas.

### Interceptación automática de las copias del Explorador

Port de la extensión de shell de SuperCopier2 (`SC2C++`), escrita en Rust (`shellext/`, `supercopier_shellext.dll`).
Es un *DragDropHandler*: cuando **arrastras o pegas** archivos en una carpeta o unidad, el Explorador la consulta;
SuperCopier2 añade «Copiar aquí / Mover aquí con SuperCopier2» y, si la interceptación está activa, las deja como
acción por defecto, así que el arrastre normal y el Ctrl+V acaban en SuperCopier2.

- **Instalar**: Ajustes → Explorador → *Instalar extensión* (o `install-intercept.cmd`). Se registra solo para tu
  usuario, sin administrador. Para todos los usuarios: `install-intercept-all-users.cmd` como administrador.
  Después, cierra y reabre las ventanas del Explorador.
- **Activar/desactivar** sin desinstalar: casilla *Interceptación activa* en Ajustes.
- Solo actúa si SuperCopier2 está en marcha (usa *Iniciar con Windows*: arranca en la bandeja). Si no lo está, la
  extensión se retira sola y el Explorador copia como siempre.
- Igual que el original: los movimientos dentro del mismo disco no se interceptan (son renombrados instantáneos) y
  tampoco lo que arrastran otros programas (p. ej. 7-Zip).
- Seguridad: la DLL no hace nada por sí misma; solo avisa al programa por un puerto local protegido con un *token*
  del usuario. Todos sus métodos están protegidos contra *panics* y usan esperas de décimas de segundo, para no
  poder bloquear el Explorador.
- **Quitar**: *Quitar extensión* (o `uninstall-intercept.cmd`). Windows puede mantener la DLL cargada hasta
  reiniciar el Explorador o cerrar sesión.
- La carpeta del programa debe conservar `supercopier_shellext.dll` junto al `.exe`. Cada zip lleva la DLL de su
  arquitectura (x64 para Windows de 64 bits).
- Aviso: el comportamiento exacto de Ctrl+V depende de la versión de Windows. Si en tu equipo el pegado no se
  intercepta, el arrastre sí, y siempre queda «Pegar con SuperCopier» del menú contextual.

### Sustituir también al copiador de Arke

Arke trae un **«programa de copia externo»** (Ajustes → Operaciones con archivos) al que
entrega sus copias y movimientos en vez de ejecutarlos con su propio motor. SuperCopier entiende esa forma de
llamada, así que basta con apuntarlo allí:

1. Ejecuta `supercopier-gui --arke-command`: imprime la línea exacta con la ruta de tu `supercopier-gui.exe`.
2. Pégala en Arke, en **Programa de copia externo**. Tiene este aspecto:

   ```text
   "C:\Ruta\supercopier-gui.exe" {op} *{list} {dest}
   ```

3. Listo: copiar y mover desde Arke (Ctrl+V, arrastrar, menús) abre SuperCopier. Si ya hay una copia hacia la
   misma carpeta de destino, los archivos nuevos se añaden a su lista. Los conflictos de nombre los pregunta
   SuperCopier.

Detalles de la forma posicional (`supercopier-gui Copy|Move <ORIGEN|*LISTA>... <DESTINO>`):

- `{op}` es obligatorio para que los **movimientos** también pasen a SuperCopier; sin él Arke los hace por su cuenta.
- `*{list}` (lista en un fichero, una ruta por línea) no tiene límite de tamaño; con `{sources}` las rutas van como
  argumentos y Windows las limita a unos 32 000 caracteres en total. Un origen que empieza por `*` se lee como lista
  (una ruta de Windows no puede empezar por `*`).
- Arke solo entrega rutas locales y de red; las de servidores (SFTP, WebDAV) las sigue copiando él.
- Arke no espera a que termine: la ventana de SuperCopier lleva el progreso, y Arke actualiza sus listados al detectar
  los cambios en disco. Arke no podrá deshacer estas copias (no las hizo él).

### Línea de órdenes de la GUI

```text
supercopier-gui --minimized                       # arranca en la bandeja
supercopier-gui --copy C:\Datos D:\Fotos --to E:\Backup
supercopier-gui --move C:\Descargas\a.iso --to D:\ISOs
supercopier-gui --stage copy "C:\ruta\archivo"    # prepara un elemento
supercopier-gui --paste "D:\Destino"              # pega lo preparado o el portapapeles
supercopier-gui Copy|Move C:\Datos D:\Fotos E:\Backup   # forma posicional (la que usa Arke)
supercopier-gui --arke-command                    # línea para el «programa de copia externo» de Arke
supercopier-gui --install-shell | --uninstall-shell
supercopier-gui --install-intercept [--install-intercept-all-users] | --uninstall-intercept
```

Los ajustes se guardan en `%APPDATA%\SuperCopier2\supercopier.ini` (mismas claves que el original más `Gui.*`).
Requiere OpenGL 2.0 o superior (cualquier PC con drivers gráficos normales).

## Motor y herramienta de consola

### Qué hace el motor

- Copiar y **mover** ficheros y carpetas (recursivo, con carpetas vacías).
- **Reanudar** copias interrumpidas (comprueba tamaño y fecha, como el original).
- **Colisiones**: omitir, sobrescribir, reanudar, sobrescribir si es diferente, renombrar nuevo / renombrar existente
  (con patrones `<name>_New<#>.<ext>`), cancelar. Preguntar o fijar la acción por línea de órdenes.
- **Errores de copia**: omitir, reintentar, dejar para el final de la lista, cancelar.
- **Límite de velocidad** (KB/s) y tamaño de bloque configurable. Lectura y escritura solapadas
  (hilo lector + escritor con cola acotada), equivalente a la E/S asíncrona del original.
- Copia de **atributos** y de **seguridad NTFS** (propietario/DACL/SACL) en Windows.
- Aviso de **espacio libre insuficiente** (Windows).
- Guardar/cargar **listas de copia** en el mismo formato `.scl` de SuperCopier2 (`SC2 CopyList`).
- Configuración en `supercopier.ini` (mismos nombres de clave que el original) y carga de los
  ficheros de idioma `.lng` de `Compil/Languages`.
- Rutas largas (>260) y Unicode los gestiona la biblioteca estándar de Rust en Windows.

### Uso de `supercopier.exe`

```text
supercopier [OPCIONES] <ORIGEN>... <DESTINO>
supercopier [OPCIONES] --load-list <FICHERO.scl>
```

Ejemplos:

```text
supercopier C:\Fotos D:\Copia
supercopier -m --on-collision rename-new C:\Descargas\*.iso E:\ISOs
supercopier --throttle 2048 --buffer 1024 --attributes C:\Datos \\servidor\backup
supercopier --save-list trabajo.scl C:\Datos D:\Backup       # solo prepara la lista
supercopier --load-list trabajo.scl                          # la ejecuta después
```

`supercopier --help` muestra todas las opciones. Código de salida: `0` correcto, `1` hubo errores o se canceló,
`2` error de uso. `Ctrl+C` cancela limpiamente (borra la copia incompleta salvo `--keep-unfinished`).

## Optimizaciones para memorias USB

En **Ajustes → USB** hay un grupo de opciones pensadas para copiar hacia memorias flash. Vienen
desactivadas por defecto (`UsbMode=0`); la opción «Valores recomendados» las deja en modo
automático con los valores de abajo.

| Opción (clave del INI) | Por defecto | Qué hace |
|---|---|---|
| Aplicar (`UsbMode`) | Desactivado | `0` nunca · `1` solo si el destino es una unidad USB/extraíble (se detecta por unidad) · `2` siempre |
| Tamaño del bloque (`UsbBlockKB`) | 4096 | Bloques grandes y secuenciales: lo que mejor escribe una memoria flash |
| Bloques en cola (`UsbQueueDepth`) | 4 | Lectura adelantada: el origen se lee mientras la memoria escribe |
| Escritura directa (`UsbUnbuffered`) | sí | En Windows abre el destino con `FILE_FLAG_NO_BUFFERING \| FILE_FLAG_WRITE_THROUGH` |
| Vaciar caché por archivo (`UsbFlush`) | sí | Si no hay escritura directa, `FlushFileBuffers` al terminar cada archivo |
| Una copia por unidad (`UsbSingleJob`) | sí | La interfaz no lanza dos copias a la vez hacia la misma unidad USB |

Técnicas que se aplican cuando el modo USB está activo:

* **Detección de unidad USB** (Windows): tipo de unidad «extraíble» o bus USB del dispositivo
  (`IOCTL_STORAGE_QUERY_PROPERTY`), lo que incluye discos duros y SSD externos.
* **Bloques de 4 MiB por defecto** con memoria alineada a 4096 bytes y una cola de lectura
  adelantada de varios bloques; los bloques se reutilizan en vez de reservarse de nuevo.
* **E/S directa** al destino: sin pasar por la caché del sistema, con escrituras alineadas a
  sector. La última escritura de cada archivo se rellena con ceros y el archivo se recorta a su
  tamaño real. Al reanudar, se retrocede al sector anterior para mantener la alineación. Si el
  destino no admite E/S directa, se abre de forma normal.
* **Pista de lectura secuencial** en el origen (`FILE_FLAG_SEQUENTIAL_SCAN`).
* **Archivos pequeños sin hilo lector**: un archivo que cabe en un bloque se lee y escribe en el
  mismo hilo (evita crear un hilo por archivo cuando hay miles).
* **Una sola copia por unidad USB** en la interfaz; las copias hacia otras unidades siguen en
  paralelo según «Copias simultáneas».

Memoria usada por copia: tamaño de bloque × (bloques en cola + 2).

## Compilar

Necesitas Rust estable reciente (la GUI usa egui 0.38, que pide Rust 1.95 o superior; el motor y la consola
compilan con 1.75):

```text
cargo build --release --workspace
cargo test --workspace
```

Los ejecutables quedan en `target/release/`: `supercopier(.exe)` y `supercopier-gui(.exe)`.

### Con GitHub Actions

El workflow `.github/workflows/build.yml` se ejecuta en cada *push*, *pull request* o manualmente
(pestaña **Actions → Build (Rust) → Run workflow**):

1. `test`: `cargo fmt --check`, `clippy` y `cargo test` en Windows y Linux.
2. `build-windows`: compila `supercopier-gui.exe` y `supercopier.exe` para x64 y x86 y sube un `.zip` como
   *artifact* (con README, LICENSE, scripts del menú contextual y los idiomas `.lng`).
3. `release`: si subes una etiqueta `v*` (p. ej. `git tag v2.2.0 && git push --tags`) publica una *release*
   con los `.zip`.

## Correspondencia con el código Delphi

| Delphi | Rust |
|---|---|
| `SCCommon.pas` (tipos, `SizeToString`, `PatternRename`, escala de velocidad) | `src/common.rs` |
| `SCWin32.pas`, partes de `SCCommon`/`SCFileList`/`SCDirList` que llaman a Win32, `SCProcessPrivileges.pas` | `src/fsops.rs` (`std` + `windows-sys`) |
| `SCBaseList.pas`, `SCDirList.pas`, `SCFileList.pas` | `src/lists.rs` (punteros → índices; formato `.scl` idéntico) |
| `SCCopier.pas`, `SCAnsiBufferedCopier.pas`, `SCWideUnbufferedCopier.pas`, bucle de `SCCopyThread.Execute` | `src/copier.rs` |
| `SCConfig.pas`, `SCConfigShared.pas` | `src/config.rs` (solo INI) |
| `SCLocEngine.pas` | `src/loc.rs` |
| `SuperCopier2.dpr` | `src/main.rs` (CLI) y `gui/` (interfaz gráfica) |
| `SCCopyForm`, `SCMainForm`, `SCConfigForm`, formularios de colisión/error/espacio | `gui/src/app.rs` (egui) |
| `SCWorkThread*`, `SCBaseListQueue` | `gui/src/job.rs` (hilos + cola de trabajos) |
| `SC2C++/DDShellExt.cpp`, `SC2ShellExt.cpp` | `shellext/` (DLL COM en Rust) + registro en `gui/src/shell.rs` |
| `SCAPI*`, `SCAPIClient.cpp` | `ipc/` (protocolo local con *token*) |

## Lo que NO está portado

- La API entre procesos del original (`SCAPI*.pas`): se sustituye por un protocolo local propio (`ipc/`).
  La extensión de shell `SC2C++` **sí** está portada (ver arriba).
- Los formularios Delphi originales (se rehicieron con egui, no se tradujeron uno a uno), el instalador NSIS
  (`Install/SC2.nsi`), la configuración en el **registro**, el copiador ANSI para Windows 9x y el resto de textos
  de `SCLocStrings` (la GUI trae español e inglés propios; los `.lng` solo aportan unidades y nombres de acciones
  en la consola).
- Las notificaciones emergentes (globos) de la bandeja; los avisos se muestran dentro de la ventana.

## Diferencias de comportamiento

- Los enlaces/uniones a carpetas **no se siguen** al listar (el original podía entrar en bucles); se avisa y se omiten.
- Tras un reintento los contadores de totales no se duplican y las listas cargadas reciben identificadores propios,
  para que "cancelar listado" no borre elementos cargados antes.
- Un patrón de renombrado que no cambia el nombre se corta a los 1000 intentos en vez de colgarse.

Licencia: GPL-2.0-or-later, como el proyecto original.
