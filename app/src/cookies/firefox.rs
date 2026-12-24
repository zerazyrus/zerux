//! Cookies of Firefox and Zen: a plain SQLite file.

use std::path::Path;

use super::{Cookie, Found, SameSite, open};

/// These versions wrote Lax for cookies that said nothing, and the truth in `rawSameSite`.
const RAW_SAME_SITE: std::ops::RangeInclusive<i64> = 10..=14;
/// From this version on, a cookie's end is in milliseconds.
const MILLISECONDS: i64 = 16;

/// Cookies of containers and private windows stay behind: here they would mix with the others.
pub fn read(file: &Path) -> rusqlite::Result<Found> {
    let database = open(file)?;
    let version: i64 = database.query_row("pragma user_version", [], |row| row.get(0))?;
    let raw = if RAW_SAME_SITE.contains(&version) { "rawSameSite" } else { "null" };
    let mut query = database.prepare(&format!(
        "select host, name, value, path, expiry, isSecure, isHttpOnly, sameSite, {raw} from moz_cookies where originAttributes = ''"
    ))?;
    let rows = query.query_map([], |row| {
        let expiry: i64 = row.get(4)?;
        let same_site: (Option<i64>, Option<i64>) = (row.get(7)?, row.get(8)?);
        Ok(Cookie {
            host: row.get(0)?,
            name: row.get(1)?,
            value: row.get(2)?,
            path: row.get(3)?,
            secure: row.get(5)?,
            http_only: row.get(6)?,
            expires: (expiry > 0).then_some(if version >= MILLISECONDS { expiry / 1000 } else { expiry }),
            same_site: match same_site {
                (Some(1), Some(0)) => SameSite::Open,
                (Some(1), _) => SameSite::Lax,
                (Some(2), _) => SameSite::Strict,
                _ => SameSite::Open,
            },
        })
    })?;
    Ok(Found { cookies: rows.collect::<Result<_, _>>()?, unreadable: Vec::new() })
}

#[cfg(test)]
mod tests {
    use rusqlite::Connection;

    use super::*;

    #[test]
    fn versions_differ_in_time_and_same_site() {
        let dir = tempfile::tempdir().unwrap();
        for (version, raw, expiry, same_site) in [(12, ", rawSameSite", 4_000_000_000, SameSite::Open), (16, "", 4_000_000_000_000_i64, SameSite::Lax)] {
            let file = dir.path().join(format!("{version}.sqlite"));
            let zero = if raw.is_empty() { "" } else { ", 0" };
            let sql = format!(
                "pragma user_version = {version};
                 create table moz_cookies(host, name, value, path, expiry, isSecure, isHttpOnly, sameSite, originAttributes{raw});
                 insert into moz_cookies values ('.a.com', 'n', 'v', '/', {expiry}, 1, 1, 1, ''{zero});
                 insert into moz_cookies values ('.a.com', 'n', 'work', '/', {expiry}, 1, 1, 1, '^userContextId=2'{zero});"
            );
            Connection::open(&file).unwrap().execute_batch(&sql).unwrap();
            let found = read(&file).unwrap();
            assert_eq!(found.cookies.len(), 1);
            let cookie = &found.cookies[0];
            assert_eq!((cookie.value.as_str(), cookie.expires, cookie.same_site), ("v", Some(4_000_000_000), same_site));
        }
    }
}
