//! `sftp-transfers.ts`: listing, reading, upload and download over one SFTP session.

use crate::fs_error::node_fs_error;
use crate::js::{posix_dirname, posix_join};
use crate::types::{SftpRemoteEntry, TransferCounts};
use futures::TryStreamExt;
use icu_collator::options::{CollatorOptions, Strength};
use icu_collator::preferences::CollationNumericOrdering;
use icu_collator::{Collator, CollatorBorrowed, CollatorPreferences};
use russh_sftp::client::error::Error as SftpError;
use russh_sftp::client::fs::Metadata;
use russh_sftp::client::SftpSession;
use russh_sftp::protocol::{FileAttributes, OpenFlags, StatusCode};
use std::collections::HashSet;
use std::path::Path;
use std::sync::{LazyLock, Mutex};

const TRANSFER_CONCURRENCY: usize = 4;
/// Diffing larger files in Monaco is not useful and would bloat IPC.
pub const MAX_REMOTE_READ_BYTES: u64 = 10 * 1024 * 1024;

/// ssh2's SFTP error message: the server's text, else the status name.
pub fn sftp_error(error: SftpError) -> String {
    match error {
        SftpError::Status(status) if !status.error_message.is_empty() => status.error_message,
        SftpError::Status(status) => status.status_code.to_string(),
        other => other.to_string(),
    }
}

fn is_no_such_file(error: &SftpError) -> bool {
    matches!(error, SftpError::Status(status) if status.status_code == StatusCode::NoSuchFile)
}

pub async fn stat_remote(sftp: &SftpSession, remote_path: &str) -> Result<Option<Metadata>, String> {
    match sftp.metadata(remote_path).await {
        Ok(meta) => Ok(Some(meta)),
        Err(e) if is_no_such_file(&e) => Ok(None),
        Err(e) => Err(sftp_error(e)),
    }
}

static REMOTE_NAME_COLLATOR: LazyLock<CollatorBorrowed<'static>> = LazyLock::new(|| {
    let mut prefs = CollatorPreferences::default();
    prefs.numeric_ordering = Some(CollationNumericOrdering::True);
    let mut options = CollatorOptions::default();
    options.strength = Some(Strength::Primary);
    Collator::try_new(prefs, options).expect("compiled collation data")
});

/// `Intl.Collator(undefined, { numeric: true, sensitivity: 'base' }).compare`.
pub fn compare_remote_names(a: &str, b: &str) -> std::cmp::Ordering {
    REMOTE_NAME_COLLATOR.compare(a, b)
}

/// Folder entries, folders first then by name; symlinks report what they point at.
pub async fn list_remote_directory(
    sftp: &SftpSession,
    remote_dir: &str,
    is_ignored: impl Fn(&str, bool) -> bool,
) -> Result<Vec<SftpRemoteEntry>, String> {
    let list = sftp.read_dir(remote_dir).await.map_err(sftp_error)?;
    let items: Vec<(String, Metadata)> = list.map(|entry| (entry.file_name(), entry.metadata())).collect();
    let entries = futures::future::join_all(items.into_iter().map(|(name, mut attrs)| async move {
        let path = posix_join(&[remote_dir, &name]);
        if attrs.file_type().is_symlink()
            && let Ok(Some(target)) = stat_remote(sftp, &path).await
        {
            attrs = target;
        }
        SftpRemoteEntry {
            name,
            path,
            is_directory: attrs.file_type().is_dir(),
            size: attrs.size.unwrap_or(0),
            mtime_ms: u64::from(attrs.mtime.unwrap_or(0)) * 1000,
        }
    }))
    .await;
    let mut entries: Vec<_> = entries.into_iter().filter(|e| !is_ignored(&e.name, e.is_directory)).collect();
    entries.sort_by(|a, b| match (a.is_directory, b.is_directory) {
        (x, y) if x == y => compare_remote_names(&a.name, &b.name),
        (true, _) => std::cmp::Ordering::Less,
        _ => std::cmp::Ordering::Greater,
    });
    Ok(entries)
}

pub async fn read_remote_file_text(sftp: &SftpSession, remote_path: &str) -> Result<Option<String>, String> {
    let Some(stats) = stat_remote(sftp, remote_path).await? else { return Ok(None) };
    if stats.file_type().is_dir() {
        return Err(format!("{remote_path} is a folder on the server"));
    }
    if stats.size.unwrap_or(0) > MAX_REMOTE_READ_BYTES {
        return Err(format!("{remote_path} is larger than 10 MB"));
    }
    let bytes = sftp.read(remote_path).await.map_err(sftp_error)?;
    Ok(Some(String::from_utf8_lossy(&bytes).into_owned()))
}

fn mkdir_remote<'a>(
    sftp: &'a SftpSession,
    remote_dir: String,
    known: &'a Mutex<HashSet<String>>,
) -> futures::future::BoxFuture<'a, Result<(), String>> {
    Box::pin(async move {
        if known.lock().unwrap().contains(&remote_dir) || remote_dir == "/" || remote_dir == "." {
            return Ok(());
        }
        match stat_remote(sftp, &remote_dir).await? {
            Some(existing) => {
                if !existing.file_type().is_dir() {
                    return Err(format!("{remote_dir} exists on the server and is not a folder"));
                }
            }
            None => {
                mkdir_remote(sftp, posix_dirname(&remote_dir), known).await?;
                if let Err(error) = sftp.create_dir(remote_dir.as_str()).await {
                    // Another parallel upload may have created it first.
                    let created = stat_remote(sftp, &remote_dir).await?.is_some_and(|m| m.file_type().is_dir());
                    if !created {
                        return Err(sftp_error(error));
                    }
                }
            }
        }
        known.lock().unwrap().insert(remote_dir);
        Ok(())
    })
}

/// ssh2 `fastPut`: open 'w', chmod when a mode is given and the file is not empty, then copy.
pub async fn fast_put(sftp: &SftpSession, local: &str, remote: &str, mode: Option<u32>) -> Result<(), String> {
    let mut source = tokio::fs::File::open(local).await.map_err(|e| node_fs_error(&e, "open", local))?;
    let size = source.metadata().await.map_err(|e| node_fs_error(&e, "fstat", local))?.len();
    let mut file = sftp
        .open_with_flags(remote, OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::TRUNCATE)
        .await
        .map_err(sftp_error)?;
    if size == 0 {
        return file.shutdown_and_close().await;
    }
    if let Some(mode) = mode {
        let attrs = FileAttributes { permissions: Some(mode), ..FileAttributes::empty() };
        if file.set_metadata(attrs.clone()).await.is_err() {
            let _ = sftp.set_metadata(remote, attrs).await;
        }
    }
    tokio::io::copy(&mut source, &mut file).await.map_err(|e| e.to_string())?;
    file.shutdown_and_close().await
}

/// ssh2 `fastGet`: the remote file over `local` (created or truncated).
pub async fn fast_get(sftp: &SftpSession, remote: &str, local: &str) -> Result<(), String> {
    let mut file = sftp.open(remote).await.map_err(sftp_error)?;
    let mut target = tokio::fs::File::create(local).await.map_err(|e| node_fs_error(&e, "open", local))?;
    tokio::io::copy(&mut file, &mut target).await.map_err(|e| e.to_string())?;
    let _ = file.close().await;
    Ok(())
}

trait CloseExt {
    async fn shutdown_and_close(self) -> Result<(), String>;
}

impl CloseExt for russh_sftp::client::fs::File {
    async fn shutdown_and_close(mut self) -> Result<(), String> {
        use tokio::io::AsyncWriteExt;
        self.shutdown().await.map_err(|e| e.to_string())?;
        self.close().await.map_err(|e| e.to_string())
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct FilePair {
    pub local: String,
    pub remote: String,
    pub size: u64,
}

/// What an upload will write: remote folders (parents first) and files, after ignore matching.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct UploadPlan {
    pub files: Vec<FilePair>,
    pub directories: Vec<String>,
    pub ignored: u64,
}

fn local_join(base: &str, name: &str) -> String {
    Path::new(base).join(name).to_string_lossy().into_owned()
}

/// Walks a local file or folder that maps to `remote_path`; `relative_path` drives ignore matching.
pub fn plan_upload(
    local_path: &str,
    remote_path: &str,
    relative_path: &str,
    is_ignored: &dyn Fn(&str, bool) -> bool,
) -> Result<UploadPlan, String> {
    fn collect(local: &str, remote: &str, rel: &str, is_ignored: &dyn Fn(&str, bool) -> bool, plan: &mut UploadPlan) -> Result<(), String> {
        let stats = std::fs::metadata(local).map_err(|e| node_fs_error(&e, "stat", local))?;
        if is_ignored(rel, stats.is_dir()) {
            plan.ignored += 1;
            return Ok(());
        }
        if stats.is_file() {
            plan.files.push(FilePair { local: local.to_owned(), remote: remote.to_owned(), size: stats.len() });
            return Ok(());
        }
        if !stats.is_dir() {
            return Ok(());
        }
        plan.directories.push(remote.to_owned());
        let entries = std::fs::read_dir(local).map_err(|e| node_fs_error(&e, "scandir", local))?;
        for entry in entries {
            let entry = entry.map_err(|e| node_fs_error(&e, "scandir", local))?;
            let name = entry.file_name().to_string_lossy().into_owned();
            collect(&local_join(local, &name), &posix_join(&[remote, &name]), &posix_join(&[rel, &name]), is_ignored, plan)?;
        }
        Ok(())
    }
    let mut plan = UploadPlan::default();
    collect(local_path, remote_path, relative_path, is_ignored, &mut plan)?;
    Ok(plan)
}

/// Uploads a plan as the login user, creating missing remote folders.
pub async fn upload_path(sftp: &SftpSession, plan: &UploadPlan) -> Result<TransferCounts, String> {
    let known = Mutex::new(HashSet::new());
    for directory in &plan.directories {
        mkdir_remote(sftp, directory.clone(), &known).await?;
    }
    let counts = Mutex::new(TransferCounts { ignored: plan.ignored, directories: plan.directories.len() as u64, ..Default::default() });
    futures::stream::iter(plan.files.iter().map(Ok))
        .try_for_each_concurrent(TRANSFER_CONCURRENCY, |file| {
            let (known, counts) = (&known, &counts);
            async move {
                mkdir_remote(sftp, posix_dirname(&file.remote), known).await?;
                fast_put(sftp, &file.local, &file.remote, None).await?;
                let mut c = counts.lock().unwrap();
                c.files += 1;
                c.bytes += file.size;
                Ok::<_, String>(())
            }
        })
        .await?;
    Ok(counts.into_inner().unwrap())
}

/// Downloads a remote file or folder to `local_path`, overwriting local files like natizyskunk.sftp.
pub async fn download_path(
    sftp: &SftpSession,
    remote_path: &str,
    local_path: &str,
    relative_path: &str,
    is_ignored: &(dyn Fn(&str, bool) -> bool + Sync),
) -> Result<TransferCounts, String> {
    let mut counts = TransferCounts::default();
    let Some(root) = stat_remote(sftp, remote_path).await? else {
        return Err(format!("{remote_path} does not exist on the server"));
    };
    let mut files: Vec<FilePair> = Vec::new();
    let mut directories: Vec<String> = Vec::new();
    // Depth-first in readdir order, like the recursive TS walk.
    let mut stack = vec![(remote_path.to_owned(), local_path.to_owned(), relative_path.to_owned(), root)];
    while let Some((remote, local, rel, stats)) = stack.pop() {
        if is_ignored(&rel, stats.file_type().is_dir()) {
            counts.ignored += 1;
            continue;
        }
        if stats.file_type().is_file() {
            files.push(FilePair { local, remote, size: stats.size.unwrap_or(0) });
            continue;
        }
        if !stats.file_type().is_dir() {
            continue;
        }
        directories.push(local.clone());
        let list = sftp.read_dir(remote.as_str()).await.map_err(sftp_error)?;
        let mut children = Vec::new();
        for item in list {
            let name = item.file_name();
            let child_remote = posix_join(&[&remote, &name]);
            let attrs = item.metadata();
            let child_stats = if attrs.file_type().is_symlink() { stat_remote(sftp, &child_remote).await? } else { Some(attrs) };
            if let Some(child_stats) = child_stats {
                children.push((child_remote, local_join(&local, &name), posix_join(&[&rel, &name]), child_stats));
            }
        }
        stack.extend(children.into_iter().rev());
    }

    for directory in &directories {
        tokio::fs::create_dir_all(directory).await.map_err(|e| node_fs_error(&e, "mkdir", directory))?;
    }
    counts.directories = directories.len() as u64;
    let done = Mutex::new(counts);
    futures::stream::iter(files.iter().map(Ok))
        .try_for_each_concurrent(TRANSFER_CONCURRENCY, |file| {
            let done = &done;
            async move {
                let parent = Path::new(&file.local).parent().map(|p| p.to_path_buf()).unwrap_or_default();
                tokio::fs::create_dir_all(&parent).await.map_err(|e| node_fs_error(&e, "mkdir", &parent.to_string_lossy()))?;
                fast_get(sftp, &file.remote, &file.local).await?;
                let mut c = done.lock().unwrap();
                c.files += 1;
                c.bytes += file.size;
                Ok::<_, String>(())
            }
        })
        .await?;
    Ok(done.into_inner().unwrap())
}

