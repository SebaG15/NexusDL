# Empaquetado (Hito R1)

Plantillas con los nombres definitivos de Nexus Download Manager / `ndm`:

- `ndm.desktop` — entrada de escritorio Linux (`Exec=ndm-gui`, `Icon=ndm`).
- `ndm.iss` — plantilla Inno Setup para Windows; el instalador se llamará
  `ndm-3.0.0-windows-x64-setup.exe`.

Los artefactos `.deb` (`ndm_3.0.0_amd64.deb`) y `.dmg`
(`Nexus Download Manager-3.0.0-arm64.dmg`) se generan y firman en el hito de
empaquetado, cuando existan los binarios release definitivos y los sidecars.
No hay claves privadas en el repositorio.
