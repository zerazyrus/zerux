//! The saved PMS account: validation, where it is kept, and the `/pms` skill config.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{Value, json};

use crate::js;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Account {
    pub base_url: String,
    pub username: String,
    pub password: String,
    pub access_key: String,
}

impl Account {
    pub fn to_json(&self) -> Value {
        json!({
            "baseUrl": self.base_url,
            "username": self.username,
            "password": self.password,
            "accessKey": self.access_key,
        })
    }
}

const INVALID_ACCOUNT: &str = "Enter the PMS URL, username, password and OpenAPI access key.";

/// `parsePmsAccount`: trims, requires an http(s) URL, drops its trailing slashes.
pub fn parse_account(input: Option<&Value>) -> Result<Account, String> {
    let invalid = || INVALID_ACCOUNT.to_string();
    let map = input.and_then(Value::as_object).ok_or_else(invalid)?;
    let text = |key: &str| map.get(key).and_then(Value::as_str).ok_or_else(invalid);
    let base_url = js::trim(text("baseUrl")?).to_string();
    let parsed = url::Url::parse(&base_url).map_err(|_| invalid())?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(invalid());
    }
    let username = js::trim(text("username")?).to_string();
    let password = text("password")?.to_string();
    let access_key = js::trim(text("accessKey")?).to_string();
    let within = |s: &str, max: usize| (1..=max).contains(&js::js_len(s));
    if !within(&username, 200) || !within(&password, 500) || !within(&access_key, 500) {
        return Err(invalid());
    }
    Ok(Account {
        base_url: base_url.trim_end_matches('/').to_string(),
        username,
        password,
        access_key,
    })
}

/// Where the account JSON lives. Called off the async threads.
pub trait SecretStore: Send + Sync {
    fn get(&self) -> Result<Option<String>, String>;
    fn set(&self, value: &str) -> Result<(), String>;
    fn delete(&self) -> Result<(), String>;
}

/// Where accounts come from and go.
#[derive(Clone)]
pub struct AccountSources {
    pub store: Arc<dyn SecretStore>,
    pub skill_config: PathBuf,
}

pub fn default_skill_config_path() -> PathBuf {
    dirs::home_dir()
        .unwrap_or_default()
        .join(".omp")
        .join("skills")
        .join("pms")
        .join("config.json")
}

const UNREADABLE: &str =
    "Could not read the saved PMS account. Allow Zerux to use the keychain, or connect again.";

impl AccountSources {
    async fn blocking<T: Send + 'static>(
        &self,
        run: impl FnOnce(Arc<dyn SecretStore>) -> T + Send + 'static,
    ) -> T {
        let store = self.store.clone();
        tokio::task::spawn_blocking(move || run(store)).await.expect("secret store task")
    }

    pub async fn save(&self, account: &Account) -> Result<(), String> {
        let json = account.to_json().to_string();
        self.blocking(move |store| store.set(&json)).await
    }

    pub async fn clear(&self) -> Result<(), String> {
        self.blocking(|store| store.delete()).await
    }

    pub async fn load(&self) -> Result<Option<Account>, String> {
        let saved = self.blocking(|store| store.get()).await.map_err(|_| UNREADABLE.to_string())?;
        let Some(json) = saved else { return Ok(None) };
        let value: Value = serde_json::from_str(&json).map_err(|e| e.to_string())?;
        parse_account(Some(&value)).map(Some)
    }

    /// `readPmsSkillConfig`: the `/pms` skill's four credentials under the account names.
    pub async fn read_skill_config(&self) -> Option<Value> {
        read_skill_config(&self.skill_config).await
    }
}

pub async fn read_skill_config(path: &Path) -> Option<Value> {
    let text = tokio::fs::read_to_string(path).await.ok()?;
    let config: Value = serde_json::from_str(&text).ok()?;
    let get = |key: &str| config.get(key).and_then(Value::as_str).map(str::to_string);
    Some(json!({
        "baseUrl": get("base_url")?,
        "username": get("username")?,
        "password": get("web_password")?,
        "accessKey": get("access_key")?,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_and_normalizes_accounts() {
        let account = parse_account(Some(&json!({
            "baseUrl": "  https://pms.example.vn// ",
            "username": " me ",
            "password": " secret ",
            "accessKey": " key ",
        })))
        .unwrap();
        assert_eq!(account.base_url, "https://pms.example.vn");
        assert_eq!(account.username, "me");
        assert_eq!(account.password, " secret ");
        assert_eq!(account.access_key, "key");
        for bad in [
            json!({"baseUrl": "ftp://x", "username": "a", "password": "b", "accessKey": "c"}),
            json!({"baseUrl": "https://x", "username": "  ", "password": "b", "accessKey": "c"}),
            json!({"baseUrl": "https://x", "username": "a", "password": "", "accessKey": "c"}),
            json!(null),
        ] {
            assert_eq!(parse_account(Some(&bad)).unwrap_err(), INVALID_ACCOUNT);
        }
    }
}
