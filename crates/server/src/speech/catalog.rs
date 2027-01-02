//! The speech models a computer can run, each pinned to one file.

use std::sync::LazyLock;

use serde::Deserialize;
use serde_json::Value;
use zerux_speech::wire::Engine;

use super::store::File;

/// What a new user starts from, until they pick a model.
const DEFAULT_MODEL: &str = "handy-computer/parakeet-unified-en-0.6b-gguf";

const TINYASR: &str = "TelegramMessenger/TinyASR";
const TINYASR_REVISION: &str = "688bb321efd4609a4ff1378647faba0a6ce4e48e";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Model {
    pub id: String,
    revision: String,
    pub name: String,
    pub description: String,
    filename: String,
    pub size: u64,
    sha256: String,
    pub languages: Vec<String>,
    pub benchmark: Value,
    pub recommended: bool,
    pub supports_streaming: bool,
    pub supports_language_detection: bool,
    pub supports_translation: bool,
    pub engine: Engine,
}

pub static MODELS: LazyLock<Vec<Model>> = LazyLock::new(|| serde_json::from_str(include_str!("catalog.json")).expect("the catalog is valid"));

/// Hears where speech is in a recording, for GGUF models.
pub const SILERO: File = File {
    repository: "handy-computer/silero-vad-v6.2-gguf",
    revision: "97bbd75179f535e4708bccdf61e9278b8b60dfc7",
    path: "silero-vad-v6.2-F32.gguf",
    size: 1_241_056,
    sha256: "0d871a800c420fdd5d1b17a3aea4296d1c39608f0ff4a9295eb76457eb1c88e6",
    superseded: &[],
    url: None,
    local: None,
};

const fn companion(path: &'static str, size: u64, sha256: &'static str) -> File {
    File { repository: TINYASR, revision: TINYASR_REVISION, path, size, sha256, superseded: &[], url: None, local: None }
}

/// What every TinyASR model needs: its voice detector, language detector and paragraph splitter.
pub const COMPANIONS: [File; 3] = [
    companion("models/silero_vad.onnx.gz", 1_936_861, "4f4fd094f7d05a852d037c5c190c91fd2c0b87047f4f788da63ad7322e7fbc13"),
    companion("models/tinylid.bin.gz", 3_877_996, "40237963d6012b31ac8a62a3efe887f0a1a1a07ed6dd99bf0b3e48b739029876"),
    companion("models/tinypar.tpar.gz", 714_826, "cc84c450dd4e4fd84932e09f1e4154cced22ce2026a2e949d26ceeca072a4d50"),
];

impl Model {
    pub fn file(&'static self) -> File {
        // Files an earlier version of the catalog of other apps had under the same name.
        let superseded: &[(u64, &str)] = match self.id.as_str() {
            "handy-computer/whisper-large-v3-turbo-gguf" => &[
                (886_381_760, "b2e30cc286bc9f3aba4db9099fc7403543497c05ce7100d0d83091ddfd25a183"),
                (886_381_824, "d5e65f2b0828802ae2c231673d31982cebe3a778c95d9494a9f3efee6bd17448"),
            ],
            _ => &[],
        };
        let repository = if self.engine == Engine::TinyAsr { TINYASR } else { &self.id };
        File { repository, revision: &self.revision, path: &self.filename, size: self.size, sha256: &self.sha256, superseded, url: None, local: None }
    }

    /// The language the model can write when asked for `wanted`; `auto` to detect it.
    pub fn language(&self, wanted: &str) -> String {
        effective_language(&self.languages, self.supports_language_detection, wanted)
    }
}

pub fn effective_language(languages: &[impl AsRef<str>], detects: bool, wanted: &str) -> String {
    let has = |wanted: &str| languages.iter().any(|language| language.as_ref() == wanted);
    let chosen = match languages {
        [only] => only.as_ref(),
        _ if wanted != "auto" && has(wanted) => wanted,
        _ if detects => "auto",
        _ if has("en") => "en",
        [first, ..] => first.as_ref(),
        [] => "auto",
    };
    chosen.to_owned()
}

/// `language` as the loaded model spells it, none to detect it. A model takes only its own
/// spelling: one that lists `de-DE` refuses `de`.
pub fn native_language(advertised: &[String], language: &str) -> Option<String> {
    if language == "auto" {
        return None;
    }
    let tag = |value: &str| value.to_lowercase().replace('_', "-");
    let wanted = tag(language);
    let exact = advertised.iter().find(|entry| *entry == language);
    let same = exact.or_else(|| advertised.iter().find(|entry| tag(entry) == wanted));
    let broad = || advertised.iter().find(|entry| !wanted.contains('-') && tag(entry).split('-').next() == Some(&wanted));
    Some(same.or_else(broad).map_or_else(|| language.to_owned(), String::clone))
}

pub fn find(id: &str) -> Option<&'static Model> {
    MODELS.iter().find(|model| model.id == id)
}

/// The model the settings name, or the default when they name none there is.
pub fn selected(id: &str) -> &'static Model {
    find(id).or_else(|| find(DEFAULT_MODEL)).expect("the default model is in the catalog")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_model_has_a_file_of_its_own() {
        let mut names: Vec<_> = MODELS.iter().map(|model| model.file().name().to_owned()).chain(COMPANIONS.iter().chain([&SILERO]).map(|file| file.name().to_owned())).collect();
        let all = names.len();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), all);
        assert_eq!(selected("gone").id, DEFAULT_MODEL);
        assert!(MODELS.iter().all(|model| model.sha256.len() == 64 && model.revision.len() == 40 && !model.languages.is_empty()));
    }

    #[test]
    fn a_language_is_asked_for_as_the_model_knows_it() {
        let listed = ["en", "vi"];
        assert_eq!(effective_language(&listed, true, "vi"), "vi");
        assert_eq!(effective_language(&listed, true, "fr"), "auto");
        assert_eq!(effective_language(&listed, false, "fr"), "en");
        assert_eq!(effective_language(&["vi"], true, "auto"), "vi");
        let native = |language: &str| native_language(&["en-US".into(), "de-DE".into(), "zh_CN".into()], language);
        assert_eq!(native("de").as_deref(), Some("de-DE"));
        assert_eq!(native("ZH-cn").as_deref(), Some("zh_CN"));
        assert_eq!(native("en-GB").as_deref(), Some("en-GB"));
        assert_eq!(native("auto"), None);
    }
}
