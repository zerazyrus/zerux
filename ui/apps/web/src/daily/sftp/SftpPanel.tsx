import {
  isAtomCommandInterrupted,
  squashAtomCommandFailure,
} from "@zerux/client-runtime/state/runtime";
import type { ScopedThreadRef } from "@zerux/contracts/environment";
import { useGT } from "gt-react";
import {
  CloudUpload,
  GitCompareArrows,
  Loader2,
  RefreshCw,
  ServerCog,
  SquareTerminal,
} from "lucide-react";
import { useState, type ReactNode } from "react";

import { useThreadTerminalActions } from "~/components/terminal/useThreadTerminalActions";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "~/components/ui/select";
import { focusTerminal } from "~/lib/terminalFocus";
import { cn } from "~/lib/utils";
import { useRightPanelStore } from "~/rightPanelStore";
import type { DailyPanelProps } from "../panel";
import { toast } from "../toast";
import { Button } from "../ui/button";
import { openSftpCompare, pathName, sftpErrorText, sftpUpload } from "./sftp-actions";
import { useActiveLocalFile } from "./sftp-active-file";
import { SftpEmptyState, SftpProfileMenu } from "./sftp-profile-controls";
import { SftpRemoteTree } from "./sftp-remote-tree";
import { callSftp, sftpKey, useSftpState, useSftpStore, type SftpWorkspace } from "./sftp-store";
import { SftpToolbarButton as ToolbarButton } from "./sftp-toolbar-button";
import type { SftpConfigState } from "./sftp-types";

function PanelMessage({ title, children }: { title: string; children?: ReactNode }) {
  return (
    <div className="flex h-full flex-col items-center justify-center gap-2 px-4 text-center text-muted-foreground">
      <ServerCog className="size-8 opacity-50" />
      <p className="text-sm">{title}</p>
      {children && <div className="text-xs">{children}</div>}
    </div>
  );
}

/** Opens a terminal tab of the thread that signs in to the server. */
function useOpenSftpTerminal(workspace: SftpWorkspace, threadRef: ScopedThreadRef) {
  const gt = useGT();
  const terminals = useThreadTerminalActions(threadRef);
  const fail = (description: string) => toast.error(gt`Cannot open SSH terminal`, { description });
  return async () => {
    try {
      const command = await callSftp<string>(workspace, "sshCommand");
      const launched = terminals.launchTerminal({
        place: (terminalId) => useRightPanelStore.getState().openTerminal(threadRef, terminalId),
      });
      if (!launched) return void fail(gt`This connection is not allowed to use terminals.`);
      focusTerminal(threadRef, launched.terminalId);
      const opened = await launched.result;
      const written =
        opened._tag === "Failure"
          ? opened
          : await terminals.writeToTerminal(launched.terminalId, `${command}\r`, () =>
              fail(gt`The terminal is busy with other input.`),
            );
      if (written?._tag === "Failure" && !isAtomCommandInterrupted(written)) {
        fail(sftpErrorText(squashAtomCommandFailure(written)));
      }
    } catch (error) {
      fail(sftpErrorText(error));
    }
  };
}

function SftpWorkspaceView({
  workspace,
  threadRef,
  state,
}: {
  workspace: SftpWorkspace;
  threadRef: ScopedThreadRef;
  state: Extract<SftpConfigState, { status: "ok" }>;
}) {
  const gt = useGT();
  const { summary } = state;
  const revision = useSftpStore((store) => store.revisions[sftpKey(workspace)] ?? 0);
  const [refreshCount, setRefreshCount] = useState(0);
  const [refreshing, setRefreshing] = useState(false);
  const [connectionError, setConnectionError] = useState<string | null>(null);
  const activeFile = useActiveLocalFile(threadRef, workspace.workspacePath);
  const openTerminal = useOpenSftpTerminal(workspace, threadRef);

  const refresh = async () => {
    setRefreshing(true);
    try {
      await callSftp(workspace, "disconnect");
      await useSftpStore.getState().load(workspace);
      setRefreshCount((count) => count + 1);
    } catch (error) {
      toast.error(gt`Cannot refresh`, { description: sftpErrorText(error) });
    }
    setRefreshing(false);
  };

  const switchProfile = async (profile: string) => {
    try {
      const next = await callSftp<SftpConfigState>(workspace, "setProfile", { profile });
      useSftpStore.getState().apply(workspace, next);
    } catch (error) {
      toast.error(gt`Cannot switch profile`, { description: sftpErrorText(error) });
    }
  };

  const noActiveFile = gt`Open a file of this workspace in the editor first`;
  // The file's own tab is hidden behind this one, so the buttons name it.
  const name = activeFile === null ? "" : pathName(activeFile);
  const problem = summary.endpointError ?? connectionError;

  return (
    <div className="flex h-full min-h-0 flex-col">
      <div className="flex h-8 min-h-8 items-center gap-1 border-b border-border px-2">
        <span className="min-w-0 flex-1 truncate text-xs font-medium text-foreground">SFTP</span>
        <ToolbarButton
          label={activeFile === null ? noActiveFile : gt`Upload active file (${{ name }})`}
          disabled={activeFile === null}
          onClick={() => activeFile !== null && void sftpUpload(workspace, activeFile)}
        >
          <CloudUpload className="size-3" />
        </ToolbarButton>
        <ToolbarButton
          label={
            activeFile === null ? noActiveFile : gt`Diff active file with server (${{ name }})`
          }
          disabled={activeFile === null}
          onClick={() => activeFile !== null && void openSftpCompare(workspace, activeFile)}
        >
          <GitCompareArrows className="size-3" />
        </ToolbarButton>
        <ToolbarButton label={gt`Open SSH terminal`} onClick={() => void openTerminal()}>
          <SquareTerminal className="size-3" />
        </ToolbarButton>
        <ToolbarButton label={gt`Refresh`} disabled={refreshing} onClick={() => void refresh()}>
          {refreshing ? (
            <Loader2 className="size-3 animate-spin" />
          ) : (
            <RefreshCw className="size-3" />
          )}
        </ToolbarButton>
        <SftpProfileMenu
          workspace={workspace}
          connections={state.connections}
          hasVsCodeConfig={state.hasVsCodeConfig}
        />
      </div>
      <div className="flex flex-col gap-1 border-b border-border px-2 py-2 text-xs">
        <div className="flex items-center gap-2">
          <span className="text-muted-foreground">
            {gt({ context: "noun, an SFTP connection of the project" })`Profile`}
          </span>
          <Select
            value={summary.activeProfile}
            onValueChange={(profile) => profile !== null && void switchProfile(profile)}
          >
            <SelectTrigger
              size="xs"
              className="h-6 min-w-0 flex-1 px-2 text-xs"
              aria-label={gt({ context: "noun, an SFTP connection of the project" })`Profile`}
            >
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              {summary.profiles.map((profile) => (
                <SelectItem key={profile} value={profile} className="text-xs">
                  {profile}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        </div>
        <div
          className="flex items-center gap-1.5 text-muted-foreground"
          title={summary.hostLabel ?? undefined}
        >
          <span
            className={cn(
              "size-1.5 shrink-0 rounded-full",
              problem ? "bg-destructive" : "bg-muted-foreground",
            )}
          />
          <span className="truncate">
            {summary.endpoint ?? summary.hostLabel ?? gt`SSH host removed`}
          </span>
          {summary.uploadOnSave && <span className="ml-auto shrink-0">{gt`Upload on save`}</span>}
        </div>
        <div className="truncate text-muted-foreground" title={summary.remotePath}>
          {summary.remotePath}
        </div>
        {problem && <div className="break-words text-destructive">{problem}</div>}
      </div>
      <div className="min-h-0 flex-1 overflow-y-auto">
        {!summary.endpointError && (
          <SftpRemoteTree
            key={`${summary.activeProfile}:${summary.remotePath}:${revision}:${refreshCount}`}
            workspace={workspace}
            remoteRoot={summary.remotePath}
            onRootError={setConnectionError}
          />
        )}
      </div>
    </div>
  );
}

/** Browses and transfers a project's files on its server. */
export function SftpPanel({ environmentId, threadRef, cwd, projectPath }: DailyPanelProps) {
  const gt = useGT();
  const workspace: SftpWorkspace = { environmentId, workspacePath: cwd, projectPath };
  const state = useSftpState(workspace);
  if (!state) return <PanelMessage title={gt`Reading SFTP settings…`} />;
  if (state.status === "missing") {
    return <SftpEmptyState workspace={workspace} hasVsCodeConfig={state.hasVsCodeConfig} />;
  }
  if (state.status === "invalid") {
    return (
      <PanelMessage title={gt`SFTP settings cannot be read`}>
        <p className="mb-2 text-destructive">{state.error}</p>
        <Button
          type="button"
          size="xs"
          variant="outline"
          onClick={() => void useSftpStore.getState().load(workspace)}
        >
          {gt`Retry`}
        </Button>
      </PanelMessage>
    );
  }
  return <SftpWorkspaceView workspace={workspace} threadRef={threadRef} state={state} />;
}
