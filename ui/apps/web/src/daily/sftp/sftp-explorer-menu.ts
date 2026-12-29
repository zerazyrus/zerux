import type { EnvironmentId } from "@zerux/contracts/baseSchemas";
import type { ContextMenuItem } from "@zerux/contracts/ipc";
import { msg } from "gt-react";

import type { MessageResolver } from "~/i18n/messages";
import { openSftpCompare, sftpDownloadLocal, sftpUpload } from "./sftp-actions";
import {
  ensureSftpState,
  findSftpWorkspace,
  sftpKey,
  useSftpStore,
  type SftpWorkspace,
} from "./sftp-store";

const ACTIONS = {
  "sftp-upload": sftpUpload,
  "sftp-download": sftpDownloadLocal,
  "sftp-diff": openSftpCompare,
} as const;

type SftpMenuAction = keyof typeof ACTIONS;

/**
 * The folder's SFTP workspace, or null when its project has no connection. Does not wait: a first
 * call starts reading the connections, so call it before the menu is needed.
 */
export function readConnectedSftpWorkspace(
  environmentId: EnvironmentId,
  cwd: string,
): SftpWorkspace | null {
  const workspace = findSftpWorkspace(environmentId, cwd);
  if (!workspace) return null;
  void ensureSftpState(workspace);
  const state = useSftpStore.getState().states[sftpKey(workspace)];
  return state?.status === "ok" ? workspace : null;
}

export function sftpMenuItems(
  isDirectory: boolean,
  m: MessageResolver,
): ContextMenuItem<SftpMenuAction>[] {
  return [
    { id: "sftp-upload", label: m(msg("SFTP: Upload")), separatorBefore: true },
    { id: "sftp-download", label: m(msg("SFTP: Download")) },
    ...(isDirectory ? [] : [{ id: "sftp-diff" as const, label: m(msg("SFTP: Diff with Remote")) }]),
  ];
}

export const isSftpMenuAction = (id: string): id is SftpMenuAction => Object.hasOwn(ACTIONS, id);

export function runSftpMenuAction(
  id: SftpMenuAction,
  workspace: SftpWorkspace,
  localPath: string,
): void {
  void ACTIONS[id](workspace, localPath);
}
