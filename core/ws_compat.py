"""Compatibilidad de WebSocket entre versiones de `websockets` y cliente JSON-RPC.

`websockets` renombró `extra_headers` a `additional_headers` en la API asyncio
(>=13). Este helper usa `additional_headers` cuando existe y cae a
`extra_headers` en versiones antiguas.
"""
from __future__ import annotations

import inspect
import json
from collections.abc import AsyncIterator
from contextlib import asynccontextmanager
from typing import Any

import websockets


@asynccontextmanager
async def ws_connect(
    uri: str,
    *,
    headers: dict[str, str] | None = None,
    **kwargs: Any,
) -> AsyncIterator[Any]:
    """Abre una conexión WebSocket compatible con todas las versiones."""
    connect_fn: Any = websockets.connect
    params = inspect.signature(connect_fn).parameters
    if headers is not None:
        if "additional_headers" in params:
            kwargs["additional_headers"] = headers
        elif "extra_headers" in params:
            kwargs["extra_headers"] = headers
        else:
            kwargs["additional_headers"] = headers
    async with connect_fn(uri, **kwargs) as websocket:
        yield websocket


async def rpc_call(
    uri: str,
    token: str,
    method: str,
    params: Any = None,
    *,
    request_id: int | str = 1,
) -> dict[str, Any]:
    """Ejecuta una llamada JSON-RPC 2.0 autenticada contra el Core Daemon."""
    headers = {"Authorization": f"Bearer {token}"}
    async with ws_connect(uri, headers=headers) as websocket:
        await websocket.send(
            json.dumps({"jsonrpc": "2.0", "method": "auth", "params": [token], "id": "auth"})
        )
        auth_raw = await websocket.recv()
        auth_res = json.loads(auth_raw)
        if not isinstance(auth_res, dict) or auth_res.get("error"):
            return {"error": "Unauthorized", "detail": auth_res}

        await websocket.send(
            json.dumps(
                {
                    "jsonrpc": "2.0",
                    "method": method,
                    "params": params,
                    "id": request_id,
                }
            )
        )
        response = await websocket.recv()
        result = json.loads(response)
        if not isinstance(result, dict):
            raise TypeError("Response must be a JSON object")
        return result
