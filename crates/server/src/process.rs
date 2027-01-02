//! Starting programs, and stopping them with whatever they started. On Unix each job runs in a
//! process group of its own and is signalled as one. On Windows it is a job object, and every
//! signal ends it.

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{LazyLock, Mutex};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Signal {
    Interrupt,
    Terminate,
    Kill,
}

/// A command that opens no console window of its own.
pub fn command(program: impl AsRef<OsStr>) -> Command {
    #[allow(unused_mut)]
    let mut command = Command::new(program);
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut command, windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    for (name, value) in own_variables() {
        match value {
            Some(value) => command.env(name, value),
            None => command.env_remove(name),
        };
    }
    command
}

/// What an AppImage set for the libraries it carries, undone (None: unset): the user's own
/// programs would load those libraries instead of the system's. Empty when Zerux is no AppImage.
pub fn own_variables() -> &'static [(OsString, Option<OsString>)] {
    static CHANGED: LazyLock<Vec<(OsString, Option<OsString>)>> = LazyLock::new(|| match std::env::var_os("APPDIR") {
        Some(root) if cfg!(target_os = "linux") && std::env::var_os("APPIMAGE").is_some() => without(Path::new(&root), std::env::vars_os()),
        _ => Vec::new(),
    });
    &CHANGED
}

/// The variables that name something inside `root`, with those parts taken out.
fn without(root: &Path, variables: impl Iterator<Item = (OsString, OsString)>) -> Vec<(OsString, Option<OsString>)> {
    // Set by the AppImage's start script with no path in them.
    const PLAIN: [&str; 6] = ["APPDIR", "APPIMAGE", "ARGV0", "GDK_BACKEND", "GST_REGISTRY_REUSE_PLUGIN_SCANNER", "GTK_THEME"];
    let change = |(name, value): (OsString, OsString)| {
        if PLAIN.iter().any(|plain| name == *plain) {
            return Some((name, None));
        }
        let (inside, kept): (Vec<_>, Vec<_>) = std::env::split_paths(&value).partition(|path| path.starts_with(root));
        if inside.is_empty() {
            return None;
        }
        let kept = std::env::join_paths(kept.into_iter().filter(|path| !path.as_os_str().is_empty())).ok()?;
        Some((name, Some(kept).filter(|kept| !kept.is_empty())))
    };
    variables.filter_map(change).collect()
}

/// [`command`], to be awaited.
pub fn background(program: impl AsRef<OsStr>) -> tokio::process::Command {
    command(program).into()
}

/// [`command`] for a terminal.
pub fn pty_command(program: impl AsRef<OsStr>) -> portable_pty::CommandBuilder {
    let mut command = portable_pty::CommandBuilder::new(program);
    for (name, value) in own_variables() {
        match value {
            Some(value) => command.env(name, value),
            None => command.env_remove(name),
        }
    }
    command
}

/// What a terminal printed first, in `read`. Windows holds the program back until its first
/// question, where the cursor is, is answered, and no viewer may be there to do that: it is
/// answered here and left out.
pub fn after_first_question<'a>(read: &'a [u8], writer: &Mutex<Box<dyn io::Write + Send>>) -> &'a [u8] {
    match read.strip_prefix(b"\x1b[6n") {
        Some(rest) if cfg!(windows) => {
            let mut writer = writer.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            let _ = writer.write_all(b"\x1b[1;1R").and_then(|()| writer.flush());
            rest
        }
        _ => read,
    }
}

/// Starts the command as a job of its own, which [`Group`] stops with all it started.
pub fn spawn_group(command: &mut tokio::process::Command) -> io::Result<(tokio::process::Child, Group)> {
    #[cfg(unix)]
    command.process_group(0);
    let child = command.spawn()?;
    let group = Group::of(&child)?;
    Ok((child, group))
}

/// A command that runs `script` as `sh -c` does. On Windows that is Git's shell, which
/// scripts shared with other systems are written for, or PowerShell without it.
pub fn shell(script: &str) -> tokio::process::Command {
    #[cfg(unix)]
    let (program, args) = (PathBuf::from("/bin/sh"), ["-c"].as_slice());
    #[cfg(windows)]
    let (program, args) = match git_bash() {
        Some(bash) => (bash, ["-c"].as_slice()),
        None => ("powershell.exe".into(), ["-NoLogo", "-NoProfile", "-NonInteractive", "-Command"].as_slice()),
    };
    let mut command = background(program);
    command.args(args).arg(script);
    command
}

/// The arguments that make Windows' own PowerShell run `script`, whatever is quoted in it.
#[cfg_attr(unix, allow(dead_code))]
pub fn powershell(script: &str) -> Vec<String> {
    use base64::Engine;
    let script = format!("$ProgressPreference = 'SilentlyContinue'\n{script}");
    let encoded = base64::engine::general_purpose::STANDARD.encode(script.encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<u8>>());
    ["-NoLogo", "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-EncodedCommand"].into_iter().map(str::to_owned).chain([encoded]).collect()
}

/// The system's `tar`. The one Git brings to Windows takes `C:` for another computer.
pub fn tar() -> PathBuf {
    if cfg!(windows) {
        let system = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
        PathBuf::from(system).join("System32").join("tar.exe")
    } else if cfg!(target_os = "macos") {
        "/usr/bin/tar".into()
    } else {
        "tar".into()
    }
}

/// Those of `roots` that run, with all their descendants.
pub fn family(roots: &[u32]) -> io::Result<Vec<u32>> {
    Ok(tree(&parents()?, roots))
}

/// [`family`] in a list of processes and their parents.
fn tree(listing: &[(u32, u32)], roots: &[u32]) -> Vec<u32> {
    let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
    let mut found = Vec::new();
    for (pid, parent) in listing {
        if roots.contains(pid) {
            found.push(*pid);
        } else {
            children.entry(*parent).or_default().push(*pid);
        }
    }
    let mut next = 0;
    while let Some(pid) = found.get(next).copied() {
        found.extend(children.remove(&pid).unwrap_or_default());
        next += 1;
    }
    found
}

#[cfg(unix)]
mod system {
    use super::{Signal, command, io};

    /// Every process with its parent.
    pub fn parents() -> io::Result<Vec<(u32, u32)>> {
        let listed = command("ps").args(["-A", "-o", "pid=,ppid="]).stdin(std::process::Stdio::null()).output()?;
        let ids = |line: &str| {
            let mut ids = line.split_whitespace().map(str::parse::<u32>);
            Some((ids.next()?.ok()?, ids.next()?.ok()?))
        };
        Ok(String::from_utf8_lossy(&listed.stdout).lines().filter_map(ids).collect())
    }

    fn number(signal: Signal) -> i32 {
        match signal {
            Signal::Interrupt => libc::SIGINT,
            Signal::Terminate => libc::SIGTERM,
            Signal::Kill => libc::SIGKILL,
        }
    }

    /// Never 0, 1 or a negative number, which name more than one process.
    fn id(pid: u32) -> io::Result<libc::pid_t> {
        libc::pid_t::try_from(pid).ok().filter(|pid| *pid > 1).ok_or_else(|| io::ErrorKind::InvalidInput.into())
    }

    fn answer(result: i32) -> io::Result<()> {
        if result == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
    }

    /// Sends `signal` to the process `pid`.
    pub fn signal(pid: u32, signal: Signal) -> io::Result<()> {
        // SAFETY: `kill` takes plain numbers and touches no memory of ours.
        answer(unsafe { libc::kill(id(pid)?, number(signal)) })
    }

    /// A started job.
    pub struct Group(u32);

    impl Group {
        pub fn of(child: &tokio::process::Child) -> io::Result<Group> {
            child.id().map(Group).ok_or_else(|| io::ErrorKind::NotFound.into())
        }

        /// A job that ended already is what was wanted.
        pub fn signal(&self, signal: Signal) {
            let _ = signal_group(self.0, signal);
        }
    }

    /// Sends `signal` to every process of the group `leader` leads.
    pub fn signal_group(leader: u32, signal: Signal) -> io::Result<()> {
        // SAFETY: as above.
        answer(unsafe { libc::killpg(id(leader)?, number(signal)) })
    }

    /// Whether the error says the process is gone already.
    pub fn is_gone(error: &io::Error) -> bool {
        error.raw_os_error() == Some(libc::ESRCH)
    }
}

#[cfg(windows)]
mod system {
    use std::collections::HashMap;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::path::PathBuf;

    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_INVALID_PARAMETER, FILETIME, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation, SetInformationJobObject, TerminateJobObject,
    };
    use windows_sys::Win32::System::Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE, TerminateProcess};

    use super::{Signal, io};

    /// A started job. Held by a handle, not by a process id: Windows soon gives the id of a process
    /// that ended to another program, which must not be ended in its place.
    pub struct Group(OwnedHandle);

    impl Group {
        pub fn of(child: &tokio::process::Child) -> io::Result<Group> {
            // SAFETY: the job's handle is checked and owned from here on; the child's is open while
            // `child` is.
            unsafe {
                let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
                if job.is_null() {
                    return Err(io::Error::last_os_error());
                }
                let job = OwnedHandle::from_raw_handle(job);
                if let Some(process) = child.raw_handle() {
                    // Fails for a process that ended already, which leaves nothing to stop.
                    AssignProcessToJobObject(job.as_raw_handle(), process);
                }
                Ok(Group(job))
            }
        }

        /// Ends the job when this value is gone, also when Zerux crashed.
        pub fn end_with_us(&self) -> io::Result<()> {
            // SAFETY: limits of zeros are none; the handle is open while `self` is, and the call
            // copies what it is given.
            let set = unsafe {
                let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
                limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                SetInformationJobObject(self.0.as_raw_handle(), JobObjectExtendedLimitInformation, (&raw const limits).cast(), size_of_val(&limits) as u32)
            };
            if set == 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
        }

        pub fn signal(&self, _: Signal) {
            // SAFETY: the handle is open while `self` is.
            unsafe { TerminateJobObject(self.0.as_raw_handle(), 1) };
        }
    }

    pub struct Running {
        pub pid: u32,
        pub parent: u32,
        pub name: String,
    }

    /// Every running process.
    pub fn running() -> Vec<Running> {
        let mut found = Vec::new();
        // SAFETY: the entry is a plain struct with its size set, and the handle is closed once.
        unsafe {
            let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snapshot == INVALID_HANDLE_VALUE {
                return found;
            }
            let mut entry: PROCESSENTRY32W = std::mem::zeroed();
            entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
            let mut more = Process32FirstW(snapshot, &mut entry);
            while more != 0 {
                let end = entry.szExeFile.iter().position(|unit| *unit == 0).unwrap_or(entry.szExeFile.len());
                found.push(Running { pid: entry.th32ProcessID, parent: entry.th32ParentProcessID, name: String::from_utf16_lossy(&entry.szExeFile[..end]) });
                more = Process32NextW(snapshot, &mut entry);
            }
            CloseHandle(snapshot);
        }
        // Windows keeps the number of a parent that ended, which another process may have by now:
        // only one that runs, and began first, is the parent.
        let started: HashMap<u32, u64> = found.iter().filter_map(|process| Some((process.pid, started(process.pid)?))).collect();
        for process in &mut found {
            let is_parent = started.get(&process.parent).zip(started.get(&process.pid)).is_some_and(|(parent, own)| parent <= own);
            if !is_parent {
                process.parent = 0;
            }
        }
        found
    }

    /// When the process began, on a clock of Windows' own.
    fn started(pid: u32) -> Option<u64> {
        // SAFETY: the times are written whole when the call succeeds; the handle is closed once.
        unsafe {
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if process.is_null() {
                return None;
            }
            let mut times: [FILETIME; 4] = std::mem::zeroed();
            let [created, exited, kernel, user] = &mut times;
            let read = GetProcessTimes(process, created, exited, kernel, user);
            CloseHandle(process);
            (read != 0).then(|| u64::from(times[0].dwHighDateTime) << 32 | u64::from(times[0].dwLowDateTime))
        }
    }

    /// Ends the process `pid`.
    pub fn signal(pid: u32, _: Signal) -> io::Result<()> {
        if pid <= 4 {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        // SAFETY: plain numbers; the handle is closed once.
        unsafe {
            let process = OpenProcess(PROCESS_TERMINATE, 0, pid);
            if process.is_null() {
                return Err(io::Error::last_os_error());
            }
            let ended = TerminateProcess(process, 1);
            let error = io::Error::last_os_error();
            CloseHandle(process);
            if ended == 0 { Err(error) } else { Ok(()) }
        }
    }

    pub fn parents() -> io::Result<Vec<(u32, u32)>> {
        Ok(running().into_iter().map(|process| (process.pid, process.parent)).collect())
    }

    /// Ends the process `leader` and all it started.
    pub fn signal_group(leader: u32, signal: Signal) -> io::Result<()> {
        let family = super::family(&[leader])?;
        let Some((leader, started)) = family.split_first() else { return Err(io::Error::from_raw_os_error(ERROR_INVALID_PARAMETER as i32)) };
        let ended = self::signal(*leader, signal);
        for pid in started {
            let _ = self::signal(*pid, signal);
        }
        ended
    }

    /// Whether the error says the process is gone already.
    pub fn is_gone(error: &io::Error) -> bool {
        // What Windows says when no process has the id.
        error.raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32)
    }

    /// The shell that comes with Git for Windows. The `bash.exe` of Windows itself is WSL's.
    pub fn git_bash() -> Option<PathBuf> {
        let path = std::env::var_os("PATH").unwrap_or_default();
        let beside_git = std::env::split_paths(&path).filter(|folder| folder.join("git.exe").is_file()).flat_map(|folder| folder.ancestors().skip(1).take(2).map(|root| root.to_owned()).collect::<Vec<_>>());
        let installed = ["ProgramFiles", "ProgramW6432"].into_iter().filter_map(std::env::var_os).map(|folder| PathBuf::from(folder).join("Git"));
        let own = std::env::var_os("LOCALAPPDATA").map(|folder| PathBuf::from(folder).join("Programs/Git"));
        beside_git.chain(installed).chain(own).map(|root| root.join("bin").join("bash.exe")).find(|bash| bash.is_file())
    }

    /// Puts Git on our `PATH`, which is from before it was installed.
    pub fn learn_git() {
        let path = std::env::var_os("PATH").unwrap_or_default();
        if std::env::split_paths(&path).any(|folder| folder.join("git.exe").is_file()) {
            return;
        }
        let Some(folder) = git_bash().and_then(|bash| Some(bash.parent()?.parent()?.join("cmd"))) else { return };
        if let Ok(path) = std::env::join_paths(std::env::split_paths(&path).chain([folder])) {
            // SAFETY: Windows itself guards the environment against use from several threads.
            unsafe { std::env::set_var("PATH", path) };
        }
    }
}

pub use system::*;

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn programs_do_not_get_the_libraries_of_an_app_image() {
        let set = [("PATH", "/tmp/.mount_Z/usr/bin:/usr/bin"), ("LD_LIBRARY_PATH", "/tmp/.mount_Z/usr/lib"), ("LANG", "C"), ("GTK_THEME", "Adwaita"), ("OTHER", "/tmp/.mount_Zz/a")];
        let changed = without(Path::new("/tmp/.mount_Z"), set.into_iter().map(|(name, value)| (name.into(), value.into())));
        assert_eq!(changed, [("PATH".into(), Some("/usr/bin".into())), ("LD_LIBRARY_PATH".into(), None), ("GTK_THEME".into(), None)]);
    }

    #[test]
    fn a_process_goes_with_all_it_started() {
        let listing = [(1, 0), (10, 1), (11, 10), (12, 11), (20, 1), (21, 20)];
        assert_eq!(tree(&listing, &[10]), [10, 11, 12]);
        assert_eq!(tree(&listing, &[99]), Vec::<u32>::new());
    }
}
