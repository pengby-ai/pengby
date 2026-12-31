#!/usr/bin/env python3
"""A team of agents led from a real TUI in tmux, against a scripted model.

At 80x24 and at 120x36: without a team there is nothing of it but what /swarm says; /swarm <goal> starts
one, each member once it is allowed, in Git worktrees of their own. The band above the prompt counts who
works and what is done. /swarm opens the pane: members, tasks and the board, live. The person mentions a
member there and it wakes, opens its chat and comes back, stops one member and then the team, and a TUI
that starts later finds the team as it is. No line runs past the terminal.
Without a terminal, `pengby run` names the team it leaves at work or waits for it.
Pane captures, with their colours, go to SWARM_EVIDENCE.

Usage: HAARNESS_BIN=target/debug/pengby python3 scripts/test-swarm-tmux.py [80x24 120x36 run]
Set HAARNESS_E2E_DIR to keep the run's state under a chosen folder.
"""
import json
import os
import re
import subprocess
import sys
import tempfile
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import e2e_scratch  # noqa: E402
from e2e_env import clean_env  # noqa: E402
from e2e_tmux import pane_command  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]
BINARY = Path(os.environ.get("HAARNESS_BIN", ROOT / "target/debug/pengby")).resolve()
SOCKET = f"haarness-swarm-{os.getpid()}"
SIZES = sys.argv[1:] or ["80x24", "120x36", "run"]
checks = 0


def call(tool, after="", reports=False, **arguments):
    return {"after": after, "call": (tool, arguments), "reports": reports}


def say(text, after="", **ways):
    return {"after": after, "say": text, **ways}


def script():
    """What each member of the team does, one reply after the other. A reply waits until its chat holds
    `after`, and one that `reports` until the coordinator has started everyone and `leads`. One that holds
    never comes, so its member works until it is stopped."""
    return {
        "coordinator": [
            call("team_create", title="Passkey sign-in", goal="People sign in with a passkey.", tasks=[
                {"title": "Agree on the passkey API"},
                {"title": "Store credentials beside sessions"},
                {"title": "Passkey button on the sign-in screen", "depends_on": ["t1"]},
            ]),
            call("team_spawn", name="backend", role="Endpoints and storage", workspace="worktree",
                 brief="Take `t1`, then `t2`."),
            call("team_spawn", name="ui", role="Sign-in screen", workspace="worktree",
                 brief="Read the screen, then wait for the API."),
            say("Two people are on it.", leads=True),
            say("The API is agreed.", after="API is written down"),
            say("Good.", after="table of its own"),
        ],
        "backend": [
            call("team_task", id="t1", status="done", owner="me"),
            call("team_post", reports=True, body="The API is written down in `docs/passkeys.md`, @coordinator."),
            say("Next is the storage."),
            call("team_post", after="Which database", body="SQLite, in a table of its own."),
            say("Answered."),
        ],
        "ui": [
            say("I have read the screen.", reports=True),
            call("team_task", after="start now", id="t3", status="in_progress", owner="me"),
            say("Never said.", hold=True),
        ],
    }


class Model(BaseHTTPRequestHandler):
    """The OpenAI chat protocol. A chat is told by the instructions it works under."""

    protocol_version = "HTTP/1.1"

    def log_message(self, *_):
        pass

    def answer(self, kind, body):
        self.send_response(200)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        self.answer("application/json", json.dumps(
            {"data": [{"id": "house-1", "supported_parameters": ["tools"]}]}).encode())

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        words = "\n".join(message["content"] if isinstance(message.get("content"), str)
                          else json.dumps(message.get("content")) for message in body["messages"])
        step = None
        if "Write a title" in words:
            step = say("Passkey sign-in")
        else:
            found = re.search(r"You are `([a-z0-9-]+)`, one of a team of agents", words)
            with self.server.lock:
                left = self.server.script.get(found[1] if found else "coordinator", [])
                if left and left[0]["after"] in words:
                    step = left.pop(0)
                self.server.calls += 1
        if step and step.get("leads"):
            self.server.led.set()
        if step and step.get("reports"):
            self.server.led.wait(60)
        if step and step.get("hold"):
            self.server.over.wait()
            self.close_connection = True
            return
        if step and "call" in step:
            name, arguments = step["call"]
            delta = {"tool_calls": [{"index": 0, "id": f"call-{self.server.calls}", "type": "function",
                                     "function": {"name": name, "arguments": json.dumps(arguments)}}]}
            finish = "tool_calls"
        else:
            delta, finish = {"content": step["say"] if step else "Noted."}, "stop"
        lines = [{"choices": [{"index": 0, "delta": delta, "finish_reason": None}]},
                 {"choices": [{"index": 0, "delta": {}, "finish_reason": finish}]}]
        self.answer("text/event-stream",
                    ("".join(f"data: {json.dumps(line)}\n\n" for line in lines) + "data: [DONE]\n\n").encode())


def tmux(*args):
    return subprocess.run(["tmux", "-L", SOCKET, *map(str, args)], check=True, text=True, capture_output=True,
                          timeout=30).stdout


class Project:
    """A Git repository with a server and a scripted model of its own."""

    def __init__(self, size):
        self.size = size
        self.model = ThreadingHTTPServer(("127.0.0.1", 0), Model)
        self.model.daemon_threads = True
        self.model.script, self.model.calls = script(), 0
        self.model.lock, self.model.over, self.model.led = threading.Lock(), threading.Event(), threading.Event()
        threading.Thread(target=self.model.serve_forever, daemon=True).start()
        self.project = root / size / "project"
        (self.project / ".haarness").mkdir(parents=True)
        (self.project / ".gitignore").write_text(".haarness\n")
        (self.project / ".haarness/config.toml").write_text(
            '[defaults]\nprovider="house"\nmodel="house-1"\napproval_mode="review"\n'
            '[providers.house]\nname="House models"\nprotocol="openai-chat-completions"\n'
            f'base_url="http://127.0.0.1:{self.model.server_port}/v1"\nrequires_auth=false\ntools=true\n')
        for args in (["init", "-b", "main"], ["add", "."],
                     ["-c", "user.name=Fixture", "-c", "user.email=fixture@example.test", "commit", "-m", "Start"]):
            subprocess.run(["git", *args], cwd=self.project, check=True, capture_output=True)
        self.env = {**clean_env(), "HAARNESS_HOME": str(root / size / "home"),
                    "HAARNESS_DATA_DIR": str(root / size / "data"), "HAARNESS_TEST_PROVIDER": "1",
                    "HAARNESS_NO_CONNECT_PROMPT": "1", "LANG": "en_US.UTF-8", "LC_ALL": "en_US.UTF-8",
                    "COLORTERM": "truecolor"}
    def end(self):
        self.model.over.set()
        e2e_scratch.stop_server(BINARY, self.project, self.env)
        self.model.shutdown()


class Terminal(Project):
    """One TUI in a pane of its own size."""

    def __init__(self, size):
        super().__init__(size)
        self.columns, self.rows = map(int, size.split("x"))
        self.opens = 0
        self.open()

    def open(self, *arguments, ready="Ask anything"):
        self.opens += 1
        self.name = f"swarm-{self.size}-{self.opens}"
        tmux("new-session", "-d", "-x", self.columns, "-y", self.rows, "-s", self.name,
             pane_command(self.env, [BINARY, "--workspace", self.project, "--trust-project", *arguments]))
        self.sees(ready, "the TUI did not open")

    def pane(self):
        return tmux("capture-pane", "-p", "-t", self.name)

    def until(self, check, label, seconds=90):
        deadline = time.monotonic() + seconds
        while time.monotonic() < deadline:
            if result := check():
                return result
            time.sleep(0.15)
        raise AssertionError(f"{self.size}: {label}\n{self.pane()}")

    def sees(self, text, label=None):
        self.until(lambda: text in self.pane(), label or f"{text!r} is not on screen")

    def gone(self, text):
        self.until(lambda: text not in self.pane(), f"{text!r} stayed on screen")

    def keys(self, *values):
        tmux("send-keys", "-t", self.name, *values)

    def types(self, value):
        tmux("send-keys", "-l", "-t", self.name, value)

    def say(self, text):
        tmux("set-buffer", "-b", self.name, text)
        tmux("paste-buffer", "-p", "-b", self.name, "-t", self.name)
        self.keys("Enter")

    def stops(self, question, done, picture=None):
        """Ctrl+X twice. The second counts for five seconds, which a busy machine can take between two keys:
        only when the question is there once more was it late, and is answered again."""
        self.keys("C-x")
        self.sees(question)
        if picture:
            self.screen(picture)
        for _ in range(3):
            self.keys("C-x")
            self.until(lambda: done() or question in self.pane(), f"nothing came of {question!r}", 30)
            time.sleep(1)
            if done() or question not in self.pane():
                break
        self.until(done, f"{question!r} was answered and nothing stopped", 30)

    def row(self, name):
        """A member's row in the pane, past the mark of the one that is picked."""
        return next((line for line in self.pane().splitlines() if re.match(rf"^[› ] \S {name}\b", line)), "")

    def screen(self, name):
        shown = self.pane()
        assert all(len(line) <= self.columns for line in shown.splitlines()), shown
        (evidence / f"{name}-{self.size}.txt").write_text(shown)
        (evidence / f"{name}-{self.size}.ansi").write_text(tmux("capture-pane", "-p", "-e", "-t", self.name))

    def passed(self, label):
        global checks
        checks += 1
        print(f"PASS {self.size} {label}", flush=True)


def scenarios(size):
    tui = Terminal(size)
    try:
        assert "/swarm" not in tui.pane(), tui.pane()
        tui.say("/swarm")
        tui.sees("This chat has no team")
        tui.passed("without a team there is nothing of it but what /swarm says")

        # A refused line stays in the box, to be finished: this is the rest of it.
        tui.say(" People sign in with a passkey.")
        for member, brief in (("@backend · Endpoints and storage · worktree", "Take `t1`, then `t2`."),
                              ("@ui · Sign-in screen · worktree", "Read the screen, then wait for the API.")):
            tui.sees(member, "a member did not wait to be allowed")
            for text in ("Start a team member", brief):
                assert text in tui.pane(), tui.pane()
            tui.screen(f"allow-{member[1:3]}")
            tui.keys("y")
            tui.gone(member)
        tui.until(lambda: re.search(r"/swarm (\d working · )?(active · )?1/3", tui.pane()),
                  "the band does not count the team")
        tui.sees("The API is agreed.")
        assert "/swarm People sign in" in tui.pane(), tui.pane()
        tui.screen("band")
        tui.passed("each member starts once it is allowed, and the band counts the team")

        tui.say("/swarm")
        tui.sees("Tasks")
        tui.until(lambda: "idle" in tui.row("ui") and "idle" in tui.row("coordinator"), "the team did not settle")
        shown = tui.pane()
        for text in ("Passkey sign-in", "Endpoints and storage", "Agree on the passkey API", "1/3", "Board",
                     "Post to the board"):
            assert text in shown, f"{size}: {text!r} is missing\n{shown}"
        listed = subprocess.run(["git", "worktree", "list"], cwd=tui.project, text=True, capture_output=True).stdout
        assert len(listed.splitlines()) == 3, listed
        tui.screen("pane")
        tui.passed("the pane shows members, tasks and the board")

        # The second member down: ui. Named, it wakes and works.
        tui.keys("Down", "Down", "Tab")
        tui.sees("@ui ")
        tui.types("start now, the API is written down")
        tui.keys("Enter")
        tui.until(lambda: "working" in tui.row("ui"), "the member did not wake")
        tui.sees("start now, the API is written down")
        tui.sees("1 working · 1/3")
        tui.screen("woken")
        tui.keys("Up")
        tui.types("@backend Which database?")
        tui.keys("Enter")
        tui.sees("SQLite, in a table of its own.", "the member did not answer on the board")
        tui.passed("a member that is mentioned wakes, works and answers on the board")

        tui.keys("Enter")
        tui.sees("Next is the storage.", "the member's chat did not open")
        tui.screen("member-chat")
        # It has no prompt: what is typed there begins a message to that member.
        tui.types("go")
        tui.sees("@backend go")
        tui.keys("C-u", "Escape")
        tui.sees("Next is the storage.")
        tui.keys("Enter")
        tui.sees("Post to the board")
        tui.keys("Up", "Up", "Up", "Enter")
        tui.sees("Two people are on it.", "the coordinator's chat did not open")
        tui.passed("a member's chat opens from the pane, and the coordinator's again")

        # The team is the server's: the next terminal finds it at work.
        tmux("kill-session", "-t", tui.name)
        tui.open("--continue", ready="/swarm 1 working · 1/3")
        tui.say("/swarm")
        tui.sees("SQLite, in a table of its own.")
        tui.passed("a terminal that opens later finds the team as it is")

        tui.keys("Down", "Down")
        tui.stops("ctrl+x again stops ui", lambda: "stopped" in tui.row("ui"))
        tui.keys("Up", "Up")
        tui.stops("ctrl+x again stops the whole team", lambda: "Post to the board" not in tui.pane(), "stop")
        tui.screen("stopped")
        tui.keys("Escape")
        tui.sees("Two people are on it.")
        tui.gone("/swarm 1")
        kept = subprocess.run(["git", "worktree", "list"], cwd=tui.project, text=True, capture_output=True).stdout
        assert len(kept.splitlines()) == 3, kept
        tui.screen("after")
        tui.passed("one member stops, then the team; its worktrees stay and the band is clear again")
    finally:
        tui.end()


def headless():
    """`pengby run` leaves a team at work, or waits until its last member has reported."""
    global checks
    home = Project("run")
    try:
        def run(*args):
            return subprocess.run([str(BINARY), "--workspace", str(home.project), "run", "--yolo", *args],
                                  cwd=home.project, env=home.env, text=True, capture_output=True,
                                  stdin=subprocess.DEVNULL, timeout=240)

        waited = run("--wait-background", "/swarm People sign in with a passkey.")
        assert waited.returncode == 0, waited.stdout + waited.stderr
        said = [waited.stdout.find(text) for text in ("Two people are on it.", "The API is agreed.")]
        assert -1 < said[0] < said[1], waited.stdout + waited.stderr
        home.model.script = {
            "coordinator": [
                call("team_create", title="Slow work", goal="Take a while."),
                call("team_spawn", name="slow", role="Takes a while", workspace="inherit", brief="Take a while."),
                say("One person is on it."),
            ],
            "slow": [say("Never said.", hold=True)],
        }
        left = run("/swarm Take a while.")
        assert left.returncode == 0, left.stdout + left.stderr
        assert "One person is on it." in left.stdout, left.stdout + left.stderr
        assert "1 team member continues on the Pengby server." in left.stderr, left.stdout + left.stderr
        checks += 1
        print("PASS run: it names the team it leaves at work, and --wait-background waits for its reports", flush=True)
    finally:
        home.end()


root = Path(tempfile.mkdtemp(prefix="haarness-swarm-", dir=os.environ.get("HAARNESS_E2E_DIR"))).resolve()
evidence = Path(os.environ.get("SWARM_EVIDENCE", root / "evidence"))
evidence.mkdir(parents=True, exist_ok=True)
try:
    for size in SIZES:
        headless() if size == "run" else scenarios(size)
    print(f"PASS {checks} team scenarios.", flush=True)
finally:
    subprocess.run(["tmux", "-L", SOCKET, "kill-server"], capture_output=True)
    e2e_scratch.settle(root)
