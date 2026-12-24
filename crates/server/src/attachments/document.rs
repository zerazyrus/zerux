//! The text of a Word, OpenDocument or RTF file, which agents cannot read as it is. Made once,
//! when a message with the document reaches an agent: on macOS by its own `textutil`, elsewhere
//! from the XML inside the newer formats.

use std::path::{Path, PathBuf};

use super::store::text_path;
use crate::assets::kinds;

pub fn text_of(path: &Path) -> Option<PathBuf> {
    let extension = kinds::extension(path);
    if !matches!(extension.as_str(), "docx" | "doc" | "odt" | "rtf") {
        return None;
    }
    let text = text_path(path);
    (text.is_file() || convert(path, &extension, &text)).then_some(text)
}

#[cfg(target_os = "macos")]
fn convert(path: &Path, _: &str, text: &Path) -> bool {
    use std::process::{Command, Stdio};
    let made = Command::new("/usr/bin/textutil").args(["-convert", "txt", "-output"]).args([text, path]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
    made.is_ok_and(|status| status.success()) && text.is_file()
}

#[cfg(not(target_os = "macos"))]
fn convert(path: &Path, extension: &str, text: &Path) -> bool {
    use std::io::Read;
    /// A document whose text unpacks to more than this is left alone.
    const MAX_XML: u64 = 64 * 1024 * 1024;
    let part = match extension {
        "docx" => "word/document.xml",
        "odt" => "content.xml",
        _ => return false,
    };
    let read = || {
        let mut archive = zip::ZipArchive::new(std::fs::File::open(path).ok()?).ok()?;
        let mut xml = String::new();
        archive.by_name(part).ok()?.take(MAX_XML).read_to_string(&mut xml).ok()?;
        Some(plain(&xml))
    };
    read().is_some_and(|plain| crate::paths::write_atomically(text, plain.as_bytes()).is_ok())
}

/// The text between the tags, with a line for each paragraph.
#[cfg(any(test, not(target_os = "macos")))]
fn plain(xml: &str) -> String {
    let mut text = String::new();
    let mut rest = xml.split_once("<w:body").or_else(|| xml.split_once("<office:body")).map_or(xml, |(_, body)| body.split_once('>').map_or("", |(_, body)| body));
    while let Some((before, after)) = rest.split_once('<') {
        text.push_str(before);
        let (tag, after) = after.split_once('>').unwrap_or((after, ""));
        match tag.split([' ', '/']).find(|name| !name.is_empty()).unwrap_or_default() {
            "w:tab" if !tag.starts_with('/') => text.push('\t'),
            "text:tab" => text.push('\t'),
            "text:s" => text.push(' '),
            "w:br" | "w:cr" | "text:line-break" => text.push('\n'),
            "w:p" | "text:p" | "text:h" if tag.starts_with('/') || tag.ends_with('/') => text.push('\n'),
            _ => {}
        }
        rest = after;
    }
    text.push_str(rest);
    text.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&").trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paragraphs_become_lines() {
        let word = r#"<w:document><w:body><w:p w:id="1"><w:r><w:t>a &amp; b</w:t><w:tab/><w:t xml:space="preserve">c </w:t></w:r></w:p><w:p/><w:p><w:t>&amp;lt;</w:t></w:p></w:body></w:document>"#;
        assert_eq!(plain(word), "a & b\tc \n\n&lt;");
        assert_eq!(plain("<x><office:body><text:h>T</text:h><text:p>a<text:line-break/>b</text:p></office:body></x>"), "T\na\nb");
    }
}
