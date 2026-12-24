import logging
from typing import ClassVar


class SensitiveDataFilter(logging.Filter):
    SENSITIVE_KEYS: ClassVar[set[str]] = {"Authorization", "Cookie", "token", "secret"}

    def filter(self, record: logging.LogRecord) -> bool:
        if isinstance(record.msg, str):
            for key in self.SENSITIVE_KEYS:
                if key in record.msg:
                    record.msg = f"[REDACTED {key}]"
        return True

def setup_logging() -> logging.Logger:
    logging.basicConfig(
        level=logging.INFO,
        format='%(asctime)s [%(levelname)s] %(name)s: %(message)s'
    )
    logger = logging.getLogger("aria2dm")
    logger.addFilter(SensitiveDataFilter())
    return logger
