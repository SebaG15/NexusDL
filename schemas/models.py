from typing import Any, Literal

from pydantic import BaseModel, Field


class Task(BaseModel):
    id: str
    url: str
    dest_dir: str
    filename: str
    status: Literal["pending", "active", "paused", "complete", "error"] = "pending"
    progress: float = 0.0

class RPCRequest(BaseModel):
    jsonrpc: str = "2.0"
    method: str
    params: list[Any] | None = None
    id: str | None = None

class RPCResponse(BaseModel):
    jsonrpc: str = "2.0"
    result: Any | None = None
    error: dict[str, Any] | None = None
    id: str | None = None

class NativeMessagingMessage(BaseModel):
    url: str
    referrer: str | None = None
    cookies: str | None = None
    user_agent: str | None = None
    headers: dict[str, str] = Field(default_factory=dict)
    suggested_filename: str | None = None
    is_stream: bool = False
    manifest_url: str | None = None
    tab_url: str | None = None
    tab_title: str | None = None

class EventProgress(BaseModel):
    task_id: str
    progress: float
    speed: int
    eta: int
    status: str
