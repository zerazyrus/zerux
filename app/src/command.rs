//! `zerux [path]`: opens a folder as a project in the Zerux app this command ships in; `zerux pms`
//! works with CloudGO PMS.
//!
//! Opening works whether or not the app is running, and the app never becomes a child of the terminal:
//! macOS hands the folder over (`open -a`); elsewhere the app is started apart from this command,
//! and gives the folder to the copy that already runs.

use std::path::{Path, PathBuf};
use std::process::Command;

use zerux_server::acp_mcp_call::{self, VARIABLES};

const HELP: &str = "Open a folder as a project in Zerux.

Usage: zerux [path]
       zerux open [path]
       zerux pms <command>

Without a path, opens the current folder. `zerux pms --help` lists the PMS commands.

Options:
  -h, --help     Show this help
  -V, --version  Show the version";

#[derive(Debug, PartialEq)]
enum Ask {
    Open(PathBuf),
    Help,
    Version,
}

fn parse(args: &[String]) -> Result<Ask, String> {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let path = match args[..] {
        ["-h" | "--help" | "help"] => return Ok(Ask::Help),
        ["-V" | "--version"] => return Ok(Ask::Version),
        [] | ["open"] => ".",
        ["--", path] | ["open", "--", path] => path,
        [option] | ["open", option] if option.starts_with('-') => return Err(format!("Unknown option: {option}\n\n{HELP}")),
        [path] | ["open", path] => path,
        _ => return Err(format!("Expected one folder.\n\n{HELP}")),
    };
    Ok(Ask::Open(path.into()))
}

/// The folder with symlinks resolved, so a project is never added twice under two names. Windows
/// resolves to paths few programs take, so there it is only made absolute.
fn folder(path: &Path) -> Result<PathBuf, String> {
    let resolved = if cfg!(windows) { path.metadata().and_then(|_| std::path::absolute(path)) } else { path.canonicalize() };
    let resolved = resolved.map_err(|error| match error.kind() {
        std::io::ErrorKind::NotFound => format!("No such folder: {}", path.display()),
        _ => format!("Could not open {}: {error}", path.display()),
    })?;
    if resolved.is_dir() { Ok(resolved) } else { Err(format!("Not a folder: {}", path.display())) }
}

/// The app bundle around this command, followed through the link on PATH.
#[cfg(target_os = "macos")]
fn app() -> Result<PathBuf, String> {
    let exe = std::env::current_exe().and_then(|exe| exe.canonicalize()).map_err(|error| error.to_string())?;
    exe.ancestors()
        .find(|dir| dir.extension().is_some_and(|ext| ext == "app"))
        .map(Path::to_path_buf)
        .ok_or_else(|| "This zerux command is not inside a Zerux app.".into())
}

#[cfg(target_os = "macos")]
fn start(folder: &Path) -> Result<(), String> {
    let mut command = Command::new("/usr/bin/open");
    for name in VARIABLES {
        command.env_remove(name);
    }
    let status = command.arg("-a").arg(app()?).arg(folder).status().map_err(|error| error.to_string())?;
    if status.success() { Ok(()) } else { Err("Could not open Zerux.".into()) }
}

/// Starts the AppImage this runs from, or the app beside this command.
#[cfg(not(target_os = "macos"))]
fn start(folder: &Path) -> Result<(), String> {
    use std::process::Stdio;
    let app = match std::env::var_os("APPIMAGE") {
        Some(image) => PathBuf::from(image),
        None => {
            let exe = std::env::current_exe().and_then(|exe| exe.canonicalize()).map_err(|error| error.to_string())?;
            exe.with_file_name(format!("zerux{}", std::env::consts::EXE_SUFFIX))
        }
    };
    let mut command = Command::new(app);
    for name in VARIABLES {
        command.env_remove(name);
    }
    command.arg(folder).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    // Out of reach of the terminal's Ctrl+C.
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    command.spawn().map(drop).map_err(|error| format!("Could not open Zerux: {error}"))
}

fn open(path: &Path) -> Result<String, String> {
    let folder = folder(path)?;
    start(&folder)?;
    Ok(format!("Opening {} in Zerux.", folder.display()))
}

/// What follows the program's name.
pub fn args() -> Vec<String> {
    std::env::args_os().skip(1).map(|arg| arg.to_string_lossy().into_owned()).collect()
}

/// Where the app this command ships in keeps its data.
fn data_dir() -> PathBuf {
    std::env::var_os("ZERUX_DATA_DIR").map_or_else(|| dirs::data_dir().unwrap_or_default().join(env!("ZERUX_IDENTIFIER")), PathBuf::from)
}

/// Does what `args` ask and says so; the exit code.
pub fn run(args: &[String]) -> u8 {
    if args.first().is_some_and(|arg| arg == "pms") {
        return zerux_pms_cli::run(args, || zerux_server::daily::pms(&data_dir()));
    }
    // For agents, which are told of it: people have the app itself.
    if args.first().is_some_and(|arg| arg == "acp-mcp-call") {
        return acp_mcp_call::run(args);
    }
    let said = parse(args).and_then(|ask| match ask {
        Ask::Help => Ok(HELP.into()),
        Ask::Version => Ok(format!("zerux {}", env!("CARGO_PKG_VERSION"))),
        Ask::Open(path) => open(&path),
    });
    match said {
        Ok(text) => {
            println!("{text}");
            0
        }
        Err(text) => {
            eprintln!("{text}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_name_one_folder() {
        let ask = |args: &[&str]| parse(&args.iter().map(|arg| arg.to_string()).collect::<Vec<_>>());
        for here in [&[][..], &["."], &["open"], &["open", "."]] {
            assert_eq!(ask(here), Ok(Ask::Open(".".into())));
        }
        assert_eq!(ask(&["open", "a b"]), Ok(Ask::Open("a b".into())));
        assert_eq!(ask(&["--", "-x"]), Ok(Ask::Open("-x".into())));
        assert_eq!(ask(&["--help"]), Ok(Ask::Help));
        assert!(ask(&["-x"]).is_err() && ask(&["open", "-x"]).is_err() && ask(&["a", "b"]).is_err());
    }

    #[test]
    fn only_folders_open() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.txt");
        std::fs::write(&file, "").unwrap();
        assert!(folder(&file).unwrap_err().starts_with("Not a folder"));
        assert!(folder(&dir.path().join("none")).unwrap_err().starts_with("No such folder"));
        let resolved = if cfg!(windows) { dir.path().into() } else { dir.path().canonicalize().unwrap() };
        assert_eq!(folder(dir.path()).unwrap(), resolved);
    }
}
