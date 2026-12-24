//! The icon of a Mac app an agent used, drawn once as a small PNG kept in the data folder.
//!

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::Value;
use sha2::{Digest, Sha256};

use super::signer::hex;
use crate::paths::expand_home;

const SIZE: &str = "128";

fn output(program: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(program).args(args).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

fn plist(info: &Path, key: &str) -> Option<String> {
    output("/usr/bin/plutil", &["-extract", key, "raw", "-o", "-", info.to_str()?]).filter(|value| !value.is_empty())
}

/// What finds the app in Spotlight.
fn query(app: &Value) -> Option<String> {
    if let Some(id) = app["appId"].as_str() {
        let plain = id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'));
        return plain.then(|| format!("kMDItemCFBundleIdentifier == '{id}'"));
    }
    let name = app["displayName"].as_str().filter(|name| !name.chars().any(|c| c.is_ascii_control()))?;
    let escaped: String = name.chars().flat_map(|c| matches!(c, '\\' | '\'' | '*' | '?').then_some('\\').into_iter().chain([c])).collect();
    Some(format!("kMDItemContentType == 'com.apple.application-bundle' && kMDItemDisplayName == '{escaped}'"))
}

fn app_path(app: &Value) -> Option<PathBuf> {
    if app["_tag"] == "app-path" {
        let path = expand_home(app["path"].as_str()?);
        return (path.is_absolute() && path.extension().is_some_and(|e| e == "app")).then_some(path);
    }
    let found = output("/usr/bin/mdfind", &[&query(app)?])?;
    let mut apps: Vec<&str> = found.lines().map(str::trim).filter(|line| line.ends_with(".app")).collect();
    if let Some(name) = app["displayName"].as_str() {
        let named = |path: &&str| Path::new(path).file_stem().is_some_and(|stem| stem.to_string_lossy().to_lowercase() == name.to_lowercase());
        if apps.iter().any(named) {
            apps.retain(named);
        }
    }
    if apps.len() < 2 {
        return apps.first().map(PathBuf::from);
    }
    // Several copies: the one used last.
    let used = |path: &&&str| output("/usr/bin/mdls", &["-raw", "-name", "kMDItemLastUsedDate", path]).unwrap_or_default();
    apps.iter().max_by_key(used).map(PathBuf::from)
}

/// The icon file of the app at `app`, which must lie in its resources.
fn icon_source(app: &Path) -> Option<PathBuf> {
    let info = app.join("Contents/Info.plist");
    let resources = app.join("Contents/Resources");
    let name = plist(&info, "CFBundleIconFile").or_else(|| plist(&info, "CFBundleIconName"));
    let named = name.map(|name| if Path::new(&name).extension().is_some() { name } else { format!("{name}.icns") });
    if named.as_ref().is_some_and(|name| name.contains('/')) {
        return None;
    }
    let first = || {
        let entries = std::fs::read_dir(&resources).ok()?.flatten().map(|entry| entry.path());
        entries.filter(|path| path.extension().is_some_and(|e| e.eq_ignore_ascii_case("icns"))).min()
    };
    let candidates = named.into_iter().chain(["AppIcon.icns".to_owned()]).map(|name| resources.join(name));
    let icon = candidates.into_iter().find(|path| path.is_file()).or_else(first)?.canonicalize().ok()?;
    icon.starts_with(&resources).then_some(icon)
}

/// The PNG of the app's icon, made on first use. None when the app or its icon is not found.
pub fn png(app: &Value, data_dir: &Path) -> Option<PathBuf> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let app = app_path(app)?.canonicalize().ok()?;
    let info = app.join("Contents/Info.plist");
    let source = icon_source(&app)?;
    let version = plist(&info, "CFBundleVersion").or_else(|| plist(&info, "CFBundleShortVersionString")).unwrap_or_default();
    let key = hex(&Sha256::digest(format!("{}\0{version}\0{}", app.display(), source.display())));
    let folder = data_dir.join("app-icons");
    let icon = folder.join(format!("{key}.png"));
    if icon.is_file() {
        return Some(icon);
    }
    std::fs::create_dir_all(&folder).ok()?;
    let part = folder.join(format!(".{}.png", crate::threads::new_id()));
    let made = output("/usr/bin/sips", &["-z", SIZE, SIZE, "-s", "format", "png", source.to_str()?, "--out", part.to_str()?]);
    let kept = made.and_then(|_| std::fs::rename(&part, &icon).ok());
    if kept.is_none() {
        let _ = std::fs::remove_file(&part);
    }
    kept.map(|()| icon)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_name_cannot_change_the_search() {
        assert_eq!(query(&json!({ "displayName": "It's *" })).unwrap(), r"kMDItemContentType == 'com.apple.application-bundle' && kMDItemDisplayName == 'It\'s \*'");
        assert_eq!(query(&json!({ "displayName": "a\nb" })), None);
        assert_eq!(query(&json!({ "appId": "x' || '1" })), None);
    }
}
