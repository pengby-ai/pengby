#!/usr/bin/env python3
"""Identical behavioral scenarios through TS, Python sync and Python async SDKs.

No raw HTTP substitutes for SDK operations. The controller only prepares local
fixtures, checks filesystem outcomes, and records success coverage per method.
"""

import base64
import json
import os
from pathlib import Path
import queue
import shutil
import subprocess
import sys
import threading
import time
import jsonschema
from uuid import uuid4
from server import Fixture, ROOT, BINARY


class Runner:
    def __init__(self, mode, fixture):
        python = Path(
            os.environ.get("SDK_PYTHON", ROOT / "sdks/python/.venv/bin/python")
        )
        args = (
            ["node", str(ROOT / "sdks/tests/runner.mjs")]
            if mode == "typescript"
            else [str(python), str(ROOT / "sdks/tests/runner.py"), mode]
        )
        self.process = subprocess.Popen(
            args,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            env={**os.environ, "SDK_URL": fixture.url, "SDK_TOKEN": fixture.token},
        )
        self.responses = queue.Queue()
        self.errors = []
        self.covered = set()
        self.spec = json.loads((ROOT / "sdks/openapi.json").read_text())
        self.operations = {
            op["name"]: op
            for op in json.loads((ROOT / "sdks/operations.json").read_text())
        }

        def stdout():
            for line in self.process.stdout:
                self.responses.put(line)
            self.responses.put(None)

        def stderr():
            for line in self.process.stderr:
                self.errors.append(line)

        threading.Thread(target=stdout, daemon=True).start()
        threading.Thread(target=stderr, daemon=True).start()

    def ask(self, name, args, kwargs):
        self.process.stdin.write(
            json.dumps({"name": name, "args": args, "kwargs": kwargs}) + "\n"
        )
        self.process.stdin.flush()
        line = self.responses.get(timeout=60)
        assert line is not None, "".join(self.errors)[-3000:]
        return json.loads(line)

    def call(self, name, *args, error=None, **kwargs):
        result = self.ask(name, args, kwargs)
        # On a busy computer the server cannot always tell which program sent
        # a request in time; it changed nothing and says to try again.
        for _ in range(5):
            if result["ok"] or result.get("code") != "unknown_sender":
                break
            time.sleep(0.5)
            result = self.ask(name, args, kwargs)
        if error is not None:
            assert not result["ok"] and result.get("status") == error, (name, result)
            return result
        assert result["ok"], (name, result)
        op = self.operations.get(name)
        if op and not op.get("stream") and not op.get("binaryResponse"):
            jsonschema.validate(
                result.get("value"),
                {**op["response"], "components": self.spec["components"]},
            )
        self.covered.add(name)
        return result.get("value")

    def until(self, name, *args, predicate=lambda x: bool(x)):
        deadline = time.monotonic() + 15
        while time.monotonic() < deadline:
            value = self.call(name, *args)
            if predicate(value):
                return value
            time.sleep(0.05)
        raise AssertionError("Timed out: " + name)

    def close(self):
        self.process.stdin.close()
        try:
            self.process.wait(timeout=5)
        except subprocess.TimeoutExpired:
            self.process.kill()
            self.process.wait()
            raise AssertionError("SDK runner did not release its resources")
        assert self.process.returncode == 0, "SDK runner failed during cleanup"
        self.process.stdout.close()
        self.process.stderr.close()


def teams(c, runner):
    """A chat makes a team; the person reads its board, writes on it and stops it."""
    lead = c("create_thread", {"title": "SDK team", "provider": "echo", "model": "echo-1"})["id"]
    assert c("list_teams", {"threadId": lead}) == []
    wanted = {"title": "Faster start", "goal": "Pengby opens in a second.", "tasks": [{"title": "Measure it"}]}
    making = c("start_turn", lead, {"requestId": str(uuid4()), "text": f"!tool team_create {json.dumps(wanted)}"})
    assert c("wait_turn", making["id"], {"timeout_ms": 10000})["status"] == "completed"
    [listed] = c("list_teams", {"threadId": lead, "limit": 1})
    assert (listed["title"], listed["rootThreadId"], listed["status"]) == ("Faster start", lead, "active"), listed
    team = c("get_team", listed["id"])
    assert [(row["name"], row["threadId"]) for row in team["members"]] == [("coordinator", lead)], team
    assert [(row["title"], row["status"]) for row in team["tasks"]] == [("Measure it", "open")], team
    # A message that names nobody is the coordinator's, and wakes it.
    c("post_team_message", listed["id"], {"body": "  "}, error=400)
    said = c("post_team_message", listed["id"], {"body": "Start with the cold start."})
    assert (said["author"], said["body"]) == ("user", "Start with the cold start."), said
    runner.until("list_items", lead, predicate=lambda items: "Start with the cold start." in json.dumps(items))
    runner.until("active_turn", lead, predicate=lambda value: value is None)
    assert [row["id"] for row in c("get_team", listed["id"])["messages"]] == [said["id"]]
    stopped = c("stop_team", listed["id"], {})
    assert stopped["team"]["team"]["status"] == "stopped", stopped
    c("post_team_message", listed["id"], {"body": "Go on"}, error=409)
    c("get_team", str(uuid4()), error=404)


def engines(c, tid):
    """Another agent on this computer: set up, given work, given a chat."""
    known = {engine["id"]: engine for engine in c("list_engines")}
    assert not any(engine["enabled"] for engine in known.values()), known
    python = os.environ.get("SDK_PYTHON", str(ROOT / "sdks/python/.venv/bin/python"))
    added = c(
        "add_engine",
        {
            "id": "sdk-engine",
            "config": {
                "name": "SDK engine",
                "protocol": "acp",
                "command": python,
                "args": [str(ROOT / "sdks/tests/engine.py")],
            },
        },
    )
    assert added["enabled"] is False and added["available"] is True, added
    assert c("update_engine", "sdk-engine", {"enabled": True})["enabled"] is True
    probed = c("probe_engine", "sdk-engine", {"refresh": True})
    assert probed.get("error") is None and probed["models"][0]["id"] == "tiny", probed

    call = {"engine": "sdk-engine", "prompt": "Look at the fixture"}
    work = c(
        "start_turn",
        tid,
        {
            "requestId": str(uuid4()),
            "text": "!tool delegate_harness " + json.dumps(call),
            "autoApprove": True,
        },
    )
    c("wait_turn", work["id"], {"timeout_ms": 20000})
    result = [
        item["data"]
        for item in c("list_items", tid)
        if item["data"]["type"] == "tool_result"
        and item["data"]["name"] == "delegate_harness"
    ][-1]
    assert "Engine: Look at the fixture" in result["output"], result
    child = result["metadata"]["childThreadId"]
    promoted = c("promote_thread", child, {"title": "Fixture review"})["thread"]
    assert promoted["isSubagent"] is False, promoted
    assert promoted["engine"]["instanceId"] == "sdk-engine", promoted

    chat = c(
        "create_thread",
        {"title": "Handed over", "provider": "echo", "model": "echo-1"},
    )
    engine = {"type": "external", "instanceId": "sdk-engine", "driverId": "acp"}
    engine["driverId"] = promoted["engine"]["driverId"]
    moved = c("handoff_thread", chat["id"], {"targetEngine": engine})["thread"]
    assert moved["engine"] == engine, moved
    said = c("chat", chat["id"], "Hello engine")
    assert said["text"] == "Engine: Hello engine", said
    assert c("list_items", chat["id"])[0]["data"]["type"] == "handoff"

    listed = c("engine_registry", {})["entries"]
    assert [entry["id"] for entry in listed] == ["sdk-listed"], listed
    installed = c("install_engine", "sdk-listed", {"version": "2.0.0"})
    c("remove_engine", installed["id"])
    c("remove_engine", "codex", error=409)
    c("remove_engine", "sdk-engine")
    assert {engine["id"] for engine in c("list_engines")} == set(known)


def local_models(c, until):
    """Pengby Model Runner, whose program is `model_runner.py`: started by the
    server, its models downloaded, used and removed, and stopped again."""
    before = c("runner_status")
    assert before["installed"] and not before["running"], before
    assert c("runner_catalog")["running"] is False
    started = c("start_runner")
    assert started["running"] and started["version"] == "0.4.0", started
    assert "stand-in-token" not in json.dumps(started), started
    fits = {model["id"]: model["fit"] for model in c("runner_catalog")["models"]}
    assert fits["gpt-oss:20b"] == "fits_tight", fits
    assert c("set_runner_engine", {"engine": "ggml"})["engine"] == "ggml"
    c("set_runner_engine", {"engine": "rack"}, error=400)
    download = c("pull_runner_model", {"model": "gemma3:12b"})
    assert download["model"] == "gemma3:12b", download
    until("runner_models", predicate=lambda found: any(model["id"] == "gemma3:12b" for model in found["models"]))
    assert c("runner_downloads")["running"] is True
    dropped = c("pull_runner_model", {"model": "gpt-oss:20b"})
    c("cancel_runner_download", dropped["id"])
    assert all(row["id"] != dropped["id"] for row in c("runner_downloads")["downloads"])
    # The server finds the runner by itself and offers its models.
    until("providers", predicate=lambda found: any(
        provider["id"] == "pengby-runner" and any(model["id"] == "gemma3:12b" for model in provider["models"])
        for provider in found
    ))
    chat = c("create_thread", {"provider": "pengby-runner", "model": "gemma3:12b"})
    said = c("chat", chat["id"], "Hello runner")
    assert said["text"] == "Local: Hello runner", said
    c("unload_runner_model", "gemma3:12b")
    c("remove_runner_model", "gemma3:12b")
    c("remove_runner_model", "gemma3:12b", error=404)
    assert [model["id"] for model in c("runner_models")["models"]] == ["qwen3:4b"]
    assert [peer["name"] for peer in c("runner_cluster")["peers"]] == ["studio-linux"]
    assert c("stop_runner")["running"] is False
    assert c("runner_models")["running"] is False


def scenario(mode):
    with Fixture() as fixture:
        runner = Runner(mode, fixture)
        c = runner.call
        try:
            assert c("health")["status"] == "ok"
            assert "components" in c("openapi")
            assert c("info")["workspace"] == str(fixture.workspace)
            for name in (
                "providers",
                "refresh_providers",
                "agents",
                "commands",
                "lsp_status",
                "formatter_status",
                "tool_catalog",
                "projects",
                "workspaces_list",
                "workspace_refs",
                "workflows",
                "skills",
                "plugins",
                "mcp_servers",
                "list_threads",
                "list_ptys",
                "active_turns",
                "list_permissions",
                "list_questions",
                "list_elicitations",
                "list_plan_reviews",
                "list_teams",
            ):
                c(name)
            c("host_projects")
            assert c("host_directories", {"path":str(fixture.workspace)})["path"] == str(fixture.workspace)
            opened = c("host_open", {"path":str(fixture.workspace)})
            assert opened["path"] == str(fixture.workspace)
            c("host_close", opened["id"])
            assert all(row["id"] != opened["id"] for row in c("host_projects")["workspaces"])
            assert c("host_open", {"path":str(fixture.workspace)})["id"] == opened["id"]
            assert c("list_files", {"path": ""})["entries"]
            file_cursor = c("info")["eventCursor"]
            document = c("read_file", {"path": "fixture.txt"})
            updated = c("write_file", {"path": "fixture.txt", "content": "edited via SDK\n", "revision": document["revision"]})
            assert updated["content"] == "edited via SDK\n"
            c("write_file", {"path": "fixture.txt", "content": "stale", "revision": document["revision"]}, error=409)
            c("write_file", {"path": "fixture.txt", "content": "before\n", "revision": updated["revision"]})
            c("read_file", {"path": "../outside"}, error=400)
            c("mutate_file", {"action": "mkdir", "path": "empty-dir"})
            c("mutate_file", {"action": "rename", "path": "empty-dir", "target": "renamed-dir"})
            c("mutate_file", {"action": "delete", "path": "renamed-dir", "confirm": True})
            file_events = c("events", file_cursor, 5)
            assert all(e["type"] == "files.updated" for e in file_events), file_events
            assert [e["payload"]["path"] for e in file_events] == ["fixture.txt", "fixture.txt", "empty-dir", "empty-dir", "renamed-dir"]

            assert c("bad_auth", error=401)["retryable"] is False
            c("get_thread", str(uuid4()), error=404)
            c("create_thread", {"title": []}, error=422)
            thread = c(
                "create_thread",
                {"title": "SDK lifecycle", "provider": "echo", "model": "echo-1"},
            )
            tid = thread["id"]
            assert c("get_thread", tid)["id"] == tid
            with fixture.browser_host(tid) as browser_calls:
                browser = c("call_browser_tool", tid, {
                    "name": "browser_tabs_list", "arguments": {},
                })
                assert browser["isError"] is False, browser
                assert json.loads(browser["output"])["tabs"] == []
                assert len(browser_calls) == 2
                assert browser_calls[0]["inspect"] is True
                c("call_browser_tool", tid, {"name": "bash", "arguments": {}}, error=400)
            # Pengby for Chrome: one profile serving the chat from the user's Chrome.
            chrome_tab = "tab_" + str(uuid4())
            with fixture.extension_host(tid, chrome_tab) as chrome_calls:
                hosts = c("list_browser_hosts", {"thread": tid})
                assert hosts["hosts"][0]["name"] == "Google Chrome", hosts
                assert hosts["hosts"][0]["threadTabs"] == 1, hosts
                assert hosts["chrome"]["everConnected"] is True, hosts
                assert hosts["chrome"]["globalEnabled"] is True, hosts
                assert hosts["chrome"]["blockedBy"] is None, hosts
                listed = c("call_browser_tool", tid, {
                    "name": "browser_tabs_list", "arguments": {},
                })
                assert listed["isError"] is False, listed
                assert listed["metadata"]["browser"] == "chrome", listed
                assert listed["metadata"]["result"]["tabs"][0]["browser"] == "chrome", listed
                assert len(chrome_calls) == 2
            extension = c("connect_browser_extension_host", {
                "type": "hello",
                "browser": {"id": str(uuid4()), "kind": "chrome", "name": "Google Chrome",
                            "label": None, "version": "154.0.8037.98"},
                "extension": {"version": "0.1.1"},
                "paused": False, "stopped": False, "focusedAt": 2,
            })
            assert extension["type"] == "attached" and extension["version"] == 1, extension
            assert isinstance(extension["server"]["pid"], int), extension
            host = c("connect_browser_host", tid)
            assert host["type"] == "attached"
            # Real TCP tunnel through the browser host API to a plain web server on this computer. One to the Pengby
            # server itself is refused: what came through it would arrive from the server.
            from urllib.parse import urlsplit
            from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

            class Healthy(BaseHTTPRequestHandler):
                def do_GET(self):
                    self.send_response(200)
                    self.send_header("Content-Length", "2")
                    self.end_headers()
                    self.wfile.write(b"ok")

                def log_message(self, *args):
                    pass

            web = ThreadingHTTPServer(("127.0.0.1", 0), Healthy)
            threading.Thread(target=web.serve_forever, daemon=True).start()
            own = {"host": "127.0.0.1", "port": urlsplit(fixture.url).port}
            c("browser_tunnel", tid, "open", {"lease": host["lease"], "target": own}, error=400)
            target = {"host": "127.0.0.1", "port": web.server_address[1]}
            tunnel = c("browser_tunnel", tid, "open", {"lease":host["lease"], "target": target})
            c("browser_tunnel", tid, "write", {"lease":host["lease"], "id": tunnel, "data": base64.b64encode(b"GET /healthz HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n").decode()})
            data = c("browser_tunnel", tid, "read", {"lease":host["lease"], "id": tunnel})
            assert b"200 OK" in base64.b64decode(data["data"])
            c("browser_tunnel", tid, "close", {"lease":host["lease"], "id": tunnel})
            draft = str(uuid4())
            host = c("connect_draft_browser_host", draft)
            lease = host["lease"]
            tunnel = c("draft_browser_tunnel", draft, "open", {"lease": lease, "target": target})
            c("draft_browser_tunnel", draft, "close", {"lease": lease, "id": tunnel})
            adopted_thread = c("create_thread", {"title":"Draft browser adoption"})["id"]
            assert c("adopt_browser_draft", draft, {"thread": adopted_thread, "lease": lease})["adopted"]
            c("update_thread", adopted_thread, {"archived": True})
            c("draft_browser_tunnel", draft, "close", {"lease": "incorrect-lease", "id": tunnel}, error=400)
            web.shutdown()
            web.server_close()
            # A pre-existing published share is read through the SDK's HTML route.
            share = uuid4().hex + uuid4().hex
            shares = fixture.data / "data" / "shares"
            shares.mkdir(parents=True, exist_ok=True)
            (shares / (share + ".json")).write_text(json.dumps({"token":share,"threadId":tid,"title":"SDK shared chat","createdAt":"2026-09-28T00:00:00Z","expiresAt":"2099-01-01T00:00:00Z","messages":[{"role":"You","text":"SDK_SHARE_PROOF"}]}))
            assert "SDK_SHARE_PROOF" in c("read_shared_session", share)
            assert c("update_thread", tid, {"title": "Renamed"})["title"] == "Renamed"
            cursor = c("info")["eventCursor"]
            turn = c(
                "start_turn", tid, {"requestId": str(uuid4()), "text": "Hello SDK"}
            )
            assert c("get_turn", turn["id"])["id"] == turn["id"]
            assert (
                c("wait_turn", turn["id"], {"timeout_ms": 10000})["status"]
                == "completed"
            )
            assert c("active_turn", tid) is None
            activity = c("thread_activity", tid)
            assert activity["activeTurn"] is None and activity["background"] == 0, activity
            assert activity["lastTurn"]["id"] == turn["id"], activity
            items = c("list_items", tid)
            assert any(x["data"].get("text") == "Echo: Hello SDK" for x in items)
            assert c("list_items", tid, {"after": items[-1]["sequence"]}) == []
            assert c("thread_usage", tid)["outputTokens"] > 0
            assert c("manage_resource", "profiles", {"action": "view"})["title"] == "Configuration profiles"
            assert "skills" in c("capabilities")
            c("capabilities", {"action":"create","kind":"skill","name":"sdk-marketplace","scope":"local","description":"SDK marketplace proof","instructions":"Return SDK marketplace proof."})
            runner.until("skills", predicate=lambda rows:any(row["name"]=="sdk-marketplace" for row in rows))
            c("capabilities", {"action":"disable","kind":"skill","name":"sdk-marketplace","scope":"local"})
            runner.until("skills", predicate=lambda rows:all(row["name"]!="sdk-marketplace" for row in rows))
            c("capabilities", {"action":"enable","kind":"skill","name":"sdk-marketplace","scope":"local"})
            runner.until("skills", predicate=lambda rows:any(row["name"]=="sdk-marketplace" for row in rows))
            c("capabilities", {"action":"remove","kind":"skill","name":"sdk-marketplace","scope":"local"})
            resource_id,version_id=str(uuid4()),str(uuid4())
            manifest={"manifestVersion":1,"resource":{"id":resource_id,"slug":"sdk-proof","kind":"mcp","name":"SDK proof"},"version":{"id":version_id,"number":1,"status":"approved","yanked":False},"lock":{"resourceId":resource_id,"versionId":version_id},"install":{"mcp":{"config":{"type":"remote","url":"http://127.0.0.1:9/mcp","enabled":False},"env_placeholders":[]}},"compatibility":{},"capabilities":{}}
            c("marketplace",{"action":"install","manifest":manifest,"scope":"local"})
            assert any(row["id"]==resource_id for row in c("marketplace",{"action":"installed"}))
            for action in ("disable","enable","remove"):
                c("marketplace",{"action":action,"id":resource_id,"scope":"local"})
            assert not c("marketplace",{"action":"installed"})
            events = c("events", cursor, 2)
            assert (
                len(events) == 2
                and events[0]["eventId"] > cursor
                and events[1]["eventId"] > events[0]["eventId"]
            )
            replay = c("events", events[0]["eventId"], 1)
            assert replay[0]["eventId"] == events[1]["eventId"]
            chat = c("chat", tid, "Convenience chat")
            assert (
                chat["text"] == "Echo: Convenience chat"
                and chat["turn"]["status"] == "completed"
            ), chat
            # Idempotency: the exact request id does not start another turn.
            request = {"requestId": str(uuid4()), "text": "Idempotent"}
            first = c("start_turn", tid, request)
            second = c("start_turn", tid, request)
            assert first["id"] == second["id"]
            c("wait_turn", first["id"], {"timeout_ms": 10000})
            # Real prompts and lifecycle controls.
            slow = c("start_turn", tid, {"requestId": str(uuid4()), "text": "::mdslow"})
            assert c("active_turns")
            c("wait_turn", slow["id"], {"timeout_ms": 1}, error=409)
            queued = c(
                "queue_input", tid, {"text": "Queued input", "requestId": str(uuid4())}
            )
            assert queued["queued"]
            c("interrupt_turn", slow["id"])
            c("wait_turn", slow["id"], {"timeout_ms": 10000})
            c("interrupt_thread_tree", tid)
            # Interrupt acknowledges cancellation; a queued follow-up may still
            # be unwinding. Wait for durable idle before starting a new turn.
            deadline = time.monotonic() + 10
            while c("active_turn", tid) is not None:
                assert time.monotonic() < deadline, "thread did not settle after interruption"
                time.sleep(0.05)
            # Pending question + reply, then permission + reply using the actual tools.
            qturn = c(
                "start_turn",
                tid,
                {
                    "requestId": str(uuid4()),
                    "text": '!tool question {"prompt":"Pick a fixture value","choices":["yes","no"]}',
                },
            )
            questions = runner.until("list_questions")
            # Deferred messages are durable but stay outside model history while
            # the current task waits for a question response.
            deferred_id = str(uuid4())
            c("queue_input", tid, {"requestId": deferred_id, "text": "After the current task", "delivery": "queue"})
            pending_inputs = c("input_queue", tid)
            assert [item["id"] for item in pending_inputs["items"]] == [deferred_id]
            pending_inputs = c("change_input_queue", tid, {"action": "edit", "revision": pending_inputs["revision"], "id": deferred_id, "text": "Edited deferred task"})
            pending_inputs = c("change_input_queue", tid, {"action": "reorder", "revision": pending_inputs["revision"], "ids": [deferred_id]})
            pending_inputs = c("change_input_queue", tid, {"action": "remove", "revision": pending_inputs["revision"], "id": deferred_id})
            assert not pending_inputs["items"]
            # Steering the agent has not read can still be reworded, taken back
            # or moved to the queue.
            def steered(text):
                return c("queue_input", tid, {"requestId": str(uuid4()), "text": text, "delivery": "steer"})["item"]["id"]

            steer_id = steered("Steer the question")
            edited = c("edit_steered_input", tid, steer_id, {"text": "Steer the question, edited"})
            assert edited["id"] == steer_id and edited["data"]["text"] == "Steer the question, edited", edited
            taken = c("remove_steered_input", tid, steer_id)
            assert taken["removed"] and taken["itemId"] == steer_id, taken
            c("remove_steered_input", tid, steer_id, error=409)
            moved = c("defer_steered_input", tid, steered("Steer this later"))
            assert [item["text"] for item in moved["queue"]["items"]] == ["Steer this later"], moved
            pending_inputs = c("change_input_queue", tid, {"action": "remove", "revision": moved["queue"]["revision"], "id": moved["queue"]["items"][0]["id"]})
            assert not pending_inputs["items"]
            question = questions[0]
            pending = c("pending_question", tid)
            assert pending is not None
            qid = question.get("id", question.get("questionId"))
            c("reply_question", qid, {"answer": "yes"})
            assert (
                c("wait_turn", qturn["id"], {"timeout_ms": 10000})["status"]
                == "completed"
            )
            # A completed turn can still hold the chat for a moment while it settles.
            runner.until("active_turn", tid, predicate=lambda value: value is None)
            permission = c(
                "start_turn",
                tid,
                {
                    "requestId": str(uuid4()),
                    "text": '!tool bash {"command":"printf SDK_PERMISSION_OK"}',
                },
            )
            prompts = runner.until("list_permissions")
            pid = prompts[0].get("id", prompts[0].get("permissionId"))
            c("reply_permission", pid, {"decision": "once"})
            assert (
                c("wait_turn", permission["id"], {"timeout_ms": 10000})["status"]
                == "completed"
            )
            # Auto/Review is kept per chat on the server.
            approval = c("get_approval_mode", tid)
            assert approval["mode"] == "review", approval
            approval = c("set_approval_mode", tid, {"mode": "auto", "revision": approval["revision"]})
            assert approval["mode"] == "auto" and approval["explicit"], approval
            assert c("set_approval_mode", tid, {"mode": "inherit"})["mode"] == "review"
            # The preview tool records the exact version shown; clients fetch,
            # compare and restore it. Only a preview-capable client offers it.
            (fixture.workspace / "preview.md").write_text("# Shown\n")
            shown = c(
                "queue_input",
                tid,
                {"requestId": str(uuid4()), "preview": True, "text": '!tool preview {"filePath":"preview.md"}'},
            )
            assert c("wait_turn", shown["turn"]["id"], {"timeout_ms": 10000})["status"] == "completed"
            version = next(
                item["data"]["metadata"]["preview"]["version"]
                for item in c("list_items", tid)
                if item["data"]["type"] == "tool_result" and "preview" in (item["data"].get("metadata") or {})
            )
            assert c("preview_version", {"path": "preview.md", "hash": version})["content"] == "# Shown\n"
            (fixture.workspace / "preview.md").write_text("# Edited\n")
            current = c("current_preview", {"path": "preview.md"})["revision"]
            restored = c("restore_preview", {"path": "preview.md", "hash": version, "revision": current})
            assert restored["file"]["content"] == "# Shown\n" and restored["backup"]
            assert (fixture.workspace / "preview.md").read_text() == "# Shown\n"
            # Mutating tools and undo/redo prove filesystem and transcript consistency.
            c("chat", tid, '!tool write {"path":"fixture.txt","content":"after\\n"}')
            assert (fixture.workspace / "fixture.txt").read_text() == "after\n"
            assert c("last_turn_diff", tid)
            summary = c("last_turn_review", tid, {"summary": True})
            assert summary and all("before" not in f and "after" not in f for f in summary)
            detail = c("last_turn_review", tid, {"path": "fixture.txt"})
            assert len(detail) == 1 and detail[0]["after"] == "after\n"
            c("revert_thread", tid, {})
            assert (fixture.workspace / "fixture.txt").read_text() == "before\n"
            c("unrevert_thread", tid)
            assert (fixture.workspace / "fixture.txt").read_text() == "after\n"
            assert c("vcs_diff", {"mode": "working", "context": 4})
            c("vcs_diff", {"mode": "branch"})
            summary = c("vcs_diff", {"summary": True})
            assert summary and all("patch" not in f for f in summary)
            detail = c("vcs_diff", {"path": "fixture.txt", "context": 4})
            assert len(detail) == 1 and "+after" in detail[0]["patch"]
            # Branches: the uncommitted edit goes along and is counted.
            listing = c("vcs_branches", {"fetch": False})
            home = listing["current"]
            assert listing["repository"] and listing["dirty"] and home, listing
            made = c("vcs_checkout", {"branch": "sdk/fixture", "create": True})
            assert made["branch"] == "sdk/fixture" and made["previous"] == home, made
            assert (fixture.workspace / "fixture.txt").read_text() == "after\n"
            names = [b["name"] for b in c("vcs_branches")["branches"] if b["current"]]
            assert names == ["sdk/fixture"], names
            c("vcs_checkout", {"branch": "nowhere"}, error=404)
            assert c("vcs_checkout", {"branch": home})["created"] is False
            # Pull requests: a repository without a GitHub remote says so.
            assert c("vcs_pull_request")["unavailable"] == "not_github"
            listed = c("vcs_pull_requests", {"refresh": True})
            assert listed["pullRequests"] == [] and listed["unavailable"] == "not_github", listed
            # Follow-ups are numbered, found by key, and gone once removed.
            noted = c("create_followup", {"title": "Sort  the fixture", "notes": "Later", "sourceThreadId": tid})
            assert noted["key"] == "FU-1" and noted["title"] == "Sort the fixture", noted
            assert c("update_followup", "fu-1", {"status": "done"})["id"] == noted["id"]
            assert c("list_followups", {"status": "open"}) == []
            assert [f["status"] for f in c("list_followups")] == ["done"]
            c("delete_followup", noted["id"])
            c("update_followup", "FU-1", {"status": "open"}, error=404)
            assert c("create_followup", {"title": "Next"})["key"] == "FU-2"
            c("create_followup", {"title": " "}, error=400)
            # A pinned chat leads the list that asks for it.
            assert c("update_thread", tid, {"pinned": True})["pinned"] is True
            assert c("list_threads", {"sort": "pinned"})[0]["id"] == tid
            assert [t["id"] for t in c("list_threads", {"pinned": True})] == [tid]
            c("update_thread", tid, {"pinned": False})
            # A draft is rewritten, and what it points at stays.
            better = c("enhance_prompt", {"draft": "fix @fixture.txt", "threadId": tid})
            assert better["text"].startswith("Fix @fixture.txt"), better
            assert better["provider"] == "echo", better
            # A picked model is kept for the host's other clients.
            pick = {"provider": better["provider"], "model": better["model"]}
            assert c("model_preference").get("preference") is None
            assert c("set_model_preference", pick)["preference"] == pick
            assert c("model_preference")["preference"] == pick
            c("set_model_preference", {"provider": " ", "model": "x"}, error=400)
            assert "fixture.txt" in c("search_files", {"q": "fixture", "limit": 10})
            c("list_todos", tid)
            c("run_shell", tid, {"command": "printf SDK_SHELL_OK"})
            prompts = runner.until("list_permissions")
            c(
                "reply_permission",
                prompts[0].get("id", prompts[0].get("permissionId")),
                {"decision": "once"},
            )
            runner.until(
                "list_items",
                tid,
                predicate=lambda xs: any(
                    x["data"].get("output", "").find("SDK_SHELL_OK") >= 0 for x in xs
                ),
            )
            fork = c("fork_thread", tid, {"title": "Fork"})
            assert fork["parentId"] == tid
            archive = c("export_session_archive", tid, {"sanitize": False})
            assert archive["format"] == "haarness.session-archive"
            assert (
                c("import_session_archive", {"archive": archive})["root"]["id"] == tid
            )
            assert c("export_session_archive", tid, {"sanitize": True})["sanitized"]
            c("compact", fork["id"], {"summary": "SDK fixture summary"})
            c("get_goal", tid)
            c(
                "set_goal",
                tid,
                {"action": "set", "goal": "Fixture goal", "tokenBudget": 1000},
            )
            for action in ("status", "pause", "resume", "block", "clear"):
                c("set_goal", tid, {"action": action})
            c("set_loop", tid, {"prompt": "Fixture loop", "intervalSeconds": 86400})
            assert c("get_loop", tid)["loop"]["prompt"] == "Fixture loop"
            c("set_loop", tid, {"stop": True})
            c("update_tool", "webfetch", {"enabled": False})
            c("update_tool", "webfetch", {"enabled": None})
            c("update_lazy_tools", {"mode": "always"})
            c("update_lazy_tools", {"mode": None})
            assert "fixture evidence" in c("load_skill", "fixture")["instructions"]
            cmd = c(
                "execute_command",
                tid,
                {"name": "greet", "arguments": "SDK", "wait": True},
            )
            assert cmd["kind"] == "turn"
            c("wait_turn", cmd["turn"]["id"], {"timeout_ms": 10000})
            c("execute_command", tid, {"name": "workflow", "arguments": "list"})
            c("execute_command", tid, {"name": "not-a-command"}, error=404)
            # Workflows: source, output, pagination, wait, pause/resume/cancel/delete.
            assert "fixture" in c("workflow_source", "fixture")["source"]
            run = c(
                "start_workflow", {"name": "fixture", "threadId": tid, "wait": True}
            )
            assert run["status"] == "completed", run
            c("get_workflow_run", run["id"], {"afterSequence": 0})
            c("list_workflow_runs", {"threadId": tid, "limit": 10})
            c("wait_workflow_run", run["id"], {"timeoutMs": 1000})
            c("delete_workflow_run", run["id"])
            slow_source = 'export const meta = { name: "slow" }; const reply = await agent({prompt:"::mdslow",model:"echo/echo-1"}); return reply.text;'
            run = c("start_workflow", {"source": slow_source, "threadId": tid})
            c("pause_workflow_run", run["id"])
            c("resume_workflow_run", run["id"])
            c("cancel_workflow_run", run["id"])
            c("delete_workflow_run", run["id"])
            # Isolated side question, and a streamed follow-up that carries it.
            side = c("btw", tid, {"question": "Side question"})
            assert side["answer"] == "Echo: Side question", side
            streamed = c(
                "btw_stream",
                tid,
                {"question": "And then?", "history": [{"question": "Side question", "answer": side["answer"]}]},
            )
            assert streamed[-1]["type"] == "done", streamed
            assert streamed[-1]["answer"] == "Echo: And then? (after: Side question)", streamed
            assert "".join(e["text"] for e in streamed if e["type"] == "delta") == streamed[-1]["answer"]
            # Dictated words come back with their punctuation, by the default provider.
            polished = c("polish_dictation", {"text": "their going to fix it today"})
            assert polished == {"text": "They're going to fix it today.", "polished": True}, polished
            # Cancellation closes the workflow first, then its in-flight provider turn.
            runner.until("active_turn", tid, predicate=lambda value: value is None)
            # Background child lifecycle.
            child = c(
                "start_turn",
                tid,
                {
                    "requestId": str(uuid4()),
                    "text": '!tool task {"prompt":"::mdslow","description":"Fixture child"}',
                },
            )
            runner.until("list_background_tasks", tid)
            c("promote_background_tasks", tid, {})
            c("interrupt_thread_tree", tid)
            c("wait_turn", child["id"], {"timeout_ms": 10000})
            # A shell command the agent runs: listed, read while it runs, sent
            # to the background by a person and stopped.
            runner.until("active_turn", tid, predicate=lambda value: value is None)
            shell = c(
                "start_turn",
                tid,
                {
                    "requestId": str(uuid4()),
                    "text": '!tool bash {"command":"printf SDK_COMMAND_OK; sleep 30"}',
                },
            )
            prompts = runner.until("list_permissions")
            c("reply_permission", prompts[0]["permissionId"], {"decision": "once"})
            command = runner.until(
                "list_shell_commands",
                tid,
                predicate=lambda rows: any(row["state"] == "running" for row in rows),
            )[0]
            assert any(row["id"] == command["id"] for row in c("active_shell_commands"))
            assert c("get_shell_command", tid, command["id"])["command"].startswith("printf")
            moved = c("background_shell_commands", tid, {"commandId": command["id"]})
            assert moved[0]["background"] and moved[0]["movedBy"] == "person", moved
            c("wait_turn", shell["id"], {"timeout_ms": 10000})
            runner.until(
                "read_shell_command_output",
                tid,
                command["id"],
                {"cursor": 0, "limit": 64},
                predicate=lambda page: page["text"] == "SDK_COMMAND_OK",
            )
            assert c("stop_shell_command", tid, command["id"])["state"] in ("stopping", "stopped")
            runner.until(
                "get_shell_command",
                tid,
                command["id"],
                predicate=lambda info: info["state"] == "stopped",
            )
            # Its end reaches the chat as a turn of its own.
            runner.until("active_turn", tid, predicate=lambda value: value is None)
            # Ending some turns' work (as a scheduled run ends its own): only
            # what was named stops, and the chat is told nothing of it.
            runner.until(
                "thread_activity",
                tid,
                predicate=lambda activity: activity["activeTurn"] is None
                and activity["background"] == 0
                and activity["backgroundCommands"] == 0,
            )
            left = []
            for marker in ("SDK_LEFT_A", "SDK_LEFT_B"):
                started = c(
                    "start_turn",
                    tid,
                    {
                        "requestId": str(uuid4()),
                        "text": "!tool bash " + json.dumps({"command": f"printf {marker}; sleep 30", "run_in_background": True}),
                    },
                )
                prompts = runner.until("list_permissions")
                c("reply_permission", prompts[0]["permissionId"], {"decision": "once"})
                assert c("wait_turn", started["id"], {"timeout_ms": 10000})["status"] == "completed"
                rows = runner.until(
                    "list_shell_commands",
                    tid,
                    predicate=lambda rows: any(
                        row["turnId"] == started["id"] and row["state"] == "running" for row in rows
                    ),
                )
                left.append(next(row for row in rows if row["turnId"] == started["id"]))
            first, second = left
            assert first["background"] and second["background"], left
            # What a kept call of the turn started goes on.
            kept = c("stop_turn_work", tid, {"turns": [first["turnId"]], "keepCalls": [first["callId"]]})
            assert kept == {"turns": [], "subagents": [], "commands": [], "workflows": []}, kept
            assert c("get_shell_command", tid, first["id"])["state"] == "running"
            # Naming the turn stops its command, not another turn's.
            stopped = c("stop_turn_work", tid, {"turns": [first["turnId"]]})
            assert [row["id"] for row in stopped["commands"]] == [first["id"]], stopped
            assert not stopped["turns"] and not stopped["subagents"] and not stopped["workflows"], stopped
            ended = runner.until(
                "get_shell_command", tid, first["id"], predicate=lambda info: info["state"] == "stopped"
            )
            assert ended["endedBy"] == "turn_ended" and not ended["deliversNotice"], ended
            assert c("get_shell_command", tid, second["id"])["state"] == "running"
            # A running turn named stops alone; the other command goes once named.
            slow = c("start_turn", tid, {"requestId": str(uuid4()), "text": "::mdslow"})
            runner.until("active_turn", tid, predicate=lambda value: value is not None and value["id"] == slow["id"])
            stopped = c("stop_turn_work", tid, {"turns": [slow["id"]], "commands": [second["id"]]})
            assert stopped["turns"] == [slow["id"]], stopped
            assert [row["id"] for row in stopped["commands"]] == [second["id"]], stopped
            assert c("wait_turn", slow["id"], {"timeout_ms": 10000})["status"] == "interrupted"
            ended = runner.until(
                "get_shell_command", tid, second["id"], predicate=lambda info: info["state"] == "stopped"
            )
            assert ended["endedBy"] == "turn_ended" and not ended["deliversNotice"], ended
            runner.until("active_turn", tid, predicate=lambda value: value is None)
            activity = c("thread_activity", tid)
            assert activity["lastTurn"]["id"] == slow["id"] and activity["backgroundCommands"] == 0, activity
            # MCP uses a real stdio peer with tools/resources/templates/prompts.
            c(
                "configure_mcp",
                "fixture",
                {
                    # The MCP fixture needs only the standard library.
                    "command": str(
                        os.environ.get("SDK_PYTHON", ROOT / "sdks/python/.venv/bin/python")
                    ),
                    "args": [str(ROOT / "sdks/tests/mcp.py")],
                    "transport": "stdio",
                    "enabled": True,
                },
            )
            c("reconnect_mcp", "fixture")
            tool = next(row["name"] for row in c("mcp_tools", "fixture") if row["name"].endswith("echo"))
            assert (
                c("call_mcp_tool", "fixture", tool, {"text": "MCP_OK"})["text"]
                == "MCP_OK"
            )
            assert c("mcp_resources", "fixture") and c(
                "mcp_resource_templates", "fixture"
            )
            assert "MCP_RESOURCE_OK" in json.dumps(
                c("read_mcp_resource", "fixture", {"uri": "fixture://readme"})
            )
            assert c("mcp_prompts", "fixture")
            assert "Review SDK" in json.dumps(
                c("get_mcp_prompt", "fixture", "review", {"target": "SDK"})
            )
            # What the server asks for while its tool runs is listed for the
            # person, and an answer that leaves out a required value is refused.
            signing = c("start_turn", tid, {"requestId": str(uuid4()), "text": "!tool mcp__fixture__sign {}"})
            asked = runner.until("list_elicitations")[0]
            assert asked["serverName"] == "fixture" and asked["threadId"] == tid, asked
            assert [field["name"] for field in asked["request"]["fields"]] == ["name"], asked
            c("reply_elicitation", asked["id"], {"action": "accept", "content": {}}, error=400)
            c("reply_elicitation", asked["id"], {"action": "accept", "content": {"name": "SDK fixture"}})
            assert c("wait_turn", signing["id"], {"timeout_ms": 10000})["status"] == "completed"
            assert "Signed by SDK fixture" in json.dumps(c("list_items", tid))
            assert c("list_elicitations") == []
            # A plan waits for the person whatever the chat approves by
            # itself. Sent back, its turn goes on; approved, so does the work.
            plan = {"kind": "plan", "title": "Retry uploads", "summary": "Try twice.", "body": "## Approach"}
            planning = c("start_turn", tid, {"requestId": str(uuid4()), "text": f"!tool present {json.dumps(plan)}"})
            shown = runner.until("list_plan_reviews")[0]
            assert (shown["title"], shown["threadId"]) == ("Retry uploads", tid), shown
            c("reply_plan_review", shown["id"], {"action": "revise", "feedback": " "}, error=400)
            c("reply_plan_review", shown["id"], {"action": "revise", "feedback": "Try three times"})
            assert c("wait_turn", planning["id"], {"timeout_ms": 10000})["status"] == "completed"
            c("reply_plan_review", shown["id"], {"action": "approve"}, error=404)
            assert "Try three times" in json.dumps(c("list_items", tid))
            assert c("list_plan_reviews") == []
            runner.until("active_turn", tid, predicate=lambda value: value is None)
            c("disconnect_mcp", "fixture")
            teams(c, runner)
            engines(c, tid)
            local_models(c, runner.until)
            # Plugin lifecycle operates only on temporary local fixtures.
            c("plugin_action", {"action": "marketplace", "target": str(fixture.market)})
            c("plugin_action", {"action": "install", "target": str(fixture.plugin)})
            for action in ("disable", "enable", "update", "remove"):
                c("plugin_action", {"action": action, "target": "sdk-fixture"})
            # Worktree creates and destructive operations stay under the temp root.
            resolved = c("resolve_workspace_ref", {"reference": "main"})
            assert resolved["commit"]
            created = c(
                "create_workspace",
                {
                    "name": "sdk-worktree",
                    "fromRef": "main",
                    "path": str(fixture.root / "worktree"),
                },
            )
            wid = created["workspace"]["id"]
            c("get_workspace", wid)
            own = c("workspace_branch", wid)
            assert own["branch"] == created["workspace"]["branch"] and own["unmergedCommits"] == 0, own
            assert own["uncommittedFiles"] == 0 and not own.get("detached"), own
            c("open_workspace", wid)
            on = c("workspace_branch", wid)
            assert on["branch"] and on["unmergedCommits"] == 0, on
            c("reset_workspace", wid, {"confirm": True})
            c("remove_workspace", wid, {"confirm": True, "deleteBranch": True})
            stale = c(
                "create_workspace",
                {"name": "stale", "path": str(fixture.root / "stale")},
            )["workspace"]
            shutil.rmtree(stale["path"])
            c("cleanup_workspace", stale["id"], {"confirm": True})
            # PTY binary input/output, cursor, replay, resize, delete.
            pty = c(
                "create_pty", {"command": "/bin/sh", "args": [], "cols": 80, "rows": 24}
            )
            c("get_pty", pty["id"])
            c(
                "update_pty",
                pty["id"],
                {"title": "SDK terminal", "cols": 100, "rows": 30},
            )
            output = c("connect_pty", pty["id"], 0)
            assert "SDK_PTY_OK" in output["text"] and output["cursor"] > 0, output
            c("connect_pty", pty["id"], output["cursor"])
            c("delete_pty", pty["id"])
            # Binary profile upload/download/remove with checksum-preserving bytes.
            profile = fixture.root / "fixture.profile.zip"
            subprocess.run(
                [
                    str(BINARY),
                    "--workspace",
                    str(fixture.workspace),
                    "profile",
                    "save",
                    "fixture",
                    "--scope",
                    "local",
                    "--output",
                    str(profile),
                ],
                env=fixture.env,
                check=True,
                capture_output=True,
            )
            encoded = base64.b64encode(profile.read_bytes()).decode()
            record = c("upload_profile", encoded)
            c("list_profiles", {"query": "fixture", "offset": 0, "limit": 10})
            assert c("get_profile", record["id"])["sha256"] == record["sha256"]
            assert c("download_profile", record["id"])["base64"] == encoded
            c("delete_profile", record["id"])
            c("get_profile", record["id"], error=404)
            image = fixture.root / "image.png"
            image.write_bytes(
                base64.b64decode(
                    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jRZkAAAAASUVORK5CYII="
                )
            )
            encoded = c("attachments", [str(image)])
            assert encoded[0].startswith("data:image/png;")
            c("chat", tid, "Attachment fixture", {"attachments": encoded})
            with image.open("r+b") as large:
                large.truncate(11 * 1024 * 1024)
            encoded = c("attachments", [str(image)])
            assert len(base64.b64decode(encoded[0].split(",", 1)[1])) == 11 * 1024 * 1024
            larger_chat = c("chat", tid, "Larger attachment transport fixture", {"attachments": encoded})
            assert "Echo: Larger attachment transport fixture" in larger_chat["text"], larger_chat["text"][:500]
            c("analytics_stats", {"days": 7, "limit": 100})
            assert "<html" in c("analytics_insights", {"days": 7})["html"].lower()
            c("update_thread", tid, {"archived": True})
            assert any(x["id"] == tid for x in c("list_threads", {"archived": True}))
            c("shutdown_server")
            expected = {
                x["name"]
                for x in json.loads((ROOT / "sdks/operations.json").read_text())
                if not x["path"].startswith("/v1/cloud/")  # Separate authenticated Cloud live suite.
            }
            missing = expected - runner.covered
            assert not missing, "Missing successful operation coverage: " + str(
                sorted(missing)
            )
            print(
                f"{mode}: {len(expected)}/{len(expected)} operations succeeded; lifecycle scenarios passed",
                flush=True,
            )
            return sorted(runner.covered)
        finally:
            runner.close()


if __name__ == "__main__":
    modes = sys.argv[1:] or ["typescript", "sync", "async"]
    for mode in modes:
        print("Testing " + mode, flush=True)
        scenario(mode)
