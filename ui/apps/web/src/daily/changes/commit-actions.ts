import type { ChangesStatus } from "./change-entries";

export type RemoteKind = "fetch" | "pull" | "push" | "sync" | "publish";
export type CommitKind = "commit" | "commit_push" | "commit_sync" | "amend" | "commit_all";
export type ActionKind = RemoteKind | CommitKind | "stage";

/** Why nothing can be committed as it stands. */
export type CommitBlock = "conflicts" | "nothing-staged" | "no-message";

export interface CommitContext {
  readonly status: ChangesStatus;
  readonly hasMessage: boolean;
  /** The command that is running. */
  readonly running: ActionKind | null;
}

export function countArea(status: ChangesStatus, area: string): number {
  return status.entries.reduce((count, entry) => count + (entry.area === area ? 1 : 0), 0);
}

export function commitBlock({ status, hasMessage }: CommitContext): CommitBlock | null {
  if (countArea(status, "conflicted") > 0) return "conflicts";
  if (countArea(status, "staged") === 0) return "nothing-staged";
  return hasMessage ? null : "no-message";
}

/** Why `kind` cannot run now, or null when it can. */
export function actionBlock(
  kind: ActionKind,
  context: CommitContext,
): CommitBlock | "busy" | "no-branch" | "no-upstream" | "nothing-to-commit" | "published" | null {
  const { status, hasMessage, running } = context;
  if (running !== null) return "busy";
  switch (kind) {
    case "commit":
      return commitBlock(context);
    case "commit_push":
      return status.branch === null ? "no-branch" : commitBlock(context);
    case "commit_sync":
      if (status.branch === null) return "no-branch";
      return status.upstream === null ? "no-upstream" : commitBlock(context);
    case "commit_all":
      if (countArea(status, "conflicted") > 0) return "conflicts";
      if (status.entries.length === 0) return "nothing-to-commit";
      return hasMessage ? null : "no-message";
    case "amend":
      if (countArea(status, "conflicted") > 0) return "conflicts";
      if (status.head === null) return "nothing-to-commit";
      return hasMessage || countArea(status, "staged") > 0 ? null : "nothing-staged";
    case "pull":
    case "sync":
      if (status.branch === null) return "no-branch";
      return status.upstream === null ? "no-upstream" : null;
    case "push":
      if (status.branch === null) return "no-branch";
      return status.upstream === null ? "no-upstream" : null;
    case "publish":
      if (status.branch === null) return "no-branch";
      if (status.head === null) return "nothing-to-commit";
      return status.upstream === null ? null : "published";
    case "stage":
      return countArea(status, "unstaged") + countArea(status, "untracked") > 0
        ? null
        : "nothing-to-commit";
    case "fetch":
      return null;
  }
}

/** What the wide button does: the next step from here to a pushed commit. */
export function primaryKind(context: CommitContext): "commit" | "stage" | RemoteKind {
  const { status, running } = context;
  if (running !== null) {
    if (running === "stage" || running === "fetch") {
      return primaryKind({ ...context, running: null });
    }
    return running === "commit_push" ||
      running === "commit_sync" ||
      running === "amend" ||
      running === "commit_all"
      ? "commit"
      : running;
  }
  const block = commitBlock(context);
  if (block !== "nothing-staged") return "commit";
  if (actionBlock("stage", context) === null) return "stage";
  if (status.head === null) return "commit";
  if (status.branch === null || status.upstream === null) return "publish";
  const [ahead, behind] = [status.ahead ?? 0, status.behind ?? 0];
  if (ahead > 0 && behind > 0) return "sync";
  if (behind > 0) return "pull";
  return ahead > 0 ? "push" : "commit";
}

const MAX_SUMMARY = 240;

/** The line of a hook's or git's output that says what went wrong. */
export function summarizeFailure(output: string): string {
  const lines = output
    // oxlint-disable-next-line no-control-regex -- terminal colors start with the escape character
    .replace(/\u001b\[[0-9;]*[A-Za-z]/g, "")
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter((line) => line !== "" && !line.startsWith("hint:"));
  const line =
    lines.find((text) => /^(?:error|fatal|! \[)/i.test(text)) ??
    lines.find((text) => /\b(?:error|failed|rejected)\b/i.test(text)) ??
    lines[0] ??
    output;
  return line.length > MAX_SUMMARY ? `${line.slice(0, MAX_SUMMARY)}…` : line;
}
