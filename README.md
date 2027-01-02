# Nexus Download Manager (`ndm`) v3.0 — Obsidian Blue · Tauri v2 + Rust

Gestor de descargas de escritorio multiplataforma con backend **100 % Rust** (`ndm-core`) y
GUI **Tauri v2** (`ndm-gui`) con frontend Vanilla TypeScript + Vite + CSS **100 % offline**
(tema **Obsidian Blue**, CSP-safe, claro/oscuro, responsive). La extensión de navegador
(`extension/`) comparte los mismos tokens visuales.

- Nombre visible: **Nexus Download Manager**
- Slug / binarios: **ndm** (CLI, daemon y bridge), **ndm-gui** (Tauri v2)
- Crates: `ndm-core`, `ndm-cli`, `ndm-gui`
- Versión: **3.0.0** · Licencia: MIT
- Rama de desarrollo: `feat/ndm-tauri` (no toca `main` ni `archive/python-v2`)

## Estructura

| Pieza | Ruta | Estado |
| --- | --- | --- |
| Motor, daemon JSON-RPC, storage SQLite WAL, proxy, sidecars, bridge, auto-tune | `rust/crates/ndm-core` | Listo con tests |
| CLI y host nativo (`ndm`, `ndm daemon`, `ndm bridge`, `ndm install-browser-hosts`) | `rust/crates/ndm-cli` | Listo |
| GUI Tauri v2 (vibrancy adaptativa, tray, single-instance, tema por SO) | `rust/crates/ndm-gui` | Listo |
| Frontend Obsidian Blue (Vite + TypeScript + CSS) | `rust/crates/ndm-gui/ui` | Listo |
| Extensión universal (Chromium/Firefox/Safari) + zips | `extension/` | Lista |
| Icono maestro y derivados (PNG 16..512, `.ico`, `.icns`, iconos de extensión) | `assets/app-icon.svg`, `assets/icons/` | Listo |
| Empaquetado (`.desktop`, AppStream, Inno Setup) | `rust/packaging/` | Listo |
| CI/CD release (Linux/Windows/macOS + extensión + capturas) | `.github/workflows/ndm-release.yml` | Activo |
| Script de capturas reales (Playwright) | `scripts/screenshots.mjs` | Listo |

## Rutas de datos

| OS | Datos / configuración | Base de datos |
| --- | --- | --- |
| Linux | `~/.local/share/ndm/`, `~/.config/ndm/` | `ndm.db` |
| Windows | `%LOCALAPPDATA%\Nexus Download Manager\`, `%APPDATA%\Nexus Download Manager\` | `ndm.db` |
| macOS | `~/Library/Application Support/Nexus Download Manager/` | `ndm.db` |

Modo portable: un archivo `portable.txt` junto al ejecutable usa `./data/` y `./bin/`.
La carpeta de descargas es siempre la real del usuario (`dirs::download_dir()` /
`xdg-user-dir DOWNLOAD`); nunca `/Descargas`.

## Compilar y probar

```bash
# Frontend (Vite + TypeScript + CSS)
cd rust/crates/ndm-gui/ui
npm ci
npm run typecheck
npm run build          # genera dist/ embebido por Tauri (frontendDist: ui/dist)

# Rust (backend + CLI + GUI Tauri v2)
cd ../../..
cargo test -p ndm-core -p ndm-cli
cargo build --release -p ndm-cli -p ndm-gui
```

En Linux la GUI Tauri necesita `libwebkit2gtk-4.1-dev`, `libgtk-3-dev`,
`libayatana-appindicator3-dev`, `librsvg2-bin`, `patchelf` y `libxdo-dev`.

CPU universal sin AVX: en Linux y Windows la CI compila con
`RUSTFLAGS="-C target-cpu=x86-64"` y valida con `readelf -n` que no se exija
`x86-64-v3` y con `readelf -V` que GLIBC sea `<= 2.35`.

### Extensión

```bash
cd extension
npm ci
npm run typecheck
npm test
npm run build          # genera dist/ndm-ext-chromium.zip y dist/ndm-ext-firefox.zip
```

- Host nativo: `com.ndm.bridge` (lo implementa `ndm bridge`).
- Firefox: `gecko.id = ndm@ndm.local`.
- Chromium: clave pública RSA fija en `manifest.chromium.json`; nunca se guarda
  una clave privada en el repositorio.
- Auto-registro silencioso de `com.ndm.bridge` en `postinst` del `.deb`, en Inno
  Setup y en el primer arranque de `ndm-gui` (Chrome, Chromium, Brave, Edge,
  Vivaldi, Opera, Firefox, LibreWolf, Waterfox, Floorp, Zen).

### Icono maestro

`assets/app-icon.svg` es la única fuente (Icono #1: rayo-flecha azul→cian en aro
fino con nodos, dentro de squircle obsidiana). Con `rsvg-convert` instalado:

```bash
node scripts/generate_app_icons.mjs
```

Regenera `assets/icons/icon-{16,32,48,64,128,256,512}.png`, `assets/icons/ndm.ico`,
`assets/icons/ndm.icns` y `extension/icons/{icon.svg,icon-16.png,icon-32.png,icon-48.png,icon-128.png}`.

## GUI Obsidian Blue (Tauri v2)

- **Superficies**: `#0C0E13`, `#111318`, `#1A1B21`, `#1E2025`, `#282A2F`; borde
  `1px #434655`; tema claro `#F9F9FF`; acento azul personalizable `#2563EB`
  (Eléctrico), `#00A6E0` (Cian), `#585BE6` (Índigo) o personalizado; radios
  8/12/16/20 px; números tabulares.
- **Transparencia adaptativa** con `window-vibrancy` 0.9+:
  - macOS 26+: `apply_liquid_glass`; macOS < 26: `NSVisualEffectMaterial`
    (`macOSPrivateApi: true`; válido fuera de la Mac App Store, no dentro).
  - Windows: Mica → Acrylic → Blur; fallback sólido si falla o Windows antiguo.
  - Linux: `apply_wayland_blur` solo en Wayland con `ext-background-effect-v1`
    (p. ej. KDE Plasma 6.8+); en X11/Xfce, GPU sin soporte, `<= 4 GB RAM`,
    `prefers-reduced-motion` o modo `Ligero` → superficie sólida `#111318`
    sin `backdrop-blur`. La variable `WEBKIT_DISABLE_DMABUF_RENDERER=1` se define
    antes de GTK/WebKitGTK en Linux X11 o GPUs Intel/Nvidia problemáticas,
    respetando siempre el valor del usuario.
- **Ajuste `Efectos visuales`** en `Opciones → General`: Automático (según
  gráfica) / Completo (transparencia y animaciones) / Ligero (sin transparencia
  ni animaciones).
- **Tema** detectado en Windows, macOS y Linux (gsettings, Xfce/Xfconf,
  `~/.config/gtk-3.0/settings.ini`, `GTK_THEME`).
- **Vistas**: Cola de descargas / Sin descargas, Nueva/Confirmar descarga (aviso
  HTML tipo MediaFire, hash opcional SHA-256/BLAKE3/MD5), Progreso (sparkline +
  8 conexiones + tabla de segmentos), Ajustes (General, Carpetas, Red y Cola,
  Navegador, Avanzado), Refrescar enlace y Apagado programado (30 s cancelable).
- **Responsive**: `>= 1180px` 3 columnas (sidebar 240 px + tabla + inspector
  320 px); `< 1180px` oculta el inspector y compacta la sidebar; `< 780px`
  toolbar compacta con tooltips y cero recortes (mínimo `640×420`).
- **Interacción**: lista virtualizada, drag & drop de URLs y `.torrent`, swipe
  horizontal en filas, quick actions en hover, menú contextual, atajos
  `Ctrl+N`, `Ctrl+F`, `Espacio`, `Supr`, `Esc`.
- **Modo demo para capturas**: el frontend usa `MockBackend` sin Tauri y acepta
  `?screen=main|confirm|progress|settings|refresh|shutdown&tab=...&empty=1&theme=dark|light`.

Motor, sidecars, proxy y protocolo interno quedan invisibles en toda la interfaz
principal, los diálogos y la extensión; solo «Componentes multimedia» aparece en
`Opciones → Avanzado`.

## Proxy

`Opciones → Red y Cola` ofrece Sin proxy / Sistema / HTTP / HTTPS / SOCKS5. La
configuración global vive en `ndm-core/src/proxy.rs` y se aplica al transporte
`reqwest` (feature `socks`) y al entorno limpio de sidecars.

## CI/CD y empaquetado

`.github/workflows/ndm-release.yml` (Node.js 24, `Swatinem/rust-cache`):

- **Linux**: `ubuntu-24.04` + `container: ubuntu:22.04` con
  `libwebkit2gtk-4.1-dev`; gates `readelf -n` sin `x86-64-v3` y GLIBC `<= 2.35`;
  `.deb` con `Depends: libwebkit2gtk-4.1-0, libgtk-3-0, libayatana-appindicator3-1 | libappindicator3-1`,
  `AppImage` y `portable.tar.gz`.
- **Windows**: `setup.exe` (Inno Setup) y `portable.zip`.
- **macOS Universal** (`arm64` + `x86_64`): `.dmg` y `portable.zip`.
- **Extensión**: `ndm-ext-chromium.zip` y `ndm-ext-firefox.zip`.
- **Capturas reales** con Playwright/Chromium en el artefacto `ndm-screenshots`.

Los releases solo se publican al crear un tag `v3.*`. El repositorio puede
renombrarse con `gh repo rename Nexus-Download-Manager` cuando el mantenedor lo confirme.
