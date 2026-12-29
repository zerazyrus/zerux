import type { EnvironmentId } from "@zerux/contracts/baseSchemas";
import { getMessages, msg, part, plural } from "gt-react";

import { joinHostPath } from "~/components/files/filePath";
import { getProjectFileQueryAtom } from "~/components/files/projectFilesQueryState";
import type { MessageResolver } from "~/i18n/messages";
import { useRightPanelStore } from "~/rightPanelStore";
import { appAtomRegistry } from "~/rpc/atomRegistry";
import { projectEntryPath } from "@zerux/client-runtime/project-entry-path";
import { isHostPath, isSameOrInsideProjectPath } from "@zerux/shared/path";
import { failureText } from "../call";
import { toast } from "../toast";
// Loads with the file editor, to know which file was shown before the SFTP panel first opens.
import "./sftp-active-file";
import {
  callSftp,
  ensureSftpState,
  findSftpWorkspace,
  sftpKey,
  useSftpStore,
  type SftpWorkspace,
} from "./sftp-store";
import {
  SFTP_SUDO_PASSWORD_REQUIRED,
  SFTP_SUDO_PASSWORD_WRONG,
  type SftpTransferResult,
} from "./sftp-types";

export function sftpErrorText(error: unknown): string {
  // Sudo markers are for code.
  return failureText(error).replace(/ \(zerux-sftp-sudo-[a-z-]+\)$/, "");
}

/** The user closed the sudo password dialog; the upload stops without an error toast. */
class SftpSudoCancelled extends Error {}

/** Workspaces whose user closed the password dialog, so saving does not open it again. */
const sudoDeclined = new Set<string>();

/** Runs an upload; when the server needs the sudo password, asks for it once and retries. */
async function withSudoPassword<T>(workspace: SftpWorkspace, run: () => Promise<T>): Promise<T> {
  try {
    return await run();
  } catch (error) {
    const message = failureText(error);
    const wrong = message.includes(SFTP_SUDO_PASSWORD_WRONG);
    if (!wrong && !message.includes(SFTP_SUDO_PASSWORD_REQUIRED)) throw error;
    const state = await ensureSftpState(workspace);
    const account =
      state.status === "ok"
        ? (state.summary.endpoint?.replace(/:\d+$/, "") ?? state.summary.hostLabel ?? "")
        : "";
    const { promptSudoPassword } = await import("./sftp-dialogs");
    const password = await promptSudoPassword(account, wrong);
    if (password === null) {
      sudoDeclined.add(sftpKey(workspace));
      throw new SftpSudoCancelled();
    }
    sudoDeclined.delete(sftpKey(workspace));
    await callSftp(workspace, "setSudoPassword", { password });
    return run();
  }
}

export function pathName(path: string): string {
  return path.split(/[\\/]/).findLast(Boolean) ?? path;
}

function serverName(workspace: SftpWorkspace, m: MessageResolver): string {
  const state = useSftpStore.getState().states[sftpKey(workspace)];
  return state?.status === "ok"
    ? m(msg`server (${{ profile: state.summary.activeProfile }})`)
    : m(msg({ context: "noun, the SFTP server" })`server`);
}

async function runTransfer(
  workspace: SftpWorkspace,
  kind: "upload" | "download",
  name: string,
  run: () => Promise<SftpTransferResult>,
): Promise<SftpTransferResult | null> {
  const m = await getMessages();
  const server = serverName(workspace, m);
  const id = toast.loading(
    kind === "upload"
      ? m(msg`Uploading ${{ name }} to ${{ server }}…`)
      : m(msg`Downloading ${{ name }} from ${{ server }}…`),
  );
  try {
    const result = await run();
    const { files: count, ignored } = result;
    const path = kind === "upload" ? result.remotePath : result.localPath;
    toast.success(
      kind === "upload"
        ? m(
            msg`${plural({ count }, { one: part`Uploaded ${{ count }} file to ${{ server }}`, other: part`Uploaded ${{ count }} files to ${{ server }}` })}`,
          )
        : m(
            msg`${plural({ count }, { one: part`Downloaded ${{ count }} file from ${{ server }}`, other: part`Downloaded ${{ count }} files from ${{ server }}` })}`,
          ),
      { id, description: ignored > 0 ? m(msg`${{ path }} · ${{ ignored }} ignored`) : path },
    );
    return result;
  } catch (error) {
    if (error instanceof SftpSudoCancelled) {
      toast.dismiss(id);
      return null;
    }
    toast.error(kind === "upload" ? m(msg("Upload failed")) : m(msg("Download failed")), {
      id,
      description: sftpErrorText(error),
    });
    return null;
  }
}

export function sftpUpload(workspace: SftpWorkspace, localPath: string): Promise<unknown> {
  return runTransfer(workspace, "upload", pathName(localPath), () =>
    withSudoPassword(workspace, () => callSftp(workspace, "upload", { localPath })),
  );
}

/** Reads the open files again that a download replaced; the server announces only agents' edits. */
function refreshOpenFiles({ environmentId, workspacePath }: SftpWorkspace, downloaded: string) {
  const open = new Set(
    Object.values(useRightPanelStore.getState().byThreadKey).flatMap(({ surfaces }) =>
      surfaces.flatMap((surface) => (surface.kind === "file" ? [surface.relativePath] : [])),
    ),
  );
  for (const path of open) {
    if (isHostPath(path)) continue;
    if (isSameOrInsideProjectPath(downloaded, joinHostPath(workspacePath, projectEntryPath(path))))
      appAtomRegistry.refresh(getProjectFileQueryAtom(environmentId, workspacePath, path));
  }
}

async function download(
  workspace: SftpWorkspace,
  action: "downloadLocal" | "downloadRemote",
  request: { localPath: string } | { remotePath: string },
): Promise<void> {
  const name = pathName("localPath" in request ? request.localPath : request.remotePath);
  const result = await runTransfer(workspace, "download", name, () =>
    callSftp(workspace, action, request),
  );
  if (result) refreshOpenFiles(workspace, result.localPath);
}

/** Overwrites the local file or folder with the server copy. */
export const sftpDownloadLocal = (workspace: SftpWorkspace, localPath: string) =>
  download(workspace, "downloadLocal", { localPath });

export const sftpDownloadRemote = (workspace: SftpWorkspace, remotePath: string) =>
  download(workspace, "downloadRemote", { remotePath });

/** Compares the server's copy with the local file. */
export async function openSftpCompare(workspace: SftpWorkspace, localPath: string): Promise<void> {
  const { showSftpCompare } = await import("./sftp-dialogs");
  showSftpCompare(workspace, localPath);
}

async function uploadOnSave(workspace: SftpWorkspace, localPath: string): Promise<void> {
  const upload = () =>
    callSftp<SftpTransferResult | null>(workspace, "uploadOnSave", { localPath });
  // Files save themselves while the user types, so each one keeps a single toast.
  const id = `sftp-upload-on-save:${sftpKey(workspace)}:${localPath}`;
  try {
    const result = sudoDeclined.has(sftpKey(workspace))
      ? await upload()
      : await withSudoPassword(workspace, upload);
    if (!result) return;
    const m = await getMessages();
    const [name, server] = [pathName(localPath), serverName(workspace, m)];
    toast.success(m(msg`Uploaded ${{ name }} to ${{ server }}`), {
      id,
      description: result.remotePath,
    });
  } catch (error) {
    if (error instanceof SftpSudoCancelled) return;
    const m = await getMessages();
    toast.error(m(msg("Upload on save failed")), { id, description: sftpErrorText(error) });
  }
}

/** Files being uploaded after a save, and whether each was saved again meanwhile. */
const savedUploads = new Map<string, { again: boolean }>();

/** Uploads a file that was just saved, when the project's active profile asks for it. */
export async function uploadSavedFile({
  environmentId,
  cwd,
  relativePath,
}: {
  readonly environmentId: EnvironmentId;
  readonly cwd: string;
  readonly relativePath: string;
}): Promise<void> {
  // A file outside the project has no place on the server.
  const workspace = isHostPath(relativePath) ? null : findSftpWorkspace(environmentId, cwd);
  if (!workspace) return;
  const state = await ensureSftpState(workspace);
  if (state.status !== "ok" || !state.summary.uploadOnSave) return;
  const localPath = joinHostPath(cwd, projectEntryPath(relativePath));
  const key = `${sftpKey(workspace)}\0${localPath}`;
  const running = savedUploads.get(key);
  // Two uploads of one file at once could leave the older text on the server.
  if (running) {
    running.again = true;
    return;
  }
  const upload = { again: false };
  savedUploads.set(key, upload);
  do {
    upload.again = false;
    await uploadOnSave(workspace, localPath);
  } while (upload.again);
  savedUploads.delete(key);
}
