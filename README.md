# Aria2DM
High-performance multi-engine download manager built with Python 3.12+ and Qt6 (Aria2DM).

## Arquitectura y Hitos
- **Hito 1**: Core Daemon asíncrono, SQLite WAL con perfiles (`eco`/`balanced`/`turbo`), Disk I/O seguro con pre-asignación, Scheduler Token Bucket, SidecarManager dinámico y servidor RPC WebSocket seguro.
- **Hito 2**: Motor nativo dinámico HTTP/HTTPS (Work-Stealing, AIMD, Mirror Racing, refresh de enlaces).
- **Hito 3**: Orquestación multi-motor con adaptadores y SmartRouter.
- **Hito 4**: CLI y UI PySide6 / QML de alto rendimiento (con mapa de bloques en tiempo real).
- **Hito 4B**: Extensión universal multi-navegador (Chromium, Firefox, Safari) con Native Messaging.
- **Hito 5**: Guía de migración a C++20 + Qt6 y automatización CI/CD multiplataforma.

## Guía rápida para GitHub Codespaces / Nube
1. Abre el repo en Codespaces o GitHub Actions.
2. El entorno se configura automáticamente mediante `.devcontainer`.

## Desarrollo Local Ligero (PC Modesta)
En equipos de recursos ajustados, ejecuta exclusivamente verificaciones estáticas y tests del core:
```bash
# Activar entorno virtual
source .venv/bin/activate

# Verificaciones y tests
ruff check .
mypy core schemas
pytest -v
```
*(Las compilaciones pesadas, PySide6 y empaquetados corren automáticamente en GitHub Actions).*
