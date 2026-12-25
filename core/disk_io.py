"""Gestor de I/O de disco seguro, pre-asignación, escrituras posicionadas y renombrado atómico."""
import hashlib
import importlib
import importlib.util
import os
import platform
import shutil
import threading
from pathlib import Path
from typing import BinaryIO, Protocol


class _Hasher(Protocol):
    def update(self, data: bytes) -> None: ...

    def hexdigest(self) -> str: ...


class DiskIOError(Exception):
    pass


_WRITE_LOCK = threading.Lock()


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
            if os_name == "Windows":
                import ctypes
                import msvcrt

                handle = msvcrt.get_osfhandle(fd)  # type: ignore[attr-defined]
                kernel32 = ctypes.windll.kernel32  # type: ignore[attr-defined]
                kernel32.SetFilePointerEx(handle, ctypes.c_int64(total_bytes), None, 0)
                kernel32.SetEndOfFile(handle)
                return True
            os.ftruncate(fd, total_bytes)
            return True
        except OSError:
            try:
                os.ftruncate(fd, total_bytes)
                return True
            except OSError as e:
                raise DiskIOError(f"Error preallocating {total_bytes} bytes: {e}") from e

    @staticmethod
    def write_at(file_obj: BinaryIO, data: bytes, offset: int) -> int:
        """Escritura posicionada multiplataforma: pwrite en POSIX, seek+write bajo lock en Windows."""
        if offset < 0:
            raise ValueError("offset must be non-negative")
        if not data:
            return 0
        fd = file_obj.fileno()
        if hasattr(os, "pwrite"):
            written = 0
            view = memoryview(data)
            while written < len(view):
                n = os.pwrite(fd, view[written:], offset + written)
                if n <= 0:
                    raise DiskIOError("pwrite wrote 0 bytes")
                written += n
            return written
        with _WRITE_LOCK:
            file_obj.seek(offset)
            file_obj.write(data)
            file_obj.flush()
        return len(data)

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

        with open(part, "rb+") as fh:
            fh.flush()
            os.fsync(fh.fileno())
        os.replace(str(part), str(final))
        if hasattr(os, "O_DIRECTORY"):
            try:
                dir_fd = os.open(str(final.parent), os.O_DIRECTORY)
                try:
                    os.fsync(dir_fd)
                finally:
                    os.close(dir_fd)
            except OSError:
                pass
        return final

    @staticmethod
    def hash_file(path: Path | str, chunk_size: int = 1024 * 1024) -> tuple[str, str]:
        """Hash streaming: BLAKE3 si está instalado, si no SHA-256. Devuelve (algoritmo, hex)."""
        hasher: _Hasher
        algo = "sha256"
        if importlib.util.find_spec("blake3") is not None:
            try:
                b3 = importlib.import_module("blake3")
                hasher = b3.blake3()
                algo = "blake3"
            except (ImportError, OSError):
                hasher = hashlib.sha256()
        else:
            hasher = hashlib.sha256()
        with open(path, "rb") as f:
            while True:
                buf = f.read(chunk_size)
                if not buf:
                    break
                hasher.update(buf)
        return algo, str(hasher.hexdigest())
