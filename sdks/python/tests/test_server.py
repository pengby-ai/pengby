import os
import stat

import pytest

from haarness_sdk import LocalServer
from haarness_sdk._environment import setting


def test_a_local_server_that_cannot_start_says_why(tmp_path):
    executable = tmp_path / "haarness"
    executable.write_text(
        "#!/bin/sh\necho 'warming up' >&2\necho 'Error: a Pengby server already runs in this folder' >&2\nexit 1\n"
    )
    executable.chmod(executable.stat().st_mode | stat.S_IXUSR)
    with pytest.raises(RuntimeError, match="^Pengby failed to start: Error: a Pengby server already runs in this folder$"):
        LocalServer.start(str(tmp_path), executable=str(executable), startup_timeout=5)


@pytest.mark.parametrize(
    ("current", "former", "expected"),
    [
        (None, None, None),
        (None, "/old", "/old"),
        ("/new", "/old", "/new"),
        ("", "/old", "/old"),
        ("", None, ""),
        (None, "", ""),
    ],
)
def test_a_variable_is_read_under_its_former_name(monkeypatch, current, former, expected):
    for name, value in (("PENGBY_SETTING", current), ("HAARNESS_SETTING", former)):
        if value is None:
            monkeypatch.delenv(name, raising=False)
        else:
            monkeypatch.setenv(name, value)
    assert setting("SETTING") == expected
