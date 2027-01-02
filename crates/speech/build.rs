/// The recognizer asks which macOS it runs on through a function of clang's own library, which clang
/// adds to what it links by itself but not to what Rust has it link.
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }
    let clang = std::process::Command::new("xcrun").args(["clang", "--print-resource-dir"]).output().expect("the Command Line Tools");
    println!("cargo:rustc-link-search=native={}/lib/darwin", String::from_utf8_lossy(&clang.stdout).trim());
    println!("cargo:rustc-link-lib=clang_rt.osx");
}
