# Changelog de Aria2DM

## [v2.0.0-beta.11] — Actualización segura que preserva datos personales (pre-release)

### Actualizar sin perder configuración, descargas ni historial
- **Historial en ruta estable**: `core/app_paths.py` guarda `aria2dm.db` en la carpeta de datos de usuario (`~/.local/share/aria2dm`, `%LOCALAPPDATA%\Aria2DM`, `~/Library/Application Support/Aria2DM`). Si hay una BD legada `aria2dm.db` en el directorio actual o en el home, se migra con `sqlite3.backup` y el archivo original se conserva.
- **BD dañada o incompatible**: `core/storage.py` ejecuta `PRAGMA integrity_check`, aparta la base dañada como `aria2dm.db.corrupt-<fecha>` y crea una nueva. Migra columnas faltantes con `ALTER TABLE` sin borrar filas.
- **Daemon de versión anterior**: `runtime_state` guarda la versión real; la GUI detiene el daemon viejo solo si el PID pertenece a Aria2DM y arranca el nuevo sobre la misma BD. `read_runtime_state` tolera `pid` no numérico y borra estados inválidos.
- **Sidecar de usuario dañado**: si falla el sondeo de versión, se ignora sin borrarlo y se usa el sidecar del bundle o del sistema, con aviso en `warning`.
- **`.nxpart` corrupto**: al restaurar se valida la coherencia de segmentos y el tamaño del temporal; si no coincide se descarta el temporal y se reinicia la descarga parcial. Un hash final incorrecto también descarta el `.nxpart` y reinicia el estado.
- **Instaladores**: `.deb` (`preinst`) detiene procesos viejos de `/opt/aria2dm` y reconstruye solo los binarios de la app; Windows (`Inno Setup`) cierra la app y limpia solo carpetas de binarios. No se tocan descargas, historial, configuración ni sidecars de usuario.

---

## [v2.0.0-beta.10] — Ventana QML real y visible (pre-release)

### Bug crítico corregido
- **`aria2dm-gui` no mostraba ventana en Linux**: `qml/Main.qml` tenía como raíz un `Item` (`implicitWidth`/`implicitHeight`), que `QQmlApplicationEngine` carga sin error pero nunca crea una ventana. Ahora la raíz es `ApplicationWindow` con `visible: true`, `width: 800`, `height: 600`, `title: "Aria2DM"` e icono (`qml/icon.png`), conservando `appBridge`, `taskModel` y los diálogos.
- **Smoke test reforzado**: `ui_qt/main.py` exige que la raíz sea `QQuickWindow`, llama a `show()` si hace falta y falla si la ventana no es visible (`isVisible()`). `--offscreen`/`--smoke-test` fijan `QT_QPA_PLATFORM=offscreen` antes de crear `QApplication`.
- **Recorte Qt6 seguro**: `packaging/build_bundle.py` verifica tras el recorte que el bundle conserva `QtQuick.Controls`, `QtQuick.Layouts` y `QtQuick.Window`; `tests/test_ui_qml.py` valida raíz `QQuickWindow` visible, título y tamaño inicial.
- **CI sin warnings de Node.js 20**: actions actualizadas a runtime Node.js 24 (`checkout@v5`, `setup-python@v6`, `setup-node@v5`, `setup-uv@v7`, `upload-artifact@v6`, `download-artifact@v7`, `action-gh-release@v3`).

---

## [v2.0.0-beta.9] — Instalador limpio, mínimo y conectado E2E (pre-release)

### 5 bugs reales corregidos de raíz
- **WebSocket `additional_headers`**: `cli.py`, `browser_bridge.py` y `core/ws_compat.py` usan `additional_headers` (compatible con `websockets` 12–17) y hacen el handshake `auth` real contra el Core Daemon.
- **Linux `/opt/aria2dm/lib/`**: `packaging/build_bundle.py`, `packaging/fetch_sidecars.py` (`vendor/lib/<os>`) y `packaging/build_deb.sh` copian `libaria2.so.0`, `libssh2.so.1` y toda dependencia no base de `ldd aria2c`, aplican `patchelf --set-rpath '$ORIGIN/../lib'` y fallan si falta. `core/sidecars.py` limpia `_MEIPASS` de `LD_LIBRARY_PATH` al lanzar sidecars (restaurando `LD_LIBRARY_PATH_ORIG`) y nunca marca `available: true` si `--version` devuelve `returncode != 0` (detalle en `warning`).
- **yt-dlp en Celeron N2805**: timeout de `--version` de 15 s y `libtorrent.__version__` reportada en `sidecars`.
- **`set_wakeup_fd` en hilo secundario**: `core/main.py` (`run_daemon(..., install_signal_handlers)`) instala señales solo en el hilo principal; `aria2dm-gui` auto-arranca el daemon en segundo plano con `preset=eco` si RAM ≤ 3 GB y 0 warnings.
- **QML `SettingsDialog.qml:14`**: `AppBridge` expone propiedades Qt reales (`Property`) y el binding nunca asigna `undefined` a `QString`; `tests/test_ui_qml.py` exige 0 warnings QML.

### Solo lo necesario
- Exclusión de módulos/traducciones/plugins Qt6 no usados en `packaging/aria2dm.spec` y `packaging/build_bundle.py`; se conservan `QtCore`, `QtGui`, `QtQml`, `QtQuick`, `QtQuickControls2`, `QtQuickLayouts`, `QtWidgets`, `QtNetwork`, `QtSvg`, `QtOpenGL` y plugins mínimos (`platforms`, `imageformats`, `xcbglintegrations`).
- Sin `ffplay`, sin pytest/ruff/mypy ni símbolos debug en sidecars; `Depends:` mínimos en `.deb`.

### E2E real (sin mocks)
- `tests/test_e2e_wiring.py` + smoke E2E en CI `package` sobre el binario empaquetado con `PATH=/usr/bin:/bin`: `ldd` con `libaria2.so.0` dentro del bundle, `otool -L` en macOS, 7 sidecars `available=true`/`origin=bundled`/versión válida, CLI ↔ Daemon ↔ Bridge `<I`, descarga HTTP real con SHA-256, SmartRouter y GUI con 0 warnings QML.

---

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
