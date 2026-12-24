//! Reading release files from the agents' vendors.

use std::time::Duration;

use serde_json::Value;

use crate::State;

/// `url`, or the same file under the address the server was told to use instead.
pub fn address(state: &State, url: &str) -> String {
    match &state.options.downloads_url {
        Some(base) => format!("{}/{}", base.trim_end_matches('/'), url.trim_start_matches("https://")),
        None => url.to_owned(),
    }
}

pub async fn get(state: &State, url: &str) -> Result<reqwest::Response, String> {
    let response = reqwest::get(address(state, url)).await.map_err(|error| error.without_url().to_string())?;
    if response.status().is_success() { Ok(response) } else { Err(format!("HTTP {}", response.status().as_u16())) }
}

/// A small text file, if it comes in time.
pub async fn text(state: &State, url: &str, wait: Duration) -> Option<String> {
    let read = async { get(state, url).await.ok()?.text().await.ok() };
    tokio::time::timeout(wait, read).await.ok()?
}

pub async fn json(state: &State, url: &str, wait: Duration) -> Option<Value> {
    serde_json::from_str(&text(state, url, wait).await?).ok()
}
