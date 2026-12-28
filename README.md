# Ultra Download Manager (UDM) v3.0

Gestor de descargas **100 % Rust + Slint**, nativo por sistema operativo. Esta
rama (`feat/rust-v3`) es la fundación de la v3.0; `main` conserva la v2.0.0-beta.12
en Python/Qt como respaldo.

- Nombre visible: **Ultra Download Manager**
- Slug: **udm**
- Versión del workspace: **3.0.0**
- Licencia: MIT

## Estado: Hito R1 (Fundación + Rename + CI)

Incluido en este hito:

| Pieza | Ruta | Estado |
| --- | --- | --- |
| Core (auto-tune, sanitize, runtime_state, storage SQLite, models, Native Messaging, bridge) | `rust/crates/udm-core` | Listo con tests |
| CLI y host de navegador (`udm hardware`, `udm sidecars`, `udm bridge`) | `rust/crates/udm-cli` | Listo |
| GUI Slint (estilo nativo por OS, claro/oscuro, layout sobrio) | `rust/crates/udm-gui` | Esqueleto R1 |
| Extensión MV3 renombrada y empaquetada | `rust/extension` | Lista |
| Esquemas | `rust/schemas` | Listos |
| CI multiplataforma | `.github/workflows/rust-ci.yml` | Ubuntu, Windows, macOS |
| Plantillas de escritorio/instalador | `rust/packaging` | Plantillas R1 |

Pendiente para hitos siguientes: motor HTTP 100 % Rust (R2), BitTorrent con
`librqbit` (R3), diálogos clásicos de IDM y tabla real (R4), instaladores
firmados `.deb` / `.dmg` / `setup.exe`.

## Rutas de datos

| OS | Datos / configuración | Base de datos |
| --- | --- | --- |
| Linux | `~/.local/share/udm/` | `udm.db` |
| Windows | `%LOCALAPPDATA%\Ultra Download Manager\` | `udm.db` |
| macOS | `~/Library/Application Support/Ultra Download Manager/` | `udm.db` |

La carpeta de descargas es siempre la real del usuario (`dirs::download_dir()`
o `xdg-user-dir DOWNLOAD`); nunca se usa `/Descargas`.

## Compilar y probar

```bash
cd rust
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --release --workspace
```

CPU universal sin AVX: en Linux y Windows la CI compila con
`RUSTFLAGS="-C target-cpu=x86-64"` y valida con `readelf -n` que no se exija
`x86-64-v3`.

### Extensión

```bash
cd rust/extension
npm ci
npm run typecheck
npm test
npm run build   # genera dist/udm-ext-chromium.zip y dist/udm-ext-firefox.zip
```

- Host nativo: `com.udm.bridge` (implementado por `udm bridge`).
- Firefox: `gecko.id = udm@udm.local`.
- Chromium: clave pública RSA fija en `manifest.chromium.json`; ninguna clave
  privada se guarda en el repositorio.

## Política de estilos Slint 1.16+

Desde Slint 1.16, **Fluent** es el estilo por defecto en todas las plataformas
y los demás estilos integrados (`cupertino`, `cosmic`, ...) están en proceso de
deprecación por parte de Slint. UDM 3.0 fija Slint `1.19` y elige el estilo en
`rust/crates/udm-gui/build.rs`:

- Windows → `fluent`
- macOS → `cupertino`
- Linux → `cosmic`

Si una versión futura de Slint elimina `cosmic` o `cupertino`, el mapeo se
cambia a `fluent` en `build.rs`. La paleta siempre respeta el tema claro/oscuro
del sistema mediante `Palette` (`Palette.color-scheme`).

## Auto-tuning dinámico (sin presets capados)

No existen perfiles `eco` / `balanced` / `turbo`. `udm-core::auto_tune` detecta
RAM total/disponible y si el disco es HDD o SSD/NVMe:

- NVMe/SSD con RAM alta: buffers grandes y escritura paralela según CPU y RAM.
- 2 GB de RAM + HDD: buffer máximo seguro (sin swap), un solo escritor y flush
  secuencial agrupado para evitar *disk thrashing*.
- Límite de velocidad manual opcional; por defecto `0 = ilimitado`.

Ver `udm hardware` para el perfil y la configuración calculada.
