//! The text of a Word, OpenDocument or RTF file, which agents cannot read as it is. Made once
//! by macOS's own `textutil`, when a message with the document reaches an agent.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use super::store::text_path;
use crate::assets::kinds;

pub fn text_of(path: &Path) -> Option<PathBuf> {
    if !cfg!(target_os = "macos") || !matches!(kinds::extension(path).as_str(), "docx" | "doc" | "odt" | "rtf") {
        return None;
    }
    let text = text_path(path);
    if text.is_file() {
        return Some(text);
    }
    let made = Command::new("/usr/bin/textutil").args(["-convert", "txt", "-output"]).args([&text, path]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
    (made.is_ok_and(|status| status.success()) && text.is_file()).then_some(text)
}
