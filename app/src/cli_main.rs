//! `zerux [path]`: opens a folder as a project in the Zerux app this command ships in.
//!
//! macOS hands the folder over (`open -a`), so it works whether or not the app is running, and the
//! app never becomes a child of the terminal.

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

const HELP: &str = "Open a folder as a project in Zerux.

Usage: zerux [path]
       zerux open [path]

Without a path, opens the current folder.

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

/// The folder with symlinks resolved, so a project is never added twice under two names.
fn folder(path: &Path) -> Result<PathBuf, String> {
    let resolved = path.canonicalize().map_err(|error| match error.kind() {
        std::io::ErrorKind::NotFound => format!("No such folder: {}", path.display()),
        _ => format!("Could not open {}: {error}", path.display()),
    })?;
    if resolved.is_dir() { Ok(resolved) } else { Err(format!("Not a folder: {}", path.display())) }
}

/// The app bundle around this command, followed through the link on PATH.
fn app() -> Result<PathBuf, String> {
    let exe = std::env::current_exe().and_then(|exe| exe.canonicalize()).map_err(|error| error.to_string())?;
    exe.ancestors()
        .find(|dir| dir.extension().is_some_and(|ext| ext == "app"))
        .map(Path::to_path_buf)
        .ok_or_else(|| "This zerux command is not inside a Zerux app.".into())
}

fn open(path: &Path) -> Result<String, String> {
    let folder = folder(path)?;
    let status = Command::new("/usr/bin/open").arg("-a").arg(app()?).arg(&folder).status().map_err(|error| error.to_string())?;
    if status.success() { Ok(format!("Opening {} in Zerux.", folder.display())) } else { Err("Could not open Zerux.".into()) }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args_os().skip(1).map(|arg| arg.to_string_lossy().into_owned()).collect();
    let said = parse(&args).and_then(|ask| match ask {
        Ask::Help => Ok(HELP.into()),
        Ask::Version => Ok(format!("zerux {}", env!("CARGO_PKG_VERSION"))),
        Ask::Open(path) => open(&path),
    });
    match said {
        Ok(text) => {
            println!("{text}");
            ExitCode::SUCCESS
        }
        Err(text) => {
            eprintln!("{text}");
            ExitCode::FAILURE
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
        assert_eq!(folder(dir.path()).unwrap(), dir.path().canonicalize().unwrap());
    }
}
