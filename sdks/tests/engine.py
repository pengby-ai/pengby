#!/usr/bin/env python3
"""A coding agent for the SDK scenario: speaks ACP over stdio and repeats the
last line it is told."""

import json
import sys

MODELS = [{"value": "tiny", "name": "Tiny"}]
SETTINGS = [
    {
        "id": "model",
        "name": "Model",
        "category": "model",
        "type": "select",
        "currentValue": "tiny",
        "options": MODELS,
    }
]


def say(message):
    print(json.dumps({"jsonrpc": "2.0", **message}), flush=True)


def answer(method, params):
    if method == "initialize":
        return {
            "protocolVersion": 1,
            "agentInfo": {"name": "sdk-engine", "version": "1.2.3"},
            "agentCapabilities": {"sessionCapabilities": {"resume": {}}},
            "authMethods": [],
        }
    if method in ("session/new", "session/resume"):
        return {
            "sessionId": params.get("sessionId", "sdk-session"),
            "configOptions": SETTINGS,
        }
    if method == "session/set_config_option":
        return {"configOptions": SETTINGS}
    if method == "session/prompt":
        text = params["prompt"][0]["text"].splitlines()[-1]
        update = {
            "sessionUpdate": "agent_message_chunk",
            "content": {"type": "text", "text": "Engine: " + text},
        }
        say(
            {
                "method": "session/update",
                "params": {"sessionId": params["sessionId"], "update": update},
            }
        )
        return {"stopReason": "end_turn"}
    return {}


if "--version" in sys.argv:
    print("sdk-engine 1.2.3")
    sys.exit()
for line in sys.stdin:
    request = json.loads(line)
    if "id" in request and "method" in request:
        result = answer(request["method"], request.get("params") or {})
        say({"id": request["id"], "result": result})
