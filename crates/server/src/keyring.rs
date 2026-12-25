//! Secrets in the system's own store, under a service and an account, in the form Go's `keyring`
//! package keeps them: that is where some agents have their sign-in.

use std::ffi::OsString;

#[derive(Debug, PartialEq)]
pub enum Error {
    /// This computer has no such store; agents keep their sign-in in files then.
    None,
    Failed(String),
}

impl From<Error> for String {
    fn from(error: Error) -> String {
        match error {
            Error::None => "This computer has no keyring.".to_owned(),
            Error::Failed(message) => message,
        }
    }
}

/// Variables over the server's own, for the programs that reach the store.
pub type Env = [(String, OsString)];

pub use system::{delete, get};

/// Keeps `secret`, and makes sure that it is there after.
pub async fn set(env: &Env, service: &str, account: &str, secret: &str) -> Result<(), Error> {
    system::set(env, service, account, secret).await?;
    if get(env, service, account).await?.as_deref() == Some(secret) { Ok(()) } else { Err(Error::Failed("The system's keyring did not keep the sign-in.".to_owned())) }
}

#[cfg(unix)]
async fn run(env: &Env, program: &str, args: &[&str], input: &str) -> std::io::Result<std::process::Output> {
    use std::process::Stdio;
    use tokio::io::AsyncWriteExt;

    /// The system may ask the user to allow it.
    const WAIT: std::time::Duration = std::time::Duration::from_secs(60);
    let mut command = crate::process::background(program);
    command.args(args).envs(env.iter().map(|(name, value)| (name, value))).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    let mut child = command.spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(input.as_bytes()).await?;
    }
    tokio::time::timeout(WAIT, child.wait_with_output()).await.unwrap_or_else(|_| Err(std::io::ErrorKind::TimedOut.into()))
}

#[cfg(target_os = "macos")]
mod system {
    use base64::Engine;
    use base64::engine::general_purpose::STANDARD;

    use super::{Env, Error, run};

    const PROGRAM: &str = "/usr/bin/security";
    const PREFIX: &str = "go-keyring-base64:";
    /// The low byte of errSecItemNotFound.
    const NOT_FOUND: i32 = 44;
    /// `security -i` cuts a longer line.
    const MAX_LINE: usize = 4_096;

    /// What the program prints may hold the secret, so it is not repeated.
    fn failed(verb: &str) -> Error {
        Error::Failed(format!("macOS did not let Zerux {verb} the sign-in in your keychain. Unlock the keychain, or allow it when asked, then try again."))
    }

    pub async fn get(env: &Env, service: &str, account: &str) -> Result<Option<String>, Error> {
        let output = run(env, PROGRAM, &["find-generic-password", "-s", service, "-a", account, "-w"], "").await.map_err(|_| failed("read"))?;
        match output.status.code() {
            Some(0) => {}
            Some(NOT_FOUND) => return Ok(None),
            _ => return Err(failed("read")),
        }
        let text = String::from_utf8(output.stdout).map_err(|_| failed("read"))?;
        let text = text.trim_end_matches('\n');
        let Some(encoded) = text.strip_prefix(PREFIX) else { return Ok(Some(text.to_owned())) };
        STANDARD.decode(encoded).ok().and_then(|bytes| String::from_utf8(bytes).ok()).map(Some).ok_or_else(|| failed("read"))
    }

    pub async fn set(env: &Env, service: &str, account: &str, secret: &str) -> Result<(), Error> {
        // On stdin: other programs can see arguments.
        let line = format!("add-generic-password -U -s \"{service}\" -a \"{account}\" -w {PREFIX}{}\n", STANDARD.encode(secret));
        if line.len() > MAX_LINE {
            return Err(Error::Failed("This sign-in is too long for the macOS keychain command.".to_owned()));
        }
        match run(env, PROGRAM, &["-i"], &line).await {
            Ok(output) if output.status.success() => Ok(()),
            _ => Err(failed("save")),
        }
    }

    pub async fn delete(env: &Env, service: &str, account: &str) -> Result<(), Error> {
        match run(env, PROGRAM, &["delete-generic-password", "-s", service, "-a", account], "").await {
            Ok(output) if matches!(output.status.code(), Some(0 | NOT_FOUND)) => Ok(()),
            _ => Err(failed("remove")),
        }
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod system {
    use super::{Env, Error, run};

    const PROGRAM: &str = "secret-tool";

    async fn call(env: &Env, args: &[&str], input: &str) -> Result<Option<String>, Error> {
        let output = run(env, PROGRAM, args, input).await.map_err(|error| {
            Error::Failed(match error.kind() {
                std::io::ErrorKind::NotFound => "Zerux needs secret-tool to reach your keyring. Install libsecret-tools (libsecret on some systems), then try again.".to_owned(),
                _ => "Your keyring did not answer. Unlock it, then try again.".to_owned(),
            })
        })?;
        if output.status.success() {
            return String::from_utf8(output.stdout).map(Some).map_err(|_| Error::Failed("The sign-in in your keyring could not be read.".to_owned()));
        }
        let said = String::from_utf8_lossy(&output.stderr).to_lowercase();
        if said.trim().is_empty() {
            Ok(None)
        } else if said.contains("d-bus") || said.contains("dbus") || said.contains("org.freedesktop.secrets") {
            Err(Error::None)
        } else {
            Err(Error::Failed("Your keyring could not be used. Unlock it, then try again.".to_owned()))
        }
    }

    pub async fn get(env: &Env, service: &str, account: &str) -> Result<Option<String>, Error> {
        Ok(call(env, &["lookup", "service", service, "username", account], "").await?.filter(|secret| !secret.is_empty()))
    }

    pub async fn set(env: &Env, service: &str, account: &str, secret: &str) -> Result<(), Error> {
        let label = format!("--label=Password for '{account}' on '{service}'");
        call(env, &["store", &label, "service", service, "username", account], secret).await.map(drop)
    }

    pub async fn delete(env: &Env, service: &str, account: &str) -> Result<(), Error> {
        call(env, &["clear", "service", service, "username", account], "").await.map(drop)
    }
}

#[cfg(windows)]
mod system {
    use windows_sys::Win32::Foundation::{ERROR_NOT_FOUND, GetLastError};
    use windows_sys::Win32::Security::Credentials::{CRED_MAX_CREDENTIAL_BLOB_SIZE, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredFree, CredReadW, CredWriteW};

    use super::{Env, Error};

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain([0]).collect()
    }

    fn failed(verb: &str) -> Error {
        Error::Failed(format!("Windows could not {verb} the sign-in in the Credential Manager."))
    }

    pub async fn get(_: &Env, service: &str, account: &str) -> Result<Option<String>, Error> {
        let target = wide(&format!("{service}:{account}"));
        let mut found: *mut CREDENTIALW = std::ptr::null_mut();
        // SAFETY: `target` ends in a NUL; the credential is copied from before it is freed.
        let bytes = unsafe {
            if CredReadW(target.as_ptr(), CRED_TYPE_GENERIC, 0, &mut found) == 0 {
                return if GetLastError() == ERROR_NOT_FOUND { Ok(None) } else { Err(failed("read")) };
            }
            let blob = &*found;
            let bytes = if blob.CredentialBlobSize == 0 { Vec::new() } else { std::slice::from_raw_parts(blob.CredentialBlob, blob.CredentialBlobSize as usize).to_vec() };
            CredFree(found.cast());
            bytes
        };
        String::from_utf8(bytes).map(Some).map_err(|_| failed("read"))
    }

    pub async fn set(_: &Env, service: &str, account: &str, secret: &str) -> Result<(), Error> {
        if secret.len() > CRED_MAX_CREDENTIAL_BLOB_SIZE as usize {
            return Err(Error::Failed("This sign-in is too long for the Windows Credential Manager.".to_owned()));
        }
        let (mut target, mut user) = (wide(&format!("{service}:{account}")), wide(account));
        // SAFETY: a credential of zeros is valid, and what it points to outlives the call.
        let written = unsafe {
            let mut credential: CREDENTIALW = std::mem::zeroed();
            credential.Type = CRED_TYPE_GENERIC;
            credential.TargetName = target.as_mut_ptr();
            credential.UserName = user.as_mut_ptr();
            credential.CredentialBlobSize = secret.len() as u32;
            credential.CredentialBlob = secret.as_ptr().cast_mut();
            credential.Persist = CRED_PERSIST_LOCAL_MACHINE;
            CredWriteW(&credential, 0)
        };
        if written != 0 { Ok(()) } else { Err(failed("save")) }
    }

    pub async fn delete(_: &Env, service: &str, account: &str) -> Result<(), Error> {
        let target = wide(&format!("{service}:{account}"));
        // SAFETY: `target` ends in a NUL.
        let gone = unsafe { CredDeleteW(target.as_ptr(), CRED_TYPE_GENERIC, 0) != 0 || GetLastError() == ERROR_NOT_FOUND };
        if gone { Ok(()) } else { Err(failed("remove")) }
    }
}
