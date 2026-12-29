//! getSettings / setSettings: persistence and fallbacks.

use serde_json::{Value, json};
use zerux_git_graph::Service;

fn valid() -> Value {
    json!({
        "initialBranches": null,
        "showStashes": true,
        "showTags": false,
        "includeReflogs": false,
        "firstParentOnly": true,
        "hiddenRemotes": ["fork"],
        "issueLinking": { "issueRegex": "#(\\d+)", "issueUrl": "https://x/$1" }
    })
}

#[tokio::test]
async fn settings_persist_and_fall_back_to_defaults() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    // Not alphabetical, to show the file's entry order survives a save.
    let stored = format!(
        r#"{{"partial": {{"showTags": false, "extra": 1}}, "broken": {{"showTags": "no"}}, "array": [1, 2], "full": {}}}"#,
        valid()
    );
    std::fs::write(data.join("git-graph-repos.json"), &stored).unwrap();

    let svc = Service::new(data.clone());
    let get = |id: &'static str| svc.invoke("getSettings", vec![json!(id)]);
    let defaults = json!({
        "initialBranches": null, "showStashes": true, "showTags": true, "includeReflogs": false,
        "firstParentOnly": false, "hiddenRemotes": [], "issueLinking": null
    });
    assert_eq!(get("unknown").await.unwrap(), defaults);
    let mut partial = defaults.clone();
    partial["showTags"] = json!(false);
    assert_eq!(get("partial").await.unwrap(), partial);
    assert_eq!(get("broken").await.unwrap(), defaults);
    assert_eq!(get("array").await.unwrap(), defaults);
    assert_eq!(get("full").await.unwrap(), valid());

    let mut next = valid();
    next["initialBranches"] = json!(["refs/heads/main"]);
    next["ignored"] = json!(true);
    let saved = svc
        .invoke("setSettings", vec![json!("partial"), next.clone()])
        .await
        .unwrap();
    assert_eq!(saved, Value::Null);
    next.as_object_mut().unwrap().remove("ignored");
    assert_eq!(get("partial").await.unwrap(), next);

    let written = std::fs::read_to_string(data.join("git-graph-repos.json")).unwrap();
    assert!(!data.join("git-graph-repos.json.tmp").exists());
    let keys: Vec<String> = serde_json::from_str::<indexmap::IndexMap<String, Value>>(&written)
        .unwrap()
        .into_keys()
        .collect();
    assert_eq!(keys, ["partial", "broken", "array", "full"], "entry order kept");
    // The saved entry is written in the schema's field order, two-space indented.
    assert!(written.contains(
        "  \"partial\": {\n    \"initialBranches\": [\n      \"refs/heads/main\"\n    ],\n    \"showStashes\": true,"
    ));

    // After a restart.
    let svc = Service::new(data);
    let got = svc.invoke("getSettings", vec![json!("partial")]).await.unwrap();
    assert_eq!(got, next);
}

#[tokio::test]
async fn unreadable_store_reads_as_empty() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("git-graph-repos.json"), "[1,2]").unwrap();
    let svc = Service::new(data.clone());
    let got = svc.invoke("getSettings", vec![json!("x")]).await.unwrap();
    assert_eq!(got["showStashes"], true);
    svc.invoke("setSettings", vec![json!("x"), valid()]).await.unwrap();
    let written: Value =
        serde_json::from_str(&std::fs::read_to_string(data.join("git-graph-repos.json")).unwrap())
            .unwrap();
    assert_eq!(written, json!({ "x": valid() }));
}
