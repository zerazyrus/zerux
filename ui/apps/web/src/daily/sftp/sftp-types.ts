/** Prefilled for new profiles. */
export const DEFAULT_SFTP_IGNORE = [".vscode", ".git", ".DS_Store"];

/** Remote command the SSH terminal runs when a profile sets none; the server fills in the path. */
export const DEFAULT_SFTP_TERMINAL_COMMAND = 'cd "${remotePath}"; exec $SHELL -l';

/** One server folder a project syncs with. */
export interface SftpConnectionProfile {
  name: string;
  sshTargetId: string;
  /** Absolute posix path. */
  remotePath: string;
  uploadOnSave: boolean;
  /** Globs relative to the project's folder. */
  ignore: string[];
  terminalCommand?: string;
  /** Writes go through `sudo su root` with the login user's password. */
  sudo?: boolean;
}

export interface SftpWorkspaceConnections {
  activeProfile: string;
  profiles: SftpConnectionProfile[];
}

/** Markers in a rejected upload's message: the sudo password must be entered, then retried. */
export const SFTP_SUDO_PASSWORD_REQUIRED = "zerux-sftp-sudo-password-required";
export const SFTP_SUDO_PASSWORD_WRONG = "zerux-sftp-sudo-password-wrong";

/** The active profile, as the panel shows it. */
export interface SftpWorkspaceSummary {
  profiles: string[];
  activeProfile: string;
  sshTargetId: string;
  /** Null when that SSH host was removed. */
  hostLabel: string | null;
  /** Where the connection goes after alias resolution, e.g. `deploy@example.com:22`. */
  endpoint: string | null;
  endpointError: string | null;
  remotePath: string;
  /** Local folder mapped to remotePath. */
  localRoot: string;
  uploadOnSave: boolean;
}

export type SftpConfigState =
  | { status: "missing"; hasVsCodeConfig: boolean }
  | { status: "invalid"; error: string }
  | {
      status: "ok";
      summary: SftpWorkspaceSummary;
      connections: SftpWorkspaceConnections;
      hasVsCodeConfig: boolean;
    };

export interface SftpRemoteEntry {
  name: string;
  /** Absolute remote path. */
  path: string;
  isDirectory: boolean;
  size: number;
  mtimeMs: number;
}

export interface SftpTransferResult {
  files: number;
  directories: number;
  /** Entries left out by the `ignore` patterns. */
  ignored: number;
  bytes: number;
  localPath: string;
  remotePath: string;
}

export interface SftpRemoteFile {
  remotePath: string;
  /** False when the server has no file at the mapped path; content is then empty. */
  exists: boolean;
  content: string;
}

export interface SftpVsCodeImportResult {
  workspacePath: string;
  profiles: string[];
  hostsCreated: string[];
  hostsReused: string[];
  /** Hosts whose sftp.json used a password or passphrase, which is not copied. */
  hostsNeedingCredentials: string[];
  skipped: { profile: string; reason: string }[];
}

export interface SftpVsCodeImportAllResult {
  imported: SftpVsCodeImportResult[];
  /** Projects with sftp.json that already had a connection here. */
  alreadyConfigured: string[];
  failed: { workspacePath: string; error: string }[];
}

export interface SftpAppImportResult {
  /** Folders whose connections were added. */
  imported: string[];
  alreadyConfigured: string[];
  /** Labels of the SSH hosts added with them. */
  hosts: string[];
}

export interface SshTargetInput {
  label: string;
  configHost: string;
  host: string;
  port: number;
  username: string;
  identityFile?: string;
  /** `ssh-config` hosts connect by their alias, so the config file decides the rest. */
  source: "manual" | "ssh-config";
}

export interface SshTarget extends Omit<SshTargetInput, "configHost" | "source"> {
  id: string;
  configHost?: string;
}

export interface SshAliasRoute {
  host: string;
  port: number;
  username: string;
}
