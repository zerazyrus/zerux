//! Permission modes Claude's own settings turn off in a folder, read from the files without
//! starting Claude.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::files::{self, Source};
use crate::{State, instances};

fn auto_disabled(settings: &Value) -> bool {
    settings["disableAutoMode"] == "disable" || settings["permissions"]["disableAutoMode"] == "disable"
}

/// Who turned auto mode off for `cwd`; the broadest one when several did.
fn auto_disabled_by(config: &Path, cwd: &Path, args: &[String]) -> Option<&'static str> {
    let mut found: Vec<&str> = Vec::new();
    if auto_disabled(&files::read(&config.join("remote-settings.json"))) {
        found.push("managed-settings");
    }
    for (source, path) in files::settings(config, Some(cwd)) {
        if auto_disabled(&files::read(&path)) {
            found.push(match source {
                Source::Managed => "managed-settings",
                Source::User => "user-settings",
                Source::Project | Source::Local => "project-settings",
            });
        }
    }
    let launch = args.iter().enumerate().find_map(|(index, arg)| arg.strip_prefix("--settings=").or_else(|| args.get(index + 1).filter(|_| arg == "--settings").map(String::as_str)));
    if let Some(launch) = launch {
        let settings = if launch.trim_start().starts_with('{') { files::parse(launch) } else { files::read(&cwd.join(launch)) };
        if auto_disabled(&settings) {
            found.push("user-settings");
        }
    }
    ["managed-settings", "user-settings", "project-settings"].into_iter().find(|reason| found.contains(reason))
}

pub async fn runtime_modes(state: &State, id: &str, cwd: &Path) -> Vec<Value> {
    let Ok(program) = instances::program(state, id).await else { return Vec::new() };
    let (config, cwd): (PathBuf, PathBuf) = (super::config_folder(&program), cwd.to_owned());
    let reason = tokio::task::spawn_blocking(move || auto_disabled_by(&config, &cwd, &program.args)).await.ok().flatten();
    reason.map(|reason| json!({ "mode": "auto", "reason": reason })).into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_broadest_setting_is_named() {
        let dir = tempfile::tempdir().unwrap();
        let (config, cwd) = (dir.path().join("home"), dir.path().join("work"));
        std::fs::create_dir_all(cwd.join(".claude")).unwrap();
        std::fs::create_dir_all(&config).unwrap();
        assert_eq!(auto_disabled_by(&config, &cwd, &[]), None);
        std::fs::write(cwd.join(".claude/settings.json"), r#"{ "permissions": { "disableAutoMode": "disable" } }"#).unwrap();
        assert_eq!(auto_disabled_by(&config, &cwd, &[]), Some("project-settings"));
        assert_eq!(auto_disabled_by(&config, &cwd, &["--settings".into(), r#"{"disableAutoMode":"disable"}"#.into()]), Some("user-settings"));
    }
}
