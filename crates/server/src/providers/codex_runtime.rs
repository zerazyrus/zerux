//! Zerux's own copy of Codex, for instances in the `managed` set-up when the user has no Codex: OpenAI's release package, checked against its published SHA-256,
//! in a folder per version under the data folder.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::{advisory, download};
use crate::State;

const RELEASES: &str = "https://github.com/openai/codex/releases/download";
/// A package without a known size is not read past this.
const MAX_ARCHIVE: u64 = 1024 * 1024 * 1024;
const MAX_ENTRIES: usize = 10_000;
/// The release a first install takes when npm cannot be asked.
const PINNED: &str = "0.166.0";

#[derive(Clone, Debug)]
pub struct Release {
    pub version: String,
    pub sha256: String,
    pub bytes: Option<u64>,
}

fn target() -> Option<(&'static str, &'static str, u64)> {
    Some(match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => ("aarch64-apple-darwin", "55a440cb579f970abe7c79ab181e54b0ea4c419be99f333bbd868eebac9c21f0", 165_951_869),
        ("macos", "x86_64") => ("x86_64-apple-darwin", "1cb65690230be5982c654ba2655e3a3b594dce9c55b780e78bfdfeff829d7ad9", 180_076_524),
        ("linux", "aarch64") => ("aarch64-unknown-linux-musl", "7821b77dda2e6283fb1f63f3165177a271da8833e857cf673c6ca1c9db3bfcc6", 187_370_368),
        ("linux", "x86_64") => ("x86_64-unknown-linux-musl", "1d44b28bc4ac9937d7d3532264baa68a507ce364956a0d4ebb856f331cdee254", 199_694_962),
        ("windows", "aarch64") => ("aarch64-pc-windows-msvc", "9383152a72f97bb5dd148493c8214e4fed38d805aa2c3297cb3739f7f130becf", 187_024_318),
        ("windows", "x86_64") => ("x86_64-pc-windows-msvc", "d559bb88e74d471265857b93b7f19bc250dae527673b9191b33534478093f6bc", 202_589_789),
        _ => return None,
    })
}

/// A program of the package, by its path without the ending Windows gives it.
fn program(path: &str) -> String {
    format!("{path}{}", std::env::consts::EXE_SUFFIX)
}

pub fn pinned() -> Option<Release> {
    let (_, sha256, bytes) = target()?;
    Some(Release { version: PINNED.to_owned(), sha256: sha256.to_owned(), bytes: Some(bytes) })
}

pub fn folder(state: &State) -> PathBuf {
    state.options.data_dir.join("tools/codex")
}

fn file_name(target: &str) -> String {
    format!("codex-package-{target}.tar.gz")
}

fn is_version(text: &str) -> bool {
    !text.is_empty() && text.len() < 64 && text.starts_with(|c: char| c.is_ascii_digit()) && text.chars().all(|c| c.is_ascii_alphanumeric() || ".-".contains(c)) && !text.contains("..")
}

/// OpenAI's newest release, with the checksum it published.
pub async fn newest(state: &State) -> Option<Release> {
    let wait = Duration::from_secs(20);
    let (target, ..) = target()?;
    let latest = download::json(state, "https://registry.npmjs.org/@openai/codex/latest", wait).await?;
    let version = latest["version"].as_str().filter(|version| is_version(version))?.to_owned();
    let sums = download::text(state, &format!("{RELEASES}/rust-v{version}/codex-package_SHA256SUMS"), wait).await?;
    let sha256 = checksum(&sums, &file_name(target))?;
    Some(Release { version, sha256, bytes: None })
}

/// The checksum of `name` in the output of `sha256sum`.
fn checksum(sums: &str, name: &str) -> Option<String> {
    sums.lines().find_map(|line| {
        let (sum, file) = line.trim().split_once(char::is_whitespace)?;
        let known = file.trim().trim_start_matches('*') == name && sum.len() == 64 && sum.bytes().all(|b| b.is_ascii_hexdigit());
        known.then(|| sum.to_lowercase())
    })
}

/// The installed copy in use: its version and program.
pub fn active(state: &State) -> Option<(String, PathBuf)> {
    let folder = folder(state);
    let record: Value = serde_json::from_slice(&std::fs::read(folder.join("active.json")).ok()?).ok()?;
    let version = record["version"].as_str().filter(|version| is_version(version))?;
    let codex = folder.join(version).join(program("bin/codex"));
    codex.is_file().then(|| (version.to_owned(), codex))
}

pub fn is_installed(state: &State) -> bool {
    active(state).is_some()
}

/// Whether `release` would replace what is installed.
pub fn is_newer(state: &State, release: &Release) -> bool {
    active(state).is_none_or(|(version, _)| advisory::compare(&version, &release.version).is_lt())
}

/// Removes every copy.
pub fn remove(state: &State) -> std::io::Result<()> {
    match std::fs::remove_dir_all(folder(state)) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// Downloads, checks and unpacks `release`, and makes it the copy in use. `step` hears the
/// phase, and the bytes read so far.
pub async fn install(state: &State, release: &Release, step: impl Fn(&str, u64)) -> Result<(), String> {
    let (target, ..) = target().ok_or("OpenAI does not publish Codex for this computer.")?;
    let folder = folder(state);
    let disk = |error: std::io::Error| format!("Could not install Codex. Check disk space and folder access, then try again. ({error})");
    std::fs::create_dir_all(&folder).map_err(disk)?;
    let staging = Staging::new(&folder).map_err(disk)?;
    let archive = staging.0.join("download.tar.gz");
    let url = format!("{RELEASES}/rust-v{}/{}", release.version, file_name(target));
    let mut response = download::get(state, &url).await.map_err(|error| format!("The Codex download failed ({error}). Check your internet connection, then try again."))?;
    let mut file = std::fs::File::create_new(&archive).map_err(disk)?;
    let (mut hash, mut read, mut shown) = (Sha256::new(), 0, 0);
    while let Some(chunk) = response.chunk().await.map_err(|_| "The Codex download was interrupted. Check your internet connection, then try again.")? {
        read += chunk.len() as u64;
        if read > release.bytes.unwrap_or(MAX_ARCHIVE) {
            return Err("The Codex download exceeded the expected release size.".to_owned());
        }
        hash.update(&chunk);
        file.write_all(&chunk).map_err(disk)?;
        if read - shown > 1024 * 1024 {
            shown = read;
            step("downloading", read);
        }
    }
    drop(file);
    step("downloading", read);
    let sum: String = hash.finalize().iter().map(|byte| format!("{byte:02x}")).collect();
    if release.bytes.is_some_and(|bytes| bytes != read) || sum != release.sha256 {
        return Err("The Codex download failed its size or SHA-256 check. Nothing was installed.".to_owned());
    }
    step("extracting", read);
    let runtime = staging.0.join("runtime");
    std::fs::create_dir(&runtime).map_err(disk)?;
    let archive_text = archive.to_string_lossy();
    let names = tar(&["-tzf", &archive_text]).await?;
    let types = tar(&["-tvzf", &archive_text]).await?;
    if !is_safe(&names, &types) {
        return Err("The Codex archive contains unsafe entries.".to_owned());
    }
    tar(&["-xzf", &archive_text, "-C", &runtime.to_string_lossy()]).await?;
    step("verifying", read);
    verify(&runtime, &release.version, target)?;
    let mut check = crate::process::background(runtime.join(program("bin/codex")));
    check.arg("--version").stdin(std::process::Stdio::null()).kill_on_drop(true);
    let output = tokio::time::timeout(Duration::from_secs(90), check.output()).await.map_err(|_| "The downloaded Codex did not start in time.")?;
    let output = output.map_err(|error| format!("The downloaded Codex could not start: {error}"))?;
    if String::from_utf8_lossy(&output.stdout).trim() != format!("codex-cli {}", release.version) {
        return Err("The downloaded Codex executable has the wrong version.".to_owned());
    }
    let destination = folder.join(&release.version);
    if destination.exists() {
        std::fs::remove_dir_all(&destination).map_err(disk)?;
    }
    std::fs::rename(&runtime, &destination).map_err(disk)?;
    let record = json!({ "version": release.version, "target": target, "sha256": release.sha256 });
    crate::paths::write_atomically(&folder.join("active.json"), record.to_string().as_bytes()).map_err(disk)
}

/// Removes the copies no longer in use. Turns started on one may still run it, so this waits
/// for the next install.
pub fn prune(state: &State) {
    let Some((active, _)) = active(state) else { return };
    for entry in std::fs::read_dir(folder(state)).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name != active && is_version(&name) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// A folder removed when the install ends, however it ends.
struct Staging(PathBuf);

impl Staging {
    fn new(parent: &Path) -> std::io::Result<Staging> {
        let path = parent.join(format!(".install-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&path)?;
        Ok(Staging(path))
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

async fn tar(args: &[&str]) -> Result<String, String> {
    let mut command = crate::process::background(crate::process::tar());
    command.args(args).stdin(std::process::Stdio::null()).kill_on_drop(true);
    let output = command.output().await.map_err(|error| format!("Could not unpack Codex: {error}"))?;
    if output.status.success() { Ok(String::from_utf8_lossy(&output.stdout).into_owned()) } else { Err("Could not unpack the downloaded Codex package.".to_owned()) }
}

/// Only files and folders, and none that lands outside the folder it is unpacked into.
fn is_safe(names: &str, types: &str) -> bool {
    let names: Vec<&str> = names.lines().collect();
    let types: Vec<&str> = types.lines().collect();
    let safe = |name: &&str| !name.starts_with('/') && !name.contains('\\') && name.trim_end_matches('/').split('/').all(|part| !part.is_empty() && part != "." && part != "..");
    !names.is_empty() && names.len() <= MAX_ENTRIES && names.len() == types.len() && types.iter().all(|line| line.starts_with(['-', 'd'])) && names.iter().all(safe)
}

fn verify(runtime: &Path, version: &str, target: &str) -> Result<(), String> {
    let mut manifest = String::new();
    let read = std::fs::File::open(runtime.join("codex-package.json")).and_then(|file| file.take(8192).read_to_string(&mut manifest));
    let manifest: Value = read.ok().and_then(|_| serde_json::from_str(&manifest).ok()).unwrap_or_default();
    if manifest["layoutVersion"] != 1 || manifest["version"] != version || manifest["target"] != target || manifest["entrypoint"] != program("bin/codex") {
        return Err("The downloaded Codex package does not match the expected release.".to_owned());
    }
    let complete = ["bin/codex", "bin/codex-code-mode-host", "codex-path/rg"].iter().all(|name| {
        let file = runtime.join(program(name));
        std::fs::symlink_metadata(&file).is_ok_and(|meta| meta.is_file() && meta.len() > 0) && crate::os::is_executable(&file)
    });
    if complete { Ok(()) } else { Err("The downloaded Codex package is incomplete.".to_owned()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archives_stay_in_their_folder() {
        assert!(is_safe("bin/\nbin/codex\n", "drwx bin/\n-rwx bin/codex\n"));
        assert!(!is_safe("../x\n", "-rw ../x\n"));
        assert!(!is_safe("bin/link\n", "lrwx bin/link -> /etc\n"));
        assert!(!is_safe("", ""));
    }

    #[test]
    fn checksums_are_read_by_file_name() {
        let sum = "A".repeat(64);
        assert_eq!(checksum(&format!("{sum}  a.tar.gz\n{sum} *b.tar.gz\nshort  c.tar.gz"), "b.tar.gz"), Some("a".repeat(64)));
        assert_eq!(checksum("short  c.tar.gz", "c.tar.gz"), None);
    }
}
