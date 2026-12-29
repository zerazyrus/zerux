//! `zerux acp-mcp-call <tool> <json>`: one call of the app's own tools from a terminal, for ACP agents
//! that take MCP servers and do not show their tools to the model, and for the scripts such an
//! agent runs. The agent's environment says where the tools are and which thread calls.

use std::io::{Read, Write};

use serde_json::{Value, json};

use crate::app_tools::UNKNOWN_TOOL;
use crate::local_servers::THREAD_ENV;

pub const ENDPOINT: &str = "ZERUX_ACP_MCP_ENDPOINT";
pub const AUTHORIZATION: &str = "ZERUX_ACP_MCP_AUTHORIZATION";
/// The full path of the `zerux` command that ships with the running app.
pub const CLI: &str = "ZERUX_ACP_MCP_CLI";
/// What belongs to one thread. An app started from its terminal must not hand these on.
pub const VARIABLES: [&str; 4] = [ENDPOINT, AUTHORIZATION, CLI, THREAD_ENV];

/// Wrongly called, before anything is sent.
const USAGE: u8 = 2;

/// Does the call and prints its result as one line, or the reason there is none; the exit code.
/// `args` starts with the command's own name. A result that is an error is the tool's answer, not a failed call.
pub fn run(args: &[String]) -> u8 {
    let (code, line) = match call(args) {
        Ok(result) => return if writeln!(std::io::stdout(), "{result}").is_ok() { 0 } else { 1 },
        Err(failed) => failed,
    };
    eprintln!("{line}");
    code
}

fn call(args: &[String]) -> Result<Value, (u8, String)> {
    let usage = |message: &str| (USAGE, message.to_owned());
    let set = |name: &str| std::env::var(name).ok().filter(|value| !value.is_empty());
    let (Some(endpoint), Some(authorization)) = (set(ENDPOINT), set(AUTHORIZATION)) else {
        return Err((USAGE, format!("acp-mcp-call requires {ENDPOINT} and {AUTHORIZATION}.")));
    };
    let [_, tool, input] = args else {
        return Err(usage("acp-mcp-call requires <tool> and <arguments-json>, or - to read it from stdin."));
    };
    let mut given = Vec::new();
    if input == "-" {
        std::io::stdin().read_to_end(&mut given).map_err(|error| (USAGE, one_line(&format!("acp-mcp-call could not read stdin: {error}"))))?;
    } else {
        given.extend_from_slice(input.as_bytes());
    }
    // PowerShell puts a byte order mark ahead of what it pipes.
    let given = given.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&given);
    let input: Value = serde_json::from_slice(given).map_err(|_| usage("acp-mcp-call arguments must be valid JSON."))?;
    if !input.is_object() {
        return Err(usage("acp-mcp-call arguments must be a JSON object."));
    }
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|error| (1, one_line(&error.to_string())))?;
    runtime.block_on(send(&endpoint, &authorization, tool, &input)).map_err(|reason| {
        let hidden = redacted(reason, token(&authorization));
        (1, one_line(&hidden))
    })
}

/// Waits as long as the tool takes: whoever runs the command can stop it.
async fn send(endpoint: &str, authorization: &str, tool: &str, input: &Value) -> Result<Value, String> {
    let failed = |reason: String| format!("acp-mcp-call {tool} failed: {reason}");
    let offline = |error: reqwest::Error| {
        let error = error.without_url();
        // The reason itself is the innermost of what it was caused by.
        let cause = std::iter::successors(std::error::Error::source(&error), |error| error.source()).last().map(|cause| format!(": {cause}"));
        failed(format!("{error}{}", cause.unwrap_or_default()))
    };
    // The tools are on this computer, where no proxy leads.
    let http = reqwest::Client::builder().no_proxy().build().map_err(offline)?;
    let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": tool, "arguments": input } });
    let request = http.post(endpoint).header("authorization", authorization).header("accept", "application/json, text/event-stream").json(&body);
    let reply = request.send().await.map_err(offline)?;
    if !reply.status().is_success() {
        return Err(failed(format!("Zerux answered with HTTP {}.", reply.status().as_u16())));
    }
    let text = reply.text().await.map_err(offline)?;
    // The answer of a tool is a stream of one event, an error plain JSON.
    let data = text.lines().find_map(|line| line.strip_prefix("data:")).unwrap_or(&text);
    let mut answer: Value = serde_json::from_str(data).map_err(|_| failed("Zerux gave no answer.".to_owned()))?;
    let error = &answer["error"];
    if error["code"] == UNKNOWN_TOOL && error["message"].as_str() == Some(&format!("Tool '{tool}' not found")) {
        return Err(format!("acp-mcp-call: Tool '{tool}' not found. This command reaches only Zerux's own tools; tools of other MCP servers are not served here."));
    }
    if !error.is_null() {
        return Err(failed(error["message"].as_str().map_or_else(|| error.to_string(), str::to_owned)));
    }
    Ok(answer["result"].take())
}

fn one_line(text: &str) -> String {
    text.split(['\r', '\n']).map(str::trim).filter(|line| !line.is_empty()).collect::<Vec<_>>().join(" ")
}

/// The secret part of an authorization.
pub fn token(authorization: &str) -> &str {
    authorization.strip_prefix("Bearer ").unwrap_or(authorization)
}

/// `text` with `token` made unreadable.
pub fn redacted(text: String, token: &str) -> String {
    if token.is_empty() || !text.contains(token) { text } else { text.replace(token, "[redacted]") }
}

/// Tells an agent that the command is there. Sent with a message, as ACP has no field for the
/// app's own instructions.
pub fn guidance() -> &'static str {
    if cfg!(windows) {
        "<zerux_tools>From the app this conversation runs in, not from the user. If you do not see the `zerux` MCP tools, or a script needs one, call them through the terminal with the JSON on stdin, as in PowerShell: `'{}' | & $env:ZERUX_ACP_MCP_CLI acp-mcp-call orchestrator_capabilities -`. Delegate with `'{\"task\":\"...\",\"target\":{\"providerInstanceId\":\"...\",\"model\":\"...\"},\"mode\":\"async\",\"clientRequestId\":\"...\"}' | & $env:ZERUX_ACP_MCP_CLI acp-mcp-call delegate_task -`. Write non-ASCII characters as `\\uXXXX`.</zerux_tools>"
    } else {
        "<zerux_tools>From the app this conversation runs in, not from the user. If you do not see the `zerux` MCP tools, or a script needs one, call them through the terminal: `\"$ZERUX_ACP_MCP_CLI\" acp-mcp-call orchestrator_capabilities '{}'`. Delegate with `\"$ZERUX_ACP_MCP_CLI\" acp-mcp-call delegate_task '{\"task\":\"...\",\"target\":{\"providerInstanceId\":\"...\",\"model\":\"...\"},\"mode\":\"async\",\"clientRequestId\":\"...\"}'`. `-` instead of the JSON reads it from stdin.</zerux_tools>"
    }
}
