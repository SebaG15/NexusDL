# AGENTS.md — Nexus Download Manager (ndm) v3.0

Reglas para trabajar en la rama `feat/ndm-tauri`:

1. **Backend 100 % Rust; GUI Tauri v2.** La app de escritorio usa `ndm-gui`
   (Tauri v2 + Rust) con frontend Vanilla TypeScript + Vite + CSS compilado
   (100 % offline, CSP-safe, sin CDN ni Google Fonts). La extensión usa
   Vanilla TypeScript + CSS nativo. No agregar Python, Qt/QML ni frameworks
   pesados al runtime.
2. **Nombres canónicos:** app visible `Nexus Download Manager`, slug `ndm`,
   crates/binarios `ndm-core`, `ndm-cli`, `ndm-gui` y `ndm`; extensión
   `ndm-ext-*.zip`; host nativo `com.ndm.bridge`, gecko id `ndm@ndm.local`,
   BD `ndm.db`, lock `ndm.lock`. Nunca reintroducir `Aria2DM`, `NexusDL`,
   `aria2dm`, `udm` ni `nexusdm`.
3. **Sin límites artificiales:** prohibido agregar presets `eco`/`balanced`/`turbo`.
   El auto-tuning (`ndm-core/src/auto_tune.rs`) es dinámico; el límite de
   velocidad es manual y opcional (`0 = ilimitado`).
4. **Rendimiento real:** work-stealing, AIMD agresivo (solo baja ante 429 o
   throttle), Mirror Racing, `If-Range` solo con ETag fuerte/Last-Modified y
   detección de HTML en lugar de descargar la página.
5. **Lecciones v2 obligatorias:**
   - Todo `filename` se sanitiza como *basename* (`core::sanitize`); `dest_dir`
     va separado. Nunca rutas absolutas en nombres visibles ni en `aria2c`.
   - Carpeta de descargas real del usuario (`dirs::download_dir()` /
     `xdg-user-dir DOWNLOAD`), jamás `/Descargas`.
   - Puerto libre automático (`port = 0`) si el puerto previo está ocupado.
   - `ndm bridge` escribe **solo** frames `<I`+JSON en stdout; todo log va a
     stderr o archivo.
   - La GUI usa `runtime_state::acquire_single_instance_in`.
6. **CPU universal:** en Linux/Windows compilar con
   `RUSTFLAGS="-C target-cpu=x86-64"`; nunca `native`. La CI valida con
   `readelf -n` que no se exija `x86-64-v3` y que GLIBC sea `<= 2.35`.
7. **UI Obsidian Blue:** tokens de `nexusdm_design_system.md` (superficies
   `#0C0E13/#111318/#1A1B21/#1E2025/#282A2F`, borde `#434655`, claro `#F9F9FF`,
   acento `#2563EB`/`#00A6E0`/`#585BE6`/personalizado). Sin emojis, sin neón ni
   glow. Animaciones solo GPU (`transform`, `opacity`, `scaleX`), respetar
   `prefers-reduced-motion`. Motores 100 % invisibles: solo «Componentes
   multimedia» en `Opciones → Avanzado`.
8. **Efectos adaptativos:** transparencia con `window-vibrancy` 0.9+ y fallback
   sólido `#111318` en X11/Xfce/≤4 GB RAM/modo Ligero. El frontend decide
   translúcido u opaco con `effects_active`.
9. **Tauri:** comandos async con `tauri::async_runtime::spawn`; I/O bloqueante
   de disco en funciones sync. `frontendDist: ui/dist`; construir el frontend
   (`npm --prefix rust/crates/ndm-gui/ui run build`) antes de `cargo build`.
10. **Claves:** nunca commitear `.pem`, `.key`, `.env` ni claves privadas. La
    clave pública RSA de Chromium vive en `extension/manifest.chromium.json`.
11. **Ramas:** no tocar `main` ni `archive/python-v2` desde esta rama. No usar
    `push --force`. No renombrar el repositorio sin confirmación del usuario.
