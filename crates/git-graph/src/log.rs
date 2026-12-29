//! `zerux:gitGraph:log`: port of `git-graph-log.ts` plus the shared git-history log parser.

use serde::Serialize;
use serde_json::{Map, Value};

use crate::git::{argv, git};
use crate::js;

pub const GIT_GRAPH_PAGE_SIZE: f64 = 300.0;
pub const GIT_GRAPH_MAX_LIMIT: f64 = 5000.0;
pub const GIT_GRAPH_STASH_REF_PREFIX: &str = "refs/stash@";

pub const GIT_HISTORY_COMMIT_FORMAT: &str =
    "%H%n%aN%n%aE%n%at%n%ct%n%P%n%(decorate:prefix=,suffix=,separator=%x1f)%n%D%n%B";
const DECORATION_SEPARATOR: &str = "\x1f";
const LEGACY_DECORATION_SEPARATOR: &str = ", ";
const UNEXPANDED_DECORATE_PLACEHOLDER: &str = "%(decorate:prefix=,suffix=,separator=\x1f)";

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HistoryRef {
    pub id: String,
    pub name: String,
    pub revision: String,
    pub category: &'static str,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryItem {
    pub id: String,
    pub parent_ids: Vec<String>,
    pub subject: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub author_email: Option<String>,
    pub display_id: String,
    /// Epoch ms; `Some(NaN)` serializes as `null` like `JSON.stringify(NaN)`.
    #[serde(skip_serializing_if = "Option::is_none", serialize_with = "ser_js_number")]
    pub timestamp: Option<f64>,
    pub references: Vec<HistoryRef>,
}

fn ser_js_number<S: serde::Serializer>(value: &Option<f64>, s: S) -> Result<S::Ok, S::Error> {
    match value {
        Some(v) if v.is_finite() => {
            if *v == v.trunc() && v.abs() < 9.007_199_254_740_992e15 {
                s.serialize_i64(*v as i64)
            } else {
                s.serialize_f64(*v)
            }
        }
        _ => s.serialize_none(),
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Branch {
    pub name: String,
    pub full_name: String,
    pub remote: bool,
}

fn commit_subject(message: &str) -> String {
    let first = message.split('\n').next().unwrap_or("");
    let first = first.strip_suffix('\r').unwrap_or(first);
    let first = js::trim(first);
    if first.is_empty() { "(no commit message)".into() } else { first.into() }
}

fn ref_order(r: &HistoryRef) -> i32 {
    if r.id.starts_with("refs/heads/") {
        1
    } else if r.id.starts_with("refs/remotes/") {
        2
    } else if r.id.starts_with("refs/tags/") {
        3
    } else {
        99
    }
}

fn is_remote_head(r: &str) -> bool {
    // /^refs\/remotes\/[^/]+\/HEAD(?:\s|$)/
    let Some(rest) = r.strip_prefix("refs/remotes/") else { return false };
    let Some(slash) = rest.find('/') else { return false };
    if slash == 0 {
        return false;
    }
    let Some(after) = rest[slash + 1..].strip_prefix("HEAD") else { return false };
    after.is_empty() || after.starts_with(js::is_js_whitespace)
}

fn parse_decoration_refs(raw: &str, revision: &str, separator: &str) -> Vec<HistoryRef> {
    if js::trim(raw).is_empty() {
        return Vec::new();
    }
    let mut refs = Vec::new();
    for part in raw.split(separator) {
        let r = js::trim(part);
        if r.is_empty() || r == "HEAD" || is_remote_head(r) {
            continue;
        }
        let mk = |id: &str, name: &str, category| HistoryRef {
            id: id.into(),
            name: name.into(),
            revision: revision.into(),
            category,
        };
        if let Some(name) = r.strip_prefix("HEAD -> refs/heads/") {
            refs.push(mk(&r["HEAD -> ".len()..], name, "branches"));
        } else if let Some(name) = r.strip_prefix("refs/heads/") {
            refs.push(mk(r, name, "branches"));
        } else if let Some(name) = r.strip_prefix("refs/remotes/") {
            refs.push(mk(r, name, "remote branches"));
        } else if let Some(name) = r.strip_prefix("tag: refs/tags/") {
            refs.push(mk(&r["tag: ".len()..], name, "tags"));
        }
    }
    refs.sort_by(|a, b| {
        ref_order(a).cmp(&ref_order(b)).then_with(|| js::locale_compare(&a.name, &b.name))
    });
    refs
}

fn is_hash(s: &str) -> bool {
    (40..=64).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

pub fn parse_git_history_log(stdout: &str) -> Vec<HistoryItem> {
    let mut items = Vec::new();
    // `split('\0')` yields the same fields as iterateNulDelimitedFields.
    for raw in stdout.split('\0') {
        // No --shortstat here, and a record always starts with its hash, so no stat prefix.
        let record = raw.trim_start_matches('\n');
        if js::trim(record).is_empty() {
            continue;
        }
        let mut lines: Vec<&str> = Vec::with_capacity(8);
        let mut message_start = 0;
        for _ in 0..8 {
            match record[message_start..].find('\n') {
                None => {
                    lines.push(&record[message_start..]);
                    message_start = record.len();
                    break;
                }
                Some(offset) => {
                    lines.push(&record[message_start..message_start + offset]);
                    message_start += offset + 1;
                }
            }
        }
        let hash = js::trim(lines.first().copied().unwrap_or(""));
        if !is_hash(hash) {
            continue;
        }
        let field = |i: usize| lines.get(i).copied().unwrap_or("");
        let author = field(1);
        let author_email = field(2);
        let author_date = js::parse_int(field(3));
        let parents = js::trim(field(5));
        let decorate = field(6);
        let legacy = decorate == UNEXPANDED_DECORATE_PLACEHOLDER;
        let decorations = if legacy { field(7) } else { decorate };
        let body = &record[message_start..];
        let message = body.strip_suffix('\n').unwrap_or(body);
        items.push(HistoryItem {
            id: hash.into(),
            parent_ids: if parents.is_empty() {
                Vec::new()
            } else {
                parents.split(' ').map(String::from).collect()
            },
            subject: commit_subject(message),
            message: message.into(),
            author: (!author.is_empty()).then(|| author.into()),
            author_email: (!author_email.is_empty()).then(|| author_email.into()),
            display_id: hash.chars().take(7).collect(),
            timestamp: author_date.map(|s| s as f64 * 1000.0),
            references: parse_decoration_refs(
                decorations,
                hash,
                if legacy { LEGACY_DECORATION_SEPARATOR } else { DECORATION_SEPARATOR },
            ),
        });
    }
    items
}

async fn read_optional(cwd: &str, args: Vec<String>) -> Option<String> {
    let out = git(&args, cwd).await.ok()?;
    let trimmed = js::trim(&out.stdout);
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

async fn list_branches(cwd: &str) -> Result<Vec<Branch>, String> {
    let out = git(
        &argv([
            "for-each-ref",
            "--format=%(refname)%00%(refname:short)%00%(symref)",
            "refs/heads",
            "refs/remotes",
        ]),
        cwd,
    )
    .await?;
    let mut branches = Vec::new();
    for line in out.stdout.split('\n') {
        let mut parts = line.split('\0');
        let full_name = parts.next().unwrap_or("");
        let name = parts.next().unwrap_or("");
        let symref = parts.next().unwrap_or("");
        if full_name.is_empty() || name.is_empty() || !symref.is_empty() {
            continue;
        }
        branches.push(Branch {
            name: name.into(),
            full_name: full_name.into(),
            remote: full_name.starts_with("refs/remotes/"),
        });
    }
    Ok(branches)
}

async fn list_stashes(cwd: &str) -> Vec<HistoryItem> {
    let stdout = read_optional(
        cwd,
        argv([
            "stash",
            "list",
            "--no-color",
            "--format=%H%x00%gd%x00%P%x00%at%x00%aN%x00%aE%x00%s",
        ]),
    )
    .await;
    let mut stashes = Vec::new();
    for line in stdout.as_deref().unwrap_or("").split('\n') {
        let fields: Vec<&str> = line.split('\0').collect();
        let get = |i: usize| fields.get(i).copied();
        let id = get(0).unwrap_or("");
        let selector = get(1).unwrap_or("");
        let base_id = get(2).map(|p| p.split(' ').next().unwrap_or(""));
        let (Some(base_id), false, false) = (base_id, id.is_empty(), selector.is_empty()) else {
            continue;
        };
        if base_id.is_empty() {
            continue;
        }
        let subject = get(6).unwrap_or("").to_string();
        let suffix: String = selector.chars().skip("stash@".len()).collect();
        stashes.push(HistoryItem {
            id: id.into(),
            parent_ids: vec![base_id.into()],
            subject: subject.clone(),
            message: subject,
            author: get(4).map(String::from),
            author_email: get(5).map(String::from),
            display_id: id.chars().take(7).collect(),
            timestamp: Some(get(3).map_or(f64::NAN, js::string_to_number) * 1000.0),
            references: vec![HistoryRef {
                id: format!("{GIT_GRAPH_STASH_REF_PREFIX}{suffix}"),
                name: selector.into(),
                revision: id.into(),
                category: "commits",
            }],
        });
    }
    stashes
}

/// `(item.timestamp ?? 0) < (stash.timestamp ?? 0)` with NaN comparing false.
fn ts(item: &HistoryItem) -> f64 {
    item.timestamp.unwrap_or(0.0)
}

pub fn insert_stashes(mut items: Vec<HistoryItem>, stashes: Vec<HistoryItem>) -> Vec<HistoryItem> {
    for stash in stashes {
        let Some(base_index) = items.iter().position(|i| i.id == stash.parent_ids[0]) else {
            continue;
        };
        let newer_than = items.iter().position(|i| ts(i) < ts(&stash));
        let at = match newer_than {
            Some(n) if n < base_index => n,
            _ => base_index,
        };
        items.insert(at, stash);
    }
    items
}

fn js_get<'a>(value: &'a Value, key: &str) -> Result<Option<&'a Value>, String> {
    match value {
        Value::Object(map) => Ok(map.get(key)),
        Value::Null => Err(format!("Cannot read properties of null (reading '{key}')")),
        _ => Ok(None),
    }
}

/// `Math.min(MAX, Math.max(1, Math.floor(request.limit || PAGE_SIZE)))`.
fn page_limit(limit: Option<&Value>) -> f64 {
    let raw = if js::truthy(limit) { js::to_number(limit) } else { GIT_GRAPH_PAGE_SIZE };
    let floored = raw.floor();
    if floored.is_nan() {
        return f64::NAN;
    }
    floored.max(1.0).min(GIT_GRAPH_MAX_LIMIT)
}

pub async fn load_git_graph(cwd: &str, request: &Value) -> Result<Value, String> {
    if request.is_null() {
        return Err("Cannot destructure property 'options' of 'request' as it is null.".into());
    }
    let options = js_get(request, "options")?;
    let limit = page_limit(js_get(request, "limit")?);
    let (head_oid, current_branch, all_branches, porcelain) = tokio::join!(
        read_optional(cwd, argv(["rev-parse", "--verify", "--quiet", "HEAD"])),
        read_optional(cwd, argv(["symbolic-ref", "--quiet", "--short", "HEAD"])),
        list_branches(cwd),
        read_optional(cwd, argv(["status", "--porcelain=v1", "--untracked-files=all"])),
    );
    let all_branches = all_branches?;
    let options = match options {
        None => return Err("Cannot read properties of undefined (reading 'hiddenRemotes')".into()),
        Some(options) => options,
    };
    let opt = |key: &str| -> Result<bool, String> { Ok(js::truthy(js_get(options, key)?)) };
    let hidden_remotes = match js_get(options, "hiddenRemotes")? {
        Some(Value::Array(items)) => items.iter().map(|v| js::to_string(Some(v))).collect(),
        None => {
            return Err("Cannot read properties of undefined (reading 'map')".into());
        }
        Some(Value::Null) => {
            return Err("Cannot read properties of null (reading 'map')".into());
        }
        Some(_) => return Err("options.hiddenRemotes.map is not a function".into()),
    };
    let hidden_remotes: Vec<String> = hidden_remotes;
    let hidden_prefixes: Vec<String> = hidden_remotes
        .iter()
        .map(|remote| format!("refs/remotes/{remote}/"))
        .filter(|prefix| all_branches.iter().any(|b| b.full_name.starts_with(prefix.as_str())))
        .collect();
    let branches: Vec<Branch> = all_branches
        .into_iter()
        .filter(|b| !hidden_prefixes.iter().any(|p| b.full_name.starts_with(p.as_str())))
        .collect();
    let uncommitted_count =
        porcelain.as_deref().map_or(0, |p| p.split('\n').filter(|l| !l.is_empty()).count());
    let loaded_at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64);

    let limit_json = if limit.is_nan() { Value::Null } else { Value::from(limit as i64) };
    let finish = |items: Vec<HistoryItem>, has_more: bool| {
        let mut result = Map::new();
        result.insert("limit".into(), limit_json.clone());
        result.insert("headOid".into(), head_oid.clone().map_or(Value::Null, Value::String));
        result.insert(
            "currentBranch".into(),
            current_branch.clone().map_or(Value::Null, Value::String),
        );
        result.insert("branches".into(), serde_json::to_value(&branches).unwrap_or_default());
        result.insert("uncommittedCount".into(), Value::from(uncommitted_count));
        result.insert("loadedAt".into(), Value::from(loaded_at));
        result.insert("items".into(), serde_json::to_value(items).unwrap_or_default());
        result.insert("hasMore".into(), Value::Bool(has_more));
        Value::Object(result)
    };
    if head_oid.is_none() {
        return Ok(finish(Vec::new(), false));
    }

    let show_remote = js::truthy(js_get(request, "showRemoteBranches")?);
    let show_tags = opt("showTags")?;
    let selected: Option<Vec<String>> = match js_get(request, "refs")? {
        None | Some(Value::Null) => None,
        Some(Value::Array(refs)) => Some(
            refs.iter()
                .filter_map(Value::as_str)
                .filter(|r| branches.iter().any(|b| b.full_name == *r))
                .map(String::from)
                .collect(),
        ),
        Some(_) => return Err("request.refs?.filter is not a function".into()),
    };
    let revisions: Vec<String> = match selected {
        Some(selected) if !selected.is_empty() => selected,
        _ => {
            let mut revs = vec!["--branches".to_string()];
            if show_tags && hidden_prefixes.is_empty() {
                revs.push("--tags".into());
            }
            if show_remote {
                for prefix in &hidden_prefixes {
                    revs.push(format!("--exclude={}*", &prefix["refs/remotes/".len()..]));
                }
                revs.push("--remotes".into());
            }
            if opt("includeReflogs")? {
                revs.push("--reflog".into());
            }
            revs.push("HEAD".into());
            revs
        }
    };

    let mut args = argv([
        "log",
        "--no-show-signature",
        "--no-color",
        &format!("--format={GIT_HISTORY_COMMIT_FORMAT}"),
        "-z",
        "--date-order",
    ]);
    if opt("firstParentOnly")? {
        args.push("--first-parent".into());
    }
    args.push("--decorate=full".into());
    if !show_remote {
        args.push("--decorate-refs-exclude=refs/remotes/".into());
    }
    for prefix in &hidden_prefixes {
        args.push(format!("--decorate-refs-exclude={prefix}"));
    }
    if !show_tags {
        args.push("--decorate-refs-exclude=refs/tags/".into());
    }
    args.push(format!("-n{}", js::number_to_string(limit + 1.0)));
    args.extend(revisions);
    args.push("--".into());

    let show_stashes = opt("showStashes")?;
    let (log, stashes) = tokio::join!(git(&args, cwd), async {
        if show_stashes { list_stashes(cwd).await } else { Vec::new() }
    });
    let mut parsed = parse_git_history_log(&log?.stdout);
    let limit = limit as usize;
    let has_more = parsed.len() > limit;
    parsed.truncate(limit);
    Ok(finish(insert_stashes(parsed, stashes), has_more))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn item(id: &str, parent: &str, ts: Option<f64>) -> HistoryItem {
        HistoryItem {
            id: id.into(),
            parent_ids: vec![parent.into()],
            subject: String::new(),
            message: String::new(),
            author: None,
            author_email: None,
            display_id: String::new(),
            timestamp: ts,
            references: Vec::new(),
        }
    }

    /// Expectations from tests/fixtures/ts-parse-probe.ts (the source's TypeScript parser).
    #[test]
    fn parses_like_typescript() {
        let fixture: Value =
            serde_json::from_str(include_str!("../tests/fixtures/parse-expected.json")).unwrap();
        let log = fixture["input"]["log"].as_str().unwrap();
        let parsed = serde_json::to_value(parse_git_history_log(log)).unwrap();
        assert_eq!(parsed, fixture["log"]);
        let remotes = fixture["input"]["remotes"].as_str().unwrap();
        let parsed = serde_json::to_value(crate::repo_info::parse_git_remotes(remotes)).unwrap();
        assert_eq!(parsed, fixture["remotes"]);
    }

    #[test]
    fn stashes_land_above_their_base_or_above_older_rows() {
        let rows = vec![item("c3", "c2", Some(300.0)), item("c2", "c1", Some(200.0)), item("c1", "c0", None)];
        let stashes = vec![
            item("s-new", "c2", Some(250.0)),
            item("s-old", "c3", Some(100.0)),
            item("s-lost", "zz", Some(999.0)),
            item("s-root", "c1", Some(400.0)),
        ];
        let ids: Vec<String> =
            insert_stashes(rows, stashes).into_iter().map(|i| i.id).collect();
        // Same order the TS insertStashes gives for this input.
        assert_eq!(ids, ["s-root", "s-old", "c3", "s-new", "c2", "c1"]);
    }

    #[test]
    fn page_limit_matches_js_math() {
        assert_eq!(page_limit(None), 300.0);
        assert_eq!(page_limit(Some(&json!(0))), 300.0);
        assert_eq!(page_limit(Some(&json!(2.9))), 2.0);
        assert_eq!(page_limit(Some(&json!(-3))), 1.0);
        assert_eq!(page_limit(Some(&json!(1e9))), 5000.0);
        assert_eq!(page_limit(Some(&json!("12"))), 12.0);
        assert!(page_limit(Some(&json!("x"))).is_nan());
    }
}
