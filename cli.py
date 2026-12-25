import argparse
import asyncio
import json
from typing import Any

import websockets

from core.runtime_state import read_runtime_state


async def send_rpc_request(method: str, params: dict[str, Any]) -> dict[str, Any]:
    """Send JSON-RPC request to Core Daemon."""
    uri = get_websocket_uri()
    if not uri:
        return {"error": "Core Daemon is not running"}

    state = read_runtime_state()
    if not state:
        return {"error": "Core Daemon is not running"}

    headers = {
        "Authorization": f"Bearer {state.token}",
    }

    try:
        async with websockets.connect(uri, extra_headers=headers) as websocket:
            request = {
                "jsonrpc": "2.0",
                "method": method,
                "params": params,
                "id": 1,
            }
            await websocket.send(json.dumps(request))
            response = await websocket.recv()
            result = json.loads(response)
            if not isinstance(result, dict):
                raise TypeError("Response must be a JSON object")
            return result
    except websockets.exceptions.ConnectionClosedError:
        return {"error": "Failed to connect to Core Daemon"}
    except Exception as e:  # noqa: BLE001
        return {"error": f"Failed to communicate with Core Daemon: {e}"}

def get_websocket_uri() -> str | None:
    """Get WebSocket URI from runtime state."""
    state = read_runtime_state()
    if not state:
        return None
    return f"ws://{state.host}:{state.port}"


def main() -> None:
    parser = argparse.ArgumentParser(description="Aria2DM CLI")
    subparsers = parser.add_subparsers(dest="command")

    # Daemon command
    daemon_parser = subparsers.add_parser("daemon", help="Start Aria2DM Daemon")
    daemon_parser.add_argument("--host", default="127.0.0.1", help="Daemon host")
    daemon_parser.add_argument("--port", type=int, help="Daemon port")
    daemon_parser.add_argument("--preset", choices=["eco", "balanced", "turbo"], help="Daemon preset")

    # Add command
    add_parser = subparsers.add_parser("add", help="Add download task")
    add_parser.add_argument("url", help="Download URL")
    add_parser.add_argument("--dest", help="Destination directory")
    add_parser.add_argument("--filename", help="Download filename")
    add_parser.add_argument("--engine", help="Download engine")
    add_parser.add_argument("--connections", type=int, help="Number of connections")
    add_parser.add_argument("--speed-limit", type=int, help="Speed limit in bytes/sec")
    add_parser.add_argument("--mirror", action="store_true", help="Enable mirror")
    add_parser.add_argument("--header", action="append", help="Custom headers")
    add_parser.add_argument("--cookie", action="append", help="Custom cookies")
    add_parser.add_argument("--referer", help="Referer header")
    add_parser.add_argument("--user-agent", help="User-Agent header")
    add_parser.add_argument("--checksum", help="Checksum")
    add_parser.add_argument("--explain", action="store_true", help="Explain task")

    # Other commands
    subparsers.add_parser("list", help="List download tasks")
    subparsers.add_parser("sidecars", help="Show sidecar status")
    explain_parser = subparsers.add_parser("explain", help="Explain URL")
    explain_parser.add_argument("url", help="URL to explain")

    install_parser = subparsers.add_parser("install-browser-hosts", help="Install browser hosts")
    install_parser.add_argument("--dry-run", action="store_true", help="Dry run")
    install_parser.add_argument("--chromium-id", help="Chromium ID")
    subparsers.add_parser("uninstall-browser-hosts", help="Uninstall browser hosts")

    args = parser.parse_args()

    if args.command == "daemon":
        print("Starting Daemon...")
    elif args.command == "add":
        params = {
            "url": args.url,
            "dest_dir": args.dest,
            "filename": args.filename,
            # Add other parameters as needed
        }
        response = asyncio.run(send_rpc_request("task.add", params))
        print(json.dumps(response, indent=2))
    elif args.command == "list":
        response = asyncio.run(send_rpc_request("task.list", {}))
        print(json.dumps(response, indent=2))
    elif args.command == "explain":
        response = asyncio.run(send_rpc_request("router.explain", {"url": args.url}))
        print(json.dumps(response, indent=2))
    elif args.command == "sidecars":
        response = asyncio.run(send_rpc_request("sidecars.status", {}))
        print(json.dumps(response, indent=2))
    elif args.command == "install-browser-hosts":
        from browser_bridge import NATIVE_HOST_NAME

        mode = " (dry-run)" if args.dry_run else ""
        print(f"Installing browser hosts for {NATIVE_HOST_NAME}{mode}...")
    elif args.command == "uninstall-browser-hosts":
        from browser_bridge import NATIVE_HOST_NAME

        print(f"Uninstalling browser hosts for {NATIVE_HOST_NAME}...")

if __name__ == "__main__":
    main()