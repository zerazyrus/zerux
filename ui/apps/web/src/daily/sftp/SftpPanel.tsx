import {
  isAtomCommandInterrupted,
  squashAtomCommandFailure,
} from "@zerux/client-runtime/state/runtime";
import type { ScopedThreadRef } from "@zerux/contracts/environment";
import { useGT } from "gt-react";
import { CloudUpload, GitCompareArrows, ServerCog, SquareTerminal } from "lucide-react";
import { useState } from "react";

import { useThreadTerminalActions } from "~/components/terminal/useThreadTerminalActions";
import { Badge } from "~/components/ui/badge";
import {
  Empty,
  EmptyContent,
  EmptyDescription,
  EmptyHeader,
  EmptyMedia,
  EmptyTitle,
} from "~/components/ui/empty";
import { RefreshIcon } from "~/components/ui/refresh-icon";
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
import { Button } from "~/components/ui/button";
import { Spinner } from "~/components/ui/spinner";
import { openSftpCompare, pathName, sftpErrorText, sftpUpload } from "./sftp-actions";
import { useActiveLocalFile } from "./sftp-active-file";
import { SftpEmptyState, SftpProfileMenu } from "./sftp-profile-controls";
import { SftpRemoteTree } from "./sftp-remote-tree";
import { callSftp, sftpKey, useSftpState, useSftpStore, type SftpWorkspace } from "./sftp-store";
import { SftpToolbarButton as ToolbarButton } from "./sftp-toolbar-button";
import type { SftpConfigState } from "./sftp-types";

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
      <div
        className="flex h-10 min-h-10 shrink-0 items-center gap-1 border-b border-border/60 px-2"
        data-surface-subheader
      >
        <div className="me-auto min-w-0 max-w-64 flex-1">
          <Select
            value={summary.activeProfile}
            onValueChange={(profile) => profile !== null && void switchProfile(profile)}
          >
            <SelectTrigger
              size="xs"
              aria-label={gt({ context: "noun, an SFTP connection of the project" })`Profile`}
            >
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              {summary.profiles.map((profile) => (
                <SelectItem key={profile} value={profile}>
                  {profile}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        </div>
        <ToolbarButton
          label={activeFile === null ? noActiveFile : gt`Upload active file (${{ name }})`}
          disabled={activeFile === null}
          onClick={() => activeFile !== null && void sftpUpload(workspace, activeFile)}
        >
          <CloudUpload />
        </ToolbarButton>
        <ToolbarButton
          label={
            activeFile === null ? noActiveFile : gt`Diff active file with server (${{ name }})`
          }
          disabled={activeFile === null}
          onClick={() => activeFile !== null && void openSftpCompare(workspace, activeFile)}
        >
          <GitCompareArrows />
        </ToolbarButton>
        <ToolbarButton label={gt`Open SSH terminal`} onClick={() => void openTerminal()}>
          <SquareTerminal />
        </ToolbarButton>
        <ToolbarButton label={gt`Refresh`} disabled={refreshing} onClick={() => void refresh()}>
          <RefreshIcon refreshing={refreshing} />
        </ToolbarButton>
        <SftpProfileMenu
          workspace={workspace}
          connections={state.connections}
          hasVsCodeConfig={state.hasVsCodeConfig}
        />
      </div>
      <div className="flex shrink-0 flex-col gap-1 border-b border-border/60 px-3 py-2 text-xs text-muted-foreground">
        <div className="flex min-h-5 items-center gap-2" title={summary.hostLabel ?? undefined}>
          <span
            className={cn(
              "size-1.5 shrink-0 rounded-full",
              problem ? "bg-destructive" : "bg-muted-foreground",
            )}
          />
          <span className="min-w-0 flex-1 truncate text-foreground">
            {summary.endpoint ?? summary.hostLabel ?? gt`SSH host removed`}
          </span>
          {summary.uploadOnSave && (
            <Badge variant="secondary" size="sm">{gt`Upload on save`}</Badge>
          )}
        </div>
        <div className="truncate" title={summary.remotePath}>
          {summary.remotePath}
        </div>
        {problem && <div className="break-words text-destructive-foreground">{problem}</div>}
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
  if (!state) {
    return (
      <div className="flex h-full items-center justify-center gap-2 px-4 text-sm text-muted-foreground">
        <Spinner size="sm" tone="muted" aria-hidden />
        {gt`Reading SFTP settings…`}
      </div>
    );
  }
  if (state.status === "missing") {
    return <SftpEmptyState workspace={workspace} hasVsCodeConfig={state.hasVsCodeConfig} />;
  }
  if (state.status === "invalid") {
    return (
      <div className="flex h-full min-h-0 flex-col overflow-y-auto">
        <Empty size="compact">
          <EmptyMedia variant="icon">
            <ServerCog />
          </EmptyMedia>
          <EmptyHeader>
            <EmptyTitle>{gt`SFTP settings cannot be read`}</EmptyTitle>
            <EmptyDescription className="wrap-anywhere">{state.error}</EmptyDescription>
          </EmptyHeader>
          <EmptyContent>
            <Button
              type="button"
              size="sm"
              variant="outline"
              onClick={() => void useSftpStore.getState().load(workspace)}
            >
              {gt`Retry`}
            </Button>
          </EmptyContent>
        </Empty>
      </div>
    );
  }
  return <SftpWorkspaceView workspace={workspace} threadRef={threadRef} state={state} />;
}
