"""The environment an end-to-end script starts Pengby with.

A script drops the person's own PENGBY_* and HAARNESS_* settings (and whatever else it names) so a run
cannot reach their data, then sets its own. Dropping them also dropped what keeps a test run away from
Pengby Cloud, so `clean_env` puts that back: usage statistics off, and Cloud on a closed loopback
port. A script that talks to a Cloud stand-in sets its own HAARNESS_CLOUD_API_URL afterwards.
Schedules are written into the run's own folders and never handed to launchd, systemd or Task
Scheduler, which an isolated data folder does not move.

The scripts name every setting the former way (HAARNESS_BIN, HAARNESS_DATA_DIR), which Pengby reads
where the new name is unset, so each run also shows that the former names work.
"""

import atexit
import os
import shutil
import tempfile

# A setting the caller made under its new name (PENGBY_BIN, PENGBY_E2E_KEEP) is moved to the former one, where the
# scripts look for it and replace it: left beside a script's own, the new name would be the one that counts.
for _name in [name for name in os.environ if name.startswith("PENGBY_")]:
    os.environ["HAARNESS_" + _name.removeprefix("PENGBY_")] = os.environ.pop(_name)

# Importing this module turns usage statistics off for the script's own process, so every Pengby it starts from
# its environment (directly, or through a copy of os.environ) stays quiet even where it does not call `clean_env`:
# a test run with a release binary must never be counted as a person's install. Every script under scripts/ that
# starts Pengby imports this module, directly or through e2e_scratch or e2e_tmux
# (scripts/check-test-isolation.py holds them to it).
os.environ["HAARNESS_TELEMETRY"] = "0"

# The run's chats keep their own temp folders (their commands' TMPDIR) in a folder of the run's own instead of the
# /tmp/haarness-<uid> a person's Pengby uses: short like that one, since programs make sockets there, and removed
# when the script ends, so a run leaves none behind. Only a debug build or the test providers read the variable.
CHAT_TEMP = tempfile.mkdtemp(prefix="hct-", dir=None if os.name == "nt" else "/tmp")
atexit.register(shutil.rmtree, CHAT_TEMP, True)
os.environ["HAARNESS_TEST_CHAT_TEMP"] = CHAT_TEMP

# Where Pengby looks for each engine it knows, pointed at nothing. Whoever runs the tests has engines of their own,
# signed in, and those come on by themselves: they would join every chat's tools, pickers and @ list, and could be
# started on that person's account. A script that wants one names a stand-in over it (test-engines-tmux.py). Engines
# read no former name, so this comes after the move above.
NO_ENGINES = {
    f"PENGBY_{name}_PATH": "/nonexistent/pengby-test-engine"
    for name in ("CLAUDE_CODE", "CODEX", "ANTIGRAVITY", "OPENCODE", "COPILOT", "CURSOR", "GEMINI_CLI", "KIRO", "PI",
                 "MUSE", "FX", "HERMES", "GROK")
}
os.environ.update(NO_ENGINES)

# What every Pengby a test starts gets, whatever the caller's environment holds.
ISOLATED = {
    **NO_ENGINES,
    "HAARNESS_TELEMETRY": "0",
    "HAARNESS_CLOUD_API_URL": "http://127.0.0.1:9",
    "HAARNESS_SCHEDULE_SKIP_INSTALL": "1",
    "HAARNESS_TEST_CHAT_TEMP": CHAT_TEMP,
}


def clean_env(*drop, base=None):
    """`base` (the process environment by default) without each variable whose name starts with
    PENGBY_, HAARNESS_ or one of `drop`, plus `ISOLATED`."""
    prefixes = ("PENGBY_", "HAARNESS_", *drop)
    source = os.environ if base is None else base
    env = {name: value for name, value in source.items() if not name.startswith(prefixes)}
    env.update(ISOLATED)
    return env
