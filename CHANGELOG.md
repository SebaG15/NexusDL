# Changelog

## [3.0.0] — Rama `feat/rust-v3` (Hito R1: Fundación + Rename + CI)

### Añadido

- **Workspace Rust** (`rust/`) con tres crates: `nexusdm-core`, `nexusdm-cli` y
  `nexusdm-gui`, versión `3.0.0`, edición 2021, Rust mínimo 1.95.
- **`nexusdm-core`**:
  - `auto_tune`: detección de RAM total/disponible y disco HDD/SSD/NVMe, con
    buffers grandes y escritura paralela en NVMe/SSD y flush secuencial agrupado
    en HDD. Sin presets capados; límite de velocidad manual `0 = ilimitado`.
  - `sanitize`: nombre siempre como *basename*, nombres reservados de Windows,
    caracteres prohibidos y recorte seguro con extensión.
  - `runtime_state`: escritura atómica con permisos `0600` en POSIX,
    validación de `expected_pid`, bloqueo de instancia única y detección de PID
    vivo.
  - `storage`: SQLite embebido con WAL, `PRAGMA user_version = 1`,
    `integrity_check` y respaldo automático `nexusdm.db.corrupt-*`.
  - `native_messaging`: framing `<I` + JSON con límite de 1 MiB.
  - `bridge`: ping y encolado de descargas con saneamiento de nombre.
  - `paths`: `~/.local/share/nexusdm`, `%LOCALAPPDATA%\Nexus Download Manager`,
    `~/Library/Application Support/Nexus Download Manager`, BD `nexusdm.db`.
  - `sidecars`: lista base (`yt-dlp`, `N_m3u8DL-RE`, `ffmpeg`, `rclone`,
    `gallery-dl`, `aria2c`) con detección en `PATH`.
- **`nexusdm` (CLI + host nativo)**: `--version`, `hardware`, `sidecars`,
  `--json` y `bridge` (stdout solo con frames; logs a stderr).
- **`nexusdm-gui` (Slint 1.19)**: estilo nativo por OS en `build.rs` (Windows
  `fluent`, macOS `cupertino`, Linux `cosmic`), paleta del sistema claro/oscuro
  con `Palette`, ventana 1080×680 (mínimo 900×580), toolbar compacta con iconos
  SVG monocromos de 16 px, árbol de categorías, tabla densa vacía y barra de
  estado con velocidad total, activas, espacio libre real y estado de extensión.
  Bloqueo de instancia única.
- **Extensión MV3** renombrada a Nexus Download Manager / `nexusdm`: host nativo
  `com.nexusdm.bridge`, gecko id `nexusdm@nexusdm.local`, clave pública RSA fija, zips
  `nexusdm-ext-chromium.zip` y `nexusdm-ext-firefox.zip`, popup con diagnóstico de
  conexión (host ausente, ID no autorizado, daemon caído) y tests de identidad.
- **CI `Rust-CI`**: Ubuntu, Windows y macOS con acciones compatibles con
  Node.js 24, caché `Swatinem/rust-cache`, `RUSTFLAGS=-C target-cpu=x86-64` en
  Linux/Windows, `cargo fmt --check`, `clippy -D warnings`, tests, build release,
  gate `readelf -n` sin `x86-64-v3`, tamaños reales de binarios, smoke test de
  la GUI con captura en Linux headless y job de extensión con typecheck, tests y
  zips.
- **Documentación**: `README.md`, `AGENTS.md`, este `CHANGELOG.md` y
  `rust/packaging` con plantillas `.desktop` e Inno Setup `.iss`.

### Notas

- `main` y `v2.0.0-beta.12` permanecen intactos como respaldo.
- Los instaladores `.deb`, `.dmg` y el `setup.exe` firmado se construyen en el
  hito de empaquetado; los nombres y rutas ya usan `nexusdm` / Nexus Download Manager.
