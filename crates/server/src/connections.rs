//! The other computers whose Zerux the window on this one uses. The page keeps one document about
//! them; the tokens in it go to the system's keyring, the rest to a file.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::keyring::{self, Error};
use crate::paths::write_atomically;

const SERVICE: &str = "net.thezera.zerux.connections";
/// The parts of the document that let their holder in.
const SECRETS: [&str; 2] = ["credentials", "remoteDpopTokens"];

pub struct Connections {
    file: PathBuf,
    /// Tells the documents of several data folders apart in the one keyring.
    account: String,
    /// One change at a time: the file and the keyring belong together.
    turn: tokio::sync::Mutex<()>,
}

/// Takes the tokens out of the document. None when it holds none.
fn split(document: &mut Value) -> Option<Value> {
    let mut secrets = json!({});
    for name in SECRETS {
        if document[name].as_array().is_some_and(|list| !list.is_empty()) {
            secrets[name] = std::mem::replace(&mut document[name], json!([]));
        }
    }
    secrets.as_object().is_some_and(|found| !found.is_empty()).then_some(secrets)
}

impl Connections {
    pub(crate) fn new(data_dir: &Path, account: &str) -> Self {
        Connections { file: data_dir.join("connections.json"), account: account.to_owned(), turn: tokio::sync::Mutex::default() }
    }

    fn read(&self) -> Result<Option<Value>, String> {
        match std::fs::read(&self.file) {
            Ok(text) => serde_json::from_slice(&text).map(Some).map_err(|error| error.to_string()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error.to_string()),
        }
    }

    /// The document as the page stored it.
    pub async fn get(&self) -> Result<Option<String>, String> {
        let _turn = self.turn.lock().await;
        let Some(mut stored) = self.read()? else { return Ok(None) };
        let mut document = stored["document"].take();
        // The keyring may ask the user, so it is left alone while there is nothing in it.
        if stored["hasSecrets"] == true {
            // Without its token a computer is still listed, and asks to be paired again.
            if let Some(secrets) = keyring::get(&[], SERVICE, &self.account).await? {
                let secrets: Value = serde_json::from_str(&secrets).map_err(|error| error.to_string())?;
                for name in SECRETS {
                    if !secrets[name].is_null() {
                        document[name] = secrets[name].clone();
                    }
                }
            }
        }
        Ok(Some(document.to_string()))
    }

    /// Whether the document is kept: false when this computer has no keyring for its tokens.
    pub async fn set(&self, document: &str) -> Result<bool, String> {
        let _turn = self.turn.lock().await;
        let mut document: Value = serde_json::from_str(document).map_err(|error| error.to_string())?;
        let secrets = split(&mut document);
        let had_secrets = self.read().ok().flatten().is_some_and(|stored| stored["hasSecrets"] == true);
        match &secrets {
            Some(secrets) => match keyring::set(&[], SERVICE, &self.account, &secrets.to_string()).await {
                Err(Error::None) => return Ok(false),
                kept => kept?,
            },
            None if had_secrets => keyring::delete(&[], SERVICE, &self.account).await?,
            None => {}
        }
        let stored = json!({ "hasSecrets": secrets.is_some(), "document": document });
        write_atomically(&self.file, stored.to_string().as_bytes()).map_err(|error| error.to_string())?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn tokens_stay_out_of_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let connections = Connections::new(dir.path(), "test");
        assert_eq!(connections.get().await, Ok(None));
        // No keyring is asked while there are no tokens.
        let plain = json!({ "targets": [], "credentials": [], "remoteDpopTokens": [] });
        assert_eq!(connections.set(&plain.to_string()).await, Ok(true));
        let back: Value = serde_json::from_str(&connections.get().await.unwrap().unwrap()).unwrap();
        assert_eq!(back, plain);

        let mut document = json!({ "targets": [1], "credentials": [{ "token": "secret" }], "remoteDpopTokens": [] });
        assert_eq!(split(&mut document), Some(json!({ "credentials": [{ "token": "secret" }] })));
        assert_eq!(document, json!({ "targets": [1], "credentials": [], "remoteDpopTokens": [] }));
    }
}
