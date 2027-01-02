//! The model files on this computer. A file counts only once its checksum is right, which is
//! remembered beside it, and one the user already has for another app is linked instead of fetched.

use std::collections::{HashMap, HashSet};
use std::fs::Metadata;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use regex::Regex;
use reqwest::StatusCode;
use reqwest::header::{CONTENT_RANGE, RANGE};
use ring::digest;

use crate::{os, paths};

/// A file of a repository on Hugging Face, or of `url`.
#[derive(Clone, Copy)]
pub struct File {
    pub repository: &'static str,
    pub revision: &'static str,
    /// Inside the repository.
    pub path: &'static str,
    pub size: u64,
    pub sha256: &'static str,
    /// Older files that serve as well: their size and checksum.
    pub superseded: &'static [(u64, &'static str)],
    /// Where it is, if not on Hugging Face.
    pub url: Option<&'static str>,
    /// What it is called here, where others have its name.
    pub local: Option<&'static str>,
}

impl File {
    pub fn name(&self) -> &'static str {
        self.local.unwrap_or_else(|| self.path.rsplit('/').next().unwrap_or(self.path))
    }

    fn address(&self) -> String {
        match self.url {
            Some(url) => url.to_owned(),
            None => format!("https://huggingface.co/{}/resolve/{}/{}", self.repository, self.revision, self.path),
        }
    }

    /// The checksum a file of this size must have.
    fn checksum(&self, size: u64) -> Option<&'static str> {
        std::iter::once((self.size, self.sha256)).chain(self.superseded.iter().copied()).find(|(known, _)| *known == size).map(|(_, sha256)| sha256)
    }
}

#[derive(Clone, Debug)]
pub enum Failure {
    Status(u16),
    /// Not the file that was asked for.
    Unexpected,
    Corrupt,
    Unreachable,
    Interrupted,
    Disk(io::ErrorKind),
}

impl From<io::Error> for Failure {
    fn from(error: io::Error) -> Self {
        Failure::Disk(error.kind())
    }
}

impl Failure {
    pub fn text(&self) -> Option<String> {
        let text = match self {
            Failure::Status(status) => return Some(format!("The model download server answered with HTTP {status}.")),
            Failure::Corrupt => "The downloaded model failed integrity verification. Try downloading it again.",
            Failure::Unexpected => "The model download returned unexpected data. Try downloading it again.",
            Failure::Unreachable => "Could not reach the model download server. Check this environment's connection and try again.",
            Failure::Interrupted => "The model download connection was interrupted. Try downloading it again.",
            Failure::Disk(io::ErrorKind::StorageFull) => "Not enough disk space on this environment to save the model.",
            Failure::Disk(io::ErrorKind::ReadOnlyFilesystem) => "The model directory on this environment is read-only.",
            Failure::Disk(io::ErrorKind::PermissionDenied) => "This environment does not have permission to write the model file.",
            Failure::Disk(_) => return None,
        };
        Some(text.to_owned())
    }
}

/// How far a download is.
#[derive(Default)]
pub struct Progress {
    pub downloaded: AtomicU64,
    pub verifying: AtomicBool,
}

pub struct Store {
    dir: PathBuf,
    /// Where files are fetched from in place of Hugging Face, in tests.
    mirror: Option<String>,
    /// Files with a wrong checksum, by [`identity`], so that they do not count as installed.
    corrupt: Mutex<HashMap<PathBuf, String>>,
}

const ATTEMPTS: usize = 3;
const SEARCH_DEPTH: usize = 5;
const SEARCH_ENTRIES: usize = 5_000;
/// A connection that brings nothing for this long is given up and taken up again.
const SILENCE: Duration = Duration::from_secs(60);

fn beside(path: &Path, ending: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(ending);
    name.into()
}

fn remove(path: &Path) -> io::Result<()> {
    match std::fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

fn size(path: &Path) -> u64 {
    std::fs::metadata(path).map_or(0, |meta| meta.len())
}

/// `path` if it may be `file`, going by its size.
fn expected(file: &File, path: &Path) -> Option<Metadata> {
    std::fs::metadata(path).ok().filter(|meta| meta.is_file() && file.checksum(meta.len()).is_some())
}

/// Changes with the file's content, as far as can be told without reading it.
fn identity(file: &File, meta: &Metadata) -> String {
    format!("{}:{}:{}:{}", file.checksum(meta.len()).unwrap_or_default(), meta.len(), os::modified_ms(meta), os::volume(meta))
}

fn has_checksum(path: &Path, sha256: &str) -> bool {
    let read = || {
        let (mut file, mut hash, mut chunk) = (std::fs::File::open(path)?, digest::Context::new(&digest::SHA256), vec![0; 1 << 20]);
        loop {
            match file.read(&mut chunk)? {
                0 => return io::Result::Ok(hash.finish()),
                read => hash.update(&chunk[..read]),
            }
        }
    };
    read().is_ok_and(|hash| hash.as_ref().iter().map(|byte| format!("{byte:02x}")).collect::<String>() == sha256)
}

fn note(path: &Path, text: &str) {
    let written = os::private(std::fs::OpenOptions::new().write(true).create(true).truncate(true)).open(path).and_then(|mut file| file.write_all(text.as_bytes()));
    if let Err(error) = written {
        eprintln!("[speech] could not write {}: {error}", path.display());
    }
}

/// The files in `root`, or `root` itself.
fn files_under(root: &Path) -> Vec<(PathBuf, u64)> {
    let (mut files, mut pending) = (Vec::new(), vec![(root.to_owned(), SEARCH_DEPTH)]);
    for _ in 0..SEARCH_ENTRIES {
        let Some((path, depth)) = pending.pop() else { break };
        let Ok(meta) = std::fs::metadata(&path) else { continue };
        if meta.is_dir() && depth > 0 {
            pending.extend(std::fs::read_dir(&path).into_iter().flatten().flatten().map(|entry| (entry.path(), depth - 1)));
        } else if meta.is_file() {
            files.push((path, meta.len()));
        }
    }
    files
}

/// Where the Hugging Face cache and Handy, another dictation app, keep this same file.
fn known_copies(file: &File) -> Vec<PathBuf> {
    let home = paths::home();
    let apps: &[&str] = if cfg!(target_os = "macos") {
        &["Library/Application Support"]
    } else if cfg!(windows) {
        &["AppData/Roaming"]
    } else {
        &[".local/share", ".config"]
    };
    let cache = home.join(".cache/huggingface/hub").join(format!("models--{}", file.repository.replace('/', "--"))).join("snapshots").join(file.revision).join(file.path);
    std::iter::once(cache).chain(apps.iter().map(|app| home.join(app).join("com.pais.handy/models").join(file.name()))).collect()
}

impl Store {
    pub fn open(data_dir: &Path, mirror: Option<String>) -> Store {
        static STAGED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\.[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}\.part$").expect("a fixed pattern"));
        let dir = data_dir.join("speech").join("models");
        // Links that were being made when the app stopped. A download's own `.part` is taken up again.
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            if STAGED.is_match(&entry.file_name().to_string_lossy()) {
                let _ = remove(&entry.path());
            }
        }
        Store { dir, mirror, corrupt: Mutex::default() }
    }

    fn place(&self, file: &File) -> PathBuf {
        self.dir.join(file.name())
    }

    fn known_corrupt(&self, path: &Path, identity: &str) -> bool {
        self.corrupt.lock().unwrap_or_else(|p| p.into_inner()).get(path).is_some_and(|known| known == identity)
    }

    /// Whether the file is there, without reading it.
    pub fn is_ready(&self, file: &File) -> bool {
        let path = self.place(file);
        expected(file, &path).is_some_and(|meta| !self.known_corrupt(&path, &identity(file, &meta)))
    }

    /// `path` once its checksum was found right, now or before; reads it only if it changed since.
    fn verified(&self, file: &File, path: PathBuf, progress: Option<&Progress>) -> Option<PathBuf> {
        let meta = expected(file, &path)?;
        let now = identity(file, &meta);
        if self.known_corrupt(&path, &now) {
            return None;
        }
        let marker = beside(&path, ".verified");
        if std::fs::read_to_string(&marker).is_ok_and(|known| known == now) {
            return Some(path);
        }
        if let Some(progress) = progress {
            progress.verifying.store(true, Ordering::Relaxed);
        }
        if !has_checksum(&path, file.checksum(meta.len())?) {
            self.corrupt.lock().unwrap_or_else(|p| p.into_inner()).insert(path, now);
            return None;
        }
        if identity(file, &expected(file, &path)?) != now {
            return None;
        }
        note(&marker, &now);
        Some(path)
    }

    /// The installed file, checked.
    pub async fn installed(self: &Arc<Self>, file: File) -> Option<PathBuf> {
        let store = Arc::clone(self);
        tokio::task::spawn_blocking(move || store.verified(&file, store.place(&file), None)).await.ok().flatten()
    }

    /// The file of another app a linked model is.
    pub fn linked_from(&self, file: &File) -> Option<String> {
        let path = self.place(file);
        std::fs::read_link(&path).map(|target| target.to_string_lossy().into_owned()).or_else(|_| std::fs::read_to_string(beside(&path, ".source"))).ok()
    }

    /// Deletes the file; of a linked one only the link.
    pub fn remove(&self, file: &File) -> io::Result<()> {
        let path = self.place(file);
        remove(&path)?;
        [".verified", ".source", ".part"].iter().try_for_each(|ending| remove(&beside(&path, ending)))
    }

    /// Installs those of `files` found at `source`, a file or a folder, as links.
    pub async fn link(self: &Arc<Self>, files: Vec<File>, source: String) -> io::Result<Vec<&'static str>> {
        let store = Arc::clone(self);
        tokio::task::spawn_blocking(move || store.link_now(&files, &source)).await.map_err(io::Error::other)?
    }

    fn link_now(&self, files: &[File], source: &str) -> io::Result<Vec<&'static str>> {
        let literal = paths::expand_home(source);
        // A pasted path often has spaces around it; a name that really has them wins.
        let root = if literal.exists() { literal } else { paths::expand_home(source.trim()) };
        os::create_private_dir(&self.dir)?;
        let mut linked = HashSet::new();
        let mut names = Vec::new();
        for (path, size) in files_under(&std::path::absolute(root)?) {
            for file in files {
                let Some(sha256) = file.checksum(size) else { continue };
                let place = self.place(file);
                // The own folder must not be made to point at itself.
                let own = || std::fs::canonicalize(&path).ok().is_some_and(|path| std::fs::canonicalize(&place).is_ok_and(|place| place == path));
                if linked.contains(file.path) || own() || self.verified(file, place.clone(), None).is_some() {
                    continue;
                }
                let Some(before) = expected(file, &path).filter(|_| has_checksum(&path, sha256)) else { continue };
                // Made aside, so that one that fails leaves what is installed.
                let staged = beside(&place, &format!(".{}.part", uuid::Uuid::new_v4()));
                // Windows lets few accounts make a symbolic link; a hard link shares the bytes too.
                let hard = os::symlink(&path, &staged).is_err();
                if hard {
                    std::fs::hard_link(&path, &staged)?;
                }
                let now = identity(file, &before);
                if expected(file, &staged).is_none_or(|meta| identity(file, &meta) != now) {
                    remove(&staged)?;
                    continue;
                }
                std::fs::rename(&staged, &place)?;
                let origin = beside(&place, ".source");
                if hard {
                    note(&origin, &path.to_string_lossy());
                } else {
                    remove(&origin)?;
                }
                note(&beside(&place, ".verified"), &now);
                linked.insert(file.path);
                names.push(file.path);
            }
        }
        Ok(names)
    }

    /// Installs the file: a copy that is on this computer already, else from Hugging Face. What an
    /// earlier try received is kept and not fetched again.
    pub async fn download(self: &Arc<Self>, file: File, progress: &Arc<Progress>) -> Result<PathBuf, Failure> {
        os::create_private_dir(&self.dir)?;
        let (store, seen) = (Arc::clone(self), Arc::clone(progress));
        let found = tokio::task::spawn_blocking(move || {
            let place = store.place(&file);
            store.verified(&file, place.clone(), Some(&seen)).or_else(|| {
                let linked = known_copies(&file).iter().filter(|copy| copy.is_file()).any(|copy| store.link_now(&[file], &copy.to_string_lossy()).is_ok_and(|linked| !linked.is_empty()));
                linked.then_some(place)
            })
        });
        if let Some(path) = found.await.map_err(io::Error::other)? {
            return Ok(path);
        }
        progress.verifying.store(false, Ordering::Relaxed);
        let fetched = self.fetch(&file, progress).await;
        if matches!(fetched, Err(Failure::Unexpected | Failure::Corrupt)) {
            let _ = remove(&beside(&self.place(&file), ".part"));
        }
        fetched
    }

    async fn fetch(self: &Arc<Self>, file: &File, progress: &Arc<Progress>) -> Result<PathBuf, Failure> {
        let place = self.place(file);
        let partial = beside(&place, ".part");
        let client = reqwest::Client::builder().connect_timeout(SILENCE).read_timeout(SILENCE).build().map_err(io::Error::other)?;
        let mut failures = 0;
        loop {
            let offset = size(&partial);
            if offset == file.size {
                break;
            }
            if offset > file.size {
                remove(&partial)?;
                continue;
            }
            let outcome = self.receive(&client, file, &partial, offset, progress).await;
            if matches!(outcome, Err(Failure::Status(_) | Failure::Unexpected | Failure::Corrupt)) {
                return outcome.map(|()| place);
            }
            // Only tries that bring nothing count.
            failures = if size(&partial) > offset { 0 } else { failures + 1 };
            if failures == ATTEMPTS {
                outcome?;
                return Err(Failure::Interrupted);
            }
        }
        progress.verifying.store(true, Ordering::Relaxed);
        let (checked, sha256) = (partial.clone(), file.sha256);
        if !tokio::task::spawn_blocking(move || has_checksum(&checked, sha256)).await.map_err(io::Error::other)? {
            return Err(Failure::Corrupt);
        }
        std::fs::rename(&partial, &place)?;
        remove(&beside(&place, ".source"))?;
        note(&beside(&place, ".verified"), &identity(file, &std::fs::metadata(&place)?));
        Ok(place)
    }

    /// Adds to `partial`, which has `offset` bytes, until the connection ends.
    async fn receive(&self, client: &reqwest::Client, file: &File, partial: &Path, offset: u64, progress: &Progress) -> Result<(), Failure> {
        static WHOLE_REST: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^bytes (\d+)-(\d+)/(\d+)$").expect("a fixed pattern"));
        let address = match &self.mirror {
            Some(mirror) => format!("{}/{}", mirror.trim_end_matches('/'), file.address().trim_start_matches("https://")),
            None => file.address(),
        };
        let mut request = client.get(address);
        if offset > 0 {
            request = request.header(RANGE, format!("bytes={offset}-"));
        }
        let mut response = request.send().await.map_err(|_| Failure::Unreachable)?;
        let resumed = offset > 0 && response.status() == StatusCode::PARTIAL_CONTENT;
        if !resumed && response.status() != StatusCode::OK {
            return Err(Failure::Status(response.status().as_u16()));
        }
        if resumed {
            let range = response.headers().get(CONTENT_RANGE).and_then(|range| range.to_str().ok()).and_then(|range| WHOLE_REST.captures(range));
            let number = |index: usize| range.as_ref().and_then(|range| range[index].parse::<u64>().ok());
            if (number(1), number(2), number(3)) != (Some(offset), Some(file.size - 1), Some(file.size)) {
                return Err(Failure::Unexpected);
            }
        }
        let mut received = if resumed { offset } else { 0 };
        if response.content_length().is_some_and(|length| length != file.size - received) {
            return Err(Failure::Unexpected);
        }
        progress.downloaded.store(received, Ordering::Relaxed);
        let mut options = std::fs::OpenOptions::new();
        options.create(true).append(resumed).write(true).truncate(!resumed);
        let mut to = os::private(&mut options).open(partial)?;
        while let Some(chunk) = response.chunk().await.map_err(|_| Failure::Interrupted)? {
            received += chunk.len() as u64;
            if received > file.size {
                return Err(Failure::Unexpected);
            }
            to.write_all(&chunk)?;
            progress.downloaded.store(received, Ordering::Relaxed);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use axum::extract::State;
    use axum::http::HeaderMap;
    use axum::response::{IntoResponse, Response};

    use super::*;

    const TEXT: &[u8] = b"a model of a few bytes";

    fn file() -> File {
        let hash: String = digest::digest(&digest::SHA256, TEXT).as_ref().iter().map(|byte| format!("{byte:02x}")).collect();
        File { repository: "someone/model", revision: "abc", path: "models/small.gguf", size: TEXT.len() as u64, sha256: hash.leak(), superseded: &[], url: None, local: None }
    }

    type Asked = Arc<Mutex<Vec<String>>>;

    /// Serves `answers` in turn, the last one for good: a status and the bytes sent, `rest` of the file from there.
    async fn server(answers: &'static [(u16, &'static [u8])]) -> (String, Asked) {
        let asked = Asked::default();
        let answer = move |State(asked): State<Asked>, uri: axum::http::Uri, headers: HeaderMap| async move {
            let range = headers.get(RANGE).map(|range| range.to_str().unwrap().to_owned());
            let turn = {
                let mut asked = asked.lock().unwrap();
                asked.push(format!("{} {}", uri.path(), range.as_deref().unwrap_or("-")));
                asked.len() - 1
            };
            let (status, body) = answers[turn.min(answers.len() - 1)];
            let mut response: Response = (StatusCode::from_u16(status).unwrap(), body).into_response();
            if status == 206 {
                let from = range.unwrap().trim_start_matches("bytes=").trim_end_matches('-').to_owned();
                response.headers_mut().insert(CONTENT_RANGE, format!("bytes {from}-{}/{}", TEXT.len() - 1, TEXT.len()).parse().unwrap());
            }
            response
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let app = axum::Router::new().fallback(answer).with_state(Arc::clone(&asked));
        tokio::spawn(async move { axum::serve(listener, app).await });
        (address, asked)
    }

    fn store(dir: &Path, mirror: &str) -> Arc<Store> {
        Arc::new(Store::open(dir, Some(mirror.to_owned())))
    }

    #[tokio::test]
    async fn a_download_is_taken_up_where_it_stopped_and_checked() {
        let dir = tempfile::tempdir().unwrap();
        let (mirror, asked) = server(&[(206, b"of a few bytes")]).await;
        let store = store(dir.path(), &mirror);
        std::fs::create_dir_all(&store.dir).unwrap();
        std::fs::write(store.dir.join("small.gguf.part"), b"a model ").unwrap();
        let path = store.download(file(), &Arc::default()).await.unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), TEXT);
        assert_eq!(*asked.lock().unwrap(), ["/huggingface.co/someone/model/resolve/abc/models/small.gguf bytes=8-"]);
        assert!(store.is_ready(&file()) && store.linked_from(&file()).is_none());
        // Installed already, so nothing is fetched.
        store.download(file(), &Arc::default()).await.unwrap();
        assert_eq!(asked.lock().unwrap().len(), 1);
        store.remove(&file()).unwrap();
        assert_eq!(std::fs::read_dir(&store.dir).unwrap().count(), 0);
    }

    #[tokio::test]
    async fn wrong_answers_leave_no_model() {
        let dir = tempfile::tempdir().unwrap();
        let (mirror, _) = server(&[(200, b"a model of a few bytez"), (200, b"too short"), (404, b"gone")]).await;
        let store = store(dir.path(), &mirror);
        assert!(matches!(store.download(file(), &Arc::default()).await, Err(Failure::Corrupt)));
        assert!(matches!(store.download(file(), &Arc::default()).await, Err(Failure::Unexpected)));
        assert_eq!(std::fs::read_dir(&store.dir).unwrap().count(), 0);
        // What was received before stays for the next try.
        std::fs::write(store.dir.join("small.gguf.part"), b"a model ").unwrap();
        assert!(matches!(store.download(file(), &Arc::default()).await, Err(Failure::Status(404))));
        assert_eq!(size(&store.dir.join("small.gguf.part")), 8);
        let nobody = Arc::new(Store::open(dir.path(), Some("http://127.0.0.1:9".into())));
        assert!(matches!(nobody.download(file(), &Arc::default()).await, Err(Failure::Unreachable)));
    }

    #[tokio::test]
    async fn a_file_that_was_changed_no_longer_counts() {
        let dir = tempfile::tempdir().unwrap();
        let store = store(dir.path(), "http://127.0.0.1:9");
        std::fs::create_dir_all(&store.dir).unwrap();
        std::fs::write(store.dir.join("small.gguf"), TEXT).unwrap();
        assert!(store.installed(file()).await.is_some());
        std::fs::remove_file(store.dir.join("small.gguf")).unwrap();
        std::fs::write(store.dir.join("small.gguf"), b"A MODEL OF A FEW BYTES").unwrap();
        let later = std::time::SystemTime::now() + Duration::from_secs(5);
        std::fs::File::options().write(true).open(store.dir.join("small.gguf")).unwrap().set_modified(later).unwrap();
        // Its size is right, so only reading it tells.
        assert!(store.is_ready(&file()));
        assert!(store.installed(file()).await.is_none());
        assert!(!store.is_ready(&file()));
    }

    #[tokio::test]
    async fn files_of_another_app_are_linked() {
        let dir = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let theirs = other.path().join("deep/er/renamed.bin");
        std::fs::create_dir_all(theirs.parent().unwrap()).unwrap();
        std::fs::write(&theirs, TEXT).unwrap();
        std::fs::write(other.path().join("same-size.bin"), b"A MODEL OF A FEW BYTES").unwrap();
        let store = store(dir.path(), "http://127.0.0.1:9");
        let source = format!(" {} ", other.path().display());
        assert_eq!(store.link(vec![file()], source.clone()).await.unwrap(), ["models/small.gguf"]);
        assert!(store.linked_from(&file()).unwrap().ends_with("renamed.bin"));
        assert!(store.installed(file()).await.is_some());
        // It is there already, here and in the folder of the models itself.
        assert!(store.link(vec![file()], source).await.unwrap().is_empty());
        assert!(store.link(vec![file()], store.dir.to_string_lossy().into_owned()).await.unwrap().is_empty());
        store.remove(&file()).unwrap();
        assert!(theirs.exists() && !store.is_ready(&file()));
    }
}
