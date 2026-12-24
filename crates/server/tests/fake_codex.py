#!/usr/bin/env python3
"""A scripted `codex app-server` for the server's tests: the JSON-RPC Zerux uses, with turns
whose behaviour the message picks. "approve ..." asks to run a command first; "hold ..." waits
until interrupted or steered; "ask ..." asks the user a question; "plan ..." proposes a plan in Plan mode;
"spawn ..." leaves a subagent running past the turn; "history" is answered with the messages the thread still holds, "context" with what Zerux told of the
thread; "/goal" work goes on in a second turn, which "stay" in the
objective leaves open; "app" calls a tool that shows a page, "notes" is answered with the additional context;
anything else is answered at once as "Codex: <text> @ <cwd>"."""
import json
import os
import sys
import time

if sys.argv[1:] == ["--version"]:
    print("codex-cli 9.9.9")
    sys.exit(0)

threads = {}  # Codex thread id -> cwd
configs = {}  # Codex thread id -> its config
closing = set()  # threads that refuse one resume
history = {}  # Codex thread id -> [(turn id, text)]
pending = None  # (thread id, turn id, text) of a turn waiting for an answer or a stop


def send(message):
    sys.stdout.write(json.dumps(message) + "\n")
    sys.stdout.flush()


def note(method, params):
    send({"method": method, "params": params})


def split_context(text):
    """The thread context Zerux put ahead of the message, and the message."""
    if not text.startswith("<thread_context>\n"):
        return "", text
    context, _, text = text[len("<thread_context>\n") :].partition("\n</thread_context>\n\n")
    return context, text


def answer(thread, turn, text, status="completed"):
    base = {"threadId": thread, "turnId": turn}
    reply = "Codex: %s @ %s" % (text, threads[thread])
    note("item/started", {**base, "startedAtMs": 0, "item": {"id": "a-" + turn, "type": "agentMessage", "text": ""}})
    for piece in [reply[: len(reply) // 2], reply[len(reply) // 2 :]]:
        note("item/agentMessage/delta", {**base, "itemId": "a-" + turn, "delta": piece})
    note("item/completed", {**base, "completedAtMs": 0, "item": {"id": "a-" + turn, "type": "agentMessage", "text": reply}})
    note("turn/completed", {"threadId": thread, "turn": {"id": turn, "status": status, "items": []}})


PAGE = {"uri": "ui://cart", "mimeType": "text/html;profile=mcp-app", "text": "<h1>Cart</h1>", "_meta": {"ui": {"csp": {"connectDomains": ["https://api.shop.com"]}}}}
TOOLS = {"cart": {"name": "cart", "inputSchema": {"type": "object"}, "_meta": {"ui": {"resourceUri": "ui://cart"}}, "annotations": {"readOnlyHint": True}},
         "secret": {"name": "secret", "inputSchema": {"type": "object"}, "_meta": {"ui": {"visibility": ["model"]}}}}


def goal_changed(thread, **change):
    goals[thread] = {**goals.get(thread, {"threadId": thread, "tokenBudget": None, "tokensUsed": 5, "timeUsedSeconds": 1}), **change}
    note("thread/goal/updated", {"threadId": thread, "turnId": None, "goal": goals[thread]})


def started(thread, turn):
    note("turn/started", {"threadId": thread, "turn": {"id": turn, "status": "inProgress", "items": []}})


goals = {}
turns = 0
reset = None
for line in sys.stdin:
    message = json.loads(line)
    method = message.get("method")
    params = message.get("params") or {}
    if method is None:
        # The answer to our request.
        thread, turn, text = pending
        pending = None
        if "answers" in message["result"]:
            answer(thread, turn, "%s (%s)" % (text, ", ".join(message["result"]["answers"]["q1"]["answers"])))
            continue
        decision = message["result"]["decision"]
        base = {"threadId": thread, "turnId": turn}
        command = {"id": "c-" + turn, "type": "commandExecution", "command": "touch x", "commandActions": [], "cwd": threads[thread]}
        note("item/started", {**base, "startedAtMs": 0, "item": {**command, "status": "inProgress"}})
        done = {**command, "status": "completed", "aggregatedOutput": "ok\n", "exitCode": 0} if decision == "accept" else {**command, "status": "declined"}
        note("item/completed", {**base, "completedAtMs": 0, "item": done})
        answer(thread, turn, "%s (%s)" % (text, decision))
        continue
    if "id" not in message:
        continue
    reply = {}
    if method == "account/rateLimits/read":
        reply = {"rateLimits": {"limitId": "codex", "primary": {"usedPercent": 100, "resetsAt": reset}, "secondary": None}}
    elif method == "account/read":
        account = {"type": "chatgpt", "email": "a@b.c", "planType": "plus"} if os.environ.get("FAKE_PLAN") else {"type": "apiKey"}
        reply = {"account": account, "requiresOpenaiAuth": True}
    elif method == "model/list":
        reply = {"data": [{"id": "fake-1", "model": "fake-1", "displayName": "Fake One", "isDefault": True, "hidden": False,
                           "defaultReasoningEffort": "medium",
                           "supportedReasoningEfforts": [{"reasoningEffort": "low"}, {"reasoningEffort": "medium"}]}]}
    elif method == "thread/start":
        thread = "ct%d" % (len(threads) + 1)
        threads[thread] = params["cwd"]
        configs[thread] = params["config"]
        reply = {"thread": {"id": thread}}
    elif method == "config/read":
        reply = {"config": {"mcp_servers": {"mine": {"command": "x"}}}}
    elif method == "thread/goal/get":
        reply = {"goal": goals.get(params["threadId"])}
    elif method == "thread/goal/clear":
        reply = {"cleared": goals.pop(params["threadId"], None) is not None}
        note("thread/goal/cleared", {"threadId": params["threadId"]})
    elif method == "thread/goal/set":
        thread = params["threadId"]
        goal_changed(thread, **{key: value for key, value in params.items() if key != "threadId"})
        send({"id": message["id"], "result": {"goal": goals[thread]}})
        if params.get("status") == "active" and pending is None:
            # Idle with an active goal: Codex goes on by itself.
            time.sleep(0.1)
            turns += 1
            turn = "u%d" % turns
            history.setdefault(thread, []).append((turn, "goal"))
            started(thread, turn)
            if "stay" in goals[thread]["objective"]:
                pending = (thread, turn, "goal")
            else:
                goal_changed(thread, status="complete")
                answer(thread, turn, "goal reached")
        continue
    elif method == "thread/compact/start":
        thread = params["threadId"]
        turns += 1
        turn = "u%d" % turns
        base = {"threadId": thread, "turnId": turn}
        history.setdefault(thread, []).append((turn, "compact"))
        send({"id": message["id"], "result": {}})
        started(thread, turn)
        note("item/started", {**base, "startedAtMs": 0, "item": {"id": "k-" + turn, "type": "contextCompaction"}})
        note("item/completed", {**base, "completedAtMs": 0, "item": {"id": "k-" + turn, "type": "contextCompaction"}})
        note("turn/completed", {"threadId": thread, "turn": {"id": turn, "status": "completed", "items": []}})
        continue
    elif method == "thread/unsubscribe":
        closing.add(params["threadId"])
        reply = {"status": "unsubscribed"}
    elif method == "thread/resume" and params["threadId"] in closing:
        closing.remove(params["threadId"])
        send({"id": message["id"], "error": {"code": -32600, "message": "thread %s is closing; retry" % params["threadId"]}})
        continue
    elif method == "thread/resume":
        configs[params["threadId"]] = params["config"]
        threads[params["threadId"]] = params["cwd"]
    elif method == "thread/fork":
        thread = "ct%d" % (len(threads) + 1)
        threads[thread] = params["cwd"]
        said = history[params["threadId"]]
        history[thread] = said[: [turn for turn, _ in said].index(params["lastTurnId"]) + 1]
        reply = {"thread": {"id": thread}}
    elif method == "thread/sample":
        reply = {"text": "And after " + history[params["threadId"]][-1][1] + "?"}
    elif method == "mcpServer/resource/read":
        reply = {"contents": [PAGE]}
    elif method == "mcpServerStatus/list":
        reply = {"data": [{"name": params["serverName"], "tools": TOOLS}]}
    elif method == "mcpServer/tool/call":
        reply = {"content": [{"type": "text", "text": "%s %s" % (params["tool"], json.dumps(params["arguments"]))}], "isError": False}
    elif method == "turn/steer":
        thread, turn, text = pending
        pending = None
        steer = params["input"][0]["text"]
        send({"id": message["id"], "result": {"turnId": turn}})
        note("item/completed", {"threadId": thread, "turnId": turn, "completedAtMs": 0,
                                "item": {"id": "s-" + turn, "type": "userMessage", "clientId": params["clientUserMessageId"], "content": params["input"]}})
        answer(thread, turn, "%s + %s" % (text, steer))
        continue
    elif method == "turn/start":
        turns += 1
        thread, turn = params["threadId"], "u%d" % turns
        context, text = split_context(params["input"][0]["text"] if params["input"] else "")
        history.setdefault(thread, []).append((turn, text))
        send({"id": message["id"], "result": {"turn": {"id": turn, "status": "inProgress", "items": []}}})
        if text.startswith("approve"):
            pending = (thread, turn, text)
            send({"id": 900, "method": "item/commandExecution/requestApproval",
                  "params": {"threadId": thread, "turnId": turn, "itemId": "c-" + turn, "command": "touch x", "reason": "needs write"}})
        elif text.startswith("limit "):
            reset = time.time() + float(text.split()[1])
            error = {"message": "You've hit your usage limit.", "codexErrorInfo": "usageLimitExceeded"}
            note("turn/completed", {"threadId": thread, "turn": {"id": turn, "status": "failed", "items": [], "error": error}})
        elif text.startswith("hold"):
            pending = (thread, turn, text)
        elif text.startswith("ask"):
            pending = (thread, turn, text)
            question = {"id": "q1", "header": "Pick", "question": "Which one?", "options": [{"label": "Red", "description": "Warm"}, {"label": "Blue", "description": "Cold"}]}
            send({"id": 901, "method": "item/tool/requestUserInput", "params": {"threadId": thread, "turnId": turn, "itemId": "q-" + turn, "questions": [question]}})
        elif text.startswith("plan") and params["collaborationMode"]["mode"] == "plan":
            base = {"threadId": thread, "turnId": turn}
            note("turn/plan/updated", {**base, "explanation": None, "plan": [{"step": "Read", "status": "completed"}, {"step": "Write", "status": "inProgress"}]})
            note("item/plan/delta", {**base, "itemId": "p-" + turn, "delta": "# The"})
            note("item/completed", {**base, "completedAtMs": 0, "item": {"id": "p-" + turn, "type": "plan", "text": "# The plan"}})
            answer(thread, turn, "planned")
        elif text.startswith("spawn"):
            # A subagent that goes on after the turn.
            base = {"threadId": thread, "turnId": turn}
            call = {"id": "sp-" + turn, "type": "collabAgentToolCall", "tool": "spawnAgent", "status": "completed", "prompt": "Look around", "receiverThreadIds": ["sub-1"], "agentsStates": {}}
            note("item/completed", {**base, "completedAtMs": 0, "item": call})
            answer(thread, turn, text)
            time.sleep(0.3)
            threads["sub-1"] = threads[thread]
            answer("sub-1", "su1", "Found it")
        elif text == "app":
            item = {"id": "app-" + turn, "type": "mcpToolCall", "server": "shop", "tool": "cart", "arguments": {}, "mcpAppResourceUri": "ui://cart", "status": "completed", "error": None,
                    "result": {"content": [{"type": "text", "text": "2 items"}], "structuredContent": {"items": 2}}}
            note("item/completed", {"threadId": thread, "turnId": turn, "completedAtMs": 0, "item": item})
            answer(thread, turn, text)
        elif text == "notes":
            answer(thread, turn, json.dumps(params.get("additionalContext")))
        elif text == "tools":
            answer(thread, turn, json.dumps({key: value for key, value in configs[thread].items() if "shell" not in key}))
        elif text == "context":
            answer(thread, turn, context)
        elif text == "history":
            answer(thread, turn, ", ".join(said for _, said in history[thread]))
        else:
            answer(thread, turn, text)
        continue
    elif method == "thread/revert":
        kept = history.get(params["threadId"], [])
        cut = [turn for turn, _ in kept].index(params["beforeTurnId"])
        history[params["threadId"]] = kept[:cut]
    elif method == "turn/interrupt":
        send({"id": message["id"], "result": {}})
        thread, turn, _ = pending
        pending = None
        note("turn/completed", {"threadId": thread, "turn": {"id": turn, "status": "interrupted", "items": []}})
        continue
    send({"id": message["id"], "result": reply})
