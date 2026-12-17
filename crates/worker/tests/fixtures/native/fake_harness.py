"""Scripted stand-in for the Pi RPC, Claude Code Stream JSON and Codex App Server
protocols, used by `native_harness_test.rs`. The mode is chosen from the launch arguments.

It records its argv, working directory and every stdin record in the working directory and
keeps an exact copy of everything it writes to stdout. A prompt containing `WAIT` keeps its
turn active until interrupted; any other prompt completes its turn at once.
"""

import json
import os
import sys
import uuid

ARGS = sys.argv[1:]
MODE = "pi" if "--mode" in ARGS else "claude" if "-p" in ARGS else "codex"

with open("argv.json", "w") as handle:
    json.dump(ARGS, handle)
with open("cwd.txt", "w") as handle:
    handle.write(os.getcwd())
LOG = open("stdin.log", "ab")
COPY = open("stdout.copy", "ab")


def emit(record=None, raw=None):
    data = raw if raw is not None else (json.dumps(record) + "\n").encode()
    sys.stdout.buffer.write(data)
    sys.stdout.buffer.flush()
    COPY.write(data)
    COPY.flush()


def pi():
    active = False
    emit({"type": "extension_ui_request", "id": "ui-1", "method": "confirm", "title": "ok?"})
    for line in sys.stdin.buffer:
        LOG.write(line)
        LOG.flush()
        cmd = json.loads(line)
        kind, rid = cmd.get("type"), cmd.get("id")
        if kind == "prompt":
            emit({"id": rid, "type": "response", "command": "prompt", "success": True,
                  "data": {"disposition": "started"}})
            emit({"type": "agent_start"})
            if "WAIT" in cmd["message"]:
                active = True
            else:
                emit({"type": "turn_end", "message": {"role": "assistant"}})
                emit({"type": "agent_end", "messages": []})
                emit({"type": "agent_settled", "aborted": False})
        elif kind == "abort":
            if active:
                active = False
                emit({"type": "agent_settled", "aborted": True})
            emit({"id": rid, "type": "response", "command": "abort", "success": True})
        elif kind == "get_state":
            emit({"id": rid, "type": "response", "command": "get_state", "success": True,
                  "data": {"sessionId": "fake-pi-session", "model": {"id": "model-x"}}})
        elif kind == "clear_queue":
            # Real Pi replies `success(command.id, ...)`; Myrlet sends an id with clear_queue
            # and correlates the reply by that same id.
            emit({"id": rid, "type": "response", "command": "clear_queue", "success": True,
                  "data": {"steering": [], "followUp": []}})
        elif kind == "steer":
            message = cmd["message"]
            emit({"id": rid, "type": "response", "command": "steer", "success": True,
                  "data": {"disposition": "queued"}})
            emit({"type": "queue_update", "steering": [message], "followUp": []})
            if "NO_CONSUME" not in message:
                emit({"type": "message_start",
                      "message": {"role": "user", "content": [{"type": "text", "text": message}]}})
                emit({"type": "queue_update", "steering": [], "followUp": []})
        elif kind == "follow_up":
            emit({"id": rid, "type": "response", "command": "follow_up", "success": True,
                  "data": {"disposition": "queued"}})


def claude():
    active = False
    initialized = False
    quiet = False
    queued = set()
    emit({"type": "control_request", "request_id": "cli-1",
          "request": {"subtype": "can_use_tool", "tool_name": "Bash"}})
    for line in sys.stdin.buffer:
        LOG.write(line)
        LOG.flush()
        msg = json.loads(line)
        if msg.get("type") == "user":
            content = msg["message"]["content"]
            if not initialized:
                initialized = True
                quiet = "NO_CAPS" in content
                init = {"type": "system", "subtype": "init", "session_id": "fake-claude"}
                if not quiet:
                    init["capabilities"] = [
                        "msg_lifecycle_v1",
                        "interrupt_receipt_v1",
                        "interrupt_cancel_queued_v1",
                    ]
                emit(init)
            if msg.get("priority") == "next" and msg.get("uuid"):
                command_uuid = msg["uuid"]
                queued.add(command_uuid)
                emit({"type": "command_lifecycle", "command_uuid": command_uuid,
                      "state": "queued"})
                if "NO_CONSUME" not in content:
                    queued.discard(command_uuid)
                    emit({"type": "command_lifecycle", "command_uuid": command_uuid,
                          "state": "started"})
                    emit({"type": "user", "uuid": command_uuid, "isReplay": True,
                          "message": msg["message"], "session_id": "fake-claude"})
                continue
            emit({"type": "user", "message": msg["message"]})
            if "WAIT" in content:
                active = True
            else:
                emit({"type": "assistant", "message": {"content": [{"type": "text", "text": "ok"}]}})
                emit({"type": "result", "subtype": "success", "is_error": False})
        elif msg.get("type") == "control_request":
            request = msg.get("request", {})
            if request.get("subtype") == "interrupt":
                cancelled = sorted(queued) if request.get("cancel_queued") else []
                if not request.get("cancel_queued"):
                    cancelled = []
                else:
                    queued.clear()
                emit({"type": "control_response", "response": {
                    "subtype": "success",
                    "request_id": msg["request_id"],
                    "response": {"still_queued": [],
                                 "cancelled": cancelled}}})
                if active:
                    active = False
                    emit({"type": "result", "subtype": "error_during_execution",
                          "is_error": True, "terminal_reason": "aborted_streaming"})
                for command_uuid in cancelled:
                    emit({"type": "command_lifecycle", "command_uuid": command_uuid,
                          "state": "cancelled"})
            else:
                emit({"type": "control_response", "response": {
                    "subtype": "success", "request_id": msg["request_id"], "response": {}}})


def codex():
    turns = 0
    active = None
    for line in sys.stdin.buffer:
        LOG.write(line)
        LOG.flush()
        msg = json.loads(line)
        method, rid, params = msg.get("method"), msg.get("id"), msg.get("params", {})
        if method == "initialize":
            emit({"id": rid, "result": {"userAgent": "fake"}})
        elif method in ("thread/start", "thread/resume"):
            if params.get("threadId") == "busy":
                emit({"id": rid, "error": {"code": -32600,
                                           "message": "thread busy already has an active writer"}})
                continue
            emit({"id": rid, "result": {"thread": {"id": params.get("threadId", "th1")}}})
            emit({"id": 0, "method": "item/commandExecution/requestApproval", "params": {}})
        elif method == "turn/start":
            turns += 1
            turn = "tu%d" % turns
            thread = params["threadId"]
            emit({"id": rid, "result": {"turn": {"id": turn, "status": "inProgress", "items": []}}})
            emit({"method": "turn/started", "params": {"threadId": thread, "turn": {"id": turn}}})
            if "WAIT" in params["input"][0]["text"]:
                active = (thread, turn)
            else:
                emit({"method": "turn/completed", "params": {
                    "threadId": thread, "turn": {"id": turn, "status": "completed", "items": []}}})
        elif method == "turn/steer":
            if active is None:
                emit({"id": rid, "error": {"code": -32600, "message": "no active turn"}})
                continue
            thread, turn = active
            if params.get("expectedTurnId") != turn or params.get("threadId") != thread:
                emit({"id": rid, "error": {"code": -32600, "message": "no active turn"}})
                continue
            emit({"id": rid, "result": {"turnId": turn}})
            text = params["input"][0]["text"]
            if "NO_CONSUME" not in text:
                item = {"id": "user-steer-%s" % rid, "type": "userMessage",
                        "clientId": params["clientUserMessageId"],
                        "content": [{"type": "text", "text": text}]}
                emit({"method": "item/started", "params": {
                    "threadId": thread, "turnId": turn, "item": item}})
                emit({"method": "item/completed", "params": {
                    "threadId": thread, "turnId": turn, "item": item}})
        elif method == "turn/interrupt":
            emit({"id": rid, "result": {}})
            if active:
                thread, turn = active
                active = None
                emit({"method": "turn/completed", "params": {
                    "threadId": thread, "turn": {"id": turn, "status": "interrupted", "items": []}}})


# Raw output that is not protocol must survive byte for byte.
emit(raw=b"not json \xff\r\n")
{"pi": pi, "claude": claude, "codex": codex}[MODE]()
