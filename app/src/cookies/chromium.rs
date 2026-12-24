//! Cookies of Chromium's family: a SQLite file whose values are encrypted with a key kept in the
//! Keychain.

use std::ffi::{c_char, c_void};
use std::path::Path;

use security_framework::passwords::get_generic_password;
use sha2::{Digest, Sha256};

use super::{Cookie, Found, Refusal, SameSite, bare, open};

pub type Key = [u8; 16];

/// From this version on, a value starts with the hash of the host it belongs to.
const BOUND_TO_HOST: i64 = 24;
/// From this version on, cookies can be kept apart by the site that embeds them.
const PARTITIONED: i64 = 15;
/// Seconds from 1601, where Chromium counts from, to 1970.
const EPOCH: i64 = 11_644_473_600;
/// Security's `errSecItemNotFound`.
const NOT_FOUND: i32 = -25300;
/// Its `errSecNotAvailable`: there is no Keychain.
const NOT_AVAILABLE: i32 = -25291;

// CommonCrypto, part of the system library.
unsafe extern "C" {
    fn CCKeyDerivationPBKDF(
        algorithm: u32, password: *const c_char, password_len: usize, salt: *const u8, salt_len: usize,
        prf: u32, rounds: u32, key: *mut u8, key_len: usize,
    ) -> i32;
    fn CCCrypt(
        operation: u32, algorithm: u32, options: u32, key: *const c_void, key_len: usize, iv: *const c_void,
        input: *const c_void, input_len: usize, output: *mut c_void, output_len: usize, moved: *mut usize,
    ) -> i32;
}

/// The key of a browser's cookies; macOS asks the user before it hands out another app's item.
pub fn key(service: &str, account: &str) -> Result<Key, Refusal> {
    match get_generic_password(service, account) {
        Ok(secret) if !secret.is_empty() => Ok(derive(&secret)),
        Ok(_) => Err(Refusal::KeychainItemMissing),
        Err(error) => Err(match error.code() {
            NOT_FOUND => Refusal::KeychainItemMissing,
            NOT_AVAILABLE => Refusal::KeychainUnavailable,
            _ => Refusal::NeedsKeychainApproval,
        }),
    }
}

fn derive(secret: &[u8]) -> Key {
    const PBKDF2: u32 = 2;
    const HMAC_SHA1: u32 = 1;
    let (salt, mut key) = (b"saltysalt", [0; 16]);
    // SAFETY: each pointer goes with the length of what it points to.
    let status = unsafe {
        CCKeyDerivationPBKDF(PBKDF2, secret.as_ptr().cast(), secret.len(), salt.as_ptr(), salt.len(), HMAC_SHA1, 1003, key.as_mut_ptr(), key.len())
    };
    assert_eq!(status, 0, "PBKDF2 takes any password");
    key
}

/// AES-128-CBC with padding, and an initial vector of spaces.
fn crypt(operation: u32, input: &[u8], key: &Key) -> Option<Vec<u8>> {
    const AES: u32 = 0;
    const PADDED: u32 = 1;
    let (iv, mut output, mut length) = ([b' '; 16], vec![0; input.len() + 16], 0);
    // SAFETY: each pointer goes with the length of what it points to; `iv` is one block.
    let status = unsafe {
        CCCrypt(
            operation, AES, PADDED, key.as_ptr().cast(), key.len(), iv.as_ptr().cast(), input.as_ptr().cast(), input.len(),
            output.as_mut_ptr().cast(), output.len(), &mut length,
        )
    };
    output.truncate(length);
    (status == 0).then_some(output)
}

fn decrypt(stored: &[u8], key: &Key, host: &str, version: i64) -> Option<String> {
    let plain = match stored.strip_prefix(b"v10") {
        Some(sealed) => crypt(1, sealed, key)?,
        // Only Linux and Windows write other kinds.
        None if stored.starts_with(b"v11") || stored.starts_with(b"v20") => return None,
        None => stored.to_vec(),
    };
    let value = if version >= BOUND_TO_HOST { plain.strip_prefix(Sha256::digest(host).as_slice())? } else { &plain[..] };
    Some(String::from_utf8_lossy(value).into_owned())
}

pub fn read(file: &Path, key: &Key) -> Result<Found, Refusal> {
    read_rows(file, key).map_err(|_| Refusal::ReadFailed)
}

fn read_rows(file: &Path, key: &Key) -> rusqlite::Result<Found> {
    let database = open(file)?;
    let mut found = Found::default();
    // Chromium empties a damaged file down to no tables, and fills it again later.
    if !database.table_exists(None, "cookies")? {
        return Ok(found);
    }
    let version: i64 = database.query_row("select cast(value as integer) from meta where key = 'version'", [], |row| row.get(0))?;
    let site = if version >= PARTITIONED { "top_frame_site_key" } else { "''" };
    let mut query = database.prepare(&format!(
        "select host_key, name, value, encrypted_value, path, expires_utc / 1000000, is_secure, is_httponly, samesite, {site} from cookies"
    ))?;
    let mut rows = query.query([])?;
    while let Some(row) = rows.next()? {
        let host: String = row.get(0)?;
        let sealed: Vec<u8> = row.get(3)?;
        let is_partitioned = !row.get::<_, String>(9)?.is_empty();
        let value = match is_partitioned {
            // WebKit's store has no place for it, and outside its partition it would leak.
            true => None,
            false if sealed.is_empty() => Some(row.get(2)?),
            false => decrypt(&sealed, key, &host, version),
        };
        let Some(value) = value else {
            found.unreadable.push(bare(&host).to_owned());
            continue;
        };
        let expires: i64 = row.get(5)?;
        found.cookies.push(Cookie {
            host,
            name: row.get(1)?,
            value,
            path: row.get(4)?,
            secure: row.get(6)?,
            http_only: row.get(7)?,
            expires: (expires > 0).then(|| expires - EPOCH),
            same_site: match row.get(8)? {
                1 => SameSite::Lax,
                2 => SameSite::Strict,
                _ => SameSite::Open,
            },
        });
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use rusqlite::{Connection, params};

    use super::*;

    #[test]
    fn the_key_is_chromiums() {
        // `hashlib.pbkdf2_hmac("sha1", b"peanuts", b"saltysalt", 1003, 16)`
        assert_eq!(derive(b"peanuts"), KEY);
    }

    const KEY: Key = [0xd9, 0xa0, 0x9d, 0x49, 0x9b, 0x4e, 0x1b, 0x74, 0x61, 0xf2, 0x8e, 0x67, 0x97, 0x2c, 0x6d, 0xbd];

    #[test]
    fn values_open_only_for_their_host() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("Cookies");
        let key = derive(b"secret");
        let sealed = |host: &str, value: &str| {
            let plain = [Sha256::digest(host).as_slice(), value.as_bytes()].concat();
            [b"v10".as_slice(), &crypt(0, &plain, &key).unwrap()].concat()
        };
        let database = Connection::open(&file).unwrap();
        database
            .execute_batch(
                "create table meta(key, value); insert into meta values ('version', '24');
                 create table cookies(host_key text, name text, value text, encrypted_value blob, path text, expires_utc integer,
                   is_secure integer, is_httponly integer, samesite integer, top_frame_site_key text);",
            )
            .unwrap();
        let add = |host: &str, value: &str, sealed: Vec<u8>, site: &str| {
            let expires = (4_000_000_000 + EPOCH) * 1_000_000;
            let row = params![host, "sid", value, sealed, "/", expires, 1, 0, 1, site];
            database.execute("insert into cookies values (?,?,?,?,?,?,?,?,?,?)", row).unwrap();
        };
        add(".a.com", "", sealed(".a.com", "good"), "");
        add("b.com", "plain", vec![], "");
        add(".moved.com", "", sealed(".a.com", "stolen"), "");
        add("framed.com", "", sealed("framed.com", "x"), "https://top.com");
        add("other.com", "", [b"v10".as_slice(), &[7; 16]].concat(), "");

        let found = read(&file, &key).unwrap();
        let read: Vec<_> = found.cookies.iter().map(|cookie| (cookie.host.as_str(), cookie.value.as_str())).collect();
        assert_eq!(read, [(".a.com", "good"), ("b.com", "plain")]);
        assert_eq!(found.unreadable, ["moved.com", "framed.com", "other.com"]);
        let first = &found.cookies[0];
        assert_eq!((first.expires, first.secure, first.http_only, first.same_site), (Some(4_000_000_000), true, false, SameSite::Lax));
    }
}
