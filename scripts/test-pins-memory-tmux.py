#!/usr/bin/env python3
"""Pinned chats and both memories in the real terminal, against a real server.

- Ctrl+F in /sessions pins the chat under the cursor: it moves above newer chats, keeps its mark, and
  stays there after the server and the terminal start again; Ctrl+F again takes the pin off;
- /memory lists the project's memory and the person's own, each with its switch, and turning the
  project's off leaves the other one on.
"""
import json
import os
from pathlib import Path
import subprocess
import tempfile
import time
import urllib.request
import uuid

import e2e_scratch
import e2e_tmux

ROOT = Path(__file__).resolve().parents[1]
BINARY = Path(os.environ.get("HAARNESS_BIN", ROOT / "target/debug/pengby")).resolve()
MARK = "\u25b4 "


def run(args, **kwargs):
    return subprocess.run(args, check=True, capture_output=True, text=True, timeout=90, **kwargs).stdout


def main():
    root = Path(tempfile.mkdtemp(prefix="haarness-pins-memory-")).resolve()
    env = {**os.environ, "HAARNESS_HOME": str(root / "home"), "HAARNESS_DATA_DIR": str(root / "data"), "HAARNESS_TEST_PROVIDER": "1"}
    workspace = root / "project"
    (workspace / ".haarness").mkdir(parents=True)
    (workspace / ".haarness/config.toml").write_text('[defaults]\nprovider="echo"\nmodel="echo-1"\n')
    session = "haarness-pins-" + str(uuid.uuid4())[:8]
    pengby = [str(BINARY), "--workspace", str(workspace), "--trust-project"]

    def connect():
        endpoint = json.loads(run([*pengby, "desktop"], env=env, input='{"action":"connect"}'))

        def api(path, body=None):
            data = None if body is None else json.dumps(body).encode()
            headers = {"Authorization": "Bearer " + endpoint["token"], "Content-Type": "application/json"}
            request = urllib.request.Request(endpoint["url"] + "/v1" + path, data=data, headers=headers)
            with urllib.request.urlopen(request, timeout=30) as response:
                return json.loads(response.read())
        return api

    def screen():
        return run(["tmux", "capture-pane", "-p", "-t", session])

    def keys(*names):
        run(["tmux", "send-keys", "-t", session, *names])

    def shows(check, label):
        for _ in range(600):
            text = screen()
            if check(text):
                return text
            time.sleep(.05)
        raise AssertionError(f"{label}\n{text}")

    def open_terminal():
        subprocess.run(["tmux", "kill-session", "-t", session], capture_output=True)
        command = e2e_tmux.pane_command(env, pengby)
        run(["tmux", "new-session", "-d", "-x", "150", "-y", "45", "-s", session, command])
        shows(lambda text: "Echo 1" in text, "the terminal did not open")

    def command(name, ready, label):
        run(["tmux", "send-keys", "-l", "-t", session, name])
        shows(lambda text: name in text, f"{name} was not typed")
        keys("Enter")
        return shows(ready, label)

    def above(first, second):
        return lambda text: 0 <= text.find(first) < text.find(second)

    try:
        api = connect()
        for title in ["Oldest fixture", "Middle fixture", "Newest fixture"]:
            api("/threads", {"title": title, "provider": "echo", "model": "echo-1"})
            time.sleep(.02)
        for scope, name in [("project", "build-steps"), ("user", "tone-of-voice")]:
            api("/manage/memory", {"action": "create", "scope": scope, "name": name, "description": f"{scope} fixture", "content": "Text."})

        open_terminal()
        command("/sessions", above("Newest fixture", "Oldest fixture"), "the chats are not newest first")
        run(["tmux", "send-keys", "-l", "-t", session, "Oldest"])
        shows(lambda text: "Oldest fixture" in text and "Newest fixture" not in text, "the list was not filtered")
        keys("C-f")
        shows(lambda text: MARK + "Oldest fixture" in text and "Session pinned" in text, "the chat was not pinned")
        assert [chat["title"] for chat in api("/threads") if chat.get("pinned")] == ["Oldest fixture"]
        print("PASS Ctrl+F pins the chat under the cursor", flush=True)

        run([*pengby, "serve", "--stop"], env=env)
        api = connect()
        open_terminal()
        command("/sessions", above(MARK + "Oldest fixture", "Newest fixture"), "the pinned chat is not first after a restart")
        print("PASS a pinned chat stays first after a restart", flush=True)
        run(["tmux", "send-keys", "-l", "-t", session, "Oldest"])
        shows(lambda text: "Oldest fixture" in text and "Newest fixture" not in text, "the list was not filtered")
        keys("C-f")
        shows(lambda text: "Session unpinned" in text and MARK not in text, "the pin was not taken off")
        assert not any(chat.get("pinned") for chat in api("/threads"))
        print("PASS Ctrl+F again takes the pin off", flush=True)

        open_terminal()
        listed = ["build-steps", "tone-of-voice", "Disable project memory", "Disable user memory"]
        command("/memory", lambda text: all(part in text for part in listed), "both memories are not listed")
        (root / "memory.txt").write_text(screen())
        run(["tmux", "send-keys", "-l", "-t", session, "Disable project"])
        shows(lambda text: "Disable user memory" not in text, "the list was not filtered")
        keys("Enter")
        for _ in range(200):
            page = json.dumps(api("/manage/memory", {"action": "view"})["entries"])
            if "Enable project memory" in page:
                break
            time.sleep(.05)
        assert "Enable project memory" in page and "Disable user memory" in page, page
        print("PASS /memory shows both memories and switches one off alone", flush=True)
    finally:
        subprocess.run(["tmux", "kill-session", "-t", session], capture_output=True)
        subprocess.run([*pengby, "serve", "--stop"], env=env, capture_output=True)
        e2e_scratch.settle(root)


if __name__ == "__main__":
    main()
