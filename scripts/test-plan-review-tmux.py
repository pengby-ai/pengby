#!/usr/bin/env python3
"""Plans that wait for the person and reports of finished work, in a real TUI in tmux on the echo provider.

At 80x24 and at 120x36, in Yolo, where a rule would answer anything else: a plan is sent back with what
to change, put away, approved, and approved with a fresh context. Its answers are not taken from a
message begun with the same letter, a plan outlives the terminal it was shown in, and its row opens to
the plan. A report shows its checks, files and next steps, and a next step goes to the message box when
clicked. No line runs past the terminal.
Pane captures, with their colours, go to PLAN_EVIDENCE.

Usage: HAARNESS_BIN=target/debug/pengby python3 scripts/test-plan-review-tmux.py [80x24 ...]
Set HAARNESS_E2E_DIR to keep the run's state under a chosen folder.
"""
import json
import os
import re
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
SOCKET = f"haarness-plan-{os.getpid()}"
SIZES = sys.argv[1:] or ["80x24", "120x36"]
PLAN = {
    "kind": "plan",
    "title": "Retry uploads that fail on a flaky network",
    "summary": "A failed upload is tried twice more, a little later each time, before anyone is told.",
    "body": "\n".join([
        "## Approach", "", "Wrap the request in `retry()` and wait longer after each failure.", "",
        "```ts", "await retry(() => send(file), { attempts: 3 });", "```", "",
        "## Files", "", "| File | Change |", "| --- | --- |",
        "| `src/upload.ts` | Calls `retry()` |", "| `src/retry.ts` | New |", "",
        "## Risks", "", "- A server that took the file and lost the answer gets it twice.", "",
        "## Verification", "", "1. A server that fails once, twice and always",
        "2. A real upload with the network cut half way", "", "LAST LINE OF THE PLAN",
    ]),
}
REPORT = {
    "kind": "report",
    "title": "Uploads now survive a flaky network",
    "summary": "A failed upload is tried twice more before anyone is told. Each one carries an id.",
    "checks": [
        {"label": "42 tests passed", "status": "passed"},
        {"label": "typecheck", "status": "passed"},
        {"label": "Safari", "status": "skipped", "detail": "not on this computer"},
        {"label": "lint", "status": "failed", "detail": "2 warnings"},
    ],
    "files": [
        {"path": "src/upload.ts", "additions": 24, "deletions": 6},
        {"path": "src/retry.ts", "additions": 41, "deletions": 0},
        {"path": "tests/upload.test.ts", "additions": 58, "deletions": 2},
        {"path": "docs/uploads.md", "additions": 9, "deletions": 1},
    ],
    "body": "The wait doubles after each failure and stops at eight seconds.",
    "next_steps": ["Write the changelog entry", "Add the retry limit to the settings page"],
}

root = Path(tempfile.mkdtemp(prefix="haarness-plan-", dir=os.environ.get("HAARNESS_E2E_DIR"))).resolve()
evidence = Path(os.environ.get("PLAN_EVIDENCE", root / "evidence"))
evidence.mkdir(parents=True, exist_ok=True)
project = root / "project"
(project / ".haarness").mkdir(parents=True)
(project / ".haarness/config.toml").write_text(
    '[defaults]\nprovider="echo"\nmodel="echo-1"\napproval_mode="yolo"\n'
)
env = clean_env()
env.update(
    HAARNESS_HOME=str(root / "home"),
    HAARNESS_DATA_DIR=str(root / "data"),
    HAARNESS_TEST_PROVIDER="1",
    HAARNESS_NO_CONNECT_PROMPT="1",
    LANG="en_US.UTF-8",
    LC_ALL="en_US.UTF-8",
    COLORTERM="truecolor",
)
checks = 0


def tmux(*args):
    return subprocess.run(["tmux", "-L", SOCKET, *map(str, args)], check=True, text=True, capture_output=True,
                          timeout=30).stdout


class Terminal:
    """One TUI in a pane of its own size."""

    def __init__(self, size):
        self.size = size
        self.columns, self.rows = map(int, size.split("x"))
        self.opens = 0
        self.open("--agent", "plan")

    def open(self, *arguments, ready="Ask anything"):
        self.opens += 1
        self.name = f"plan-{self.size}-{self.opens}"
        tmux("new-session", "-d", "-x", self.columns, "-y", self.rows, "-s", self.name,
             pane_command(env, [BINARY, "--workspace", project, "--trust-project", "--approvals", "yolo", *arguments]))
        self.sees(ready, "the TUI did not open")

    def pane(self):
        return tmux("capture-pane", "-p", "-t", self.name)

    def card(self):
        """The docked card alone: the message that asked for the plan holds its text too."""
        before, heading, rest = self.pane().rpartition("▎ ◆ Plan · ")
        return heading and heading + rest

    def until(self, check, label, seconds=60):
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

    def click(self, text):
        for y, line in enumerate(self.pane().splitlines(), 1):
            if text in line:
                x = line.index(text) + 2
                self.types(f"\x1b[<0;{x};{y}M\x1b[<0;{x};{y}m")
                return
        raise AssertionError(f"{self.size}: nothing to click: {text!r}\n{self.pane()}")

    def screen(self, name):
        shown = self.pane()
        assert all(len(line) <= self.columns for line in shown.splitlines()), shown
        (evidence / f"{name}-{self.size}.txt").write_text(shown)
        (evidence / f"{name}-{self.size}.ansi").write_text(tmux("capture-pane", "-p", "-e", "-t", self.name))

    def passed(self, label):
        global checks
        checks += 1
        print(f"PASS {self.size} {label}", flush=True)

    def idle(self):
        """The turn is over: the band is back to counting tokens."""
        self.until(lambda: re.search(r"\d+↑ \d+↓\s*$", self.pane().rstrip()), "the turn goes on")

    def present(self, shown):
        self.idle()
        self.say(f"!tool present {json.dumps(shown)}")

    def plan(self, **more):
        self.present({**PLAN, **more})
        self.until(lambda: "Approve & build" in self.card(), "the plan did not come up")


def scenarios(size):
    tui = Terminal(size)
    tui.say("The codename is heliotrope.")
    tui.sees("Echo", "the first reply did not come") if "Echo" in tui.pane() else tui.until(
        lambda: tui.pane().count("heliotrope") > 1, "the first reply did not come")

    tui.plan()
    shown = tui.card()
    for text in ("Plan · Retry uploads", "Approve & build", "Approve & clear", "Request changes", "Dismiss"):
        assert text in shown, f"{size}: {text!r} is missing\n{shown}"
    assert "LAST LINE" not in shown, shown
    tui.screen("plan")
    for _ in range(6):
        tui.keys("NPage")
    tui.until(lambda: "LAST LINE OF THE PLAN" in tui.card(), "the plan does not scroll to its end")
    tui.screen("plan-end")
    tui.passed("a plan waits in Yolo and scrolls to its end inside the card")

    tui.types("add a note")
    tui.until(lambda: "add a note" in tui.pane(), "a message begun with an answer's letter was cut")
    assert "Approve & build" in tui.pane(), tui.pane()
    tui.keys("C-u", "C-g")
    time.sleep(0.4)
    tui.passed("a message that begins with an answer's letter goes to the message box")

    tui.keys("r")
    tui.sees("What would you change?")
    tui.types("Try three times, and log each one")
    tui.sees("Try three times, and log each one")
    tui.screen("feedback")
    tui.keys("Escape")
    tui.sees("Request changes")
    tui.keys("r")
    tui.sees("Try three times, and log each one")
    tui.keys("Enter")
    tui.sees("Changes requested")
    tui.until(lambda: not tui.card(), "the card stayed")
    tui.screen("revised")
    tui.passed("what to change is written in the card, kept over Escape, and sent back")

    tui.plan(title="Retry uploads three times")
    tui.keys("d")
    tui.sees("Dismissed")
    tui.passed("a plan is put away")

    # The plan is the server's: it is still there for the next terminal.
    tui.plan(title="Retry uploads and log each try")
    tmux("kill-session", "-t", tui.name)
    tui.open("--continue", ready="◆ Plan · Retry uploads and log each try")
    tui.until(lambda: "Approve & build" in tui.card(), "the plan was gone with its terminal")
    tui.sees("waiting for your decision")
    tui.keys("a")
    tui.sees("Approved · Switched to build")
    tui.until(lambda: not tui.card(), "the card stayed")
    tui.until(lambda: "build" in "\n".join(tui.pane().splitlines()[-6:]), "the prompt does not name the new agent")
    tui.screen("approved")
    tui.passed("a plan outlives its terminal, and approved it moves the chat to build")

    tui.plan(title="Start over from this plan")
    tui.keys("c")
    tui.sees("Approved with fresh context")
    tui.sees("only the approved plan")
    tui.screen("fresh-context")
    tui.click("Plan · Start over from this plan")
    # Opened it can be taller than the terminal, so look for its last line. The
    # message that asked for the plan ends in the same words, behind a bar.
    tui.until(lambda: any(line.strip() == "LAST LINE OF THE PLAN" for line in tui.pane().splitlines()),
              "the decided plan does not open")
    tui.screen("reread")
    tui.passed("a fresh context is marked in the conversation, and the decided plan opens to read again")

    tui.present(REPORT)
    tui.sees(REPORT["next_steps"][1], "the report did not come up")
    tui.idle()
    tui.screen("report")
    shown = tui.pane()
    if REPORT["title"] not in shown:
        # A short terminal shows the end of it: the headline is a page up.
        tui.keys("PPage")
        tui.sees(REPORT["title"], "the report's headline is not above")
        tui.screen("report-top")
        shown = tui.pane() + shown
        tui.keys("End")
        tui.sees(REPORT["next_steps"][1])
    # The card's own lines: the message that asked for it holds its text too.
    shown = "\n".join(line for line in shown.splitlines() if "│" in line)
    for text in (REPORT["title"], "✓ 42 tests passed", "lint", "4 files", "Details", REPORT["next_steps"][0]):
        assert text in shown, f"{size}: {text!r} is missing\n{shown}"
    assert "eight seconds" not in shown, shown
    tui.click(REPORT["next_steps"][0])
    tui.until(lambda: tui.pane().count(REPORT["next_steps"][0]) == 2, "the next step is not in the message box")
    tui.screen("next-step")
    tui.passed("a report waits for nobody, and its next step goes to the message box when clicked")


try:
    for size in SIZES:
        scenarios(size)
    print(f"PASS {checks} plan and report scenarios in the TUI.", flush=True)
finally:
    subprocess.run(["tmux", "-L", SOCKET, "kill-server"], capture_output=True)
    e2e_scratch.stop_server(BINARY, project, env)
    e2e_scratch.settle(root)
