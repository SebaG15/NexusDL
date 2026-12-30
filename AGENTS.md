# AGENTS.md — Nexus Download Manager (nexusdm) v3.0

Reglas para trabajar en la rama `feat/rust-v3`:

1. **Solo Rust + Slint.** No agregar Python, Qt/QML ni Node al runtime de la app.
   Node solo se usa para compilar/probar la extensión MV3.
2. **Nombres canónicos:** app visible `Nexus Download Manager`, slug `nexusdm`,
   binarios `nexusdm` (CLI/bridge) y `nexusdm-gui`, extensión `nexusdm-ext-*.zip`, host
   nativo `com.nexusdm.bridge`, gecko id `nexusdm@nexusdm.local`, BD `nexusdm.db`. Nunca
   reintroducir `Aria2DM` ni `NexusDL` en esta rama.
3. **Sin límites artificiales:** prohibido agregar presets `eco`/`balanced`/`turbo`.
   El auto-tuning (`nexusdm-core/src/auto_tune.rs`) es dinámico; el límite de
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
   - `nexusdm bridge` escribe **solo** frames `<I`+JSON en stdout; todo log va a
     stderr o archivo.
   - La GUI usa `runtime_state::acquire_single_instance`.
6. **CPU universal:** en Linux/Windows compilar con
   `RUSTFLAGS="-C target-cpu=x86-64"`; nunca `native`. La CI valida con
   `readelf -n` que no se exija `x86-64-v3`.
7. **UI:** sin emojis, sin neón/glow, sin tarjetas gigantes ni marketing. Iconos
   SVG monocromos de 16 px, toolbar compacta, árbol de categorías compacto,
   tabla densa de 26–30 px con líneas de 1 px, barra de estado inferior.
   Respetar el tema claro/oscuro del sistema con `Palette`.
8. **Estilos Slint:** política 1.16+ documentada en `README.md`; Windows
   `fluent`, macOS `cupertino`, Linux `cosmic`.
9. **Claves:** nunca commitear `.pem`, `.key` ni claves privadas. La clave
   pública RSA de Chromium vive en `rust/extension/manifest.chromium.json`.
10. **Supabase/estado:** no tocar `main` ni los tags de betas v2 desde esta
    rama. No ejecutar renombrados del repositorio sin confirmación del usuario.
