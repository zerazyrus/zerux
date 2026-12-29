//! `sftp-profile-editing.ts`.

use crate::ignore::js_trim;
use crate::types::{SftpConnectionProfile, SftpWorkspaceConnections, SshTarget};
use crate::vscode_json::normalize_remote_path;

pub fn active_sftp_profile(connections: &SftpWorkspaceConnections) -> &SftpConnectionProfile {
    connections
        .profiles
        .iter()
        .find(|p| p.name == connections.active_profile)
        .unwrap_or(&connections.profiles[0])
}

fn require_profile(connections: Option<&SftpWorkspaceConnections>, name: &str) -> Result<(), String> {
    if connections.is_some_and(|c| c.profiles.iter().any(|p| p.name == name)) {
        Ok(())
    } else {
        Err(format!("No SFTP profile \"{name}\""))
    }
}

pub fn with_active_sftp_profile(connections: Option<&SftpWorkspaceConnections>, name: &str) -> Result<SftpWorkspaceConnections, String> {
    require_profile(connections, name)?;
    let mut next = connections.cloned().expect("checked");
    next.active_profile = name.to_owned();
    Ok(next)
}

/// Adds (previous_name None) or replaces a profile from the connection form, validated and normalized.
pub fn with_saved_sftp_profile(
    connections: Option<&SftpWorkspaceConnections>,
    previous_name: Option<&str>,
    profile: &SftpConnectionProfile,
    targets: &[SshTarget],
) -> Result<SftpWorkspaceConnections, String> {
    if let Some(previous) = previous_name {
        require_profile(connections, previous)?;
    }
    let existing: &[SftpConnectionProfile] = connections.map_or(&[], |c| &c.profiles);
    let name = js_trim(&profile.name).to_owned();
    if name.is_empty() {
        return Err("Profile name is required".into());
    }
    if existing.iter().any(|other| other.name == name && Some(other.name.as_str()) != previous_name) {
        return Err(format!("A profile named \"{name}\" already exists"));
    }
    if !targets.iter().any(|t| t.id == profile.ssh_target_id) {
        return Err("Choose an SSH host".into());
    }
    let remote_path = js_trim(&profile.remote_path);
    if !remote_path.starts_with('/') {
        return Err("Remote path must be absolute, e.g. /var/www/site".into());
    }
    let terminal_command = profile.terminal_command.as_deref().map(js_trim).filter(|s| !s.is_empty());
    let mut ignore: Vec<String> = Vec::new();
    for pattern in &profile.ignore {
        let trimmed = js_trim(pattern);
        if !trimmed.is_empty() && !ignore.iter().any(|p| p == trimmed) {
            ignore.push(trimmed.to_owned());
        }
    }
    let cleaned = SftpConnectionProfile {
        name,
        ssh_target_id: profile.ssh_target_id.clone(),
        remote_path: normalize_remote_path(remote_path),
        upload_on_save: profile.upload_on_save,
        ignore,
        terminal_command: terminal_command.map(str::to_owned),
        sudo: (profile.sudo == Some(true)).then_some(true),
    };
    let active_profile = match connections {
        Some(c) if Some(c.active_profile.as_str()) != previous_name => c.active_profile.clone(),
        _ => cleaned.name.clone(),
    };
    let profiles = match previous_name {
        None => existing.iter().cloned().chain([cleaned]).collect(),
        Some(previous) => existing
            .iter()
            .map(|entry| if entry.name == previous { cleaned.clone() } else { entry.clone() })
            .collect(),
    };
    Ok(SftpWorkspaceConnections { active_profile, profiles })
}

/// None once the last profile is gone, which removes the workspace's config.
pub fn without_sftp_profile(connections: Option<&SftpWorkspaceConnections>, name: &str) -> Result<Option<SftpWorkspaceConnections>, String> {
    require_profile(connections, name)?;
    let connections = connections.expect("checked");
    let profiles: Vec<_> = connections.profiles.iter().filter(|p| p.name != name).cloned().collect();
    if profiles.is_empty() {
        return Ok(None);
    }
    let active_profile = if profiles.iter().any(|p| p.name == connections.active_profile) {
        connections.active_profile.clone()
    } else {
        profiles[0].name.clone()
    };
    Ok(Some(SftpWorkspaceConnections { active_profile, profiles }))
}
