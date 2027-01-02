import type { ProviderMentionSkill } from "@zerux/client-runtime/providerSkills";
import type { ToolCallDiffTarget } from "../../diffPanelStore";
import type { SideThreadOpenIntent } from "@zerux/client-runtime/side-thread";
import type { ThreadRunSummary } from "@zerux/client-runtime/state/models";
import {
  type RuntimeRequestId,
  type EnvironmentId,
  type MessageId,
  type RunAttemptId,
  type RunId,
  type TurnItemId,
  ThreadId,
} from "@zerux/contracts/baseSchemas";
import type { AssistantCitation } from "@zerux/contracts/assistantCitations";
import type { ResponseContextRecord } from "@zerux/contracts/composerContext";
import type { ScopedThreadRef } from "@zerux/contracts/environment";
import type { OrchestrationV2TurnItem } from "@zerux/contracts/orchestrationV2";
import type { ProviderApprovalDecision } from "@zerux/contracts/providerPolicy";
import type { WorktreeSetupSnapshot } from "@zerux/contracts/worktreeSetup";
import type * as AsyncResult from "effect/reactivity/AsyncResult";
import type * as Atom from "effect/reactivity/Atom";
import type { CommandOutputView } from "@zerux/client-runtime/state/command-output";
import type { WorkflowOpening } from "@zerux/client-runtime/state/subagentRuntime";
import { createContext, type ReactNode } from "react";
import type { LegendListRef } from "@legendapp/list/react";
import type { CodexArtifactTemplate } from "@zerux/shared/codexArtifactTemplates";
import type { PendingApproval } from "../../session-logic";
import type { ChatFileAttachment } from "../../types";
import { type ExpandedImageItem, ExpandedImagePreview } from "./ExpandedImagePreview";
import type { AssistantCitationTarget } from "./AssistantCitationSource";
import type { MessagesTimelineRow, WorkGroupScrollAnchor } from "./MessagesTimeline.logic";
import type { TimestampFormat } from "@zerux/contracts/settings";
import type { TurnItemDetailSource } from "../../state/queries";
import type { HandoffTimelineRun } from "./V2LifecycleRow";

/**
 * Where an expanded row reads an item's detail and a command's output. The owner's rows read them
 * from the environment; a linked thread reads them through the machine it was opened from.
 */
export interface TurnItemSource {
  readonly detail: TurnItemDetailSource;
  /** Unset where output does not stream: a command row then shows the output its detail holds. */
  readonly commandOutput?: (target: {
    readonly threadId: ThreadId;
    readonly itemId: TurnItemId;
  }) => Atom.Atom<AsyncResult.AsyncResult<CommandOutputView, unknown>>;
}

export interface TimelineRowSharedState {
  pendingApprovals: ReadonlyMap<RuntimeRequestId, PendingApproval>;
  respondingRequestIds: ReadonlyArray<RuntimeRequestId>;
  canOperateThread: boolean;
  onRespondToApproval:
    | ((requestId: RuntimeRequestId, decision: ProviderApprovalDecision) => Promise<unknown>)
    | undefined;
  onCiteAssistantText: ((citation: AssistantCitation) => boolean) | undefined;
  onAskAssistantTextInSideChat: ((citation: AssistantCitation) => boolean) | undefined;
  citationRequest: AssistantCitationTarget | null;
  /** Absent hides "Reply", as in a linked thread. */
  onReplyToResponse: ((response: ResponseContextRecord) => boolean) | undefined;
  listRef: React.RefObject<LegendListRef | null>;
  timestampFormat: TimestampFormat;
  routeThreadKey: string;
  threadRef: ScopedThreadRef | null;
  readAloudEnabled: boolean;
  markdownCwd: string | undefined;
  resolvedTheme: "light" | "dark";
  workspaceRoot: string | undefined;
  /** Bare commands on this host run in cmd or PowerShell. */
  windowsHost?: boolean;
  /** The host's `windowsDrivePaths` capability; on `false` a prose `C:\x` is read aloud as written. */
  windowsDrivePaths?: boolean | undefined;
  skills: ReadonlyArray<ProviderMentionSkill>;
  runs: ReadonlyArray<HandoffTimelineRun>;
  activeThreadEnvironmentId: EnvironmentId;
  onRevertToTurnCount: (targetTurnCount: number, messageId: MessageId) => void;
  onUseArtifactTemplate: (template: CodexArtifactTemplate) => void;
  onSendAppMessage: ((text: string) => Promise<void>) | undefined;
  onAppFullscreenChange: (rowId: string, fullscreen: boolean) => void;
  onRunShellCommand: ((command: string) => void) | undefined;
  findActive: boolean;
  onImageExpand: (preview: ExpandedImagePreview) => void;
  displayThreadKey?: string;
  onOpenToolDiff: ((target: ToolCallDiffTarget) => void) | undefined;
  /**
   * Draws a published HTML visual. Unset, the row loads it from the environment; a linked thread
   * loads it through the machine it was opened from.
   */
  renderHtmlRender: ((row: Extract<TimelineRow, { kind: "html-render" }>) => ReactNode) | undefined;
  /** Unset, expanded rows read detail and command output from the environment. */
  turnItemSource: TurnItemSource | undefined;
  subagentRequests?: ReadonlyMap<ThreadId, "approval" | "user_input"> | undefined;
  onOpenThread: (
    threadId: OrchestrationV2TurnItem["threadId"],
    environmentId?: EnvironmentId,
    /** How the click asked to open a subagent or side chat; a plain click when absent. */
    intent?: SideThreadOpenIntent,
  ) => void;
  workflowOpening: WorkflowOpening | null;
  /** Absent hides "Fork from this response", as in a linked thread. */
  onForkFromRun:
    | ((input: { readonly sourceThreadId: ThreadId; readonly runId: RunId }) => Promise<void>)
    | undefined;
  onToggleTurnFold: (runId: RunId) => void;
  onToggleAttemptFold: (attemptId: RunAttemptId) => void;
  onFileOpen: (attachment: ChatFileAttachment) => void;
  onFileDownload: (attachment: ChatFileAttachment) => void;
  onToggleWorkGroup: (groupId: string, anchorKey: string) => void;
  onToggleWorkEntry: (anchorKey: string) => void;
  onCancelWorktreeSetup: (() => void) | null;
  retryableWorkspacePreparationRunIds: ReadonlySet<RunId>;
  onRetryWorkspacePreparation: ((runId: RunId) => void) | null;
  onWorktreeSetupWorkLocally: (() => void) | null;
  onOpenWorktreeSetupTerminal: ((terminalId: string) => void) | null;
  workGroupViewState: WorkGroupViewState;
}

export interface TimelineRowActivityState {
  isWorking: boolean;
  isCompacting: boolean;
  isRevertingCheckpoint: boolean;
  awaitingUser: boolean;
  isPreparingWorktree: boolean;
  providerStartingLabel: string | null;
  providerStarting: NonNullable<ThreadRunSummary["providerStarting"]> | null;
  latestRunId: RunId | null;
  backgroundWorktreeSetup: WorktreeSetupSnapshot | null;
  liveAnswerPreview: string | null;
}

export const TimelineRowCtx = createContext<TimelineRowSharedState>(null!);

export const TimelineRowActivityCtx = createContext<TimelineRowActivityState>(null!);

export interface WorkGroupViewState {
  scrollPositions: Map<string, WorkGroupScrollAnchor>;
  expandedEntries: Set<string>;
}

/** One image the group's agent viewed; `item` is null until its URL resolves. */
export interface WorkGroupViewedImage {
  readonly path: string;
  readonly item: ExpandedImageItem | null;
}

export const WorkGroupViewCtx = createContext<{
  state: WorkGroupViewState;
  viewedImages: ReadonlyArray<WorkGroupViewedImage>;
  onToggleEntry: () => void;
} | null>(null);

export type TimelineWorkEntry = Extract<
  MessagesTimelineRow,
  { kind: "work" }
>["groupedEntries"][number];

export type TimelineRow = MessagesTimelineRow;
