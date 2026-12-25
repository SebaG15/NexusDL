import re
from pathlib import Path


def sanitize_filename(filename: str) -> str:
    # 1. Quitar caracteres inválidos en SOs comunes
    # Windows: < > : " / \ | ? *
    # Linux: / (y NUL)
    name = re.sub(r'[<>:"/\\|?*]', '_', filename)
    
    # 2. Sanitizar nombres reservados de Windows
    reserved = r'^(CON|PRN|AUX|NUL|COM[1-9]|LPT[1-9])(\..*)?$'
    if re.match(reserved, name, re.IGNORECASE):
        name = f"_{name}"
        
    # 3. Truncar a longitud segura (y evitar puntos iniciales)
    name = name.strip('. ')
    return name[:255] or "unnamed_file"

def secure_path(base_dir: str | Path, filename: str) -> Path:
    base = Path(base_dir).resolve()
    target = (base / filename).resolve()
    
    # Prevenir Path Traversal comparando la ruta absoluta resuelta
    if not str(target).startswith(str(base)):
        raise ValueError("Security violation: path traversal detected")
    return target
