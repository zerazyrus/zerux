//! What the file system does differently on each system: who may read a file, links, a file's
//! identity and its times.

use std::fs::{File, Metadata, OpenOptions};
use std::io;
use std::path::Path;

#[cfg(unix)]
mod system {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};

    use super::*;

    /// Options that make a file only the user can read.
    pub fn private(options: &mut OpenOptions) -> &mut OpenOptions {
        options.mode(0o600)
    }

    /// Takes a file or folder that exists already from everyone but the user.
    pub fn make_private(path: &Path) -> io::Result<()> {
        let mode = if path.is_dir() { 0o700 } else { 0o600 };
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
    }

    pub fn create_private_dir(path: &Path) -> io::Result<()> {
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(path)?;
        make_private(path)
    }

    pub fn is_executable(path: &Path) -> bool {
        std::fs::metadata(path).is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
    }

    pub fn make_executable(path: &Path) -> io::Result<()> {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
    }

    /// Refuses a link in the last place of the path, and does not wait on a pipe.
    pub fn no_follow(options: &mut OpenOptions) -> &mut OpenOptions {
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
    }

    /// The volume and number of an open file: the same as long as it is the same file.
    pub fn identity(file: &File) -> io::Result<(u64, u64)> {
        file.metadata().map(|meta| (meta.dev(), meta.ino()))
    }

    /// [`identity`] without opening the file; on Windows only its time of creation.
    pub fn number(meta: &Metadata) -> u64 {
        meta.ino()
    }

    pub fn volume(meta: &Metadata) -> String {
        format!("{}:{}", meta.dev(), meta.ino())
    }

    /// Moves whenever the file is edited or replaced.
    pub fn revision(meta: &Metadata) -> String {
        format!("{}:{}:{}:{}.{:09}:{}.{:09}", meta.dev(), meta.ino(), meta.size(), meta.mtime(), meta.mtime_nsec(), meta.ctime(), meta.ctime_nsec())
    }

    /// Bytes the file takes on disk and no other name keeps.
    pub fn own_bytes(meta: &Metadata) -> u64 {
        if meta.nlink() == 1 { meta.blocks() * 512 } else { 0 }
    }

    pub fn symlink(target: &Path, link: &Path) -> io::Result<()> {
        std::os::unix::fs::symlink(target, link)
    }

    pub fn remove_link(link: &Path) -> io::Result<()> {
        std::fs::remove_file(link)
    }

    /// Whether `read_link` failed since what is there is no link.
    pub fn says_no_link(error: &io::Error) -> bool {
        error.kind() == io::ErrorKind::InvalidInput
    }

    /// Free and total bytes of the volume `path` is on.
    pub fn disk_space(path: &Path) -> Option<(u64, u64)> {
        let path = std::ffi::CString::new(std::os::unix::ffi::OsStrExt::as_bytes(path.as_os_str())).ok()?;
        let mut stats = std::mem::MaybeUninit::<libc::statvfs>::uninit();
        // SAFETY: `path` ends in a NUL and `stats` is written whole when the call returns 0.
        let stats = unsafe { (libc::statvfs(path.as_ptr(), stats.as_mut_ptr()) == 0).then(|| stats.assume_init()) }?;
        #[allow(clippy::unnecessary_cast, clippy::useless_conversion)] // Widths differ between systems.
        let bytes = |blocks: u64| blocks * stats.f_frsize as u64;
        #[allow(clippy::useless_conversion)]
        Some((bytes(stats.f_bavail.into()), bytes(stats.f_blocks.into())))
    }
}

/// The app's data lies in the user's profile, whose access list already keeps other users out;
/// files made there take it over.
#[cfg(windows)]
mod system {
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use std::os::windows::io::AsRawHandle;

    use windows_sys::Win32::Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION, FILE_FLAG_OPEN_REPARSE_POINT, GetDiskFreeSpaceExW, GetFileInformationByHandle};
    use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};

    use super::*;

    /// ERROR_PRIVILEGE_NOT_HELD
    const NOT_PERMITTED: i32 = 1314;

    pub fn private(options: &mut OpenOptions) -> &mut OpenOptions {
        options
    }

    pub fn make_private(_: &Path) -> io::Result<()> {
        Ok(())
    }

    pub fn create_private_dir(path: &Path) -> io::Result<()> {
        std::fs::create_dir_all(path)
    }

    pub fn is_executable(path: &Path) -> bool {
        path.is_file()
    }

    pub fn make_executable(_: &Path) -> io::Result<()> {
        Ok(())
    }

    /// Opens a link in the last place of the path itself, which then is no regular file.
    pub fn no_follow(options: &mut OpenOptions) -> &mut OpenOptions {
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
    }

    /// The volume and number of an open file: the same as long as it is the same file.
    pub fn identity(file: &File) -> io::Result<(u64, u64)> {
        // SAFETY: the handle is open, and the struct is written whole when the call succeeds.
        unsafe {
            let mut info: BY_HANDLE_FILE_INFORMATION = std::mem::zeroed();
            if GetFileInformationByHandle(file.as_raw_handle(), &mut info) == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok((info.dwVolumeSerialNumber.into(), u64::from(info.nFileIndexHigh) << 32 | u64::from(info.nFileIndexLow)))
        }
    }

    pub fn number(meta: &Metadata) -> u64 {
        meta.creation_time()
    }

    pub fn volume(meta: &Metadata) -> String {
        meta.creation_time().to_string()
    }

    /// Moves whenever the file is edited or replaced.
    pub fn revision(meta: &Metadata) -> String {
        format!("{}:{}:{}", meta.creation_time(), meta.file_size(), meta.last_write_time())
    }

    pub fn own_bytes(meta: &Metadata) -> u64 {
        meta.file_size()
    }

    /// Making a link takes Developer Mode; a folder gets a junction without it.
    pub fn symlink(target: &Path, link: &Path) -> io::Result<()> {
        use std::os::windows::fs::{symlink_dir, symlink_file};
        let is_dir = target.is_dir();
        match if is_dir { symlink_dir(target, link) } else { symlink_file(target, link) } {
            Err(error) if error.raw_os_error() == Some(NOT_PERMITTED) && is_dir => junction::create(target, link),
            Err(error) if error.raw_os_error() == Some(NOT_PERMITTED) => Err(io::Error::new(io::ErrorKind::PermissionDenied, "Windows links files only with Developer Mode on. Turn it on in the Windows settings, under System > For developers.")),
            made => made,
        }
    }

    pub fn remove_link(link: &Path) -> io::Result<()> {
        std::fs::remove_file(link).or_else(|_| std::fs::remove_dir(link))
    }

    /// Whether `read_link` failed since what is there is no link.
    pub fn says_no_link(error: &io::Error) -> bool {
        // ERROR_NOT_A_REPARSE_POINT
        error.raw_os_error() == Some(4390)
    }

    pub struct PowerStatus {
        pub has_battery: bool,
        pub on_battery: bool,
        pub saver: bool,
    }

    pub fn power() -> Option<PowerStatus> {
        const NO_BATTERY: u8 = 128;
        const UNKNOWN: u8 = 255;
        // SAFETY: the struct is plain numbers, written whole when the call succeeds.
        let status = unsafe {
            let mut status: SYSTEM_POWER_STATUS = std::mem::zeroed();
            (GetSystemPowerStatus(&mut status) != 0).then_some(status)
        }?;
        let has_battery = status.BatteryFlag != UNKNOWN && status.BatteryFlag & NO_BATTERY == 0;
        Some(PowerStatus { has_battery, on_battery: has_battery && status.ACLineStatus == 0, saver: status.SystemStatusFlag == 1 })
    }

    /// Free and total bytes of the volume `path` is on.
    pub fn disk_space(path: &Path) -> Option<(u64, u64)> {
        let path: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        let (mut free, mut total) = (0, 0);
        // SAFETY: `path` ends in a NUL and the numbers outlive the call.
        (unsafe { GetDiskFreeSpaceExW(path.as_ptr(), &mut free, &mut total, std::ptr::null_mut()) } != 0).then_some((free, total))
    }
}

pub use system::*;

/// Replaces a file in one step with one only the user can read.
pub fn write_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    use std::io::Write;
    let staged = path.with_extension("tmp");
    let mut file = private(OpenOptions::new().write(true).create(true).truncate(true)).open(&staged)?;
    // A file left by a crash keeps its old mode.
    make_private(&staged)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    std::fs::rename(&staged, path)
}

/// When the file was last written, in milliseconds since 1970.
pub fn modified_ms(meta: &Metadata) -> i64 {
    let since = |at: std::time::SystemTime| at.duration_since(std::time::UNIX_EPOCH).ok();
    meta.modified().ok().and_then(since).map_or(0, |at| at.as_millis() as i64)
}
