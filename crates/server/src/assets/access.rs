//! Which file on disk a request may read: links are followed first, then the real file must be
//! where the URL allows, and never one of the server's own.

use std::fs::{File, Metadata, OpenOptions};
use std::io::{self, ErrorKind, Read};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use super::{image, kinds};
use crate::paths::resolve;

/// A missing file is None; a folder or link on the way that is no folder names no file either.
fn missing_is_none<T>(result: io::Result<T>) -> io::Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => Ok(None),
        Err(error) => Err(error),
    }
}

/// The server's state files (database, settings, port) lie directly in its folder; what threads
/// own lies in folders below it.
fn is_internal(file: &Path, data_dir: &Path) -> bool {
    let data = data_dir.canonicalize().unwrap_or_else(|_| data_dir.to_path_buf());
    file.parent() == Some(&data) || file.starts_with("/dev/fd")
}

/// The real path of the file `path` leads to. None when there is none to serve.
pub fn real_file(path: &Path, data_dir: &Path) -> io::Result<Option<PathBuf>> {
    let Some(real) = missing_is_none(path.canonicalize())? else { return Ok(None) };
    let is_file = missing_is_none(std::fs::metadata(&real))?.is_some_and(|meta| meta.is_file());
    Ok((is_file && !is_internal(&real, data_dir)).then_some(real))
}

/// `relative` below `root`, by name only.
pub fn below(root: &Path, relative: &Path) -> Option<PathBuf> {
    if relative.is_absolute() {
        return None;
    }
    let path = resolve(root, relative);
    (path != root && path.starts_with(root)).then_some(path)
}

/// The real path of a file of the project `root`. None when it lies outside, links followed.
pub fn real_file_below(root: &Path, relative: &Path, data_dir: &Path) -> io::Result<Option<PathBuf>> {
    let Some(path) = below(root, relative) else { return Ok(None) };
    let (Some(real_root), Some(file)) = (missing_is_none(root.canonicalize())?, real_file(&path, data_dir)?) else { return Ok(None) };
    Ok(file.starts_with(real_root).then_some(file))
}

/// A file the open page `base`/… asked for. The page itself may be a link to elsewhere in the
/// project; what it loads stays in the page's folder, and nothing hidden is served.
pub fn page_file(root: &Path, base: &Path, asked: &Path, is_entry: bool, data_dir: &Path) -> io::Result<Option<PathBuf>> {
    let Some(file) = real_file_below(root, &base.join(asked), data_dir)? else { return Ok(None) };
    let real_root = root.canonicalize()?;
    let inside = match real_root.join(base).canonicalize().ok().and_then(|base| file.strip_prefix(base).ok()) {
        Some(inside) => inside,
        None if is_entry => file.strip_prefix(&real_root).unwrap_or(&file),
        None => return Ok(None),
    };
    Ok(kinds::is_page_file(inside).then(|| file.clone()))
}

/// The file at the real path `path`, opened without following a link put there since, and
/// without waiting on a pipe. `identity` is the device and inode it must still have.
pub fn open(path: &Path, identity: Option<(u64, u64)>) -> io::Result<Option<(File, Metadata)>> {
    let Some(before) = missing_is_none(path.symlink_metadata())? else { return Ok(None) };
    if !before.is_file() {
        return Ok(None);
    }
    let file = OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path)?;
    let meta = file.metadata()?;
    let same = meta.is_file() && identity.is_none_or(|identity| identity == (meta.dev(), meta.ino())) && path.canonicalize()? == path;
    Ok(same.then_some((file, meta)))
}

/// Moves whenever the file is edited or replaced.
pub fn revision(meta: &Metadata) -> String {
    format!("{}:{}:{}:{}.{:09}:{}.{:09}", meta.dev(), meta.ino(), meta.size(), meta.mtime(), meta.mtime_nsec(), meta.ctime(), meta.ctime_nsec())
}

/// The size of a PNG, JPEG, GIF or WebP file; None for the rest.
pub fn image_size(path: &Path, file: &File) -> Option<(u32, u32)> {
    if !matches!(kinds::extension(path).as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp") {
        return None;
    }
    let mut head = Vec::new();
    file.take(image::HEADER_BYTES as u64).read_to_end(&mut head).ok()?;
    image::size(&head)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::symlink;

    #[test]
    fn a_page_stays_in_its_folder_and_a_project_in_its_root() {
        let dir = tempfile::tempdir().unwrap();
        let top = dir.path().canonicalize().unwrap();
        let (root, data) = (top.join("app"), top.join("data"));
        fs::create_dir_all(root.join("site/css")).unwrap();
        fs::create_dir_all(&data).unwrap();
        for file in ["app/site/index.html", "app/site/css/a.css", "app/top.js", "outside.css", "data/zerux.sqlite"] {
            fs::write(top.join(file), "x").unwrap();
        }
        symlink(top.join("outside.css"), root.join("site/link.css")).unwrap();
        symlink(data.join("zerux.sqlite"), root.join("db.sqlite")).unwrap();

        let page = |asked: &str| page_file(&root, Path::new("site"), Path::new(asked), asked == "index.html", &data).unwrap().is_some();
        assert!(page("index.html") && page("css/a.css"));
        assert!(!page("../top.js") && !page("link.css") && !page("css/none.css"));
        let project = |asked: &str| real_file_below(&root, Path::new(asked), &data).unwrap().is_some();
        assert!(project("top.js") && !project("../outside.css") && !project("site/link.css") && !project("site"));
        assert!(real_file(&root.join("site/link.css"), &data).unwrap().is_some());
        assert!(real_file(&root.join("db.sqlite"), &data).unwrap().is_none());
    }
}
