"""Token Bucket Bandwidth Shaper y scheduler de concurrencia."""
import asyncio
import time


class TokenBucket:
    """Implementa limitación de tasa basada en Token Bucket."""

    def __init__(self, rate_bytes_per_sec: int, capacity_bytes: int | None = None) -> None:
        self.rate = float(rate_bytes_per_sec)
        self.capacity = float(capacity_bytes if capacity_bytes is not None else rate_bytes_per_sec)
        self.tokens = self.capacity
        self.last_update = time.monotonic()
        self._lock = asyncio.Lock()

    def set_rate(self, new_rate: int) -> None:
        self.rate = float(new_rate)
        self.capacity = float(new_rate)

    async def consume(self, num_bytes: int) -> None:
        if self.rate <= 0:
            return  # Sin límite

        while True:
            async with self._lock:
                now = time.monotonic()
                elapsed = now - self.last_update
                self.last_update = now
                self.tokens = min(self.capacity, self.tokens + elapsed * self.rate)

                if self.tokens >= num_bytes:
                    self.tokens -= num_bytes
                    return

                missing = num_bytes - self.tokens
                wait_time = missing / self.rate

            await asyncio.sleep(min(wait_time, 0.1))


class Scheduler:
    """Gestiona la concurrencia y límites globales de descarga."""

    def __init__(self, max_concurrent_tasks: int = 4, global_rate_limit: int = 0) -> None:
        self.max_concurrent_tasks = max_concurrent_tasks
        self.semaphore = asyncio.Semaphore(max_concurrent_tasks)
        self.rate_limiter = TokenBucket(global_rate_limit)
        self._host_limiters: dict[str, TokenBucket] = {}

    def get_host_limiter(self, host: str, host_rate_limit: int = 0) -> TokenBucket:
        if host not in self._host_limiters:
            self._host_limiters[host] = TokenBucket(host_rate_limit)
        return self._host_limiters[host]
