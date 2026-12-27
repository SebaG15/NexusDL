#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BUNDLE_DIR="${ROOT_DIR}/dist/aria2dm"
VERSION="${1:-$(python3 -c 'import tomllib; print(tomllib.load(open("pyproject.toml", "rb"))["project"]["version"])')}"
ARCH="${2:-amd64}"
PKG_NAME="aria2dm"
OUT_DEB="${ROOT_DIR}/dist/aria2dm-${VERSION}-linux-x64.deb"
STAGE_DIR="$(mktemp -d)"

cleanup() {
  rm -rf "${STAGE_DIR}"
}
trap cleanup EXIT

if [[ ! -d "${BUNDLE_DIR}" ]]; then
  echo "ERROR: No se encontró el bundle --onedir en ${BUNDLE_DIR}" >&2
  exit 1
fi

echo "Empaquetando ${PKG_NAME} v${VERSION} (${ARCH}) en ${OUT_DEB}..."

# Estructura de destino
mkdir -p "${STAGE_DIR}/DEBIAN"
mkdir -p "${STAGE_DIR}/opt/aria2dm"
mkdir -p "${STAGE_DIR}/usr/bin"
mkdir -p "${STAGE_DIR}/usr/share/applications"
mkdir -p "${STAGE_DIR}/usr/share/icons/hicolor/128x128/apps"

# preinst: en instalación/actualización, detener procesos viejos de /opt/aria2dm
# y reconstruir solo los binarios de la app. No toca datos de usuario:
# configuración, historial (BD), descargas ni sidecars de usuario.
cat > "${STAGE_DIR}/DEBIAN/preinst" <<'EOF'
#!/bin/sh
set -e
if command -v pkill >/dev/null 2>&1; then
  pkill -TERM -f '^/opt/aria2dm/aria2dm( |$)' 2>/dev/null || true
  sleep 1
  pkill -KILL -f '^/opt/aria2dm/aria2dm( |$)' 2>/dev/null || true
fi
rm -rf /opt/aria2dm
# Estado efímero de runtime (no es configuración ni historial).
for f in /run/user/*/runtime_state.json; do
  [ -f "$f" ] && rm -f "$f" || true
done
if [ -n "${SUDO_USER:-}" ] && [ "${SUDO_USER}" != "root" ]; then
  HOME_DIR="$(getent passwd "${SUDO_USER}" 2>/dev/null | cut -d: -f6 || true)"
  if [ -n "${HOME_DIR}" ] && [ -f "${HOME_DIR}/.aria2dm/runtime_state.json" ]; then
    rm -f "${HOME_DIR}/.aria2dm/runtime_state.json"
  fi
fi
exit 0
EOF
chmod 755 "${STAGE_DIR}/DEBIAN/preinst"

# Copiar bundle --onedir completo (incluye bin/, browser-extension/, THIRD_PARTY_NOTICES.txt)
cp -a "${BUNDLE_DIR}/." "${STAGE_DIR}/opt/aria2dm/"

# Permisos de ejecución en binarios empaquetados si existen
if [[ -d "${STAGE_DIR}/opt/aria2dm/bin" ]]; then
  chmod -R a+rX "${STAGE_DIR}/opt/aria2dm/bin"
fi

# Asegurar /opt/aria2dm/lib con libaria2.so.0, libssh2.so.1 y deps no base de aria2c
LIB_DIR="${STAGE_DIR}/opt/aria2dm/lib"
ARIA2C_BIN="${STAGE_DIR}/opt/aria2dm/bin/aria2c"
mkdir -p "${LIB_DIR}"
if [[ -f "${ARIA2C_BIN}" ]]; then
  # 1) Copiar desde vendor/bundle o del sistema si faltan las libs obligatorias
  for lib in libaria2.so.0 libssh2.so.1; do
    if [[ ! -e "${LIB_DIR}/${lib}" ]]; then
      src=""
      if [[ -e "${BUNDLE_DIR}/lib/${lib}" ]]; then
        src="${BUNDLE_DIR}/lib/${lib}"
      else
        src="$(ldconfig -p 2>/dev/null | awk -v n="$lib" '$1==n {print $NF; exit}')"
      fi
      if [[ -n "${src}" && -f "${src}" ]]; then
        cp -L "${src}" "${LIB_DIR}/${lib}"
        echo "  [lib] copiada ${lib}"
      fi
    fi
  done
  # 2) Copiar toda dependencia no base de ldd aria2c
  while read -r libpath; do
    [[ -n "${libpath}" && -f "${libpath}" ]] || continue
    name="$(basename "${libpath}")"
    case "${name}" in
      libc.so*|libm.so*|libpthread.so*|libdl.so*|librt.so*|libgcc_s.so*|libstdc++.so*|ld-linux*|linux-vdso*) continue ;;
    esac
    if [[ ! -e "${LIB_DIR}/${name}" ]]; then
      cp -L "${libpath}" "${LIB_DIR}/${name}"
      echo "  [lib] copiada ${name}"
    fi
  done < <(ldd "${ARIA2C_BIN}" 2>/dev/null | awk '/=>/ {print $3} /^[[:space:]]*\// {print $1}')
  # 3) rpath relativo para que bin/aria2c use lib/ del bundle
  if command -v patchelf >/dev/null 2>&1; then
    patchelf --force-rpath --set-rpath '$ORIGIN/../lib' "${ARIA2C_BIN}"
  fi
  if [[ ! -e "${LIB_DIR}/libaria2.so.0" ]]; then
    echo "ERROR: falta /opt/aria2dm/lib/libaria2.so.0" >&2
    exit 1
  fi
  if ldd "${ARIA2C_BIN}" 2>/dev/null | grep -q 'not found'; then
    echo "ERROR: aria2c tiene dependencias sin resolver:" >&2
    ldd "${ARIA2C_BIN}" >&2
    exit 1
  fi
fi
chmod -R a+rX "${LIB_DIR}"

# Symlinks en /usr/bin
ln -s /opt/aria2dm/aria2dm "${STAGE_DIR}/usr/bin/aria2dm"
ln -s /opt/aria2dm/aria2dm-gui "${STAGE_DIR}/usr/bin/aria2dm-gui"
ln -s /opt/aria2dm/aria2dm-bridge "${STAGE_DIR}/usr/bin/aria2dm-bridge"

# Archivo .desktop e icono
cp "${ROOT_DIR}/packaging/aria2dm.desktop" "${STAGE_DIR}/usr/share/applications/aria2dm.desktop"
if [[ -f "${ROOT_DIR}/extension/icons/icon-128.png" ]]; then
  cp "${ROOT_DIR}/extension/icons/icon-128.png" "${STAGE_DIR}/usr/share/icons/hicolor/128x128/apps/aria2dm.png"
fi

# Tamaño instalado en KiB
INSTALLED_SIZE="$(du -sk "${STAGE_DIR}/opt/aria2dm" | cut -f1)"

# No depende de aria2/ffmpeg/rclone en Depends porque ya van incluidos en /opt/aria2dm/bin/
cat > "${STAGE_DIR}/DEBIAN/control" <<EOF
Package: ${PKG_NAME}
Version: ${VERSION}
Section: net
Priority: optional
Architecture: ${ARCH}
Installed-Size: ${INSTALLED_SIZE}
Maintainer: Aria2DM Maintainers <maintainers@aria2dm.local>
Depends: libc6, libglib2.0-0, libdbus-1-3, libfontconfig1, libfreetype6, libxkbcommon0, libegl1, libgl1, libglx0, libx11-6, libx11-xcb1, libxext6, libxrender1, libxcb1, libxcb-cursor0, libxcb-icccm4, libxcb-keysyms1, libxcb-image0, libxcb-render-util0, libxcb-shm0, libxcb-xkb1, libxcb-glx0
Description: Aria2DM all-in-one multi-engine download manager
 Multi-engine download manager with bundled sidecar engines, dynamic HTTP
 segmentation, smart routing, PySide6/QML UI, and universal browser extension.
EOF

# postinst: registra Native Messaging para el usuario real (SUDO_USER) si existe, sin romper root/headless
cat > "${STAGE_DIR}/DEBIAN/postinst" <<'EOF'
#!/bin/sh
set -e
TARGET_USER="${SUDO_USER:-}"
if [ -n "$TARGET_USER" ] && [ "$TARGET_USER" != "root" ] && command -v su >/dev/null 2>&1; then
  su -s /bin/sh "$TARGET_USER" -c "/usr/bin/aria2dm install-browser-hosts >/dev/null 2>&1" || true
fi
exit 0
EOF
chmod 755 "${STAGE_DIR}/DEBIAN/postinst"

# prerm: limpieza ordenada de manifests en desinstalación
cat > "${STAGE_DIR}/DEBIAN/prerm" <<'EOF'
#!/bin/sh
set -e
if [ "$1" = "remove" ] || [ "$1" = "purge" ]; then
  TARGET_USER="${SUDO_USER:-}"
  if [ -n "$TARGET_USER" ] && [ "$TARGET_USER" != "root" ] && command -v su >/dev/null 2>&1; then
    su -s /bin/sh "$TARGET_USER" -c "/usr/bin/aria2dm uninstall-browser-hosts >/dev/null 2>&1" || true
  fi
fi
exit 0
EOF
chmod 755 "${STAGE_DIR}/DEBIAN/prerm"

dpkg-deb --build --root-owner-group "${STAGE_DIR}" "${OUT_DEB}"
ls -lh "${OUT_DEB}"
