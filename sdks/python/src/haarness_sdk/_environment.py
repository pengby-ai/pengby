"""Pengby's environment variables."""

import os


def setting(name: str) -> str | None:
    """``PENGBY_<name>``, or the ``HAARNESS_<name>`` it was where that one is unset or empty."""
    current = os.environ.get("PENGBY_" + name)
    former = os.environ.get("HAARNESS_" + name)
    return current or former or (former if current is None else current)
