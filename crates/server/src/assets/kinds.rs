//! What a file is, by its extension: which ones the UI can show and the type they are
//! served as.

use std::path::Path;

const IMAGES: &[(&str, &str)] = &[
    ("apng", "image/apng"),
    ("avif", "image/avif"),
    ("bmp", "image/bmp"),
    ("heic", "image/heic"),
    ("heif", "image/heif"),
    ("gif", "image/gif"),
    ("ico", "image/x-icon"),
    ("jfif", "image/jpeg"),
    ("jpeg", "image/jpeg"),
    ("jpg", "image/jpeg"),
    ("png", "image/png"),
    ("svg", "image/svg+xml"),
    ("tif", "image/tiff"),
    ("tiff", "image/tiff"),
    ("webp", "image/webp"),
];
const VIDEOS: &[(&str, &str)] = &[
    ("avi", "video/x-msvideo"),
    ("m2t", "video/mp2t"),
    ("m2ts", "video/mp2t"),
    ("m4v", "video/mp4"),
    ("mkv", "video/x-matroska"),
    ("mov", "video/quicktime"),
    ("mp4", "video/mp4"),
    ("ogv", "video/ogg"),
    ("webm", "video/webm"),
];
const AUDIO: &[(&str, &str)] = &[
    ("mp3", "audio/mpeg"),
    ("wav", "audio/wav"),
    ("ogg", "audio/ogg"),
    ("oga", "audio/ogg"),
    ("flac", "audio/flac"),
    ("aac", "audio/aac"),
    ("m4a", "audio/mp4"),
    ("opus", "audio/ogg"),
    ("aiff", "audio/aiff"),
    ("webm-audio", "audio/webm"),
    ("weba", "audio/webm"),
];
/// Pages, fonts, archives, databases and office files, which the right panel opens.
const DOCUMENTS: &[(&str, &str)] = &[
    ("htm", "text/html"),
    ("html", "text/html"),
    ("pdf", "application/pdf"),
    ("ttf", "font/ttf"),
    ("otf", "font/otf"),
    ("woff", "font/woff"),
    ("woff2", "font/woff2"),
    ("zip", "application/zip"),
    ("jar", "application/java-archive"),
    ("tar", "application/x-tar"),
    ("gz", "application/gzip"),
    ("tgz", "application/gzip"),
    ("dmg", "application/x-apple-diskimage"),
    ("sqlite", "application/vnd.sqlite3"),
    ("sqlite3", "application/vnd.sqlite3"),
    ("db", "application/vnd.sqlite3"),
    ("docx", "application/vnd.openxmlformats-officedocument.wordprocessingml.document"),
    ("xlsx", "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"),
    ("pptx", "application/vnd.openxmlformats-officedocument.presentationml.presentation"),
    ("odt", "application/vnd.oasis.opendocument.text"),
    ("ods", "application/vnd.oasis.opendocument.spreadsheet"),
    ("odp", "application/vnd.oasis.opendocument.presentation"),
    ("rtf", "application/rtf"),
    ("epub", "application/epub+zip"),
    ("ipynb", "application/x-ipynb+json"),
];
/// What a page may load from its folder.
const PAGE_FILES: &[&str] = &[
    "htm", "html", "pdf", "avif", "gif", "ico", "jpeg", "jpg", "png", "svg", "webp", "m4v", "mp4", "ogv", "webm", "aac", "flac", "m4a", "mp3", "oga", "ogg", "opus",
    "wav", "css", "js", "mjs", "otf", "ttf", "woff", "woff2",
];

fn find(table: &[(&str, &'static str)], extension: &str) -> Option<&'static str> {
    table.iter().find(|(known, _)| *known == extension).map(|(_, mime)| *mime)
}

/// The extension in lower case, without its dot; empty when there is none.
pub fn extension(path: &Path) -> String {
    path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

/// The type a file the UI can show is served as; None for the rest.
pub fn preview_type(extension: &str) -> Option<&'static str> {
    [IMAGES, VIDEOS, AUDIO, DOCUMENTS].iter().find_map(|table| find(table, extension))
}

pub fn is_audio_or_video(path: &Path) -> bool {
    let extension = extension(path);
    find(VIDEOS, &extension).or_else(|| find(AUDIO, &extension)).is_some()
}

/// Whether the right panel opens the file from a URL (audio and video go another way).
pub fn is_preview_entry(path: &Path) -> bool {
    let extension = extension(path);
    find(IMAGES, &extension).or_else(|| find(DOCUMENTS, &extension)).is_some()
}

pub fn is_project_icon(path: &Path) -> bool {
    let extension = extension(path);
    extension == "icns" || find(IMAGES, &extension).is_some()
}

pub fn is_html(path: &Path) -> bool {
    matches!(extension(path).as_str(), "htm" | "html")
}

/// Whether an open page may load `relative`: a known kind of file, nothing hidden on the way.
pub fn is_page_file(relative: &Path) -> bool {
    let hidden = relative.components().any(|part| part.as_os_str().to_string_lossy().starts_with('.'));
    !hidden && PAGE_FILES.contains(&extension(relative).as_str())
}

/// Types that say nothing about the file. `video/mp2t` is what macOS calls TypeScript.
pub fn is_generic(mime: &str) -> bool {
    matches!(mime, "" | "application/octet-stream" | "binary/octet-stream" | "application/unknown" | "video/mp2t" | "video/vnd.dlna.mpeg-tts")
}

/// `image/png; charset=x` as `image/png`.
pub fn bare(mime: &str) -> String {
    mime.split(';').next().unwrap_or_default().trim().to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_loads_its_files_but_nothing_hidden() {
        assert!(is_page_file(Path::new("css/site.CSS")) && is_page_file(Path::new("index.html")));
        for refused in [".env", "a/.git/logo.png", "../logo.png", "notes.txt", ".hidden/x.js"] {
            assert!(!is_page_file(Path::new(refused)), "{refused}");
        }
    }

    #[test]
    fn kinds_follow_the_extension() {
        assert_eq!(preview_type("webm"), Some("video/webm"));
        assert_eq!((preview_type("ts"), preview_type("")), (None, None));
        assert!(is_preview_entry(Path::new("a.PDF")) && !is_preview_entry(Path::new("a.mp4")));
        assert!(is_project_icon(Path::new("App.icns")) && !is_project_icon(Path::new("a.html")));
    }
}
