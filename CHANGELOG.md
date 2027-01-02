# Changelog

## [3.0.0] — Rama `feat/ndm-tauri` (Obsidian Blue · Tauri v2 + Rust)

### Añadido

- **GUI Tauri v2 (`ndm-gui`)** con frontend Vanilla TypeScript + Vite + CSS
  100 % offline y CSP-safe, tema **Obsidian Blue** claro/oscuro, acentos azules
  personalizables, animaciones solo GPU y respeto a `prefers-reduced-motion`.
- **Vistas completas**: Cola de descargas y Sin descargas; Nueva/Confirmar
  descarga con aviso HTML tipo MediaFire y hash opcional SHA-256/BLAKE3/MD5;
  Progreso con sparkline, 8 conexiones simultáneas con leyenda y tabla de
  segmentos; Ajustes en 5 pestañas; Refrescar enlace; Apagado programado de
  30 s cancelable. Lista virtualizada, drag & drop de URLs y `.torrent`, swipe
  horizontal, quick actions, menú contextual y atajos Ctrl+N/Ctrl+F/Espacio/Supr/Esc.
- **Responsive real**: 3 columnas con inspector en vivo a partir de 1180 px;
  sin inspector y sidebar compacta por debajo; toolbar compacta sin recortes
  desde 640×420.
- **Transparencia adaptativa** con `window-vibrancy` 0.9+: liquid glass en
  macOS 26+, vibrancy en macOS anteriores, Mica/Acrylic/Blur en Windows y
  `apply_wayland_blur` en Linux Wayland compatible; fallback sólido `#111318`
  en X11/Xfce, equipos con 4 GB o menos, modo Ligero o `prefers-reduced-motion`.
- **Ajuste Efectos visuales** (Automático/Completo/Ligero), detección real de
  tema oscuro en Windows, macOS y Linux (incluido Linux Mint Xfce) y quirk
  `WEBKIT_DISABLE_DMABUF_RENDERER=1` antes de GTK/WebKitGTK.
- **Proxy real global** (Sin proxy / Sistema / HTTP / HTTPS / SOCKS5) en
  reqwest y sidecars (`ndm-core/src/proxy.rs`).
- **Escritorio**: single-instance, tray con menú completo, selector nativo de
  carpetas, monitor opcional de portapapeles, autostart y auto-registro
  silencioso de `com.ndm.bridge` en `.deb`, Inno Setup y primer arranque.
- **Extensión universal Obsidian Blue**: popup claro/oscuro con Icono #1,
  estado real y Copiar ID, toggles, Detectados + Descargar todo (N) con ✓,
  mini-cola «En curso» vía `com.ndm.bridge` (`type=queue`), ajustes rápidos y
  botón flotante minimalista sobre `<video>`.
- **CI `ndm-release`**: Linux (Ubuntu 22.04, `.deb` + AppImage + portable),
  Windows (Setup EXE + portable), macOS Universal (`.dmg` + portable),
  extensión, capturas reales Playwright en el artefacto `ndm-screenshots`,
  gates `readelf -n` sin `x86-64-v3` y GLIBC <= 2.35.

## [3.0.0] — Rama `feat/rust-v3` (Hito R1: Fundación + Rename + CI)

### Añadido

- **Workspace Rust** (`rust/`) con tres crates: `ndm-core`, `ndm-cli` y
  `ndm-gui`, versión `3.0.0`, edición 2021, Rust mínimo 1.95.
- **`ndm-core`**:
  - `auto_tune`: detección de RAM total/disponible y disco HDD/SSD/NVMe, con
    buffers grandes y escritura paralela en NVMe/SSD y flush secuencial agrupado
    en HDD. Sin presets capados; límite de velocidad manual `0 = ilimitado`.
  - `sanitize`: nombre siempre como *basename*, nombres reservados de Windows,
    caracteres prohibidos y recorte seguro con extensión.
  - `runtime_state`: escritura atómica con permisos `0600` en POSIX,
    validación de `expected_pid`, bloqueo de instancia única y detección de PID
    vivo.
  - `storage`: SQLite embebido con WAL, `PRAGMA user_version = 1`,
    `integrity_check` y respaldo automático `ndm.db.corrupt-*`.
  - `native_messaging`: framing `<I` + JSON con límite de 1 MiB.
  - `bridge`: ping y encolado de descargas con saneamiento de nombre.
  - `paths`: `~/.local/share/ndm`, `%LOCALAPPDATA%\Nexus Download Manager`,
    `~/Library/Application Support/Nexus Download Manager`, BD `ndm.db`.
  - `sidecars`: lista base (`yt-dlp`, `N_m3u8DL-RE`, `ffmpeg`, `rclone`,
    `gallery-dl`, `aria2c`) con detección en `PATH`.
- **`ndm` (CLI + host nativo)**: `--version`, `hardware`, `sidecars`,
  `--json` y `bridge` (stdout solo con frames; logs a stderr).
- **`ndm-gui` (Slint 1.19)**: estilo nativo por OS en `build.rs` (Windows
  `fluent`, macOS `cupertino`, Linux `cosmic`), paleta del sistema claro/oscuro
  con `Palette`, ventana 1080×680 (mínimo 900×580), toolbar compacta con iconos
  SVG monocromos de 16 px, árbol de categorías, tabla densa vacía y barra de
  estado con velocidad total, activas, espacio libre real y estado de extensión.
  Bloqueo de instancia única.
- **Extensión MV3** renombrada a Nexus Download Manager / `ndm`: host nativo
  `com.ndm.bridge`, gecko id `ndm@ndm.local`, clave pública RSA fija, zips
  `ndm-ext-chromium.zip` y `ndm-ext-firefox.zip`, popup con diagnóstico de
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
  hito de empaquetado; los nombres y rutas ya usan `ndm` / Nexus Download Manager.
