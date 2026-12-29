//! `zerux acp-mcp-call` as the scripts of an ACP agent use it: the real command, against a server
//! that runs the stand-in agent.

#[path = "../../crates/server/tests/common/mod.rs"]
mod common;

use std::io::Write;
use std::process::{Command, Output, Stdio};

use common::*;
use serde_json::{Value, json};

const CLI: &str = env!("CARGO_BIN_EXE_zerux-cli");

/// What the agent's child process runs. It keeps its variables for the test, and prints them.
const SCRIPT: &str = r#"
import json, os, subprocess, sys
env = {name: os.environ.get(name) for name in ["ZERUX_ACP_MCP_ENDPOINT", "ZERUX_ACP_MCP_AUTHORIZATION", "ZERUX_ACP_MCP_CLI", "ZERUX_THREAD_ID"]}
with open(os.path.join(os.environ["FAKE_ACP_HOME"], env["ZERUX_THREAD_ID"] + ".env"), "w") as file:
    json.dump(env, file)
def call(tool, arguments, stdin=None):
    done = subprocess.run([env["ZERUX_ACP_MCP_CLI"], "acp-mcp-call", tool, arguments], input=stdin, capture_output=True)
    return [done.returncode, done.stdout.decode(), done.stderr.decode()]
rename = json.dumps({"projectId": "p1", "title": "Từ " + env["ZERUX_THREAD_ID"]}, ensure_ascii=False)
print(json.dumps({
    "read": call("zerux_project_read", '{"projectId":"p1"}'),
    "piped": call("zerux_project_update", "-", b"\xef\xbb\xbf" + rename.encode()),
    "unknown": call("nothing", "{}"),
    "told": "<zerux_tools>" in sys.argv[1],
    "leak": env["ZERUX_ACP_MCP_AUTHORIZATION"],
}))
"#;

async fn say(ws: &mut Socket, thread: &str, at: usize, mode: &str) -> Value {
    let (id, selection) = (format!("{thread}-{at}"), json!({ "instanceId": "fake", "model": "big" }));
    if at == 0 {
        let launch = json!({
            "commandId": id, "projectId": "p1", "threadId": thread, "title": "T", "modelSelection": selection, "runtimeMode": mode, "interactionMode": "default",
            "workspaceStrategy": { "type": "root" }, "initialMessage": { "messageId": id, "text": "script", "attachments": [] },
        });
        ok(ws, 20, "orchestration.launchThread", launch).await;
    } else {
        let command = json!({
            "type": "message.dispatch", "commandId": id, "threadId": thread, "messageId": id, "text": "script", "attachments": [], "dispatchMode": { "type": "start-immediately" },
            "modelSelection": selection, "createdBy": "user", "creationSource": "web",
        });
        ok(ws, 21, "orchestration.dispatchCommand", command).await;
    }
    until(ws, thread, "answered", |p| run(p, at) == "completed").await
}

fn said(projection: &Value) -> Value {
    let message = projection["messages"].as_array().unwrap().iter().rfind(|message| message["role"] == "assistant").unwrap();
    serde_json::from_str(message["text"].as_str().unwrap()).unwrap()
}

fn cli(env: &[(&str, &str)], args: &[&str], stdin: &[u8]) -> Output {
    let mut command = Command::new(CLI);
    for name in zerux_server::acp_mcp_call::VARIABLES {
        command.env_remove(name);
    }
    let mut child = command.arg("acp-mcp-call").args(args).envs(env.iter().copied()).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    // One that refuses its arguments may not read this.
    let _ = child.stdin.take().unwrap().write_all(stdin);
    child.wait_with_output().unwrap()
}

/// The exit code and the one line of a call that failed.
fn failed(out: Output) -> (Option<i32>, String) {
    let line = String::from_utf8(out.stderr).unwrap();
    assert!(out.stdout.is_empty() && line.lines().count() == 1, "{line}");
    (out.status.code(), line.trim_end().to_owned())
}

#[tokio::test(flavor = "multi_thread")]
async fn scripts_of_an_acp_agent_call_the_tools_as_their_thread() {
    let Setup { mut ws, root, _server, _dir, .. } = setup().await;
    let home = root.join("acp");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(home.join("signed-in"), "").unwrap();
    std::fs::write(home.join("script.py"), SCRIPT).unwrap();
    let fake = json!({
        "driver": "acpRegistry", "config": { "source": "local", "commandPath": common::fake("fake_acp.py") },
        "environment": [
            { "name": "FAKE_ACP_HOME", "value": home, "sensitive": false }, { "name": "ZERUX_ACP_MCP_CLI", "value": CLI, "sensitive": false },
            // Not the user's to set.
            { "name": "ZERUX_THREAD_ID", "value": "other", "sensitive": false },
        ],
    });
    ok(&mut ws, 3, "server.updateSettings", json!({ "patch": { "providerInstances": { "fake": fake } } })).await;

    let done = say(&mut ws, "one", 0, "full-access").await;
    let one = said(&done);
    let env: Value = serde_json::from_str(&std::fs::read_to_string(home.join("one.env")).unwrap()).unwrap();
    assert_eq!((env["ZERUX_THREAD_ID"].as_str(), env["ZERUX_ACP_MCP_CLI"].as_str()), (Some("one"), Some(CLI)));
    let (endpoint, authorization) = (env["ZERUX_ACP_MCP_ENDPOINT"].as_str().unwrap(), env["ZERUX_ACP_MCP_AUTHORIZATION"].as_str().unwrap());
    // The agent printed the token, in two parts, and the thread does not have it.
    let token = authorization.strip_prefix("Bearer one.").unwrap();
    assert_eq!(one["leak"], "Bearer [redacted]");
    assert!(!done.to_string().contains(token));

    let result = |call: &Value| -> Value {
        assert_eq!((&call[0], &call[2]), (&json!(0), &json!("")), "{call}");
        assert_eq!(call[1].as_str().unwrap().lines().count(), 1);
        serde_json::from_str(call[1].as_str().unwrap()).unwrap()
    };
    let text = |result: &Value| -> String { result["content"][0]["text"].as_str().unwrap().to_owned() };
    assert_eq!(serde_json::from_str::<Value>(&text(&result(&one["read"]))).unwrap()["title"], "Demo");
    let renamed = result(&one["piped"]);
    assert!(renamed.get("isError").is_none());
    assert_eq!(serde_json::from_str::<Value>(&text(&renamed)).unwrap()["title"], "Từ one");
    assert_eq!((&one["unknown"][0], &one["unknown"][1]), (&json!(1), &json!("")));
    assert!(one["unknown"][2].as_str().unwrap().starts_with("acp-mcp-call: Tool 'nothing' not found."));

    // Another thread calls as itself, and a refusal is an answer of the tool.
    let other = said(&say(&mut ws, "two", 0, "approval-required").await);
    let refused = result(&other["piped"]);
    assert_eq!(refused["isError"], true);
    assert!(text(&refused).contains("full-access/default"), "{refused}");

    // A session is told of the command once.
    let again = said(&say(&mut ws, "one", 1, "full-access").await);
    assert_eq!((&one["told"], &other["told"], &again["told"]), (&json!(true), &json!(true), &json!(false)));

    let env = [("ZERUX_ACP_MCP_ENDPOINT", endpoint), ("ZERUX_ACP_MCP_AUTHORIZATION", authorization)];
    assert_eq!(failed(cli(&[], &["zerux_project_list", "{}"], b"")), (Some(2), "acp-mcp-call requires ZERUX_ACP_MCP_ENDPOINT and ZERUX_ACP_MCP_AUTHORIZATION.".to_owned()));
    let usage = "acp-mcp-call requires <tool> and <arguments-json>, or - to read it from stdin.";
    assert_eq!(failed(cli(&env, &["zerux_project_list"], b"")), (Some(2), usage.to_owned()));
    assert_eq!(failed(cli(&env, &["zerux_project_list", "{"], b"")), (Some(2), "acp-mcp-call arguments must be valid JSON.".to_owned()));
    assert_eq!(failed(cli(&env, &["zerux_project_list", "-"], b"")), (Some(2), "acp-mcp-call arguments must be valid JSON.".to_owned()));
    assert_eq!(failed(cli(&env, &["zerux_project_list", "[]"], b"")), (Some(2), "acp-mcp-call arguments must be a JSON object.".to_owned()));
    // Nobody listens on the port, or the token is not one of this server.
    let (code, line) = failed(cli(&[("ZERUX_ACP_MCP_ENDPOINT", "http://127.0.0.1:9/mcp"), env[1]], &["zerux_project_list", "{}"], b""));
    assert!(code == Some(1) && line.starts_with("acp-mcp-call zerux_project_list failed: ") && !line.contains(token), "{line}");
    let forged = authorization.replace("one.", "two.");
    let (code, line) = failed(cli(&[env[0], ("ZERUX_ACP_MCP_AUTHORIZATION", &forged)], &["zerux_project_list", "{}"], b""));
    assert_eq!((code, line.as_str()), (Some(1), "acp-mcp-call zerux_project_list failed: Zerux answered with HTTP 401."));
}
