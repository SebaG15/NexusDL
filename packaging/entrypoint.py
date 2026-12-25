"""Dispatcher único para el bundle --onedir de Aria2DM.

Permite exponer tres puntos de entrada (aria2dm, aria2dm-gui y aria2dm-bridge)
compartiendo una sola carpeta _internal/ sin triplicar el peso del paquete.
"""
from __future__ import annotations

import sys
from pathlib import Path


def _pop_mode_flag(argv: list[str]) -> str | None:
    """Extrae y elimina --aria2dm-mode <modo> de argv si está presente."""
    if len(argv) >= 3 and argv[1] == "--aria2dm-mode":
        mode = argv[2].strip().lower()
        del argv[1:3]
        return mode
    for idx, arg in enumerate(argv[1:], start=1):
        if arg.startswith("--aria2dm-mode="):
            mode = arg.split("=", 1)[1].strip().lower()
            del argv[idx]
            return mode
    return None


def _detect_mode(argv: list[str]) -> str:
    explicit = _pop_mode_flag(argv)
    if explicit in {"cli", "gui", "bridge"}:
        return explicit

    exe_stem = Path(argv[0]).stem.lower() if argv else ""
    if "bridge" in exe_stem:
        return "bridge"
    if "gui" in exe_stem:
        return "gui"
    return "cli"


def main() -> int:
    mode = _detect_mode(sys.argv)

    if mode == "bridge":
        from browser_bridge import main as bridge_main

        bridge_main()
        return 0

    if mode == "gui":
        from ui_qt.main import main as gui_main

        return int(gui_main() or 0)

    from cli import main as cli_main

    cli_main()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
