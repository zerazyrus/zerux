//! Signing in with Google.

use base64::Engine;
use base64::prelude::BASE64_URL_SAFE_NO_PAD;
use serde::Deserialize;
use serde_json::Value;
use url::Url;

/// The OAuth client, as in the file Google's console gives for a web application.
#[derive(Clone, Deserialize)]
pub struct Client {
    client_id: String,
    client_secret: String,
    auth_uri: String,
    token_uri: String,
}

#[derive(Deserialize)]
struct File {
    web: Client,
}

pub struct Person {
    pub account: String,
    pub email: String,
}

impl Client {
    pub fn read(text: &str) -> Result<Client, String> {
        serde_json::from_str::<File>(text).map(|file| file.web).map_err(|error| format!("not the file of a Google web client: {error}"))
    }

    /// Where the browser goes to choose an account.
    pub fn page(&self, back: &str, state: &str) -> Result<String, url::ParseError> {
        let query = [("client_id", self.client_id.as_str()), ("redirect_uri", back), ("response_type", "code"), ("scope", "openid email"), ("state", state), ("prompt", "select_account")];
        Url::parse_with_params(&self.auth_uri, query).map(String::from)
    }

    /// Who the code Google sent the browser back with stands for.
    pub async fn person(&self, http: &reqwest::Client, back: &str, code: &str) -> Result<Person, String> {
        let form = [("client_id", self.client_id.as_str()), ("client_secret", &self.client_secret), ("redirect_uri", back), ("grant_type", "authorization_code"), ("code", code)];
        let answer = http.post(&self.token_uri).form(&form).send().await.and_then(|answer| answer.error_for_status()).map_err(|error| error.to_string())?;
        let answer: Value = answer.json().await.map_err(|error| error.to_string())?;
        // It came from Google itself over HTTPS, so its signature needs no check.
        let claims = answer["id_token"].as_str().and_then(|token| token.split('.').nth(1)).and_then(|part| BASE64_URL_SAFE_NO_PAD.decode(part).ok()).ok_or("no id_token")?;
        let claims: Value = serde_json::from_slice(&claims).map_err(|error| error.to_string())?;
        if claims["aud"] != self.client_id.as_str() || claims["email_verified"] != true {
            return Err("the account has no confirmed address".into());
        }
        match (claims["sub"].as_str(), claims["email"].as_str()) {
            (Some(account), Some(email)) => Ok(Person { account: account.to_owned(), email: email.to_ascii_lowercase() }),
            _ => Err("no account in the id_token".into()),
        }
    }
}
