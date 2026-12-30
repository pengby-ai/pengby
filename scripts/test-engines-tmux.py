#!/usr/bin/env python3
"""External engines in a real TUI in tmux, with stand-ins for the engines' own programs.

Turns engines on from /engines, starts a chat on one from /model, answers its approval, queues a
message it cannot be steered with, runs into its limit, hands the chat to another engine, hands an
engine a piece of work with @ and makes that work a chat of its own. Every step reads the pane.

Usage: HAARNESS_BIN=target/debug/pengby python3 scripts/test-engines-tmux.py
HAARNESS_ENGINES_EVIDENCE=<folder> keeps each step's screen there. Needs node and tmux.
"""
import http.server
import json
import os
from pathlib import Path
import subprocess
import tempfile
import threading
import time
import unicodedata
import urllib.request

import e2e_env
import e2e_scratch
import e2e_tmux

binary = str(Path(os.environ.get("HAARNESS_BIN", "target/debug/pengby")).resolve())
repository = Path(__file__).resolve().parent.parent
evidence = os.environ.get("HAARNESS_ENGINES_EVIDENCE")
root = Path(tempfile.mkdtemp(prefix="haarness-engines-tmux-")).resolve()
project = root / "orchard"
(project / ".haarness").mkdir(parents=True)
release = root / "release"
SIZE = (120, 40)


class Model(http.server.BaseHTTPRequestHandler):
    """The chat's own model: hands the message to the engine it names, then says so."""

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        messages = body["messages"]
        named = any("@claude-code" in str(m.get("content")) for m in messages if m["role"] == "user")
        done = any(m["role"] == "tool" for m in messages)
        tools = [t["function"]["name"] for t in body.get("tools", [])]
        if named and not done and "delegate_harness" in tools:
            call = {"engine": "claude-code", "prompt": "Prune the oldest rows, then approve the build.",
                    "description": "Prune the oldest rows"}
            delta = {"role": "assistant", "tool_calls": [{"index": 0, "id": "hand-1", "type": "function",
                     "function": {"name": "delegate_harness", "arguments": json.dumps(call)}}]}
            finish = "tool_calls"
        else:
            delta, finish = {"role": "assistant", "content": "The rows are pruned."}, "stop"
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        for choice in ({"index": 0, "delta": delta, "finish_reason": None},
                       {"index": 0, "delta": {}, "finish_reason": finish}):
            chunk = {"id": "1", "object": "chat.completion.chunk", "model": "gardener", "choices": [choice]}
            self.wfile.write(f"data: {json.dumps(chunk)}\n\n".encode())
        self.wfile.write(b"data: [DONE]\n\n")

    def do_GET(self):
        body = json.dumps({"object": "list", "data": [{"id": "gardener", "object": "model"}]}).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *_):
        pass


model = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Model)
threading.Thread(target=model.serve_forever, daemon=True).start()
(project / ".haarness/config.toml").write_text(
    '[defaults]\nprovider="house"\nmodel="gardener"\napproval_mode="review"\n'
    '[permissions]\nbash="ask"\ndelegate_harness="allow"\n'
    '[providers.house]\nname="House"\nprotocol="openai-chat-completions"\n'
    f'base_url="http://127.0.0.1:{model.server_port}/v1"\nrequires_auth=false\ntools=true\nmodels=["gardener"]\n')
subprocess.run(["git", "init", "-q", str(project)], check=True)


def program(name, kind):
    path = root / name
    fixture = (repository / "apps/desktop/e2e/fixtures/mock-engine.mjs").as_uri()
    subprocess.run(["node", "--input-type=module", "-e",
                    f"import({json.dumps(fixture)}).then((m) => m.writeEngine({json.dumps(str(path))}, {json.dumps(kind)}))"],
                   check=True)
    return str(path)


env = e2e_env.clean_env(base=dict(os.environ))
env.update({
    "HOME": str(root / "home"),
    "HAARNESS_HOME": str(root / "home/.haarness"),
    "HAARNESS_DATA_DIR": str(root / "data"),
    "HAARNESS_TEST_PROVIDER": "1",
    "HAARNESS_NO_CONNECT_PROMPT": "1",
    "MOCK_ENGINE_RELEASE": str(release),
    "PENGBY_CLAUDE_CODE_PATH": program("claude", "claude"),
    "PENGBY_CODEX_PATH": program("codex", "codex"),
    "PENGBY_ANTIGRAVITY_PATH": program("agy", "acp"),
})
(root / "home").mkdir()
# None of the person's own engines is ever found, let alone started.
for name in ("OPENCODE", "COPILOT", "CURSOR", "GEMINI_CLI", "KIRO", "PI", "MUSE", "FX", "HERMES", "GROK"):
    env[f"PENGBY_{name}_PATH"] = str(root / "not-installed")

socket = e2e_tmux.socket_path(root)
steps = 0


def tmux(*args):
    return subprocess.run(["tmux", "-S", str(socket), *map(str, args)], check=True, text=True,
                          capture_output=True).stdout


def pane():
    return tmux("capture-pane", "-p", "-t", "engines")


def keys(*names):
    tmux("send-keys", "-t", "engines", *names)


def write(text):
    tmux("send-keys", "-l", "-t", "engines", text)


def line(text):
    write(text)
    time.sleep(0.3)
    keys("Enter")


def until(check, what, seconds=30):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        shown = pane()
        if check(shown):
            return shown
        time.sleep(0.1)
    raise AssertionError(f"{what}\n{pane()}")


def sees(*words, without=()):
    return until(lambda shown: all(word in shown for word in words) and not any(word in shown for word in without),
                 f"the pane never showed {words} without {without}")


def cells(text):
    return sum(0 if unicodedata.combining(c) else 2 if unicodedata.east_asian_width(c) in "WF" else 1 for c in text)


def step(name, width=SIZE[0]):
    """The screen holds still, fits, and has no stray escape in it."""
    global steps
    time.sleep(0.4)
    shown = pane()
    for row in shown.splitlines():
        assert cells(row) <= width, f"{name}: a row is {cells(row)} cells wide\n{shown}"
        assert not any(unicodedata.category(c) in ("Cc", "Cf") for c in row), f"{name}: {row!r}"
    steps += 1
    if evidence:
        Path(evidence).mkdir(parents=True, exist_ok=True)
        (Path(evidence) / f"{steps:02}-{name}.txt").write_text(shown)
    print(f"PASS {name}", flush=True)
    return shown


def row(shown, words):
    return next((r for r in shown.splitlines() if words in r), "")


def choose(words):
    """Move the open menu's cursor to the row that says `words`, by filtering for it, and take it."""
    write(words)
    until(lambda shown: words in shown, f"no row says {words}")
    time.sleep(0.3)
    keys("Enter")


try:
    connection = json.loads(subprocess.run(
        [binary, "--workspace", str(project), "--trust-project", "desktop"], env=env, check=True, text=True,
        capture_output=True, input='{"action":"connect"}', timeout=120).stdout)

    def api(method, path, body=None):
        request = urllib.request.Request(
            connection["url"].rstrip("/") + "/v1" + path, method=method,
            data=None if body is None else json.dumps(body).encode(),
            headers={"Authorization": "Bearer " + connection["token"], "Content-Type": "application/json"})
        with urllib.request.urlopen(request, timeout=30) as response:
            text = response.read()
            return json.loads(text) if text else None

    tmux("new-session", "-d", "-x", SIZE[0], "-y", SIZE[1], "-s", "engines", "-c", project,
         e2e_tmux.pane_command(env, [binary, "--workspace", project, "--trust-project"]) + "; echo left with $?; exec sleep 600")
    sees("p e n g b y")

    line("/engines")
    shown = sees("Installed on this computer", "More engines (10)")
    assert all("Off" in row(shown, name) for name in ("Claude Code", "Codex", "Antigravity")), shown
    step("engines-found-and-off")
    choose("Claude Code")
    sees("Turn on")
    step("engine-off")
    choose("Turn on")
    shown = sees("Signed in", "Use in chats", "Take work by name", "Take work unasked", "v2.1.90")
    assert "On" in row(shown, "Use in chats") and "Off" in row(shown, "Take work unasked"), shown
    step("engine-on")
    # Its own sign-in runs in Pengby's terminal, and leaving that asks it again.
    choose("Sign in from the terminal")
    sees("Claude Code", without=["Take work unasked"])
    step("sign-in-terminal")
    keys("C-]")
    sees("Claude Code is ready")
    step("signed-in")
    keys("Escape")
    keys("Escape")

    # Turned on elsewhere, they show up here by themselves.
    for name in ("codex", "antigravity"):
        api("PATCH", f"/engines/{name}", {"enabled": True})
    sees("Ask anything", without=["Turn off"])
    line("/engines")
    sees("Codex", "Weekly 84% used")
    step("engines-on")
    keys("Escape")

    line("/model")
    shown = sees("Pengby", "External engines", "Claude Code default", "Codex")
    assert shown.index("Pengby") < shown.index("External engines"), shown
    step("model-picker")
    choose("Opus")
    sees("Claude Code", "Opus 5.6", without=["Select model"])
    line("say hello")
    sees("Claude stand-in heard: say hello")
    step("chat-on-an-engine")

    line("please approve the build")
    shown = sees("Claude Code wants to", "[U+202E RLO]", "[U+200B ZWSP]", "This command deletes files.")
    step("approval")
    # In one go: apart, the first may answer alone and the second be typed.
    keys("y", "y")
    sees("Answered allow.")

    line("hit the limit")
    sees("resets", "/model picks another model · /handoff")
    step("limit")

    line("/btw how is it going?")
    sees("Side questions are not available in Claude Code chats.")
    step("side-question")
    keys("C-u")

    line("/handoff antigravity")
    sees("Hand off this chat", "Fork into Antigravity", "Switch to Antigravity")
    step("handoff-choice")
    keys("Enter")
    sees("⇄ Handed off from Claude Code to Antigravity")
    step("handoff-divider")

    line("now hold the tests")
    sees("npm test", "Enter queues until this work is done")
    write("then sweep the floor")
    shown = sees("then sweep the floor")
    assert "━ Queue ━" in shown, shown
    step("busy")
    keys("Enter")
    sees("Queued · 1", "1. then sweep the floor")
    step("queued")
    release.touch()
    sees("The tests pass.", "Agent stand-in heard: then sweep the floor", without=["Queued"])
    release.unlink()
    line("/undo")
    time.sleep(1)
    step("undone")
    keys("C-u")
    keys("C-y")
    time.sleep(1)
    keys("C-y")
    sees("yolo")
    step("yolo")
    for width in (70, 44, 34):
        tmux("resize-window", "-t", "engines", "-x", width, "-y", 24)
        sees("yolo")
        step(f"yolo-{width}-cells", width)
    tmux("resize-window", "-t", "engines", "-x", SIZE[0], "-y", SIZE[1])

    line("/new")
    sees("p e n g b y")
    time.sleep(0.5)
    if "Antigravity" in pane().splitlines()[-1]:
        line("/model")
        sees("External engines")
        choose("gardener")
    write("@clau")
    sees("@claude-code", "engine · Claude Code")
    step("mention")
    keys("Enter")
    write("prune the oldest rows")
    sees("@claude-code prune the oldest rows")
    keys("Enter")
    sees("Claude Code Prune the oldest rows", "Claude Code wants to", "[U+202E RLO]")
    step("delegated-approval-in-its-parent")
    keys("y", "y")
    shown = sees("The rows are pruned.", "/promote makes it a chat")
    assert "step" in row(shown, "/promote makes it a chat"), shown
    step("delegated-and-done")
    line("/promote")
    sees("Answered allow.", "chat of its own now")
    step("promoted")
    line("and once more")
    sees("Claude stand-in heard: and once more")

    # While the turn runs, Ctrl+C offers to stop it instead.
    until(lambda _: not api("GET", "/turns/active"), "the last turn never ended")
    time.sleep(0.5)
    keys("C-c")
    sees("Press Ctrl+C again to quit")
    keys("C-c")
    shown = sees("left with 0")
    assert "Claude Code wants" not in shown, shown
    step("left")
    print(f"PASS {steps} screens of external engines in the TUI.", flush=True)
finally:
    subprocess.run(["tmux", "-S", str(socket), "kill-server"], capture_output=True)
    e2e_tmux.drop_socket(socket, root)
    model.shutdown()
    e2e_scratch.stop_server(binary, project, env)
    e2e_scratch.settle(root)
