import asyncio
import json
from pathlib import Path
import httpx
import pytest
from haarness_sdk import PengbyCloud, AsyncPengbyCloud
from haarness_sdk.cloud_transport import NoRedirectConnect

OPERATIONS = json.loads(
    (Path(__file__).parents[2] / "cloud-operations.json").read_text()
)


def exercise_args(op):
    args = ["opaque id" for _ in op["pathParams"]]
    if op.get("body") or op.get("binaryBody"):
        args.append(
            b"\x00\xff"
            if op.get("binaryBody")
            else "literal text"
            if op.get("contentType") == "text/plain"
            else {"key": "space value"}
        )
    if op.get("query"):
        args.append({"limit": 2})
    return args


def handler(op, calls):
    def call(request):
        calls.append(op["name"])
        assert request.method == op["method"]
        assert request.url.raw_path.split(b"?")[0].decode() == __import__("re").sub(
            r"\{[^}]+\}", "opaque%20id", op["path"]
        )
        assert request.headers["Authorization"] == "Bearer account-fixture"
        assert request.headers["Idempotency-Key"] == "fixture-key"
        if op.get("binaryBody"):
            assert request.content == b"\x00\xff"
        elif op.get("body"):
            assert request.headers["Content-Type"] == op["contentType"]
            if op["contentType"] == "application/x-www-form-urlencoded":
                assert request.content == b"key=space+value"
            elif op["contentType"] == "text/plain":
                assert request.content == b"literal text"
            else:
                assert json.loads(request.content) == {"key": "space value"}
        if op.get("redirectResponse"):
            return httpx.Response(302, headers={"location": "/authorized"})
        if op.get("binaryResponse"):
            return httpx.Response(200, content=b"\x00\xff")
        if op.get("textResponse"):
            return httpx.Response(200, text="<html>fixture</html>")
        return httpx.Response(200, json={"ok": True})

    return call


@pytest.mark.parametrize("asynchronous", [False, True])
def test_every_cloud_http_operation(asynchronous):
    calls = []

    async def run():
        async with AsyncPengbyCloud(
            "http://localhost:12345", token="account-fixture"
        ) as client:
            await client._http.aclose()
            for op in OPERATIONS:
                if op.get("stream"):
                    continue
                client._http = httpx.AsyncClient(
                    transport=httpx.MockTransport(handler(op, calls))
                )
                try:
                    await getattr(client, op["name"])(
                        *exercise_args(op),
                        options={"headers": {"Idempotency-Key": "fixture-key"}},
                    )
                finally:
                    await client._http.aclose()

    if asynchronous:
        asyncio.run(run())
    else:
        with PengbyCloud("http://localhost:12345", token="account-fixture") as client:
            client._http.close()
            for op in OPERATIONS:
                if op.get("stream"):
                    continue
                client._http = httpx.Client(
                    transport=httpx.MockTransport(handler(op, calls))
                )
                try:
                    getattr(client, op["name"])(
                        *exercise_args(op),
                        options={"headers": {"Idempotency-Key": "fixture-key"}},
                    )
                finally:
                    client._http.close()
    assert len(calls) == len([op for op in OPERATIONS if not op.get("stream")])


@pytest.mark.parametrize("asynchronous", [False, True])
def test_usage_windows_privacy_and_a_pass_keep_their_shape(asynchronous):
    def amount(credits):
        return {"nanos": f"{credits}000000", "credits": f"{credits}.000000", "usd": "0"}

    window = {
        "status": "ok",
        "percent": 20,
        "used": amount(20),
        "limit": amount(100),
        "resetsAt": "2027-01-01T15:12:00Z",
    }
    plan = {
        "code": "pass_plus",
        "name": "Pass Plus",
        "includedModelScope": "curated_pass",
    }
    answers = {
        "GET /api/v1/billing/usage-windows": {"rolling": window, "monthly": window},
        "GET /api/v1/account/privacy": {
            "regionPolicy": "us_eu",
            "allowTraining": False,
        },
        "PATCH /api/v1/account/privacy": {
            "regionPolicy": "global",
            "allowTraining": False,
        },
        "GET /api/v1/billing/wallet": {"usageWindows": {"monthly": window}},
        "GET /api/v1/billing/plans": {"plans": [plan]},
    }
    seen = []

    def answer(request):
        route = f"{request.method} {request.url.path}"
        seen.append((route, request.url.query.decode(), request.content))
        return httpx.Response(200, json=answers[route])

    transport = httpx.MockTransport(answer)

    async def run():
        client = (AsyncPengbyCloud if asynchronous else PengbyCloud)(
            "http://localhost:12345", token="account-fixture"
        )

        async def call(method, *args):
            result = method(*args)
            return await result if asynchronous else result

        await call(client._http.aclose if asynchronous else client._http.close)
        client._http = (httpx.AsyncClient if asynchronous else httpx.Client)(
            transport=transport
        )
        try:
            windows = await call(client.get_usage_windows, {"accountId": "team"})
            assert windows["rolling"]["limit"]["credits"] == "100.000000"
            assert "weekly" not in windows
            assert (await call(client.privacy_settings))["regionPolicy"] == "us_eu"
            changed = await call(
                client.update_privacy_settings,
                {"regionPolicy": "global"},
                {"accountId": "team"},
            )
            assert changed["regionPolicy"] == "global"
            wallet = await call(client.get_wallet)
            assert wallet["usageWindows"]["monthly"]["percent"] == 20
            plans = await call(client.billing_plans)
            assert plans["plans"][0]["includedModelScope"] == "curated_pass"
        finally:
            await call(client._http.aclose if asynchronous else client._http.close)

    asyncio.run(run())
    assert [call[:2] for call in seen[:3]] == [
        ("GET /api/v1/billing/usage-windows", "accountId=team"),
        ("GET /api/v1/account/privacy", ""),
        ("PATCH /api/v1/account/privacy", "accountId=team"),
    ]
    assert json.loads(seen[2][2]) == {"regionPolicy": "global"}


def test_websocket_redirects_cannot_forward_credentials():
    error = Exception("redirect")
    assert NoRedirectConnect("ws://localhost").process_redirect(error) is error


def test_cloud_does_not_use_runtime_token(monkeypatch):
    monkeypatch.setenv("HAARNESS_SERVER_TOKEN", "runtime-secret")
    monkeypatch.delenv("HAARNESS_CLOUD_TOKEN", raising=False)
    with PengbyCloud("http://localhost") as cloud:
        assert cloud._headers() == {}


@pytest.mark.parametrize("asynchronous", [False, True])
def test_cloud_websocket_reconnect_refreshes_credentials(asynchronous):
    import threading
    from websockets.sync.server import serve

    seen = []

    def handler(socket):
        seen.append(socket.request.headers["Authorization"])
        socket.send(
            json.dumps(
                {
                    "type": "ready",
                    "scope": "account",
                    "resync": True,
                    "entities": ["schedule"],
                }
            )
        )
        if len(seen) == 1:
            socket.close()
        else:
            try:
                socket.recv(timeout=5)
            except Exception:
                pass

    with serve(handler, "127.0.0.1", 0) as server:
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        url = f"http://127.0.0.1:{server.socket.getsockname()[1]}"
        resolver = lambda: f"renewed-{len(seen) + 1}"
        events = []
        try:
            if asynchronous:

                async def run():
                    async with AsyncPengbyCloud(url, resolve_token=resolver) as cloud:
                        stream = cloud.events(reconnect=True, retry_seconds=0.001)
                        try:
                            async for event in stream:
                                events.append(event["type"])
                                if events.count("ready") == 2:
                                    break
                        finally:
                            await stream.aclose()

                asyncio.run(run())
            else:
                with PengbyCloud(url, resolve_token=resolver) as cloud:
                    stream = cloud.events(reconnect=True, retry_seconds=0.001)
                    try:
                        for event in stream:
                            events.append(event["type"])
                            if events.count("ready") == 2:
                                break
                    finally:
                        stream.close()
            assert seen == ["Bearer renewed-1", "Bearer renewed-2"]
            assert "resync_required" in events
        finally:
            server.shutdown()
            thread.join(timeout=5)


@pytest.mark.parametrize("asynchronous", [False, True])
@pytest.mark.parametrize("failure", ["expired", "restarted", "denied"])
def test_runtime_stream_renews_once_and_preserves_cursor(asynchronous, failure):
    from haarness_sdk import ApiError

    tickets, seen = [], []

    def attach(_):
        tickets.append(len(tickets) + 1)
        return {
            "gatewayUrl": "http://localhost/runtime",
            "ticket": f"ticket-{len(tickets)}",
            "expiresAt": "2099-01-01T00:00:00Z",
        }

    def respond(request):
        seen.append(
            (request.headers["Authorization"], request.headers["Last-Event-ID"])
        )
        # A dropped stream followed by a runtime restart must preserve the cursor
        # and emit resync, not confuse a new server's event IDs with old history.
        if failure == "restarted" and len(seen) == 1:
            body = {
                "eventId": 8,
                "serverInstanceId": "old",
                "type": "files.updated",
                "payload": {},
            }
        elif len(seen) == (2 if failure == "restarted" else 1) or failure == "denied":
            return httpx.Response(
                400 if failure == "restarted" else 401,
                json={"code": "remote_project", "message": "workspace restarted"},
            )
        else:
            body = {
                "eventId": 1 if failure == "restarted" else 8,
                "serverInstanceId": "new",
                "type": "files.updated",
                "payload": {},
            }
        return httpx.Response(
            200,
            text="data: " + json.dumps(body) + "\n\n",
            headers={"content-type": "text/event-stream"},
        )

    async def run():
        async with AsyncPengbyCloud(
            "http://localhost", token="account-secret"
        ) as cloud:

            async def async_attach(id):
                return attach(id)

            cloud.attach_workspace = async_attach
            workspace = cloud.workspace("workspace")
            runtime = await workspace.connect()
            await runtime._http.aclose()
            runtime._http = httpx.AsyncClient(transport=httpx.MockTransport(respond))
            stream = runtime.events(
                after=7, reconnect=failure == "restarted", retry_seconds=0.001
            )
            try:
                events = [event async for event in stream]
                assert [e["type"] for e in events] == (
                    ["files.updated", "resync_required"]
                    if failure == "restarted"
                    else ["files.updated"]
                )
            finally:
                await stream.aclose()
                await workspace.close()

    def run_sync():
        with PengbyCloud("http://localhost", token="account-secret") as cloud:
            cloud.attach_workspace = attach
            workspace = cloud.workspace("workspace")
            runtime = workspace.connect()
            runtime._http.close()
            runtime._http = httpx.Client(transport=httpx.MockTransport(respond))
            stream = runtime.events(
                after=7, reconnect=failure == "restarted", retry_seconds=0.001
            )
            try:
                events = list(stream)
                assert [e["type"] for e in events] == (
                    ["files.updated", "resync_required"]
                    if failure == "restarted"
                    else ["files.updated"]
                )
            finally:
                stream.close()
                workspace.close()

    if failure == "denied":
        with pytest.raises(ApiError):
            asyncio.run(run()) if asynchronous else run_sync()
    else:
        asyncio.run(run()) if asynchronous else run_sync()
    assert tickets == [1, 2]
    assert seen == (
        [("Bearer ticket-1", "7"), ("Bearer ticket-1", "8"), ("Bearer ticket-2", "8")]
        if failure == "restarted"
        else [("Bearer ticket-1", "7"), ("Bearer ticket-2", "7")]
    )


@pytest.mark.parametrize("asynchronous", [False, True])
def test_concurrent_chat_connections_share_one_runtime_client(asynchronous):
    import time
    from concurrent.futures import ThreadPoolExecutor

    calls = []
    ticket = {
        "gatewayUrl": "http://localhost/runtime",
        "ticket": "runtime",
        "expiresAt": "2099-01-01T00:00:00Z",
    }

    async def run():
        async with AsyncPengbyCloud("http://localhost", token="account") as cloud:

            async def attach(id):
                calls.append(id)
                await asyncio.sleep(0.02)
                return ticket

            cloud.attach_workspace = attach
            workspace = cloud.workspace("workspace")
            try:
                clients = await asyncio.gather(*(workspace.connect() for _ in range(8)))
                assert all(client is clients[0] for client in clients)
            finally:
                await workspace.close()

    if asynchronous:
        asyncio.run(run())
    else:
        with PengbyCloud("http://localhost", token="account") as cloud:

            def attach(id):
                calls.append(id)
                time.sleep(0.02)
                return ticket

            cloud.attach_workspace = attach
            workspace = cloud.workspace("workspace")
            try:
                with ThreadPoolExecutor(8) as pool:
                    clients = list(pool.map(lambda _: workspace.connect(), range(8)))
                assert all(client is clients[0] for client in clients)
            finally:
                workspace.close()
    assert calls == ["workspace"]


@pytest.mark.parametrize("asynchronous", [False, True])
def test_chats_are_roots_and_forks_without_subagents(asynchronous):
    threads = [
        {"id": "root", "parentId": None, "isSubagent": False},
        {"id": "fork", "parentId": "root", "isSubagent": False},
        {"id": "older-fork", "parentId": "root"},
        {"id": "subagent", "parentId": "root", "isSubagent": True},
        {"id": "subagent-of-fork", "parentId": "fork", "isSubagent": True},
    ]
    queries = []

    class Runtime:
        def list_threads(self, query=None, *, options=None):
            queries.append(query)
            return threads

    class AsyncRuntime:
        async def list_threads(self, query=None, *, options=None):
            queries.append(query)
            return threads

    async def run():
        async with AsyncPengbyCloud("http://localhost", token="account") as cloud:
            workspace = cloud.workspace("workspace")

            async def connect():
                return AsyncRuntime()

            workspace.connect = connect
            return await workspace.chats.list({"archived": True})

    if asynchronous:
        listed = asyncio.run(run())
    else:
        with PengbyCloud("http://localhost", token="account") as cloud:
            workspace = cloud.workspace("workspace")
            workspace.connect = Runtime
            listed = workspace.chats.list({"archived": True})
    assert [t["id"] for t in listed] == ["root", "fork", "older-fork"]
    assert listed[1]["parentId"] == "root"
    assert queries == [{"archived": True}]


@pytest.mark.parametrize("asynchronous", [False, True])
def test_unified_key_env_precedence_and_explicit_override(monkeypatch, asynchronous):
    monkeypatch.setenv("HAARNESS_API_KEY", "hck_unified")
    monkeypatch.setenv("HAARNESS_CLOUD_TOKEN", "old-oauth")
    monkeypatch.setenv("HAARNESS_SERVER_TOKEN", "local-only")
    async def run():
        for explicit in [None, "explicit-key"]:
            def handler(request):
                assert request.headers["Authorization"] == "Bearer " + (explicit or "hck_unified")
                return httpx.Response(200,json={})
            if asynchronous:
                async with AsyncPengbyCloud("http://localhost:12345",token=explicit) as client:
                    await client._http.aclose()
                    client._http=httpx.AsyncClient(transport=httpx.MockTransport(handler))
                    await client.api_key_context()
            else:
                with PengbyCloud("http://localhost:12345",token=explicit) as client:
                    client._http.close()
                    client._http=httpx.Client(transport=httpx.MockTransport(handler))
                    client.api_key_context()
    asyncio.run(run())

@pytest.mark.parametrize("asynchronous", [False, True])
def test_remote_project_auth_refresh_and_close(asynchronous, monkeypatch):
    monkeypatch.setenv("HAARNESS_SERVER_TOKEN", "must-never-leak")
    token=["first"]
    cloud=(AsyncPengbyCloud if asynchronous else PengbyCloud)("http://localhost:12345",resolve_token=lambda:token[0])
    host=cloud.remote_host("machine")
    project=host.workspace("project")
    shared=cloud.remote_session("published")
    assert project._headers()["Authorization"]=="Bearer first"
    token[0]="refreshed"
    assert project._headers()["Authorization"]=="Bearer refreshed"
    assert shared._headers()["Authorization"]=="Bearer refreshed"
    assert project.base_url.endswith("/api/v1/remote-hosts/machine/runtime/v1/host/workspaces/project")
    async def close_all():
        await cloud.close()
        with pytest.raises(Exception,match="closed"):project._headers()
        await host.close();await project.close();await shared.close()
    if asynchronous:asyncio.run(close_all())
    else:
        cloud.close()
        with pytest.raises(Exception,match="closed"):project._headers()
        host.close();project.close();shared.close()


@pytest.mark.parametrize("asynchronous", [False, True])
def test_a_workspace_runtime_keeps_the_cloud_clients_timeout(asynchronous):
    ticket = {
        "gatewayUrl": "http://localhost/runtime",
        "ticket": "runtime",
        "expiresAt": "2099-01-01T00:00:00Z",
    }

    async def run():
        async with AsyncPengbyCloud("http://localhost", token="account", timeout=77) as cloud:

            async def attach(id):
                return ticket

            cloud.attach_workspace = attach
            workspace = cloud.workspace("workspace")
            try:
                assert (await workspace.connect())._timeout == 77
            finally:
                await workspace.close()

    if asynchronous:
        asyncio.run(run())
    else:
        with PengbyCloud("http://localhost", token="account", timeout=77) as cloud:
            cloud.attach_workspace = lambda id: ticket
            workspace = cloud.workspace("workspace")
            try:
                assert workspace.connect()._timeout == 77
            finally:
                workspace.close()


@pytest.mark.parametrize("asynchronous", [False, True])
def test_the_cloud_address_defaults_like_the_cli_and_new_workspace_keeps_the_launch(monkeypatch, asynchronous):
    kind = AsyncPengbyCloud if asynchronous else PengbyCloud
    monkeypatch.delenv("HAARNESS_CLOUD_API_URL", raising=False)
    assert kind(token="account").base_url == "https://pengby.com"
    monkeypatch.setenv("HAARNESS_CLOUD_API_URL", "http://127.0.0.1:18080")
    assert kind(token="account").base_url == "http://127.0.0.1:18080"
    assert kind("https://staging.pengby.com", token="account").base_url == "https://staging.pengby.com"

    created = {"operation": {"id": "op"}, "workspace": {"id": "workspace", "launch": {"chatId": "chat-1"}}}
    cloud = kind("http://localhost", token="account")
    if asynchronous:

        async def create(body, options=None):
            return created

        cloud.create_workspace = create
        workspace = asyncio.run(cloud.new_workspace({"title": "Launch", "initialPrompt": {"text": "hello"}}))
    else:
        cloud.create_workspace = lambda body, options=None: created
        workspace = cloud.new_workspace({"title": "Launch", "initialPrompt": {"text": "hello"}})
    assert workspace.id == "workspace"
    assert workspace.created["workspace"]["launch"]["chatId"] == "chat-1"
