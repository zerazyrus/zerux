//! The `zerux` command on PATH: a link to `zerux-cli`, which ships beside the app's own binary. On
//! Linux a link to the AppImage, which is that command when a terminal runs it.

use std::ffi::OsStr;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::{env, fs, io};

use serde::Serialize;

const COMMAND: &str = "zerux";
const LAUNCHER: &str = "zerux-cli";
/// Under the home folder, where new links go.
const USER_DIRS: [&str; 2] = [".local/bin", "bin"];
/// Where a link may also be from an older version.
const SYSTEM_DIRS: [&str; 2] = ["/opt/homebrew/bin", "/usr/local/bin"];

#[derive(Debug, PartialEq, Serialize)]
pub struct PathSetup {
    file: String,
    added: bool,
}

#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CliState {
    supported: bool,
    installed_path: Option<PathBuf>,
    on_path: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    shadowed_by: Option<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    path_setup: Option<PathSetup>,
    launcher_path: Option<PathBuf>,
}

struct Cli {
    launcher: PathBuf,
    home: PathBuf,
    /// The folders of the login shell's PATH.
    path: Vec<PathBuf>,
    /// The folder of `.zshrc`, when the login shell is zsh.
    zdotdir: Option<PathBuf>,
}

fn same_file(a: &Path, b: &Path) -> bool {
    matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

/// What the command links to; none when this copy of the app has nothing to link.
#[cfg(target_os = "macos")]
pub fn launcher() -> Option<PathBuf> {
    Some(env::current_exe().ok()?.with_file_name(LAUNCHER))
}

/// `current_exe` is inside the AppImage's mount, which goes with the app.
#[cfg(target_os = "linux")]
pub fn launcher() -> Option<PathBuf> {
    env::var_os("APPIMAGE").map(PathBuf::from)
}

/// Named as a Zerux app names what it links to.
fn is_launcher(target: &Path) -> bool {
    let name = target.file_name().unwrap_or_default();
    let lower = name.to_string_lossy().to_lowercase();
    name == OsStr::new(LAUNCHER) || lower.starts_with("zerux") && lower.ends_with(".appimage")
}

impl Cli {
    async fn new() -> Result<Self, String> {
        let launcher = launcher().ok_or("This copy of Zerux has no zerux command to install.")?;
        let home = PathBuf::from(env::var_os("HOME").ok_or("No home folder.")?);
        let path = zerux_server::login_path().await.map(|path| env::split_paths(&path).collect()).unwrap_or_default();
        let shell = env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into());
        let zdotdir = shell.ends_with("/zsh").then(|| env::var_os("ZDOTDIR").map_or_else(|| home.clone(), PathBuf::from));
        Ok(Cli { launcher, home, path, zdotdir })
    }

    /// A link some Zerux app made, even one whose app is gone.
    fn is_our_link(&self, link: &Path) -> bool {
        fs::read_link(link).is_ok_and(|target| target == self.launcher || is_launcher(&target))
    }

    /// The link of ours that exists, whichever app it leads to.
    fn link(&self) -> Option<PathBuf> {
        let user = USER_DIRS.iter().map(|dir| self.home.join(dir));
        user.chain(SYSTEM_DIRS.iter().map(PathBuf::from)).map(|dir| dir.join(COMMAND)).find(|link| self.is_our_link(link))
    }

    fn first_on_path(&self) -> Option<PathBuf> {
        let runs = |file: &PathBuf| fs::metadata(file).is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0);
        self.path.iter().map(|dir| dir.join(COMMAND)).find(runs)
    }

    /// The startup file that can put the link's folder on PATH, and the line that does it.
    fn startup_line(&self, link: &Path) -> Option<(PathBuf, String)> {
        let dir = link.parent()?.strip_prefix(&self.home).ok()?;
        Some((self.zdotdir.as_ref()?.join(".zshrc"), format!("export PATH=\"$PATH:$HOME/{}\"", dir.display())))
    }

    fn state(&self) -> CliState {
        if !self.launcher.is_file() {
            return CliState { supported: false, installed_path: None, on_path: false, shadowed_by: None, path_setup: None, launcher_path: None };
        }
        let link = self.link();
        let first = self.first_on_path();
        let on_path = first.as_ref().is_some_and(|first| same_file(first, &self.launcher));
        let shadowed_by = first.filter(|first| !on_path && Some(first) != link.as_ref());
        let installed_path = link.filter(|link| same_file(link, &self.launcher));
        let off_path = |link: &&PathBuf| !on_path && shadowed_by.is_none() && !self.path.iter().any(|dir| Some(dir.as_path()) == link.parent());
        let path_setup = installed_path.as_ref().filter(off_path).and_then(|link| self.startup_line(link)).map(|(file, line)| PathSetup {
            added: has_line(&file, &line),
            file: file.strip_prefix(&self.home).map_or_else(|_| file.display().to_string(), |file| format!("~/{}", file.display())),
        });
        CliState { supported: true, installed_path, on_path, shadowed_by, path_setup, launcher_path: Some(self.launcher.clone()) }
    }

    fn install(&self) -> Result<CliState, String> {
        let state = self.state();
        if !state.supported {
            return Err("This build of Zerux does not include the zerux command.".into());
        }
        if state.installed_path.is_some() {
            return Ok(state);
        }
        if let Some(other) = state.shadowed_by {
            return Err(format!("Another zerux at {} runs first in a new terminal. Remove it first.", other.display()));
        }
        // An old link is replaced where it is; else a folder already on PATH goes first.
        let old = self.link();
        let (on_path, off_path): (Vec<_>, Vec<_>) = USER_DIRS.iter().map(|dir| self.home.join(dir)).partition(|dir| self.path.contains(dir));
        let links = old.iter().cloned().chain(on_path.into_iter().chain(off_path).map(|dir| dir.join(COMMAND)));
        for link in links {
            if self.put(&link).is_ok() {
                if let Some(old) = old.filter(|old| *old != link) {
                    let _ = fs::remove_file(old);
                }
                return Ok(self.state());
            }
        }
        Err("Another zerux command is already in ~/.local/bin and ~/bin, or neither is writable.".into())
    }

    /// Links `link` to the launcher. Replaces a link of ours, never anything else.
    fn put(&self, link: &Path) -> io::Result<()> {
        fs::create_dir_all(link.parent().unwrap_or(Path::new("/")))?;
        if self.is_our_link(link) {
            fs::remove_file(link)?;
        }
        std::os::unix::fs::symlink(&self.launcher, link)
    }

    fn uninstall(&self) -> Result<CliState, String> {
        while let Some(link) = self.link() {
            fs::remove_file(&link).map_err(|error| format!("Could not remove {}: {error}", link.display()))?;
        }
        Ok(self.state())
    }

    fn add_to_path(&self) -> Result<CliState, String> {
        let state = self.state();
        let link = state.installed_path.as_ref().ok_or("Install the zerux command first.")?;
        match &state.path_setup {
            Some(setup) if !setup.added => {}
            _ => return Ok(state),
        }
        let (file, line) = self.startup_line(link).ok_or("Zerux cannot add zerux to this shell's PATH.")?;
        fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&file)
            .and_then(|mut file| write!(file, "\n# Added by Zerux\n{line}\n"))
            .map_err(|error| format!("Could not add zerux to {}: {error}", file.display()))?;
        Ok(self.state())
    }
}

fn has_line(file: &Path, line: &str) -> bool {
    fs::read_to_string(file).is_ok_and(|text| text.lines().any(|had| had.trim() == line))
}

#[tauri::command]
pub async fn cli_state() -> Result<CliState, String> {
    Ok(Cli::new().await?.state())
}

#[tauri::command]
pub async fn cli_install() -> Result<CliState, String> {
    Cli::new().await?.install()
}

#[tauri::command]
pub async fn cli_uninstall() -> Result<CliState, String> {
    Cli::new().await?.uninstall()
}

#[tauri::command]
pub async fn cli_add_to_path() -> Result<CliState, String> {
    Cli::new().await?.add_to_path()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cli(home: &Path, path: &[&str]) -> Cli {
        let launcher = home.join("Zerux.app/Contents/MacOS").join(LAUNCHER);
        fs::create_dir_all(launcher.parent().unwrap()).unwrap();
        fs::write(&launcher, "").unwrap();
        fs::set_permissions(&launcher, fs::Permissions::from_mode(0o755)).unwrap();
        Cli { launcher, home: home.into(), path: path.iter().map(|dir| home.join(dir)).collect(), zdotdir: Some(home.into()) }
    }

    #[test]
    fn a_link_to_a_gone_app_is_replaced_in_place() {
        let dir = tempfile::tempdir().unwrap();
        let cli = cli(dir.path(), &["bin", ".local/bin"]);
        let link = dir.path().join(".local/bin/zerux");
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink("/nowhere/Zerux.app/Contents/MacOS/zerux-cli", &link).unwrap();
        assert_eq!(cli.state().installed_path, None);
        let state = cli.install().unwrap();
        assert_eq!((state.installed_path, state.on_path), (Some(link.clone()), true));
        assert_eq!(cli.uninstall().unwrap().installed_path, None);
        assert!(fs::symlink_metadata(&link).is_err());
    }

    #[test]
    fn another_command_stays() {
        let dir = tempfile::tempdir().unwrap();
        let cli = cli(dir.path(), &["other"]);
        let other = dir.path().join("other/zerux");
        fs::create_dir_all(other.parent().unwrap()).unwrap();
        fs::write(&other, "theirs").unwrap();
        fs::set_permissions(&other, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(cli.state().shadowed_by, Some(other));
        assert!(cli.install().is_err());

        let hidden = dir.path().join(".local/bin/zerux");
        fs::create_dir_all(hidden.parent().unwrap()).unwrap();
        fs::write(&hidden, "theirs too").unwrap();
        let cli = Cli { path: Vec::new(), ..cli };
        assert_eq!(cli.install().unwrap().installed_path, Some(dir.path().join("bin/zerux")));
        assert_eq!(fs::read_to_string(hidden).unwrap(), "theirs too");
    }

    #[test]
    fn the_folder_goes_on_path_once() {
        let dir = tempfile::tempdir().unwrap();
        let cli = cli(dir.path(), &[]);
        assert!(cli.add_to_path().is_err());
        let setup = cli.install().unwrap().path_setup.unwrap();
        assert_eq!(setup, PathSetup { file: "~/.zshrc".into(), added: false });
        fs::write(dir.path().join(".zshrc"), "alias a=b").unwrap();
        cli.add_to_path().unwrap();
        assert!(cli.add_to_path().unwrap().path_setup.unwrap().added);
        let text = fs::read_to_string(dir.path().join(".zshrc")).unwrap();
        assert_eq!(text, "alias a=b\n# Added by Zerux\nexport PATH=\"$PATH:$HOME/.local/bin\"\n");
    }
}
