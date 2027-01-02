"""Stands in for Claude Code, Codex or Antigravity: speaks the protocol of
the one named first and does what the last line of a message tells it to, a
list of steps. Its reply is the list of what came of each.

An engine named in a step is written backwards after a `~`, so that the
message around it is all Pengby reads of whom the person wants.

With ENGINE_SCRIPT set, messages are plain words instead: the file it names
lists parts for them, each with what the message says (`when`), the `steps`
and the reply (`say`)."""

import json
import os
import queue
import sys
import threading
import time
import urllib.request
import uuid

KIND, ARGS = sys.argv[1], sys.argv[2:]
OUT = threading.Lock()


def say(message):
    with OUT:
        sys.stdout.write(json.dumps(message) + "\n")
        sys.stdout.flush()


class Bridge:
    """Pengby's MCP server, as this session was told of it."""

    def __init__(self, url, authorization):
        self.url, self.authorization = url, authorization

    def open(self, body):
        request = urllib.request.Request(
            self.url,
            data=None if body is None else json.dumps(body).encode(),
            headers={
                "Authorization": self.authorization,
                "Accept": "application/json, text/event-stream",
                "Content-Type": "application/json",
            },
        )
        return urllib.request.urlopen(request, timeout=60)

    @staticmethod
    def messages(answer):
        for line in answer:
            if line.startswith(b"data:"):
                yield json.loads(line[5:])

    def call(self, method, params):
        body = {"jsonrpc": "2.0", "id": str(uuid.uuid4()), "method": method, "params": params}
        with self.open(body) as answer:
            if "event-stream" not in answer.headers["Content-Type"]:
                return json.load(answer)["result"]
            return next(m for m in self.messages(answer) if "result" in m)["result"]


class Engine:
    """What the three have in common."""

    def __init__(self):
        self.bridge = None
        self.session = str(uuid.uuid4())
        self.answers = {}
        self.stop = threading.Event()
        self.turn = None

    def wait_for(self, key):
        self.answers[key] = queue.Queue()
        return self.answers[key]

    def begin(self, text, end):
        self.stop = threading.Event()

        def work():
            outcome = queue.Queue()
            steps, words = self.part(text)
            run = lambda: outcome.put([self.perform(step) for step in steps])
            threading.Thread(target=run, daemon=True).start()
            while not self.stop.is_set():
                try:
                    came = outcome.get(timeout=0.02)
                    reply = json.dumps(came) if words is None else words
                    self.text(reply)
                    return end(False, reply)
                except queue.Empty:
                    pass
            return end(True, "")

        threading.Thread(target=work, daemon=True).start()

    @staticmethod
    def part(text):
        if "ENGINE_SCRIPT" not in os.environ:
            return json.loads(text.strip().splitlines()[-1]), None
        with open(os.environ["ENGINE_SCRIPT"], encoding="utf-8") as script:
            part = next(part for part in json.load(script) if part["when"] in text)
        return part["steps"], part["say"]

    def perform(self, step):
        if "list" in step:
            return self.bridge and self.bridge.call("tools/list", {})["tools"]
        if "changed" in step:
            # Until a tool says the word, asking only when told of a change.
            self.bridge.call("tools/list", {})
            with self.bridge.open(None) as stream:
                for message in self.bridge.messages(stream):
                    told = json.dumps(self.bridge.call("tools/list", {}))
                    if step["changed"] in told:
                        return message["method"]
        if "wait" in step:
            # To its end, or until the file it names is there.
            until = time.monotonic() + 60
            while time.monotonic() < until and not self.stop.wait(0.05):
                if os.path.exists(str(step["wait"])):
                    break
            return None
        if "together" in step:
            return self.use(step["together"])
        return self.use([step])[0]

    def use(self, calls):
        """Announces all of `calls`, then makes them at the same time, the
        last one first."""
        made = []
        for call in calls:
            arguments = call.get("with", {})
            if str(arguments.get("engine", "")).startswith("~"):
                arguments = {**arguments, "engine": arguments["engine"][:0:-1]}
            made.append((f"call-{uuid.uuid4()}", call["use"], arguments))
            self.started(*made[-1])
        results = [None] * len(made)

        def make(index):
            key, tool, arguments = made[index]
            if self.allowed(key, tool, arguments):
                params = {"name": tool, "arguments": arguments}
                result = self.bridge.call("tools/call", params)
            else:
                result = {"content": [{"type": "text", "text": "Not allowed."}], "isError": True}
            content = result["content"]
            words = "\n".join(part["text"] for part in content if part["type"] == "text")
            failed = result.get("isError", False)
            self.ended(key, tool, arguments, words, failed)
            images = [part["mimeType"] for part in content if part["type"] == "image"]
            results[index] = {"text": words, "failed": failed, "images": images}

        threads = [threading.Thread(target=make, args=(index,)) for index in range(len(made))]
        for thread in reversed(threads):
            thread.start()
            time.sleep(0.05)
        for thread in threads:
            thread.join()
        return results


class Antigravity(Engine):
    def update(self, update):
        params = {"sessionId": self.session, "update": update}
        say({"jsonrpc": "2.0", "method": "session/update", "params": params})

    def told(self, key, tool, arguments, kind, **more):
        name = f"mcp_pengby_{tool}"
        # It adds a line of its own for the person.
        told = {**arguments, "toolSummary": f"Use {tool}"}
        return {
            "sessionUpdate": kind, "toolCallId": key, "name": name, "title": f"Run {name}",
            "kind": "other", "rawInput": told, **more,
        }

    def started(self, key, tool, arguments):
        self.update(self.told(key, tool, arguments, "tool_call", status="pending"))

    def allowed(self, key, tool, arguments):
        answer = self.wait_for(key)
        options = [
            {"optionId": "allow", "name": "Allow", "kind": "allow_once"},
            {"optionId": "deny", "name": "Deny", "kind": "reject_once"},
        ]
        call = self.told(key, tool, arguments, "tool_call", status="pending")
        params = {"sessionId": self.session, "toolCall": call, "options": options}
        say({"jsonrpc": "2.0", "id": key, "method": "session/request_permission", "params": params})
        return answer.get()["result"]["outcome"].get("optionId") == "allow"

    def ended(self, key, tool, arguments, words, failed):
        content = [{"type": "content", "content": {"type": "text", "text": words}}]
        status = "failed" if failed else "completed"
        self.update(
            self.told(key, tool, arguments, "tool_call_update", status=status, content=content)
        )

    def text(self, text):
        content = {"type": "text", "text": text}
        self.update({"sessionUpdate": "agent_message_chunk", "content": content})

    def hear(self, message):
        if "method" not in message:
            return self.answers.pop(message["id"]).put(message)
        method, params = message["method"], message.get("params") or {}
        if method == "session/cancel":
            return self.stop.set()
        if "id" not in message:
            return None
        reply = lambda result: say({"jsonrpc": "2.0", "id": message["id"], "result": result})
        choice = lambda key, now, values: {
            "id": key, "name": key, "category": key, "type": "select", "currentValue": now,
            "options": [{"value": value, "name": value} for value in values],
        }
        settings = [
            choice("model", "neon", ["neon", "carbon"]),
            choice("mode", "default", ["default", "accept-edits", "auto", "plan"]),
        ]
        if method == "session/prompt":
            end = lambda stopped, _: reply({"stopReason": "cancelled" if stopped else "end_turn"})
            return self.begin(params["prompt"][0]["text"], end)
        if method == "initialize":
            able = {
                "loadSession": True, "mcpCapabilities": {"http": True},
                "sessionCapabilities": {"resume": {}, "close": {}},
            }
            return reply({
                "protocolVersion": 1, "agentInfo": {"name": "engine", "version": "9.8.7"},
                "agentCapabilities": able, "authMethods": [],
            })
        if method in ("session/new", "session/resume", "session/load"):
            self.session = params.get("sessionId", self.session)
            for server in params["mcpServers"]:
                self.bridge = Bridge(server["url"], server["headers"][0]["value"])
            return reply({"sessionId": self.session, "configOptions": settings})
        return reply({"configOptions": settings})


class ClaudeCode(Engine):
    def __init__(self):
        super().__init__()
        given = dict(zip(ARGS, ARGS[1:]))
        self.session = given.get("--resume", self.session)
        self.runs = given.get("--model", "default"), given.get("--effort")
        if "--mcp-config" in given:
            with open(given["--mcp-config"], encoding="utf-8") as config:
                server = json.load(config)["mcpServers"]["pengby"]
            self.bridge = Bridge(server["url"], server["headers"]["Authorization"])

    def tell(self, kind, **more):
        say({"type": kind, "session_id": self.session, "parent_tool_use_id": None, **more})

    def started(self, key, tool, arguments):
        use = {"type": "tool_use", "id": key, "name": f"mcp__pengby__{tool}", "input": arguments}
        self.tell("assistant", message={"id": key, "role": "assistant", "content": [use]})

    def allowed(self, key, tool, arguments):
        answer = self.wait_for(key)
        request = {
            "subtype": "can_use_tool", "tool_name": f"mcp__pengby__{tool}", "input": arguments,
            "tool_use_id": key, "permission_suggestions": [],
        }
        say({"type": "control_request", "request_id": key, "request": request})
        return answer.get()["response"]["response"]["behavior"] == "allow"

    def ended(self, key, tool, arguments, words, failed):
        result = {
            "type": "tool_result", "tool_use_id": key, "is_error": failed,
            "content": [{"type": "text", "text": words}],
        }
        self.tell("user", message={"role": "user", "content": [result]})

    def text(self, text):
        content = [{"type": "text", "text": text}]
        self.tell("assistant", message={"id": "last", "role": "assistant", "content": content})

    def hear(self, message):
        if message["type"] == "control_response":
            return self.answers.pop(message["response"]["request_id"]).put(message)
        if message["type"] == "user":
            return self.hear_person(message)
        request = message["request"]
        if request["subtype"] == "interrupt":
            self.stop.set()
        levels = ["low", "high"]
        models = [
            {"value": name, "displayName": name, "supportedEffortLevels": levels}
            for name in ("default", "haiku")
        ]
        result = {
            "initialize": {"models": models, "account": {"subscriptionType": "max"}},
            "get_settings": {"applied": {"model": self.runs[0], "effort": self.runs[1]}},
        }.get(request["subtype"], {})
        response = {"subtype": "success", "request_id": message["request_id"], "response": result}
        return say({"type": "control_response", "response": response})

    def hear_person(self, message):
        model = f"claude-{self.runs[0]}"
        self.tell("system", subtype="init", model=model, apiKeySource="none", tools=[])
        self.tell("user", isReplay=True, uuid=message["uuid"], message=message["message"])
        content = message["message"]["content"]
        text = content if isinstance(content, str) else content[-1]["text"]

        def end(stopped, reply):
            self.tell(
                "result", subtype="error_during_execution" if stopped else "success",
                is_error=stopped, result=reply, num_turns=1, total_cost_usd=0.0,
                usage={"input_tokens": 3, "output_tokens": 7},
                user_message_uuids=[message["uuid"]],
            )

        self.begin(text, end)


class Codex(Engine):
    def tell(self, method, **more):
        say({"method": method, "params": {"threadId": self.session, "turnId": self.turn, **more}})

    def item(self, key, tool, arguments, status, result=None):
        return {
            "type": "mcpToolCall", "id": key, "server": "pengby", "tool": tool,
            "arguments": arguments, "status": status, "result": result, "error": None,
        }

    def started(self, key, tool, arguments):
        self.tell("item/started", item=self.item(key, tool, arguments, "inProgress"))

    def allowed(self, key, tool, arguments):
        answer = self.wait_for(key)
        about = {
            "codex_approval_kind": "mcp_tool_call", "tool_name": tool, "tool_params": arguments,
            "persist": ["session", "always"],
        }
        params = {
            "threadId": self.session, "turnId": self.turn, "serverName": "pengby", "mode": "form",
            "message": f"Allow {tool}?", "requestedSchema": {}, "_meta": about,
        }
        say({"id": key, "method": "mcpServer/elicitation/request", "params": params})
        return answer.get()["result"]["action"] == "accept"

    def ended(self, key, tool, arguments, words, failed):
        result = {"content": [{"type": "text", "text": words}], "isError": failed}
        status = "failed" if failed else "completed"
        self.tell("item/completed", item=self.item(key, tool, arguments, status, result))

    def text(self, text):
        item = {"type": "agentMessage", "id": "last", "text": text, "phase": "final_answer"}
        self.tell("item/started", item={**item, "text": ""})
        self.tell("item/agentMessage/delta", itemId="last", delta=text)
        self.tell("item/completed", item=item)

    def hear(self, message):
        if "method" not in message:
            return self.answers.pop(message["id"]).put(message)
        if "id" not in message:
            return None
        method, params = message["method"], message.get("params") or {}
        reply = lambda result: say({"id": message["id"], "result": result})
        if method in ("thread/start", "thread/resume"):
            self.session = params.get("threadId", self.session)
            config = params.get("config") or {}
            if "mcp_servers.pengby.url" in config:
                headers = config["mcp_servers.pengby.http_headers"]
                self.bridge = Bridge(config["mcp_servers.pengby.url"], headers["Authorization"])
            thread = {"id": self.session}
            return reply({"thread": thread, "model": "sol", "reasoningEffort": "low"})
        if method == "turn/start":
            self.turn = str(uuid.uuid4())
            turn = {"id": self.turn, "status": "inProgress"}
            reply({"turn": turn})
            self.tell("turn/started", turn=turn)

            def end(stopped, _):
                status = "interrupted" if stopped else "completed"
                done = {"id": self.turn, "status": status, "error": None, "items": []}
                self.tell("turn/completed", turn=done)

            return self.begin(params["input"][0]["text"], end)
        if method == "turn/interrupt":
            self.stop.set()
        efforts = [{"reasoningEffort": "low"}, {"reasoningEffort": "high"}]
        model = {
            "id": "sol", "model": "sol", "displayName": "Sol", "isDefault": True,
            "supportedReasoningEfforts": efforts,
        }
        return reply({
            "initialize": {"userAgent": "engine/9.8.7"},
            "account/read": {"account": {"type": "chatgpt", "planType": "pro"}},
            "account/rateLimits/read": {"rateLimits": {}},
            "config/read": {"config": {}, "origins": {}},
            "model/list": {"data": [model]},
            "thread/backgroundTerminals/list": {"data": [], "nextCursor": None},
        }.get(method, {}))


if "--version" in ARGS:
    print("engine 9.8.7")
elif "usage" in ARGS:
    pass
else:
    kinds = {"antigravity": Antigravity, "claude-code": ClaudeCode, "codex": Codex}
    engine = kinds[KIND]()
    for line in sys.stdin:
        engine.hear(json.loads(line))
    os._exit(0)
