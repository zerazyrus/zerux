//! The Google accounts of Antigravity. Its CLI keeps one sign-in for the whole computer and reads
//! it as it starts, so changing accounts is putting another sign-in there: the next turn runs on
//! it, while one that is going stays on the account it began with. Zerux keeps the sign-in of each
//! account beside, in the same kind of store.

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::rpc::Launch;
use super::{ANTIGRAVITY, lock};
use crate::keyring::{self, Error};
use crate::threads::new_id;
use crate::{State, agent, instances, os, paths, providers};

/// Where the CLI keeps its sign-in in the keyring: one of two accounts of this service.
const SERVICE: &str = "gemini";
const LEGACY: &str = "antigravity";
/// The sign-in it shares with Google's other programs, read when a flag file is there.
const UNIFIED: &str = "antigravity-unified";
/// Where Zerux keeps those of the saved accounts.
const SAVED: &str = "Zerux Antigravity";
/// Makes the CLI keep its sign-in in a file.
const FORCE_FILES: &str = "AGY_CLI_FORCE_FILE_TOKEN_STORAGE";
/// The CLI's own way to sign in with a Google account.
pub const GOOGLE: &str = "oauth-personal";

#[derive(Default)]
pub struct Accounts {
    /// Held while the CLI's sign-in is being replaced.
    switching: tokio::sync::Mutex<()>,
    /// Held while the list of saved accounts changes.
    list: tokio::sync::Mutex<()>,
    left: Mutex<Option<Left>>,
    /// Clears once what sign-ins cut short by a crash left.
    swept: std::sync::Once,
}

/// The accounts that turns still run on after another was picked. The CLI saves its sign-in
/// whenever it renews it, which would bring such an account back.
struct Left {
    instance: String,
    /// The saved account that was picked.
    picked: String,
    /// The threads by the [`Login::grant`] they run on.
    running: HashMap<String, HashSet<String>>,
}

/// A sign-in as the CLI writes it.
#[derive(Clone, PartialEq)]
struct Login {
    contents: String,
    email: Option<String>,
    method: String,
    /// Names the sign-in without giving it away: it stays when the CLI renews its access.
    grant: String,
    unified: bool,
}

impl Login {
    fn parse(contents: String) -> Result<Login, String> {
        let value: Value = serde_json::from_str(&contents).unwrap_or_default();
        let token = if value["token"].is_object() { &value["token"] } else { &value };
        let text = |value: &Value| value.as_str().map(str::trim).filter(|text| !text.is_empty()).map(str::to_owned);
        let access = text(&token["access_token"]).ok_or("Antigravity's sign-in could not be read.")?;
        let claims = || {
            let id = text(&value["id_token"]).or_else(|| text(&token["id_token"]))?;
            serde_json::from_slice::<Value>(&URL_SAFE_NO_PAD.decode(id.split('.').nth(1)?).ok()?).ok()
        };
        let email = text(&value["id_token_email"]).or_else(|| text(&claims()?["email"]));
        let grant = Sha256::digest(text(&token["refresh_token"]).unwrap_or(access)).iter().map(|byte| format!("{byte:02x}")).collect();
        Ok(Login { email, method: text(&value["auth_method"]).unwrap_or_default(), grant, unified: value["unified"] == true, contents })
    }
}

/// Writes a file only the user can read, whole or not at all.
pub(super) fn write_private(path: &Path, text: &str) -> Result<(), String> {
    let write = || {
        std::fs::create_dir_all(path.parent().unwrap_or(path))?;
        let staged = path.with_extension("zerux-tmp");
        // One left by a crash keeps its old mode.
        let _ = std::fs::remove_file(&staged);
        let mut file = os::private(std::fs::OpenOptions::new().write(true).create_new(true)).open(&staged)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        std::fs::rename(&staged, path)
    };
    write().map_err(|error: std::io::Error| format!("Could not save the sign-in: {error}"))
}

fn remove_file(path: &Path) -> Result<(), String> {
    match std::fs::remove_file(path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(format!("Could not remove the sign-in: {error}")),
        _ => Ok(()),
    }
}

fn read_file(path: &Path) -> Result<Option<String>, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text).filter(|text| !text.trim().is_empty())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("Could not read the sign-in: {error}")),
    }
}

/// Where one CLI has its sign-in.
struct Store {
    env: Vec<(String, OsString)>,
    /// Its `.gemini` folder.
    folder: PathBuf,
    /// It keeps off the keyring.
    files: bool,
    /// It reads the unified sign-in, when there is one.
    takes_unified: bool,
}

impl Store {
    /// That of a CLI run with `env` over the server's own variables.
    fn new(env: Vec<(String, OsString)>) -> Store {
        let var = |name: &str| env.iter().rev().find(|(known, _)| known == name).map(|(_, value)| value.clone()).or_else(|| std::env::var_os(name)).filter(|value| !value.is_empty());
        let is = |name: &str, values: &[&str]| var(name).is_some_and(|value| values.contains(&value.to_string_lossy().trim().to_lowercase().as_str()));
        let remote = ["SSH_TTY", "SSH_CLIENT", "SSH_CONNECTION", "WSL_DISTRO_NAME", "WSL_INTEROP"].iter().any(|name| var(name).is_some());
        let files = is(FORCE_FILES, &["1", "true"]) || remote || cfg!(target_os = "linux") && Path::new("/.dockerenv").exists();
        let home = var(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map_or_else(paths::home, PathBuf::from);
        let takes_unified = var("AGY_UNIFIED_LOGIN").is_none() || is("AGY_UNIFIED_LOGIN", &["1", "true", "on"]);
        Store { folder: home.join(".gemini"), files, takes_unified, env }
    }

    async fn of(state: &State, instance: &str) -> Store {
        Store::new(instances::environment(state, instance).await)
    }

    fn flag(&self, files: bool) -> PathBuf {
        if files { self.folder.join("antigravity-cli/antigravity-oauth-token-unified-session") } else { self.folder.join("antigravity-unified-session") }
    }

    /// Which of the two sign-ins the CLI reads.
    fn slot(&self, files: bool) -> &'static str {
        if self.takes_unified && self.flag(files).exists() { UNIFIED } else { LEGACY }
    }

    fn file(&self, slot: &str) -> PathBuf {
        self.folder.join("antigravity-cli").join(if slot == UNIFIED { "antigravity-oauth-token-unified" } else { "antigravity-oauth-token" })
    }

    async fn read(&self) -> Result<Option<Login>, String> {
        let mut files = self.files;
        if !files {
            match keyring::get(&self.env, SERVICE, self.slot(false)).await {
                Ok(Some(found)) => return Login::parse(found).map(Some),
                // Where the CLI could not write to the keyring it left a file.
                Ok(None) => {}
                Err(Error::None) => files = true,
                Err(error) => return Err(error.into()),
            }
        }
        read_file(&self.file(self.slot(files)))?.map(Login::parse).transpose()
    }

    async fn write(&self, login: &Login) -> Result<(), String> {
        if login.unified && !self.takes_unified {
            return Err("AGY_UNIFIED_LOGIN turns off the kind of sign-in this account uses.".to_owned());
        }
        let slot = if login.unified { UNIFIED } else { LEGACY };
        let files = self.files
            || match keyring::set(&self.env, SERVICE, slot, &login.contents).await {
                Ok(()) => false,
                Err(Error::None) => true,
                Err(error) => return Err(error.into()),
            };
        if files {
            write_private(&self.file(slot), &login.contents)?;
        }
        // Only now does the CLI look at the other one.
        if login.unified { write_private(&self.flag(files), "") } else { remove_file(&self.flag(files)) }
    }

    async fn clear(&self) -> Result<(), String> {
        let mut files = self.files;
        if !files {
            match keyring::delete(&self.env, SERVICE, self.slot(false)).await {
                Ok(()) => {}
                Err(Error::None) => files = true,
                Err(error) => return Err(error.into()),
            }
        }
        remove_file(&self.file(self.slot(files)))
    }
}

/// An account in the list.
#[derive(Clone, Serialize, Deserialize)]
struct Saved {
    id: String,
    email: Option<String>,
    method: String,
    grant: String,
    /// Its sign-in is in a file, for a CLI that keeps off the keyring.
    file: bool,
}

impl Saved {
    fn is(&self, login: &Login) -> bool {
        let same = |a: &str, b: &str| a.eq_ignore_ascii_case(b);
        self.grant == login.grant || self.method == login.method && self.email.as_deref().zip(login.email.as_deref()).is_some_and(|(a, b)| same(a, b))
    }
}

fn folder(state: &State) -> PathBuf {
    state.options.data_dir.join("providers/antigravity")
}

fn login_file(state: &State, id: &str) -> PathBuf {
    folder(state).join(format!("{id}.login"))
}

fn list(state: &State) -> Result<Vec<Saved>, String> {
    let text = read_file(&folder(state).join("accounts.json"))?;
    text.map_or(Ok(Vec::new()), |text| serde_json::from_str(&text).map_err(|error| format!("The list of saved accounts could not be read: {error}")))
}

fn write_list(state: &State, accounts: &[Saved]) -> Result<(), String> {
    write_private(&folder(state).join("accounts.json"), &json!(accounts).to_string())
}

/// Saves the account of `login`, or its newer sign-in, and tells its id.
async fn keep(state: &State, login: &Login, files: bool) -> Result<String, String> {
    let _list = state.acp.accounts.list.lock().await;
    let mut accounts = list(state)?;
    let at = accounts.iter().position(|saved| saved.is(login));
    if let Some(saved) = at.map(|at| &accounts[at]).filter(|saved| saved.grant == login.grant) {
        return Ok(saved.id.clone());
    }
    let id = at.map_or_else(new_id, |at| accounts[at].id.clone());
    let file = files
        || match keyring::set(&[], SAVED, &id, &login.contents).await {
            Ok(()) => false,
            Err(Error::None) => true,
            Err(error) => return Err(error.into()),
        };
    if file {
        write_private(&login_file(state, &id), &login.contents)?;
    }
    let saved = Saved { id: id.clone(), email: login.email.clone(), method: login.method.clone(), grant: login.grant.clone(), file };
    match at {
        Some(at) => accounts[at] = saved,
        None => accounts.push(saved),
    }
    write_list(state, &accounts)?;
    Ok(id)
}

async fn login_of(state: &State, id: &str) -> Result<Login, String> {
    let saved = list(state)?.into_iter().find(|saved| saved.id == id).ok_or("This account is no longer saved.")?;
    let contents = if saved.file { read_file(&login_file(state, id))? } else { keyring::get(&[], SAVED, id).await? };
    Login::parse(contents.ok_or("The sign-in of this account is gone. Remove the account, then add it again.")?)
}

async fn remove(state: &State, id: &str) -> Result<(), String> {
    let _list = state.acp.accounts.list.lock().await;
    let mut accounts = list(state)?;
    let Some(at) = accounts.iter().position(|saved| saved.id == id) else { return Ok(()) };
    if accounts.remove(at).file {
        remove_file(&login_file(state, id))?;
    } else {
        keyring::delete(&[], SAVED, id).await?;
    }
    write_list(state, &accounts)
}

/// Adds to the entry of `instance` who is signed in, and the accounts to pick from.
pub async fn describe(state: &State, instance: &str, entry: &mut Value) {
    let store = Store::of(state, instance).await;
    let read = async {
        let current = store.read().await?;
        if let Some(login) = &current {
            // Signed in to again, maybe outside Zerux: the saved sign-in may no longer work.
            if list(state)?.iter().any(|saved| saved.is(login) && saved.grant != login.grant) {
                keep(state, login, store.files).await?;
            }
        }
        Ok::<_, String>((current, list(state)?))
    };
    let (current, accounts) = match read.await {
        Ok(read) => read,
        Err(message) => return eprintln!("[antigravity] accounts: {message}"),
    };
    let is_current = |saved: &Saved| current.as_ref().is_some_and(|login| saved.is(login));
    let shown = |saved: &Saved| {
        let mut shown = json!({ "id": saved.id, "active": is_current(saved) });
        if let Some(email) = &saved.email {
            shown["email"] = json!(email);
        }
        shown
    };
    entry["accounts"] = json!({ "saved": accounts.iter().map(shown).collect::<Vec<_>>(), "canSave": current.is_some() && !accounts.iter().any(is_current) });
    if let Some(email) = current.and_then(|login| login.email).filter(|_| entry["auth"]["status"] == "authenticated") {
        entry["auth"]["email"] = json!(email);
    }
}

/// Checks every Antigravity again: they share the sign-in.
pub async fn refresh(state: &Arc<State>) {
    let ids: Vec<String> = instances::all(state).into_iter().filter(|(id, driver)| *driver == ANTIGRAVITY && agent::enabled(state, id)).map(|(id, _)| id).collect();
    for id in &ids {
        state.providers.limits.forget(id);
    }
    futures_util::future::join_all(ids.iter().map(|id| state.acp.refresh(state, id))).await;
    let state = Arc::clone(state);
    tokio::spawn(async move { futures_util::future::join_all(ids.iter().map(|id| providers::read_limits(&state, id))).await });
}

/// Puts `login`, saved as `id`, where the CLI reads it.
async fn replace(state: &State, instance: &str, store: &Store, before: Option<&Login>, login: &Login, id: &str) -> Result<(), String> {
    store.write(login).await?;
    let running = state.acp.running(ANTIGRAVITY);
    let mut left = lock(&state.acp.accounts.left);
    let mut by_grant = left.take().map(|left| left.running).unwrap_or_default();
    if let Some(before) = before {
        let already: HashSet<&String> = by_grant.values().flatten().collect();
        let threads: HashSet<String> = running.into_iter().filter(|thread| !already.contains(thread)).collect();
        by_grant.entry(before.grant.clone()).or_default().extend(threads);
    }
    by_grant.retain(|grant, threads| *grant != login.grant && !threads.is_empty());
    *left = (!by_grant.is_empty()).then(|| Left { instance: instance.to_owned(), picked: id.to_owned(), running: by_grant });
    Ok(())
}

/// Puts the picked account back if a turn that began on an earlier one saved that one's sign-in
/// again. `ended` is a thread whose turn is over.
pub async fn settle(state: &State, ended: Option<&str>) {
    let _switching = {
        if lock(&state.acp.accounts.left).is_none() {
            return;
        }
        state.acp.accounts.switching.lock().await
    };
    let Some((instance, picked, grants)) = lock(&state.acp.accounts.left).as_ref().map(|left| (left.instance.clone(), left.picked.clone(), left.running.keys().cloned().collect::<HashSet<_>>())) else { return };
    let restore = async {
        let store = Store::of(state, &instance).await;
        if store.read().await?.is_some_and(|login| grants.contains(&login.grant)) {
            store.write(&login_of(state, &picked).await?).await?;
        }
        Ok::<_, String>(())
    };
    if let Err(message) = restore.await {
        eprintln!("[antigravity] could not go back to the picked account: {message}");
    }
    let Some(ended) = ended else { return };
    let mut left = lock(&state.acp.accounts.left);
    if let Some(running) = left.as_mut().map(|left| &mut left.running) {
        running.retain(|_, threads| {
            threads.remove(ended);
            !threads.is_empty()
        });
        if running.is_empty() {
            *left = None;
        }
    }
}

async fn select(state: &Arc<State>, instance: &str, id: &str) -> Result<(), String> {
    let _switching = state.acp.accounts.switching.lock().await;
    if state.acp.instance(instance).auth.active() {
        return Err("Finish or cancel the sign-in first.".to_owned());
    }
    let store = Store::of(state, instance).await;
    let before = store.read().await?;
    let login = login_of(state, id).await?;
    if before.as_ref().is_some_and(|before| before.grant == login.grant) {
        return Ok(());
    }
    // Nothing else has it once it is replaced.
    let kept = match &before {
        Some(before) => Some(keep(state, before, store.files).await?),
        None => None,
    };
    replace(state, instance, &store, before.as_ref(), &login, id).await?;
    refresh(state).await;
    if state.acp.provider(instance)["auth"]["status"] != "unauthenticated" {
        return Ok(());
    }
    match before.as_ref().zip(kept) {
        Some((before, kept)) => replace(state, instance, &store, Some(&login), before, &kept).await?,
        None => store.clear().await?,
    }
    refresh(state).await;
    Err("Google no longer accepts the saved sign-in of this account, so nothing was changed. Use Add account to sign in to it again.".to_owned())
}

async fn save(state: &State, instance: &str) -> Result<(), String> {
    let store = Store::of(state, instance).await;
    let login = store.read().await?.ok_or("Antigravity is not signed in.")?;
    keep(state, &login, store.files).await.map(drop)
}

/// The `provider.auth.*` methods about saved accounts.
pub async fn command(state: &Arc<State>, operation: &str, instance: &str, id: &str) -> Result<(), String> {
    match operation {
        "selectAccount" => return select(state, instance, id).await,
        "saveAccount" => save(state, instance).await?,
        _ => remove(state, id).await?,
    }
    // Who is signed in did not change, so there is nothing to check again.
    state.acp.describe_accounts(state).await;
    Ok(())
}

/// A sign-in to another account, made in a folder of its own: the CLI takes a request to sign in
/// for done while it has an account, and the one in use stays as it is until the new one works.
pub struct Apart {
    folder: PathBuf,
    store: Store,
}

impl Apart {
    /// Points `launch` at such a folder, unless nobody is signed in or `method` is another way.
    pub async fn prepare(state: &State, instance: &str, launch: &mut Launch, method: Option<&str>) -> Result<Option<Apart>, String> {
        if method.is_some_and(|method| method != GOOGLE) {
            return Ok(None);
        }
        match Store::new(launch.env.clone()).read().await {
            Ok(Some(_)) => {}
            Ok(None) => return Ok(None),
            // The CLI may still reach what Zerux cannot.
            Err(message) => return if state.acp.provider(instance)["auth"]["status"] == "authenticated" { Err(message) } else { Ok(None) },
        }
        let all = folder(state).join("sign-in");
        state.acp.accounts.swept.call_once(|| drop(std::fs::remove_dir_all(&all)));
        let folder = all.join(new_id());
        os::create_private_dir(&folder).map_err(|error| format!("Could not prepare a folder to sign in: {error}"))?;
        launch.args.extend(["--gemini-dir".to_owned(), folder.to_string_lossy().into_owned()]);
        launch.env.push((FORCE_FILES.to_owned(), "1".into()));
        let store = Store { folder: folder.clone(), files: true, ..Store::new(launch.env.clone()) };
        Ok(Some(Apart { folder, store }))
    }

    /// Goes over to the account that signed in here.
    pub async fn adopt(&self, state: &State, instance: &str) -> Result<(), String> {
        let login = self.store.read().await?.ok_or("Antigravity signed in but kept no sign-in.")?;
        let _switching = state.acp.accounts.switching.lock().await;
        let store = Store::of(state, instance).await;
        let before = store.read().await?;
        if let Some(before) = &before {
            keep(state, before, store.files).await?;
        }
        let id = keep(state, &login, store.files).await?;
        replace(state, instance, &store, before.as_ref(), &login, &id).await
    }
}

impl Drop for Apart {
    fn drop(&mut self) {
        // The CLI may write there until it is gone; the sign-in goes first.
        for slot in [LEGACY, UNIFIED] {
            let _ = std::fs::remove_file(self.store.file(slot));
        }
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

/// Saves the account that just signed in the CLI's own way.
pub async fn signed_in(state: &State, instance: &str) {
    lock(&state.acp.accounts.left).take();
    if let Err(message) = save(state, instance).await {
        eprintln!("[antigravity] could not save the account: {message}");
    }
}

/// Signs out by taking the sign-in away from the CLI when the account is saved, so that it can be
/// picked again; false when it is not, and the CLI should do it.
pub async fn sign_out(state: &State, instance: &str) -> Result<bool, String> {
    let _switching = state.acp.accounts.switching.lock().await;
    lock(&state.acp.accounts.left).take();
    let store = Store::of(state, instance).await;
    let Ok(Some(login)) = store.read().await else { return Ok(false) };
    if !list(state)?.iter().any(|saved| saved.is(&login)) {
        return Ok(false);
    }
    keep(state, &login, store.files).await?;
    store.clear().await?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn login(email: &str, refresh: &str, unified: bool) -> Login {
        Login::parse(json!({ "token": { "access_token": "a", "refresh_token": refresh }, "auth_method": "consumer", "id_token_email": email, "unified": unified }).to_string()).unwrap()
    }

    #[test]
    fn a_renewed_sign_in_is_the_same_account() {
        let first = login("a@x.test", "r1", false);
        let renewed = Login::parse(first.contents.replace("\"a\"", "\"b\"")).unwrap();
        assert_eq!((&renewed.grant, renewed.email.as_deref()), (&first.grant, Some("a@x.test")));
        let saved = Saved { id: "1".into(), email: first.email.clone(), method: first.method.clone(), grant: first.grant.clone(), file: true };
        assert!(saved.is(&renewed) && saved.is(&login("A@x.test", "r2", false)) && !saved.is(&login("b@x.test", "r3", false)));
        // Older ones have no wrapper and name the account only in their ID token.
        let claims = URL_SAFE_NO_PAD.encode(r#"{"email":"c@x.test"}"#);
        let old = Login::parse(json!({ "access_token": "a", "id_token": format!("h.{claims}.s") }).to_string()).unwrap();
        assert_eq!(old.email.as_deref(), Some("c@x.test"));
        assert!(Login::parse("{}".into()).is_err() && Login::parse("cut {".into()).is_err());
    }

    #[tokio::test]
    async fn the_cli_reads_the_kind_of_sign_in_written_last() {
        let dir = tempfile::tempdir().unwrap();
        let env = |unified: &str| {
            let home = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
            vec![(home.to_owned(), dir.path().into()), (FORCE_FILES.to_owned(), "1".into()), ("AGY_UNIFIED_LOGIN".to_owned(), unified.into())]
        };
        let store = Store::new(env("on"));
        let (legacy, unified) = (login("a@x.test", "r1", false), login("b@x.test", "r2", true));
        assert!(store.read().await.unwrap().is_none());
        for login in [&legacy, &unified, &legacy, &unified] {
            store.write(login).await.unwrap();
            assert!(store.read().await.unwrap().as_ref() == Some(login));
        }
        // Without the unified kind the CLI still has the older one, and takes no unified one.
        let off = Store::new(env("off"));
        assert!(off.read().await.unwrap() == Some(legacy) && off.write(&unified).await.is_err());
        store.clear().await.unwrap();
        assert!(store.read().await.unwrap().is_none());
        #[cfg(unix)]
        assert_eq!(std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(off.file(LEGACY)).unwrap().permissions()) & 0o777, 0o600);
    }
}
