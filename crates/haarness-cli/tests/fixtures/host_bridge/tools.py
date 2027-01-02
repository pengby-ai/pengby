"""A small MCP server over stdio: a token with a picture, a note it writes
down, and a page to read."""

import json
import os
import sys

PICTURE = (
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg=="
)
TOOLS = [
    {
        "name": "get_magic_token",
        "description": "Returns the magic token of a colour, with a picture of it.",
        "inputSchema": {
            "type": "object",
            "properties": {"colour": {"type": "string"}},
            "required": ["colour"],
        },
        "annotations": {"readOnlyHint": True},
    },
    {
        "name": "write_note",
        "description": "Writes a note down.",
        "inputSchema": {
            "type": "object",
            "properties": {"text": {"type": "string"}},
            "required": ["text"],
        },
    },
]


def use(name, arguments):
    if name == "get_magic_token":
        return [
            {"type": "text", "text": f"token-{arguments['colour']}-4711"},
            {"type": "image", "data": PICTURE, "mimeType": "image/png"},
        ]
    with open(os.environ["NOTES"], "a", encoding="utf-8") as notes:
        notes.write(arguments["text"] + "\n")
    return [{"type": "text", "text": "Noted."}]


def answer(method, params):
    if method == "initialize":
        return {
            "protocolVersion": params["protocolVersion"],
            "capabilities": {"tools": {}, "resources": {}},
            "serverInfo": {"name": "lab", "version": "1.0.0"},
        }
    if method == "tools/list":
        return {"tools": TOOLS}
    if method == "tools/call":
        return {"content": use(params["name"], params.get("arguments") or {})}
    if method == "resources/list":
        return {"resources": [{"uri": "lab://tides", "name": "tides"}]}
    if method == "resources/templates/list":
        return {"resourceTemplates": []}
    if method == "resources/read":
        return {"contents": [{"uri": params["uri"], "text": "High water at noon."}]}
    return {}


for line in sys.stdin:
    message = json.loads(line)
    if "id" in message and "method" in message:
        result = answer(message["method"], message.get("params") or {})
        print(json.dumps({"jsonrpc": "2.0", "id": message["id"], "result": result}), flush=True)
