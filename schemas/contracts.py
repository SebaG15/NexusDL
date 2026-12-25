"""Exporta los JSON Schemas reales del contrato RPC y Native Messaging a disco."""
import json
from pathlib import Path
from typing import Any

from schemas.models import (
    EventProgress,
    NativeMessagingMessage,
    RPCRequest,
    RPCResponse,
    SegmentModel,
    Task,
)


def export_schemas(output_dir: Path | str | None = None) -> dict[str, Path]:
    """Genera rpc_protocol.json y native_messaging.json en schemas/."""
    out = Path(output_dir) if output_dir else Path(__file__).resolve().parent
    out.mkdir(parents=True, exist_ok=True)

    rpc_schema: dict[str, Any] = {
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "title": "Aria2DM RPC Protocol",
        "type": "object",
        "properties": {
            "request": RPCRequest.model_json_schema(),
            "response": RPCResponse.model_json_schema(),
            "task": Task.model_json_schema(),
            "segment": SegmentModel.model_json_schema(),
            "event_progress": EventProgress.model_json_schema(),
        },
    }
    rpc_path = out / "rpc_protocol.json"
    rpc_path.write_text(json.dumps(rpc_schema, indent=2, ensure_ascii=False), encoding="utf-8")

    nm_path = out / "native_messaging.json"
    nm_path.write_text(
        json.dumps(NativeMessagingMessage.model_json_schema(), indent=2, ensure_ascii=False),
        encoding="utf-8",
    )
    return {"rpc_protocol": rpc_path, "native_messaging": nm_path}


if __name__ == "__main__":
    export_schemas()
