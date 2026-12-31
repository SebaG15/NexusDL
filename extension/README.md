# Extensión de Nexus Download Manager (`ndm`)

Extensión Manifest V3 para Chromium, Firefox y Safari.

- Nombre: **Nexus Download Manager**
- Host nativo: **`com.ndm.bridge`** (lo implementa el binario `ndm bridge`)
- Firefox: `gecko.id = ndm@ndm.local`
- Chromium: clave pública RSA fija en `manifest.chromium.json`; la clave
  privada nunca se guarda en el repositorio.

## Compilar y probar

```bash
npm ci
npm run typecheck
npm test
npm run build
```

El build genera `dist/ndm-ext-chromium.zip` y `dist/ndm-ext-firefox.zip`.

## Conexión con la app

El popup distingue tres fallos distintos:

1. **Host no encontrado**: el manifiesto Native Messaging `com.ndm.bridge` no
   está registrado en el navegador.
2. **ID no autorizado**: el navegador envía un ID que no está en
   `allowed_origins`; el popup muestra el `runtime.id` real y un botón
   **Copiar ID**.
3. **Daemon no responde**: el host nativo responde, pero el núcleo no está
   disponible.

Las URLs interceptadas se envían como `NativeMessagingMessage` (ver
`../schemas/native_messaging.json`); los nombres sugeridos se sanean como
*basename* en el lado Rust antes de guardar la tarea.
