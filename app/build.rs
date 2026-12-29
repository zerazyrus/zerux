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
    tauri_build::try_build(
        tauri_build::Attributes::new()
            .app_manifest(tauri_build::AppManifest::new().commands([COMMANDS, own].concat().leak())),
    )
    .expect("tauri build");
}
