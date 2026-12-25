"""Servidor WebSocket JSON-RPC 2.0 seguro, ligado a 127.0.0.1 con token."""
import asyncio
import hmac
import json
import logging
import secrets
from collections.abc import Callable, Coroutine
from typing import Any

import websockets

logger = logging.getLogger("aria2dm.rpc")


class RPCServer:
    def __init__(self, host: str = "127.0.0.1", port: int = 6810) -> None:
        if host not in ("127.0.0.1", "localhost"):
            raise ValueError("Security violation: RPCServer must bind strictly to 127.0.0.1")
        self.host = host
        self.port = port
        self.token = secrets.token_urlsafe(32)
        self._server: Any = None
        self._clients: set[Any] = set()
        self._authenticated_clients: set[Any] = set()
        self._handlers: dict[str, Callable[[Any], Coroutine[Any, Any, Any]]] = {}

    def register_method(self, name: str, handler: Callable[[Any], Coroutine[Any, Any, Any]]) -> None:
        self._handlers[name] = handler

    async def _handle_connection(self, websocket: Any) -> None:
        self._clients.add(websocket)
        try:
            async for raw_msg in websocket:
                try:
                    data = json.loads(raw_msg)
                except (json.JSONDecodeError, TypeError):
                    await websocket.send(json.dumps({
                        "jsonrpc": "2.0",
                        "error": {"code": -32700, "message": "Parse error"},
                        "id": None
                    }))
                    continue

                if not isinstance(data, dict):
                    await websocket.send(json.dumps({
                        "jsonrpc": "2.0",
                        "error": {"code": -32600, "message": "Invalid Request"},
                        "id": None
                    }))
                    continue

                msg_id = data.get("id")
                method = data.get("method")
                params = data.get("params") or []

                # Primer método obligatorio: auth
                if method == "auth":
                    token_candidate = params[0] if params and isinstance(params, list) else (params.get("token") if isinstance(params, dict) else "")
                    if hmac.compare_digest(str(token_candidate), self.token):
                        self._authenticated_clients.add(websocket)
                        await websocket.send(json.dumps({
                            "jsonrpc": "2.0",
                            "result": {"authenticated": True},
                            "id": msg_id
                        }))
                    else:
                        await websocket.send(json.dumps({
                            "jsonrpc": "2.0",
                            "error": {"code": 401, "message": "Unauthorized"},
                            "id": msg_id
                        }))
                    continue

                if websocket not in self._authenticated_clients:
                    await websocket.send(json.dumps({
                        "jsonrpc": "2.0",
                        "error": {"code": 401, "message": "Unauthorized. Call 'auth' method first."},
                        "id": msg_id
                    }))
                    continue

                if method in ("ping", "system.ping"):
                    await websocket.send(json.dumps({
                        "jsonrpc": "2.0",
                        "result": "pong",
                        "id": msg_id
                    }))
                    continue

                if method in self._handlers:
                    try:
                        res = await self._handlers[method](params)
                        await websocket.send(json.dumps({
                            "jsonrpc": "2.0",
                            "result": res,
                            "id": msg_id
                        }))
                    except Exception as e:  # noqa: BLE001
                        await websocket.send(json.dumps({
                            "jsonrpc": "2.0",
                            "error": {"code": -32603, "message": f"Internal error: {e}"},
                            "id": msg_id
                        }))
                else:
                    await websocket.send(json.dumps({
                        "jsonrpc": "2.0",
                        "error": {"code": -32601, "message": "Method not found"},
                        "id": msg_id
                    }))
        finally:
            self._clients.discard(websocket)
            self._authenticated_clients.discard(websocket)

    async def broadcast_event(self, event_name: str, payload: dict[str, Any]) -> None:
        if not self._authenticated_clients:
            return
        msg = json.dumps({
            "jsonrpc": "2.0",
            "method": f"event.{event_name}",
            "params": payload
        })
        await asyncio.gather(
            *[client.send(msg) for client in self._authenticated_clients],
            return_exceptions=True
        )

    async def start(self) -> None:
        self._server = await websockets.serve(self._handle_connection, self.host, self.port)
        if self._server.sockets:
            self.port = self._server.sockets[0].getsockname()[1]
        logger.info(f"RPCServer listening on ws://{self.host}:{self.port}")

    async def stop(self) -> None:
        if self._clients:
            await asyncio.gather(*[c.close() for c in list(self._clients)], return_exceptions=True)
            self._clients.clear()
            self._authenticated_clients.clear()
        if self._server:
            self._server.close()
            await self._server.wait_closed()
            self._server = None
