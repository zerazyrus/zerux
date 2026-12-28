import type { GitRunStackedActionResult, VcsStatusResult } from "@zerux/contracts/git";
import type { PullRequestChangeBreakdown } from "@zerux/contracts/pullRequest";
import type { ReviewDiffPreviewSource } from "@zerux/contracts/review";
import { summarizeChangedFiles } from "@zerux/shared/changedFileKind";
import { isTemporaryWorktreeBranch } from "@zerux/shared/git";
import { mSource, msg } from "gt-react";
import type { MessageResolver } from "../i18n/messages";
import {
  type DefaultBranchActionDialogCopy,
  vcsActionLabelText,
} from "@zerux/client-runtime/state/vcs";

export { requiresDefaultBranchConfirmation } from "@zerux/client-runtime/state/vcs";

/** The stacked git actions Zerux offers; it does not create pull requests. */
export type GitControlAction = "commit" | "push" | "commit_push";

/** Actions that push, so they ask before running on the default ref. */
export type DefaultBranchConfirmableAction = Exclude<GitControlAction, "commit">;

export interface GitActionMenuItem {
  id: "commit" | "push";
  label: string;
  disabled: boolean;
  kind: "open_dialog";
}

export interface GitQuickAction {
  label: string;
  disabled: boolean;
  kind: "run_action" | "run_pull" | "open_publish" | "show_hint";
  action?: GitControlAction;
  hint?: string;
}

export interface GitActionProgressPresentation {
  readonly status: string;
  readonly output: string | null;
  readonly startedAtMs: number | null;
}

export interface GitActionResultToastTiming {
  readonly timeout: 0;
  readonly dismissAfterVisibleMs: number | null;
}

export const GIT_ACTION_SUCCESS_VISIBLE_MS = 10_000;

export function resolveGitActionResultToastTiming(
  type: "error" | "success",
): GitActionResultToastTiming {
  return {
    timeout: 0,
    dismissAfterVisibleMs: type === "success" ? GIT_ACTION_SUCCESS_VISIBLE_MS : null,
  };
}

export function resolveGitActionProgressPresentation(
  input: {
    readonly isRunning: boolean;
    readonly operation: string | null;
    readonly currentLabel: string | null;
    readonly hookName?: string | null;
    readonly lastOutputLine: string | null;
    readonly phaseStartedAtMs: number | null;
    readonly hookStartedAtMs: number | null;
  },
  resolve: MessageResolver = mSource,
): GitActionProgressPresentation | null {
  if (
    !input.isRunning ||
    (input.operation !== "run_change_request" && input.operation !== "pull")
  ) {
    return null;
  }

  const currentLabel = input.currentLabel?.trim();
  const output = input.lastOutputLine?.trim();
  const isPull = input.operation === "pull";
  return {
    status:
      currentLabel && currentLabel !== "Running source control action"
        ? (vcsActionLabelText({ currentLabel, hookName: input.hookName ?? null }, resolve) ??
          currentLabel)
        : isPull
          ? resolve(msg("Pulling latest changes..."))
          : resolve(msg("Starting source control action...")),
    output: !isPull && output ? output : null,
    startedAtMs: isPull
      ? input.phaseStartedAtMs
      : (input.hookStartedAtMs ?? input.phaseStartedAtMs),
  };
}

export function formatGitActionElapsed(
  startedAtMs: number | null,
  nowMs: number,
  resolve: MessageResolver = mSource,
): string | null {
  if (startedAtMs === null) {
    return null;
  }

  const elapsedSeconds = Math.max(0, Math.floor((nowMs - startedAtMs) / 1_000));
  if (elapsedSeconds < 60) {
    return resolve(msg`${{ seconds: elapsedSeconds }}s`);
  }

  const minutes = Math.floor(elapsedSeconds / 60);
  const seconds = elapsedSeconds % 60;
  return resolve(msg`${{ minutes }}m ${{ seconds }}s`);
}

export function buildMenuItems(
  gitStatus: VcsStatusResult | null,
  isBusy: boolean,
  hasPrimaryRemote = true,
  resolve: MessageResolver = mSource,
): GitActionMenuItem[] {
  if (!gitStatus) return [];

  const hasBranch = gitStatus.refName !== null;
  const isBehind = gitStatus.behindCount > 0;
  const canCommit = !isBusy && gitStatus.hasWorkingTreeChanges;
  const canPush = !isBusy && hasBranch && !isBehind && gitStatus.aheadCount > 0 && hasPrimaryRemote;

  const commitItem: GitActionMenuItem = {
    id: "commit",
    label: resolve(msg({ context: "verb, git action" })`Commit`),
    disabled: !canCommit,
    kind: "open_dialog",
  };

  if (!hasPrimaryRemote) {
    return [commitItem];
  }

  return [
    commitItem,
    {
      id: "push",
      label: resolve(msg({ context: "verb, git action" })`Push`),
      disabled: !canPush,
      kind: "open_dialog",
    },
  ];
}

export function getMenuActionDisabledReason(
  {
    item,
    gitStatus,
    isBusy,
    hasPrimaryRemote,
  }: {
    item: GitActionMenuItem;
    gitStatus: VcsStatusResult | null;
    isBusy: boolean;
    hasPrimaryRemote: boolean;
  },
  resolve: MessageResolver = mSource,
): string | null {
  if (!item.disabled) return null;
  if (isBusy) return resolve(msg("Git action in progress."));
  if (!gitStatus) return resolve(msg("Git status is unavailable."));

  if (item.id === "commit") {
    if (!gitStatus.hasWorkingTreeChanges) {
      return resolve(msg("Worktree is clean. Make changes before committing."));
    }
    return resolve(msg("Commit is currently unavailable."));
  }

  if (gitStatus.refName === null) {
    return resolve(msg("Detached HEAD: check out a branch before pushing."));
  }
  if (gitStatus.behindCount > 0) {
    return resolve(msg("Branch is behind upstream. Pull/rebase before pushing."));
  }
  if (!hasPrimaryRemote) {
    return resolve(msg('Add an "origin" remote before pushing.'));
  }
  if (gitStatus.aheadCount <= 0) {
    return resolve(msg("No local commits to push."));
  }
  return resolve(msg("Push is currently unavailable."));
}

export function hasUsableGitMenuContent(input: {
  readonly menuItems: readonly GitActionMenuItem[];
  readonly canWriteSourceControl: boolean;
  readonly canPublishRepository: boolean;
  readonly hasNotice: boolean;
}): boolean {
  return (
    input.canPublishRepository ||
    input.hasNotice ||
    (input.canWriteSourceControl && input.menuItems.some((item) => !item.disabled))
  );
}

export function resolveQuickAction(
  gitStatus: VcsStatusResult | null,
  isBusy: boolean,
  hasPrimaryRemote = true,
  resolve: MessageResolver = mSource,
): GitQuickAction {
  if (isBusy) {
    return {
      label: resolve(msg({ context: "verb, git action" })`Commit`),
      disabled: true,
      kind: "show_hint",
      hint: resolve(msg("Git action in progress.")),
    };
  }

  if (!gitStatus) {
    return {
      label: resolve(msg({ context: "verb, git action" })`Commit`),
      disabled: true,
      kind: "show_hint",
      hint: resolve(msg("Git status is unavailable.")),
    };
  }

  const hasBranch = gitStatus.refName !== null;
  const isAhead = gitStatus.aheadCount > 0;
  const isBehind = gitStatus.behindCount > 0;
  const isDiverged = isAhead && isBehind;

  if (!hasBranch) {
    return {
      label: resolve(msg({ context: "verb, git action" })`Commit`),
      disabled: true,
      kind: "show_hint",
      hint: resolve(msg("Create and check out a ref before pushing.")),
    };
  }

  if (gitStatus.hasWorkingTreeChanges) {
    if (isBehind || !hasPrimaryRemote) {
      return {
        label: resolve(msg({ context: "verb, git action" })`Commit`),
        disabled: false,
        kind: "run_action",
        action: "commit",
      };
    }
    return {
      label: resolve(msg("Commit & push")),
      disabled: false,
      kind: "run_action",
      action: "commit_push",
    };
  }

  const openPublishAction = (): GitQuickAction => ({
    label: resolve(msg("Publish repository")),
    disabled: false,
    kind: "open_publish",
  });

  if (!gitStatus.hasUpstream) {
    if (!hasPrimaryRemote) {
      return openPublishAction();
    }
    if (!isAhead) {
      return {
        label: resolve(msg({ context: "verb, git action" })`Push`),
        disabled: true,
        kind: "show_hint",
        hint: resolve(msg("No local commits to push.")),
      };
    }
    return {
      label: resolve(msg({ context: "verb, git action" })`Push`),
      disabled: false,
      kind: "run_action",
      action: "push",
    };
  }

  if (isDiverged) {
    return {
      label: resolve(msg("Sync ref")),
      disabled: true,
      kind: "show_hint",
      hint: resolve(msg("Branch has diverged from upstream. Rebase/merge first.")),
    };
  }

  if (isBehind) {
    return {
      label: resolve(msg("Pull")),
      disabled: false,
      kind: "run_pull",
    };
  }

  if (isAhead) {
    if (!hasPrimaryRemote) {
      return openPublishAction();
    }
    return {
      label: resolve(msg({ context: "verb, git action" })`Push`),
      disabled: false,
      kind: "run_action",
      action: "push",
    };
  }

  return {
    label: resolve(msg({ context: "verb, git action" })`Commit`),
    disabled: true,
    kind: "show_hint",
    hint: resolve(msg("Branch is up to date. No action needed.")),
  };
}

export function resolveDefaultBranchActionDialogCopy(
  input: {
    branchName: string;
    includesCommit: boolean;
  },
  resolve: MessageResolver = mSource,
): DefaultBranchActionDialogCopy {
  const branch = input.branchName;
  if (input.includesCommit) {
    return {
      title: resolve(msg("Commit & push to default ref?")),
      description: resolve(
        msg`This action will commit and push changes on "${{ branch }}". You can continue on this ref or create a feature ref and run the same action there.`,
      ),
      continueLabel: resolve(msg`Commit & push to ${{ branch }}`),
    };
  }
  return {
    title: resolve(msg("Push to default ref?")),
    description: resolve(
      msg`This action will push local commits on "${{ branch }}". You can continue on this ref or create a feature ref and run the same action there.`,
    ),
    continueLabel: resolve(msg`Push to ${{ branch }}`),
  };
}

/** The server names a feature branch from the commit it makes, so the action must commit changes. */
export function resolveFeatureBranchUnavailableReason(
  input: {
    action: DefaultBranchConfirmableAction;
    branchName: string;
    hasWorkingTreeChanges: boolean;
  },
  resolve: MessageResolver = mSource,
): string | null {
  if (!input.hasWorkingTreeChanges) {
    return resolve(
      msg`There are no changes to commit, so a feature branch can't be named. Create a branch yourself or continue on ${{ branch: input.branchName }}.`,
    );
  }
  if (input.action === "push") {
    return resolve(
      msg`This action doesn't commit your changes, so a feature branch can't be named. Create a branch yourself or continue on ${{ branch: input.branchName }}.`,
    );
  }
  return null;
}

export function resolveThreadBranchUpdate(
  result: GitRunStackedActionResult,
): { branch: string } | null {
  if (result.branch.status !== "created" || !result.branch.name) {
    return null;
  }

  return {
    branch: result.branch.name,
  };
}

export function resolveThreadBranchMetadataPatch(
  branch: string | null,
  expectedBranch: string | null,
): {
  branch: string | null;
  expectedBranch: string | null;
} {
  return { branch, expectedBranch };
}

export function resolveLiveThreadBranchUpdate(input: {
  threadBranch: string | null;
  gitStatus: VcsStatusResult | null;
}): { branch: string | null } | null {
  if (!input.gitStatus) {
    return null;
  }

  if (input.gitStatus.refName === null && input.threadBranch !== null) {
    return null;
  }

  if (input.threadBranch === input.gitStatus.refName) {
    return null;
  }

  if (
    input.threadBranch !== null &&
    input.gitStatus.refName !== null &&
    !isTemporaryWorktreeBranch(input.threadBranch) &&
    isTemporaryWorktreeBranch(input.gitStatus.refName)
  ) {
    return null;
  }

  return {
    branch: input.gitStatus.refName,
  };
}

export type ChangesLineTotals = {
  readonly insertions: number;
  readonly deletions: number;
  /** Ref the counts compare against; `null` means they are uncommitted changes against HEAD. */
  readonly baseRef: string | null;
  /** `null` when the selected totals carry no per-file stats. */
  readonly breakdown: PullRequestChangeBreakdown;
};

// `branchChanges ?? workingTree` treats `{0,0}` as present, so a zero branch total hid a dirty
// working tree and the Changes row read +0 while Diff still showed the work.
// The Diff panel's branch comparison wins when it has file stats, so a remembered base or
// hidden whitespace reads the same in the row as in the panel.
export function resolveChangesTotals(
  status: VcsStatusResult | null | undefined,
  branchPreview?: ReviewDiffPreviewSource | null,
): ChangesLineTotals | null {
  if (branchPreview?.files) {
    let insertions = 0;
    let deletions = 0;
    for (const file of branchPreview.files) {
      insertions += file.additions;
      deletions += file.deletions;
    }
    return {
      insertions,
      deletions,
      baseRef: branchPreview.baseRef,
      breakdown: summarizeChangedFiles(branchPreview.files),
    };
  }
  if (!status) return null;
  const branch = status.branchChanges;
  const tree = { ...status.workingTree, baseRef: null };
  const selected =
    branch && (branch.insertions > 0 || branch.deletions > 0)
      ? branch
      : tree.insertions > 0 || tree.deletions > 0
        ? tree
        : (branch ?? tree);
  return {
    insertions: selected.insertions,
    deletions: selected.deletions,
    baseRef: selected.baseRef,
    breakdown:
      selected === tree && tree.filesOmitted !== true
        ? summarizeChangedFiles(
            tree.files.map((file) => ({
              path: file.path,
              additions: file.insertions,
              deletions: file.deletions,
            })),
          )
        : null,
  };
}
