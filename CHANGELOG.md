# Changelog de Aria2DM

## [v2.0.0-beta.3] — Cierre de ciclo (pre-release)

### Correcciones críticas
- **Eliminado `SIGILL` en `libpython3.12.so.1.0` en CPUs baseline `x86-64` (sin AVX).**
  - El job `package` de Linux ya **no** usa Python `x86-64-v3` de `uv`/`python-build-standalone`. Se instala `python3.12 python3.12-venv python3.12-dev patchelf binutils` vía `apt-get` y se crea el venv con `/usr/bin/python3.12 -m venv` (baseline `x86-64`, compatible desde SSE2).
  - Gate obligatorio en CI tras construir el bundle Linux:
    1. `objdump -d` de `get_allocator_unlocked` en `_internal/libpython3.12.so.1.0`: si aparece `ymm`/`zmm`/`vzeroupper`, el job falla.
    2. `readelf -n` de los `.so` principales de `_internal/` (`libpython`, `pydantic_core`, `curl_cffi`, `libtorrent`, `blake3`, `PySide6`): si alguno declara `ISA_1_NEEDED: x86-64-v3`, el job falla.
- **Sidecars dentro del paquete.**
  - Linux `aria2c`: se copian `libaria2.so.0` y las librerías no base de `ldd` (excluyendo glibc base, enlazador, etc.) dentro de `lib/` del bundle y se aplica `patchelf --set-rpath '$ORIGIN/../lib'` a `bin/aria2c`.
  - `gallery-dl` incluido en Linux y Windows (binario standalone oficial) y en macOS como módulo Python + wrapper funcional (se elimina el warning `Failed to bundle gallery-dl on macos`).
  - Smoke test obligatorio en CI (`package`): los 6 binarios empaquetados (`aria2c`, `ffmpeg`, `N_m3u8DL-RE`, `rclone`, `yt-dlp`, `gallery-dl`) con `--version`/`-version`, `ldd` sin `not found` en Linux, y `aria2dm sidecars` reportando `origin: bundled` sin depender de `PATH`.
- macOS: el artefacto `.dmg` se etiqueta con su arquitectura real (ej. `macos-arm64.dmg` en Apple Silicon); se documenta que no hay build Intel `x86_64` por defecto en `macos-latest`.

### Adelgazamiento del paquete
- `packaging/aria2dm.spec` y `packaging/build_bundle.py` excluyen módulos/datos Qt6/PySide6 no usados (`QtWebEngine*`, `Qt3D*`, `QtQuick3D*`, `QtPdf*`, `QtCharts*`, `QtDataVisualization*`, `QtMultimedia*`, `QtBluetooth*`, `QtNfc*`, `QtSensors*`, `QtPositioning*`, `QtLocation*`, `QtSql*`, `QtTest*`, `QtDesigner*`, `QtHelp*`, `QtRemoteObjects*`, `QtScxml*`, `QtSpatialAudio*`, `QtTextToSpeech*`, `QtVirtualKeyboard*`, `QtWebSockets*`, `QtWebChannel*`), preservando `QtCore`, `QtGui`, `QtQml`, `QtQuick`, `QtQuickControls2`, `QtQuickLayouts`, `QtWidgets`, `QtNetwork`, `QtSvg`, `QtOpenGL` y plugins mínimos (`platforms`, `imageformats`, `xcbglintegrations`).
- No se copia `ffplay`; `strip --strip-unneeded` seguro de los binarios sidecar standalone.
- Log de CI con `du -h --max-depth=2` del bundle antes de empaquetar el `.deb`.
- `aria2dm-gui --offscreen --smoke-test` con 0 errores QML tras el recorte.

### Auto-tuning de hardware (RAM + HDD vs SSD/NVMe)
- `core/hardware.py` (100% stdlib, cero nuevas dependencias): RAM total (Linux `/proc/meminfo`, Windows `GlobalMemoryStatusEx` vía `ctypes`, macOS `sysctl hw.memsize`) y detección de disco rotacional vs SSD/NVMe (Linux `/sys/block/<dev>/queue/rotational` resolviendo mountpoint; fallback seguro en Windows/macOS/VMs).
- `core/main.py`: auto-tuning del preset si el usuario no lo especifica (RAM ≤ 3 GB → `eco`; HDD → flush secuencial agrupado, 1–2 descargas simultáneas, `.nxpart` misma partición; SSD/NVMe + ≥16 GB → `turbo`). Siempre overridable por el usuario en Ajustes/CLI.
- `ui_qt/main.py`: en Linux con RAM ≤ 3 GB se aplica/sugiere `QSG_RENDER_LOOP=basic` para GPUs antiguas (Intel Bay Trail).
- `tests/test_hardware_tuning.py`: 2 GB + HDD, 8 GB + SSD, 32 GB + NVMe (monkeypatch).

### Higiene de CI, pre-release y paridad Rust v3
- `prerelease: ${{ contains(github.ref_name, '-') }}` en el job `release` (`v2.0.0-beta.3` = pre-release; `v2.0.0` = Latest estable automáticamente).
- `PRAGMA user_version = 1` en `core/storage.py`.
- `schemas/rpc_protocol.json` y `schemas/native_messaging.json` coinciden con los modelos pydantic (generados vía `schemas/contracts.py` y verificados por tests).
- `docs/RUST_AND_CPP_MIGRATION.md`: "Checklist de Paridad v2.0 → v3.0 (Rust + Slint)" (`target-cpu=x86-64`, `PRAGMA user_version = 1`, `runtime_state.json`, contratos JSON-RPC/Native Messaging, `tests/mock_http_server.py`, pesos/RAM reales de v2.0).
- `README.md` y `CHANGELOG.md`: CPU baseline `x86-64` sin AVX, auto-tuning RAM/HDD, sidecars incluidos, pesos reales.

### Historial conservado
- Hitos 1–5 y `v2.0.0-beta.2` permanecen intactos como historial.

---

[v2.0.0-beta.3]: https://github.com/SebaG15/NexusDL/releases/tag/v2.0.0-beta.3
