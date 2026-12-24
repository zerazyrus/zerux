import { scopedThreadKey, scopeThreadRef } from "@zerux/client-runtime/environment";
import { readRightPanelSheetLayout } from "~/hooks/useRightPanelSheetLayout";
import type { ScopedThreadRef } from "@zerux/contracts";
import { mSource, msg, useGT, useMessages, plural, part } from "gt-react";
import { FolderGit2Icon, TerminalIcon } from "lucide-react";
import type { AnimationEvent } from "react";
import type { MessageResolver } from "../i18n/messages";
import {
  useEnvironmentLabel,
  useEnvironmentMachineKind,
  usePrimaryEnvironmentId,
} from "../state/environments";
import { EnvironmentMachineIcon } from "./EnvironmentMachineIcon";
import { cn } from "../lib/utils";
import { revealThreadTerminal } from "../lib/revealThreadTerminal";
import { threadPopoutWindow } from "../threadPopoutStore";
import { preloadThreadTerminalDrawer } from "./PersistentThreadTerminals";
import { useThreadRunningTerminalIds } from "../state/terminalSessions";
import { useUiStateStore } from "../uiStateStore";
import {
  resolveThreadLastVisitedAt,
  resolveThreadStatusPill,
  type ThreadStatusPill,
} from "./Sidebar.logic";
import type { SidebarThreadSummary } from "../types";
import { formatWorktreePathForDisplay } from "../worktreeCleanup";
import { SharedTooltipTrigger } from "./ui/shared-tooltip";

export interface TerminalStatusIndicator {
  label: string;
  colorClass: string;
  pulse: boolean;
}

export function terminalStatusFromRunningIds(
  runningTerminalIds: ReadonlyArray<string>,
  resolve: MessageResolver = mSource,
): TerminalStatusIndicator | null {
  if (runningTerminalIds.length === 0) {
    return null;
  }
  return {
    label: resolve(msg("Terminal process running")),
    colorClass: "text-teal-600 dark:text-teal-300/90",
    pulse: true,
  };
}

function synchronizeTerminalPulse(event: AnimationEvent<SVGSVGElement>) {
  if (event.animationName !== "status-pulse") return;

  for (const animation of event.currentTarget.getAnimations()) {
    if ("animationName" in animation && animation.animationName === "status-pulse") {
      animation.startTime = 0;
    }
  }
}

export function ThreadTerminalStatusButton({
  threadRef,
  terminalIds,
  onThreadActivate,
}: {
  threadRef: ScopedThreadRef;
  terminalIds: readonly string[];
  onThreadActivate: (threadRef: ScopedThreadRef) => void;
}) {
  const gt = useGT();
  const messages = useMessages();
  const terminalId = terminalIds[0];
  if (terminalId === undefined) return null;
  const status = terminalStatusFromRunningIds(terminalIds, messages);
  const label = gt`${plural(
    { count: terminalIds.length },
    {
      one: part`${{ count: terminalIds.length }} terminal process running. Open terminal`,
      other: part`${{ count: terminalIds.length }} terminal processes running. Open terminal`,
    },
  )}`;
  return (
    <SharedTooltipTrigger
      render={
        <button
          type="button"
          aria-label={label}
          data-testid={`sidebar-terminal-status-${threadRef.threadId}`}
          className={cn(
            "inline-flex shrink-0 cursor-pointer items-center justify-center rounded-sm outline-none hover:opacity-80 focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring",
            status?.colorClass,
          )}
          onPointerEnter={preloadThreadTerminalDrawer}
          onFocus={preloadThreadTerminalDrawer}
          onPointerDown={(event) => event.stopPropagation()}
          onKeyDown={(event) => event.stopPropagation()}
          onClick={(event) => {
            event.preventDefault();
            event.stopPropagation();
            // A popped-out thread draws its drawer and panel in its own window.
            revealThreadTerminal(threadRef, terminalId, {
              sheetLayout: readRightPanelSheetLayout(threadPopoutWindow(threadRef) ?? window),
            });
            onThreadActivate(threadRef);
          }}
        />
      }
      label={label}
    >
      <TerminalIcon
        className="size-3.5 motion-safe:animate-status-pulse"
        onAnimationStart={synchronizeTerminalPulse}
      />
    </SharedTooltipTrigger>
  );
}

export function ThreadWorktreeIndicator({
  thread,
}: {
  thread: Pick<SidebarThreadSummary, "id" | "branch" | "worktreePath">;
}) {
  const gt = useGT();
  const worktreePath = thread.worktreePath?.trim();
  if (!worktreePath) {
    return null;
  }

  const displayPath = formatWorktreePathForDisplay(worktreePath);
  const tooltip = thread.branch
    ? gt`Worktree: ${{ path: displayPath }} (${{ branch: thread.branch }})`
    : gt`Worktree: ${{ path: displayPath }}`;

  return (
    <SharedTooltipTrigger
      render={
        <span
          role="img"
          aria-label={tooltip}
          data-testid={`thread-worktree-${thread.id}`}
          className="inline-flex items-center justify-center"
        />
      }
      side="top"
      label={tooltip}
    >
      <FolderGit2Icon className="size-3.5 shrink-0 text-icon-muted" />
    </SharedTooltipTrigger>
  );
}

function ThreadStatusLabel({
  status,
  compact = false,
}: {
  status: ThreadStatusPill;
  compact?: boolean;
}) {
  const m = useMessages();
  const label = m(status.label);
  if (compact) {
    return (
      <SharedTooltipTrigger
        render={
          <span
            role="img"
            aria-label={label}
            className={`inline-flex size-3.5 shrink-0 items-center justify-center ${status.colorClass}`}
          />
        }
        label={label}
      >
        <span
          className={`size-[9px] rounded-full ${status.dotClass} ${
            status.pulse ? "motion-safe:animate-status-pulse" : ""
          }`}
        />
      </SharedTooltipTrigger>
    );
  }

  return (
    <SharedTooltipTrigger
      render={
        <span
          role="img"
          aria-label={label}
          className={`inline-flex items-center gap-1 text-3xs ${status.colorClass}`}
        />
      }
      label={label}
    >
      <span
        className={`h-1.5 w-1.5 rounded-full ${status.dotClass} ${
          status.pulse ? "motion-safe:animate-status-pulse" : ""
        }`}
      />
      <span className="hidden md:inline">{label}</span>
    </SharedTooltipTrigger>
  );
}

export function ThreadRowLeadingStatus({ thread }: { thread: SidebarThreadSummary }) {
  const threadRef = scopeThreadRef(thread.environmentId, thread.id);
  const localLastVisitedAt = useUiStateStore(
    (state) => state.threadLastVisitedAtById[scopedThreadKey(threadRef)],
  );
  const lastVisitedAt = resolveThreadLastVisitedAt(thread.lastVisitedAt, localLastVisitedAt);
  const threadStatus = resolveThreadStatusPill({
    thread: {
      ...thread,
      lastVisitedAt,
    },
  });

  return threadStatus ? (
    <span className="inline-flex shrink-0 items-center gap-1.5">
      <ThreadStatusLabel status={threadStatus} />
    </span>
  ) : null;
}

export function ThreadRowTrailingStatus({ thread }: { thread: SidebarThreadSummary }) {
  const gt = useGT();
  const m = useMessages();
  const runningTerminalIds = useThreadRunningTerminalIds({
    environmentId: thread.environmentId,
    threadId: thread.id,
  });
  const primaryEnvironmentId = usePrimaryEnvironmentId();
  const isRemoteThread = thread.environmentId !== primaryEnvironmentId;
  const remoteEnvLabel = useEnvironmentLabel(isRemoteThread ? thread.environmentId : null);
  const threadEnvironmentLabel = isRemoteThread
    ? (remoteEnvLabel ?? gt({ context: "machine location" })`Remote`)
    : null;
  const remoteMachine = useEnvironmentMachineKind(isRemoteThread ? thread.environmentId : null);
  const terminalStatus = terminalStatusFromRunningIds(runningTerminalIds, m);

  if (!terminalStatus && !isRemoteThread) {
    return null;
  }

  return (
    <span className="inline-flex shrink-0 items-center gap-1.5">
      {terminalStatus ? (
        <SharedTooltipTrigger
          render={
            <span
              role="img"
              aria-label={terminalStatus.label}
              className={`inline-flex items-center justify-center ${terminalStatus.colorClass}`}
            />
          }
          label={terminalStatus.label}
        >
          <TerminalIcon
            className={`size-3 ${terminalStatus.pulse ? "motion-safe:animate-status-pulse" : ""}`}
            onAnimationStart={synchronizeTerminalPulse}
          />
        </SharedTooltipTrigger>
      ) : null}
      {isRemoteThread ? (
        <SharedTooltipTrigger
          render={
            <span
              aria-label={threadEnvironmentLabel ?? gt({ context: "machine location" })`Remote`}
              className="inline-flex items-center justify-center"
            />
          }
          label={threadEnvironmentLabel}
        >
          <EnvironmentMachineIcon
            kind={remoteMachine}
            className="size-3 text-muted-foreground/60"
          />
        </SharedTooltipTrigger>
      ) : null}
    </span>
  );
}
