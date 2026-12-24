//! Finds a project's icon: the one the user chose, the one its `zerux.json` names, the usual places,
//! then what its pages declare with `rel="icon"`.

use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use percent_encoding::percent_decode_str;
use regex::Regex;
use serde_json::Value;

use super::access::below;

const SCAN_BYTES: u64 = 128 * 1024;
const PLACES: &[&str] = &[
    "favicon.svg",
    "favicon.ico",
    "favicon.png",
    "public/favicon.svg",
    "public/favicon.ico",
    "public/favicon.png",
    "web/public/favicon.svg",
    "web/public/favicon.ico",
    "web/public/favicon.png",
    "app/favicon.ico",
    "app/favicon.png",
    "app/icon.svg",
    "app/icon.png",
    "app/icon.ico",
    "src/favicon.ico",
    "src/favicon.svg",
    "src/app/favicon.ico",
    "src/app/icon.svg",
    "src/app/icon.png",
    "assets/icon.svg",
    "assets/icon.png",
    "assets/logo.svg",
    "assets/logo.png",
    ".idea/icon.svg",
    "Resources/AppIcon.icns",
    "AppIcon.icns",
];
/// Defaults of frameworks, which rank below what the project declares.
const LAST_PLACES: &[&str] = &["web/favicon.png", "static/favicon.svg", "static/favicon.ico", "static/favicon.png", "src/lib/assets/favicon.svg"];
const SOURCES: &[&str] = &[
    "index.html",
    "public/index.html",
    "app/routes/__root.tsx",
    "src/routes/__root.tsx",
    "app/root.tsx",
    "src/root.tsx",
    "src/index.html",
    "web/index.html",
];

static LINK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?is)<link\b((?:[^<>"']|"[^"]*"|'[^']*')*)>"#).expect("a valid pattern"));
static ATTRIBUTE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?s)([^\s"'<>/=]+)(?:\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+)))?"#).expect("a valid pattern"));
/// `{ rel: "icon", href: "/x.svg" }`, as routes of React frameworks declare it.
static OBJECT_REL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?i)(?:^|[\s,{])["']?rel["']?\s*:\s*["'](?:[^"']*\s)?icon[\s"']"#).expect("a valid pattern"));
static OBJECT_HREF: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?i)(?:^|[\s,{])["']?href["']?\s*:\s*(?:"([^"?#]+)|'([^'?#]+))"#).expect("a valid pattern"));

/// The project's icon file; None when it has none.
pub fn find(root: &Path, chosen: Option<&str>) -> Option<PathBuf> {
    let existing = |relative: &str| below(root, Path::new(relative)).filter(|path| path.is_file());
    let chosen = chosen.and_then(|path| if Path::new(path).is_absolute() { Some(PathBuf::from(path)).filter(|p| p.is_file()) } else { existing(path) });
    chosen
        .or_else(|| existing(&project_file_icon(root)?))
        .or_else(|| PLACES.iter().find_map(|place| existing(place)))
        .or_else(|| SOURCES.iter().find_map(|source| declared(root, source).iter().find_map(|path| existing(path))))
        .or_else(|| LAST_PLACES.iter().find_map(|place| existing(place)))
}

fn project_file_icon(root: &Path) -> Option<String> {
    let file: Value = serde_json::from_slice(&std::fs::read(root.join("zerux.json")).ok()?).ok()?;
    file["iconPath"].as_str().map(str::to_owned)
}

/// The files the icons `source` declares may be, in order.
fn declared(root: &Path, source: &str) -> Vec<String> {
    let mut bytes = Vec::new();
    if File::open(root.join(source)).and_then(|file| file.take(SCAN_BYTES).read_to_end(&mut bytes)).is_err() {
        return Vec::new();
    }
    let hrefs = icon_hrefs(&String::from_utf8_lossy(&bytes), source.ends_with(".html"));
    hrefs.iter().flat_map(|href| href_files(href, source)).collect()
}

fn href_files(href: &str, source: &str) -> Vec<String> {
    let href = href.trim();
    let has_scheme = href.split_once(':').is_some_and(|(scheme, _)| !scheme.is_empty() && scheme.chars().all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c)));
    // `data:`, `https:` and `//host` icons name no file of the project.
    if has_scheme || href.starts_with("//") {
        return Vec::new();
    }
    let bare = href.strip_prefix('/').unwrap_or(href);
    let clean = percent_decode_str(bare).decode_utf8().map(|text| text.into_owned()).unwrap_or_else(|_| bare.to_owned());
    if clean.is_empty() || clean.contains('\0') {
        return Vec::new();
    }
    let mut files = vec![format!("public/{clean}"), clean.clone()];
    // A page in a folder is that folder's own site: `/x` is served from its `public/`.
    if let Some((folder, _)) = source.rsplit_once('/').filter(|_| source.ends_with(".html")) {
        files.push(if href.starts_with('/') { format!("{folder}/public/{clean}") } else { format!("{folder}/{clean}") });
    }
    files
}

fn icon_hrefs(text: &str, html: bool) -> Vec<String> {
    let source = if html { without_html_comments(text) } else { without_js_comments(text) };
    let mut hrefs = Vec::new();
    for link in LINK.captures_iter(&source) {
        let (mut rel, mut href) = (None, None);
        for attribute in ATTRIBUTE.captures_iter(&link[1]) {
            let quoted = attribute.get(2).or_else(|| attribute.get(3));
            // An unquoted `{…}` is an expression, not a path.
            let value = quoted.or_else(|| attribute.get(4).filter(|value| !value.as_str().starts_with('{'))).map(|value| decode_entities(value.as_str()));
            match attribute[1].to_lowercase().as_str() {
                "rel" if rel.is_none() => rel = value,
                "href" if href.is_none() => href = value,
                _ => {}
            }
        }
        let is_icon = rel.is_some_and(|rel| rel.split_whitespace().any(|word| word.eq_ignore_ascii_case("icon")));
        let path = href.map(|href| href.split(['?', '#']).next().unwrap_or_default().to_owned());
        hrefs.extend(path.filter(|path| is_icon && !path.is_empty()));
    }
    for object in source.split('}').filter(|object| OBJECT_REL.is_match(object)) {
        let href = OBJECT_HREF.captures(object).and_then(|found| found.get(1).or_else(|| found.get(2)).map(|href| href.as_str().to_owned()));
        hrefs.extend(href);
    }
    hrefs
}

fn without_html_comments(text: &str) -> String {
    let mut kept = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((before, comment)) = rest.split_once("<!--") {
        kept.push_str(before);
        rest = comment.split_once("-->").map_or("", |(_, after)| after);
    }
    kept + rest
}

/// Drops `//` and `/* */` outside quoted text. A quote ends at its line's end, so an apostrophe
/// in the page's text hides at most that line.
fn without_js_comments(text: &str) -> String {
    let mut kept = String::with_capacity(text.len());
    let mut quote = None;
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        let mut taken = c.len_utf8();
        if let Some(open) = quote {
            if c == '\\' {
                taken += rest[1..].chars().next().map_or(0, char::len_utf8);
            } else if c == open || (c == '\n' && open != '`') {
                quote = None;
            }
        } else if rest.starts_with("//") {
            rest = rest.find('\n').map_or("", |end| &rest[end..]);
            continue;
        } else if rest.starts_with("/*") {
            kept.push(' ');
            rest = rest.find("*/").map_or("", |end| &rest[end + 2..]);
            continue;
        } else if matches!(c, '"' | '\'' | '`') {
            quote = Some(c);
        }
        kept.push_str(&rest[..taken]);
        rest = &rest[taken..];
    }
    kept
}

/// The entities a path may hold: the named ones of XML and numbers.
fn decode_entities(value: &str) -> String {
    static ENTITY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)&(?:(amp|quot|apos|lt|gt)|#(\d{1,7})|#x([a-f\d]{1,6}));").expect("a valid pattern"));
    let decoded = ENTITY.replace_all(value, |found: &regex::Captures| {
        let number = |index: usize, radix| found.get(index).and_then(|digits| u32::from_str_radix(digits.as_str(), radix).ok());
        let code = number(2, 10).or_else(|| number(3, 16)).map(|code| char::from_u32(code).unwrap_or('\u{fffd}'));
        let named = || match found[1].to_lowercase().as_str() {
            "amp" => '&',
            "quot" => '"',
            "apos" => '\'',
            "lt" => '<',
            _ => '>',
        };
        code.unwrap_or_else(named).to_string()
    });
    decoded.into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icons_are_read_from_pages_and_routes() {
        let page = r#"<!-- <link rel="icon" href="/old.svg"> --><link rel=stylesheet href=a.css>
            <link href='/a&amp;b.svg?v=1' rel="shortcut ICON"><link rel="apple-touch-icon" href="/t.png">"#;
        assert_eq!(icon_hrefs(page, true), ["/a&b.svg"]);
        let route = r#"// { rel: "icon", href: "/old.svg" }
            links: () => [{ rel: "stylesheet", href: css }, { rel: "icon", type: "x", href: "/new.svg" }], /* <link rel="icon" href="/x"> */
            <link rel="icon" href={logo} /> <link rel="icon" href="https://x.test/i.png" />"#;
        assert_eq!(icon_hrefs(route, false), ["https://x.test/i.png", "/new.svg"]);
    }

    #[test]
    fn an_href_names_files_of_the_project_only() {
        assert_eq!(href_files("/img/a%20b.svg", "web/index.html"), ["public/img/a b.svg", "img/a b.svg", "web/public/img/a b.svg"]);
        assert_eq!(href_files("./x.png", "index.html"), ["public/./x.png", "./x.png"]);
        assert!(href_files("https://x.test/a.png", "index.html").is_empty() && href_files("//x.test/a.png", "index.html").is_empty());
        assert!(href_files("data:image/png;base64,AA", "index.html").is_empty());
    }

    #[test]
    fn the_chosen_icon_wins_over_the_usual_places() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        assert_eq!(find(root, None), None);
        for file in ["favicon.ico", "logo.svg", "brand.png"] {
            std::fs::write(root.join(file), "x").unwrap();
        }
        std::fs::write(root.join("index.html"), r#"<link rel="icon" href="logo.svg">"#).unwrap();
        assert_eq!(find(root, None), Some(root.join("favicon.ico")));
        std::fs::remove_file(root.join("favicon.ico")).unwrap();
        assert_eq!(find(root, None), Some(root.join("logo.svg")));
        std::fs::write(root.join("zerux.json"), r#"{ "iconPath": "brand.png" }"#).unwrap();
        assert_eq!(find(root, None), Some(root.join("brand.png")));
        assert_eq!(find(root, Some("logo.svg")), Some(root.join("logo.svg")));
        assert_eq!(find(root, Some("../x.svg")), Some(root.join("brand.png")));
    }
}
