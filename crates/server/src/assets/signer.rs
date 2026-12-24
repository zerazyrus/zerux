//! Signed URLs: what an asset or upload URL allows is written in the URL itself, with an
//! HMAC-SHA256 made with this process's key. The browser loads such URLs without the session; they end with the server that made them.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::Utc;
use serde_json::Value;
use sha2::{Digest, Sha256};

const BLOCK: usize = 64;

pub struct Signer {
    key: [u8; BLOCK],
}

pub fn now_ms() -> i64 {
    Utc::now().timestamp_millis()
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

impl Signer {
    pub fn new() -> Signer {
        let mut key = [0; BLOCK];
        getrandom::fill(&mut key).expect("system randomness");
        Signer { key }
    }

    fn sign(&self, payload: &str) -> [u8; 32] {
        let inner = Sha256::new().chain_update(self.key.map(|byte| byte ^ 0x36)).chain_update(payload).finalize();
        Sha256::new().chain_update(self.key.map(|byte| byte ^ 0x5c)).chain_update(inner).finalize().into()
    }

    /// `claims` as a token that fits in one path segment.
    pub fn token(&self, claims: &Value) -> String {
        let payload = URL_SAFE_NO_PAD.encode(claims.to_string());
        let signature = URL_SAFE_NO_PAD.encode(self.sign(&payload));
        format!("{payload}.{signature}")
    }

    /// Shows that a page was sent for `token`, to who holds the token's reply.
    pub fn proof(&self, token: &str) -> String {
        let payload = token.split('.').next().unwrap_or_default();
        URL_SAFE_NO_PAD.encode(self.sign(&format!("mcp-app-document:{payload}")))
    }

    /// The claims of a token this process made that has not expired.
    pub fn open(&self, token: &str) -> Option<Value> {
        let (payload, signature) = token.split_once('.')?;
        let given = URL_SAFE_NO_PAD.decode(signature).ok()?;
        let expected = self.sign(payload);
        // Every byte is compared, so the time taken tells nothing.
        let differs = given.len() != expected.len() || given.iter().zip(expected).fold(0, |all, (a, b)| all | (a ^ b)) != 0;
        if differs {
            return None;
        }
        let claims: Value = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(payload).ok()?).ok()?;
        (claims["expiresAt"].as_i64()? > now_ms()).then_some(claims)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_token_opens_until_it_is_changed_or_expires() {
        let signer = Signer::new();
        let claims = json!({ "kind": "x", "expiresAt": now_ms() + 60_000 });
        let token = signer.token(&claims);
        assert_eq!(signer.open(&token), Some(claims));
        assert_eq!(Signer::new().open(&token), None);
        let (payload, signature) = token.split_once('.').unwrap();
        assert_eq!(signer.open(&format!("{}.{signature}", URL_SAFE_NO_PAD.encode(r#"{"expiresAt":9999999999999}"#))), None);
        assert_eq!(signer.open(&format!("{payload}.")), None);
        assert_eq!(signer.open(&signer.token(&json!({ "expiresAt": now_ms() - 1 }))), None);
    }

    #[test]
    fn signs_as_hmac_sha256_does() {
        // RFC 4231, test case 2.
        let mut key = [0; BLOCK];
        key[..4].copy_from_slice(b"Jefe");
        let signature = Signer { key }.sign("what do ya want for nothing?");
        assert_eq!(hex(&signature), "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843");
    }
}
