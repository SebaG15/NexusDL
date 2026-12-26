# Aria2DM v2.0

Gestor de descargas multi-motor de alto rendimiento y bajo consumo de recursos, diseñado con Python 3.12+, arquitectura JSON-RPC 2.0 sobre WebSockets, interfaz ligera PySide6 / QML y extensión universal MV3 para navegadores.

## Arquitectura y Hitos
- **Hito 1**: Core Daemon asíncrono, SQLite WAL con presets (`eco` / `balanced` / `turbo`), Disk I/O seguro con pre-asignación, Scheduler Token Bucket, `SidecarManager` dinámico y servidor RPC WebSocket autenticado.
- **Hito 2**: Motor nativo dinámico HTTP/HTTPS (Work-Stealing, AIMD, Mirror Racing, revalidación ETag/`Content-Length` en `refresh_source()`).
- **Hito 3**: Orquestación multi-motor con adaptadores y `SmartRouter`.
- **Hito 4**: CLI (`aria2dm`) y UI PySide6 / QML ultraligera (`aria2dm-gui`) con mapa de segmentos en tiempo real.
- **Hito 4B**: Extensión universal MV3 (`extension/`) para Chromium, Firefox y Safari con Native Messaging (`com.aria2dm.bridge`).
- **Hito 5**: Empaquetado multiplataforma real `--onedir` (`.deb` Linux, `.zip` Windows, `.dmg` macOS), guía de migración [docs/RUST_AND_CPP_MIGRATION.md](docs/RUST_AND_CPP_MIGRATION.md) y publicación automática en GitHub Releases.

---

## Instalación rápida (Usuarios finales)

Descarga el paquete para tu sistema desde la página de **Releases** (o desde los artefactos del workflow `CI-Build`). Todos los paquetes usan el modo **`--onedir`** de PyInstaller (no `--onefile`) para evitar descomprimir >100 MB en `/tmp` en cada inicio y arrancar más rápido en PCs modestas.

### Linux Mint / Ubuntu / Debian (`.deb`)
```bash
sudo apt install ./aria2dm-2.0.0-linux-x64.deb
```
Esto instala el bundle en `/opt/aria2dm/`, crea los comandos `/usr/bin/aria2dm`, `/usr/bin/aria2dm-gui` y `/usr/bin/aria2dm-bridge`, y agrega el acceso directo e icono al menú de aplicaciones.

*(También hay un paquete portable `aria2dm-2.0.0-linux-x64.tar.gz` si prefieres no instalar `.deb`.)*

### Windows (`.zip`)
1. Descarga `aria2dm-2.0.0-windows-x64.zip`.
2. Descomprímelo en una carpeta fija (ej. `C:\Program Files\Aria2DM` o `%LOCALAPPDATA%\Aria2DM`).
3. Ejecuta `aria2dm.exe` (CLI/daemon), `aria2dm-gui.cmd` (UI) o `aria2dm-bridge.cmd` (Native Messaging).

### macOS (`.dmg`)
1. Abre `aria2dm-2.0.0-macos.dmg`.
2. Copia la carpeta `aria2dm` a `/Applications` o a tu carpeta de usuario.
3. Ejecuta `./aria2dm`, `./aria2dm-gui` o `./aria2dm-bridge`.

### Desde el código fuente
```bash
python3 -m venv .venv
source .venv/bin/activate
pip install -e ".[gui,tls,fast-hash]"
```

---

## Extensión de navegador (Universal MV3)

Los paquetes compilados se generan automáticamente en CI:
- `nexusdl-ext-chromium.zip` — Chrome, Brave, Edge, Opera, Vivaldi:
  1. Descomprime el ZIP en una carpeta permanente.
  2. Abre `chrome://extensions` (o `brave://extensions`, `edge://extensions`, etc.).
  3. Activa **Modo desarrollador** y haz clic en **Cargar descomprimida**.
- `nexusdl-ext-firefox.zip` — Firefox, LibreWolf, Waterfox, Floorp, Zen:
  1. Abre `about:debugging#/runtime/this-firefox`.
  2. Haz clic en **Cargar complemento temporal...** y selecciona el ZIP (o `manifest.json` tras descomprimir).

Luego registra el host nativo (`com.aria2dm.bridge`):
```bash
aria2dm install-browser-hosts --dry-run   # previsualiza
aria2dm install-browser-hosts             # registra en los navegadores detectados
```

---

## Sidecars incluidos (todo en un bundle)

Aria2DM funciona sin dependencias externas para descargas HTTP/HTTPS. Los sidecars van **empacados dentro del bundle** y `aria2dm sidecars` los reporta con `origin: bundled`, sin depender de `PATH`:

- `aria2c` (BitTorrent / metalink) + `libaria2.so.0` (Linux, `rpath $ORIGIN/../lib`)
- `ffmpeg`, `N_m3u8DL-RE` (streams `.m3u8`/`.mpd`), `rclone`, `yt-dlp`, `gallery-dl`

Se verifican en CI los 6 (`--version` / `-version`), `ldd` sin `not found` en Linux, y que cada uno responda desde `bin/` del bundle.

## Baseline de hardware y auto-tuning (RAM + tipo de disco)

El bundle de **Linux se compila con Python 3.12 baseline `x86-64` (máx. SSE4.2 / `x86-64-v2`, sin AVX/AVX2)**, por lo que arranca en cualquier PC Linux/Windows/macOS, desde un Intel Celeron N2805 (2 GB RAM, HDD, sin AVX) hasta equipos de 64 GB + NVMe. CI incluye un gate obligatorio: `objdump` de `get_allocator_unlocked` en `libpython3.12.so.1.0` y `readelf -n` de los `.so` de `_internal/` fallan si aparecen `ymm`/`zmm`/`vzeroupper` o `ISA_1_NEEDED: x86-64-v3`.

El auto-tuning (100% stdlib, cero nuevas dependencias) elige el preset según el hardware, siempre sobrescrito por el usuario en Ajustes/CLI:

| Perfil detectado | Preset | Buffer | Descargas máx. | Comportamiento |
|---|---|---|---|---|
| RAM ≤ 3 GB | `eco` | 8–16 MiB | 1 | Lazy Lifecycle agresivo, menos conexiones iniciales |
| HDD mecánico (cualquier RAM) | `balanced`/`eco` | 16–64 MiB | 1–2 | Flush secuencial agrupado, `.nxpart` en misma partición del destino (rename instantáneo) |
| RAM ≥ 16 GB + SSD/NVMe | `turbo` | 256 MiB | 8 | Máxima concurrencia |

En Linux con RAM ≤ 3 GB se sugiere/aplica `QSG_RENDER_LOOP=basic` para GPUs antiguas (Intel Bay Trail).

Pesos reales de referencia (v2.0.0-beta.3, `--onedir`):
- `PySide6` ≈ 440 MB del bundle; tras recortar módulos Qt6 no usados el bundle se reduce significativamente respecto a ~928 MB instalados.
- El daemon en reposo consume muy poca RAM; preset `eco` es el recomendado para equipos de 2 GB RAM.

Para iniciar con preset `eco` en equipos modestos:
```bash
aria2dm daemon --preset eco
```
o dejar que el auto-tuning lo elija automáticamente.

---

## Comandos de uso diario

```bash
aria2dm daemon --preset eco                      # Inicia el Core Daemon (eco | balanced | turbo)
aria2dm add https://example.com/file.iso         # Añade una descarga
aria2dm list                                     # Lista las tareas registradas
aria2dm explain https://example.com/file.iso     # Explica qué motor seleccionaría SmartRouter
aria2dm sidecars                                 # Muestra el estado y versión de los sidecars
aria2dm install-browser-hosts --dry-run          # Simula el registro del host Native Messaging
aria2dm-gui                                      # Abre la interfaz gráfica PySide6 / QML
```

---

## Desarrollo local ligero (PC modesta)

En equipos de recursos ajustados, ejecuta únicamente verificaciones estáticas y tests del core (sin instalar `PySide6`, `libtorrent`, `curl-cffi` ni Node localmente):
```bash
source .venv/bin/activate
ruff check .
mypy core schemas cli.py browser_bridge.py
pytest -v
```
Las pruebas multiplataforma con `PySide6` (`QT_QPA_PLATFORM=offscreen`), la compilación TypeScript de la extensión y el empaquetado nativo `.deb` / `.zip` / `.dmg` se ejecutan en **GitHub Actions**.

## Migración futura a Rust / C++20
Consulta la hoja de ruta completa en [docs/RUST_AND_CPP_MIGRATION.md](docs/RUST_AND_CPP_MIGRATION.md).
