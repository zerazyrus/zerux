//! Checks values against the protocol exported from the UI's contracts (`schema/rpc.json`, written
//! by `pnpm --filter @zerux/contracts export:protocol`). The schemas describe the wire form, so a
//! value that passes here decodes in the UI.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};

use serde_json::{Map, Value};

static PROTOCOL: LazyLock<Value> =
    LazyLock::new(|| serde_json::from_str(include_str!("../schema/rpc.json")).expect("schema/rpc.json is JSON"));

type Validators = Mutex<HashMap<(String, Part), Arc<jsonschema::Validator>>>;
static VALIDATORS: LazyLock<Validators> = LazyLock::new(Validators::default);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Part {
    Payload,
    /// The result of a call, or one element of a stream.
    Success,
    /// The `error` of a `Fail` cause.
    Error,
}

impl Part {
    fn key(self) -> &'static str {
        match self {
            Part::Payload => "payload",
            Part::Success => "success",
            Part::Error => "error",
        }
    }
}

/// Every method the UI may call.
pub fn methods() -> impl Iterator<Item = &'static str> {
    PROTOCOL["methods"].as_object().expect("methods").keys().map(String::as_str)
}

/// Whether the method answers with a stream, or None if the protocol has no such method.
pub fn is_stream(tag: &str) -> Option<bool> {
    PROTOCOL["methods"].get(tag).map(|m| m["stream"] == true)
}

/// The reasons `value` does not match, empty when it does.
pub fn check(tag: &str, part: Part, value: &Value) -> Vec<String> {
    let Some(validator) = validator(tag, part) else {
        return vec![format!("the protocol has no method `{tag}`")];
    };
    validator.iter_errors(value).map(|e| format!("{} at `{}`", e, e.instance_path())).collect()
}

fn validator(tag: &str, part: Part) -> Option<Arc<jsonschema::Validator>> {
    let key = (tag.to_owned(), part);
    if let Some(found) = VALIDATORS.lock().unwrap().get(&key) {
        return Some(Arc::clone(found));
    }
    let schema = PROTOCOL["methods"].get(tag)?.get(part.key())?;
    // The part's own schema, with the shared definitions its `$ref`s point into.
    let mut root = match schema {
        Value::Object(map) => map.clone(),
        other => Map::from_iter([("allOf".to_owned(), Value::Array(vec![other.clone()]))]),
    };
    root.insert("$defs".into(), PROTOCOL["$defs"].clone());
    let validator = Arc::new(jsonschema::draft202012::new(&Value::Object(root)).expect("the exported schemas compile"));
    VALIDATORS.lock().unwrap().insert(key, Arc::clone(&validator));
    Some(validator)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn knows_the_methods_and_their_shapes() {
        assert!(methods().count() > 200);
        assert_eq!((is_stream("subscribeServerConfig"), is_stream("server.getConfig")), (Some(true), Some(false)));
        assert_eq!(is_stream("no.such.method"), None);
        assert!(check("server.getConfig", Part::Payload, &json!({})).is_empty());
        // A server config without its required fields is rejected, with the reason.
        let errors = check("server.getConfig", Part::Success, &json!({ "cwd": "/tmp" }));
        assert!(errors.iter().any(|e| e.contains("environment")), "{errors:?}");
    }
}
