//! Signals to the processes the server started.

/// Sends `signal` to the process `pid`.
pub fn signal(pid: u32, signal: i32) -> std::io::Result<()> {
    let pid = libc::pid_t::try_from(pid).ok().filter(|pid| *pid > 1).ok_or(std::io::ErrorKind::InvalidInput)?;
    // SAFETY: `kill` takes plain numbers and touches no memory of ours.
    if unsafe { libc::kill(pid, signal) } == 0 { Ok(()) } else { Err(std::io::Error::last_os_error()) }
}

/// Sends `signal` to every process of the group `group` leads.
pub fn signal_group(group: u32, signal: i32) {
    if let Some(group) = libc::pid_t::try_from(group).ok().filter(|group| *group > 1) {
        // SAFETY: as above.
        unsafe { libc::killpg(group, signal) };
    }
}
