//! Runs every case of `parity/cases.json` against a scripted PMS server (`parity/scenario.json`)
//! and compares each result, and every request it sent, with `parity/ts-expected.json`.

#[path = "parity/mock.rs"]
mod mock;

use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use zerux_pms::{SecretStore, Service, ServiceOptions};

#[derive(Default)]
struct MemoryStore(Mutex<Option<String>>);

impl SecretStore for MemoryStore {
    fn get(&self) -> Result<Option<String>, String> {
        Ok(self.0.lock().unwrap().clone())
    }
    fn set(&self, value: &str) -> Result<(), String> {
        *self.0.lock().unwrap() = Some(value.into());
        Ok(())
    }
    fn delete(&self) -> Result<(), String> {
        *self.0.lock().unwrap() = None;
        Ok(())
    }
}

fn sorted_requests(requests: &[Value]) -> Vec<Value> {
    let mut requests: Vec<Value> = requests.iter().cloned().map(mock::canonical).collect();
    requests.sort_by_cached_key(|request| request.to_string());
    requests
}

#[tokio::test(flavor = "multi_thread")]
async fn channels_match_the_typescript_implementation() {
    let scenario: Value = serde_json::from_str(include_str!("parity/scenario.json")).unwrap();
    let cases: Vec<Value> = serde_json::from_str(include_str!("parity/cases.json")).unwrap();
    let (base, server) = mock::start(scenario, 0).await;

    let today = chrono::Local::now().date_naive();
    let tmp = std::env::temp_dir().to_string_lossy().trim_end_matches('/').to_string();
    let expected_text = include_str!("parity/ts-expected.json")
        .replace("{{TMP}}", &tmp)
        .replace("{{BASE}}", &base)
        .replace("{{TODAY}}", &today.format("%Y-%m-%d").to_string())
        .replace("{{TODAY+1}}", &today.succ_opt().unwrap().format("%Y-%m-%d").to_string());
    let expected: Vec<Value> = serde_json::from_str(&expected_text).unwrap();
    assert_eq!(expected.len(), cases.len(), "re-record ts-expected.json after editing cases.json");

    let data = tempfile::tempdir().unwrap();
    let mut options = ServiceOptions::new(data.path().to_path_buf(), Arc::new(MemoryStore::default()));
    options.skill_config = data.path().join("no-skill-config.json");
    let service = Service::new(options);

    let mut results = Vec::new();
    for case in &cases {
        server.begin_case();
        let arg: Value = serde_json::from_str(&case["arg"].to_string().replace("{{BASE}}", &base)).unwrap();
        let args = if arg.is_null() { vec![] } else { vec![arg] };
        let channel = case["channel"].as_str().unwrap();
        results.push(match service.invoke(channel, args).await {
            Ok(value) => json!({ "ok": value }),
            Err(message) => json!({ "err": message }),
        });
    }

    let segments = server.segments();
    let mut failures = Vec::new();
    for (index, (case, want)) in cases.iter().zip(&expected).enumerate() {
        let name = case["name"].as_str().unwrap();
        if results[index] != want["result"] {
            failures.push(format!(
                "{name}: result\n  ts:   {}\n  rust: {}",
                want["result"], results[index]
            ));
        }
        let got = sorted_requests(&segments[index + 1]);
        let wanted = sorted_requests(want["requests"].as_array().unwrap());
        if got != wanted {
            failures.push(format!(
                "{name}: requests\n  ts:   {}\n  rust: {}",
                serde_json::to_string(&wanted).unwrap(),
                serde_json::to_string(&got).unwrap()
            ));
        }
    }
    assert!(failures.is_empty(), "{} mismatches:\n{}", failures.len(), failures.join("\n\n"));
}
