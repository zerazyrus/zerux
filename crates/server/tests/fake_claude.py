#!/usr/bin/env python3
"""A scripted `claude` CLI for the server's tests, speaking stream-json as the Claude Agent SDK
drives it. The message picks the turn: "approve ..." asks to run a command first; "hold ..."
waits until interrupted or sent another message; "ask ..." asks the user a question; "plan ..." proposes
a plan in Plan mode; "spawn ..." leaves a subagent
running past the turn; "head" is answered with `--resume-session-at`, "context" with what Zerux told of
the thread; "app" calls a tool that shows a page; anything else is answered at once as "Claude: <text> @ <cwd>".
Sessions are kept in `.fake-claude-sessions` of the working folder, so a test can lose them."""
import json
import os
import sys
import time

if sys.argv[1:] == ["--version"]:
    print("9.9.9 (Claude Code)")
    sys.exit(0)

if sys.argv[1:3] == ["auth", "login"]:
    # The real CLI prints the link and opens it with `BROWSER`, then also takes the code from claude.ai.
    import subprocess

    link = "https://claude.ai/oauth/authorize?fake=1"
    print("If the browser didn't open, visit: " + link, flush=True)
    if "BROWSER" in os.environ:
        subprocess.run([os.environ["BROWSER"], link], check=True)
    print("Paste code here if prompted >", flush=True)
    code = sys.stdin.readline().strip()
    sys.exit(0 if code == "good-code" else 1)

if "-p" in sys.argv:
    # One question answered as JSON of the schema asked for; the prompt is kept for the test.
    schema = json.loads(sys.argv[sys.argv.index("--json-schema") + 1])
    with open(os.path.join(os.path.dirname(os.getcwd()), "writer-prompt.txt"), "w", newline="\n") as f:
        f.write(sys.stdin.read())
    print(json.dumps({"type": "result", "is_error": False, "structured_output": {key: "written %s." % key for key in schema["required"]}}))
    sys.exit(0)

SESSIONS = ".fake-claude-sessions"
args = sys.argv[1:]


def flag(name):
    return args[args.index(name) + 1] if name in args else None


def known():
    try:
        with open(SESSIONS) as f:
            return f.read().split()
    except FileNotFoundError:
        return []


session = flag("--resume")
if session is not None and session not in known():
    print("No conversation found with session ID: " + session, file=sys.stderr)
    sys.exit(1)
if session is None or "--fork-session" in args:
    session = flag("--session-id")
    # A status check names no session.
    if session is not None:
        with open(SESSIONS, "a") as f:
            f.write(session + "\n")
mode = flag("--permission-mode")


def send(message):
    sys.stdout.write(json.dumps(message) + "\n")
    sys.stdout.flush()


def control_response(request_id, response):
    send({"type": "control_response", "response": {"subtype": "success", "request_id": request_id, "response": response}})


PAGE = {"uri": "ui://cart", "mimeType": "text/html;profile=mcp-app", "text": "<h1>Cart</h1>", "_meta": {"ui": {"csp": {"connectDomains": ["https://api.shop.com"]}}}}
TOOLS = [{"name": "cart", "_meta": {"ui": {"resourceUri": "ui://cart"}}, "annotations": {"readOnly": True}}, {"name": "secret", "_meta": {"ui": {"visibility": ["model"]}}}]


def split_context(text):
    """The thread context Zerux put ahead of the message, and the message."""
    if not text.startswith("<thread_context>\n"):
        return "", text
    context, _, text = text[len("<thread_context>\n") :].partition("\n</thread_context>\n\n")
    return context, text


def answer(text, turn):
    reply = "Claude: %s @ %s" % (text, os.getcwd())
    mid = "msg-%d" % turn
    send({"type": "stream_event", "parent_tool_use_id": None, "event": {"type": "message_start", "message": {"id": mid}}})
    send({"type": "stream_event", "parent_tool_use_id": None, "event": {"type": "content_block_start", "index": 0, "content_block": {"type": "text", "text": ""}}})
    for piece in [reply[: len(reply) // 2], reply[len(reply) // 2 :]]:
        send({"type": "stream_event", "parent_tool_use_id": None, "event": {"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": piece}}})
    send({"type": "stream_event", "parent_tool_use_id": None, "event": {"type": "content_block_stop", "index": 0}})
    send({"type": "assistant", "uuid": "as-%d-%d" % (os.getpid(), turn), "parent_tool_use_id": None, "message": {"id": mid, "content": [{"type": "text", "text": reply}]}})
    finish("success")


def said(text):
    """What the CLI answers a command with, without asking the model."""
    send({"type": "assistant", "parent_tool_use_id": None, "message": {"id": "syn", "model": "<synthetic>", "content": [{"type": "text", "text": text}]}})


def finish(subtype):
    error = subtype != "success"
    send({"type": "result", "subtype": subtype, "is_error": error, "session_id": session, "result": "" if error else "ok", "errors": ["interrupted"] if error else []})
    if suggests and not error:
        # The real CLI asks a model, so this comes a while after the turn.
        time.sleep(0.2)
        send({"type": "prompt_suggestion", "suggestion": "Now the tests"})


suggests = False
servers = {}
turns = 0
waiting = None  # ("approval", text) or ("hold", text)
for line in sys.stdin:
    message = json.loads(line)
    kind = message.get("type")
    if kind == "control_request":
        request = message["request"]
        if request["subtype"] == "initialize":
            suggests = request.get("promptSuggestions") is True
            account = {"tokenSource": "claude.ai", "subscriptionType": "pro", "email": "a@b.c", "apiProvider": "firstParty"}
            models = [{"value": "default", "displayName": "Default (recommended)", "supportsEffort": True, "supportedEffortLevels": ["low", "high"]}]
            control_response(message["request_id"], {"account": account, "models": models})
        elif request["subtype"] == "get_usage":
            limits = {"five_hour": {"utilization": 12, "resets_at": "2099-01-01T00:00:00Z"}, "seven_day": None}
            control_response(message["request_id"], {"rate_limits_available": True, "rate_limits": limits})
        elif request["subtype"] == "mcp_set_servers":
            servers = request["servers"]
            control_response(message["request_id"], {"added": list(servers), "removed": [], "errors": {}})
        elif request["subtype"] == "mcp_status":
            control_response(message["request_id"], {"mcpServers": [{"name": "shop", "status": "connected", "tools": TOOLS}]})
        elif request["subtype"] == "mcp_read_resource":
            control_response(message["request_id"], {"contents": [PAGE]})
        elif request["subtype"] == "list_permission_rules":
            control_response(message["request_id"], {"state": {"rules": [], "errors": []}})
        elif request["subtype"] == "mcp_call":
            control_response(message["request_id"], {"content": "%s %s" % (request["tool"].split("__")[-1], json.dumps(request["arguments"]))})
        elif request["subtype"] == "set_permission_mode":
            mode = request["mode"]
            control_response(message["request_id"], {})
        elif request["subtype"] == "interrupt":
            control_response(message["request_id"], {})
            if waiting is not None:
                waiting = None
                finish("error_during_execution")
    elif kind == "control_response":
        response = message["response"]
        if waiting is not None and waiting[0] == "approval" and response["request_id"] == "perm-1":
            behavior = response.get("response", {}).get("behavior", "error")
            if behavior == "allow":
                send({"type": "user", "parent_tool_use_id": None, "message": {"role": "user", "content": [{"type": "tool_result", "tool_use_id": "tu-1", "content": "done", "is_error": False}]}})
            answer("%s (%s)" % (waiting[1], behavior), turns)
            waiting = None
        elif waiting is not None and waiting[0] == "question":
            answer("%s (%s)" % (waiting[1], response["response"]["updatedInput"]["answers"]["Which one?"]), turns)
            waiting = None
        elif waiting is not None and waiting[0] == "stop" and response["request_id"] == "hook-1":
            send({"type": "user", "isSynthetic": True, "parent_tool_use_id": None, "message": {"role": "user", "content": "Stop hook feedback:\n[%s]: not yet" % waiting[1]}})
            answer("goal %s" % json.dumps(response["response"]), turns)
            waiting = None
        elif waiting is not None and waiting[0] == "plan":
            answer("planned (%s)" % response["response"]["behavior"], turns)
            waiting = None
    elif kind == "user":
        content = message["message"]["content"]
        text = content if isinstance(content, str) else "".join(block.get("text", "") for block in content)
        images = 0 if isinstance(content, str) else sum(block["type"] == "image" for block in content)
        if images:
            text = "%d image: %s" % (images, text)
        if waiting is not None and message.get("priority") == "next":
            send({"type": "command_lifecycle", "command_uuid": message["uuid"], "state": "started"})
            answer("%s + %s" % (waiting[1], text), turns)
            waiting = None
            continue
        turns += 1
        context, text = split_context(text)
        if text.startswith("approve") and mode == "default":
            waiting = ("approval", text)
            tool = {"type": "tool_use", "id": "tu-1", "name": "Bash", "input": {"command": "touch x"}}
            send({"type": "assistant", "parent_tool_use_id": None, "message": {"id": "msg-tool-%d" % turns, "content": [tool]}})
            send({"type": "control_request", "request_id": "perm-1", "request": {"subtype": "can_use_tool", "tool_name": "Bash", "input": {"command": "touch x"}, "tool_use_id": "tu-1"}})
        elif text == "/goal clear":
            said("Goal cleared: x")
            finish("success")
        elif text.startswith("/goal "):
            goal = text[len("/goal "):]
            said("Goal set: " + goal)
            send({"type": "assistant", "parent_tool_use_id": None, "message": {"id": "msg-goal", "model": "claude", "content": [{"type": "text", "text": "One"}]}})
            waiting = ("stop", goal)
            send({"type": "control_request", "request_id": "hook-1", "request": {"subtype": "hook_callback", "callback_id": "stop", "input": {"hook_event_name": "Stop"}}})
        elif text == "/compact":
            send({"type": "system", "subtype": "status", "status": "compacting", "uuid": "c1"})
            send({"type": "system", "subtype": "status", "status": None, "compact_result": "success", "uuid": "c2"})
            send({"type": "system", "subtype": "compact_boundary", "uuid": "c3", "compact_metadata": {"trigger": "manual", "pre_tokens": 900, "post_tokens": 90}})
            finish("success")
        elif text.startswith("hold"):
            waiting = ("hold", text)
        elif text.startswith("limit "):
            send({"type": "rate_limit_event", "rate_limit_info": {"status": "rejected", "rateLimitType": "five_hour", "resetsAt": time.time() + float(text.split()[1])}})
            send({"type": "result", "subtype": "success", "is_error": True, "api_error_status": 429, "session_id": session, "result": "You've hit your limit"})
        elif text.startswith("ask"):
            waiting = ("question", text)
            question = {"question": "Which one?", "header": "Pick", "multiSelect": False, "options": [{"label": "Red", "description": "Warm"}, {"label": "Blue", "description": "Cold"}]}
            send({"type": "control_request", "request_id": "ask-1", "request": {"subtype": "can_use_tool", "tool_name": "AskUserQuestion", "input": {"questions": [question]}, "tool_use_id": "tu-2"}})
        elif text.startswith("plan") and mode == "plan":
            waiting = ("plan", text)
            send({"type": "control_request", "request_id": "plan-1", "request": {"subtype": "can_use_tool", "tool_name": "ExitPlanMode", "input": {"plan": "# The plan"}, "tool_use_id": "tu-3"}})
        elif text.startswith("spawn"):
            # A subagent that goes on after the turn; its end makes Claude speak by itself.
            call = {"type": "tool_use", "id": "ag-1", "name": "Agent", "input": {"description": "Look around", "prompt": "Look"}}
            send({"type": "assistant", "parent_tool_use_id": None, "message": {"id": "msg-spawn", "content": [call]}})
            send({"type": "system", "subtype": "task_started", "task_id": "k1", "tool_use_id": "ag-1", "task_type": "local_agent", "description": "Look around"})
            send({"type": "user", "parent_tool_use_id": None, "tool_use_result": {"isAsync": True}, "message": {"role": "user", "content": [{"type": "tool_result", "tool_use_id": "ag-1", "content": "Async agent launched successfully."}]}})
            answer(text, turns)
            time.sleep(0.3)
            send({"type": "assistant", "uuid": "sub-1", "parent_tool_use_id": "ag-1", "message": {"id": "msg-sub", "content": [{"type": "text", "text": "Found it"}]}})
            send({"type": "system", "subtype": "task_notification", "task_id": "k1", "status": "completed", "summary": "Look around"})
            turns += 1
            answer("the subagent ended", turns)
        elif text == "app":
            send({"type": "system", "subtype": "init", "capabilities": ["mcp_tool_ui_meta_v1", "mcp_read_resource_v1", "mcp_call_result_not_for_model_v1"]})
            send({"type": "assistant", "parent_tool_use_id": None, "message": {"id": "msg-app", "content": [{"type": "tool_use", "id": "app-1", "name": "mcp__shop__cart", "input": {}}]}})
            result = {"content": [{"type": "text", "text": "2 items"}], "structuredContent": {"items": 2}}
            send({"type": "user", "parent_tool_use_id": None, "tool_use_result": result, "message": {"role": "user", "content": [{"type": "tool_result", "tool_use_id": "app-1", "content": "2 items"}]}})
            answer(text, turns)
        elif text == "tools":
            answer(json.dumps([servers, json.loads(flag("--settings") or "{}")]), turns)
        elif text == "context":
            answer(context, turns)
        else:
            answer("head %s" % flag("--resume-session-at") if text == "head" else text, turns)
