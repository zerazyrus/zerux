//! MCP apps through Claude Code: the process that ran a tool reads its page, and stays a while
//! after the turn to carry out what the page asks of the tool's server.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};

use super::cli::Cli;
use crate::app_tools::SERVER;
use crate::mcp_apps::{Refusal, call_result, page};

const CAPTURE: Duration = Duration::from_secs(20);
/// How long a tool a page calls may take.
const CALL: Duration = Duration::from_secs(10 * 60);

/// Without these, tools do not name their page and a result is one shaped for the model.
const CAPABILITIES: [&str; 3] = ["mcp_tool_ui_meta_v1", "mcp_read_resource_v1", "mcp_call_result_not_for_model_v1"];

/// Whether the CLI that sent `init`, its first message of a turn, can serve apps.
pub fn supported(init: &Value) -> bool {
    CAPABILITIES.iter().all(|needed| init["capabilities"].as_array().is_some_and(|has| has.iter().any(|one| one == needed)))
}

fn name_part(name: &str) -> String {
    name.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '_' | '-') { c } else { '_' }).collect()
}

/// What Claude's names for the tools of `server` start with.
fn prefix(server: &str) -> String {
    let mut part = name_part(server);
    if server.starts_with("claude.ai ") {
        while part.contains("__") {
            part = part.replace("__", "_");
        }
        part = part.trim_matches('_').to_owned();
    }
    format!("mcp__{part}__")
}

/// Claude's name for a tool.
pub fn tool_name(server: &str, tool: &str) -> String {
    format!("{}{}", prefix(server), name_part(tool))
}

fn tools_of(status: &Value) -> &[Value] {
    status["tools"].as_array().map_or(&[], Vec::as_slice)
}

/// Whether tool names cannot tell `server` from another: Claude reads `mcp__a__b__c` as a tool
/// of `a` even when there is an `a__b`.
fn is_ambiguous(statuses: &[Value], server: &str) -> bool {
    let own = prefix(server);
    statuses.iter().filter_map(|status| status["name"].as_str()).filter(|name| *name != server).map(prefix).any(|other| other.starts_with(&own) || own.starts_with(&other))
}

/// The server and tool Claude calls `name`, when only one can be meant.
fn find<'a>(statuses: &'a [Value], name: &str) -> Option<(&'a str, &'a Value)> {
    let connected = statuses.iter().filter(|status| status["status"] == "connected").filter_map(|status| Some((status["name"].as_str()?, status)));
    let mut matches = connected.flat_map(|(server, status)| tools_of(status).iter().map(move |tool| (server, tool))).filter(|(server, tool)| tool["name"].as_str().is_some_and(|tool| tool_name(server, tool) == name));
    let found = matches.next()?;
    (matches.next().is_none() && !is_ambiguous(statuses, found.0)).then_some(found)
}

async fn statuses(cli: &Cli) -> Result<Vec<Value>, String> {
    let mut answer = cli.request(json!({ "subtype": "mcp_status" })).await?;
    match answer["mcpServers"].take() {
        Value::Array(statuses) => Ok(statuses),
        _ => Err("Claude listed no MCP servers.".to_owned()),
    }
}

async fn read(cli: &Cli, server: &str, uri: &str, limit: Duration) -> Result<Value, String> {
    cli.request_within(json!({ "subtype": "mcp_read_resource", "serverName": server, "uri": uri }), limit).await
}

/// The output of the row for a call of tool `name` that answered `result`, when the tool shows
/// an app.
pub async fn shown(cli: &Cli, name: &str, result: &Value, data_dir: &Path, thread_id: &str) -> Option<Value> {
    if !name.starts_with("mcp__") || name.starts_with(&prefix(SERVER)) || !cli.serves_apps() {
        return None;
    }
    let capture = async {
        let statuses = statuses(cli).await?;
        let Some((server, tool)) = find(&statuses, name) else { return Ok(None) };
        let (Some(uri), Some(tool)) = (page::resource_uri(&tool["_meta"]), tool["name"].as_str()) else { return Ok(None) };
        let answer = read(cli, server, uri, CAPTURE).await?;
        Ok::<_, String>(page::keep(data_dir, thread_id, server, tool, uri, &answer["contents"]))
    };
    let app = match tokio::time::timeout(CAPTURE, capture).await {
        Ok(Ok(app)) => app?,
        Ok(Err(error)) => {
            eprintln!("[claude] the page of {name}: {error}");
            return None;
        }
        Err(_) => {
            eprintln!("[claude] the page of {name}: no answer in time");
            return None;
        }
    };
    cli.keep_for_apps();
    Some(page::output(app, call_result(result)))
}

/// Whether a rule of the user's with one of `behaviors` may be about an MCP tool. Claude also
/// matches rules against names it does not list, so any that could is taken to.
fn may_cover(rules: &[Value], behaviors: &[&str]) -> bool {
    rules.iter().any(|rule| {
        let name = rule["rule"].as_str().unwrap_or_default().split('(').next().unwrap_or_default();
        rule["behavior"].as_str().is_some_and(|behavior| behaviors.contains(&behavior)) && rule["notInEffect"] != true && (name.starts_with("mcp__") || name.contains('*'))
    })
}

/// A tool as MCP describes it. Without `rules`, or with one that asks, it is not called read-only,
/// so the user is asked first.
fn described(tool: &Value, rules: Option<&[Value]>) -> Value {
    let hints = &tool["annotations"];
    let unasked = rules.is_some_and(|rules| !may_cover(rules, &["ask", "deny"]));
    let mut annotations = json!({});
    for (key, hint) in [("readOnlyHint", &hints["readOnly"]), ("destructiveHint", &hints["destructive"]), ("openWorldHint", &hints["openWorld"])] {
        if hint.is_boolean() && (key != "readOnlyHint" || *hint == false || unasked) {
            annotations[key] = hint.clone();
        }
    }
    // Claude does not tell the schema; a page expects one.
    let mut described = json!({ "name": tool["name"], "inputSchema": { "type": "object" }, "annotations": annotations });
    for key in ["description", "_meta"] {
        if !tool[key].is_null() {
            described[key] = tool[key].clone();
        }
    }
    described
}

pub struct Connection(pub Arc<Cli>);

impl Connection {
    /// The servers now, when `server` can be told from the others.
    async fn statuses(&self, server: &str) -> Result<Vec<Value>, Refusal> {
        self.0.keep_for_apps();
        let statuses = statuses(&self.0).await?;
        if is_ambiguous(&statuses, server) {
            return Err(Refusal::Failed("Another MCP server's tool names overlap this app's server.".to_owned()));
        }
        Ok(statuses)
    }

    async fn rules(&self) -> Result<Vec<Value>, String> {
        let answer = self.0.request(json!({ "subtype": "list_permission_rules" })).await?;
        let state = &answer["state"];
        // Rules of a settings file Claude could not read are missing from the list.
        if state["errors"].as_array().is_some_and(|errors| !errors.is_empty()) {
            return Err("Claude skipped a settings file.".to_owned());
        }
        state["rules"].as_array().cloned().ok_or_else(|| "Claude listed no rules.".to_owned())
    }

    pub async fn tools(&self, server: &str) -> Result<Vec<Value>, Refusal> {
        let statuses = self.statuses(server).await?;
        let rules = self.rules().await.ok();
        let status = statuses.iter().find(|status| status["name"] == server);
        Ok(status.map(tools_of).unwrap_or_default().iter().map(|tool| described(tool, rules.as_deref())).collect())
    }

    pub async fn call(&self, server: &str, tool: &str, arguments: &Value) -> Result<Value, Refusal> {
        let statuses = self.statuses(server).await?;
        let name = tool_name(server, tool);
        let same = statuses.iter().filter(|status| status["name"] == server).flat_map(tools_of).filter(|other| other["name"].as_str().is_some_and(|other| tool_name(server, other) == name));
        if same.count() > 1 {
            return Err(Refusal::Failed(format!("Claude calls two tools of the server {name}.")));
        }
        // This way around Claude's own permission check, its deny rules are kept here.
        if may_cover(&self.rules().await?, &["deny"]) {
            return Err(Refusal::Failed(format!("A deny rule of Claude's may cover {name}.")));
        }
        let result = self.0.request_within(json!({ "subtype": "mcp_call", "tool": name, "arguments": arguments, "result_not_for_model": true }), CALL).await;
        self.0.keep_for_apps();
        Ok(result?)
    }

    pub async fn read(&self, server: &str, uri: &str) -> Result<Value, Refusal> {
        self.statuses(server).await?;
        Ok(read(&self.0, server, uri, CALL).await?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(name: &str, tools: &[&str]) -> Value {
        json!({ "name": name, "status": "connected", "tools": tools.iter().map(|tool| json!({ "name": tool })).collect::<Vec<_>>() })
    }

    #[test]
    fn a_tool_is_found_only_when_one_server_can_be_meant() {
        assert_eq!(tool_name("claude.ai My  Shop", "add.item"), "mcp__claude_ai_My_Shop__add_item");
        let shops = [status("shop", &["cart", "a.b", "a_b"]), status("other", &["cart"])];
        assert_eq!(find(&shops, "mcp__shop__cart").map(|(server, tool)| (server, tool["name"].as_str())), Some(("shop", Some("cart"))));
        assert_eq!(find(&shops, "mcp__shop__a_b"), None);
        assert_eq!(find(&[status("a", &["b__c"]), status("a__b", &["c"])], "mcp__a__b__c"), None);
        assert_eq!(find(&[status("a", &["c"]), status("a__b", &["d"])], "mcp__a__c"), None);
    }

    #[test]
    fn a_rule_that_may_be_about_the_tool_asks_first() {
        let tool = json!({ "name": "cart", "annotations": { "readOnly": true } });
        let hint = |rules: Option<&[Value]>| described(&tool, rules)["annotations"]["readOnlyHint"].clone();
        let rule = |behavior: &str, rule: &str, off: bool| [json!({ "behavior": behavior, "rule": rule, "notInEffect": off })];
        assert_eq!((hint(None), hint(Some(&[]))), (Value::Null, json!(true)));
        assert_eq!((hint(Some(&rule("ask", "mcp__shop", false))), hint(Some(&rule("deny", "*", false)))), (Value::Null, Value::Null));
        for harmless in [rule("allow", "mcp__shop", false), rule("deny", "Bash(rm *)", false), rule("deny", "mcp__shop", true)] {
            assert_eq!(hint(Some(&harmless)), json!(true));
        }
    }
}
