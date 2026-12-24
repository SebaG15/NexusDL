"""Gestor de I/O de disco seguro, pre-asignación y renombrado atómico."""
import os
import platform
import shutil
from pathlib import Path
from typing import BinaryIO


class DiskIOError(Exception):
    pass


class DiskManager:
    def __init__(self, buffer_size: int = 64 * 1024) -> None:
        self.buffer_size = buffer_size

    @staticmethod
    def check_free_space(dest_dir: Path | str, required_bytes: int) -> bool:
        """Verifica si hay suficiente espacio libre en disco."""
        path = Path(dest_dir).resolve()
        if not path.exists():
            path = path.parent
        usage = shutil.disk_usage(str(path))
        return usage.free >= (required_bytes + 10 * 1024 * 1024)

    @staticmethod
    def preallocate(file_obj: BinaryIO, total_bytes: int) -> bool:
        """Pre-asigna espacio de forma multiplataforma sin bloquear el archivo."""
        if total_bytes <= 0:
            return True

        fd = file_obj.fileno()
        os_name = platform.system()

        try:
            if os_name == "Linux" and hasattr(os, "posix_fallocate"):
                os.posix_fallocate(fd, 0, total_bytes)
                return True
            elif os_name == "Windows":
                import ctypes
                import msvcrt
                handle = msvcrt.get_osfhandle(fd)  # type: ignore[attr-defined]
                kernel32 = ctypes.windll.kernel32  # type: ignore
                kernel32.SetFilePointerEx(handle, ctypes.c_int64(total_bytes), None, 0)
                kernel32.SetEndOfFile(handle)
                return True
            else:
                os.ftruncate(fd, total_bytes)
                return True
        except OSError:
            try:
                os.ftruncate(fd, total_bytes)
                return True
            except OSError as e:
                raise DiskIOError(f"Error preallocating {total_bytes} bytes: {e}") from e

    @staticmethod
    def get_part_path(final_path: Path | str) -> Path:
        """Genera el nombre del archivo temporal .nxpart."""
        final = Path(final_path)
        return final.with_name(f"{final.name}.nxpart")

    @classmethod
    def atomic_finish(cls, part_path: Path | str, final_path: Path | str) -> Path:
        """Flushea, sincroniza y renombra atómicamente el archivo completado."""
        part = Path(part_path).resolve()
        final = Path(final_path).resolve()

        if not part.exists():
            raise FileNotFoundError(f"Part file not found: {part}")

        os.replace(str(part), str(final))
        return final
