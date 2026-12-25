# Guía Maestra de Migración: Rust y C++20/Qt6

Esta guía define una hoja de ruta **gradual y realista** para evolucionar Aria2DM desde Python 3.12+ hacia un binario nativo de ultra bajo consumo de memoria (ideal para equipos de 2 GB RAM), manteniendo compatibilidad total con los contratos y clientes existentes.

---

## 1. Lo que se reutiliza al 100% (sin reescribir)

Gracias a la arquitectura desacoplada por contratos de Aria2DM v2.0, los siguientes componentes permanecen intactos en cualquier migración:

| Componente | Archivo / Ruta | Rol |
| --- | --- | --- |
| Protocolo JSON-RPC 2.0 | `schemas/rpc_protocol.json` | Contratos `ping`, `task.add`, `task.list`, `task.status`, `task.pause`, `task.resume`, `task.cancel`, `task.refresh_source`, `router.explain`, `sidecars.status`, `speed_limit.set`, `preset.set` |
| Native Messaging | `schemas/native_messaging.json` | Framing binario `<I` (uint32 LE) + JSON UTF-8, límite 1 MiB |
| Extensión universal MV3 | `extension/` | Misma extensión TypeScript para Chromium, Firefox y Safari |
| Esquema SQLite WAL | `aria2dm.db` (`core/storage.py`) | Tablas `tasks`, `segments`, `engine_state` con `PRAGMA journal_mode=WAL` |
| Descubrimiento de daemon | `runtime_state.json` (`core/runtime_state.py`) | Archivo atómico (`0600` en POSIX) con `host`, `port`, `token`, `pid`, `version` |
| Sidecars externos | `aria2c`, `ffmpeg`, `yt-dlp`, `N_m3u8DL-RE`, `rclone`, `gallery-dl` | Misma invocación sin `shell=True` y ciclo de vida *Lazy* |
| Suite de paridad HTTP | `tests/mock_http_server.py` | Servidor de pruebas para validar Range, ETag, Mirror Racing, Work-Stealing y reanudación |
| Interfaz QML | `qml/` | Reutilizable íntegra en la Ruta 2 (C++20 / Qt6) |

---

## 2. Ruta 1 (Recomendada para 1 desarrollador): Migración gradual a 100% Rust

Rust ofrece seguridad de memoria sin recolector de basura, binarios estáticos pequeños (~5–15 MB frente a bundles Python/PySide6) y excelente ergonomía para un solo desarrollador usando `cargo`.

### Stack recomendado
- **Runtime asíncrono**: `tokio` (multi-thread o `current_thread` en modo `eco`).
- **HTTP/TLS**: `reqwest` o `hyper` + `rustls` (con soporte opcional de impersonación TLS si se requiere).
- **Hashing rápido**: `blake3` (SIMD nativo, mínimo consumo de RAM).
- **Persistencia**: `rusqlite` (feature `bundled` opcional) con `PRAGMA journal_mode=WAL`.
- **BitTorrent**: `librqbit` (opcional bajo feature flag `torrent`).
- **CLI**: `clap` (derive).
- **UI nativa**: `Slint` (`.slint`, concepto muy similar a `QML`) o `Iced` (arquitectura Elm en Rust puro).

### Etapas de migración

#### Etapa 1 — Motor HTTP crítico vía `PyO3` / `maturin`
Reemplaza únicamente el hot-path de red + escritura en disco (`NativeDynamicHttpEngine`) manteniendo el resto en Python.
- Compilar en **GitHub Actions** (nunca en PCs de 2 GB RAM) usando `Swatinem/rust-cache`.
- Validar paridad contra `tests/mock_http_server.py`:
  - Work-Stealing y AIMD.
  - Mirror Racing con selección por latencia/throughput.
  - Revalidación estricta de `Content-Length` / `ETag` en `refresh_source()` preservando el bitmap descargado.

#### Etapa 2 — Daemon `aria2dm-core` completo
Reescribe `core/` en Rust exponiendo el mismo servidor WebSocket JSON-RPC 2.0 y escribiendo `runtime_state.json` de forma atómica.
- La UI PySide6/QML (`ui_qt/`), el CLI Python y la extensión `extension/` siguen funcionando sin cambios.
- Verificar paridad ejecutando `tests/test_runtime_rpc.py` contra el daemon Rust.

#### Etapa 3 — CLI y Native Messaging Host en un único binario
Un solo binario `aria2dm` con subcomandos (`daemon`, `add`, `list`, `explain`, `sidecars`, `install-browser-hosts`) y modo `bridge` (framing `<I` sobre `stdin`/`stdout` en modo binario).
- Arranque instantáneo (<10 ms) y ~5–12 MB de RSS en modo `eco`.

#### Etapa 4 — UI nativa ligera (`Slint` o `Iced`)
Sustituye `PySide6`/`QML` por una UI compilada en Rust puro:
- `Slint`: sintaxis declarativa equivalente a QML, soporte de listas virtualizadas y bajo consumo de GPU (ideal para gráficos integrados antiguos como Intel Bay Trail).
- `Iced`: alternativa 100% Rust con renderizador `tiny-skia` por software cuando no hay aceleración hardware.

### Esqueleto de workspace `Cargo.toml`

```toml
[workspace]
resolver = "2"
members = [
    "crates/aria2dm-core",
    "crates/aria2dm-http",
    "crates/aria2dm-cli",
    "crates/aria2dm-bridge",
    # Opcional etapa 1:
    # "crates/aria2dm-py",
    # Opcional etapa 4:
    # "crates/aria2dm-ui",
]

[workspace.package]
version = "2.0.0"
edition = "2021"
license = "MIT"

[workspace.dependencies]
tokio = { version = "1", features = ["rt-multi-thread", "macros", "fs", "io-util", "signal", "sync", "time"] }
serde = { version = "1", features = ["derive"] }
serde_json = "1"
clap = { version = "4", features = ["derive"] }
blake3 = "1"
rusqlite = { version = "0.32", features = ["bundled"] }
```

### Workflow de GitHub Actions con caché Rust (`Swatinem/rust-cache`)

```yaml
name: Rust-CI

on:
  push:
    paths:
      - "Cargo.toml"
      - "Cargo.lock"
      - "crates/**"
  pull_request:
    paths:
      - "Cargo.toml"
      - "Cargo.lock"
      - "crates/**"
  workflow_dispatch:

jobs:
  check-rust:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - uses: dtolnay/rust-toolchain@stable
        with:
          components: clippy, rustfmt
      - uses: Swatinem/rust-cache@v2
      - run: cargo fmt --all -- --check
      - run: cargo clippy --workspace --all-targets -- -D warnings
      - run: cargo test --workspace
```

---

## 3. Ruta 2: Rust Core + C++20/Qt6 UI (o C++20/Qt6 directo)

Esta ruta tiene sentido si la prioridad máxima es **reutilizar la carpeta `qml/` intacta** con Qt6 nativo.

### Componentes clave
- **UI**: Qt6 Quick / QML existente (`qml/Main.qml`, `SegmentMap.qml`, `Theme.qml`, `qml/Dialogs/*`) con `QSG_RENDER_LOOP=basic` en GPUs modestas.
- **Red (si es C++20 puro)**: `libcurl` (multi interface) para HTTP/2 y Range requests.
- **BitTorrent**: `libtorrent-rasterbar` nativo.
- **E/S de disco para equipos de 2 GB RAM**:
  - **Priorizar `pwrite` / `io_uring` (Linux) / IOCP (Windows) con pre-asignación** (`posix_fallocate` / `SetFileInformationByHandle`) en lugar de `mmap` masivo.
  - Motivo: `mmap` de archivos grandes (ej. ISOs de 4–10 GB) presiona la caché de páginas del kernel y el page-fault path en sistemas con poca RAM y ZRAM, generando latencia y thrashing. Con `pwrite` + buffers acotados (`eco`: 16 MiB, `balanced`: 64 MiB), el RSS se mantiene predecible.

### Opciones de integración Rust Core ↔ Qt6 UI
1. **IPC local JSON-RPC sobre WebSocket (Recomendada)**:
   - Cero acoplamiento ABI entre Rust y C++.
   - Compilación independiente y depuración sencilla.
   - Permite correr el daemon headless en segundo plano sin abrir la ventana Qt6.
2. **`CXX-Qt` + `Corrosion`**:
   - Integra un crate Rust dentro de CMake (`Corrosion`) exponiendo `QObject` / `QAbstractListModel` directamente a QML.
   - Útil si se requiere un único ejecutable sin socket local, a costa de un pipeline de build más complejo.
3. **`Qt Bridge for Rust` (experimental / preview-beta)**:
   - Alternativa oficial emergente del ecosistema Qt. **Estado actual: preview/beta** — evaluar estabilidad y soporte de plataforma antes de adoptarla en producción.

---

## 4. Criterios de paridad antes de retirar el backend Python

Cualquier reescritura (Ruta 1 o Ruta 2) debe pasar la misma verificación de contrato antes de sustituir a la versión Python:
1. Compatibilidad total con `schemas/rpc_protocol.json` y `schemas/native_messaging.json`.
2. Apertura y migración sin pérdida de una base `aria2dm.db` existente en modo WAL.
3. Consumo de memoria en reposo inferior al bundle Python/PySide6 y preset `eco` funcional en 2 GB RAM.
4. Pruebas contra `tests/mock_http_server.py` (reanudación, Mirror Racing, Work-Stealing y `refresh_source`).
5. Empaquetado nativo verificable en Linux (`.deb`), Windows (`.zip`) y macOS (`.dmg`) desde GitHub Actions.
