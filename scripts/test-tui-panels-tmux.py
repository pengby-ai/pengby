#!/usr/bin/env python3
"""Real attached TUI: number keys on the approval card, the sidebar's running-only subagents and
active workflows, and one Stop on its way to the server however often it is pressed.

The Stops go through a proxy that counts them and holds each back for a moment, as a slow remote
computer does. The rest talks to the server directly: it takes an approval's answer only from a
program it can name."""
import json
import os
from pathlib import Path
import re
import socket
import subprocess
import tempfile
import threading
import time
import urllib.request
import uuid

import e2e_scratch
from e2e_env import clean_env
from e2e_tmux import pane_command

HOLD = 3.5
root = Path(tempfile.mkdtemp(prefix="haarness-panels-tmux-")).resolve()
workspace = root / "project"
(workspace / ".haarness").mkdir(parents=True)
(workspace / ".haarness/config.toml").write_text(
    '[defaults]\nprovider="echo"\nmodel="echo-1"\napproval_mode="review"\n[permissions]\nbash="ask"\n'
)
binary = str(Path(os.environ.get("HAARNESS_BIN", "target/debug/pengby")).resolve())
env = clean_env()
env.update(HAARNESS_HOME=str(root / "home"), HAARNESS_DATA_DIR=str(root / "data"), HAARNESS_TEST_PROVIDER="1")
session = "haarness-panels-" + uuid.uuid4().hex[:8]
stops = []


def tmux(*args):
    return subprocess.run(["tmux", *args], text=True, capture_output=True, check=True, timeout=20).stdout


def pane():
    return tmux("capture-pane", "-p", "-t", session)


def keys(*args):
    tmux("send-keys", "-t", session, *args)


def press(*names):
    """Each key in a write of its own: two Escapes in one arrive as a single press."""
    for name in names:
        keys(name)
        time.sleep(0.1)


def until(check, label, wait=60):
    end = time.monotonic() + wait
    while time.monotonic() < end:
        value = check()
        if value:
            return value
        time.sleep(0.1)
    raise AssertionError(label + "\n" + pane())


def forward(source, target, client):
    try:
        while data := source.recv(65536):
            if client:
                sent = re.findall(rb"POST (/v1/threads/[^ ]+/interrupt[^ ]*) ", data)
                if sent:
                    stops.extend(path.decode() for path in sent)
                    time.sleep(HOLD)
            target.sendall(data)
    except OSError:
        pass
    for end in (source, target):
        try:
            end.shutdown(socket.SHUT_RDWR)
        except OSError:
            pass


def proxy(port):
    listener = socket.create_server(("127.0.0.1", 0))

    def serve():
        while True:
            client, _ = listener.accept()
            server = socket.create_connection(("127.0.0.1", port))
            for pair in ((client, server, True), (server, client, False)):
                threading.Thread(target=forward, args=pair, daemon=True).start()

    threading.Thread(target=serve, daemon=True).start()
    return listener.getsockname()[1]


passed = []


def ok(label):
    passed.append(label)
    (root / f"{len(passed)}.txt").write_text(pane())
    print("PASS", label, flush=True)


try:
    connected = json.loads(subprocess.run(
        [binary, "--workspace", str(workspace), "desktop"], input='{"action":"connect"}',
        env=env, text=True, capture_output=True, check=True, timeout=120).stdout)
    token = connected.get("token", "")

    def api(path, body=None):
        request = urllib.request.Request(
            connected["url"] + "/v1" + path, data=None if body is None else json.dumps(body).encode(),
            headers={"Authorization": "Bearer " + token, "Content-Type": "application/json"})
        with urllib.request.urlopen(request, timeout=20) as reply:
            data = reply.read()
            return json.loads(data) if data else None

    chat = api("/threads", {"title": "Panels", "provider": "echo", "model": "echo-1"})["id"]

    def attach(url):
        tmux("new-session", "-d", "-s", session, "-x", "170", "-y", "50",
             pane_command({**env, "HAARNESS_SERVER_TOKEN": token},
                          [binary, "--workspace", str(root), "attach", url, "--thread", chat]))
        until(lambda: "p e n g b y" in pane(), "the TUI attaches")

    attach(connected["url"])

    def turn(text):
        return api(f"/threads/{chat}/turns", {"requestId": str(uuid.uuid4()), "text": text})["id"]

    def bash(command):
        return turn("!tool bash " + json.dumps({"command": command}))

    def status(id):
        return api(f"/turns/{id}")["status"]

    def over(id):
        return until(lambda: (now := status(id)) not in ("running", "queued") and now, "the turn ends")

    def card():
        until(lambda: "Allow once" in pane() and "←→ select" in pane(), "the approval card has the keyboard")

    # Allow once, Always, This folder, Reject, Once + Auto: the project is no Git repository.
    first = bash("printf one > one.txt")
    card()
    assert "1-5 answer" in pane(), pane()
    keys("1")
    assert over(first) == "completed"
    assert (workspace / "one.txt").read_text() == "one"
    ok("1 allows once, as y does")

    second = bash("printf two > two.txt")
    card()
    keys("2")
    until(lambda: "Confirm" in pane(), "2 stages Always")
    time.sleep(1)
    keys("1")
    until(lambda: re.search(r"[›>] .*21|^\W*21\b", pane(), re.M) and "Confirm" not in pane(), "a second number is text")
    assert len(api("/permissions")) == 1 and not (workspace / "two.txt").exists()
    ok("a number after a staged answer starts a message and grants nothing")
    keys("C-c")
    until(lambda: "Draft cleared" in pane(), "the draft clears")
    keys("C-g")
    card()
    keys("4")
    over(second)
    assert not (workspace / "two.txt").exists() and not api("/permissions")
    ok("4 rejects, as the fourth choice")

    over(turn("!tool task " + json.dumps({"agent": "general", "description": "Quick look", "prompt": "hello"})))
    until(lambda: "▾ agents" in pane() and "Quick look" in pane(), "the finished subagent is listed")
    keys("-l", "/sidebar-agents")
    keys("Enter")
    until(lambda: "▾ agents" not in pane(), "the finished subagent leaves the sidebar")
    assert "Sidebar shows running subagents only" in pane(), pane()
    assert "active_subagents_only = true" in "".join(
        path.read_text() for path in (root / "home").rglob("tui-state.toml")) + "".join(
        path.read_text() for path in (root / "data").rglob("tui-state.toml"))
    ok("/sidebar-agents leaves only running subagents and is kept")
    keys("-l", "/sidebar-agents all")
    keys("Enter")
    until(lambda: "▾ agents" in pane(), "every subagent is back")
    ok("/sidebar-agents all brings them back")

    assert "workflows" not in pane(), pane()
    source = ("export const meta = { name: 'panel-demo', phases: ['collect'] };\nphase('collect');\n"
              "await shell('printf flow > flow.txt');\nreturn 1;\n")
    run = api("/workflows/run", {"source": source, "threadId": chat})
    until(lambda: "▾ workflows" in pane() and "panel-demo" in pane(), "the running workflow is listed")
    until(lambda: "collect · running" in pane(), "with the step it is on")
    ok("a running workflow shows its name, step and status")
    screen = pane().splitlines()
    row = next(index for index, line in enumerate(screen) if "collect · running" in line)
    column = screen[row].index("collect")
    for edge in ("M", "m"):
        keys("-l", f"\x1b[<0;{column + 2};{row + 1}{edge}")
    until(lambda: "esc close" in pane() and "recent run" in pane(), "the row opens /workflows")
    ok("clicking it opens /workflows")
    keys("Escape")
    until(lambda: "esc close" not in pane(), "the list closes")
    until(lambda: api("/permissions"), "the workflow's command waits")
    if "←→ select" not in pane():
        keys("C-g")
    card()
    keys("1")
    until(lambda: api(f"/workflows/runs/{run['id']}")["status"] == "completed", "the workflow finishes")
    until(lambda: "▾ workflows" not in pane(), "the section leaves with it")
    ok("the section is gone once the workflow is over")

    tmux("kill-session", "-t", session)
    attach(f"http://127.0.0.1:{proxy(int(connected['url'].rsplit(':', 1)[1].strip('/')))}")
    slow = turn("!linger 60000 slow work")
    until(lambda: " slow work" in pane() and api("/turns/active"), "the TUI follows the turn")
    time.sleep(1)
    press("Escape", "Escape")
    until(lambda: stops, "the first Stop leaves")
    held = time.monotonic()
    press("Escape", "Escape", "C-c", "C-c", "Escape", "Escape", "C-c", "C-c")
    assert time.monotonic() - held < HOLD, "the presses outlasted the Stop they were to repeat"
    until(lambda: status(slow) not in ("running", "queued"), "the turn stops")
    time.sleep(HOLD + 0.5)
    assert len(stops) == 1, stops
    assert chat in stops[0], stops
    assert "p e n g b y" in pane(), "the TUI is still there"
    ok("four more Stops pressed while the first is on its way send nothing")

    slow = turn("!linger 60000 more slow work")
    until(lambda: "more slow work" in pane() and api("/turns/active"), "the TUI follows the next turn")
    time.sleep(1)
    press("Escape", "Escape")
    assert over(slow) == "interrupted"
    assert len(stops) == 2, stops
    ok("the next turn is stopped at once")
    print(f"PASS {len(passed)} TUI panel scenarios", flush=True)
finally:
    subprocess.run(["tmux", "kill-session", "-t", session], capture_output=True)
    e2e_scratch.stop_server(binary, workspace, env)
    e2e_scratch.settle(root)
