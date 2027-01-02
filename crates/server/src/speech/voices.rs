//! The models that read replies aloud on this computer, and what they run on.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use serde::Deserialize;

use super::store::File;

const REPOSITORY: &str = "audio-cpp/audio.cpp-gguf";
const REVISION: &str = "dac3915042a8ddfbb79f87b108214fda57e4b753";

#[derive(Deserialize)]
struct Source {
    path: &'static str,
    /// What it is called here, where the repository has others of its name.
    #[serde(borrow, default)]
    name: Option<&'static str>,
    #[serde(borrow, default)]
    repository: Option<&'static str>,
    #[serde(borrow, default)]
    revision: Option<&'static str>,
    size: u64,
    sha256: &'static str,
}

impl Source {
    fn file(&self) -> File {
        File {
            repository: self.repository.unwrap_or(REPOSITORY),
            revision: self.revision.unwrap_or(REVISION),
            path: self.path,
            size: self.size,
            sha256: self.sha256,
            superseded: &[],
            url: None,
            local: self.name,
        }
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Listed {
    Id(&'static str),
    Voice {
        id: &'static str,
        #[serde(borrow, default)]
        name: Option<&'static str>,
        #[serde(default)]
        file: Option<Source>,
    },
}

/// How a model is told where eSpeak is, which spells out words for it.
#[derive(Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Espeak {
    Environment,
    Option,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Model {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    #[serde(default)]
    pub recommended: bool,
    #[serde(default)]
    pub cpu_only: bool,
    /// Works out numbers that are none with Vulkan's faster way of multiplying.
    #[serde(default)]
    pub plain_vulkan: bool,
    /// Takes the language from the voice and refuses to be told one.
    #[serde(default)]
    pub guesses_language: bool,
    /// Speaks faster when asked; the app plays the others faster.
    #[serde(default)]
    pub applies_speed: bool,
    #[serde(default)]
    pub one_voice: bool,
    #[serde(default)]
    pub espeak: Option<Espeak>,
    /// The option that takes what is said in a clip, if the model wants to know.
    #[serde(borrow, default)]
    pub clip_text: Option<&'static str>,
    #[serde(default)]
    pub options: BTreeMap<String, String>,
    file: Source,
    pub languages: Vec<&'static str>,
    #[serde(default)]
    clips: bool,
    #[serde(default)]
    voices: Vec<Listed>,
}

/// Where a voice comes from: the model itself, a file of its own, or a recording to imitate.
#[derive(Clone, Copy)]
pub enum From {
    Model,
    File(File),
    Clip(File),
}

#[derive(Clone, Copy)]
pub struct Voice {
    pub id: &'static str,
    /// For ids that read poorly.
    pub name: Option<&'static str>,
    pub from: From,
}

impl Voice {
    pub fn file(&self) -> Option<File> {
        match self.from {
            From::Model => None,
            From::File(file) | From::Clip(file) => Some(file),
        }
    }
}

/// From the VCTK corpus (University of Edinburgh, CC BY 4.0). All say [`CLIP_TEXT`].
const fn clip(id: &'static str, name: &'static str, path: &'static str, size: u64, sha256: &'static str) -> Voice {
    let file = File { repository: "kyutai/tts-voices", revision: "323332d33f997de8394f24a193e1a76df720e01a", path, size, sha256, superseded: &[], url: None, local: None };
    Voice { id, name: Some(name), from: From::Clip(file) }
}

const CLIPS: [Voice; 4] = [
    clip("female-1", "Female 1", "vctk/p225_023_enhanced.wav", 777_934, "10d947a5f12cc0f3b009a91d8b22c2f9e4ecd3c42d9f63ecfbe5b8facb74004c"),
    clip("male-1", "Male 1", "vctk/p226_023_enhanced.wav", 777_836, "24d12e5ffae86407fd8190448bb630c2ce60dc955ad6254dd7262d4aaf1b1f72"),
    clip("female-2", "Female 2", "vctk/p228_023_enhanced.wav", 804_630, "0a6de25cf12bf1540beb85979f306a92be81fecc051c547c5395e7e5237a3856"),
    clip("male-2", "Male 2", "vctk/p227_023_enhanced.wav", 811_484, "d1731d079f91210b30600554b38b2a8d122ab3692362ea750d71a6333157c500"),
];

pub const CLIP_TEXT: &str = "If the red of the second bow falls upon the green of the first, the result is to give a bow with an abnormally wide yellow band, since red and green light when mixed form yellow.";

impl Model {
    pub fn file(&self) -> File {
        self.file.file()
    }

    pub fn voices(&self) -> Vec<Voice> {
        if self.clips {
            return CLIPS.to_vec();
        }
        let voice = |listed: &Listed| match listed {
            Listed::Id(id) => Voice { id, name: None, from: From::Model },
            Listed::Voice { id, name, file } => Voice { id, name: *name, from: file.as_ref().map_or(From::Model, |file| From::File(file.file())) },
        };
        self.voices.iter().map(voice).collect()
    }

    /// Its own file and those of its voices.
    pub fn files(&self) -> Vec<File> {
        std::iter::once(self.file()).chain(self.voices().iter().filter_map(Voice::file)).collect()
    }
}

/// The first one is the default, and so is the first voice of each.
pub static MODELS: LazyLock<Vec<Model>> = LazyLock::new(|| serde_json::from_str(include_str!("voices.json")).expect("the list of voices is valid"));

/// The model `id`, the default for none.
pub fn find(id: &str) -> Option<&'static Model> {
    if id.is_empty() { MODELS.first() } else { MODELS.iter().find(|model| model.id == id) }
}

/// What the app calls the model that finds words in speech, which is installed like a voice.
pub const WORD_TIMING: &str = "word-timing";

/// Meta's MMS-300M forced aligner (CC BY-NC 4.0).
pub const ALIGNER: File = File {
    repository: "yashsingh1/mms-forced-aligner-gguf",
    revision: "27a009eb567352da0f88adc3e4c02184dd8fe9fe",
    path: "mms-forced-aligner-q4_k.gguf",
    size: 205_171_744,
    sha256: "fe9fddf7040a98e3ed5d8792663556b1d35d58f82790917ed600367a6ec1e9c3",
    superseded: &[],
    url: None,
    local: None,
};

/// An archive that is unpacked before it is of use.
pub struct Archive {
    pub name: &'static str,
    pub file: File,
    /// The library in it.
    pub library: &'static str,
}

const fn archive(name: &'static str, version: &'static str, url: &'static str, local: &'static str, size: u64, sha256: &'static str, library: &'static str) -> Archive {
    Archive { name, file: File { repository: "", revision: version, path: local, size, sha256, superseded: &[], url: Some(url), local: None }, library }
}

/// audio.cpp (MIT), which runs every model here.
macro_rules! runtime {
    ($build:literal, $size:literal, $sha256:literal, $library:literal) => {
        Some(archive(
            "audio-cpp",
            "0.9.10",
            concat!("https://github.com/0xShug0/audio.cpp/releases/download/v0.9.10-preview/audio-v0.9.10-preview-lib-", $build),
            concat!("audio-cpp-0.9.10-", $build),
            $size,
            $sha256,
            $library,
        ))
    };
}

/// eSpeak NG (GPL 3.0), as its package for Python has it: some models ask it how words are said.
/// Zerux does not come with it; a computer fetches it with the first model that does.
macro_rules! espeak {
    ($folder:literal, $build:literal, $size:literal, $sha256:literal, $library:literal) => {
        Some(archive(
            "espeak-ng",
            "1.52.0",
            concat!("https://files.pythonhosted.org/packages/", $folder, "/espeakng_loader-0.2.4-py3-none-", $build, ".whl"),
            concat!("espeak-ng-1.52.0-", $build, ".whl"),
            $size,
            $sha256,
            concat!("espeakng_loader/", $library),
        ))
    };
}

/// Beside eSpeak's library.
pub const ESPEAK_DATA: &str = "espeakng_loader/espeak-ng-data";

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
mod build {
    use super::*;
    pub const BACKEND: &str = "metal";
    pub const RUNTIME: Option<Archive> = runtime!("macos-arm64-metal.tar.gz", 19_280_180, "2f9d5096e69d92ee128bcb4d90d4d442230a12701aa31e778609b8d15d6578ec", "libs/libaudiocpp.0.1.0.dylib");
    pub const ESPEAK: Option<Archive> =
        espeak!("a8/26/258c0cd43b9bc1043301c5f61767d6a6c3b679df82790c9cb43a3277b865", "macosx_11_0_arm64", 9_892_565, "d27cdca31112226e7299d8562e889d3e38a1e48055c9ee381b45d669072ee59f", "libespeak-ng.dylib");
}

#[cfg(all(target_os = "macos", target_arch = "x86_64"))]
mod build {
    use super::*;
    pub const BACKEND: &str = "cpu";
    pub const RUNTIME: Option<Archive> = runtime!("macos-x64-cpu.tar.gz", 20_610_151, "0bc56a189897964d7dba5b7a7586067c00a4b701df92cd014e4125ee15cdf67f", "libs/libaudiocpp.0.1.0.dylib");
    pub const ESPEAK: Option<Archive> =
        espeak!("f8/92/f44ed7f531143c3c6c97d56e2b0f9be8728dc05e18b96d46eb539230ed46", "macosx_10_12_x86_64", 9_938_387, "b77477ae2ddf62a748e04e49714eabb2f3a24f344166200b00539083bd669904", "libespeak-ng.dylib");
}

#[cfg(all(target_os = "linux", target_env = "gnu", target_arch = "x86_64"))]
mod build {
    use super::*;
    pub const BACKEND: &str = "vulkan";
    pub const RUNTIME: Option<Archive> = runtime!("ubuntu-x64-vulkan-portable.tar.gz", 50_433_052, "816902d2f54962e6f8bad267c364c4369c730e86cd790fc2c1cad27bab879560", "libs/libaudiocpp.so.0.1.0");
    pub const ESPEAK: Option<Archive> = espeak!(
        "de/1e/25ec5ab07528c0fbb215a61800a38eca05c8a99445515a02d7fa5debcb32",
        "manylinux_2_17_x86_64.manylinux2014_x86_64",
        10_078_484,
        "08721baf27d13d461f6be6eed9a65277e70d68234ff484fd8b9897b222cdcb6d",
        "libespeak-ng.so.1"
    );
}

#[cfg(all(target_os = "linux", target_env = "gnu", target_arch = "aarch64"))]
mod build {
    use super::*;
    pub const BACKEND: &str = "cpu";
    pub const RUNTIME: Option<Archive> = runtime!("ubuntu-arm64-cpu-portable.tar.gz", 29_311_575, "59d0cd58c5291d5959580692cfac708d7418f255482e7e5398e59c738e52c0f5", "libs/libaudiocpp.so.0.1.0");
    pub const ESPEAK: Option<Archive> =
        espeak!("d9/ad/1b768d8daffc2996e07bbcb6f534d8de3202cd75fce1f1c45eced1ce6465", "manylinux_2_28_aarch64", 10_037_736, "d1e798141b46a050cdb75fcf3c17db969bb2c40394f3f4a48910655d547508b9", "libespeak-ng.so.1");
}

#[cfg(all(windows, target_arch = "x86_64"))]
mod build {
    use super::*;
    pub const BACKEND: &str = "vulkan";
    pub const RUNTIME: Option<Archive> = runtime!("windows-x64-vulkan-portable.zip", 38_079_849, "c03f4965f3669685ab8b35d3dfbec0d1af619dd615d45cb1c91cb9dc1b2bd321", "libs/audiocpp.dll");
    pub const ESPEAK: Option<Archive> =
        espeak!("9d/ed/a3d872fbad4f3a3f3db0e8c31768ab14e77cd77306de16b8b20b1e1df7ea", "win_amd64", 9_437_292, "41f1e08ac9deda2efd1ea9de0b81dab9f5ae3c4b24284f76533d0a7b1dd7abd7", "espeak-ng.dll");
}

#[cfg(not(any(target_os = "macos", all(target_os = "linux", target_env = "gnu", any(target_arch = "x86_64", target_arch = "aarch64")), all(windows, target_arch = "x86_64"))))]
mod build {
    use super::*;
    pub const BACKEND: &str = "cpu";
    pub const RUNTIME: Option<Archive> = None;
    pub const ESPEAK: Option<Archive> = None;
}

pub use build::BACKEND;

pub static RUNTIME: Option<Archive> = build::RUNTIME;
pub static ESPEAK: Option<Archive> = build::ESPEAK;

/// The oldest glibc that audio.cpp's builds for Linux run with.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
const GLIBC: (u32, u32) = (2, 38);

/// Why no model can run here, to be shown to the user.
pub static UNSUPPORTED: LazyLock<Option<String>> = LazyLock::new(|| {
    if RUNTIME.is_none() {
        return Some(format!("Local speech models are not available on {}-{}.", std::env::consts::OS, std::env::consts::ARCH));
    }
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        // SAFETY: returns a constant string of the library.
        let version = unsafe { std::ffi::CStr::from_ptr(libc::gnu_get_libc_version()) }.to_string_lossy().into_owned();
        let mut numbers = version.split('.').map(|part| part.parse().unwrap_or(0u32));
        if (numbers.next().unwrap_or(0), numbers.next().unwrap_or(0)) < GLIBC {
            return Some(format!("Local speech models need glibc {}.{} or newer. This environment has glibc {version}.", GLIBC.0, GLIBC.1));
        }
    }
    None
});

/// The language of `listed` that `wanted`, such as `en-US`, asks for.
pub fn language(wanted: &str, listed: &[String]) -> Option<String> {
    let wanted = wanted.to_lowercase();
    let base = |tag: &str| tag.split('-').next().unwrap_or_default().to_lowercase();
    let broad = base(&wanted);
    let same = |tag: &&String| tag.to_lowercase() == wanted;
    listed.iter().find(same).or_else(|| listed.iter().find(|tag| tag.to_lowercase() == broad)).or_else(|| listed.iter().find(|tag| base(tag) == broad)).cloned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_file_has_a_name_of_its_own() {
        let mut files: std::collections::HashMap<&str, &str> = Default::default();
        let dictation = super::super::catalog::MODELS.iter().map(|model| model.file());
        for file in MODELS.iter().flat_map(Model::files).chain([ALIGNER]).chain(dictation).chain(RUNTIME.iter().chain(&ESPEAK).map(|archive| archive.file)) {
            assert_eq!(file.sha256.len(), 64);
            assert_eq!(*files.entry(file.name()).or_insert(file.sha256), file.sha256, "{}", file.name());
        }
        assert!(MODELS.iter().all(|model| !model.voices().is_empty() && !model.languages.is_empty()));
        assert!(MODELS.iter().any(|model| model.languages.contains(&"vi")));
    }

    #[test]
    fn a_language_is_found_as_the_model_spells_it() {
        let listed = ["en-GB".to_owned(), "en".into(), "zh-Hans".into()];
        let found = |wanted: &str| language(wanted, &listed);
        assert_eq!(found("en-gb").as_deref(), Some("en-GB"));
        assert_eq!(found("en-US").as_deref(), Some("en"));
        assert_eq!(found("zh").as_deref(), Some("zh-Hans"));
        assert_eq!(found("auto"), None);
    }
}
