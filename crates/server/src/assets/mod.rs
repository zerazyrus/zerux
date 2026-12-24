//! Files the browser loads by URL: images and files of a chat, project files in the right panel
//! and in replies, project icons, app icons. `assets.createUrl` checks what may be read and
//! signs it into a URL; the HTTP route checks the signature and the file again.

mod access;
mod app_icon;
mod favicon;
pub mod image;
pub mod kinds;
mod revisions;
pub mod serve;
pub mod signer;

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use zerux_protocol::Exit;

use crate::attachments::store as attachments;
use crate::paths::{self, expand_home, resolve};
use crate::threads::array;
use crate::{State, agent, workspace};
use revisions::Revisions;
use serve::{AppPage, Asset, FileAsset, url_part};
use signer::{Signer, hex, now_ms};

const TTL_MS: i64 = 60 * 60 * 1000;
/// URLs of icons and HTML attachments end on this grid, so asking again gives the same URL and
/// the browser's copy is used.
const BUCKET_MS: i64 = 30 * 60 * 1000;
const ICNS_MIN_WIDTH: u32 = 96;
/// The name in the URL of a project without an icon, which the UI knows.
const NO_FAVICON: &str = "project-favicon-missing";
const MAX_TOOL_IMAGES: usize = 8;
const MAX_TOOL_IMAGE_BASE64: usize = (10 * 1024 * 1024_usize).div_ceil(3) * 4;

pub struct Assets {
    pub signer: Signer,
    revisions: Revisions,
}

/// A URL about to be signed.
struct Grant {
    claims: Value,
    name: String,
    size: Option<(u32, u32)>,
    revision: Option<String>,
    source: Option<String>,
}

impl Grant {
    fn new(claims: Value, name: impl Into<String>) -> Grant {
        Grant { claims, name: name.into(), size: None, revision: None, source: None }
    }
}

/// Why no URL is given, as the contract's errors for the resource asked for.
struct Refusal<'a>(&'a Value);

impl Refusal<'_> {
    fn plain(&self, tag: &str) -> Value {
        json!({ "_tag": tag, "resource": self.0 })
    }

    fn cause(&self, tag: &str, cause: impl ToString) -> Value {
        json!({ "_tag": tag, "resource": self.0, "cause": cause.to_string() })
    }

    fn not_found(&self, path: &Path) -> Value {
        json!({ "_tag": "AssetWorkspaceAssetNotFoundError", "resource": self.0, "checkedPath": paths::text(path) })
    }

    fn inspection(&self, error: io::Error) -> Value {
        self.cause("AssetWorkspaceAssetInspectionError", error)
    }
}

pub async fn create_url(state: Arc<State>, payload: Value) -> Exit {
    let made = tokio::task::spawn_blocking(move || state.assets.create_url(&state, &payload["resource"])).await;
    match made {
        Ok(Ok(value)) => Exit::Success { value },
        Ok(Err(error)) => Exit::fail(error),
        Err(error) => Exit::die(format!("assets.createUrl failed: {error}")),
    }
}

fn base_name(path: &Path) -> String {
    path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default()
}

/// The image `index` of a tool's output, for the raster types a provider takes.
fn tool_image(state: &State, claims: &Value) -> Option<(String, Vec<u8>)> {
    let (projection, _) = state.projects.store.thread(claims["threadId"].as_str()?).ok()??;
    if !projection["thread"]["deletedAt"].is_null() {
        return None;
    }
    let item = array(&projection, "turnItems").iter().find(|item| item["id"] == claims["itemId"] && item["type"] == "dynamic_tool")?;
    let output = &item["output"];
    let blocks = output.as_array().or_else(|| output["content"].as_array()).map_or(std::slice::from_ref(output), Vec::as_slice);
    let image = |block: &Value| {
        let (mime, data) = match &block["source"] {
            Value::Object(source) if source.get("type").is_some_and(|kind| kind == "base64") => (block["source"]["media_type"].clone(), block["source"]["data"].clone()),
            Value::Object(_) => return None,
            _ => (block["mimeType"].clone(), block["data"].clone()),
        };
        let mime = mime.as_str().map(str::to_lowercase).filter(|mime| block["type"] == "image" && attachments::is_provider_image(mime))?;
        Some((mime, data.as_str().map(str::to_owned)))
    };
    let index = usize::try_from(claims["index"].as_u64()?).ok()?;
    let (mime, data) = blocks.iter().filter_map(image).take(MAX_TOOL_IMAGES).nth(index)?;
    let data = data.filter(|data| data.len() <= MAX_TOOL_IMAGE_BASE64)?;
    Some((mime, STANDARD.decode(data).ok()?))
}

impl Assets {
    pub fn new() -> Assets {
        Assets { signer: Signer::new(), revisions: Revisions::new() }
    }

    fn create_url(&self, state: &State, resource: &Value) -> Result<Value, Value> {
        let refuse = Refusal(resource);
        let text = |key: &str| resource[key].as_str().unwrap_or_default();
        let mut grant = match resource["_tag"].as_str().unwrap_or_default() {
            "media-file" => {
                let mut path = expand_home(text("path"));
                if !path.is_absolute() {
                    path = resolve(&self.thread_root(state, resource)?, &path);
                }
                self.single_file(state, resource, &path)?
            }
            "workspace-file" => {
                let root = self.thread_root(state, resource)?;
                self.project_file(state, resource, &root)?
            }
            "draft-workspace-file" => {
                let path = expand_home(text("path"));
                if path.is_absolute() {
                    self.single_file(state, resource, &path)?
                } else {
                    let root = self.root(state, resource, text("cwd"))?;
                    self.project_file(state, resource, &root)?
                }
            }
            "attachment" => attachment(state, resource)?,
            "project-favicon" => self.project_icon(state, resource)?,
            "tool-output-image" => {
                let (mime, bytes) = tool_image(state, resource).ok_or_else(|| refuse.plain("AssetWorkspaceAssetNotFoundError"))?;
                let index = resource["index"].as_u64().unwrap_or_default();
                let claims = json!({ "kind": "tool-output-image", "threadId": resource["threadId"], "itemId": resource["itemId"], "index": index });
                Grant { size: image::size(&bytes), ..Grant::new(claims, format!("image-{}.{}", index + 1, mime.trim_start_matches("image/"))) }
            }
            "native-app-icon" => Grant::new(json!({ "kind": "native-app-icon", "app": resource["app"] }), "native-app-icon.png"),
            // Refused, so the UI loads the media from its host itself.
            "github-media" => return Err(json!({ "_tag": "AssetGitHubMediaUrlValidationError" })),
            // Zerux publishes no themes, so none has a background.
            _ => return Err(refuse.plain("AssetWorkspaceAssetNotFoundError")),
        };
        let kind = grant.claims["kind"].as_str().unwrap_or_default();
        let expires = if kind.starts_with("project-favicon") {
            (now_ms() / BUCKET_MS + 2) * BUCKET_MS
        } else if kind == "attachment" && grant.claims["mimeType"] == "text/html" {
            ((now_ms() + TTL_MS) / BUCKET_MS + 1) * BUCKET_MS
        } else {
            now_ms() + TTL_MS
        };
        grant.claims["expiresAt"] = json!(expires);
        let token = self.signer.token(&grant.claims);
        let mut reply = json!({ "relativeUrl": format!("/api/assets/{token}/{}", url_part(&grant.name)), "expiresAt": expires });
        if grant.claims["app"]["document"].is_string() {
            reply["mcpAppDocumentProof"] = json!(self.signer.proof(&token));
        }
        if let Some(size) = grant.size {
            reply["imageDimensions"] = image::wire(size);
        }
        if let Some(revision) = grant.revision {
            reply["fileRevision"] = json!(revision);
        }
        if let Some(source) = grant.source {
            reply["sourcePath"] = json!(source);
        }
        Ok(reply)
    }

    fn root(&self, state: &State, resource: &Value, cwd: &str) -> Result<PathBuf, Value> {
        workspace::normalize_root(cwd, &state.options.cwd).map_err(|failure| Refusal(resource).cause("AssetWorkspaceRootNormalizationError", failure.failure))
    }

    /// The folder the resource's thread works in.
    fn thread_root(&self, state: &State, resource: &Value) -> Result<PathBuf, Value> {
        let refuse = Refusal(resource);
        let thread = state.projects.store.thread(resource["threadId"].as_str().unwrap_or_default());
        let thread = thread.map_err(|error| refuse.cause("AssetWorkspaceContextResolutionError", error))?;
        let (projection, _) = thread.filter(|(p, _)| p["thread"]["deletedAt"].is_null()).ok_or_else(|| refuse.plain("AssetWorkspaceContextNotFoundError"))?;
        let cwd = agent::thread_cwd(state, &projection).map_err(|_| refuse.plain("AssetWorkspaceContextNotFoundError"))?;
        self.root(state, resource, &cwd)
    }

    /// A URL for this one file, wherever it is.
    fn single_file(&self, state: &State, resource: &Value, path: &Path) -> Result<Grant, Value> {
        let refuse = Refusal(resource);
        let path = resolve(Path::new("/"), path);
        let real = access::real_file(&path, &state.options.data_dir).map_err(|error| refuse.inspection(error))?;
        let real = real.ok_or_else(|| refuse.not_found(&path))?;
        let download = resource["disposition"] == "attachment";
        if !download && kinds::preview_type(&kinds::extension(&real)).is_none() {
            return Err(refuse.plain("AssetPreviewTypeValidationError"));
        }
        let (file, meta) = access::open(&real, None).map_err(|error| refuse.inspection(error))?.ok_or_else(|| refuse.not_found(&path))?;
        let (device, inode) = crate::os::identity(&file).map_err(|error| refuse.inspection(error))?;
        // Numbers in JSON claims would lose digits of large inodes in other readers; text does not.
        let claims = json!({ "kind": "media-file-exact", "path": paths::text(&real), "download": download, "device": device.to_string(), "inode": inode.to_string() });
        Ok(Grant { size: access::image_size(&real, &file), revision: Some(crate::os::revision(&meta)), ..Grant::new(claims, base_name(&real)) })
    }

    /// A URL for a file of the project; for a page, also for the files beside it.
    fn project_file(&self, state: &State, resource: &Value, root: &Path) -> Result<Grant, Value> {
        let refuse = Refusal(resource);
        let asked = resource["path"].as_str().unwrap_or_default();
        let relative = Path::new(asked).strip_prefix(root).unwrap_or(Path::new(asked));
        let path = access::below(root, relative).ok_or_else(|| refuse.cause("AssetWorkspacePathValidationError", "The path is outside the project."))?;
        let relative = path.strip_prefix(root).unwrap_or(&path).to_path_buf();
        let is_draft_media = resource["_tag"] == "draft-workspace-file" && (resource["disposition"] == "attachment" || kinds::is_audio_or_video(&path));
        if !is_draft_media && !kinds::is_preview_entry(&path) {
            return Err(refuse.plain("AssetPreviewTypeValidationError"));
        }
        let real = access::real_file_below(root, &relative, &state.options.data_dir).map_err(|error| refuse.inspection(error))?;
        // A link out of the project gets what an absolute path would.
        let Some(real) = real else { return self.single_file(state, resource, &path) };
        if is_draft_media {
            return self.single_file(state, resource, &real);
        }
        // The type follows the file a link leads to, so that one must be shown too.
        if !kinds::is_preview_entry(&real) {
            return Err(refuse.plain("AssetPreviewTypeValidationError"));
        }
        let real_root = dunce::canonicalize(root).map_err(|error| refuse.cause("AssetWorkspaceResolutionError", error))?;
        let name = base_name(&relative);
        if kinds::is_html(&relative) {
            let folder = relative.parent().unwrap_or(Path::new(""));
            let claims = json!({ "kind": "workspace-page", "root": paths::text(&real_root), "folder": paths::text(folder), "entry": name });
            return Ok(Grant { revision: self.revisions.of(&real_root.join(&relative)), ..Grant::new(claims, name) });
        }
        let opened = access::open(&real, None).map_err(|error| refuse.inspection(error))?;
        let size = opened.and_then(|(file, _)| access::image_size(&real, &file));
        Ok(Grant { size, ..Grant::new(json!({ "kind": "workspace-file-exact", "root": paths::text(&real_root), "path": paths::text(&relative) }), name) })
    }

    fn project_icon(&self, state: &State, resource: &Value) -> Result<Grant, Value> {
        let refuse = Refusal(resource);
        let cwd = resource["cwd"].as_str().unwrap_or_default();
        let project = state.projects.store.active_by_root(cwd).map_err(|error| refuse.cause("AssetWorkspaceContextResolutionError", error))?;
        let project = project.ok_or_else(|| refuse.plain("AssetWorkspaceContextNotFoundError"))?;
        let root = self.root(state, resource, cwd)?;
        let chosen = project.favicon_path.as_deref().filter(|path| !path.is_empty());
        let Some(icon) = favicon::find(&root, chosen) else {
            return Ok(Grant::new(json!({ "kind": "project-favicon-missing" }), NO_FAVICON));
        };
        // Only the icon the user chose may lie outside the project.
        let is_outside = chosen.is_some_and(|chosen| Path::new(chosen).is_absolute() && icon == Path::new(chosen));
        let relative = icon.strip_prefix(&root).unwrap_or(&icon);
        let data_dir = &state.options.data_dir;
        let real = if is_outside { access::real_file(&icon, data_dir) } else { access::real_file_below(&root, relative, data_dir) };
        let inspection = |error: io::Error| refuse.cause("AssetProjectFaviconInspectionError", error);
        let real = real.map_err(inspection)?.ok_or_else(|| refuse.plain("AssetProjectFaviconNotFoundError"))?;
        if !kinds::is_project_icon(&icon) || !kinds::is_project_icon(&real) {
            return Err(refuse.plain("AssetPreviewTypeValidationError"));
        }
        // The name changes with the icon, so the browser's copy of an old one is not used.
        let digest = hex(&Sha256::digest(std::fs::read(&real).map_err(inspection)?));
        let source = if is_outside { &icon } else { relative };
        let name = format!("v{digest}-{}", base_name(source));
        let claims = if is_outside {
            json!({ "kind": "project-favicon-external", "path": paths::text(&real) })
        } else {
            json!({ "kind": "project-favicon", "root": paths::text(&root), "path": paths::text(relative) })
        };
        Ok(Grant { source: Some(paths::text(source)), ..Grant::new(claims, name) })
    }

    /// What the URL `/api/assets/<token>/<name>` leads to now; None when it allows nothing.
    fn resolve(&self, state: &State, token: &str, name: &str) -> io::Result<Option<Asset>> {
        let Some(claims) = self.signer.open(token) else { return Ok(None) };
        let data_dir = &state.options.data_dir;
        let text = |key: &str| claims[key].as_str().unwrap_or_default();
        let open = |path: Option<PathBuf>| match path {
            Some(path) => FileAsset::open(path),
            None => Ok(None),
        };
        let file = match text("kind") {
            "attachment" => {
                // The attachments folder may itself be reached through a link.
                let path = attachments::find(data_dir, text("id")).and_then(|path| dunce::canonicalize(path).ok());
                let download = (claims["download"] == true).then(|| claims["fileName"].as_str().unwrap_or("attachment").to_owned());
                let app = claims["app"].is_object().then(|| AppPage { proof: claims["app"]["document"].is_string().then(|| self.signer.proof(token)) });
                open(path)?.map(|file| FileAsset { mime: claims["mimeType"].as_str().map(str::to_owned), download, app, ..file })
            }
            "project-favicon" => return icon_asset(access::real_file_below(Path::new(text("root")), Path::new(text("path")), data_dir)?),
            "project-favicon-external" => {
                let real = access::real_file(Path::new(text("path")), data_dir)?;
                return icon_asset(real.filter(|real| real == Path::new(text("path"))));
            }
            "tool-output-image" => return Ok(tool_image(state, &claims).map(|(mime, bytes)| Asset::Bytes { bytes, mime })),
            "native-app-icon" => open(app_icon::png(&claims["app"], data_dir).and_then(|path| dunce::canonicalize(path).ok()))?,
            "media-file-exact" => {
                let path = PathBuf::from(text("path"));
                let real = access::real_file(&path, data_dir)?;
                if name != base_name(&path) || real.as_ref() != Some(&path) {
                    return Ok(None);
                }
                let identity = text("device").parse().ok().zip(text("inode").parse().ok());
                let download = (claims["download"] == true).then(|| base_name(&path));
                access::open(&path, identity)?.map(|(file, meta)| FileAsset { path, file, meta, mime: None, download, live: false, app: None })
            }
            "workspace-file-exact" => {
                let path = Path::new(text("path"));
                let real = access::real_file_below(Path::new(text("root")), path, data_dir)?;
                open(real.filter(|real| name == base_name(path) && kinds::is_preview_entry(real)))?
            }
            "workspace-page" => {
                let (root, folder, entry) = (Path::new(text("root")), Path::new(text("folder")), text("entry"));
                if !kinds::is_page_file(Path::new(name)) {
                    return Ok(None);
                }
                // Noted before it is read, so what is noted is never newer than what is sent.
                if let Some(asked) = access::below(root, &folder.join(name)) {
                    self.revisions.observe(&root.join(folder).join(entry), asked);
                }
                open(access::page_file(root, folder, Path::new(name), name == entry, data_dir)?)?.map(|file| FileAsset { live: true, ..file })
            }
            _ => None,
        };
        Ok(file.map(|file| Asset::File(Box::new(file))))
    }
}

fn icon_asset(path: Option<PathBuf>) -> io::Result<Option<Asset>> {
    // Looked at again: a link can lead elsewhere since the URL was made.
    let Some(path) = path.filter(|path| kinds::is_project_icon(path)) else { return Ok(None) };
    if kinds::extension(&path) == "icns" {
        let bytes = std::fs::read(&path)?;
        return Ok(image::icns_png(&bytes, ICNS_MIN_WIDTH).map(|png| Asset::Bytes { bytes: png.to_vec(), mime: "image/png".to_owned() }));
    }
    Ok(FileAsset::open(path)?.map(|file| Asset::File(Box::new(file))))
}

fn attachment(state: &State, resource: &Value) -> Result<Grant, Value> {
    let refuse = Refusal(resource);
    let id = resource["attachmentId"].as_str().unwrap_or_default();
    let path = attachments::find(&state.options.data_dir, id).ok_or_else(|| refuse.plain("AssetAttachmentNotFoundError"))?;
    let mut claims = json!({ "kind": "attachment", "id": id, "fileName": resource["fileName"] });
    let mut size = None;
    // Files (not images) carry their extension in the id, given by the server: it decides what
    // may open in place, never the type the client names.
    if let Some(extension) = attachments::id_extension(id) {
        let named = resource["mimeType"].as_str().map(str::trim);
        let video = named.map(kinds::bare).filter(|mime| mime.starts_with("video/"));
        let shown = kinds::preview_type(&extension).filter(|_| resource["disposition"] == "inline").map(str::to_owned);
        if resource["renderIntent"] == "mcp-app" && shown.as_deref() == Some("text/html") {
            claims["app"] = json!({ "document": resource["mcpAppDocumentId"] });
        }
        claims["download"] = json!(shown.is_none() && video.is_none());
        claims["mimeType"] = json!(shown.or(video).or_else(|| named.map(str::to_owned)));
    } else if let Ok(Some((file, _))) = dunce::canonicalize(&path).and_then(|path| access::open(&path, None)) {
        size = access::image_size(&path, &file);
    }
    let name = resource["fileName"].as_str().map_or_else(|| base_name(&path), str::to_owned);
    Ok(Grant { size, ..Grant::new(claims, name) })
}
