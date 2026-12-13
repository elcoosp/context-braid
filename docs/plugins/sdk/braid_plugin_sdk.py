#!/usr/bin/env python3
"""braid_plugin_sdk.py -- the M203 Python plugin SDK
(`docs/milestones/M203.md` T1). Standard library only: the plugin-side
half of the M202 host protocol.

The daemon (braid-daemon plugins host) drives every plugin child over
line-delimited JSON-RPC on stdio: one `initialize` handshake (the SDK
answers with PROTOCOL_VERSION), then one request per exchange --
`action.invoke`, `event`, `fetch`, `fs.write`. The SDK reads requests
from any file-like reader, dispatches to a PluginHandler and writes
exactly one reply line per request. Every failure answers as a JSON-RPC
error reply -- the SDK never crashes the child.

Self-test: `python3 braid_plugin_sdk.py --self-test` (dispatch + the
serve loop over in-memory streams).
"""
from __future__ import annotations

import io
import json
import sys

PROTOCOL_VERSION = 1
HANDLER_ERROR = -32000
METHOD_NOT_FOUND = -32601
PARSE_ERROR = -32700


class PluginHandler:
    """The extension-point handler. Override only the points your
    manifest declares; every default declines with an error reply."""

    def handle_action(self, action: str, arg):
        raise ValueError("this plugin does not declare actions")

    def handle_event(self, event: str, payload):
        raise ValueError("this plugin does not receive events")

    def handle_fetch(self, host: str, params):
        raise ValueError("this plugin does not fetch")

    def handle_write(self, path: str, content):
        raise ValueError("this plugin does not write")


class PluginInfo:
    """The handshake identity (from the manifest)."""

    def __init__(self, name: str, version: str):
        self.name = name
        self.version = version


def _error_reply(req_id, code: int, message: str) -> dict:
    return {"jsonrpc": "2.0", "id": req_id, "error": {"code": code, "message": message}}


def _result_reply(req_id, value) -> dict:
    return {"jsonrpc": "2.0", "id": req_id, "result": value}


def dispatch(request, handler: PluginHandler, info: PluginInfo) -> dict:
    """Handles one request object and returns the reply object -- the
    conformance oracle (`plugin test` and the self-test both use it)."""
    if not isinstance(request, dict):
        return _error_reply(None, PARSE_ERROR, "the request line is not valid JSON")
    req_id = request.get("id")
    method = request.get("method")
    params = request.get("params") or {}
    try:
        if method == "initialize":
            return _result_reply(
                req_id,
                {
                    "protocolVersion": PROTOCOL_VERSION,
                    "pluginInfo": {"name": info.name, "version": info.version},
                },
            )
        if method == "action.invoke":
            action = params.get("action")
            if not isinstance(action, str):
                return _error_reply(req_id, HANDLER_ERROR, "the request carries no action")
            arg_text = params.get("arg", "{}")
            arg = json.loads(arg_text) if isinstance(arg_text, str) else arg_text
            return _result_reply(req_id, handler.handle_action(action, arg))
        if method == "event":
            return _result_reply(req_id, handler.handle_event(params.get("event", ""), params.get("payload") or {}))
        if method == "fetch":
            return _result_reply(req_id, handler.handle_fetch(params.get("host", ""), params.get("params") or {}))
        if method == "fs.write":
            return _result_reply(req_id, handler.handle_write(params.get("path", ""), params.get("content") or {}))
        return _error_reply(req_id, METHOD_NOT_FOUND, "the request carries an unknown method")
    except Exception as err:  # a handler failure is an error reply, never a crash.
        return _error_reply(req_id, HANDLER_ERROR, str(err))


def serve(handler: PluginHandler, info: PluginInfo, reader=None, writer=None) -> None:
    """Serves the protocol until EOF: one reply line per request line."""
    if reader is None:
        reader = sys.stdin
    if writer is None:
        writer = sys.stdout
    for line in reader:
        line = line.strip()
        if not line:
            continue
        try:
            request = json.loads(line)
        except json.JSONDecodeError:
            request = line  # dispatch answers the parse error.
        reply = dispatch(request, handler, info)
        writer.write(json.dumps(reply) + "\n")
        writer.flush()


def _self_test() -> None:
    class Echo(PluginHandler):
        def handle_action(self, action: str, arg):
            return {"echo": arg}

    handler = Echo()
    info = PluginInfo("self-test", "0.0.1")

    handshake = dispatch({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}}, handler, info)
    assert handshake["result"]["protocolVersion"] == PROTOCOL_VERSION, "handshake version"

    action = dispatch(
        {"jsonrpc": "2.0", "id": 2, "method": "action.invoke", "params": {"action": "echo", "arg": '{"x":1}'}},
        handler,
        info,
    )
    assert action["result"]["echo"]["x"] == 1, "action round trip"

    unknown = dispatch({"jsonrpc": "2.0", "id": 3, "method": "nope", "params": {}}, handler, info)
    assert unknown["error"]["code"] == METHOD_NOT_FOUND, "unknown method"

    output = io.StringIO()
    serve(handler, info, reader=io.StringIO('not json\n{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}\n'), writer=output)
    lines = output.getvalue().strip().split("\n")
    assert len(lines) == 2, "one reply per request line"
    assert "error" in lines[0], "parse error reply"
    assert "protocolVersion" in lines[1], "handshake reply line"
    print("self-test: ok")


if __name__ == "__main__":
    if "--self-test" in sys.argv:
        _self_test()
    else:
        print(__doc__)
