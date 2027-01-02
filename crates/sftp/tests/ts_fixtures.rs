//! The pure logic against recorded outputs (`fixtures/ts-fixtures.json`).

use serde_json::{json, Value};
use zerux_sftp::endpoint::{append_ssh_target_destination_args, resolve_effective_proxy, resolve_effective_ssh_endpoint};
use zerux_sftp::ignore::IgnoreMatcher;
use zerux_sftp::js::{json_parse_error, quote_posix_shell, quote_posix_shell_unless_plain, Jv};
use zerux_sftp::path_mapping::*;
use zerux_sftp::profile_editing::*;
use zerux_sftp::schema::connections_file;
use zerux_sftp::ssh_config::{parse_ssh_g_output, passwd_user, SshResolvedConfig};
use zerux_sftp::sudo_command::*;
use zerux_sftp::transfers::compare_remote_names;
use zerux_sftp::types::{SftpConnectionProfile, SftpWorkspaceConnections, SshTarget};
use zerux_sftp::vscode_import::{decide_ssh_target, vs_code_terminal_command, SshAliasRoute};
use zerux_sftp::vscode_json::*;

const FIXTURE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/ts-fixtures.json");

/// `%d` in `ssh -G` identity files is the passwd home of whoever generated the fixtures, and `HOME`
/// where there is no passwd file.
fn with_local_home(text: &str) -> Value {
    let home = passwd_user().map_or_else(home_dir, |(_, home)| home);
    serde_json::from_str(&text.replace("/Users/me/", &format!("{home}/"))).unwrap()
}

fn fixtures() -> Value {
    with_local_home(&std::fs::read_to_string(FIXTURE).unwrap())
}

fn outcome<T: serde::Serialize>(result: Result<T, String>) -> Value {
    match result {
        Ok(value) => json!({ "ok": value }),
        Err(err) => json!({ "err": err }),
    }
}

fn expected_outcome(case: &Value) -> Value {
    match case.get("err") {
        Some(err) => json!({ "err": err }),
        None => json!({ "ok": case["ok"] }),
    }
}

fn s(v: &Value) -> &str {
    v.as_str().unwrap()
}

fn opt_s(v: &Value) -> Option<&str> {
    v.as_str()
}

fn sudo_ops(ops: &Value) -> Vec<SudoWriteOp> {
    ops.as_array()
        .unwrap()
        .iter()
        .map(|op| match s(&op["kind"]) {
            "dir" => SudoWriteOp::Dir { path: s(&op["path"]).into() },
            _ => SudoWriteOp::File { temp: s(&op["temp"]).into(), path: s(&op["path"]).into() },
        })
        .collect()
}

fn resolved_config(v: &Value) -> SshResolvedConfig {
    SshResolvedConfig {
        hostname: s(&v["hostname"]).into(),
        user: v["user"].as_str().map(Into::into),
        port: v["port"].as_u64().unwrap() as u32,
        identity_file: serde_json::from_value(v["identityFile"].clone()).unwrap(),
        identity_agent: v["identityAgent"].as_str().map(Into::into),
        identities_only: v["identitiesOnly"].as_bool().unwrap(),
        forward_agent: v["forwardAgent"].as_bool().unwrap(),
        proxy_command: v["proxyCommand"].as_str().map(Into::into),
        proxy_jump: v["proxyJump"].as_str().map(Into::into),
    }
}

#[test]
fn matches_typescript_outputs() {
    // SAFETY: this test binary has a single test, so nothing reads the environment concurrently.
    unsafe { std::env::set_var("HOME", "/home/fixture") };
    let f = fixtures();

    for group in f["ignore"].as_array().unwrap() {
        let patterns: Vec<String> = serde_json::from_value(group["patterns"].clone()).unwrap();
        let matcher = IgnoreMatcher::new(&patterns);
        for case in group["cases"].as_array().unwrap() {
            let (path, dir, want) = (s(&case[0]), case[1].as_bool().unwrap(), case[2].as_bool().unwrap());
            assert_eq!(matcher.is_ignored(path, dir), want, "ignore {patterns:?} {path:?} dir={dir}");
        }
    }

    for case in f["pathMapping"].as_array().unwrap() {
        let a: Vec<&str> = case["args"].as_array().unwrap().iter().map(s).collect();
        let got = match s(&case["fn"]) {
            "localToRemotePath" => local_to_remote_path(a[0], a[1], a[2]),
            "remoteToLocalPath" => remote_to_local_path(a[0], a[1], a[2]),
            "localRelativePath" => local_relative_path(a[0], a[1]),
            _ => remote_relative_path(a[0], a[1]),
        };
        assert_eq!(outcome(got), expected_outcome(case), "{case}");
    }

    for case in f["vscodeJson"].as_array().unwrap() {
        let text = s(&case["text"]);
        match parse_vs_code_sftp_json(text) {
            Err(err) => assert_eq!(Some(err.as_str()), case["err"].as_str(), "parse {text:?}"),
            Ok(entry) => {
                assert!(case.get("err").is_none(), "parse {text:?} should fail with {}", case["err"]);
                let names = vs_code_sftp_profile_names(&entry);
                assert_eq!(json!(names), case["names"], "names {text:?}");
                for expected in case["profiles"].as_array().unwrap() {
                    let got = outcome(resolve_vs_code_sftp_profile(&entry, s(&expected["name"])));
                    assert_eq!(got, expected_outcome(expected), "resolve {text:?} {}", expected["name"]);
                }
            }
        }
    }

    for case in f["normalizeRemote"].as_array().unwrap() {
        assert_eq!(normalize_remote_path(s(&case[0])), s(&case[1]), "{case}");
    }

    let targets: Vec<SshTarget> = serde_json::from_value(json!([{ "id": "t1", "label": "h", "host": "h", "port": 22, "username": "u" }])).unwrap();
    for case in f["editing"].as_array().unwrap() {
        let connections: Option<SftpWorkspaceConnections> = serde_json::from_value(case["connections"].clone()).unwrap();
        let name = opt_s(&case["name"]);
        let got = match s(&case["op"]) {
            "save" => {
                let profile: SftpConnectionProfile = serde_json::from_value(case["profile"].clone()).unwrap();
                outcome(with_saved_sftp_profile(connections.as_ref(), name, &profile, &targets))
            }
            "without" => outcome(without_sftp_profile(connections.as_ref(), name.unwrap())),
            _ => outcome(with_active_sftp_profile(connections.as_ref(), name.unwrap())),
        };
        assert_eq!(got, expected_outcome(case), "{case}");
    }
    for case in f["activeProfile"].as_array().unwrap() {
        let connections: SftpWorkspaceConnections = serde_json::from_value(case[0].clone()).unwrap();
        assert_eq!(active_sftp_profile(&connections).name, s(&case[1]));
    }

    for case in f["decide"].as_array().unwrap() {
        let profile = &case["profile"];
        let profile = VsCodeSftpProfile {
            name: s(&profile["name"]).into(),
            host: s(&profile["host"]).into(),
            port: profile["port"].as_u64(),
            username: profile["username"].as_str().map(Into::into),
            uses_secret: profile["usesSecret"].as_bool().unwrap(),
            private_key_path: profile["privateKeyPath"].as_str().map(Into::into),
            remote_path: s(&profile["remotePath"]).into(),
            context: s(&profile["context"]).into(),
            upload_on_save: profile["uploadOnSave"].as_bool().unwrap(),
            ssh_custom_params: profile["sshCustomParams"].as_str().map(Into::into),
            ignore: serde_json::from_value(profile["ignore"].clone()).unwrap(),
        };
        let targets: Vec<SshTarget> = serde_json::from_value(case["targets"].clone()).unwrap();
        let route = case["route"].as_object().map(|r| SshAliasRoute {
            hostname: s(&r["hostname"]).into(),
            port: r["port"].as_u64().unwrap(),
            username: s(&r["username"]).into(),
        });
        let got = serde_json::to_value(decide_ssh_target(&profile, &targets, route.as_ref())).unwrap();
        assert_eq!(got, case["ok"], "{case}");
    }

    for case in f["terminal"].as_array().unwrap() {
        assert_eq!(json!(vs_code_terminal_command(opt_s(&case[0]))), case[1], "{case}");
    }

    let sudo = &f["sudo"];
    for case in sudo["scripts"].as_array().unwrap() {
        let script = build_sudo_write_script(&sudo_ops(&case["ops"]));
        assert_eq!(script, s(&case["script"]));
        assert_eq!(build_sudo_command(&script), s(&case["command"]));
    }
    for case in sudo["batches"].as_array().unwrap() {
        let ops = sudo_ops(&case["ops"]);
        let sizes: Vec<usize> = batch_sudo_ops(&ops, |op| op, case["max"].as_u64().unwrap() as usize).iter().map(Vec::len).collect();
        assert_eq!(json!(sizes), case["sizes"], "max {}", case["max"]);
    }
    for case in sudo["classify"].as_array().unwrap() {
        let kind = match classify_sudo_failure(s(&case[0])) {
            SudoFailureKind::PasswordWrong => "password-wrong",
            SudoFailureKind::PasswordRequired => "password-required",
            SudoFailureKind::NotAllowed => "not-allowed",
            SudoFailureKind::Failed => "failed",
        };
        assert_eq!(kind, s(&case[1]), "{case}");
    }
    for case in sudo["meaningful"].as_array().unwrap() {
        assert_eq!(meaningful_sudo_stderr(s(&case[0])), s(&case[1]), "{case}");
    }
    for case in sudo["failures"].as_array().unwrap() {
        let error = sudo_failure_error(case["exitCode"].as_u64().map(|c| c as u32), s(&case["stderr"]), s(&case["account"]));
        assert_eq!(error.message, s(&case["message"]), "{case}");
        assert_eq!(error.code, opt_s(&case["code"]), "{case}");
    }

    for case in f["sshG"].as_array().unwrap() {
        let mut got = serde_json::to_value(parse_ssh_g_output(s(&case["stdout"]))).unwrap();
        for key in ["user", "identityAgent", "proxyCommand", "proxyJump"] {
            got.as_object_mut().unwrap().entry(key).or_insert(Value::Null);
        }
        assert_eq!(got, case["ok"], "{}", case["stdout"]);
    }

    let resolved = [
        None,
        Some(resolved_config(&json!({ "hostname": "10.9.9.9", "user": "cfguser", "port": 2201, "identityFile": [], "identitiesOnly": false, "forwardAgent": false, "proxyCommand": "nc %h %p" }))),
        Some(resolved_config(&json!({ "hostname": "jump-target", "port": 22, "identityFile": [], "identitiesOnly": false, "forwardAgent": false, "proxyJump": "b1, b2 ,b3" }))),
    ];
    for case in f["endpoint"].as_array().unwrap() {
        let target: SshTarget = serde_json::from_value(case["target"].clone()).unwrap();
        let r = resolved[case["resolved"].as_u64().unwrap() as usize].as_ref();
        let (host, port, username) = resolve_effective_ssh_endpoint(&target, r);
        assert_eq!(json!({ "host": host, "port": port, "username": username }), case["endpoint"], "{case}");
        assert_eq!(serde_json::to_value(resolve_effective_proxy(&target, r)).unwrap(), case["proxy"], "{case}");
    }
    for case in f["sshArgs"].as_array().unwrap() {
        let target: SshTarget = serde_json::from_value(case["target"].clone()).unwrap();
        let mut args = Vec::new();
        append_ssh_target_destination_args(&mut args, &target);
        assert_eq!(json!(args), case["args"], "{case}");
    }
    for case in f["quoting"].as_array().unwrap() {
        assert_eq!(quote_posix_shell(s(&case[0])), s(&case[1]));
        assert_eq!(quote_posix_shell_unless_plain(s(&case[0])), s(&case[2]));
    }

    let collator = &f["collator"];
    let mut names: Vec<String> = serde_json::from_value(collator["names"].clone()).unwrap();
    names.sort_by(|a, b| compare_remote_names(a, b));
    assert_eq!(json!(names), collator["sorted"]);
    for case in collator["pairs"].as_array().unwrap() {
        assert_eq!(compare_remote_names(s(&case[0]), s(&case[1])) as i64, case[2].as_i64().unwrap(), "{case}");
    }

    for case in f["store"].as_array().unwrap() {
        let got = match connections_file(&Jv::from_json(&case["value"])) {
            Ok(file) => json!({ "ok": file }),
            Err(issue) => json!({ "err": issue.message }),
        };
        assert_eq!(got, expected_outcome(case), "{case}");
    }

    for case in f["jsonParse"].as_array().unwrap() {
        assert_eq!(json_parse_error(s(&case[0])).as_deref(), opt_s(&case[1]), "JSON.parse({:?})", case[0]);
    }
}
