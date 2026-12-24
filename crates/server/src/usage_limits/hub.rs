//! A CLIProxyAPI hub: it holds the sign-ins of several Codex, Claude and Grok accounts, and asks
//! their makers for us how much of each is used. Its answers may hold
//! credentials, so an error only names the kind of failure.

use std::time::Duration;

use futures_util::StreamExt;
use reqwest::Method;
use serde_json::{Value, json};
use url::Url;
use uuid::Uuid;

use super::{claude, codex, limits, unavailable, window};
use crate::codex::plan_label as codex_plan;

const TIMEOUT: Duration = Duration::from_secs(15);
/// For what the bars can do without.
const EXTRA_TIMEOUT: Duration = Duration::from_secs(2);
const CODEX: &str = "https://chatgpt.com/backend-api/wham";
const CLAUDE: &str = "https://api.anthropic.com/api/oauth/usage";
const GROK: &str = "https://cli-chat-proxy.grok.com/v1/billing?format=credits";
const GROK_VERSION: &str = "1.0.77";
/// Fixed, so that a retry from it spends no second credit.
const REDEEM: Uuid = Uuid::from_u128(0x6f1c2a9e_2d4b_4c1e_9a7f_3b8d5e0c1a42);

pub struct Hub {
    base: Url,
    key: String,
    http: reqwest::Client,
}

fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value[key].as_str().map(str::trim).filter(|text| !text.is_empty())
}

/// The agent whose accounts the hub calls `provider`.
fn driver(provider: &str) -> Option<&'static str> {
    match provider {
        "codex" => Some("codex"),
        "claude" => Some("claudeAgent"),
        "xai" => Some("cursor"),
        _ => None,
    }
}

fn headers(account: &Value) -> Value {
    match account["provider"].as_str() {
        Some("codex") => {
            let mut headers = json!({ "Authorization": "Bearer $TOKEN$", "Content-Type": "application/json", "OpenAI-Beta": "codex-1", "Originator": "Codex Desktop" });
            if let Some(workspace) = text(&account["id_token"], "chatgpt_account_id") {
                headers["Chatgpt-Account-Id"] = json!(workspace);
            }
            headers
        }
        // Without the user agent of Claude Code the address answers 429.
        Some("claude") => json!({ "Authorization": "Bearer $TOKEN$", "anthropic-beta": "oauth-2025-04-20", "User-Agent": "claude-code/2.1.273" }),
        _ => json!({ "Authorization": "Bearer $TOKEN$", "x-xai-token-auth": "xai-grok-cli", "x-grok-client-version": GROK_VERSION, "User-Agent": format!("grok-cli/{GROK_VERSION}") }),
    }
}

fn unreadable() -> String {
    "The hub could not read this account's usage.".to_owned()
}

/// ChatGPT's `wham/usage`, whose names differ from those of Codex's own protocol.
fn codex_usage(usage: &Value, plan: Option<&str>) -> Value {
    let window = |key: &str| {
        let window = &usage["rate_limit"][key];
        let mut told = json!({ "usedPercent": window["used_percent"], "resetsAt": window["reset_at"] });
        if let Some(seconds) = window["limit_window_seconds"].as_f64() {
            told["windowDurationMins"] = json!(seconds / 60.0);
        }
        told
    };
    codex(&json!({ "rateLimits": { "planType": plan, "primary": window("primary_window"), "secondary": window("secondary_window") } }))
}

fn grok_usage(usage: &Value) -> Value {
    let period = &usage["config"]["currentPeriod"];
    let (kind, label) = match period["type"].as_str().map(|kind| kind.trim_start_matches("USAGE_PERIOD_TYPE_")) {
        Some("WEEKLY") => ("weekly", "Weekly"),
        Some("MONTHLY") => ("monthly", "Monthly"),
        _ => ("other", "Subscription"),
    };
    let at = |key: &str| chrono::DateTime::parse_from_rfc3339(period[key].as_str()?).ok();
    let minutes = at("start").zip(at("end")).map(|(start, end)| (end - start).num_minutes()).filter(|minutes| *minutes > 0);
    // Grok leaves out a share of zero.
    let used = usage["config"]["creditUsagePercent"].as_f64().or((kind != "other" && minutes.is_some()).then_some(0.0));
    limits(used.map(|used| window("subscription", kind, label, used, super::iso_of(&period["end"]), minutes.map(|m| m as u64))).into_iter().collect())
}

impl Hub {
    pub fn new(address: &str, key: String, http: reqwest::Client) -> Result<Hub, String> {
        let mut base = Url::parse(address).ok().filter(|url| matches!(url.scheme(), "http" | "https")).ok_or("The hub URL is not valid.")?;
        base.set_path(&format!("{}/", bare_path(base.path())));
        base.set_query(None);
        base.set_fragment(None);
        Ok(Hub { base, key, http })
    }

    async fn management(&self, path: &str, body: Option<Value>, timeout: Duration) -> Result<Value, String> {
        let url = self.base.join(&format!("v0/management/{path}")).map_err(|_| "The hub URL is not valid.")?;
        let mut request = self.http.request(if body.is_some() { Method::POST } else { Method::GET }, url).bearer_auth(&self.key).timeout(timeout);
        if let Some(body) = body {
            request = request.json(&body);
        }
        let failed = |error: reqwest::Error| if error.is_timeout() { "The hub did not answer within 15 seconds." } else { "The hub management request failed." };
        let response = request.send().await.map_err(failed)?;
        if !response.status().is_success() {
            return Err(format!("The hub answered with HTTP {}.", response.status().as_u16()));
        }
        Ok(response.json().await.map_err(failed)?)
    }

    async fn files(&self) -> Result<Vec<Value>, String> {
        let answer = self.management("auth-files", None, TIMEOUT).await?;
        answer["files"].as_array().cloned().ok_or_else(|| "The hub could not list accounts.".to_owned())
    }

    /// Has the hub send a request with the account's token.
    async fn call(&self, account: &Value, url: &str, data: Option<Value>, timeout: Duration) -> Result<Value, String> {
        let mut body = json!({ "auth_index": account["auth_index"], "method": if data.is_some() { "POST" } else { "GET" }, "url": url, "header": headers(account) });
        if let Some(data) = data {
            body["data"] = json!(data.to_string());
        }
        let answer = self.management("api-call", Some(body), timeout).await?;
        match answer["status_code"].as_u64() {
            Some(200..300) => answer["body"].as_str().and_then(|body| serde_json::from_str(body).ok()).ok_or_else(unreadable),
            Some(status) => Err(format!("The provider refused the hub request (HTTP {status}).")),
            None => Err(unreadable()),
        }
    }

    /// The banked resets of a Codex account, the first to expire first.
    async fn credits(&self, account: &Value) -> Option<Vec<(String, String)>> {
        let answer = self.call(account, &format!("{CODEX}/rate-limit-reset-credits"), None, EXTRA_TIMEOUT).await.ok()?;
        let now = crate::threads::now();
        let open = answer["credits"].as_array()?.iter().filter(|credit| credit["reset_type"] == "codex_rate_limits" && credit["status"] == "available");
        let mut open: Vec<(String, String)> = open.filter_map(|credit| Some((super::iso_of(&credit["expires_at"])?, credit["id"].as_str()?.to_owned()))).filter(|(at, _)| *at > now).collect();
        open.sort();
        Some(open)
    }

    async fn usage(&self, account: &Value) -> Result<(Option<String>, Value), String> {
        match account["provider"].as_str() {
            Some("codex") => {
                let address = format!("{CODEX}/usage");
                let (usage, credits) = tokio::join!(self.call(account, &address, None, TIMEOUT), self.credits(account));
                let usage = usage?;
                let plan = text(&usage, "plan_type").or_else(|| text(&account["id_token"], "plan_type")).or_else(|| text(&account["id_token"], "chatgpt_plan_type"));
                let mut limits = codex_usage(&usage, plan);
                if let Some(credits) = credits {
                    limits["resetCredits"] = json!({ "availableCount": credits.len() });
                    if let Some((expires, id)) = credits.first() {
                        limits["resetCredits"]["nextCreditId"] = json!(id);
                        limits["resetCredits"]["nextExpiresAt"] = json!(expires);
                    }
                }
                Ok((plan.and_then(codex_plan).map(str::to_owned), limits))
            }
            Some("claude") => {
                let mut usage = self.call(account, CLAUDE, None, TIMEOUT).await?;
                let scoped = usage["limits"].as_array().into_iter().flatten().filter(|limit| limit["kind"] == "weekly_scoped" && limit["scope"]["model"].is_object() && limit["percent"].is_number());
                usage["model_scoped"] = scoped.map(|limit| json!({ "display_name": limit["scope"]["model"]["display_name"], "utilization": limit["percent"], "resets_at": limit["resets_at"] })).collect();
                Ok((Some("Claude Subscription".to_owned()), claude(&json!({ "rate_limits_available": true, "rate_limits": usage }))))
            }
            _ => Ok((None, grok_usage(&self.call(account, GROK, None, TIMEOUT).await?))),
        }
    }

    async fn read(&self, account: &Value, driver: &str) -> Value {
        // Older hubs do not list models; the account then counts for all of its agent's.
        let mut path = Url::parse("x:auth-files/models").expect("a valid address");
        path.query_pairs_mut().append_pair("name", account["id"].as_str().unwrap_or_default());
        let (usage, models) = tokio::join!(self.usage(account), self.management(&path.as_str()[2..], None, EXTRA_TIMEOUT));
        let mut read = json!({ "id": account["id"], "driver": driver });
        if let Some(email) = text(account, "email") {
            read["email"] = json!(email);
        }
        if let Some(workspace) = text(&account["id_token"], "chatgpt_account_id") {
            read["workspaceId"] = json!(workspace);
        }
        if let Some(models) = models.ok().and_then(|answer| answer["models"].as_array().cloned()) {
            read["models"] = models.iter().filter_map(|model| text(model, "id")).collect();
        }
        match usage {
            Ok((plan, limits)) => {
                if let Some(plan) = plan {
                    read["plan"] = json!(plan);
                }
                read["usageLimits"] = limits;
            }
            Err(message) => read["usageLimits"] = unavailable("probeFailed", Some(&message)),
        }
        read
    }

    /// The accounts the hub holds, and the providers of others Zerux cannot read.
    pub async fn accounts(&self) -> Result<(Vec<Value>, Vec<String>), String> {
        let files: Vec<Value> = self.files().await?.into_iter().filter(|file| file["disabled"] != true).collect();
        let mut unread: Vec<String> = files.iter().filter_map(|file| text(file, "provider")).filter(|provider| driver(provider).is_none()).map(str::to_owned).collect();
        unread.sort();
        unread.dedup();
        let reads: Vec<_> = files.iter().filter_map(|file| Some(self.read(file, driver(file["provider"].as_str()?)?))).collect();
        Ok((futures_util::stream::iter(reads).buffered(16).collect().await, unread))
    }

    /// Spends the banked reset `credit` of a Codex account.
    pub async fn consume(&self, account: &str, credit: &str) -> Result<Value, String> {
        let files = self.files().await?;
        let account = files.iter().find(|file| file["id"] == account && file["disabled"] != true && file["provider"] == "codex").ok_or("The Codex hub account is missing or disabled.")?;
        let owner = text(&account["id_token"], "chatgpt_account_id").or(account["id"].as_str()).unwrap_or_default();
        let request = json!({ "redeem_request_id": Uuid::new_v5(&REDEEM, format!("{owner}:{credit}").as_bytes()).to_string(), "credit_id": credit });
        let answer = self.call(account, &format!("{CODEX}/rate-limit-reset-credits/consume"), Some(request), TIMEOUT).await?;
        let outcome = match answer["code"].as_str() {
            Some("reset") => "reset",
            Some("nothing_to_reset") => return Ok(json!({ "outcome": "nothingToReset" })),
            Some("no_credit") => return Ok(json!({ "outcome": "noCredit" })),
            Some("already_redeemed") => "alreadyRedeemed",
            _ => return Err("The hub returned an unexpected reset-credit response.".to_owned()),
        };
        let mut result = json!({ "outcome": outcome });
        if self.management("reset-quota", Some(json!({ "auth_index": account["auth_index"] })), TIMEOUT).await.is_err() {
            result["warning"] = json!("Credit redeemed, but the hub cooldown could not be cleared. Routing may resume after its cooldown expires.");
        }
        Ok(result)
    }
}

/// The hub's path. Its address is often pasted from its web page.
pub fn bare_path(path: &str) -> &str {
    let path = path.trim_end_matches('/');
    let page = "/management.html";
    let cut = path.len().checked_sub(page.len()).filter(|at| path.get(*at..).is_some_and(|end| end.eq_ignore_ascii_case(page)));
    cut.map_or(path, |at| &path[..at]).trim_end_matches('/')
}
