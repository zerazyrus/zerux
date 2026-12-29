//! The saved SSH hosts, in `<data_dir>/ssh-targets.json`.

use crate::types::{SshTarget, SshTargetCreateInput};
use futures::future::BoxFuture;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

pub trait AppHost: Send + Sync {
    /// Saved SSH hosts, without runtime-owned ones.
    fn list_targets(&self) -> Vec<SshTarget>;
    fn add_target(&self, input: SshTargetCreateInput) -> BoxFuture<'_, Result<SshTarget, String>>;
}

struct TargetsCache {
    loaded_at: Option<SystemTime>,
    targets: Vec<SshTarget>,
}

pub struct FileAppHost {
    targets_path: PathBuf,
    cache: Mutex<TargetsCache>,
}

impl FileAppHost {
    pub fn new(targets_path: PathBuf) -> Self {
        FileAppHost { targets_path, cache: Mutex::new(TargetsCache { loaded_at: None, targets: vec![] }) }
    }

    fn mtime(&self) -> Option<SystemTime> {
        std::fs::metadata(&self.targets_path).and_then(|m| m.modified()).ok()
    }

    fn load(&self) -> Vec<SshTarget> {
        let mut cache = self.cache.lock().unwrap();
        let mtime = self.mtime();
        if cache.loaded_at != mtime {
            if let Some(targets) = std::fs::read(&self.targets_path).ok().and_then(|b| serde_json::from_slice::<Vec<SshTarget>>(&b).ok()) {
                cache.targets = targets;
            }
            cache.loaded_at = mtime;
        }
        cache.targets.clone()
    }
}

impl FileAppHost {
    /// Keeps hosts under the ids they already have; one that is here stays as it is. The labels added.
    pub fn add_all(&self, new: Vec<SshTarget>) -> Result<Vec<String>, String> {
        let mut targets = self.load();
        let new: Vec<SshTarget> = new.into_iter().filter(|target| !targets.iter().any(|known| known.id == target.id)).collect();
        let labels = new.iter().map(|target| target.label.clone()).collect();
        targets.extend(new);
        self.keep(targets)?;
        Ok(labels)
    }

    fn keep(&self, targets: Vec<SshTarget>) -> Result<(), String> {
        write_targets(&self.targets_path, &targets).map_err(|e| e.to_string())?;
        let mut cache = self.cache.lock().unwrap();
        cache.targets = targets;
        cache.loaded_at = self.mtime();
        Ok(())
    }
}

fn write_targets(path: &Path, targets: &[SshTarget]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let temp = PathBuf::from(format!("{}.tmp", path.display()));
    std::fs::write(&temp, format!("{}\n", serde_json::to_string_pretty(targets)?))?;
    std::fs::rename(temp, path)
}

fn random_base36(len: usize) -> String {
    use rand::Rng;
    let mut rng = rand::rng();
    (0..len).map(|_| std::char::from_digit(rng.random_range(0..36), 36).unwrap()).collect()
}

impl AppHost for FileAppHost {
    fn list_targets(&self) -> Vec<SshTarget> {
        self.load().into_iter().filter(|t| t.owner.is_none()).collect()
    }

    fn add_target(&self, input: SshTargetCreateInput) -> BoxFuture<'_, Result<SshTarget, String>> {
        Box::pin(async move {
            let mut targets = self.load();
            let generation = targets.iter().filter_map(|t| t.extra.get("generation").and_then(Value::as_u64)).max().unwrap_or(0) + 1;
            let millis = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
            let mut extra = serde_json::Map::new();
            extra.insert("generation".into(), Value::from(generation));
            let target = SshTarget {
                id: format!("ssh-{millis}-{}", random_base36(6)),
                label: input.label,
                config_host: Some(input.config_host),
                host: input.host,
                port: u32::try_from(input.port).map_err(|_| "Invalid port".to_owned())?,
                username: input.username,
                identity_file: input.identity_file,
                source: Some(input.source),
                extra,
                ..Default::default()
            };
            targets.push(target.clone());
            self.keep(targets)?;
            Ok(target)
        })
    }
}
