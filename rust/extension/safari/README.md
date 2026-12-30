# Empaquetado para Safari (macOS)

Esta extensión usa Manifest V3 y APIs compatibles con Safari Web Extensions.

## Requisitos
- macOS con Xcode 15 o superior.
- Bundle compilado de Chromium (`extension/dist/chromium/`).

## Pasos
1. Compila la extensión desde `extension/`:
   ```bash
   npm ci
   npm run build
   ```
2. Convierte el bundle a un proyecto Xcode:
   ```bash
   xcrun safari-web-extension-converter extension/dist/chromium \
     --app-name "Nexus Download Manager Extension" \
     --bundle-identifier com.nexusdm.safari-extension \
     --no-open
   ```
3. Abre el proyecto generado en Xcode, configura firma de desarrollo y activa la extensión en **Safari → Ajustes → Extensiones**.
4. Registra el host nativo con:
   ```bash
   nexusdm install-browser-hosts
   ```
   (Host name: `com.nexusdm.bridge`).
