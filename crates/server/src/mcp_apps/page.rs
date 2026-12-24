//! The page of an MCP app: read from the tool's server once, kept as an HTML attachment of the
//! thread, and served so that it can reach nothing its server did not name.

use std::path::Path;
use std::sync::LazyLock;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use regex::Regex;
use serde_json::{Map, Value, json};

use crate::attachments::store;

/// The key of a tool row's output that names its app; the UI reads it.
pub const OUTPUT_KEY: &str = "zeruxMcpApp";
pub const EXTENSION: &str = "io.modelcontextprotocol/ui";
pub const MIME: &str = "text/html;profile=mcp-app";
pub const SCHEME: &str = "ui://";
pub const MAX_HTML: usize = 5 * 1024 * 1024;
const MAX_URI: usize = 4096;
const MAX_NAME: usize = 256;
const MAX_DOMAIN: usize = 256;
const MAX_DOMAINS: usize = 32;

/// Origins with a scheme, so that none widens the policy.
static DOMAIN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^(?:https?|wss?)://(?:\*\.)?[a-z0-9-]+(?:\.[a-z0-9-]+)*(?::[0-9]{1,5})?$").expect("a valid pattern"));
static DOCTYPE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^\x{FEFF}?\s*<!doctype[^>]*>").expect("a valid pattern"));
/// What stays ahead of any script: the doctype and the policy [`with_policy`] put in.
static HEAD: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?i)^\x{FEFF}?\s*<!doctype[^>]*>\s*(?:<meta http-equiv="Content-Security-Policy" content="[^"]*">)?"#).expect("a valid pattern"));

/// Keeps the page to the app's colour scheme.
const THEME_SCRIPT: &str = r#"<script>(()=>{try{const initial=new URLSearchParams(location.search).get("zerux-color-scheme");if(initial==="light"||initial==="dark"){const meta=document.createElement("meta");meta.name="color-scheme";meta.content=initial;document.head.append(meta);}}catch{}
window.addEventListener("message",(event)=>{if(event.source!==window.parent)return;const message=event.data;if(!message||message.jsonrpc!=="2.0")return;const theme=message.method==="ui/notifications/host-context-changed"?message.params?.theme:message.id!==undefined&&message.method===undefined?message.result?.hostContext?.theme:undefined;if(theme==="light"||theme==="dark")document.documentElement.style.colorScheme=theme;});})();</script>"#;
/// A page of an opaque origin throws when it reads cookies, which some scripts do at start.
const COOKIE_SCRIPT: &str = r#"<script>(function(){try{void document.cookie;}catch(error){if(error&&error.name==="SecurityError"){Object.defineProperty(document,"cookie",{configurable:true,get:function(){return "";},set:function(){}});}}})();</script>"#;
/// Hands the UI a private port to this very document; the frame's window outlives it. The
/// proof takes the place of `PROOF`.
const DOCUMENT_SCRIPT: &str = r#"<script>(function(){
var host=window.parent,channel=new MessageChannel(),port=channel.port1,live=true;
var post=port.postMessage.bind(port),close=port.close.bind(port);
var check=new Event("zerux-mcp-app-document-check"),confirmed=false;
var checkDocument=document.dispatchEvent.bind(document);
document.addEventListener(check.type,function(event){if(event===check)confirmed=true;},true);
document.currentScript.remove();
function stop(){if(!live)return;live=false;post({closed:true});close();}
window.addEventListener("pagehide",function(event){if(event.isTrusted)stop();},true);
port.onmessage=function(event){
  var data=event.data;
  if(!live||!data)return;
  confirmed=false;
  checkDocument(check);
  if(!confirmed){stop();return;}
  if("alive" in data)post({alive:data.alive});
  else{
    var relayed=new MessageEvent("message",{data:data.message,origin:data.origin});
    Object.defineProperty(relayed,"source",{value:host});
    window.dispatchEvent(relayed);
  }
};
host.postMessage({zerux:"zerux-mcp-app-document",proof:PROOF},"*",[channel.port2]);
})();</script>"#;

/// The `ui://` address of the app a tool shows, from the tool's `_meta`.
pub fn resource_uri(meta: &Value) -> Option<&str> {
    meta["ui"]["resourceUri"].as_str().or(meta["ui/resourceUri"].as_str()).filter(|uri| is_app_uri(uri))
}

pub fn is_app_uri(uri: &str) -> bool {
    uri.len() <= MAX_URI && uri.starts_with(SCHEME)
}

/// Whether an app may call the tool, or only the model.
pub fn callable_by_app(meta: &Value) -> bool {
    meta["ui"]["visibility"].as_array().is_none_or(|visibility| visibility.iter().any(|who| who == "app"))
}

fn domains(csp: &Value) -> Option<Value> {
    let mut kept = Map::new();
    for key in ["connectDomains", "resourceDomains", "frameDomains", "baseUriDomains"] {
        let named = csp[key].as_array().into_iter().flatten().filter_map(Value::as_str);
        let named: Vec<&str> = named.filter(|domain| domain.len() <= MAX_DOMAIN && DOMAIN.is_match(domain)).take(MAX_DOMAINS).collect();
        if !named.is_empty() {
            kept.insert(key.into(), json!(named));
        }
    }
    (!kept.is_empty()).then(|| kept.into())
}

fn permissions(asked: &Value) -> Option<Value> {
    let kept: Map<String, Value> = ["camera", "microphone", "geolocation", "clipboardWrite"].into_iter().filter(|key| asked[*key].is_object()).map(|key| (key.to_owned(), json!({}))).collect();
    (!kept.is_empty()).then(|| kept.into())
}

/// The policy of a page whose server named `csp`. The page's own origin is not allowed either:
/// it is Zerux's.
fn policy(csp: &Value) -> String {
    let named = |key: &str| csp[key].as_array().into_iter().flatten().filter_map(Value::as_str).collect::<Vec<_>>().join(" ");
    let or_none = |key: &str| Some(named(key)).filter(|list| !list.is_empty()).unwrap_or_else(|| "'none'".to_owned());
    let (resources, frames) = (named("resourceDomains"), named("frameDomains"));
    [
        "default-src 'none'".to_owned(),
        format!("script-src 'unsafe-inline' {resources}"),
        format!("style-src 'unsafe-inline' {resources}"),
        format!("img-src data: blob: {resources}"),
        format!("font-src data: {resources}"),
        format!("media-src data: blob: {resources}"),
        format!("connect-src {}", or_none("connectDomains")),
        format!("frame-src blob: {frames}"),
        "object-src 'none'".to_owned(),
        format!("base-uri {}", or_none("baseUriDomains")),
        "form-action 'none'".to_owned(),
    ]
    .map(|rule| rule.trim().to_owned())
    .join("; ")
}

/// `html` with `added` behind its start, or behind a doctype where it has none.
fn insert(html: &str, start: &Regex, added: &str) -> String {
    match start.find(html) {
        Some(found) => format!("{}{added}{}", found.as_str(), &html[found.end()..]),
        None => format!("<!doctype html>{added}{html}"),
    }
}

fn with_policy(html: &str, csp: &Value) -> String {
    let policy = policy(csp).replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;");
    insert(html, &DOCTYPE, &format!("<meta http-equiv=\"Content-Security-Policy\" content=\"{policy}\">"))
}

/// The page as the frame gets it. `proof` tells the UI that the page is the one it asked for;
/// None leaves the bridge out.
pub fn with_scripts(html: &str, proof: Option<&Value>) -> String {
    let bridge = proof.map(|proof| DOCUMENT_SCRIPT.replace("PROOF", &proof.to_string().replace('<', "\\u003c"))).unwrap_or_default();
    insert(html, &HEAD, &format!("{bridge}{COOKIE_SCRIPT}{THEME_SCRIPT}"))
}

/// The page among the `contents` of resource `uri`, and what its `_meta.ui` says.
fn document<'a>(contents: &'a [Value], uri: &str) -> Option<(String, &'a Value)> {
    contents.iter().filter(|content| content["uri"].is_null() || content["uri"] == uri).find_map(|content| {
        let mime: String = content["mimeType"].as_str()?.split_whitespace().collect();
        if !mime.eq_ignore_ascii_case(MIME) {
            return None;
        }
        let html = match (content["text"].as_str(), content["blob"].as_str()) {
            (Some(text), _) if text.len() <= MAX_HTML => text.to_owned(),
            (None, Some(blob)) if blob.len() <= MAX_HTML.div_ceil(3) * 4 => String::from_utf8_lossy(&STANDARD.decode(blob).ok()?).into_owned(),
            (None, None) => return None,
            _ => {
                eprintln!("[mcp-apps] the page {uri} is too large");
                return None;
            }
        };
        (!html.trim().is_empty()).then_some((html, &content["_meta"]["ui"]))
    })
}

/// Keeps the page of `tool`'s app as an attachment of the thread; how a tool row names it.
pub fn keep(data_dir: &Path, thread_id: &str, server: &str, tool: &str, uri: &str, contents: &Value) -> Option<Value> {
    let is_name = |name: &str| !name.trim().is_empty() && name.len() <= MAX_NAME;
    if !is_app_uri(uri) || !is_name(server) || !is_name(tool) {
        return None;
    }
    let (html, ui) = document(contents.as_array()?, uri)?;
    let id = store::make_id(&store::thread_segment(thread_id)?, Some("html"));
    let path = store::folder(data_dir).join(format!("{id}.html"));
    let csp = domains(&ui["csp"]);
    let written = std::fs::create_dir_all(store::folder(data_dir)).and_then(|()| std::fs::write(&path, with_policy(&html, csp.as_ref().unwrap_or(&Value::Null))));
    if let Err(error) = written {
        eprintln!("[mcp-apps] {}: {error}", path.display());
        store::remove(&path);
        return None;
    }
    let mut app = json!({ "attachmentId": id, "server": server, "tool": tool, "resourceUri": uri });
    let border = Some(ui["prefersBorder"].clone()).filter(Value::is_boolean);
    for (key, value) in [("csp", csp), ("permissions", permissions(&ui["permissions"])), ("prefersBorder", border)] {
        if let Some(value) = value {
            app[key] = value;
        }
    }
    Some(app)
}

/// The output of a tool row that shows `app`.
pub fn output(app: Value, result: Value) -> Value {
    json!({ (OUTPUT_KEY): app, "result": result })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_reaches_only_the_origins_its_server_names() {
        let asked = json!({ "connectDomains": ["https://api.example.com", "*", "https://a.b; script-src *", "javascript:x"], "resourceDomains": ["https://*.cdn.com:8080"], "frameDomains": "x" });
        let csp = domains(&asked).unwrap();
        assert_eq!(csp, json!({ "connectDomains": ["https://api.example.com"], "resourceDomains": ["https://*.cdn.com:8080"] }));
        let policy = policy(&csp);
        assert!(policy.starts_with("default-src 'none'; script-src 'unsafe-inline' https://*.cdn.com:8080; ") && policy.contains("; connect-src https://api.example.com; frame-src blob:; "), "{policy}");
        assert!(super::policy(&Value::Null).contains("connect-src 'none'"));
    }

    #[test]
    fn the_policy_comes_before_every_script() {
        for html in ["<html><script>x</script>", "\u{feff} <!DOCTYPE html><script>x</script>"] {
            let page = with_scripts(&with_policy(html, &Value::Null), Some(&json!("</script>")));
            let at = |text: &str| page.find(text).unwrap_or_else(|| panic!("{text}: {page}"));
            assert!(at("<!") < at("<meta http-equiv") && at("<meta http-equiv") < at("<script>"), "{page}");
            assert!(at("zerux-mcp-app-document") < at("<script>x"), "{page}");
            assert!(page.contains(r#"proof:"\u003c/script>""#), "{page}");
        }
        assert!(!with_scripts("<p>", None).contains("MessageChannel"));
    }

    #[test]
    fn only_an_app_page_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let keep = |mime: &str, text: &str| keep(dir.path(), "t1", "shop", "cart", "ui://cart", &json!([{ "uri": "ui://cart", "mimeType": mime, "text": text, "_meta": { "ui": { "prefersBorder": true, "permissions": { "camera": {}, "x": {} } } } }]));
        assert_eq!((keep("text/html", "<p>"), keep(MIME, " "), keep(MIME, &"x".repeat(MAX_HTML + 1))), (None, None, None));
        let app = keep("text/html; profile=mcp-app", "<p>").unwrap();
        assert_eq!((&app["prefersBorder"], &app["permissions"]), (&json!(true), &json!({ "camera": {} })));
        let path = store::find(dir.path(), app["attachmentId"].as_str().unwrap()).unwrap();
        assert!(std::fs::read_to_string(path).unwrap().ends_with("<p>"));
    }
}
