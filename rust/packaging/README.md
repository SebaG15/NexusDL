# Empaquetado (Hito R1)

Plantillas con los nombres definitivos de Ultra Download Manager / `udm`:

- `udm.desktop` — entrada de escritorio Linux (`Exec=udm-gui`, `Icon=udm`).
- `udm.iss` — plantilla Inno Setup para Windows; el instalador se llamará
  `udm-3.0.0-windows-x64-setup.exe`.

Los artefactos `.deb` (`udm_3.0.0_amd64.deb`) y `.dmg`
(`Ultra Download Manager-3.0.0-arm64.dmg`) se generan y firman en el hito de
empaquetado, cuando existan los binarios release definitivos y los sidecars.
No hay claves privadas en el repositorio.
