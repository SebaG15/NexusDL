"""Event bus asíncrono con throttling (10-15 Hz máx.) para la UI."""
import time
from collections import defaultdict
from collections.abc import Callable, Coroutine
from typing import Any


class EventBus:
    def __init__(self, max_hz: float = 12.0) -> None:
        self.min_interval = 1.0 / max_hz
        self._subscribers: dict[str, list[Callable[[dict[str, Any]], Coroutine[Any, Any, None]]]] = defaultdict(list)
        self._last_emit: dict[str, float] = {}
        self._pending: dict[str, dict[str, Any]] = {}

    def subscribe(self, topic: str, callback: Callable[[dict[str, Any]], Coroutine[Any, Any, None]]) -> None:
        self._subscribers[topic].append(callback)

    async def emit(self, topic: str, payload: dict[str, Any]) -> bool:
        now = time.monotonic()
        last = self._last_emit.get(topic, 0.0)
        if now - last < self.min_interval:
            self._pending[topic] = payload
            return False
        self._last_emit[topic] = now
        self._pending.pop(topic, None)
        for cb in self._subscribers[topic]:
            await cb(payload)
        return True
