import { thrownErrorMessage } from "@zerux/client-runtime/errors";
import { projectPanelPath } from "@zerux/client-runtime/project-entry-path";
import { executeAtomQuery, squashAtomCommandFailure } from "@zerux/client-runtime/state/runtime";
import { useGT, useMessages } from "gt-react";
import { CloudDownload, CloudUpload, RefreshCw } from "lucide-react";
import { useState } from "react";

import { appAtomRegistry } from "~/rpc/atomRegistry";
import { projectEnvironment } from "~/state/projects";
import { CompareDialog, type CompareVersions } from "../compare";
import { sftpDownloadLocal, sftpUpload } from "./sftp-actions";
import { callSftp, sftpKey, useSftpStore, type SftpWorkspace } from "./sftp-store";
import { SftpToolbarButton as ToolbarButton } from "./sftp-toolbar-button";
import type { SftpRemoteFile } from "./sftp-types";

/** The server's copy (left) against the local file (right). */
export function SftpCompareDialog({
  workspace,
  localPath,
  onClose,
}: {
  workspace: SftpWorkspace;
  localPath: string;
  onClose: () => void;
}) {
  const gt = useGT();
  const m = useMessages();
  const [reading, setReading] = useState(0);
  const [versions, setVersions] = useState<CompareVersions | null>(null);
  const profile = useSftpStore((store) => {
    const state = store.states[sftpKey(workspace)];
    return state?.status === "ok" ? state.summary.activeProfile : null;
  });
  const relativePath = localPath.slice(workspace.workspacePath.length).replace(/^[\\/]/, "");

  const readLocal = async (): Promise<string | null> => {
    const result = await executeAtomQuery(
      appAtomRegistry,
      projectEnvironment.readFile({
        environmentId: workspace.environmentId,
        input: {
          cwd: workspace.workspacePath,
          relativePath: projectPanelPath(relativePath),
          // A file that is only on the server still compares, against nothing.
          allowMissing: true,
        },
      }),
      { refresh: true, reportFailure: false },
    );
    if (result._tag === "Failure") {
      const error = squashAtomCommandFailure(result);
      throw new Error(thrownErrorMessage(error, m) ?? gt`Could not read the local file.`);
    }
    if (result.value.exists === false) return null;
    if (result.value.truncated) throw new Error(gt`This file is too large to compare.`);
    return result.value.contents;
  };
  const load = async (): Promise<CompareVersions> => {
    const [remote, local] = await Promise.all([
      callSftp<SftpRemoteFile>(workspace, "readRemoteFile", { localPath }),
      readLocal(),
    ]);
    const read = { before: remote.exists ? remote.content : null, after: local };
    setVersions(read);
    return read;
  };
  const reload = () => {
    setVersions(null);
    setReading((count) => count + 1);
  };

  return (
    <CompareDialog
      target={{
        path: relativePath,
        sides: profile === null ? gt`Server ↔ Local` : gt`Server (${{ profile }}) ↔ Local`,
        key: String(reading),
        load,
        actions: (
          <>
            {versions?.before === null && (
              <span className="shrink-0 text-xs text-muted-foreground">{gt`Not on server`}</span>
            )}
            {versions?.after === null && (
              <span className="shrink-0 text-xs text-muted-foreground">
                {gt`Not on this computer`}
              </span>
            )}
            <ToolbarButton
              label={gt`Upload local copy`}
              onClick={() => void sftpUpload(workspace, localPath).then(reload)}
            >
              <CloudUpload className="size-3" />
            </ToolbarButton>
            <ToolbarButton
              label={gt`Download server copy`}
              onClick={() => void sftpDownloadLocal(workspace, localPath).then(reload)}
            >
              <CloudDownload className="size-3" />
            </ToolbarButton>
            {/* Otherwise the dialog focuses the upload, one Enter away from replacing the file. */}
            <ToolbarButton label={gt`Refresh`} autoFocus onClick={reload}>
              <RefreshCw className="size-3" />
            </ToolbarButton>
          </>
        ),
      }}
      onClose={onClose}
    />
  );
}
