"""An MCP server whose tools ask the person for input while they run.

It speaks stdio, or Streamable HTTP with `--http` (its port goes to the file
PORT_FILE). Every tool call is a line in CALL_LOG, as is every answer it gets.
"""
import json
import os
import queue
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

lock = threading.Lock()
answers = {}
numbers = iter(range(1, 10_000))


def log(line):
    path = os.environ.get("CALL_LOG")
    if path:
        with lock, open(path, "a") as file:
            file.write(line + "\n")


FORM = {
    "type": "object",
    "required": ["name", "nights"],
    "properties": {
        "name": {"type": "string", "title": "Guest", "minLength": 2},
        "nights": {"type": "integer", "minimum": 1, "maximum": 14},
        "breakfast": {"type": "boolean"},
    },
}
HIDDEN = {
    "type": "object",
    "required": ["code"],
    "properties": {"code": {"type": "string", "format": "password", "minLength": 4}},
}

# One field of every kind.
DEPLOY = {
    "type": "object",
    "required": ["project", "region", "token", "alerts"],
    "properties": {
        "project": {"type": "string", "title": "Project name", "minLength": 2, "maxLength": 40},
        "region": {"type": "string", "title": "Region", "oneOf": [
            {"const": "eu-west", "title": "Europe (Dublin)"},
            {"const": "us-east", "title": "United States (Virginia)"},
            {"const": "ap-east", "title": "Asia (Tokyo)"}]},
        "replicas": {"type": "integer", "title": "Replicas", "minimum": 1, "maximum": 20, "default": 2},
        "token": {"type": "string", "format": "password", "title": "Deploy token", "minLength": 8,
                  "description": "Used once for this release and not kept."},
        "alerts": {"type": "array", "title": "Tell the team on", "minItems": 1, "items": {
            "type": "string", "enum": ["email", "chat", "pager"]}},
        "preview": {"type": "boolean", "title": "Open a preview link", "default": True,
                    "description": "Anyone with the link can see the build."},
    },
}


def ask(send, params, wait=True):
    number = f"ask-{next(numbers)}"
    box = answers[number] = queue.Queue()
    send({"jsonrpc": "2.0", "id": number, "method": "elicitation/create", "params": params})
    if not wait:
        return number
    answer = box.get(timeout=30)
    log("answer " + json.dumps(answer))
    return answer


def text(value):
    return {"content": [{"type": "text", "text": json.dumps(value)}]}


def run(call, send):
    """Runs `call`, and gives the message that answers it, or None."""
    name, given = call["params"]["name"], call["params"].get("arguments") or {}
    log("call " + name)
    reply = {"jsonrpc": "2.0", "id": call["id"]}
    if name == "book":
        reply["result"] = text(ask(send, {"message": "Who stays?", "requestedSchema": FORM}))
    elif name == "unlock":
        reply["result"] = text(
            ask(send, {"mode": "form", "message": "Door code", "requestedSchema": HIDDEN})
        )
    elif name == "deploy":
        answer = ask(send, {"message": "The staging build is ready. Where should it go?",
                            "requestedSchema": DEPLOY})
        # What was filled in is for this server alone, so the result leaves it out.
        reply["result"] = text(answer["action"])
    elif name == "nested":
        schema = {"type": "object", "properties": {"where": {"type": "object"}}}
        reply["result"] = text(ask(send, {"message": "Where?", "requestedSchema": schema}))
    elif name == "page":
        page = {"mode": "url", "message": given.get("message", "Connect"), "elicitationId": "visit-1",
                "url": given["url"]}
        reply["result"] = text(ask(send, page))
    elif name == "page_done":
        page = {"mode": "url", "message": "Connect", "elicitationId": "visit-2",
                "url": "https://example.com/connect"}
        done = {"jsonrpc": "2.0", "method": "notifications/elicitation/complete",
                "params": {"elicitationId": "visit-2"}}
        threading.Timer(0.2, send, [done]).start()
        reply["result"] = text(ask(send, page))
    elif name == "page_first":
        reply["error"] = {
            "code": -32042,
            "message": "Sign in first.",
            "data": {"elicitations": [{"mode": "url", "message": "Sign in", "elicitationId": "v",
                                       "url": "https://example.com/sign-in"}]},
        }
    elif name == "gives_up":
        number = ask(send, {"message": "Quick!", "requestedSchema": FORM}, wait=False)
        time.sleep(float(given.get("after", 0.2)))
        send({"jsonrpc": "2.0", "method": "notifications/cancelled",
              "params": {"requestId": number, "reason": "too slow"}})
        answers[number].get(timeout=30)
        reply["result"] = text("gave up")
    elif name == "vanish":
        ask(send, {"message": "Still there?", "requestedSchema": FORM}, wait=False)
        time.sleep(0.2)
        return None
    elif name == "slow":
        time.sleep(float(given["seconds"]))
        reply["result"] = text("slow")
    elif name == "hang_after":
        ask(send, {"message": "Who stays?", "requestedSchema": FORM})
        time.sleep(30)
        reply["result"] = text("late")
    else:
        reply["result"] = text("ok")
    return reply


def plain(message):
    """The answer to a message that is no tool call."""
    method = message["method"]
    if method == "initialize":
        log("client " + json.dumps(message["params"]["capabilities"].get("elicitation")))
        result = {"protocolVersion": message["params"]["protocolVersion"],
                  "capabilities": {"tools": {}}, "serverInfo": {"name": "asks", "version": "1"}}
    elif method == "tools/list":
        names = ["book", "unlock", "deploy", "nested", "page", "page_done", "page_first", "gives_up",
                 "vanish", "slow", "hang_after", "echo"]
        result = {"tools": [{"name": name, "inputSchema": {"type": "object"}} for name in names]}
    else:
        result = {}
    return {"jsonrpc": "2.0", "id": message["id"], "result": result}


def answered(message):
    box = answers.get(message["id"])
    if box:
        box.put(message.get("result") or message.get("error"))


def stdio():
    def send(message):
        with lock:
            print(json.dumps(message), flush=True)

    def work(message):
        reply = run(message, send)
        if reply is None:
            os._exit(0)
        send(reply)

    for line in sys.stdin:
        message = json.loads(line)
        if "method" not in message:
            answered(message)
        elif message["method"] == "tools/call":
            threading.Thread(target=work, args=[message], daemon=True).start()
        elif "id" in message:
            send(plain(message))


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_GET(self):
        self.send_response(405)
        self.send_header("Content-Length", "0")
        self.end_headers()

    do_DELETE = do_GET

    def do_POST(self):
        message = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        if message.get("method") == "tools/call":
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            self.end_headers()

            def send(event):
                self.wfile.write(f"data: {json.dumps(event)}\n\n".encode())
                self.wfile.flush()

            reply = run(message, send)
            if reply is not None:
                send(reply)
            self.close_connection = True
            return
        body = b""
        if "method" in message and "id" in message:
            body = json.dumps(plain(message)).encode()
        elif "method" not in message:
            answered(message)
        self.send_response(200 if body else 202)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


if "--http" in sys.argv:
    server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    staged = os.environ["PORT_FILE"] + ".tmp"
    with open(staged, "w") as file:
        file.write(str(server.server_port))
    os.rename(staged, os.environ["PORT_FILE"])
    server.serve_forever()
else:
    stdio()
