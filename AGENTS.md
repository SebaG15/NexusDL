# Perfil del Proyecto Aria2DM

## Reglas de Arquitectura
- **Backend**: Python 3.12+ (Asyncio).
- **Comunicación**: JSON-RPC 2.0 sobre WebSockets (Localhost + Token).
- **UI**: PySide6 / QML (Independiente del Core).
- **Sidecars**: Prohibido el uso de `shell=True`. Detección dinámica y Lazy Lifecycle (arrancar daemons solo bajo demanda y cerrarlos tras inactividad).
- **Sanitización**: Seguir estrictamente RFC 5987/6266, prevención de path traversal y nombres reservados de Windows (`CON`, `NUL`, `COM1-9`, etc.).

## Perfil PC local vs Nube (Cloud-First)
- **PC local (Linux Mint, Intel Celeron N2805, 2 GB RAM + ZRAM)**: Se usa exclusivamente para editar código y ejecutar verificaciones ligeras (`ruff check .`, `mypy core schemas`, `pytest` del core). **Nunca** instales aquí `PySide6`, `libtorrent`, `curl-cffi`, Node para extensiones ni CMake/compiladores C++/Qt6.
- **GitHub Actions (Nube)**: Todo lo pesado (extras completos, pruebas multiplataforma, `PySide6` con `QT_QPA_PLATFORM=offscreen`, compilación TypeScript de la extensión multi-navegador, empaquetado de instaladores y compilación C++20/Qt6) se ejecuta en la nube de GitHub.

## Notas Técnicas para Hitos Futuros
- **Hito 2 (`NativeDynamicHttpEngine`)**: Incluir **Mirror Racing** (descarga simultánea de espejos) y revalidación estricta de tamaño/`ETag` en `refresh_source()` preservando el bitmap de bytes ya descargados.
- **Hito 3 (`SidecarManager`)**: Lazy Lifecycle real (`aria2c` / `rclone rcd` arrancan bajo demanda y se detienen por inactividad). Cero rutas hardcodeadas.
- **Hito 4 (UI QML)**: QML ultraligero sin blurs/sombras pesadas y con listas virtualizadas (`ListView`/`TableView`), testeable en CI con `QT_QPA_PLATFORM=offscreen`.
- **Hito 4B (Extensión Universal)**: MV3 TypeScript único para Chromium, Gecko (Firefox) y Safari. Intercepción estilo IDM con cookies, referer, headers y sniffer de streams `.m3u8`/`.mpd`.
- **Hito 5 (`docs/CPP_QT6_MIGRATION.md`)**: Priorizar `pwrite`/`io_uring`/IOCP con pre-asignación frente a `mmap` masivo para optimizar memoria en equipos de 2 GB RAM.
- **Sincronización Automática**: Tras cerrar cada hito en verde local, sincronizar con GitHub y revisar los logs de GHA vía MCP de GitHub.
