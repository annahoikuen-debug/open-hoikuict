"""Transparent PyO3 bridge to `hoikuict_core` with safe Python fallback."""
from __future__ import annotations

try:
    import hoikuict_core as _rust_core  # type: ignore[import-not-found]

    HOIKUICT_CORE_AVAILABLE = True
except ImportError:
    _rust_core = None
    HOIKUICT_CORE_AVAILABLE = False


def get_core():
    return _rust_core
