//! What models cost, from LiteLLM's list. The list is kept as a file and
//! read when usage is, not held.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{DateTime, Utc};
use serde_json::{Map, Value, json};

use super::{Record, Speed, Totals};
use crate::State;
use crate::providers::download;

const LIST: &str = "https://raw.githubusercontent.com/BerriAI/litellm/main/model_prices_and_context_window.json";
const MAX_AGE_MS: i64 = 24 * 60 * 60 * 1000;
/// The list is not asked for again sooner, whether it came or not.
const PAUSE_MS: i64 = 60 * 1000;
const WAIT: Duration = Duration::from_secs(15);
/// Prefixes of the makers' own APIs; their price goes before a reseller's.
const MAKERS: [&str; 10] = ["anthropic", "deepseek", "gemini", "meta", "minimax", "mistral", "moonshot", "openai", "xai", "zai"];
/// No bill, or not saying which generation.
const NOT_PRICEABLE: [&str; 6] = ["<synthetic>", "synthetic", "opus", "sonnet", "haiku", "fable"];

/// Per token.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Rate {
    input: f64,
    output: f64,
    /// None when unpublished: priced as input, without a saving.
    cache_read: Option<f64>,
    cache_write: f64,
    cache_write_1h: f64,
}

/// The user's own price of a model.
pub struct Override(Rate);

impl Override {
    pub fn of(price: &Value) -> Option<Override> {
        let per_token = |key: &str| price[key].as_f64().map(|usd| usd / 1e6);
        let (input, output) = (per_token("inputCostPerMillionTokens")?, per_token("outputCostPerMillionTokens")?);
        let write = per_token("cacheWriteCostPerMillionTokens").unwrap_or(input);
        Some(Override(Rate { input, output, cache_read: Some(per_token("cacheReadCostPerMillionTokens").unwrap_or(input)), cache_write: write, cache_write_1h: write }))
    }
}

/// What a request, or many, cost.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Price {
    pub cost: f64,
    /// Whether the agent told the cost itself.
    pub reported: bool,
    /// Input, cache reads, cache writes and output.
    pub parts: Option<[f64; 4]>,
    /// The part of the cost for being faster.
    pub premium: f64,
    /// What reading from the cache saved.
    pub savings: Option<f64>,
}

impl Price {
    pub fn add(&mut self, other: &Price) {
        self.cost += other.cost;
        self.premium += other.premium;
        if let Some(parts) = other.parts {
            let sum = self.parts.unwrap_or_default();
            self.parts = Some(std::array::from_fn(|index| sum[index] + parts[index]));
        }
        if let Some(savings) = other.savings {
            self.savings = Some(self.savings.unwrap_or(0.0) + savings);
        }
    }
}

fn parts(totals: &Totals, rate: &Rate) -> [f64; 4] {
    let hour = totals.cache_write_1h.min(totals.cache_write);
    [
        totals.input as f64 * rate.input,
        totals.cache_read as f64 * rate.cache_read.unwrap_or(rate.input),
        (totals.cache_write - hour) as f64 * rate.cache_write + hour as f64 * rate.cache_write_1h,
        totals.output as f64 * rate.output,
    ]
}

/// Fields the list leaves out keep their share of the input price of `base`.
fn rate(entry: &Value, suffix: &str, base: Option<&Rate>, output: Option<f64>) -> Option<Rate> {
    let read = |name: &str| entry[format!("{name}{suffix}")].as_f64();
    let input = read("input_cost_per_token")?;
    let base = base.filter(|base| base.input > 0.0);
    let share = |of: f64| base.map(|base| of / base.input * input);
    let write = read("cache_creation_input_token_cost").or_else(|| share(base?.cache_write)).unwrap_or(input);
    Some(Rate {
        input,
        output: read("output_cost_per_token").or(output)?,
        cache_read: read("cache_read_input_token_cost").or_else(|| share(base?.cache_read?)),
        cache_write: write,
        cache_write_1h: read("cache_creation_input_token_cost_above_1hr").or_else(|| share(base?.cache_write_1h)).unwrap_or(write),
    })
}

/// The price of a request with `prompt` tokens; a long prompt has another.
fn rate_at(entry: &Value, speed: Speed, prompt: u64) -> Option<Rate> {
    let base = rate(entry, "", None, None)?;
    let tiers = entry.as_object()?.keys().filter_map(|key| key.strip_prefix("input_cost_per_token_above_")?.split_once("k_tokens")?.0.parse::<u64>().ok());
    let tier = tiers.filter(|tier| prompt > tier * 1000).max().map(|tier| format!("_above_{tier}k_tokens"));
    let long = tier.as_ref().map(|suffix| rate(entry, suffix, Some(&base), Some(base.output)).unwrap_or(base));
    let at = |standard: &Rate, suffix: &str| match speed {
        Speed::Standard => None,
        Speed::Ultrafast => rate(entry, &format!("{suffix}_ultrafast"), Some(standard), None),
        Speed::Fast => match entry["provider_specific_entry"]["fast"].as_f64().filter(|times| *times > 0.0) {
            Some(times) => Some(Rate { input: standard.input * times, output: standard.output * times, cache_read: standard.cache_read.map(|rate| rate * times), cache_write: standard.cache_write * times, cache_write_1h: standard.cache_write_1h * times }),
            None => rate(entry, &format!("{suffix}_priority"), Some(standard), None),
        },
    };
    long.and_then(|long| at(&long, tier.as_deref().unwrap_or_default())).or_else(|| at(&base, "")).or(long).or(Some(base))
}

/// The name of a model in the list: without the variant Claude puts in brackets.
fn key_of(model: &str) -> String {
    let key = model.trim().to_lowercase();
    key.split('[').next().unwrap_or_default().to_owned()
}

fn bare(key: &str) -> &str {
    key.rsplit('/').next().unwrap_or(key)
}

pub fn is_priceable(model: &str) -> bool {
    let key = key_of(model);
    !bare(&key).is_empty() && !NOT_PRICEABLE.contains(&bare(&key))
}

pub struct Rates {
    fetched_at: i64,
    status: &'static str,
    list: HashMap<String, Value>,
    /// The entry of each model met.
    found: Mutex<HashMap<String, Option<Value>>>,
}

impl Rates {
    pub fn of(fetched_at: i64, list: Value, status: &'static str) -> Rates {
        let list = if let Value::Object(list) = list { list } else { Map::new() };
        Rates { fetched_at, status, list: list.into_iter().map(|(name, entry)| (name.trim().to_lowercase(), entry)).collect(), found: Mutex::default() }
    }

    /// The entry with a price that `key` leads to.
    fn entry(&self, key: &str) -> Option<&Value> {
        let (mut key, mut seen) = (key.to_owned(), HashSet::new());
        loop {
            let entry = self.list.get(&key)?;
            if rate(entry, "", None, None).is_some() {
                return Some(entry);
            }
            let next = entry["alias_of"].as_str()?.trim().to_lowercase();
            if !seen.insert(std::mem::replace(&mut key, next)) {
                return None;
            }
        }
    }

    /// The model by its full name, its maker's price, or the one price all resellers agree on.
    fn find(&self, model: &str) -> Option<&Value> {
        let key = key_of(model);
        if let Some(entry) = self.entry(&key) {
            return Some(entry);
        }
        if key.contains('/') {
            return None;
        }
        let agreed = |keys: Vec<&String>| {
            let entries: Vec<&Value> = keys.into_iter().filter_map(|key| self.entry(key)).collect();
            let price = |entry: &&Value| rate(entry, "", None, None);
            (entries.windows(2).all(|pair| price(&pair[0]) == price(&pair[1]))).then(|| entries.first().copied()).flatten()
        };
        let named: Vec<&String> = self.list.keys().filter(|name| name.len() > key.len() && (bare(name) == key || name.strip_prefix("anthropic.") == Some(&key))).collect();
        let (makers, resellers): (Vec<_>, Vec<_>) = named.into_iter().partition(|name| name.split_once('/').is_some_and(|(maker, _)| MAKERS.contains(&maker)));
        if makers.is_empty() { agreed(resellers) } else { agreed(makers) }
    }

    /// None when nothing tells what the request cost.
    pub fn price(&self, record: &Record, own: Option<&Override>) -> Option<Price> {
        let reported = record.reported_cost.filter(|_| own.is_none());
        let bare = reported.map(|cost| Price { cost, reported: true, ..Price::default() });
        let totals = &record.totals;
        let at = |speed: Speed| match own {
            Some(own) => Some(own.0),
            None if !is_priceable(&record.model) => None,
            None => {
                let mut found = self.found.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                let entry = found.entry(record.model.clone()).or_insert_with(|| self.find(&record.model).cloned());
                rate_at(entry.as_ref()?, speed, totals.input + totals.cache_read + totals.cache_write)
            }
        };
        let Some(rate) = at(record.speed) else { return bare };
        let parts = parts(totals, &rate);
        let listed: f64 = parts.iter().sum();
        let savings = rate.cache_read.map(|read| totals.cache_read as f64 * (rate.input - read));
        if let Some(price) = bare.filter(|_| listed <= 0.0) {
            return Some(Price { savings, ..price });
        }
        let premium = if record.speed == Speed::Standard { 0.0 } else { at(Speed::Standard).map_or(0.0, |rate| listed - self::parts(totals, &rate).iter().sum::<f64>()) };
        let scale = reported.map_or(1.0, |cost| cost / listed);
        Some(Price { cost: reported.unwrap_or(listed), reported: reported.is_some(), parts: Some(parts.map(|part| part * scale)), premium: premium * scale, savings })
    }

    /// `UsagePricing`.
    pub fn told(&self) -> Value {
        let known = self.list.values().filter(|entry| rate(entry, "", None, None).is_some()).count();
        let fetched_at = DateTime::<Utc>::from_timestamp_millis(self.fetched_at).filter(|_| known > 0).map(crate::auth::iso);
        json!({ "status": if known == 0 { "unavailable" } else { self.status }, "source": "LiteLLM", "fetchedAt": fetched_at, "knownModels": known })
    }
}

/// Only what is read here, a fifth of the list.
fn trimmed(list: Value) -> Value {
    let Value::Object(list) = list else { return Value::Null };
    let wanted = |key: &str| key.starts_with("input_cost_per_token") || key.starts_with("output_cost_per_token") || key.starts_with("cache_") || key == "alias_of" || key == "provider_specific_entry";
    let entries = list.into_iter().filter_map(|(name, entry)| {
        let Value::Object(mut entry) = entry else { return None };
        entry.retain(|key, _| wanted(key));
        (!entry.is_empty()).then_some((name, Value::Object(entry)))
    });
    Value::Object(entries.collect())
}

#[derive(Default)]
pub struct Source {
    /// When the list was last asked for in vain.
    failed_at: tokio::sync::Mutex<Option<i64>>,
    /// Models a fresh list did not have.
    missing: Mutex<BTreeSet<String>>,
}

impl Source {
    /// Whether a newer list may know one of `models`.
    pub fn wants(&self, models: &BTreeSet<String>) -> bool {
        let mut missing = self.missing.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        models.iter().filter(|model| missing.insert((*model).clone())).count() > 0
    }

    pub async fn saved(&self, state: &State) -> Arc<Rates> {
        let path = state.options.data_dir.join("usage-rates.json");
        let read = move || std::fs::read(path).ok().and_then(|text| serde_json::from_slice::<Value>(&text).ok()).unwrap_or_default();
        let mut saved = tokio::task::spawn_blocking(read).await.unwrap_or_default();
        Arc::new(Rates::of(saved["fetchedAtMs"].as_i64().unwrap_or(0), saved["list"].take(), "cached"))
    }

    /// The list, fetched when it is a day old, or a minute old and `now` is asked for.
    pub async fn load(&self, state: &State, now: bool) -> Arc<Rates> {
        let mut failed_at = self.failed_at.lock().await;
        let saved = self.saved(state).await;
        let at = Utc::now().timestamp_millis();
        if at - saved.fetched_at < if now { PAUSE_MS } else { MAX_AGE_MS } || failed_at.is_some_and(|failed| at - failed < PAUSE_MS) {
            return saved;
        }
        let list = download::json(state, LIST, WAIT).await.map(trimmed).filter(|list| list.as_object().is_some_and(|list| !list.is_empty()));
        let Some(list) = list else {
            *failed_at = Some(at);
            return saved;
        };
        *failed_at = None;
        let path = state.options.data_dir.join("usage-rates.json");
        let text = json!({ "fetchedAtMs": at, "list": list }).to_string();
        if let Err(error) = tokio::task::spawn_blocking(move || std::fs::write(path, text)).await.unwrap_or(Ok(())) {
            eprintln!("[usage] the price list was not kept: {error}");
        }
        Arc::new(Rates::of(at, list, "fresh"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(model: &str, input: u64, speed: Speed, reported: Option<f64>) -> Record {
        Record { at: 0, model: model.into(), session: String::new(), totals: Totals { input, output: 10, ..Totals::default() }, reported_cost: reported, speed, key: None }
    }

    #[test]
    fn names_find_the_makers_price() {
        let entry = |input: f64| json!({ "input_cost_per_token": input, "output_cost_per_token": 0.0 });
        let list = json!({
            "one": entry(1.0), "openai/two": entry(2.0), "azure/two": entry(9.0), "azure/three": entry(3.0), "vertex/three": entry(4.0),
            "xai/four": { "alias_of": "one" }, "azure/four": entry(9.0), "a": { "alias_of": "b" }, "b": { "alias_of": "a" },
        });
        let rates = Rates::of(0, list, "fresh");
        let cost = |model: &str| rates.price(&record(model, 1, Speed::Standard, None), None).map(|price| price.cost);
        assert_eq!((cost("one"), cost("One[1m]"), cost("two"), cost("four")), (Some(1.0), Some(1.0), Some(2.0), Some(1.0)));
        assert_eq!((cost("three"), cost("a"), cost("opus"), cost("none")), (None, None, None, None));
        assert_eq!(rates.price(&record("none", 1, Speed::Standard, Some(7.0)), None).map(|price| (price.cost, price.reported)), Some((7.0, true)));
        let own = Override::of(&json!({ "inputCostPerMillionTokens": 5e6, "outputCostPerMillionTokens": 0 })).unwrap();
        assert_eq!(rates.price(&record("one", 1, Speed::Standard, Some(7.0)), Some(&own)).map(|price| price.cost), Some(5.0));
    }

    #[test]
    fn long_prompts_and_speed_cost_more() {
        let list = json!({ "m": {
            "input_cost_per_token": 1.0, "output_cost_per_token": 2.0, "input_cost_per_token_above_200k_tokens": 3.0, "input_cost_per_token_priority": 2.0, "output_cost_per_token_priority": 4.0,
        } });
        let rates = Rates::of(0, list, "fresh");
        let price = |input: u64, speed: Speed| rates.price(&record("m", input, speed, None), None).unwrap();
        assert_eq!(price(100, Speed::Standard).cost, 120.0);
        assert_eq!(price(300_000, Speed::Standard).cost, 900_020.0);
        assert_eq!((price(100, Speed::Fast).cost, price(100, Speed::Fast).premium), (240.0, 120.0));
    }
}
