"""A stand-in for Pengby Model Runner, run as its program: `serve` answers its
API at PENGBY_RUNNER_URL until that API or `stop` ends it. It keeps its models,
downloads and engine in memory, wants the token it writes to
PENGBY_RUNNER_HOME, and says "Local: " and the last message back in a chat. A
download takes STAND_IN_DOWNLOAD_SECONDS."""

from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import signal
import sys
import threading
import time
from urllib.parse import parse_qs, unquote, urlparse

HOME = Path(os.environ["PENGBY_RUNNER_HOME"])
ADDRESS = urlparse(os.environ["PENGBY_RUNNER_URL"])
SECONDS = float(os.environ.get("STAND_IN_DOWNLOAD_SECONDS", "0.3"))
TOKEN = "stand-in-token"
GB = 1_000_000_000
GIB = 1 << 30


def files(kind, quantization, size):
    return {"format": kind, "quantization": quantization, "architecture": "x", "repo": "x",
            "revision": "main", "total_bytes": size, "files": []}


def model(id, name, family, able, size, verdict, why, engine="mlx", quantization="4bit"):
    kind = "mlx" if engine == "mlx" else "gguf"
    return {"id": id, "name": name, "family": family, "tier": "balanced",
            "capabilities": {what: True for what in able}, "parameters": 1,
            "context_length": 40960, "license": "apache-2.0", "is_moe": False,
            "variants": [files(kind, quantization, size)],
            "fit": {"verdict": verdict, "explanation": why, "recommended_engine": engine,
                    "required_bytes": size}}


HUB = [
    model("qwen3:4b", "Qwen3 4B", "qwen3", ["tools", "reasoning"], int(2.3 * GB), "fits_fast", "Runs on the GPU with room to spare."),
    model("gemma3:12b", "Gemma 3 12B", "gemma3", ["tools", "vision"], int(8.1 * GB), "fits_fast", "Runs on the GPU with room to spare.", "ggml", "Q4_K_M"),
    model("gpt-oss:20b", "gpt-oss 20B", "gpt-oss", ["tools", "reasoning"], int(12.4 * GB), "fits_tight", "Uses most of the memory."),
    model("qwen3-embedding:0.6b", "Qwen3 Embedding 0.6B", "qwen3", ["embeddings"], int(0.64 * GB), "fits_fast", "Runs on the GPU with room to spare.", "ggml", "Q8_0"),
    model("llama3.3:70b", "Llama 3.3 70B", "llama", ["tools"], int(42.5 * GB), "cluster_split", "Runs across the paired computers."),
    model("deepseek-r1:671b", "DeepSeek R1 671B", "deepseek", ["reasoning"], 404 * GB, "too_large", "Needs 404 GB of memory; this computer has 128 GB."),
]
lock = threading.Lock()
installed, loaded, downloads = ["qwen3:4b"], ["qwen3:4b"], {}
engine = "auto"


def listed(id):
    return next((entry for entry in HUB if entry["id"] == id), None)


def installed_model(id):
    entry = listed(id)
    variant = entry["variants"][0]
    return {"id": id, "format": variant["format"], "quantization": variant["quantization"],
            "architecture": "x", "path": str(HOME / "models" / id), "files": [],
            "total_bytes": variant["total_bytes"], "source": "hub", "installed_at_ms": 1,
            "capabilities": entry["capabilities"], "context_length": entry["context_length"]}


def progress(id):
    """Where a download is by now; its model is installed once it is over."""
    kept = downloads[id]
    total = listed(kept["model"])["variants"][0]["total_bytes"]
    share = min(1, (time.monotonic() - kept["since"]) / SECONDS)
    if share == 1 and kept["model"] not in installed:
        installed.append(kept["model"])
    return {"id": id, "model_id": kept["model"], "state": "completed" if share == 1 else "downloading",
            "total_bytes": total, "downloaded_bytes": int(total * share), "bytes_per_second": total / SECONDS,
            "files_total": 4, "files_done": int(4 * share), "error": None}


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *args):
        pass

    def answer(self, value=None, status=200):
        body = b"" if value is None else json.dumps(value).encode()
        self.send_response(204 if value is None else status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def refuse(self, status, words):
        self.answer({"error": {"message": words}}, status)

    def body(self):
        return json.loads(self.rfile.read(int(self.headers.get("Content-Length") or 0)) or b"{}")

    def allowed(self):
        if self.headers.get("Authorization") == f"Bearer {TOKEN}":
            return True
        self.refuse(401, "The runner wants its token.")
        return False

    def do_GET(self):
        path = self.path.split("?")[0]
        if path == "/healthz":
            return self.answer({"status": "ok"})
        if path == "/ui":
            return self.answer({"page": "dashboard"})
        if not self.allowed():
            return
        with lock:
            for id in list(downloads):
                progress(id)
            if path == "/v1/models":
                return self.answer({"object": "list", "data": [{"id": id, "object": "model"} for id in installed]})
            if path == "/api/v1/status":
                return self.answer({
                    "version": "0.4.0", "engine_choice": engine, "active_requests": 0, "queued_requests": 0,
                    "loaded_models": [{"id": id, "engine": "mlx", "memory_bytes": 3 * GIB} for id in loaded],
                    "engines": [
                        {"kind": "mlx", "available": True, "detail": "Metal on Apple M5 Max", "version": None, "devices": []},
                        {"kind": "ggml", "available": True, "detail": "GGUF models on the GPU and CPU", "version": None, "devices": []},
                        {"kind": "rack", "available": False, "detail": "Needs a Linux computer with GPUs.", "version": None, "devices": []},
                    ]})
            if path == "/api/v1/hardware":
                return self.answer({
                    "os": "macos", "arch": "aarch64", "cpu": {"brand": "Apple M5 Max"},
                    "memory": {"total_bytes": 128 * GIB, "available_bytes": 96 * GIB, "unified": True},
                    "gpus": [{"index": 0, "name": "Apple M5 Max", "backend": "metal", "memory_total_bytes": 96 * GIB}]})
            if path == "/api/v1/catalog":
                return self.answer({"models": HUB})
            if path == "/api/v1/models":
                return self.answer({"models": [installed_model(id) for id in installed]})
            if path == "/api/v1/downloads":
                return self.answer({"downloads": [progress(id) for id in downloads]})
            if path == "/api/v1/cluster/state":
                peer = {"node_id": "n2", "name": "studio-linux", "address": "10.0.0.7:11441", "health": "online",
                        "free_memory_bytes": 40 * GIB, "total_memory_bytes": 64 * GIB, "loaded_models": [], "active_requests": 0}
                return self.answer({"enabled": True, "node_id": "n1", "node_name": "laptop", "fingerprint": "ab",
                                    "peers": [peer], "discovered": [], "pairing": None})
        self.refuse(404, "There is nothing here.")

    def do_POST(self):
        global engine
        sent = self.body()
        if not self.allowed():
            return
        if self.path == "/v1/chat/completions":
            return self.chat(sent)
        with lock:
            if self.path == "/api/v1/models/pull":
                wanted = sent["model"]
                if not listed(wanted):
                    return self.refuse(404, f"The hub has no model {wanted}.")
                id = f"dl-{len(downloads) + 1}"
                downloads[id] = {"model": wanted, "since": time.monotonic()}
                return self.answer(progress(id))
            if self.path == "/api/v1/shutdown":
                # Once this answer has left.
                threading.Thread(target=self.server.shutdown).start()
                return self.answer({"stopping": True})
            if self.path == "/api/v1/engines":
                if sent["engine"] == "rack":
                    return self.refuse(400, "The rack engine needs a Linux computer with GPUs.")
                engine = sent["engine"]
                return self.answer()
            if self.path.endswith("/unload"):
                id = unquote(self.path.removeprefix("/api/v1/models/").removesuffix("/unload"))
                if id not in installed:
                    return self.refuse(404, f"{id} is not installed.")
                loaded[:] = [other for other in loaded if other != id]
                return self.answer()
        self.refuse(404, "There is nothing here.")

    def do_DELETE(self):
        if not self.allowed():
            return
        path, _, query = self.path.partition("?")
        kind, _, id = path.removeprefix("/api/v1/").partition("/")
        id = unquote(id)
        # Only the files in this format, where it is named.
        format = parse_qs(query).get("format", [None])[0]
        with lock:
            if kind == "downloads" and downloads.pop(id, None):
                return self.answer()
            if kind == "models" and id in installed and format in (None, installed_model(id)["format"]):
                installed.remove(id)
                loaded[:] = [other for other in loaded if other != id]
                for known in [known for known, kept in downloads.items() if kept["model"] == id]:
                    del downloads[known]
                return self.answer()
        self.refuse(404, f"There is no {id}.")

    def chat(self, sent):
        said = next(message["content"] for message in reversed(sent["messages"]) if message["role"] == "user")
        if isinstance(said, list):
            said = " ".join(part.get("text", "") for part in said)
        words = "Local: " + said.strip().splitlines()[-1]
        with lock:
            if sent["model"] not in installed:
                return self.refuse(404, f"{sent['model']} is not installed.")
            if sent["model"] not in loaded:
                loaded.append(sent["model"])
        done = {"index": 0, "finish_reason": "stop"}
        usage = {"prompt_tokens": 5, "completion_tokens": 3, "total_tokens": 8}
        if not sent.get("stream"):
            message = {"role": "assistant", "content": words}
            return self.answer({"id": "c", "object": "chat.completion", "model": sent["model"],
                                "choices": [{**done, "message": message}], "usage": usage})
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Connection", "close")
        self.end_headers()
        for choice, extra in (({"index": 0, "delta": {"content": words}, "finish_reason": None}, {}),
                              ({**done, "delta": {}}, {"usage": usage})):
            self.wfile.write(b"data: " + json.dumps({"id": "c", "model": sent["model"], "choices": [choice], **extra}).encode() + b"\n\n")
        self.wfile.write(b"data: [DONE]\n\n")
        self.close_connection = True


def main():
    process = HOME / "stand-in.pid"
    if sys.argv[1:2] == ["stop"]:
        os.kill(int(process.read_text()), signal.SIGTERM)
        return
    assert sys.argv[1:] == ["serve", "--idle-exit", "0"], sys.argv
    HOME.mkdir(parents=True, exist_ok=True)
    (HOME / "token").write_text(TOKEN + "\n")
    process.write_text(str(os.getpid()))
    with ThreadingHTTPServer((ADDRESS.hostname, ADDRESS.port), Handler) as server:
        # An idle connection does not keep a runner that was told to stop.
        server.daemon_threads, server.block_on_close = True, False
        server.serve_forever()
    process.unlink()


if __name__ == "__main__":
    main()
