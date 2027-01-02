use std::path::{Path, PathBuf};
use std::process::Command;

const COMMANDS: &[&str] = &include!("commands.rs");
const MACOS: &[&str] = &include!("commands_macos.rs");
const LINUX: &[&str] = &include!("commands_linux.rs");
const WINDOWS: &[&str] = &include!("commands_windows.rs");

/// The app's identifier, which names its data folder: a build of another name has its own.
fn identifier() -> String {
    let read = |json: &str| serde_json::from_str::<serde_json::Value>(json).ok()?["identifier"].as_str().map(str::to_owned);
    let own = std::env::var("TAURI_CONFIG").ok().and_then(|config| read(&config));
    own.or_else(|| read(&std::fs::read_to_string("tauri.conf.json").ok()?)).expect("an identifier")
}

/// Compiles the helper of `src/speech.rs` to where tauri.macos.conf.json has it bundled from. It runs
/// on macOS 26 alone, the app on older ones too, so it is a program of its own.
fn apple_speech() {
    let triple = std::env::var("TARGET").expect("a target");
    let output = PathBuf::from(format!("gen/zerux-apple-speech-{triple}"));
    let sources = ["apple-speech/AppleSpeech.swift", "apple-speech/AppleSpeechEngine.swift"];
    for path in sources.iter().map(Path::new).chain([output.as_path()]) {
        println!("cargo:rerun-if-changed={}", path.display());
    }
    let modified = |path: &Path| std::fs::metadata(path).and_then(|file| file.modified()).ok();
    let newest = sources.iter().filter_map(|source| modified(Path::new(source))).max().expect("the Swift sources");
    if modified(&output) == Some(newest) {
        return;
    }
    std::fs::create_dir_all("gen").expect("app/gen");
    let arch = if triple.starts_with("aarch64") { "arm64" } else { "x86_64" };
    let compiled = Command::new("xcrun")
        .args(["--sdk", "macosx", "swiftc", "-O", "-swift-version", "5", "-parse-as-library", "-target"])
        .arg(format!("{arch}-apple-macos26.0"))
        // Only arm64 links come signed, and the app cannot be signed around an unsigned program.
        .args(["-Xlinker", "-adhoc_codesign"])
        .args(sources)
        .arg("-o")
        .arg(&output)
        .status();
    assert!(compiled.is_ok_and(|status| status.success()), "Apple's dictation needs the Command Line Tools 26 or later");
    // Cargo runs this again for files newer than its last run, as one just written would be.
    std::fs::File::options().append(true).open(&output).and_then(|file| file.set_modified(newest)).expect("the helper's date");
}

fn main() {
    println!("cargo:rerun-if-env-changed=TAURI_CONFIG");
    println!("cargo:rerun-if-changed=tauri.conf.json");
    println!("cargo:rustc-env=ZERUX_IDENTIFIER={}", identifier());
    for list in ["commands.rs", "commands_macos.rs", "commands_linux.rs", "commands_windows.rs"] {
        println!("cargo:rerun-if-changed={list}");
    }
    let own = match std::env::var("CARGO_CFG_TARGET_OS").as_deref() {
        Ok("macos") => MACOS,
        Ok("linux") => LINUX,
        Ok("windows") => WINDOWS,
        other => panic!("Zerux does not run on {other:?}"),
    };
    if own == MACOS {
        apple_speech();
    }
    tauri_build::try_build(
        tauri_build::Attributes::new()
            .app_manifest(tauri_build::AppManifest::new().commands([COMMANDS, own].concat().leak())),
    )
    .expect("tauri build");
}
