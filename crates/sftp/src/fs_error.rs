//! Node `fs` error messages (`ENOENT: no such file or directory, stat '/x'`).

pub fn node_fs_error(error: &std::io::Error, syscall: &str, path: &str) -> String {
    let (code, description) = match error.kind() {
        std::io::ErrorKind::NotFound => ("ENOENT", "no such file or directory"),
        std::io::ErrorKind::PermissionDenied => ("EACCES", "permission denied"),
        std::io::ErrorKind::NotADirectory => ("ENOTDIR", "not a directory"),
        std::io::ErrorKind::IsADirectory => ("EISDIR", "illegal operation on a directory"),
        std::io::ErrorKind::AlreadyExists => ("EEXIST", "file already exists"),
        std::io::ErrorKind::StorageFull => ("ENOSPC", "no space left on device"),
        std::io::ErrorKind::ReadOnlyFilesystem => ("EROFS", "read-only file system"),
        _ => return format!("{error}, {syscall} '{path}'"),
    };
    format!("{code}: {description}, {syscall} '{path}'")
}
