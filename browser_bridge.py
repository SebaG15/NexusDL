"""Native Messaging Host para Aria2DM.

Framing binario oficial stdio: prefijo uint32 little-endian (<I) de 4 bytes
+ JSON UTF-8. Límite estricto de 1 MiB en respuestas host→navegador.

Soporta Windows (msvcrt.setmode binario) y POSIX.
"""
import asyncio
import json
import logging
import os
import struct
import sys
from typing import Any

import websockets

logging.basicConfig(level=logging.DEBUG)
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
    payload = json.dumps(response).encode("utf-8")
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


async def forward_to_daemon(message: dict[str, Any]) -> dict[str, Any]:
    """Forward a NativeMessagingMessage to the Core Daemon via WebSocket JSON-RPC."""
    from core.runtime_state import read_runtime_state

    state = read_runtime_state()
    if not state:
        return {"error": "Core Daemon is not running"}

    uri = f"ws://{state.host}:{state.port}"

    # Validate the message with the schema
    from schemas.models import NativeMessagingMessage

    NativeMessagingMessage(**message)

    headers = {"Authorization": f"Bearer {state.token}"}

    try:
        async with websockets.connect(uri, extra_headers=headers) as websocket:
            await websocket.send(json.dumps(redact_sensitive_data(message)))
            response = await websocket.recv()
            result = json.loads(response)
            if not isinstance(result, dict):
                raise TypeError("Response must be a JSON object")
            return result
    except Exception as e:  # noqa: BLE001
        logger.error("Error communicating with Core Daemon: %s", str(e))
        return {"error": f"Failed to communicate with Core Daemon: {e}"}


async def _handle_message(message: dict[str, Any]) -> dict[str, Any]:
    """Handle an incoming NativeMessagingMessage from the browser."""
    logger.debug("Received message: %s", redact_sensitive_data(message))

    if message.get("type") == "ping" or message.get("method") == "ping":
        from core.runtime_state import read_runtime_state

        state = read_runtime_state()
        return {
            "ok": state is not None,
            "daemon_running": state is not None,
            "host_name": NATIVE_HOST_NAME,
        }

    # Validate the message with the schema
    from schemas.models import NativeMessagingMessage

    try:
        NativeMessagingMessage(**message)
    except Exception:  # noqa: BLE001
        return {"ok": False, "error": "Invalid NativeMessagingMessage"}

    return await forward_to_daemon(message)


def main() -> None:
    """Punto de entrada del Native Messaging Host."""
    if sys.platform == "win32":
        import msvcrt

        msvcrt.setmode(sys.stdin.fileno(), os.O_BINARY)
        msvcrt.setmode(sys.stdout.fileno(), os.O_BINARY)

    while True:
        try:
            # Read 4-byte little-endian uint32 length prefix
            length_prefix = sys.stdin.buffer.read(4)
            if not length_prefix:
                break

            (length,) = struct.unpack("<I", length_prefix)
            if length > MAX_MESSAGE_SIZE:
                logger.error("Message size exceeds maximum allowed size of 1 MiB")
                continue

            # Read JSON payload
            payload = sys.stdin.buffer.read(length)
            if not payload:
                logger.error("Failed to read message payload")
                continue

            message = json.loads(payload.decode("utf-8"))

            # Process the message and forward to Core Daemon
            response = asyncio.run(_handle_message(message))

            # Write response with length prefix
            write_message(sys.stdout.buffer, response)
        except json.JSONDecodeError as e:
            logger.error("Invalid JSON payload received: %s", str(e))
        except Exception as e:  # noqa: BLE001
            logger.error("Error in message handling: %s", str(e))
            continue


if __name__ == "__main__":
    main()
