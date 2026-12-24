//! Usage in Codex's transcripts. Newer ones list each request; older ones
//! only tell running totals after each, which are repeated, restarted and rewound, so a request
//! counts only when the totals agree with it. A fork's file starts with its parent's history,
//! which is not counted again.

use serde_json::{Value, json};

use super::{Record, Speed, Totals, time};

/// Copied history is written at once; a fork's own usage follows a turn of the model.
const COPY_GAP_MS: i64 = 1000;

/// input, cached input, cache writes, output, reasoning, total: as Codex counts them.
type Counts = [i64; 6];

#[derive(Clone)]
struct Request {
    at: i64,
    model: String,
    speed: Speed,
    counts: Counts,
}

#[derive(Default)]
pub struct Reader {
    model: String,
    speed: Speed,
    session: Option<String>,
    /// The totals so far, and when they were last told.
    totals: Option<Counts>,
    totals_at: Option<i64>,
    last: Option<Counts>,
    /// The event that started the totals over.
    started: Option<(i64, Counts)>,
    /// Requests told without an id since the last totals.
    pending: Vec<Request>,
    /// Requests with an id are told, so totals no longer matter.
    is_listed: bool,
    /// While the history of a fork's parent goes on: when its last line was written.
    copied_at: Option<i64>,
    malformed: Vec<i64>,
}

fn counts(value: &Value) -> Option<Counts> {
    let (input, output) = (value["input_tokens"].as_i64()?, value["output_tokens"].as_i64()?);
    let or = |key: &str, other: i64| if value[key].is_null() { Some(other) } else { value[key].as_i64() };
    valid([input, or("cached_input_tokens", 0)?, or("cache_write_input_tokens", 0)?, output, or("reasoning_output_tokens", 0)?, or("total_tokens", input + output)?])
}

fn valid(counts: Counts) -> Option<Counts> {
    let [input, cached, written, output, reasoning, total] = counts;
    (counts.iter().all(|count| *count >= 0) && cached + written <= input && reasoning <= output && total >= input + output).then_some(counts)
}

fn plus(a: Counts, b: Counts) -> Counts {
    std::array::from_fn(|index| a[index] + b[index])
}

fn minus(a: Counts, b: Counts) -> Counts {
    std::array::from_fn(|index| a[index] - b[index])
}

fn is_empty(counts: Counts) -> bool {
    counts[0] + counts[3] == 0
}

fn speed(tier: &Value) -> Speed {
    match tier.as_str() {
        Some("priority" | "fast") => Speed::Fast,
        Some("ultrafast") => Speed::Ultrafast,
        _ => Speed::Standard,
    }
}

impl Reader {
    fn is_copy(&mut self, at: i64) -> bool {
        let Some(last) = self.copied_at else { return false };
        if at - last < COPY_GAP_MS {
            self.copied_at = Some(at);
            return true;
        }
        self.copied_at = None;
        self.last = None;
        false
    }

    fn tell(&mut self, totals: Counts, at: i64) {
        self.totals = Some(totals);
        self.totals_at = Some(self.totals_at.map_or(at, |last| last.max(at)));
    }

    fn rebase(&mut self, totals: Counts, at: i64) {
        self.tell(totals, at);
        self.pending.clear();
        if is_empty(totals) {
            self.started = None;
        }
    }

    fn request(&self, at: i64, counts: Counts) -> Request {
        Request { at, model: self.model.clone(), speed: self.speed, counts }
    }

    fn record(&self, request: Request, key: Option<String>) -> Record {
        let [input, cached, written, output, reasoning, _] = request.counts.map(|count| count as u64);
        let totals = Totals { input: input - cached - written, cache_read: cached, cache_write: written, cache_write_1h: 0, output, reasoning };
        Record { at: request.at, model: request.model, session: self.session.clone().unwrap_or_default(), totals, reported_cost: None, speed: request.speed, key }
    }

    /// A request told by itself.
    fn listed(&mut self, at: i64, payload: &Value, found: &mut Vec<Record>) {
        let Some(counts) = counts(&payload["usage"]).filter(|_| !self.model.is_empty()) else { return };
        if self.is_copy(at) {
            return;
        }
        let request = self.request(at, counts);
        let Some(id) = payload["response_id"].as_str().filter(|id| !id.is_empty()) else {
            self.is_listed = false;
            self.pending.push(request);
            return;
        };
        self.is_listed = true;
        let pending = std::mem::take(&mut self.pending);
        let sum = pending.iter().fold(self.totals.unwrap_or_default(), |sum, request| plus(sum, request.counts));
        self.tell(plus(sum, counts), at);
        found.extend(pending.into_iter().map(|request| self.record(request, None)));
        let key = json!(["codex", self.session, id]).to_string();
        found.push(self.record(request, Some(key)));
    }

    /// The requests the last totals did not tell of, when they explain all of the gap.
    fn unreported(pending: &[Request], gap: Counts, last: Counts) -> Option<Vec<Request>> {
        let (end, before) = pending.split_last()?;
        if pending.iter().fold(Counts::default(), |sum, request| plus(sum, request.counts)) != gap {
            return None;
        }
        let rest = Request { counts: valid(minus(end.counts, last))?, ..end.clone() };
        Some(before.iter().cloned().chain([rest]).filter(|request| !is_empty(request.counts)).collect())
    }

    /// The last request and the totals with it.
    fn counted(&mut self, at: i64, info: &Value, found: &mut Vec<Record>) {
        if !info.is_object() || self.model.is_empty() {
            return;
        }
        let last = counts(&info["last_token_usage"]);
        let has_totals = !info["total_token_usage"].is_null();
        let totals = counts(&info["total_token_usage"]);
        if self.is_copy(at) {
            match (totals, last) {
                (Some(totals), _) => self.rebase(totals, at),
                (None, Some(last)) if !has_totals && self.last != Some(last) => self.tell(plus(self.totals.unwrap_or_default(), last), at),
                _ => {}
            }
            self.last = last;
            return;
        }
        if self.is_listed {
            if let Some(totals) = totals {
                self.rebase(totals, at);
            }
            return;
        }
        let (previous, previous_at, pending) = (self.totals, self.totals_at, self.pending.clone());
        if let Some(totals) = totals {
            self.rebase(totals, at);
        }
        let Some(last) = last.filter(|_| !has_totals || totals.is_some()) else { return self.malformed.push(at) };
        // The size of the context after it was made smaller, not a request.
        if is_empty(last) {
            self.last = None;
            return;
        }
        if totals.is_some() && totals == previous {
            return;
        }
        if last[5] != last[0] + last[3] {
            return self.malformed.push(at);
        }
        let Some(totals) = totals else {
            if self.last != Some(last) {
                self.tell(plus(previous.unwrap_or_default(), last), at);
                self.last = Some(last);
                found.push(self.record(self.request(at, last), None));
            }
            return;
        };
        let restarted = totals == last;
        // The very event again, not a second one with the same counts.
        if restarted && self.started == Some((at, last)) {
            (self.totals, self.totals_at) = (previous, previous_at);
            return;
        }
        let lowered = previous.is_some_and(|previous| (0..6).any(|index| totals[index] < previous[index]));
        let rewound = lowered && previous_at.is_some_and(|before| at > before);
        let agrees = match previous {
            Some(previous) if !rewound => minus(totals, previous) == last,
            _ => valid(minus(totals, last)).is_some(),
        };
        let mut unreported = Vec::new();
        if !restarted && !agrees {
            let Some(bridged) = previous.and_then(|previous| Reader::unreported(&pending, minus(totals, previous), last)) else {
                // An old event told again is not where the count goes on from.
                if previous_at.is_some_and(|before| at < before || (at == before && lowered && !is_empty(totals))) {
                    self.totals = previous;
                    self.pending = pending;
                }
                return self.malformed.push(at);
            };
            unreported = bridged;
        } else if !restarted && rewound && !pending.is_empty() {
            let known = usize::from(pending.last().is_some_and(|request| request.counts == last));
            self.malformed.extend(std::iter::repeat_n(at, pending.len() - known));
        }
        if restarted {
            self.started = Some((at, last));
        }
        self.last = Some(last);
        found.extend(unreported.into_iter().map(|request| self.record(request, None)));
        found.push(self.record(self.request(at, last), None));
    }
}

impl super::Reader for Reader {
    fn markers(&self) -> &'static [&'static str] {
        &["\"token_count\"", "\"token_usage_record\"", "\"turn_context\"", "\"thread_settings_applied\"", "\"session_meta\""]
    }

    fn read(&mut self, line: &Value, found: &mut Vec<Record>) {
        let (payload, at) = (&line["payload"], time(&line["timestamp"]));
        match line["type"].as_str() {
            // Only the first is this conversation's; the others came with copied history.
            Some("session_meta") => {
                if self.session.is_none() {
                    self.session = Some(payload["id"].as_str().or_else(|| payload["session_id"].as_str()).unwrap_or_default().to_owned());
                    let forked = payload["forked_from_id"].is_string() || payload["source"]["subagent"]["thread_spawn"]["parent_thread_id"].is_string();
                    self.copied_at = at.filter(|_| forked);
                }
            }
            Some("turn_context") => {
                self.is_listed = false;
                if let Some(model) = payload["model"].as_str() {
                    self.model = model.to_owned();
                }
            }
            Some("token_usage_record") => {
                if let Some(at) = at {
                    self.listed(at, payload, found);
                }
            }
            _ if payload["type"] == "thread_settings_applied" => self.speed = speed(&payload["thread_settings"]["service_tier"]),
            _ if payload["type"] == "token_count" => {
                if let Some(at) = at {
                    self.counted(at, &payload["info"], found);
                }
            }
            _ => {}
        }
    }

    fn malformed(&self) -> &[i64] {
        &self.malformed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usage::Reader as _;

    fn read(lines: &[Value]) -> (Vec<u64>, usize) {
        let (mut reader, mut found) = (Reader::default(), Vec::new());
        lines.iter().for_each(|line| reader.read(line, &mut found));
        (found.iter().map(|record| record.totals.input + record.totals.cache_read).collect(), reader.malformed.len())
    }

    fn line(second: u32, kind: &str, payload: Value) -> Value {
        json!({ "timestamp": format!("2026-01-01T00:00:{second:02}Z"), "type": kind, "payload": payload })
    }

    fn usage(input: u64) -> Value {
        json!({ "input_tokens": input, "cached_input_tokens": input / 2, "output_tokens": 1, "total_tokens": input + 1 })
    }

    /// Totals of `requests` requests that read `total` tokens.
    fn count(second: u32, last: u64, total: u64, requests: u64) -> Value {
        let totals = json!({ "input_tokens": total, "cached_input_tokens": total / 2, "output_tokens": requests, "total_tokens": total + requests });
        line(second, "event_msg", json!({ "type": "token_count", "info": { "last_token_usage": usage(last), "total_token_usage": totals } }))
    }

    fn start(meta: Value) -> [Value; 2] {
        [line(0, "session_meta", meta), line(0, "turn_context", json!({ "model": "gpt" }))]
    }

    #[test]
    fn totals_told_twice_or_started_over_count_right() {
        let mut lines = start(json!({ "id": "s" })).to_vec();
        lines.extend([count(1, 10, 10, 1), count(2, 20, 30, 2), count(3, 20, 30, 2), count(4, 8, 8, 1), count(4, 8, 8, 1), count(5, 4, 12, 2)]);
        assert_eq!(read(&lines), (vec![10, 20, 8, 4], 0));
        // Totals that do not follow are not counted, but are gone on from.
        lines.extend([count(6, 4, 100, 9), count(7, 2, 102, 10)]);
        assert_eq!(read(&lines), (vec![10, 20, 8, 4, 2], 1));
    }

    #[test]
    fn a_forks_copied_history_is_not_its_own() {
        let mut lines = start(json!({ "id": "f", "forked_from_id": "s" })).to_vec();
        lines.extend([count(0, 10, 10, 1), count(0, 20, 30, 2), count(9, 6, 36, 3)]);
        assert_eq!(read(&lines), (vec![6], 0));
    }

    #[test]
    fn listed_requests_count_over_totals() {
        let listed = |second: u32, id: &str, input: u64| line(second, "token_usage_record", json!({ "response_id": id, "usage": usage(input) }));
        let mut lines = start(json!({ "id": "s" })).to_vec();
        lines.extend([listed(1, "a", 10), count(1, 10, 10, 1), listed(2, "b", 40), count(2, 6, 16, 2)]);
        assert_eq!(read(&lines), (vec![10, 40], 0));
        // Without ids, the totals tell which request was cut short before its own.
        let mut lines = start(json!({ "id": "s" })).to_vec();
        lines.extend([count(1, 10, 10, 1), listed(2, "", 40), listed(3, "", 6), count(3, 6, 56, 3)]);
        assert_eq!(read(&lines), (vec![10, 40, 6], 0));
    }
}
