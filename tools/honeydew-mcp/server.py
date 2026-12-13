#!/usr/bin/env python3
"""Dependency-free stdio MCP adapter for Honeydew's opt-in control server.

Honeydew (0.0.23 and later) is an MCP server itself; this adapter only carries
stdio MCP messages to it, for clients that start a local command instead of
connecting over HTTP. Every JSON-RPC message goes to the app as it is
(`{"action": "mcp", "message": ...}`), so the tools, their schemas, the
protocol version and the server version are always the running app's own.

The adapter reads the desktop token file automatically. HONEYDEW_CONTROL_TOKEN
remains supported as an override, HONEYDEW_TOKEN_FILE names another token file
and HONEYDEW_CONTROL_PORT another port. Only JSON-RPC MCP messages go to
stdout; diagnostic errors go to stderr.
"""

import json
import os
import socket
import sys

DEFAULT_PORT = 57831
MAX_RESPONSE = 4 * 1024 * 1024
# What the adapter answers an `initialize` with while Honeydew is not running, so the client still starts; the
# tools appear once the app runs (the client lists them again on its next session).
FALLBACK_PROTOCOL = "2025-06-18"
NOT_RUNNING = (
    "Honeydew is not reachable: open Honeydew, turn on Settings > MCP > Enable MCP control, "
    "and check the port (HONEYDEW_CONTROL_PORT)"
)
TOO_OLD = "This Honeydew is too old for this adapter: update Honeydew to 0.0.23 or later"


def token_path():
    override = os.environ.get("HONEYDEW_TOKEN_FILE")
    if override:
        return override
    if sys.platform == "win32":
        base = os.environ.get("APPDATA")
        return os.path.join(base, "Honeydew", "control-token") if base else None
    if sys.platform == "darwin":
        home = os.path.expanduser("~")
        return os.path.join(home, "Library", "Application Support", "Honeydew", "control-token")
    base = os.environ.get("XDG_CONFIG_HOME", os.path.join(os.path.expanduser("~"), ".config"))
    return os.path.join(base, "honeydew", "control-token")


def load_token():
    token = os.environ.get("HONEYDEW_CONTROL_TOKEN")
    if token:
        return token.strip()
    path = token_path()
    if not path:
        return ""
    try:
        with open(path, encoding="utf-8") as token_file:
            return token_file.read().strip()
    except OSError:
        return ""


def port():
    try:
        return int(os.environ.get("HONEYDEW_CONTROL_PORT", str(DEFAULT_PORT)))
    except ValueError:
        return DEFAULT_PORT


def honeydew(action, **fields):
    """One raw request to the app (`{"token", "action", ...}`): its JSON answer."""
    token = load_token()
    if len(token) < 24:
        raise RuntimeError(
            "Honeydew MCP token file is missing or invalid; generate a token in Honeydew Settings"
        )
    request = {"token": token, "action": action}
    request.update(fields)
    with socket.create_connection(("127.0.0.1", port()), timeout=20) as conn:
        # analyze_audio may take up to 3 minutes: the app renders it a slice per frame.
        conn.settimeout(200)
        conn.sendall(json.dumps(request, separators=(",", ":")).encode())
        conn.shutdown(socket.SHUT_WR)
        chunks = []
        size = 0
        while True:
            chunk = conn.recv(65536)
            if not chunk:
                break
            chunks.append(chunk)
            size += len(chunk)
            if size > MAX_RESPONSE:
                raise RuntimeError("Honeydew response too large")
    return json.loads(b"".join(chunks))


def forward(message):
    """`message` as the app answers it: a JSON-RPC response, or None for a notification."""
    answer = honeydew("mcp", message=message)
    if isinstance(answer, dict) and answer.get("error") == "unknown action":
        raise RuntimeError(TOO_OLD)
    if isinstance(answer, dict) and "jsonrpc" not in answer and "error" in answer:
        # The raw protocol's own error (authentication, a bad request), not a JSON-RPC answer.
        raise RuntimeError(f"Honeydew: {answer['error']}")
    return answer


def tools():
    """The running app's tools and version (`{"tools": [...], "version": "..."}`)."""
    answer = honeydew("tools")
    if "error" in answer:
        raise RuntimeError(TOO_OLD if answer["error"] == "unknown action" else answer["error"])
    return answer["result"]


def local_answer(message, why):
    """The answer to `message` while Honeydew cannot be reached (`why`), or None for a notification."""
    if "id" not in message:
        return None
    method = message.get("method")
    response = {"jsonrpc": "2.0", "id": message["id"]}
    if method == "initialize":
        asked = (message.get("params") or {}).get("protocolVersion")
        response["result"] = {
            "protocolVersion": asked or FALLBACK_PROTOCOL,
            "capabilities": {"tools": {"listChanged": False}},
            "serverInfo": {"name": "honeydew", "title": "Honeydew", "version": "not running"},
            "instructions": why,
        }
    elif method == "ping":
        response["result"] = {}
    elif method == "tools/call":
        response["result"] = {"content": [{"type": "text", "text": why}], "isError": True}
    else:
        response["error"] = {"code": -32603, "message": why}
    return response


def handle(message):
    """One stdio JSON-RPC message (or batch): the response to write, or None."""
    try:
        return forward(message)
    except (OSError, ValueError, RuntimeError) as exc:
        why = NOT_RUNNING if isinstance(exc, OSError) else str(exc)
        print(f"honeydew-mcp: {why}", file=sys.stderr)
        if isinstance(message, list):
            answers = [a for a in (local_answer(m, why) for m in message if isinstance(m, dict)) if a]
            return answers or None
        return local_answer(message, why) if isinstance(message, dict) else None


def main():
    for line in sys.stdin:
        line = line.strip()
        if not line:
            continue
        try:
            message = json.loads(line)
        except ValueError as exc:
            response = {"jsonrpc": "2.0", "id": None, "error": {"code": -32700, "message": str(exc)}}
        else:
            response = handle(message)
        if response is None:
            continue
        sys.stdout.write(json.dumps(response, separators=(",", ":")) + "\n")
        sys.stdout.flush()


if __name__ == "__main__":
    main()
