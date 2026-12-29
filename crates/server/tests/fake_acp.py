#!/usr/bin/env python3
"""A scripted ACP agent for the server's tests. Sessions are kept in the folder FAKE_ACP_HOME.
What a prompt says picks the turn: "approve" runs a command in a terminal after asking, "form"
asks the user a question, "propose" asks to carry out a plan as OMP does, "arguments" tells what
it was started with, "script" at the start is answered in two parts with what `script.py` in that
folder prints, "hold" waits until it is cancelled; anything else is answered with the session's
settings and what was sent, after a thought, a plan and a file change.

With FAKE_ACP_NEXT it keeps a Google sign-in in a file where `agy` does, and signs in to the one in
that file. "whoami" tells the account it runs on, "renew" holds and then saves its sign-in again; one
of an account whose name starts with "dead" does not work."""
import json
import os
import subprocess
import sys

home = os.environ["FAKE_ACP_HOME"]
signed = os.path.join(home, "signed-in")
following = os.environ.get("FAKE_ACP_NEXT")
login = None
if following:
    user = os.environ["USERPROFILE" if os.name == "nt" else "HOME"]
    folder = sys.argv[sys.argv.index("--gemini-dir") + 1] if "--gemini-dir" in sys.argv else os.path.join(user, ".gemini")
    signed = os.path.join(folder, "antigravity-cli", "antigravity-oauth-token")
    if os.path.exists(signed):
        with open(signed) as file:
            login = file.read()


def email():
    return json.loads(login)["id_token_email"]


def keep_login():
    os.makedirs(os.path.dirname(signed), exist_ok=True)
    with open(signed, "w") as file:
        file.write(login)


if sys.argv[-1] == "login":
    if input("code? ") != "1234":
        sys.exit(1)
    open(signed, "w").close()
    print("welcome")
    sys.exit(0)

if sys.argv[1:] == ["auth", "import", "-"]:
    keys = {c["provider"]: c["credential"]["key"] for c in json.load(sys.stdin)["credentials"]}
    with open(signed, "w") as file:
        json.dump(keys, file)
    sys.exit(0)

if sys.argv[1:] == ["auth", "export"]:
    with open(signed) as file:
        print(json.dumps({"credentials": [{"provider": p, "credential": {"type": "api_key", "key": k}} for p, k in json.load(file).items()]}))
    sys.exit(0)

if sys.argv[1:2] == ["-p"]:
    # One question answered as JSON of the schema asked for, as long as no tool can run.
    given = lambda flag: open(sys.argv[sys.argv.index(flag) + 1]).read()
    if "always-ask" not in given("--config") or "User message:" not in sys.stdin.read():
        sys.exit(1)
    model = next(arg for arg in sys.argv if arg.startswith("--model="))
    print(json.dumps({key: "%s by %s" % (key, model[8:]) for key in json.loads(given("--output-schema"))["required"]}))
    sys.exit(0)

calls = 0


def send(message):
    sys.stdout.write(json.dumps({"jsonrpc": "2.0", **message}) + "\n")
    sys.stdout.flush()


def update(session, sort, **fields):
    send({"method": "session/update", "params": {"sessionId": session, "update": {"sessionUpdate": sort, **fields}}})


def ask(method, params):
    """The client's answer to a request."""
    global calls
    calls += 1
    send({"id": f"a{calls}", "method": method, "params": params})
    while True:
        message = json.loads(sys.stdin.readline())
        if message.get("id") == f"a{calls}" and "method" not in message:
            return message["result"] if "result" in message else {"error": message["error"]["message"]}


def path(session):
    return os.path.join(home, session + ".json")


def save(session, state):
    with open(path(session), "w") as file:
        json.dump(state, file)


def load(session):
    with open(path(session)) as file:
        return json.load(file)


def text(value):
    return {"type": "text", "text": value}


def settings(state):
    with open(signed) as file:
        gateway = [] if following else [vendor + "/m" for vendor in json.loads(file.read() or "{}")]
    choice = lambda values: [{"value": v, "name": v.title()} for v in values]
    return {
        "configOptions": [
            {"id": "model", "name": "Model", "category": "model", "type": "select", "currentValue": state["model"], "options": choice(["small", "big"] + gateway)},
            {"id": "effort", "name": "Effort", "category": "thought_level", "type": "select", "currentValue": state["effort"], "options": choice(["low", "high"])},
        ],
        "modes": {"currentModeId": state["mode"], "availableModes": [{"id": "code", "name": "Code"}, {"id": "plan", "name": "Plan"}, {"id": "auto", "name": "Auto"}, {"id": "default", "name": "Default"}]},
    }


def prompt(session, state, said):
    if said.startswith("script"):
        # Bytes, as Windows has its own idea of the encoding.
        printed = subprocess.run([sys.executable, os.path.join(home, "script.py"), said], stdout=subprocess.PIPE, check=True).stdout.decode()
        middle = printed.index('"leak"') + 30
        update(session, "agent_message_chunk", content=text(printed[:middle]))
        return printed[middle:]
    if "approve" in said:
        call = {"toolCallId": "run", "title": "`echo hi`", "kind": "execute", "status": "pending", "rawInput": {"command": "echo hi"}}
        update(session, "tool_call", **call)
        options = [{"optionId": "yes", "name": "Allow", "kind": "allow_once"}, {"optionId": "no", "name": "Reject", "kind": "reject_once"}]
        outcome = ask("session/request_permission", {"sessionId": session, "toolCall": call, "options": options})["outcome"]
        if outcome.get("optionId") != "yes":
            update(session, "tool_call_update", toolCallId="run", status="failed")
            return outcome["optionId"]
        terminal = ask("terminal/create", {"sessionId": session, "command": "echo", "args": ["hi"]})["terminalId"]
        update(session, "tool_call_update", toolCallId="run", status="in_progress", content=[{"type": "terminal", "terminalId": terminal}])
        ended = ask("terminal/wait_for_exit", {"sessionId": session, "terminalId": terminal})
        ask("terminal/release", {"sessionId": session, "terminalId": terminal})
        update(session, "tool_call_update", toolCallId="run", status="completed")
        return f"exit {ended['exitCode']}"
    if "form" in said:
        schema = {"type": "object", "properties": {"color": {"type": "string", "title": "Color", "enum": ["red", "blue"]}}, "required": ["color"]}
        return json.dumps(ask("elicitation/create", {"sessionId": session, "mode": "form", "message": "Pick one", "requestedSchema": schema}))
    if "propose" in said:
        update(session, "tool_call", toolCallId="propose", title="$ propose a", kind="execute", status="pending", rawInput={"command": "propose a"})
        schema = {"type": "object", "properties": {"value": {"type": "string", "enum": ["Approve and execute", "Refine plan"]}}, "required": ["value"]}
        answer = ask("elicitation/create", {"sessionId": session, "mode": "form", "message": 'Approve plan "a" and start implementation?\n\n1. Do it\n', "requestedSchema": schema})
        update(session, "tool_call_update", toolCallId="propose", status="failed")
        return None if answer == {"action": "cancel"} else json.dumps(answer)
    if "arguments" in said:
        return " ".join(sys.argv[1:]) + " " + state["mode"]
    if "whoami" in said:
        return email()
    if "renew" in said:
        update(session, "agent_message_chunk", content=text("holding"))
        while json.loads(sys.stdin.readline()).get("method") != "session/cancel":
            pass
        keep_login()
        return None
    if "hold" in said:
        update(session, "agent_message_chunk", content=text("holding"))
        while json.loads(sys.stdin.readline()).get("method") != "session/cancel":
            pass
        return None
    update(session, "agent_thought_chunk", content=text("Hmm"))
    update(session, "plan", entries=[{"content": "Look", "status": "completed"}, {"content": "Act", "status": "in_progress"}])
    update(session, "tool_call", toolCallId="edit", title="Edit a.txt", kind="edit", status="completed", content=[{"type": "diff", "path": "a.txt", "oldText": "a\nb\n", "newText": "a\nc\n"}])
    return f"{state['model']} {state['effort']} {state['mode']} {len(state['said'])}: {said}"


for line in sys.stdin:
    message = json.loads(line)
    if "id" not in message or "method" not in message:
        continue
    method, params = message["method"], message.get("params", {})
    session = params.get("sessionId")
    error = result = None
    if method == "initialize":
        result = {
            "protocolVersion": 1,
            "agentInfo": {"name": "fake", "version": "1.2.3"},
            "authMethods": [{"id": "terminal", "name": "In the terminal", "type": "terminal", "args": ["login"]}] if not following else [{"id": "oauth-personal", "name": "Google"}],
            "agentCapabilities": {"loadSession": True, "auth": {"logout": {}}, "providers": {}, "sessionCapabilities": {"list": {}, "delete": {}}},
        }
    elif method == "logout":
        os.remove(signed)
        result = {}
    elif method == "authenticate":
        # As `agy` does, it is content with the account it has.
        if not login:
            with open(following) as file:
                login = file.read()
            keep_login()
        result = {}
    elif not (login and not email().startswith("dead") if following else os.path.exists(signed)):
        error = {"code": -32000, "message": "Authentication required"}
    elif method == "session/new":
        # Several of these agents run at once, on the same folder.
        session = f"s{os.getpid()}-{len(os.listdir(home))}"
        state = {"model": "small", "effort": "low", "mode": "code", "said": [], "servers": [s["name"] for s in params["mcpServers"]]}
        save(session, state)
        result = {"sessionId": session, **settings(state)}
    elif method == "session/load":
        state = load(session)
        for said, answered in state["said"]:
            update(session, "user_message_chunk", content=text(said))
            update(session, "agent_message_chunk", content=text(answered))
        result = settings(state)
    elif method == "session/list":
        names = sorted(name[:-5] for name in os.listdir(home) if name.endswith(".json"))
        result = {"sessions": [{"sessionId": name, "cwd": params["cwd"], "title": name} for name in names]}
    elif method == "session/delete":
        os.remove(path(session))
        result = {}
    elif method in ("session/set_config_option", "session/set_mode"):
        state = load(session)
        if method == "session/set_mode":
            state["mode"] = params["modeId"]
        else:
            state[params["configId"]] = params["value"]
        save(session, state)
        result = {"configOptions": settings(state)["configOptions"]} if "configId" in params else {}
    elif method == "providers/list":
        result = {"providers": [{"providerId": "main", "supported": ["openai"], "required": True, "current": {"apiType": "openai", "baseUrl": "https://api.test"}}]}
    elif method == "session/prompt":
        state = load(session)
        said = "".join(part.get("text", "") for part in params["prompt"])
        answered = prompt(session, state, said)
        if answered is not None:
            update(session, "agent_message_chunk", content=text(answered))
            state["said"].append([said, answered])
            save(session, state)
        result = {"stopReason": "cancelled" if answered is None else "end_turn"}
    else:
        error = {"code": -32601, "message": "no " + method}
    send({"id": message["id"], **({"error": error} if error else {"result": result})})
    if method == "session/new":
        update(session, "available_commands_update", availableCommands=[{"name": "review", "description": "Reviews"}])
