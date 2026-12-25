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

# Copiar bundle --onedir
cp -a "${BUNDLE_DIR}/." "${STAGE_DIR}/opt/aria2dm/"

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

cat > "${STAGE_DIR}/DEBIAN/control" <<EOF
Package: ${PKG_NAME}
Version: ${VERSION}
Section: net
Priority: optional
Architecture: ${ARCH}
Installed-Size: ${INSTALLED_SIZE}
Maintainer: Aria2DM Maintainers <maintainers@aria2dm.local>
Depends: libc6, libglib2.0-0, libdbus-1-3, libfontconfig1, libxkbcommon0, libegl1
Suggests: aria2, ffmpeg, rclone, yt-dlp
Description: Aria2DM high-performance multi-engine download manager
 Lightweight multi-engine download manager with dynamic HTTP segmentation,
 smart routing, PySide6/QML UI, and universal browser extension bridge.
EOF

dpkg-deb --build --root-owner-group "${STAGE_DIR}" "${OUT_DEB}"
ls -lh "${OUT_DEB}"
