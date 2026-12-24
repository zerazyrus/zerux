//! Usage in Claude Code's transcripts. Each part of an answer repeats the
//! usage of the whole, so records of one message share a key.

use serde_json::Value;

use super::{Record, Speed, Totals, time};

/// Messages Claude Code writes itself, without the API.
const SYNTHETIC: &str = "<synthetic>";

pub struct Reader;

fn totals(usage: &Value) -> Totals {
    let count = |value: &Value| value.as_f64().filter(|count| *count > 0.0).unwrap_or(0.0) as u64;
    let output = count(&usage["output_tokens"]);
    Totals {
        input: count(&usage["input_tokens"]),
        cache_read: count(&usage["cache_read_input_tokens"]),
        cache_write: count(&usage["cache_creation_input_tokens"]),
        cache_write_1h: count(&usage["cache_creation"]["ephemeral_1h_input_tokens"]),
        output,
        reasoning: count(&usage["output_tokens_details"]["thinking_tokens"]).min(output),
    }
}

impl super::Reader for Reader {
    fn markers(&self) -> &'static [&'static str] {
        &["\"usage\""]
    }

    fn read(&mut self, line: &Value, found: &mut Vec<Record>) {
        let (message, usage) = (&line["message"], &line["message"]["usage"]);
        if line["type"] != "assistant" || !usage.is_object() {
            return;
        }
        let named = |value: &Value| value["model"].as_str().filter(|model| !model.is_empty() && *model != SYNTHETIC).map(str::to_owned);
        let (Some(at), Some(model)) = (time(&line["timestamp"]), named(message)) else { return };
        let (id, request) = (message["id"].as_str(), line["requestId"].as_str());
        let key = (id.is_some() || request.is_some()).then(|| format!("{}:{}", id.unwrap_or_default(), request.unwrap_or_default()));
        let first = Record {
            at,
            model,
            session: line["sessionId"].as_str().unwrap_or_default().to_owned(),
            totals: totals(usage),
            reported_cost: line["costUSD"].as_f64().filter(|cost| *cost >= 0.0),
            speed: if usage["speed"] == "fast" { Speed::Fast } else { Speed::Standard },
            key,
        };
        // An adviser is another model, at its own price, and only told here.
        for (index, call) in usage["iterations"].as_array().into_iter().flatten().enumerate() {
            if call["type"] == "advisor_message"
                && let Some(model) = named(call)
            {
                found.push(Record { model, totals: totals(call), reported_cost: None, key: first.key.as_ref().map(|key| format!("{key}:advisor:{index}")), ..first.clone() });
            }
        }
        found.push(first);
    }
}
