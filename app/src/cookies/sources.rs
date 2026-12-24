//! The browsers cookies can come from, and their profiles on this Mac.

use std::fs;
use std::io;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::Value;

use super::{Refusal, open};

#[derive(Clone, Copy)]
pub enum Engine {
    /// Names of the Keychain item with the key of its cookies.
    Chromium { service: &'static str, account: &'static str },
    Firefox,
    Safari,
}

pub struct Source {
    pub id: &'static str,
    name: &'static str,
    pub engine: Engine,
    /// Its data, under `~/Library`.
    root: &'static str,
}

const fn chromium(id: &'static str, name: &'static str, service: &'static str, account: &'static str, root: &'static str) -> Source {
    Source { id, name, engine: Engine::Chromium { service, account }, root }
}

const SOURCES: [Source; 11] = [
    chromium("chrome", "Chrome", "Chrome Safe Storage", "Chrome", "Application Support/Google/Chrome"),
    chromium("chromium", "Chromium", "Chromium Safe Storage", "Chromium", "Application Support/Chromium"),
    chromium("edge", "Microsoft Edge", "Microsoft Edge Safe Storage", "Microsoft Edge", "Application Support/Microsoft Edge"),
    chromium("brave", "Brave", "Brave Safe Storage", "Brave", "Application Support/BraveSoftware/Brave-Browser"),
    chromium("vivaldi", "Vivaldi", "Vivaldi Safe Storage", "Vivaldi", "Application Support/Vivaldi"),
    chromium("opera", "Opera", "Opera Safe Storage", "Opera", "Application Support/com.operasoftware.Opera"),
    chromium("arc", "Arc", "Arc Safe Storage", "Arc", "Application Support/Arc/User Data"),
    chromium("helium", "Helium", "Helium Storage Key", "Helium", "Application Support/net.imput.helium"),
    Source { id: "safari", name: "Safari", engine: Engine::Safari, root: "Containers/com.apple.Safari/Data/Library/Cookies" },
    Source { id: "firefox", name: "Firefox", engine: Engine::Firefox, root: "Application Support/Firefox" },
    Source { id: "zen", name: "Zen", engine: Engine::Firefox, root: "Application Support/zen" },
];

pub fn all() -> &'static [Source] {
    &SOURCES
}

pub fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default()
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Profile {
    /// Under the browser's data, or absolute.
    pub directory: String,
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    cookie_count: Option<i64>,
}

impl Profile {
    fn new(directory: impl Into<String>, name: Option<&str>) -> Profile {
        let directory = directory.into();
        let name = name.map(str::trim).filter(|name| !name.is_empty()).unwrap_or(&directory).to_owned();
        Profile { directory, name, cookie_count: None }
    }
}

/// A browser as the UI lists it.
#[derive(Serialize)]
pub struct Listed {
    id: &'static str,
    name: &'static str,
    profiles: Vec<Profile>,
    #[serde(skip_serializing_if = "Option::is_none")]
    unavailable: Option<Refusal>,
}

/// Names of the folders in `path`, in order.
fn folders(path: &Path) -> Vec<String> {
    let entries = fs::read_dir(path).into_iter().flatten().flatten();
    let mut names: Vec<String> = entries.filter(|entry| entry.path().is_dir()).filter_map(|entry| entry.file_name().into_string().ok()).collect();
    names.sort();
    names
}

/// A folder right inside another. The browsers' own lists are files anyone can edit.
fn is_plain(name: &str) -> bool {
    !matches!(name, "" | "." | "..") && !name.contains(['/', '\\', '\0'])
}

fn is_running(pid: i32) -> bool {
    // SAFETY: signal 0 only asks.
    unsafe { libc::kill(pid, 0) == 0 || io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH) }
}

fn host_name() -> String {
    let mut name = [0u8; 256];
    // SAFETY: the length is the buffer's, less a byte so that it stays terminated.
    unsafe { libc::gethostname(name.as_mut_ptr().cast(), name.len() - 1) };
    String::from_utf8_lossy(name.split(|byte| *byte == 0).next().unwrap_or_default()).into_owned()
}

/// Chromium's lock is a link to `host-pid`. A lock that says something else counts as held.
fn chromium_runs(root: &Path) -> bool {
    let target = match fs::read_link(root.join("SingletonLock")) {
        Ok(target) => target.to_string_lossy().into_owned(),
        Err(error) => return error.kind() != io::ErrorKind::NotFound,
    };
    let Some((host, pid)) = target.rsplit_once('-') else { return true };
    match pid.parse::<i32>() {
        Ok(pid) if pid > 0 && host == host_name() => is_running(pid),
        _ => true,
    }
}

/// Firefox leaves its lock file behind; only the lock on it tells whether it runs.
fn firefox_runs(profile: &Path) -> bool {
    let Ok(file) = fs::File::open(profile.join(".parentlock")) else { return false };
    // SAFETY: a zeroed `flock` covers the whole file, and `F_GETLK` only fills it in.
    unsafe {
        let mut lock: libc::flock = std::mem::zeroed();
        lock.l_type = libc::F_WRLCK as libc::c_short;
        lock.l_whence = libc::SEEK_SET as libc::c_short;
        libc::fcntl(file.as_raw_fd(), libc::F_GETLK, &mut lock) == 0 && lock.l_type != libc::F_UNLCK as libc::c_short
    }
}

/// The profiles `profiles.ini` declares; those outside Firefox's folder must be marked as such.
fn declared_firefox(ini: &str) -> Vec<Profile> {
    let mut found = Vec::new();
    for section in ini.split("\n[").map(|section| section.trim_start_matches('[')) {
        let mut lines = section.lines().map(str::trim);
        let header = lines.next().unwrap_or_default().trim_end_matches(']').to_ascii_lowercase();
        let number = header.strip_prefix("profile").unwrap_or_default();
        if number.is_empty() || !number.bytes().all(|byte| byte.is_ascii_digit()) {
            continue;
        }
        let (mut name, mut path, mut relative) = (None, None, "1");
        for (key, value) in lines.filter_map(|line| line.split_once('=')) {
            match key.trim().to_ascii_lowercase().as_str() {
                "name" => name = Some(value.trim()),
                "path" => path = Some(value.trim()),
                "isrelative" => relative = value.trim(),
                _ => {}
            }
        }
        let Some(path) = path.filter(|path| !path.is_empty() && !path.contains('\0')) else { continue };
        let is_absolute = Path::new(path).is_absolute();
        let inside = !Path::new(path).components().any(|part| part == std::path::Component::ParentDir);
        if (relative == "1" && !is_absolute && inside) || (relative == "0" && is_absolute) {
            found.push(Profile::new(path, name));
        }
    }
    found
}

fn is_uuid(name: &str) -> bool {
    name.len() == 36 && uuid::Uuid::try_parse(name).is_ok()
}

fn safari_profiles(root: &Path) -> Vec<Profile> {
    let library = root.parent().unwrap_or(root);
    let declared = || -> rusqlite::Result<Vec<(Option<String>, String)>> {
        let tabs = open(&library.join("Safari/SafariTabs.db"))?;
        let mut rows = tabs.prepare(
            "select title, external_uuid from bookmarks where parent = 0 and type = 1 and subtype = 2 and deleted = 0 order by order_index",
        )?;
        rows.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?.collect()
    };
    let declared = declared().unwrap_or_default();
    let first = declared.iter().find(|(_, id)| id == "DefaultProfile");
    let first = first.map_or("Safari", |(title, _)| title.as_deref().map(str::trim).filter(|title| !title.is_empty()).unwrap_or("Personal"));
    let mut profiles = vec![Profile::new(".", Some(first))];
    let stores = library.join("WebKit/WebsiteDataStore");
    let jar = |id: &str| stores.join(id).join("Cookies");
    for (title, id) in declared.iter().filter(|(_, id)| is_uuid(id)) {
        profiles.push(Profile::new(jar(&id.to_lowercase()).to_string_lossy(), title.as_deref().filter(|title| !title.trim().is_empty()).or(Some(id))));
    }
    // Without the list, the folders tell; with it they may be of profiles the user deleted.
    if declared.is_empty() {
        let kept = folders(&stores).into_iter().filter(|id| is_uuid(id) && jar(id).join("Cookies.binarycookies").is_file());
        profiles.extend(kept.map(|id| Profile::new(jar(&id).to_string_lossy(), Some(&id))));
    }
    profiles
}

/// macOS answers EPERM without Full Disk Access; other refusals are not cured by it.
pub fn is_denied(error: &io::Error) -> bool {
    error.raw_os_error() == Some(libc::EPERM)
}

pub fn safari_readable(home: &Path) -> bool {
    let Some(safari) = SOURCES.iter().find(|source| matches!(source.engine, Engine::Safari)) else { return false };
    if let Some(jar) = safari.cookie_file(home, ".") {
        return fs::File::open(jar).is_ok();
    }
    let profiles = safari.profiles(home);
    profiles.iter().filter_map(|profile| safari.cookie_file(home, &profile.directory)).any(|jar| fs::File::open(jar).is_ok())
}

impl Source {
    fn root(&self, home: &Path) -> PathBuf {
        home.join("Library").join(self.root)
    }

    /// The cookies of a profile; an absolute `directory` stands for itself.
    pub fn cookie_file(&self, home: &Path, directory: &str) -> Option<PathBuf> {
        let names: &[&str] = match self.engine {
            // Older versions leave their file behind when they move to `Network`.
            Engine::Chromium { .. } => &["Network/Cookies", "Cookies"],
            Engine::Firefox => &["cookies.sqlite"],
            Engine::Safari => &["Cookies.binarycookies"],
        };
        let profile = self.root(home).join(directory);
        names.iter().map(|name| profile.join(name)).find(|file| file.is_file())
    }

    fn count(&self, file: &Path) -> Option<i64> {
        let cookies = open(file).ok()?;
        if let Engine::Firefox = self.engine {
            return cookies.query_row("select count(*) from moz_cookies where originAttributes = ''", [], |row| row.get(0)).ok();
        }
        // Chromium empties a damaged file down to no tables.
        match cookies.table_exists(None, "cookies").ok()? {
            true => cookies.query_row("select count(*) from cookies", [], |row| row.get(0)).ok(),
            false => Some(0),
        }
    }

    pub fn profiles(&self, home: &Path) -> Vec<Profile> {
        let root = self.root(home);
        let has_cookies = |profile: &Profile| self.cookie_file(home, &profile.directory).is_some();
        let mut profiles = match self.engine {
            Engine::Safari => return safari_profiles(&root),
            Engine::Firefox => {
                let ini = fs::read_to_string(root.join("profiles.ini")).unwrap_or_default();
                let mut declared = declared_firefox(&ini);
                declared.retain(has_cookies);
                if declared.is_empty() {
                    declared = folders(&root.join("Profiles")).iter().map(|name| Profile::new(format!("Profiles/{name}"), Some(name))).collect();
                    declared.retain(has_cookies);
                }
                declared
            }
            Engine::Chromium { .. } => {
                let state = fs::read(root.join("Local State")).ok().and_then(|text| serde_json::from_slice::<Value>(&text).ok()).unwrap_or_default();
                let known = state["profile"]["info_cache"].as_object().into_iter().flatten();
                let declared: Vec<Profile> =
                    known.filter(|(name, _)| is_plain(name)).map(|(name, info)| Profile::new(name.as_str(), info["name"].as_str())).collect();
                if declared.is_empty() {
                    folders(&root).into_iter().map(|name| Profile::new(name, None)).filter(has_cookies).collect()
                } else {
                    declared
                }
            }
        };
        for profile in &mut profiles {
            profile.cookie_count = self.cookie_file(home, &profile.directory).and_then(|file| self.count(&file));
        }
        profiles
    }

    pub fn unavailable(&self, home: &Path) -> Option<Refusal> {
        let root = self.root(home);
        let profiles = self.profiles(home);
        if !profiles.iter().any(|profile| self.cookie_file(home, &profile.directory).is_some()) {
            return Some(Refusal::NotInstalled);
        }
        match self.engine {
            Engine::Chromium { .. } => chromium_runs(&root).then_some(Refusal::BrowserRunning),
            Engine::Firefox => profiles.iter().any(|profile| firefox_runs(&root.join(&profile.directory))).then_some(Refusal::BrowserRunning),
            Engine::Safari => {
                let denied = self.cookie_file(home, ".").and_then(|jar| fs::File::open(jar).err()).is_some_and(|error| is_denied(&error));
                denied.then_some(Refusal::NeedsFullDiskAccess)
            }
        }
    }

    pub fn listed(&self, home: &Path) -> Listed {
        let unavailable = self.unavailable(home);
        let profiles = if unavailable.is_none() { self.profiles(home) } else { Vec::new() };
        Listed { id: self.id, name: self.name, profiles, unavailable }
    }
}

#[cfg(test)]
mod tests {
    use rusqlite::Connection;

    use super::*;

    fn source(id: &str) -> &'static Source {
        SOURCES.iter().find(|source| source.id == id).unwrap()
    }

    #[test]
    fn firefox_profiles_stay_where_they_say() {
        let ini = "[Install4F]\r\nDefault=Profiles/a\r\n\r\n[Profile1]\r\nName=Work\r\nIsRelative=1\r\nPath=Profiles/a\r\n\r\n[Profile0]\nPath=/elsewhere/b\nIsRelative=0\n[Profile2]\nPath=../out\n[Profile3]\nPath=/abs\nIsRelative=1\n[General]\nPath=x\n";
        assert_eq!(declared_firefox(ini), [Profile::new("Profiles/a", Some("Work")), Profile::new("/elsewhere/b", None)]);
    }

    #[test]
    fn a_running_chromium_is_left_alone() {
        let home = tempfile::tempdir().unwrap();
        let chrome = source("chrome");
        assert_eq!(chrome.unavailable(home.path()), Some(Refusal::NotInstalled));
        let root = chrome.root(home.path());
        fs::create_dir_all(root.join("Default/Network")).unwrap();
        Connection::open(root.join("Default/Network/Cookies")).unwrap().execute_batch("create table cookies(a); insert into cookies values (1), (2);").unwrap();
        fs::write(root.join("Local State"), r#"{"profile":{"info_cache":{"Default":{"name":"Me"},"../x":{"name":"Out"}}}}"#).unwrap();
        assert_eq!(chrome.unavailable(home.path()), None);
        assert_eq!(chrome.profiles(home.path()), [Profile { directory: "Default".into(), name: "Me".into(), cookie_count: Some(2) }]);

        let lock = root.join("SingletonLock");
        let hold = |target: String| {
            let _ = fs::remove_file(&lock);
            std::os::unix::fs::symlink(target, &lock).unwrap();
            chrome.unavailable(home.path())
        };
        assert_eq!(hold(format!("{}-{}", host_name(), std::process::id())), Some(Refusal::BrowserRunning));
        assert_eq!(hold(format!("{}-99999999", host_name())), None, "left by a crash");
        assert_eq!(hold("other-mac-99999999".into()), Some(Refusal::BrowserRunning));
    }

    #[test]
    fn a_running_firefox_holds_its_lock() {
        let home = tempfile::tempdir().unwrap();
        let firefox = source("firefox");
        let profile = firefox.root(home.path()).join("Profiles/a.default");
        fs::create_dir_all(&profile).unwrap();
        Connection::open(profile.join("cookies.sqlite")).unwrap().execute_batch("create table moz_cookies(originAttributes); insert into moz_cookies values (''), ('^userContextId=1');").unwrap();
        fs::write(profile.join(".parentlock"), "").unwrap();
        assert_eq!(firefox.unavailable(home.path()), None, "the file alone says nothing");
        assert_eq!(firefox.profiles(home.path())[0].cookie_count, Some(1));

        // Another process has to hold it: a process never conflicts with itself.
        let hold = "import fcntl,sys,time\nf=open(sys.argv[1],'w')\nfcntl.lockf(f,fcntl.LOCK_EX)\nprint('held',flush=True)\ntime.sleep(30)";
        let mut other = std::process::Command::new("/usr/bin/python3")
            .args(["-c", hold])
            .arg(profile.join(".parentlock"))
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        io::Read::read_exact(other.stdout.as_mut().unwrap(), &mut [0; 4]).unwrap();
        let held = firefox.unavailable(home.path());
        other.kill().unwrap();
        other.wait().unwrap();
        assert_eq!(held, Some(Refusal::BrowserRunning));
    }
}
