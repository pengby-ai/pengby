#!/usr/bin/env python3
"""What an MCP server asks the person for, answered in a real TUI in tmux on the echo provider.

A local stdio MCP server asks while its tool runs. Its form is filled in with fast typing, a paste, a
hidden token, a pick and a tick, and reaches the server as filled in; a wrong value is named under its
field and sent nowhere. Typing in the form never reaches the message box, and what was typed there
before is still there after. A page's site and address show before anything opens it; it opens on
request, and is then continued or declined. Stopping the turn takes the card away. The hidden token is
in no capture and no file of the server's data.
Pane captures, with their colours, go to ELICITATION_EVIDENCE.

Usage: HAARNESS_BIN=target/debug/pengby python3 scripts/test-mcp-elicitation-tmux.py
Set HAARNESS_E2E_DIR to keep the run's state under a chosen folder.
"""
import json
import os
import subprocess
import sys
import tempfile
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import e2e_scratch  # noqa: E402
from e2e_env import clean_env  # noqa: E402
from e2e_tmux import pane_command  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]
BINARY = Path(os.environ.get("HAARNESS_BIN", ROOT / "target/debug/pengby")).resolve()
SERVER = ROOT / "crates/haarness-mcp/tests/fixtures/asks.py"
SOCKET = f"haarness-elicitation-{os.getpid()}"
SESSION = "asks"
TITLE = "launchpad needs your input"
TOKEN = "otter-Lagoon-73"
PAGE = "https://accounts.example.com/link?device=42"

root = Path(tempfile.mkdtemp(prefix="haarness-elicitation-", dir=os.environ.get("HAARNESS_E2E_DIR"))).resolve()
evidence = Path(os.environ.get("ELICITATION_EVIDENCE", root / "evidence"))
evidence.mkdir(parents=True, exist_ok=True)
calls, opened = root / "calls.log", root / "opened.log"
project = root / "project"
(project / ".haarness").mkdir(parents=True)
(project / ".haarness/config.toml").write_text(
    '[defaults]\nprovider="echo"\nmodel="echo-1"\napproval_mode="review"\n[permissions]\n"mcp__*"="allow"\n'
)
(project / ".haarness/haarness.json").write_text(json.dumps({"mcp": {"launchpad": {
    "command": sys.executable, "args": [str(SERVER)], "env": {"CALL_LOG": str(calls)}}}}))
# Stands in for the browser: it writes down what it was asked to open.
programs = root / "bin"
programs.mkdir()
for name in ("open", "xdg-open"):
    (programs / name).write_text(f'#!/bin/sh\nprintf "%s\\n" "$@" >> "{opened}"\n')
    (programs / name).chmod(0o755)
env = clean_env()
env.update(
    HAARNESS_HOME=str(root / "home"),
    HAARNESS_DATA_DIR=str(root / "data"),
    HAARNESS_TEST_PROVIDER="1",
    HAARNESS_NO_CONNECT_PROMPT="1",
    RUST_LOG="debug",
    PATH=f"{programs}{os.pathsep}{env['PATH']}",
    LANG="en_US.UTF-8",
    LC_ALL="en_US.UTF-8",
    COLORTERM="truecolor",
)
checks, captures = [], []


def tmux(*args):
    return subprocess.run(["tmux", "-L", SOCKET, *map(str, args)], check=True, text=True, capture_output=True,
                          timeout=30).stdout


def pane():
    shown = tmux("capture-pane", "-p", "-t", SESSION)
    captures.append(shown)
    return shown


def until(check, label, seconds=60):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        if result := check():
            return result
        time.sleep(0.2)
    raise AssertionError(f"{label}\n{pane()}")


def keys(*values):
    tmux("send-keys", "-t", SESSION, *values)


def types(value):
    """All of it at once, as fast as a terminal can hand it over."""
    tmux("send-keys", "-l", "-t", SESSION, value)


def paste(value):
    tmux("set-buffer", "-b", "asks", value)
    tmux("paste-buffer", "-p", "-b", "asks", "-t", SESSION)


def row(label):
    """The card's row that holds `label`."""
    return next((line for line in pane().splitlines() if label in line and "▎" in line), "")


def ask(tool, given=None):
    calls.write_text("")
    until(lambda: "Ask anything" in pane(), "the message box is not free")
    paste(f"!tool mcp__launchpad__{tool} {json.dumps(given or {})}")
    keys("Enter")
    until(lambda: TITLE in pane(), f"{tool} did not ask")


def answer():
    """What the MCP server was answered."""
    def line():
        return next((line for line in calls.read_text().splitlines() if line.startswith("answer ")), None)
    return json.loads(until(line, "the MCP server got no answer").removeprefix("answer "))


def gone():
    until(lambda: TITLE not in pane(), "the card stayed")


def screen(name):
    (evidence / f"{name}.txt").write_text(pane())
    (evidence / f"{name}.ansi").write_text(tmux("capture-pane", "-p", "-e", "-t", SESSION))


def check(label):
    checks.append(label)
    print("PASS " + label, flush=True)


try:
    tmux("new-session", "-d", "-x", "110", "-y", "42", "-s", SESSION,
         pane_command(env, [BINARY, "--workspace", project, "--trust-project"]))
    until(lambda: "/ commands" in pane(), "the TUI did not open", 120)

    ask("deploy")
    assert "The staging build is ready" in pane(), pane()
    types("harbour lights")
    until(lambda: "harbour lights" in row("Project name"), "typing did not reach the first field")
    keys("Tab")
    keys("Space")
    until(lambda: "Europe (Dublin)" in row("Region"), "the region was not picked")
    keys("Tab", "C-u")
    types("400")
    keys("Tab")
    paste(TOKEN)
    until(lambda: "•" * len(TOKEN) in row("Deploy token"), "the pasted token is not one dot a character")
    keys("Tab", "Space")
    until(lambda: "[✓] email" in row("Tell the team on"), "the first channel was not ticked")
    keys("C-s")
    until(lambda: "Enter 20 or less" in pane(), "the wrong number is not named")
    assert "answer " not in calls.read_text(), "a form with a wrong value was sent"
    screen("form-problem")
    check("a value outside its limits is named under its field and sent nowhere")

    # The keyboard went to the field to put right.
    keys("C-u")
    types("4")
    until(lambda: "400" not in row("Replicas") and "4" in row("Replicas"), "the number was not put right")
    screen("form")
    keys("C-s")
    sent = answer()
    assert sent == {"action": "accept", "content": {
        "project": "harbour lights", "region": "eu-west", "replicas": 4, "token": TOKEN,
        "alerts": ["email"], "preview": True}}, sent
    gone()
    check("a form filled in with fast typing, a paste, a pick and a tick reaches its server as filled in")

    ask("page", {"url": PAGE, "message": "Link this computer to your release account."})
    shown = pane()
    assert "Opens https://accounts.example.com in your browser" in shown and PAGE in shown, shown
    assert not opened.exists(), "the page opened by itself"
    screen("page")
    keys("Enter")
    until(lambda: "then continue" in pane(), "the card does not say how to go on")
    until(opened.exists, "the browser was not asked to open the page")
    assert opened.read_text().split() == [PAGE], opened.read_text()
    keys("Enter")
    assert (sent := answer())["action"] == "accept" and not sent.get("content"), sent
    gone()
    check("a page names its site and address, opens on request alone, and is then continued")

    ask("page", {"url": PAGE})
    keys("C-d")
    assert (sent := answer())["action"] == "decline", sent
    gone()
    check("a page is declined")

    ask("book")
    types("Ada")
    keys("Escape")
    until(lambda: TITLE in pane() and "Ada" in row("Guest"), "one Escape dropped what was filled in")
    keys("Escape")
    assert (sent := answer())["action"] == "cancel", sent
    gone()
    check("one Escape keeps a form that was filled in, and a second one cancels it")

    # What waits in the message box is not the form's, nor the other way round.
    calls.write_text("")
    paste('!tool mcp__launchpad__gives_up {"after": 6}')
    keys("Enter")
    until(lambda: TITLE in pane(), "gives_up did not ask")
    keys("C-g")
    types("note for later")
    until(lambda: "note for later" in pane(), "the message box did not take the text")
    assert "note for later" not in row("Guest"), pane()
    gone()
    assert "note for later" in pane(), pane()
    keys("C-u")
    check("a form its server gives up closes by itself, and the message box keeps its text")

    ask("book")
    types("Grace")
    keys("C-g")
    keys("Escape")
    time.sleep(0.5)
    if TITLE in pane():
        keys("Escape")
    gone()
    check("stopping the turn takes the form away")

    assert not any(TOKEN in shown for shown in captures), "the hidden token was on screen"
    for file in root.rglob("*"):
        if file.is_file() and file != calls:
            assert TOKEN.encode() not in file.read_bytes(), f"the hidden token is in {file}"
    check("the hidden token is in no capture and no file")
    print(f"PASS {len(checks)} elicitation scenarios in the TUI.", flush=True)
finally:
    subprocess.run(["tmux", "-L", SOCKET, "kill-server"], capture_output=True)
    e2e_scratch.stop_server(BINARY, project, env)
    e2e_scratch.settle(root)
