//! `sftp-sudo-upload.ts`: uploads through temps in /tmp moved into place by `sudo su root`.

use crate::connection::{exec_with_stdin, SftpConnection};
use crate::sudo_command::{batch_sudo_ops, build_sudo_command, build_sudo_write_script, sudo_failure_error, sudo_password_required_error, SftpSudoError, SudoWriteOp, MAX_SUDO_SCRIPT_BYTES};
use crate::transfers::{fast_put, UploadPlan};
use crate::types::{TransferCounts, SFTP_SUDO_PASSWORD_WRONG};
use futures::TryStreamExt;
use rand::RngCore;
use std::collections::HashMap;
use std::sync::Mutex;

#[derive(Clone)]
struct RootWriteOp {
    op: SudoWriteOp,
    /// Local source and size for file ops.
    local: Option<(String, u64)>,
}

fn random_temp() -> String {
    let mut bytes = [0u8; 12];
    rand::rng().fill_bytes(&mut bytes);
    format!("/tmp/.zerux-{}", bytes.iter().map(|b| format!("{b:02x}")).collect::<String>())
}

/// Uploads a plan as root; the password only travels on the exec's stdin.
pub async fn upload_plan_as_root(connection: &SftpConnection, plan: &UploadPlan, password: &str, account: &str) -> Result<TransferCounts, SftpSudoError> {
    let plain = |message: String| SftpSudoError { message, code: None };
    let mut counts = TransferCounts { ignored: plan.ignored, ..Default::default() };
    let mut ops: Vec<RootWriteOp> = plan.directories.iter().map(|path| RootWriteOp { op: SudoWriteOp::Dir { path: path.clone() }, local: None }).collect();
    ops.extend(plan.files.iter().map(|file| RootWriteOp {
        op: SudoWriteOp::File { temp: random_temp(), path: file.remote.clone() },
        local: Some((file.local.clone(), file.size)),
    }));
    for batch in batch_sudo_ops(&ops, |op| &op.op, MAX_SUDO_SCRIPT_BYTES) {
        let files: Vec<(&str, &str)> = batch
            .iter()
            .filter_map(|op| match (&op.op, &op.local) {
                (SudoWriteOp::File { temp, .. }, Some((local, _))) => Some((local.as_str(), temp.as_str())),
                _ => None,
            })
            .collect();
        let attempt = async {
            futures::stream::iter(files.iter().map(Ok))
                .try_for_each_concurrent(4, |(local, temp)| async move { fast_put(&connection.sftp, local, temp, Some(0o600)).await })
                .await
                .map_err(plain)?;
            let script_ops: Vec<SudoWriteOp> = batch.iter().map(|op| op.op.clone()).collect();
            let (exit_code, stderr) = exec_with_stdin(connection, &build_sudo_command(&build_sudo_write_script(&script_ops)), &format!("{password}\n"))
                .await
                .map_err(plain)?;
            if exit_code != Some(0) {
                return Err(sudo_failure_error(exit_code, &stderr, account));
            }
            Ok(())
        };
        if let Err(error) = attempt.await {
            // The script removes its temps itself; this covers sudo refusing before the script ran.
            futures::future::join_all(files.iter().map(|(_, temp)| connection.sftp.remove_file(*temp))).await;
            return Err(error);
        }
        for op in &batch {
            match &op.local {
                None => counts.directories += 1,
                Some((_, size)) => {
                    counts.files += 1;
                    counts.bytes += size;
                }
            }
        }
    }
    Ok(counts)
}

/// Sudo passwords by SSH host id, in memory only: dropped when wrong and on dispose.
#[derive(Default)]
pub struct SftpSudoPasswords {
    by_target: Mutex<HashMap<String, String>>,
}

impl SftpSudoPasswords {
    pub fn set(&self, ssh_target_id: &str, password: &str) -> Result<(), String> {
        if password.is_empty() || password.contains(['\r', '\n']) {
            return Err("Enter the sudo password on one line".into());
        }
        self.by_target.lock().unwrap().insert(ssh_target_id.to_owned(), password.to_owned());
        Ok(())
    }

    pub fn clear(&self) {
        self.by_target.lock().unwrap().clear();
    }

    /// Uploads as root; rejects with a password marker when none is stored or it was wrong.
    pub async fn upload(&self, connection: &SftpConnection, plan: &UploadPlan, ssh_target_id: &str, endpoint_label: &str) -> Result<TransferCounts, String> {
        let account = regex::Regex::new(r":\d+$").unwrap().replace(endpoint_label, "").into_owned();
        let password = self.by_target.lock().unwrap().get(ssh_target_id).cloned();
        let Some(password) = password else { return Err(sudo_password_required_error(&account).message) };
        upload_plan_as_root(connection, plan, &password, &account).await.map_err(|error| {
            if error.code == Some(SFTP_SUDO_PASSWORD_WRONG) {
                self.by_target.lock().unwrap().remove(ssh_target_id);
            }
            error.message
        })
    }
}
