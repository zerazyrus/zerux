const COMMANDS: &[&str] = &include!("commands.rs");
const MACOS: &[&str] = &include!("commands_macos.rs");
const LINUX: &[&str] = &include!("commands_linux.rs");
const WINDOWS: &[&str] = &include!("commands_windows.rs");

fn main() {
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
