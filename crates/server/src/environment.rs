//! The environment descriptor: which machine this server runs on and what it supports.

use std::io;
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, LazyLock};

use axum::Json;
use axum::extract::State as Extract;
use serde_json::{Map, Value, json};

use crate::State;

/// The protocol generation of the UI's orchestration contract.
pub const ORCHESTRATION_PROTOCOL_VERSION: u32 = 2;

/// The UI's own version: the server reports the same one so the UI never asks it to update.
pub static SERVER_VERSION: LazyLock<String> = LazyLock::new(|| {
    let manifest: Value = serde_json::from_str(include_str!("../../../ui/apps/web/package.json")).expect("web package.json");
    manifest["version"].as_str().expect("web package version").to_owned()
});

/// Every capability is optional; the UI only offers what is listed.
const CAPABILITIES: &[&str] = &[
    "attachmentUploads",
    "questionAttachments",
    "inlineMessageContext",
    "threadForceStop",
    "threadTitleRegeneration",
    "requiredWorktreeBootstrap",
    "worktreeLaunchWithoutBaseRef",
    "sideChats",
    "vcsBranchStatus",
    "threadSettlement",
    "threadSnooze",
    "threadPinning",
    "threadPinReorder",
    "threadActiveReorder",
    "threadVisitedTracking",
    "threadAutoSettleOptOut",
    "threadStop",
    "threadProjectFromScratch",
    "threadWorkspaceMoves",
    "threadGroups",
    "localServerStop",
    "commandOutputStreaming",
    "projectCloneTracking",
    "projectOrganization",
    "projectSettingsOverrides",
    "projectProviderInstanceOverrides",
    "projectWorktreeCleanup",
    "settledWorktreeCleanup",
    "worktreesDirectory",
    "storageCleanup",
    "storageCleanupRun",
    "textGeneratorUpdates",
    "secretSourceCheck",
    "oneTimeSchedules",
    "scheduledTaskThreadModes",
    "scheduledTaskSendMode",
    "scheduledTaskGateScripts",
    "freshContext",
    "usageModelAliases",
    "agentMcpServerUpdates",
    "htmlPreviewTheme",
];

pub struct Environment {
    pub id: String,
    pub label: String,
    machine: Option<&'static str>,
}

/// The kind of Mac this is, for the icon beside its name.
fn machine_kind() -> Option<&'static str> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let run = |program: &str, args: &[&str]| Command::new(program).args(args).output().ok().map(|out| String::from_utf8_lossy(&out.stdout).to_lowercase().replace(' ', ""));
    // Apple silicon names the product; on Intel the model itself does.
    let product = run("ioreg", &["-rd1", "-n", "product"]).and_then(|text| Some(text.split("\"product-name\"=<\"").nth(1)?.to_owned()));
    let name = product.or_else(|| run("sysctl", &["-n", "hw.model"]))?;
    let kinds = [("macmini", "mac-mini"), ("macstudio", "mac-studio"), ("macbook", "laptop"), ("imac", "desktop"), ("macpro", "desktop")];
    kinds.iter().find(|(start, _)| name.starts_with(start)).map(|(_, kind)| *kind)
}

/// The name the Mac shows when sharing (e.g. "Zera's MacBook Pro"), else the host name.
fn machine_label() -> String {
    let run = |program: &str, args: &[&str]| {
        Command::new(program)
            .args(args)
            .output()
            .ok()
            .and_then(|out| String::from_utf8(out.stdout).ok())
            .map(|text| text.trim().to_owned())
            .filter(|text| !text.is_empty())
    };
    let label = if cfg!(target_os = "macos") { run("scutil", &["--get", "ComputerName"]) } else { None };
    label.or_else(|| run("hostname", &[])).unwrap_or_else(|| "This computer".into())
}

impl Environment {
    /// Reads the environment id kept in `data_dir`, creating it on first run.
    pub fn load(data_dir: &Path) -> io::Result<Self> {
        let file = data_dir.join("environment-id");
        let id = match std::fs::read_to_string(&file) {
            Ok(text) if !text.trim().is_empty() => text.trim().to_owned(),
            _ => {
                let id = uuid::Uuid::new_v4().to_string();
                std::fs::write(&file, &id)?;
                id
            }
        };
        Ok(Environment { id, label: machine_label(), machine: machine_kind() })
    }

    pub fn descriptor(&self) -> Value {
        let os = match std::env::consts::OS {
            "macos" => "darwin",
            "linux" => "linux",
            "windows" => "windows",
            _ => "unknown",
        };
        let arch = match std::env::consts::ARCH {
            "aarch64" => "arm64",
            "x86_64" => "x64",
            _ => "other",
        };
        let mut capabilities: Map<String, Value> = CAPABILITIES.iter().map(|name| ((*name).to_owned(), json!(true))).collect();
        capabilities.insert("fileAttachments".into(), json!({ "maxUploadBytes": 50 * 1024 * 1024 }));
        let mut platform = json!({ "os": os, "arch": arch });
        if let Some(machine) = self.machine {
            platform["machine"] = json!(machine);
        }
        json!({
            "environmentId": self.id,
            "label": self.label,
            "platform": platform,
            "serverVersion": *SERVER_VERSION,
            "orchestrationProtocolVersion": ORCHESTRATION_PROTOCOL_VERSION,
            "capabilities": capabilities,
        })
    }
}

pub async fn descriptor(Extract(state): Extract<Arc<State>>) -> Json<Value> {
    Json(state.environment.descriptor())
}
