//! `sftp-path-mapping.ts`.

use crate::js::{posix_join, posix_normalize, posix_relative};

/// Posix path of `local_path` relative to `local_root` ('' for the root itself); Err when outside it.
pub fn local_relative_path(local_root: &str, local_path: &str) -> Result<String, String> {
    let rel = posix_relative(local_root, local_path);
    if rel == ".." || rel.starts_with("../") || rel.starts_with('/') {
        return Err(format!("{local_path} is outside the SFTP folder {local_root}"));
    }
    Ok(rel)
}

pub fn local_to_remote_path(local_root: &str, remote_root: &str, local_path: &str) -> Result<String, String> {
    Ok(posix_join(&[remote_root, &local_relative_path(local_root, local_path)?]))
}

/// Posix path of `remote_path` relative to `remote_root` ('' for the root itself); Err when outside it.
pub fn remote_relative_path(remote_root: &str, remote_path: &str) -> Result<String, String> {
    let rel = posix_relative(remote_root, &posix_normalize(remote_path));
    if rel == ".." || rel.starts_with("../") || rel.starts_with('/') {
        return Err(format!("{remote_path} is outside remotePath {remote_root}"));
    }
    Ok(rel)
}

pub fn remote_to_local_path(local_root: &str, remote_root: &str, remote_path: &str) -> Result<String, String> {
    let rel = remote_relative_path(remote_root, remote_path)?;
    if rel.is_empty() {
        return Ok(local_root.to_owned());
    }
    let mut parts = vec![local_root];
    parts.extend(rel.split('/'));
    Ok(posix_join(&parts))
}
