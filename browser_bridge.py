"""Native Messaging Host para Aria2DM.

Framing binario oficial stdio: prefijo uint32 little-endian (<I) de 4 bytes
+ JSON UTF-8. Límite estricto de 1 MiB en respuestas host→navegador.

Reglas importantes:
- `stdout` es 100 % puro: solo frames `<I` + JSON. Todos los logs van a
  `stderr` (el navegador interpreta cualquier otra cosa en stdout como error).
- Lee exactamente el mismo `runtime_state.json` que `core/main.py`
  (`core.runtime_state.read_runtime_state`).
- Devuelve `ok`/`queued`/`code` para que la extensión distinga
  «Host no encontrado», «ID no autorizado», «Daemon no responde» y éxito.

Soporta Windows (msvcrt.setmode binario) y POSIX.
"""
import asyncio
import json
import logging
import os
import struct
import sys
from typing import Any

from core.ws_compat import rpc_call

# Logs SIEMPRE a stderr; stdout queda reservado al framing binario.
logging.basicConfig(level=logging.WARNING, stream=sys.stderr)
logger = logging.getLogger("aria2dm.browser_bridge")

NATIVE_HOST_NAME = "com.aria2dm.bridge"
MAX_MESSAGE_SIZE = 1 * 1024 * 1024  # 1 MiB (incoming messages)
MAX_RESPONSE_SIZE = 1 * 1024 * 1024  # 1 MiB (host->browser responses)


def decode_message(stream: Any) -> dict[str, Any] | None:
    """Decode one message from a binary stream (reads <I length prefix + JSON)."""
    length_prefix = stream.read(4)
    if not length_prefix:
        return None
    if len(length_prefix) < 4:
        raise ValueError("Incomplete length prefix")
    (length,) = struct.unpack("<I", length_prefix)
    if length > MAX_MESSAGE_SIZE:
        raise ValueError(f"Message exceeds maximum size of {MAX_MESSAGE_SIZE} bytes")
    payload = stream.read(length)
    if len(payload) < length:
        raise ValueError("Incomplete payload")
    result = json.loads(payload)
    if not isinstance(result, dict):
        raise TypeError("Message must be a JSON object")
    return result


def write_message(stream: Any, response: dict[str, Any]) -> None:
    """Write a response to a binary stream with framing."""
    payload = json.dumps(response, ensure_ascii=False).encode("utf-8")
    if len(payload) > MAX_RESPONSE_SIZE:
        raise ValueError(f"Response exceeds maximum size of {MAX_RESPONSE_SIZE} bytes")
    stream.write(struct.pack("<I", len(payload)))
    stream.write(payload)
    stream.flush()


def redact_sensitive_data(payload: dict[str, Any]) -> dict[str, Any]:
    """Redact sensitive data like cookies and Authorization headers for logging."""
    redacted = dict(payload)
    if "cookies" in redacted:
        redacted["cookies"] = "[REDACTED]"
    if isinstance(redacted.get("headers"), dict) and "Authorization" in redacted["headers"]:
        redacted["headers"] = dict(redacted["headers"])
        redacted["headers"]["Authorization"] = "[REDACTED]"
    return redacted


def build_request_headers(message: dict[str, Any]) -> dict[str, str]:
    """Combina headers capturados + user-agent, referer y cookies del navegador."""
    headers: dict[str, str] = {}
    raw_headers = message.get("headers")
    if isinstance(raw_headers, dict):
        for key, value in raw_headers.items():
            if value is not None:
                headers[str(key)] = str(value)
    user_agent = message.get("user_agent")
    if user_agent and not any(k.lower() == "user-agent" for k in headers):
        headers["User-Agent"] = str(user_agent)
    referrer = message.get("referrer")
    if referrer and not any(k.lower() == "referer" for k in headers):
        headers["Referer"] = str(referrer)
    cookies = message.get("cookies")
    if cookies and not any(k.lower() == "cookie" for k in headers):
        headers["Cookie"] = str(cookies)
    return headers


async def forward_to_daemon(message: dict[str, Any]) -> dict[str, Any]:
    """Forward a NativeMessagingMessage to the Core Daemon via WebSocket JSON-RPC."""
    from core.app_paths import get_default_download_dir
    from core.runtime_state import read_runtime_state

    state = read_runtime_state()
    if not state:
        return {
            "ok": False,
            "daemon_running": False,
            "code": "daemon_down",
            "error": "Core Daemon is not running",
        }

    uri = f"ws://{state.host}:{state.port}"

    # Validate the message with the schema
    from schemas.models import NativeMessagingMessage

    NativeMessagingMessage(**message)

    dest_dir = message.get("dest_dir") or str(get_default_download_dir())
    params = {
        "url": message.get("url", ""),
        "dest_dir": dest_dir,
        "filename": message.get("filename") or message.get("suggested_filename") or "",
        "headers": build_request_headers(message),
        "auto": True,
        "is_stream": bool(message.get("is_stream", False)),
        "manifest_url": message.get("manifest_url"),
        "referrer": message.get("referrer"),
        "cookies": message.get("cookies"),
    }

    try:
        response = await rpc_call(uri, state.token, "task.add", params)
    except Exception as e:  # noqa: BLE001
        logger.error("Error communicating with Core Daemon: %s", str(e))
        return {
            "ok": False,
            "queued": False,
            "daemon_running": True,
            "code": "rpc_error",
            "error": f"Failed to communicate with Core Daemon: {e}",
        }

    if isinstance(response, dict) and response.get("error"):
        err = response["error"]
        detail = err.get("message") if isinstance(err, dict) else str(err)
        return {
            "ok": False,
            "queued": False,
            "daemon_running": True,
            "code": "rpc_error",
            "error": detail or "Core Daemon rejected the request",
            "result": response,
        }

    result = response.get("result") if isinstance(response, dict) else None
    payload: dict[str, Any] = {
        "ok": True,
        "queued": True,
        "daemon_running": True,
        "host_name": NATIVE_HOST_NAME,
        "result": result,
        "response": response,
    }
    if isinstance(result, dict):
        payload["task_id"] = result.get("task_id")
        payload["status"] = result.get("status")
    return payload


async def _handle_message(message: dict[str, Any]) -> dict[str, Any]:
    """Handle an incoming NativeMessagingMessage from the browser."""
    logger.debug("Received message: %s", redact_sensitive_data(message))

    if message.get("type") in ("ping", "status") or message.get("method") == "ping" or message.get("action") == "ping":
        from core.runtime_state import read_runtime_state

        state = read_runtime_state()
        if state is None:
            return {
                "ok": False,
                "daemon_running": False,
                "host_name": NATIVE_HOST_NAME,
                "code": "daemon_down",
                "error": "Core Daemon is not running",
            }
        return {
            "ok": True,
            "daemon_running": True,
            "host_name": NATIVE_HOST_NAME,
            "host": state.host,
            "port": state.port,
            "version": state.version,
        }

    # Validate the message with the schema
    from schemas.models import NativeMessagingMessage

    try:
        NativeMessagingMessage(**message)
    except Exception:  # noqa: BLE001
        return {"ok": False, "code": "bad_request", "error": "Invalid NativeMessagingMessage"}

    return await forward_to_daemon(message)


def main() -> None:
    """Punto de entrada del Native Messaging Host."""
    if sys.platform == "win32":
        import msvcrt

        msvcrt.setmode(sys.stdin.fileno(), os.O_BINARY)
        msvcrt.setmode(sys.stdout.fileno(), os.O_BINARY)

    stdin = sys.stdin.buffer
    stdout = sys.stdout.buffer

    while True:
        try:
            # Read 4-byte little-endian uint32 length prefix
            length_prefix = stdin.read(4)
            if not length_prefix:
                break
            if len(length_prefix) < 4:
                logger.error("Incomplete length prefix")
                break

            (length,) = struct.unpack("<I", length_prefix)
            if length > MAX_MESSAGE_SIZE:
                logger.error("Message size exceeds maximum allowed size of 1 MiB")
                write_message(stdout, {"ok": False, "code": "too_large", "error": "Message too large"})
                continue

            # Read JSON payload
            payload = stdin.read(length)
            if len(payload) < length:
                logger.error("Incomplete message payload")
                break

            try:
                message = json.loads(payload.decode("utf-8"))
                if not isinstance(message, dict):
                    raise TypeError("Message must be a JSON object")
            except (json.JSONDecodeError, UnicodeDecodeError, TypeError) as exc:
                logger.error("Invalid JSON payload received: %s", str(exc))
                write_message(stdout, {"ok": False, "code": "bad_json", "error": "Invalid JSON payload"})
                continue

            # Process the message and forward to Core Daemon
            response = asyncio.run(_handle_message(message))

            # Write response with length prefix (stdout puro: solo frames)
            write_message(stdout, response)
        except Exception as e:  # noqa: BLE001
            logger.error("Error in message handling: %s", str(e))
            try:
                write_message(stdout, {"ok": False, "code": "internal_error", "error": "Internal host error"})
            except Exception:  # noqa: BLE001
                break


if __name__ == "__main__":
    main()
